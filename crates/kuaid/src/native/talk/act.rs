//! 往终端里写的动作：发话、打断、回答。用协议里的「默认做法」：kuaid 照手上成立的判断写键，每写
//! 一步重新看屏幕核对，对不上就停下、请人到终端看。一个终端一次只做一个动作。
//!
//! 对话框和终端的输入框不同步。发话时终端输入框里有没发的字：清掉再发。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_plugin::manifest::{By, Feature, Group, Os};
use fr_plugin::proto::{Draft, DraftState, Presence, ScreenKind, Tri, View};
use fr_plugin::version::Version;

use super::{Core, Talk};
use crate::native::plugins::Running;
use crate::term::Session;

/// 等一个成立的判断最多这么久
const JUDGE: Duration = Duration::from_millis(1500);
/// 写了以后等屏幕上出现结果最多这么久
const SHOWN: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(40);
/// 清输入框：最多几轮、一轮最多按几次
const CLEAR_ROUNDS: usize = 4;
const CLEAR_PRESSES: usize = 120;
/// 轮着换的选项最多按几次
const CYCLE: usize = 8;

impl Core {
    /// 手上的判断还成立的话给它：从它依据的那一屏到现在，它依据的行没变过。
    fn standing(&self) -> Option<&View> {
        let view = self.view.as_ref()?;
        let relied = |row: usize| {
            !(view.noise.iter()).any(|[from, to]| (*from as usize..=*to as usize).contains(&row))
        };
        let moved = (self.tracker.lines.iter().enumerate())
            .any(|(row, line)| line.at > self.view_rev && relied(row));
        (!moved).then_some(view)
    }
}

/// 框里就是交的这一句：读全了的比字（空白不算：折行、缩进各家画法不同）；折成摘要的比行数。
fn same(draft: &Draft, text: &str) -> bool {
    let squeeze = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    match draft.state {
        DraftState::Text => squeeze(&draft.text) == squeeze(text),
        DraftState::Folded => draft
            .lines
            .is_none_or(|lines| lines == text.lines().count() as u64),
        _ => false,
    }
}

/// 屏幕上是输入框、没在问。
fn on_input(view: &View) -> Result<()> {
    match (view.screen, view.ask.state) {
        (ScreenKind::Input, Presence::None) if view.can_send => Ok(()),
        (ScreenKind::Ask, _) => bail!(tr("程序正在等待回答")),
        (ScreenKind::Unknown | ScreenKind::Starting, _) => {
            bail!(tr("尚未识别程序的界面，请切换到终端"))
        }
        _ => bail!(tr("终端中有菜单或对话框，请切换到终端操作")),
    }
}

impl Talk {
    /// 这个动作用默认做法的话给它的声明；没声明、要插件自己做的（还没接）都不做。
    fn default_act(&self, id: &str) -> Result<Feature> {
        let version = (self.core().version.as_deref()).and_then(Version::parse);
        (self
            .plugins
            .pick(self.program.id, Group::Screen, version.as_ref()))
        .and_then(|manifest| manifest.feature(Group::Screen, id, version.as_ref(), Os::here()))
        .filter(|feature| feature.by == By::Default)
        .cloned()
        .ok_or_else(|| anyhow!(tr("该程序暂不支持在对话中操作，请切换到终端")))
    }

    fn hands(&self) -> Result<(Arc<Session>, Arc<Running>)> {
        let session = (self.session.upgrade()).ok_or_else(|| anyhow!(tr("终端已结束")))?;
        let plugin = (self.plugin(Group::Screen))
            .ok_or_else(|| anyhow!(tr("该程序暂不支持在对话中操作，请切换到终端")))?;
        Ok((session, plugin))
    }

