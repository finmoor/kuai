//! 程序问了、没停下来等的几题（[`Ask::later`]）：对话里一张能先收着的卡片，会话照常在干活。
//!
//! 题目、选项照记录里的（[`fr_plugin::proto::RecInfo::later`]），屏幕只用来打开、翻页、核对指着哪一项
//! （[`View::later`]）：窗口矮的画不全。一轮做完，程序就不再列出没答的几题，这时答的写成一句话发给它。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_core::agent::{Ask, AskKind, Event, Question, answered};
use fr_core::i18n::tr;
use fr_plugin::proto::{DraftState, ScreenKind, Tri, View};

use super::super::{Core, Talk};
use super::{Filled, NotReady, PASSED, SHOWN, SLOW, WALK, not_seen, page, unsure};
use crate::native::running::Running;
use crate::term::Session;

/// 屏幕上原来写着还有几题没答，干着活却没了这么久：人在终端里跳过了（记录里不写）
const VANISHED: Duration = match cfg!(test) {
    true => Duration::from_millis(600),
    false => Duration::from_secs(4),
};

/// 记录里没答的几题，屏幕上列没列。
#[derive(Default)]
pub(in super::super) struct Listed {
    ids: Vec<String>,
    /// 列过
    seen: bool,
    /// 列过、又没了：从什么时候起
    gone: Option<Instant>,
}

/// 去掉空白：折行的地方有没有空格看不出，都不比。
fn flat(text: &str) -> String {
    text.split_whitespace().collect()
}

/// 还没答的几题。
fn questions(ask: &Ask) -> &[Question] {
    match &ask.kind {
        AskKind::Question { questions } => questions,
        _ => &[],
    }
}

/// 停在输入框上，一题都不列了。
fn put_away(view: &View) -> bool {
    view.screen == ScreenKind::Input && view.later.is_none()
}

impl Core {
    /// 照记录里没答的几题换掉手上的卡片。
    pub(in super::super) fn relist(&mut self) {
        if self.driving {
            return;
        }
        self.look_vanished();
        let now: Vec<Question> = (self.info.later.iter().flatten())
            .map(|one| &one.question)
            .filter(|one| !self.settled.contains(&one.id))
            .cloned()
            .collect();
        let old = self.state.asks.iter().find(|ask| ask.later);
        if old.map_or(&[][..], questions) == now {
            return;
        }
        let mut events: Vec<Event> = (old.iter())
            .map(|ask| Event::Answered { id: ask.id.clone() })
            .collect();
        if !now.is_empty() {
            self.asks += 1;
            events.push(Event::Ask(Box::new(Ask {
                id: format!("q{}", self.asks),
                item: String::new(),
                what: None,
                later: true,
                screen: None,
                kind: AskKind::Question { questions: now },
            })));
        }
        self.emit(events);
    }

    /// 在终端里全跳过了的：不再问。
    fn look_vanished(&mut self) {
        let asked = self.info.later.as_deref().unwrap_or_default();
        let ids: Vec<String> = asked.iter().map(|one| one.question.id.clone()).collect();
        if ids.is_empty() {
            self.settled.clear();
        }
        // 又问了新的：重新看，早先的没了多久不算到它头上
        if ids.is_empty() || ids.iter().any(|id| !self.listed.ids.contains(id)) {
            self.listed = Listed::default();
        }
        self.listed.ids = ids;
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let listed = &mut self.listed;
        listed.seen |= view.later.is_some();
        let bare = view.screen == ScreenKind::Input && view.busy == Tri::Yes;
        if !listed.seen || view.later.is_some() || !bare {
            listed.gone = None;
        } else if listed.gone.get_or_insert_with(Instant::now).elapsed() >= VANISHED {
            self.settled.extend(listed.ids.iter().cloned());
        }
    }

    /// 手上的这几题是这一次运行里问的（`started`：程序什么时候启动的）。
    pub(in super::super) fn asked_since(&self, started: u64) -> bool {
        (self.info.later.iter().flatten()).any(|one| one.at >= started)
    }
}

