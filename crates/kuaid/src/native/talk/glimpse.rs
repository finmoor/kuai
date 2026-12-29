//! 对话里答不了的框。插件说要到终端操作的，先照样子认一遍（[`fr_core::pick`]），认出一列选项就在对话里选；还认不出
//! 的，把终端里那一块画面给各端，人看着按键（[`Glimpse`]）。
//!
//! 有的框连插件也没看出来（画在输入框上方，输入框还在）：写进去的字输入框里一个也没有，就是键盘被它占着
//! （[`Stray`]）。

use anyhow::Result;
use fr_core::agent::{Ask, AskKind, Event, Glimpse, HIDE};
use fr_core::i18n::tr;
use fr_core::pick;
use fr_plugin::proto::{
    AskChoice, AskView, DraftState, Line, Nav, Presence, Screen, ScreenKind, Tri, View,
};

use super::{Core, Own, Talk, now_ms, partial, vague};
use crate::term::Session;

/// 界面一直认不出时给的那张卡片（[`Core::ask_mark`]）
const UNSEEN: &str = "unseen";
/// 画面最多这么多行；键盘被占着时，输入框往上看这么多行
const ROWS: usize = 60;
const ABOVE: usize = 14;
/// 照输入框上面最近的几行看占着键盘的框还在不在
const NEAR: usize = 6;

/// 话没交出去：键盘被一个没认出来的框占着。
#[derive(Debug)]
pub struct Held;

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("终端正在等待操作，消息未发送"))
    }
}

impl std::error::Error for Held {}

/// 键盘被输入框上方的东西占着。
#[derive(Debug, Clone)]
pub(super) struct Stray {
    /// 第几次
    n: u64,
    /// 输入框的上边在第几行
    top: usize,
    /// 它上面最近的几行：在第几行、[`bare`] 过的字
    near: Vec<(usize, String)>,
}

/// 挪指针、计时会变的都去掉。
fn bare(text: &str) -> String {
    (text.chars())
        .filter(|c| c.is_alphabetic() && !('\u{2500}'..='\u{28ff}').contains(c))
        .collect()
}

/// 输入框的上边在第几行：它上面的行插件都写在 `noise` 里，是从头起的一段。
fn box_top(view: &View, lines: &[Line]) -> usize {
    match view.noise.first() {
        Some([0, to]) => (usize::from(*to) + 1).min(lines.len()),
        _ => lines.len(),
    }
}

impl Stray {
    fn new(n: u64, view: &View, lines: &[Line]) -> Stray {
        let top = box_top(view, lines);
        let near = (lines[..top].iter().enumerate().rev())
            .map(|(at, line)| (at, bare(&line.text)))
            .filter(|(_, text)| text.chars().count() > 2)
            .take(NEAR)
            .collect();
        Stray { n, top, near }
    }

    /// 那个框关掉了：原来的几行不见了，剩下的挪了地方。
    fn gone(&self, view: &View, lines: &[Line]) -> bool {
        let top = box_top(view, lines);
        let now: Vec<String> = lines[..top].iter().map(|line| bare(&line.text)).collect();
        let left: Vec<bool> = (self.near.iter())
            .filter(|(_, text)| now.contains(text))
            .map(|(at, text)| now.get(*at) == Some(text))
            .collect();
        left.len() < self.near.len() && (top != self.top || !left.iter().all(|same| *same))
            || left.is_empty()
    }

    /// 把 `view`（认成了输入框）改成一个要到终端操作的框。
    fn cover(&self, view: &mut View, lines: &[Line]) {
        let top = box_top(view, lines);
        let from = top.saturating_sub(ABOVE);
        view.noise = match from {
            0 => Vec::new(),
            from => vec![[0, from as u16 - 1]],
        };
        view.screen = ScreenKind::Terminal;
        view.can_send = false;
        view.ask = AskView {
            state: Presence::Present,
            mark: format!("stray:{}", self.n),
            kind: "dialog".into(),
            complete: true,
            choices: vec![AskChoice {
                id: HIDE.into(),
                kind: "cancel".into(),
                ..AskChoice::default()
            }],
            ..AskView::default()
        };
    }
}

/// 屏幕上的框从第几行到第几行（不含）：不在 `noise` 开头、末尾那两段里的，去掉两头的空行。
fn area(view: &View, lines: &[Line]) -> (usize, usize) {
    let blank = |at: &usize| lines[*at].text.trim().is_empty();
    let from = match view.noise.first() {
        Some([0, to]) => usize::from(*to) + 1,
        _ => 0,
    };
    let to = match view.noise.last() {
        Some([from, to]) if usize::from(*to) + 1 >= lines.len() && *from > 0 => (*from).into(),
        _ => lines.len(),
    };
    let to = (0..to.min(lines.len())).rev().find(|at| !blank(at));
    let to = to.map_or(0, |last| last + 1);
    let from = (from..to).find(|at| !blank(at)).unwrap_or(to);
    (from.max(to.saturating_sub(ROWS)), to)
}