    /// 重新看屏幕，等到有成立的、满足 `want` 的判断（最多等 `wait`）。
    fn judge(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        wait: Duration,
        want: impl Fn(&View) -> bool,
    ) -> Option<View> {
        let until = Instant::now() + wait;
        loop {
            self.look(session, plugin);
            if let Some(view) = self.core().standing().filter(|view| want(view)) {
                return Some(view.clone());
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }

    /// `chat.send`：把这句话交给程序。干活时交的由程序排着。
    pub fn send(&self, text: &str) -> Result<()> {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_matches('\n');
        if text.trim().is_empty() {
            bail!(tr("消息不能为空"));
        }
        let feature = self.default_act("act.send")?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        let unseen = || anyhow!(tr("尚未识别程序的界面，请切换到终端"));
        let view = (self.judge(&session, &plugin, JUDGE, |_| true)).ok_or_else(unseen)?;
        on_input(&view)?;

        // 输入框里有没发的字：清掉。按一次清一行，照行数按，看结果，不够再来
        let mut draft = view.draft;
        for _ in 0..CLEAR_ROUNDS {
            match draft.state {
                DraftState::Empty => break,
                DraftState::Unknown => bail!(tr("无法识别终端输入框的内容，请切换到终端")),
                _ => {}
            }
            let key = (feature.clear.clone())
                .ok_or_else(|| anyhow!(tr("终端输入框中有未发送的内容，请切换到终端")))?;
            let lines = (draft.text.lines().count()).max(draft.lines.unwrap_or(1) as usize);
            let presses = (lines.max(1) * 2).min(CLEAR_PRESSES);
            session.keys(&vec![key; presses])?;
            let before = draft;
            let next = self.judge(&session, &plugin, SHOWN, |view| {
                view.screen != ScreenKind::Input || view.draft != before
            });
            let next =
                next.ok_or_else(|| anyhow!(tr("未能清除终端输入框中的内容，请切换到终端")))?;
            on_input(&next)?;
            draft = next.draft;
        }
        if draft.state != DraftState::Empty {
            bail!(tr("未能清除终端输入框中的内容，请切换到终端"));
        }

        // 贴进去，等框里就是这一句，再回车
        session.send(text, true, false);
        let typed = self.judge(&session, &plugin, SHOWN, |view| {
            view.screen != ScreenKind::Input || same(&view.draft, text)
        });
        if !typed.is_some_and(|view| on_input(&view).is_ok()) {
            bail!(tr("未能确认内容已输入，请到终端查看"));
        }
        session.keys(&["enter".to_string()])?;
        let gone = self.judge(&session, &plugin, SHOWN, |view| {
            view.screen != ScreenKind::Input || view.draft.state == DraftState::Empty
        });
        if gone.is_none() {
            bail!(tr("未能确认已发送，请到终端查看"));
        }
        self.nudge();
        Ok(())
    }

    /// `chat.cancel`：打断正在干的这一轮。
    pub fn interrupt(&self) -> Result<()> {
        let feature = self.default_act("act.interrupt")?;
        let key = (feature.keys.first().cloned()).unwrap_or_else(|| "esc".to_string());
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        let view = (self.judge(&session, &plugin, JUDGE, |_| true))
            .ok_or_else(|| anyhow!(tr("尚未识别程序的界面，请切换到终端")))?;
        on_input(&view)?;
        if view.busy != Tri::Yes {
            bail!(tr("程序未在工作"));
        }
        session.keys(&[key])?;
        self.judge(&session, &plugin, SHOWN, |view| view.busy != Tri::Yes);
        self.nudge();
        Ok(())
    }

    /// `chat.answer`：选屏幕上那个提问的一项。
    pub fn answer(&self, ask: &str, choice: &str) -> Result<()> {
        self.default_act("act.answer")?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        let view = (self.judge(&session, &plugin, JUDGE, |_| true))
            .ok_or_else(|| anyhow!(tr("尚未识别程序的界面，请切换到终端")))?;
        let asked = &view.ask;
        let current = {
            let core = self.core();
            core.ask_id == ask && core.ask_mark == asked.mark
        };
        if !current || asked.state != Presence::Present || !asked.complete {
            bail!(tr("该提问已结束"));
        }
        let found = (asked.choices.iter())
            .find(|one| one.id == choice)
            .ok_or_else(|| anyhow!(tr("未找到该选项")))?;
        if found.key.is_empty() {
            bail!(tr("该选项需在终端中操作"));
        }
        session.keys(std::slice::from_ref(&found.key))?;
        let mark = asked.mark.clone();
        let gone = self.judge(&session, &plugin, SHOWN, |view| {
            view.ask.state != Presence::Present || view.ask.mark != mark
        });
        if gone.is_none() {
            bail!(tr("未能确认已回答，请到终端查看"));
        }
        self.nudge();
        Ok(())
    }

    /// `chat.set` 的权限模式：按轮换的键，按到状态行上是 `mode` 为止；转了一圈没有的不再按。
    pub fn set_mode(&self, mode: &str) -> Result<()> {
        let feature = self.default_act("option:mode")?;
        let unable = || anyhow!(tr("无法切换到该权限模式，请切换到终端"));
        let key = feature.cycle.clone().ok_or_else(unable)?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        let mut view = (self.judge(&session, &plugin, JUDGE, |_| true))
            .ok_or_else(|| anyhow!(tr("尚未识别程序的界面，请切换到终端")))?;
        let mut seen: Vec<Option<String>> = Vec::new();
        loop {
            on_input(&view)?;
            let now = view.status.mode.clone();
            if now.as_deref() == Some(mode) {
                return Ok(());
            }
            if seen.contains(&now) || seen.len() >= CYCLE {
                return Err(unable());
            }
            seen.push(now.clone());
            session.keys(std::slice::from_ref(&key))?;
            view = (self.judge(&session, &plugin, SHOWN, |view| {
                view.screen != ScreenKind::Input || view.status.mode != now
            }))
            .ok_or_else(unable)?;
        }
    }

    /// 写过了：马上追读记录，接下来一阵子照干活时的间隔读。
    fn nudge(&self) {
        let mut core = self.core();
        core.records_at = None;
        core.active_at = Some(Instant::now());
    }
}