impl Talk {
    /// 答 `ask` 里的几题：`answers` 一题一份，空着的先不答；一题都没答的是全都跳过。不是这种提问的是 None。
    pub(super) fn answer_later(&self, ask: &str, answers: &[Vec<String>]) -> Option<Result<()>> {
        let all = {
            let core = self.core();
            let card = (core.state.asks.iter()).find(|one| one.id == ask && one.later)?;
            questions(card).to_vec()
        };
        let said = |at: usize| -> String {
            let words = answers.get(at).into_iter().flatten();
            let words: Vec<&str> = words.map(|text| text.trim()).collect();
            words.join("\n").trim().to_string()
        };
        let mut left: Vec<(Question, String)> = (all.into_iter().enumerate())
            .map(|(at, question)| (question, said(at)))
            .collect();
        let skip = left.iter().all(|(_, answer)| answer.is_empty());
        left.retain(|(_, answer)| skip || !answer.is_empty());
        Some(self.hand_in(left, skip))
    }

    fn hand_in(&self, mut left: Vec<(Question, String)>, skip: bool) -> Result<()> {
        self.default_act("act.answer")?;
        let (session, plugin) = self.hands()?;
        let done = {
            let _acting = self.acting(&session);
            self.core().driving = true;
            let done = self.hand_pages(&session, &plugin, &mut left, skip);
            self.shown(&session, &plugin, None);
            done
        };
        // 屏幕上没有的几题：一轮做完了，或者在终端里跳过了。答了的不丢，当一句话发
        let done = done.and_then(|()| match skip || left.is_empty() {
            true => Ok(()),
            false => {
                let said: Vec<_> = (left.iter())
                    .map(|(question, answer)| (question.text.clone(), answer.clone()))
                    .collect();
                self.say(&answered(&said))
            }
        });
        if done.is_ok() {
            let ids = left.into_iter().map(|(question, _)| question.id);
            self.core().settled.extend(ids);
        }
        self.sync();
        self.nudge();
        done
    }

    /// 在程序列着的几题里一题题找、答（`skip`：跳过），答了的从 `left` 里拿走；完了退回输入框。
    fn hand_pages(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        left: &mut Vec<(Question, String)>,
        skip: bool,
    ) -> Result<()> {
        let mut view = self.now(session, plugin).ok_or_else(not_seen)?;
        // 记录里刚写上，屏幕上还没画出来
        let shows = |view: &View| view.later.is_some() || view.busy != Tri::Yes;
        let (fresh, from) = {
            let core = self.core();
            (!core.listed.seen, core.tracker.rev)
        };
        if fresh && !shows(&view) {
            view = (self.wait(session, plugin, from, (VANISHED, VANISHED), shows)).unwrap_or(view);
        }
        // 从开着的这一题往后找，到头了再往前
        let mut back = false;
        for _ in 0..WALK {
            let Some(later) = view.later.clone().filter(|_| !left.is_empty()) else {
                break;
            };
            let Some(now) = &later.page else {
                if back {
                    break;
                }
                view = self.turn_page(session, plugin, &view, &later.next)?;
                continue;
            };
            let title = flat(&now.title);
            let found = (left.iter()).position(|(question, _)| flat(&question.text) == title);
            if let Some(at) = found {
                let (question, answer) = left[at].clone();
                let filled = match skip {
                    true => Ok((view.clone(), now.skip.clone())),
                    false => self.fill_page(session, plugin, view.clone(), &question, &answer),
                };
                // 没交出去的，另记着是不是还没按那一下
                let handed = match filled {
                    Ok((view, key)) => (self.turn_page(session, plugin, &view, &key))
                        .map_err(|error| (error.is::<NotReady>(), error)),
                    Err(error) => Err((true, error)),
                };
                view = match handed {
                    Ok(view) => view,
                    // 写到一半，这一轮做完了：程序把写着的挪进输入框，不再列这几题
                    Err((true, _)) if self.put_away(session, plugin) => return Ok(()),
                    Err((_, error)) => return Err(error),
                };
                self.core().settled.insert(question.id);
                left.remove(at);
                back = false;
                continue;
            }
            back |= later.next.is_empty();
            let key = match back {
                true => view.leave.clone(),
                false => later.next.clone(),
            };
            view = self.turn_page(session, plugin, &view, &key)?;
        }
        if page(&view).is_some() {
            self.at_input(session, plugin, view)?;
        }
        Ok(())
    }

    /// 是不是 [`put_away`]。没贴完的字还在往输入框里进，等它不动了再说。
    fn put_away(&self, session: &Arc<Session>, plugin: &Arc<Running>) -> bool {
        let away = || (self.now(session, plugin)).is_some_and(|view| put_away(&view));
        if !away() {
            return false;
        }
        let until = Instant::now() + SLOW;
        loop {
            let from = self.core().tracker.rev;
            self.wait(session, plugin, from, (PASSED, PASSED), |_| false);
            if !self.core().moved(from) || Instant::now() >= until {
                return away();
            }
        }
    }