/// 插件只说是个框、连界面都没认出来的：里面是一列选项就出成选项。
pub(in crate::native) fn sort(view: &mut View, screen: &Screen) {
    let unseen = view.screen == ScreenKind::Unknown && view.ask.state == Presence::Unknown;
    let plain = vague(view) && view.panel.is_none() && !view.ask.mark.is_empty();
    if !(unseen || plain) || partial(view) {
        return;
    }
    let (from, to) = area(view, &screen.lines);
    let rows: Vec<&str> = (screen.lines[from..to].iter())
        .map(|line| line.text.as_str())
        .collect();
    let Some(found) = pick::list(&rows) else {
        return;
    };
    let mut choices: Vec<AskChoice> = (found.options.iter().enumerate())
        .map(|(at, option)| AskChoice {
            id: format!("o{}", at + 1),
            kind: "other".into(),
            label: option.label.clone(),
            hint: option.hint.clone(),
            selected: option.pointed,
            current: option.current,
            ..AskChoice::default()
        })
        .collect();
    let cancel = (view.ask.choices.iter()).find(|one| one.kind == "cancel" && !one.key.is_empty());
    match cancel {
        Some(cancel) => choices.push(cancel.clone()),
        None if found.esc => choices.push(AskChoice {
            id: "cancel".into(),
            kind: "cancel".into(),
            key: "esc".into(),
            ..AskChoice::default()
        }),
        None => {}
    }
    // 指着哪项不算，字变了是另一个
    let mut mark = format!("pick:{}|{}", found.title, found.detail);
    for option in &found.options {
        mark.push('|');
        mark.push_str(&option.label);
    }
    let title = match found.title.is_empty() {
        true => std::mem::take(&mut view.ask.title),
        false => found.title,
    };
    view.screen = ScreenKind::Ask;
    view.can_send = false;
    if view.busy == Tri::Unknown {
        view.busy = Tri::No;
    }
    view.ask = AskView {
        state: Presence::Present,
        mark,
        kind: "menu".into(),
        title,
        detail: found.detail,
        complete: true,
        opened: view.ask.opened,
        choices,
        nav: Some(Nav {
            prev: "up".into(),
            next: "down".into(),
            confirm: "enter".into(),
            ..Nav::default()
        }),
        ..AskView::default()
    };
}

