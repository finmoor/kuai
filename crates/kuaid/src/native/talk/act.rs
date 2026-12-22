//! 往终端里写的动作：发话、打断、回答、换选项。用协议里的「默认做法」：kuaid 照手上成立的判断写键，每写
//! 一步重新看屏幕核对，对不上就停下、请人到终端看。一个终端一次只做一个动作。
//!
//! 对话框和终端的输入框不同步。发话时终端输入框里有没发的字：清掉再发。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_plugin::manifest::{By, Feature, Group, Os};
use fr_plugin::proto::{
    AskChoice, Draft, DraftState, Nav, Panel, PanelOption, Presence, ScreenKind, Tri, View,
};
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
/// 面板里最多挪几次（列表长了要滚）
const WALK: usize = 64;
/// 面板最多几层（出错时一层按一次 Esc）
const LAYERS: usize = 6;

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

/// 人自己开的选项面板（在对话里发 `/model`、`/effort`）：插件只当成要到终端操作的对话框，面板却认出来了，
/// 就把各项出成选项，和菜单一样在对话里选。生效的键同时是挪动的键的不算（那是翻页）。
pub(super) fn offer(view: &mut View) {
    let Some(panel) = &view.panel else {
        return;
    };
    let pointed = panel.options.iter().filter(|one| one.pointed).count();
    let pages = [&panel.prev, &panel.next].contains(&&panel.apply);
    if view.ask.kind != "dialog" || view.ask.mark.is_empty() || pages || pointed != 1 {
        return;
    }
    let ask = &mut view.ask;
    ask.kind = "menu".into();
    // 各项变了是另一个提问，指着哪项不算
    for option in &panel.options {
        ask.mark.push('|');
        ask.mark.push_str(panel_label(option));
    }
    let choices = panel.options.iter().map(|option| AskChoice {
        // 名字各不相同，编号可能重（同一系列的两个版本）
        id: format!("p:{}", panel_label(option)),
        kind: "other".into(),
        label: panel_label(option).to_string(),
        selected: option.pointed,
        ..AskChoice::default()
    });
    ask.choices.splice(0..0, choices);
    ask.nav = Some(Nav {
        prev: panel.prev.clone(),
        next: panel.next.clone(),
        confirm: panel.apply.clone(),
    });
    view.screen = ScreenKind::Ask;
}

fn panel_label(option: &PanelOption) -> &str {
    match option.label.is_empty() {
        true => &option.id,
        false => &option.label,
    }
}

impl Talk {
    /// 输入框里有没有没发出去的字，照程序的 agent 实现认的画面说。手上没有成立的判断、认不出的是 None。
    pub fn draft(&self) -> Option<bool> {
        let core = self.core();
        let view = core
            .standing()
            .filter(|view| view.screen == ScreenKind::Input)?;
        match view.draft.state {
            DraftState::Empty => Some(false),
            DraftState::Unknown => None,
            _ => Some(true),
        }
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

/// 面板上的这一项是不是要的那个值：编号、名字对得上，或值里带着它的编号（`claude-fable-5-2[1m]`
/// 对 `fable`）。
fn fits(option: &PanelOption, value: &str) -> bool {
    let value = value.to_lowercase();
    option.id == value
        || option.label.to_lowercase() == value
        || (option.id.len() >= 3
            && value
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|part| part == option.id))
}

/// 现在做不了、还什么都没往终端里写：屏幕上不是输入框（界面没认出来、在问别的）。过一会儿可以原样再试。
#[derive(Debug)]
pub struct NotReady(String);

impl std::fmt::Display for NotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotReady {}

fn not_ready(text: &str) -> anyhow::Error {
    NotReady(text.to_string()).into()
}

/// 屏幕上是输入框、没在问。
fn on_input(view: &View) -> Result<()> {
    match (view.screen, view.ask.state) {
        (ScreenKind::Input, Presence::None) if view.can_send => Ok(()),
        (ScreenKind::Ask, _) => Err(not_ready(tr("程序正在等待回答"))),
        (ScreenKind::Unknown | ScreenKind::Starting, _) => {
            Err(not_ready(tr("尚未识别程序的界面，请切换到终端")))
        }
        _ => Err(not_ready(tr("终端中有菜单或对话框，请切换到终端操作"))),
    }
}

impl Talk {
    /// 这个动作用默认做法的话给它的声明；没声明、要插件自己做的（还没接）都不做。
    fn default_act(&self, id: &str) -> Result<Feature> {
        let version = (self.core().version.as_deref()).and_then(Version::parse);
        (self
            .plugins
            .pick(self.program.id, Group::Screen, version.as_ref()))
        .and_then(|manifest| {
            (manifest.feature(Group::Screen, id, version.as_ref(), Os::here())).cloned()
        })
        .filter(|feature| feature.by == By::Default)
        .ok_or_else(|| anyhow!(tr("该程序暂不支持在对话中操作，请切换到终端")))
    }