    /// 按 `key` 打开一题、翻到另一题、交了这一题：等屏幕上换成别的。
    fn turn_page(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        key: &str,
    ) -> Result<View> {
        let was = |view: &View| {
            let title = page(view).map(|page| page.title.clone());
            (title, view.later.as_ref().map(|later| later.left))
        };
        let before = was(view);
        let settled = |now: &View| match page(now) {
            Some(_) => was(now) != before,
            None => page(view).is_some() && now.screen == ScreenKind::Input,
        };
        (self.press(session, plugin, view, &[key.to_string()], settled)?)
            .ok_or_else(|| unsure(tr("未能确认已回答，请到终端查看")))
    }

    /// 开着的这一题写上回答：选项挪到它，别的写在自己写的那一栏里。返回写好的样子、按什么键交。
    fn fill_page(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        mut view: View,
        question: &Question,
        answer: &str,
    ) -> Result<(View, String)> {
        let unable = || anyhow!(tr("该选项需在终端中操作"));
        let options = &question.options;
        let picked = options.iter().position(|one| one.label == answer);
        let want = picked.unwrap_or(options.len());
        for _ in 0..WALK {
            let now = page(&view).ok_or_else(unable)?;
            let Some(at) = now.at.filter(|at| *at != want) else {
                break;
            };
            let key = match at < want {
                true => now.nav.next.clone(),
                false => now.nav.prev.clone(),
            };
            // 画到一半没认清的不算动过：电脑忙的时候常看到
            let moved = |view: &View| match page(view) {
                Some(now) => now.at != Some(at),
                None => view.screen != ScreenKind::Unknown,
            };
            view = (self.press(session, plugin, &view, &[key], moved)?)
                .ok_or_else(|| unsure(tr("未能选中该选项，请切换到终端")))?;
        }
        if picked.is_none() {
            view = self.write_page(session, plugin, view, answer)?;
        }
        let now = page(&view).ok_or_else(unable)?;
        let there = now.at.is_none_or(|at| at == want);
        if !there || (picked.is_none() && now.typed.is_none()) {
            bail!(unable());
        }
        let confirm = now.nav.confirm.clone();
        Ok((view, confirm))
    }

    /// 自己写的那一栏换成 `text`，等屏幕上就是这句。整段贴进去，换行留着；程序没开括号粘贴的写成空格（回车是交）。
    fn write_page(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        mut view: View,
        text: &str,
    ) -> Result<View> {
        let unable = || unsure(tr("未能确认内容已输入，请到终端查看"));
        let title = page(&view).map_or(String::new(), |page| page.title.clone());
        // 还是这一题的话，它那一栏
        let same = |view: &View| page(view).filter(|page| page.title == title).cloned();
        let typed = |view: &View| same(view).and_then(|page| page.typed);
        let empty = |view: &View| typed(view).is_some_and(|draft| draft.state == DraftState::Empty);
        // 一次清一行
        for _ in 0..WALK {
            if empty(&view) {
                break;
            }
            let clear = ["ctrl+u".to_string()];
            let was = typed(&view);
            let less = |view: &View| same(view).is_none_or(|page| page.typed != was);
            view = (self.press(session, plugin, &view, &clear, less)?).ok_or_else(unable)?;
        }
        if !empty(&view) {
            bail!(unable());
        }
        self.still(session, plugin, &view)?;
        let (from, pastes) = {
            let core = self.core();
            let pastes = (core.tracker.screen()).is_some_and(|screen| screen.modes.paste);
            (core.tracker.rev, pastes)
        };
        let want = Filled {
            text: match pastes {
                true => text.replace("\r\n", "\n"),
                false => text.split_whitespace().collect::<Vec<_>>().join(" "),
            },
            images: 0,
        };
        let fits = |view: &View| typed(view).is_some_and(|draft| want.is(&draft));
        session.send(&want.text, true, false);
        // 一个键一个键读的要读一会儿
        let more = session.intake(&want.text);
        let patience = (SLOW + more, SHOWN + more);
        // 不列了就不用等了
        let ends = |view: &View| fits(view) || put_away(view);
        (self.wait(session, plugin, from, patience, ends)).ok_or_else(unable)?;
        let sure = |view: &View| typed(view).is_some_and(|draft| want.sure(&draft));
        self.typed(session, plugin, sure, fits)
    }
}
