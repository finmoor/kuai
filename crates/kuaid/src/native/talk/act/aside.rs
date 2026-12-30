//! 旁问（`/btw`）：不打断主对话问的一句，不进对话记录（[`fr_core::agent::Asides`]）。
//!
//! 两种做法：插件自己问（OpenCode 的服务有这个接口），或者往终端里敲 `/btw …`、从屏幕上读答案（Claude Code、
//! Antigravity；Codex 的原文由插件从旁支对话的记录里读）。读完马上替人关掉盖着的那一屏：开着时发不了话，主对话
//! 要批准的也弹不出来。答案留在这里，各端看的是它。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_core::agent::{Aside, AsideAct, Asides};
use fr_core::i18n::tr;
use fr_plugin::manifest::By;
use fr_plugin::proto::{ActAside, AsideSaid, AsideView, Asided, View};

use super::{POLL, SHOWN, SLOW, Talk, not_seen, plain, unsure};
use crate::native::running::Running;
use crate::native::talk::{Core, TALLEST};
use crate::term::Session;

/// 记着最近几条
const KEEP: usize = 10;
/// 最多等它答这么久
const WAIT: Duration = Duration::from_secs(300);
/// 照常发的话最多等它答这么久，再长就先关掉它
const YIELD: Duration = Duration::from_secs(20);
/// 答案有一阵没再变才算写完了
const RESTS: Duration = Duration::from_millis(300);
/// 拉高了看全文：先到这么高，还没露全的再高
const TALL: u16 = 200;
/// 有人正在终端里敲键、改大小：等他停手，最多等这么久
const HANDS: Duration = Duration::from_secs(5);

/// 手上的几条，见 [`Asides`]。
#[derive(Debug, Default)]
pub(in crate::native::talk) struct Kept {
    list: Vec<Aside>,
    open: bool,
    count: u64,
    /// 敲进去的那一条还没答完
    typed: bool,
}

/// 屏幕上写着的问题 `shown` 是不是 `text`。窄了会折行、截断；看不出的算是。
fn asks(shown: &str, text: &str) -> bool {
    let (shown, text) = (plain(shown.trim_end_matches('…')), plain(text));
    text.starts_with(&shown)
}

impl Kept {
    /// 正在终端里问：这时画面上转的、登记着在等人的是它，不是主对话。
    pub(in crate::native::talk) fn typed(&self) -> bool {
        self.typed
    }

    /// 换了对话：问过的都是关于前一个的。编号接着往下排。
    pub(in crate::native::talk) fn clear(&mut self) {
        self.list.clear();
        self.open = false;
    }
}

impl Talk {
    /// 给各端的；程序没有旁问的是 None。
    pub(in crate::native::talk) fn asides(&self, core: &Core) -> Option<Asides> {
        let feature = (self.feature(core, "act.aside")).filter(|one| one.by != By::None)?;
        let kept = &core.asides;
        Some(Asides {
            words: feature.words,
            open: kept.open && !kept.list.is_empty(),
            again: feature.again,
            fork: feature.fork.is_some(),
            list: kept.list.clone(),
        })
    }

    /// `text` 是旁问的话，问的是什么。
    pub fn aside_of(&self, text: &str) -> Option<String> {
        let asides = self.asides(&self.core())?;
        fr_core::agent::aside_of(text, &asides.words).map(str::to_string)
    }

    /// `chat.aside`。问了就回，答案随 [`fr_core::agent::Info`] 来。返回问的那一条的编号。
    pub fn aside(self: &Arc<Self>, act: AsideAct, text: &str) -> Result<String> {
        if self.asides(&self.core()).is_none() {
            bail!(tr("该程序不支持 /btw"));
        }
        let text = text.trim();
        let id = match act {
            // 只写了 `/btw`：打开上次的
            AsideAct::Ask if text.is_empty() => {
                self.card(true)?;
                String::new()
            }
            AsideAct::Ask => self.wonder(text)?,
            AsideAct::Open | AsideAct::Close => {
                self.card(act == AsideAct::Open)?;
                String::new()
            }
            AsideAct::Fork => {
                self.fork()?;
                self.card(false)?;
                String::new()
            }
        };
        self.sync();
        Ok(id)
    }

    /// 打开、收起卡片。
    fn card(&self, open: bool) -> Result<()> {
        let mut core = self.core();
        if open && core.asides.list.is_empty() {
            bail!(tr("请输入问题"));
        }
        core.asides.open = open;
        Ok(())
    }

    /// 人照常发了话：收起卡片。终端里还在答的先等它答完：发话要先关掉那一屏，答案就没了。
    pub fn tuck_aside(&self) {
        let since = Instant::now();
        while self.core().asides.typed && since.elapsed() < YIELD {
            std::thread::sleep(POLL);
        }
        if std::mem::take(&mut self.core().asides.open) {
            self.sync();
        }
    }