/// 给人看着按键的那一块画面；不用给的是 None。
pub(super) fn shown(session: &Session, view: &View, lines: &[Line]) -> Option<Box<Glimpse>> {
    if !(vague(view) || view.screen == ScreenKind::Unknown) {
        return None;
    }
    let rule = |text: &str| {
        let text = text.trim();
        !text.is_empty() && text.chars().all(|c| matches!(c, '─' | '━' | '▔' | '═'))
    };
    let (mut from, mut to) = area(view, lines);
    while from < to && (rule(&lines[from].text) || lines[from].text.trim().is_empty()) {
        from += 1;
    }
    while from < to && lines[to - 1].text.trim().is_empty() {
        to -= 1;
    }
    if from >= to {
        return None;
    }
    let text: Vec<&str> = lines[from..to]
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    // 各行一起缩进的那几格不要
    let lead = (text.iter())
        .filter(|row| !row.trim().is_empty())
        .map(|row| row.len() - row.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let mut rows = session.glimpse(from, to);
    let mut columns = 0;
    for row in &mut rows {
        let mut cut = lead;
        for span in row.iter_mut() {
            let blank = span.text.len() - span.text.trim_start_matches(' ').len();
            let take = blank.min(cut);
            span.text.drain(..take);
            cut -= take;
            if cut == 0 || !span.text.is_empty() {
                break;
            }
        }
        row.retain(|span| !span.text.is_empty());
        let wide = row
            .iter()
            .map(|span| fr_core::term_text::cells(&span.text))
            .sum();
        columns = columns.max(wide);
    }
    Some(Box::new(Glimpse {
        columns: columns as u16,
        rows,
        keys: pick::keys(&text),
        guess: false,
    }))
}

impl Core {
    /// 手上的提问是照画面按键的那种：画面变了就换掉。
    pub(super) fn repaint(&mut self) {
        let screen = self.painted();
        let old = self.state.asks.iter().find(|ask| ask.id == self.ask_id);
        let Some(old) = old.filter(|ask| ask.screen.is_some() && ask.screen != screen) else {
            return;
        };
        if screen.is_some() {
            let new = Ask {
                screen,
                ..old.clone()
            };
            self.emit(vec![Event::Ask(Box::new(new))]);
        }
    }

    /// 手上的提问该带的画面。
    fn painted(&self) -> Option<Box<Glimpse>> {
        let mut screen = self.glimpse.clone()?;
        screen.guess = self.blank();
        Some(screen)
    }

    /// 手上的是「界面认不出」的那一张。
    pub(super) fn blank(&self) -> bool {
        !self.ask_id.is_empty() && self.ask_mark == UNSEEN
    }

    /// 界面一直认不出：给一张照画面按键的卡片。不算在等人，不提醒。
    pub(super) fn unseen_card(&mut self) {
        if !self.ask_id.is_empty() || self.driving || self.half || self.glimpse.is_none() {
            return;
        }
        self.asks += 1;
        self.ask_id = format!("q{}", self.asks);
        self.ask_mark = UNSEEN.into();
        self.own = Some(Own {
            ask: self.ask_id.clone(),
            at: now_ms(),
            sure: true,
        });
        let ask = Ask {
            id: self.ask_id.clone(),
            item: String::new(),
            what: None,
            later: false,
            screen: self.painted(),
            kind: AskKind::Approve {
                title: String::new(),
                detail: String::new(),
                choices: Vec::new(),
                custom: true,
                terminal: true,
                code: false,
                row: false,
            },
        };
        self.emit(vec![Event::Ask(Box::new(ask))]);
    }
}

impl Talk {
    /// 键盘还被占着的，`view` 改成那个框。
    pub(super) fn stray(&self, view: &mut View, lines: &[Line]) {
        let mut core = self.core();
        let Some(stray) = &core.stray else {
            return;
        };
        match view.screen {
            ScreenKind::Input if !stray.gone(view, lines) => stray.cover(view, lines),
            // 画到一半
            ScreenKind::Unknown | ScreenKind::Starting => {}
            _ => core.stray = None,
        }
    }

    /// 写进去的话没看到（[`super::act`] 的 `Missed`）：输入框好好的、里面一个字也没有，就是键盘被占着。
    pub(super) fn held(&self, session: &Session) -> bool {
        {
            let mut core = self.core();
            let Some(view) = core.view.clone() else {
                return false;
            };
            let empty = view.screen == ScreenKind::Input && view.draft.state == DraftState::Empty;
            // 问程序的服务的，屏幕上看不出
            if !empty || core.tracker.lines.is_empty() || view.noise.is_empty() {
                return false;
            }
            core.strays += 1;
            let stray = Stray::new(core.strays, &view, &core.tracker.lines);
            if stray.near.is_empty() {
                return false;
            }
            core.stray = Some(stray);
            core.view_rev = 0;
        }
        crate::daemon::log(&format!("{}：写进去的话被别的东西收走了", session.id));
        self.nudge();
        true
    }

    /// 再试一次：先当键盘没被占着。
    pub(super) fn release(&self) {
        let mut core = self.core();
        if core.stray.take().is_some() {
            core.view_rev = 0;
        }
    }

    /// 收起键盘被占着的那张卡片。`true`：做了。
    pub(super) fn hide(&self, ask: &str, choice: &str) -> bool {
        let mine = {
            let core = self.core();
            choice == HIDE && core.ask_id == ask && core.stray.is_some()
        };
        if mine {
            self.release();
            self.core().dismiss();
            self.nudge();
        }
        mine
    }

    /// 照着画面按键、输入文字（[`Ask::screen`]）。那个框已经不在的什么也不写：键会落进输入框。
    pub fn touch(&self, ask: &str, keys: &[String], text: &str) -> Result<()> {
        for key in keys {
            fr_core::keys::parse(key)?;
        }
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        let view = self.now(&session, &plugin);
        {
            let core = self.core();
            let same = match &view {
                Some(view) if view.ask.state == Presence::Present => core.ask_mark == view.ask.mark,
                Some(view) => core.blank() && view.screen == ScreenKind::Unknown,
                None => core.blank(),
            };
            if core.ask_id != ask || !same {
                return Ok(());
            }
        }
        // 接着冒出来的是人自己按出来的
        self.spoken();
        if !text.is_empty() {
            session.send(text, true, false);
        }
        session.keys(keys)?;
        self.nudge();
        Ok(())
    }
}