    /// 这个动作清单里写的是插件自己做（它自己往终端里写，或交给程序的服务）。
    pub(super) fn by_plugin(&self, id: &str) -> bool {
        let version = (self.core().version.as_deref()).and_then(Version::parse);
        (self
            .plugins
            .pick(self.program.id, Group::Screen, version.as_ref()))
        .is_some_and(|manifest| {
            (manifest.feature(Group::Screen, id, version.as_ref(), Os::here()))
                .is_some_and(|feature| feature.by == By::Plugin)
        })
    }

    /// 交给插件做一个动作。做完马上重新问状态、追读记录。
    fn plugin_act(&self, method: &str, mut params: serde_json::Value) -> Result<()> {
        let (_, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        params["at"] = serde_json::json!(self.at(&self.core(), Group::Screen));
        let _: serde_json::Value =
            (plugin.call(method, &params)).map_err(|err| anyhow!(err.message))?;
        self.core().view_at = None;
        self.nudge();
        Ok(())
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

    /// `chat.send`：把这句话交给程序。干活时交的由程序排着。末尾带着附的图片的路径的（见
    /// [`super::super::images`]）：程序把它们换成附件（框里只剩前面的话和几个图片的记号）也算交对了。
    pub fn send(&self, text: &str) -> Result<()> {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_matches('\n');
        if text.trim().is_empty() {
            bail!(tr("消息不能为空"));
        }
        if self.by_plugin("act.send") {
            return self.plugin_act("act.send", serde_json::json!({ "text": text }));
        }
        let (plain, images) = super::super::images::split(text);
        let feature = self.default_act("act.send")?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        let unseen = || not_ready(tr("尚未识别程序的界面，请切换到终端"));
        let view = (self.judge(&session, &plugin, JUDGE, |_| true)).ok_or_else(unseen)?;
        on_input(&view)?;
        self.clear(&session, &plugin, view.draft, feature.clear)?;

        // 贴进去，等框里就是这一句，再回车
        let attached = (!images.is_empty()).then_some((plain.as_str(), images.len()));
        self.enter(&session, &plugin, text, true, attached)?;
        self.nudge();
        Ok(())
    }

    /// 输入框里有没发的字：清掉。按一次 `key`（几个键的用空格隔开，依次按）清一行，照行数按，看结果，
    /// 不够再来。
    fn clear(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        mut draft: Draft,
        key: Option<String>,
    ) -> Result<()> {
        for _ in 0..CLEAR_ROUNDS {
            match draft.state {
                DraftState::Empty => break,
                DraftState::Unknown => bail!(tr("无法识别终端输入框的内容，请切换到终端")),
                _ => {}
            }
            let key = (key.clone())
                .ok_or_else(|| anyhow!(tr("终端输入框中有未发送的内容，请切换到终端")))?;
            let lines = (draft.text.lines().count()).max(draft.lines.unwrap_or(1) as usize);
            let keys: Vec<String> = key.split_whitespace().map(str::to_string).collect();
            let presses = (lines.max(1) * 2).min(CLEAR_PRESSES / keys.len().max(1));
            let all: Vec<String> = (keys.iter().cycle())
                .take(keys.len() * presses)
                .cloned()
                .collect();
            session.keys(&all)?;
            let before = draft;
            let next = self.judge(session, plugin, SHOWN, |view| {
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
        Ok(())
    }

    /// 把 `text` 写进空的输入框，等框里就是这一句，再回车、等框空。`attached`：`text` 末尾带着几张图
    /// 的路径时，不带路径的那句话和图片数（程序把路径换成附件的，框里是这句话加这么多个记号）。
    fn enter(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        text: &str,
        paste: bool,
        attached: Option<(&str, usize)>,
    ) -> Result<()> {
        session.send(text, paste, false);
        let fits = |draft: &Draft| {
            let taken = attached.is_some_and(|(plain, count)| {
                draft.images == count && draft.state == DraftState::Text && {
                    let bare = Draft {
                        images: 0,
                        ..draft.clone()
                    };
                    same(&bare, plain)
                }
            });
            taken || (draft.images == 0 && same(draft, text))
        };
        let typed = self.judge(session, plugin, SHOWN, |view| {
            view.screen != ScreenKind::Input || fits(&view.draft)
        });
        if !typed.is_some_and(|view| on_input(&view).is_ok()) {
            bail!(tr("未能确认内容已输入，请到终端查看"));
        }
        session.keys(&["enter".to_string()])?;
        let gone = self.judge(session, plugin, SHOWN, |view| {
            view.screen != ScreenKind::Input || view.draft.state == DraftState::Empty
        });
        if gone.is_none() {
            bail!(tr("未能确认已发送，请到终端查看"));
        }
        Ok(())
    }

    /// `chat.cancel`：打断正在干的这一轮。
    pub fn interrupt(&self) -> Result<()> {
        if self.by_plugin("act.interrupt") {
            return self.plugin_act("act.interrupt", serde_json::json!({}));
        }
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
        if self.by_plugin("act.answer") {
            // 提问的记号是插件给的，照它回给插件
            let mark = {
                let core = self.core();
                match core.ask_id == ask && !core.ask_mark.is_empty() {
                    true => core.ask_mark.clone(),
                    false => bail!(tr("该提问已结束")),
                }
            };
            let params = serde_json::json!({ "mark": mark, "choice": choice });
            return self.plugin_act("act.answer", params);
        }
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
        let Some(chosen) = asked.choices.iter().find(|one| one.id == choice) else {
            bail!(tr("未找到该选项"));
        };
        // 选的是不换（取消、拒绝）
        let declined = matches!(chosen.kind.as_str(), "cancel" | "deny");
        // 选的是选项面板里的一项：换的是哪个选项、换成什么
        let option = (view.panel.as_ref()).and_then(|panel| {
            let at = panel.options.iter().find(|one| {
                (choice.strip_prefix("p:")).is_some_and(|label| label == panel_label(one))
            })?;
            Some((panel.id.clone(), at.id.clone()))
        });
        // 这一句是替人换选项时程序再问的：答完由 kuaid 收尾，中间的画面不给人看
        let mine = {
            let mut core = self.core();
            let mine = core.pending.take();
            core.driving = mine.is_some() || option.is_some();
            mine
        };
        let done = (self.choose(&session, &plugin, &view, choice))
            .and_then(|after| self.settle(&session, &plugin, mine, declined, &after));
        let asked = self.shown();
        done?;
        if let Some((id, value)) = option {
            // 程序再问一句的，答了才知道换没换成
            match asked {
                true => self.core().pending = Some((id, value)),
                false => self.picked(&id, &value),
            }
        }
        self.nudge();
        Ok(())
    }

    /// 按屏幕上那个提问的一项，等它消失，给之后的那一屏。
    fn choose(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        choice: &str,
    ) -> Result<View> {
        let asked = &view.ask;
        let found = (asked.choices.iter())
            .find(|one| one.id == choice)
            .ok_or_else(|| anyhow!(tr("未找到该选项")))?;
        let mark = match (found.key.is_empty(), &asked.nav) {
            (false, _) => {
                session.keys(std::slice::from_ref(&found.key))?;
                asked.mark.clone()
            }
            // 没有自己的键：挪到它再确认。确认的键照挪到以后那一屏写的（指着不同的项可以不一样）
            (true, Some(nav)) => {
                let there = self.point(session, plugin, view, choice, nav)?;
                let nav = there.ask.nav.as_ref().unwrap_or(nav);
                session.keys(std::slice::from_ref(&nav.confirm))?;
                there.ask.mark
            }
            (true, None) => bail!(tr("该选项需在终端中操作")),
        };
        (self.judge(session, plugin, SHOWN, |view| {
            view.ask.state != Presence::Present || view.ask.mark != mark
        }))
        .ok_or_else(|| anyhow!(tr("未能确认已回答，请到终端查看")))
    }

    /// 答完替人换选项时程序再问的那一句（`mine` 是当时换的哪个选项、换成什么）：回到了那个面板是
    /// 没换成，把面板也关掉；回到输入框、选的又不是取消（`declined`），是换成了。
    fn settle(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        mine: Option<(String, String)>,
        declined: bool,
        after: &View,
    ) -> Result<()> {
        let Some((id, value)) = mine else {
            return Ok(());
        };
        if after.panel.as_ref().is_some_and(|panel| panel.id == id) {
            session.keys(&["esc".to_string()])?;
            self.judge(session, plugin, SHOWN, |view| view.panel.is_none());
        } else if after.screen == ScreenKind::Input && !declined {
            self.picked(&id, &value);
        }
        Ok(())
    }

    /// kuaid 自己写完了：屏幕上现在的样子给人看。返回程序是不是在问。
    fn shown(&self) -> bool {
        let mut core = self.core();
        core.driving = false;
        if let Some(view) = core.view.clone() {
            self.asking(&mut core, &view);
        }
        !core.ask_id.is_empty()
    }

    /// 把提问里指着的那一项挪到 `choice`：按一下看一眼，挪到了才回来，给那一屏。
    fn point(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        choice: &str,
        nav: &Nav,
    ) -> Result<View> {
        let unable = || anyhow!(tr("未能选中该选项，请切换到终端"));
        let mark = view.ask.mark.clone();
        // 面板的列表长时边挪边滚，看得见的几项会变，还是同一个
        let panel = view.panel.as_ref().map(|panel| panel.id.clone());
        let same = |view: &View| {
            view.ask.state == Presence::Present
                && (view.ask.mark == mark
                    || (panel.is_some()
                        && view.ask.nav.is_some()
                        && view.panel.as_ref().map(|panel| &panel.id) == panel.as_ref()))
        };
        let selected = |view: &View| {
            (view.ask.choices.iter())
                .find(|one| one.selected)
                .map(|one| one.id.clone())
        };
        let place = |view: &View, pick: &dyn Fn(&fr_plugin::proto::AskChoice) -> bool| {
            (view.ask.choices.iter())
                .filter(|one| one.key.is_empty())
                .position(pick)
        };
        let mut view = view.clone();
        for _ in 0..=view.ask.choices.len() {
            let want = place(&view, &|one| one.id == choice).ok_or_else(unable)?;
            let at = place(&view, &|one| one.selected).ok_or_else(unable)?;
            if at == want {
                return Ok(view);
            }
            let from = selected(&view);
            let key = match want > at {
                true => &nav.next,
                false => &nav.prev,
            };
            session.keys(std::slice::from_ref(key))?;
            view = (self.judge(session, plugin, SHOWN, |view| {
                !same(view) || selected(view) != from
            }))
            .ok_or_else(unable)?;
            if !same(&view) {
                bail!(tr("该提问已结束"));
            }
        }
        Err(unable())
    }

    /// `chat.set` 的模型、思考深度：程序给了轮换的键的照 [`Self::cycle`]；不然打开程序的选项面板，挪到
    /// `value`，按面板写的生效的键。程序再问一句
    /// 的（换模型要重读对话）照提问出到对话里，由人回答。
    pub fn set_option(&self, id: &str, value: &str) -> Result<()> {
        if self.by_plugin(&format!("option:{id}")) {
            let params = serde_json::json!({ "id": id, "value": value });
            self.plugin_act("option.set", params)?;
            self.picked(id, value);
            return Ok(());
        }
        let feature = self.default_act(&format!("option:{id}"))?;
        // 程序给了轮换的键的（没有面板）：按到状态行上是要的那个为止
        if let Some(key) = feature.cycle.clone() {
            let unable = || anyhow!(tr("未能更换，请切换到终端"));
            self.cycle(id, value, &key, &unable, &|| anyhow!(tr("未找到该选项")))?;
            self.picked(id, value);
            return Ok(());
        }
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        self.core().driving = true;
        let done = self.drive(&session, &plugin, &feature, id, value);
        // 换完程序再问一句的（换模型要重读对话）：这时才给人看，答了才知道换没换成
        let asked = self.shown();
        if done.is_ok() {
            match asked {
                true => self.core().pending = Some((id.to_string(), value.to_string())),
                false => self.picked(id, value),
            }
        }
        done
    }

    fn drive(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        feature: &Feature,
        id: &str,
        value: &str,
    ) -> Result<()> {
        let unable = || anyhow!(tr("未能更换，请切换到终端"));
        let open = feature.open.clone().ok_or_else(unable)?;
        let clear = (self.default_act("act.send").ok()).and_then(|feature| feature.clear);
        let view = (self.judge(session, plugin, JUDGE, |_| true))
            .ok_or_else(|| anyhow!(tr("尚未识别程序的界面，请切换到终端")))?;
        on_input(&view)?;
        if view.busy == Tri::Yes {
            bail!(tr("程序正在工作，请在本轮结束后更换"));
        }
        self.clear(session, plugin, view.draft, clear)?;
        self.enter(session, plugin, &open, false, None)?;
        // 要换的这个选项的面板：屏幕上开着的那个，或者它上面还能调的
        let shown = |view: &View| -> Option<Panel> {
            (view.panel.iter().chain(&view.panels))
                .find(|panel| panel.id == id)
                .cloned()
        };
        let pointed = |panel: &Panel| panel.options.iter().find(|one| one.pointed).cloned();
        // 面板开着就出错的：关掉再报（面板可能有几层，一层按一次，按到没有面板为止）
        let close = |err: anyhow::Error| {
            let mut last =
                (self.judge(session, plugin, JUDGE, |_| true)).and_then(|view| view.panel);
            for _ in 0..LAYERS {
                if session.keys(&["esc".to_string()]).is_err() {
                    break;
                }
                let after = self.judge(session, plugin, SHOWN, |view| view.panel != last);
                match after.map(|view| view.panel) {
                    // 回到了上一层
                    Some(Some(panel)) => last = Some(panel),
                    // 没有面板了；按了没变的不再按
                    Some(None) | None => break,
                }
            }
            err
        };
        // 开出来的先是别的选项的面板（先选模型、再选思考深度）：照指着的那一项确认，走过去
        let mut passed = 0;
        let mut panel = loop {
            let view = (self.judge(session, plugin, SHOWN, |view| view.panel.is_some()))
                .ok_or_else(unable)?;
            if let Some(found) = shown(&view) {
                break found;
            }
            let any = view.panel.ok_or_else(unable)?;
            if !feature.via.contains(&any.id) || passed > feature.via.len() {
                return Err(close(unable()));
            }
            passed += 1;
            session.keys(std::slice::from_ref(&any.apply))?;
            let gone = |view: &View| view.panel.as_ref().is_none_or(|panel| panel.id != any.id);
            if self.judge(session, plugin, SHOWN, gone).is_none() {
                return Err(close(unable()));
            }
        };
        // 挪到要的那一项。看得见的照位置挪；看不见的（列表长、还没滚到）一直往下，转回来了就是没有
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..WALK {
            let at = pointed(&panel).ok_or_else(|| close(unable()))?;
            if fits(&at, value) {
                session.keys(std::slice::from_ref(&panel.apply))?;
                // 这个面板没了就算按成了：接着问的别的（换了模型再选思考深度）由人回答
                (self.judge(session, plugin, SHOWN, |view| shown(view).is_none()))
                    .ok_or_else(unable)?;
                self.nudge();
                return Ok(());
            }
            // 这一层没有、指着的是进下一层的那一项（更多的值在里面）：进去接着找
            let here = panel.options.iter().any(|one| fits(one, value));
            if at.more && !here {
                session.keys(std::slice::from_ref(&panel.apply))?;
                let inner = self.judge(session, plugin, SHOWN, |view| {
                    shown(view).is_some_and(|next| next.options != panel.options)
                });
                panel = inner
                    .and_then(|view| shown(&view))
                    .ok_or_else(|| close(unable()))?;
                seen.clear();
                continue;
            }
            if seen.contains(&at.id) {
                break;
            }
            seen.push(at.id.clone());
            let place = |pick: &dyn Fn(&PanelOption) -> bool| panel.options.iter().position(pick);
            let back = match (place(&|one| fits(one, value)), place(&|one| one.pointed)) {
                (Some(want), Some(now)) => want < now,
                _ => false,
            };
            let key = match back {
                true => &panel.prev,
                false => &panel.next,
            };
            session.keys(std::slice::from_ref(key))?;
            let moved = self.judge(session, plugin, SHOWN, |view| {
                shown(view)
                    .is_none_or(|panel| pointed(&panel).map(|one| one.id) != Some(at.id.clone()))
            });
            // 按了不动：到头了
            let Some(next) = moved else {
                break;
            };
            panel = shown(&next).ok_or_else(|| close(unable()))?;
        }
        Err(close(anyhow!(tr("未找到该选项"))))
    }

    /// `chat.set` 的权限模式。程序给了轮换的键的：按到状态行上是 `mode` 为止，转了一圈没有的不再按；
    /// 开面板选的照 [`Self::set_option`]。
    pub fn set_mode(&self, mode: &str) -> Result<()> {
        if self.by_plugin("option:mode") {
            return self.set_option("mode", mode);
        }
        let feature = self.default_act("option:mode")?;
        let Some(key) = feature.cycle.clone() else {
            return self.set_option("mode", mode);
        };
        let unable = || anyhow!(tr("无法切换到该权限模式，请切换到终端"));
        self.cycle("mode", mode, &key, &unable, &unable)
    }

    /// 按轮换的键，按到状态行上的 `id`（`mode`、`effort`、`model`）是 `value` 为止；转了一圈没有的不再按
    /// （报 `missing`：这个模型没有这一档）。按了没反应的报 `unable`。
    fn cycle(
        &self,
        id: &str,
        value: &str,
        key: &str,
        unable: &dyn Fn() -> anyhow::Error,
        missing: &dyn Fn() -> anyhow::Error,
    ) -> Result<()> {
        let read = |view: &View| match id {
            "mode" => view.status.mode.clone(),
            "effort" => view.status.effort.clone(),
            _ => view.status.model.clone(),
        };
        let (session, plugin) = self.hands()?;
        let _acting = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        let mut view = (self.judge(&session, &plugin, JUDGE, |_| true))
            .ok_or_else(|| anyhow!(tr("尚未识别程序的界面，请切换到终端")))?;
        let mut seen: Vec<Option<String>> = Vec::new();
        loop {
            on_input(&view)?;
            let now = read(&view);
            if now.as_deref() == Some(value) {
                return Ok(());
            }
            if seen.contains(&now) || seen.len() >= CYCLE {
                return Err(missing());
            }
            seen.push(now.clone());
            session.keys(&[key.to_string()])?;
            view = (self.judge(&session, &plugin, SHOWN, |view| {
                view.screen != ScreenKind::Input || read(view) != now
            }))
            .ok_or_else(unable)?;
        }
    }

    /// 换成了：会话信息里先照换的写（记录里要等下一轮才有）。
    fn picked(&self, id: &str, value: &str) {
        {
            let mut core = self.core();
            match id {
                "model" => core.picked_model = Some((value.to_string(), core.info.model.clone())),
                "effort" => {
                    core.picked_effort = Some((value.to_string(), core.info.effort.clone()))
                }
                "mode" => core.picked_mode = Some((value.to_string(), core.info.mode.clone())),
                _ => {}
            }
        }
        self.sync();
    }

    /// 写过了：马上追读记录，接下来一阵子照干活时的间隔读。
    fn nudge(&self) {
        let mut core = self.core();
        core.records_at = None;
        core.active_at = Some(Instant::now());
    }
}