    fn wonder(self: &Arc<Self>, text: &str) -> Result<String> {
        self.prove()?;
        let (id, before) = {
            let mut core = self.core();
            let kept = &mut core.asides;
            if kept.list.iter().any(Aside::busy) {
                bail!(tr("上一个 /btw 问题尚未答完"));
            }
            let said = (kept.list.iter()).filter(|one| !one.answer.is_empty());
            let before: Vec<AsideSaid> = said
                .map(|one| AsideSaid {
                    ask: one.ask.clone(),
                    answer: one.answer.clone(),
                })
                .collect();
            kept.count += 1;
            let id = format!("b{}", kept.count);
            kept.list.push(Aside {
                id: id.clone(),
                ask: text.to_string(),
                ..Aside::default()
            });
            let over = kept.list.len().saturating_sub(KEEP);
            kept.list.drain(..over);
            kept.open = true;
            (id, before)
        };
        let (talk, text, mine) = (self.clone(), text.to_string(), id.clone());
        std::thread::spawn(move || {
            let answer = match talk.by_plugin("act.aside") {
                true => talk.told(&text, before),
                false => {
                    talk.core().asides.typed = true;
                    let answer = talk.typed_aside(&text);
                    talk.core().asides.typed = false;
                    answer
                }
            };
            let (answer, error) = match answer {
                Ok(answer) if answer.trim().is_empty() => {
                    (String::new(), tr("程序未给出答案").into())
                }
                Ok(answer) => (answer, String::new()),
                Err(err) => (String::new(), format!("{err:#}")),
            };
            let one = |one: &&mut Aside| one.id == mine;
            if let Some(one) = talk.core().asides.list.iter_mut().find(one) {
                (one.answer, one.error) = (answer, error);
            }
            talk.sync();
        });
        Ok(id)
    }

    /// 插件自己问。不占着终端：答的时候照样能发话。
    fn told(&self, text: &str, before: Vec<AsideSaid>) -> Result<String> {
        let (_, plugin) = self.hands()?;
        let ask = ActAside {
            at: self.at(&self.core(), fr_plugin::manifest::Group::Screen),
            text: text.to_string(),
            before,
        };
        let told: Asided = (plugin.call("act.aside", &ask)).map_err(|err| unsure(&err.said()))?;
        Ok(told.text)
    }

    /// 往终端里敲，等答完、读下来、关掉。
    fn typed_aside(&self, text: &str) -> Result<String> {
        let word = self.aside_word()?;
        let (session, plugin) = self.hands()?;
        {
            let _acting = self.acting(&session);
            self.spoken();
            self.release();
            // 几行的接成一行：命令后面的换行，有的程序当成交出去
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            self.command(&session, &plugin, &format!("{word} {text}"))?;
        }
        self.nudge();
        let view = self.answered_aside(&session, &plugin, text)?;
        let _acting = self.acting(&session);
        let answer = self.read_aside(&session, &plugin, view);
        self.shut_aside(&session, &plugin)?;
        self.nudge();
        answer
    }

    fn aside_word(&self) -> Result<String> {
        (self.default_act("act.aside")?.words.into_iter().next())
            .ok_or_else(|| anyhow!(tr("该程序不支持 /btw")))
    }

    /// 在输入框里敲一条命令、回车。
    fn command(&self, session: &Arc<Session>, plugin: &Arc<Running>, line: &str) -> Result<()> {
        let clear = (self.default_act("act.send").ok()).and_then(|feature| feature.clear);
        let view = self.now(session, plugin).ok_or_else(not_seen)?;
        let view = self.at_input(session, plugin, view)?;
        let view = self.clear(session, plugin, view, clear)?;
        self.enter(session, plugin, &view, line, true, &[])
    }

    /// 等屏幕上的旁问答完。
    fn answered_aside(&self, session: &Session, plugin: &Arc<Running>, text: &str) -> Result<View> {
        let start = Instant::now();
        // 开着、还在答的看到过没有；不见了是从什么时候起；答案停在哪个样子、从什么时候起
        let (mut seen, mut gone) = (false, None::<Instant>);
        let mut rest = None::<(AsideView, Instant)>;
        while start.elapsed() < WAIT {
            if self.session().is_none() {
                bail!(tr("终端已结束"));
            }
            self.look(session, plugin);
            let view = self.core().standing().cloned();
            // 屏幕上还是上一条的，等它换过来
            let mine = |aside: &AsideView| asks(&aside.ask, text);
            match (view.as_ref()).and_then(|view| view.aside.clone().filter(mine)) {
                Some(aside) if aside.busy => (seen, gone, rest) = (true, None, None),
                Some(aside) => {
                    (seen, gone) = (true, None);
                    match &rest {
                        Some((same, since)) if *same == aside => {
                            if since.elapsed() >= RESTS
                                && let Some(view) = view
                            {
                                return Ok(view);
                            }
                        }
                        _ => rest = Some((aside, Instant::now())),
                    }
                }
                // 重画到一半也会看不到
                None if view.is_some() => {
                    let since = *gone.get_or_insert_with(Instant::now);
                    let patience = if seen { SHOWN } else { SLOW };
                    if since.elapsed() >= patience {
                        bail!(match seen {
                            true => tr("/btw 已在终端中关闭"),
                            false => tr("终端中未显示答案，请切换到终端查看"),
                        });
                    }
                }
                None => {}
            }
            std::thread::sleep(POLL * 3);
        }
        bail!(tr("等待答案超时，请切换到终端查看"))
    }

    /// 读屏幕上的答案。没露全的先展开、临时拉高。
    fn read_aside(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        mut view: View,
    ) -> Result<String> {
        let gone = || anyhow!(tr("/btw 已在终端中关闭"));
        let done = |view: &View| view.aside.as_ref().is_some_and(|aside| !aside.busy);
        if let Some(key) = (view.aside.as_ref())
            .map(|aside| aside.expand.clone())
            .filter(|key| !key.is_empty())
        {
            let open = |view: &View| {
                done(view) && (view.aside.as_ref()).is_some_and(|aside| aside.expand.is_empty())
            };
            view = self
                .press(session, plugin, &view, &[key], open)?
                .ok_or_else(gone)?;
        }
        let folded = |view: &View| view.aside.as_ref().is_some_and(|aside| aside.folded);
        if folded(&view) {
            let since = Instant::now();
            let tall = loop {
                match session.stretch(TALL, true) {
                    Ok(tall) => break Some(tall),
                    Err(_) if since.elapsed() < HANDS => std::thread::sleep(POLL),
                    Err(_) => break None,
                }
            };
            for rows in [TALL, TALLEST] {
                let Some(tall) = &tall else { break };
                if rows > TALL {
                    tall.grow(rows);
                }
                tall.drawn();
                let whole = |view: &View| done(view) && !folded(view);
                if let Some(found) = self.judge(session, plugin, SHOWN, whole) {
                    return self.lift(session, &found).ok_or_else(gone);
                }
            }
            // 还是没露全：看得见的给人，剩下的到终端看
            view = (self.now(session, plugin)).filter(done).ok_or_else(gone)?;
            let part = self.lift(session, &view).ok_or_else(gone)?;
            return Ok(format!("{part}\n\n…"));
        }
        self.lift(session, &view).ok_or_else(gone)
    }

    /// `view` 说的那几行，还原成 Markdown。
    fn lift(&self, session: &Session, view: &View) -> Option<String> {
        let aside = view.aside.as_ref()?;
        if !aside.text.is_empty() {
            return Some(aside.text.clone());
        }
        let [from, to] = aside.rows?;
        let left = usize::from(aside.left);
        let size = session.shot()?.size;
        let rows: Vec<_> = (session
            .glimpse(from.into(), usize::from(to) + 1)
            .into_iter())
        .map(|row| fr_core::term_md::indent(row, left))
        .collect();
        let cols = usize::from(size.cols).saturating_sub(left);
        Some(fr_core::term_md::markdown(&rows, cols))
    }

    /// 关掉盖着的那一屏。有几层的一层层关；已经关了的不按。
    fn shut_aside(&self, session: &Session, plugin: &Arc<Running>) -> Result<()> {
        for _ in 0..super::LAYERS {
            let view = self.now(session, plugin).ok_or_else(not_seen)?;
            if view.aside.is_none() || view.leave.is_empty() {
                break;
            }
            let keys = view.leaves();
            self.press(session, plugin, &view, &keys, |next| next.aside.is_none())?;
        }
        Ok(())
    }

    /// 最新的一条交给子任务：只敲那个词，程序重新打开它，再按键。
    fn fork(&self) -> Result<()> {
        let feature = self.default_act("act.aside")?;
        let key = (feature.fork.clone()).ok_or_else(|| anyhow!(tr("该程序不支持此操作")))?;
        let word = self.aside_word()?;
        let last = {
            let core = self.core();
            let last = core.asides.list.last().filter(|one| !one.answer.is_empty());
            last.map(|one| one.ask.clone())
        };
        let last = last.ok_or_else(|| anyhow!(tr("上一个 /btw 问题尚未答完")))?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        self.spoken();
        self.command(&session, &plugin, &word)?;
        let done = |view: &View| view.aside.as_ref().is_some_and(|aside| !aside.busy);
        let unable = || unsure(tr("未能交给子任务，请切换到终端"));
        let view = self
            .judge(&session, &plugin, SHOWN, done)
            .ok_or_else(unable)?;
        // 有人在终端里又问过别的：打开的不是这一条
        let same = (view.aside.as_ref()).is_some_and(|aside| asks(&aside.ask, &last));
        if !same {
            self.shut_aside(&session, &plugin)?;
            return Err(unable());
        }
        let gone = |view: &View| view.aside.is_none();
        self.press(&session, &plugin, &view, &[key], gone)?
            .ok_or_else(unable)?;
        self.nudge();
        Ok(())
    }
}
