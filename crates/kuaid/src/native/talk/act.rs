//! 往终端里写的动作：发话、打断、回答、换选项。用协议里的「默认做法」：kuaid 照手上成立的判断写键，写以前再
//! 看一眼屏幕还是不是那样（[`Talk::still`]），写完看结果，对不上就停下、请人到终端看。一个终端一次只做一个动作。
//!
//! 对话框和终端的输入框不同步。发话时终端输入框里有没发的字：清掉再发。

use std::hash::{Hash, Hasher};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_core::agent::{Choice, ChoiceKind, Status, SubTalk, TIER_STANDARD};
use fr_core::i18n::tr;
use fr_core::term_text::strip_images;
use fr_core::tf;
use fr_plugin::manifest::{By, Feature, Group, Os};
use fr_plugin::proto::{
    ActAnswer, ActInterrupt, ActPush, ActSend, AskChoice, At, Draft, DraftState, LaterPage, Mate,
    Mates, Nav, OptionSet, Panel, PanelOption, Presence, ScreenKind, Tri, View,
};
use fr_plugin::version::Version;
use unicode_normalization::UnicodeNormalization as _;

mod aside;
mod later;
pub(super) use aside::Kept;
pub(super) use later::Listed;

use super::super::images::{is_path, split};
use super::{Core, Talk, now_ms};
use crate::native::running::{InUse, Running};
use crate::sync::LockExt as _;
use crate::term::{Session, Stretch, Writing};

/// 等一个成立的判断最多这么久
const JUDGE: Duration = Duration::from_millis(1500);
/// 写了以后，屏幕动过、又这么久没再动，还不是要的样子：再等也不会是
const SHOWN: Duration = Duration::from_secs(3);
/// 写了以后屏幕一直没动（电脑忙，程序要好一会儿才画出来）最多等这么久
const SLOW: Duration = match cfg!(test) {
    true => Duration::from_secs(6),
    false => Duration::from_secs(15),
};
const POLL: Duration = Duration::from_millis(40);
/// 打断要连着按几个键的，两下之间隔这么久：挨着的两个 Esc 会当成一个组合键
const PRESS_GAP: Duration = Duration::from_millis(300);
/// 关面板的键按下去，等小 mod 写下来（它隔 0.7 秒写一次）最多这么久；没关成的光标再往下走一站
const PANE_WAIT: Duration = Duration::from_millis(1800);
const PANE_ROUNDS: usize = 2;
/// 打断的键按完一遍，等程序停下来这么久；还在工作的再按一遍，一共 [`STOP_ROUNDS`] 遍
const STOP_WAIT: Duration = match cfg!(test) {
    true => Duration::from_millis(400),
    false => Duration::from_millis(2500),
};
const STOP_ROUNDS: usize = 3;
/// 字打完、屏幕上看到了，再等这么久才按回车。Windows 上的 Codex 收不到「这是粘贴」的记号，靠字来得快认：最后
/// 一个字以后 120 毫秒里的回车当成内容里的换行，话就留在框里发不出去
const TYPED: Duration = Duration::from_millis(200);
/// 电脑忙时等了 [`TYPED`] 也可能当成换行：看到框里多出空行再按，最多按几次
const ENTERS: usize = 4;
/// 关对话框最多按几次；屏幕动过、又这么久没再动还开着的，再按一次
const CLOSES: usize = 3;
const CLOSED: Duration = Duration::from_millis(1200);
/// 清输入框：最多几轮、一轮最多按几次
const CLEAR_ROUNDS: usize = 4;
const CLEAR_PRESSES: usize = 120;
/// 轮着换的选项最多按几次
const CYCLE: usize = 8;
/// 状态行窄得没写着是哪一档的，改到这么宽看（见 [`Talk::widen`]）
const WIDE: u16 = 120;
/// 程序起来不到这么久的，轮换里没有要换的那种时过一会儿再找
const FRESH: Duration = match cfg!(test) {
    true => Duration::ZERO,
    false => Duration::from_secs(8),
};
/// 几档读成一样的（[`Talk::cycle`]）：按了以后屏幕动过、又这么久没再动就算过了一档
const PASSED: Duration = Duration::from_millis(600);
/// 面板里最多挪几次（列表长了要滚）
const WALK: usize = 64;
/// 面板最多几层（出错时一层按一次 Esc）
const LAYERS: usize = 6;
/// 比这矮的屏幕上，选项的面板画不全
const CRAMPED: u16 = 24;
/// 程序的满意度调查收的几个数字，全角的也算。
const RATES: [char; 8] = ['0', '1', '2', '3', '０', '１', '２', '３'];
/// 「完全访问」的编号
const FULL: &str = "full";
/// 只做计划，不改文件
const PLAN: &str = "plan";

/// 看清了程序停在哪。
fn known(view: &View) -> bool {
    match view.screen {
        ScreenKind::Unknown | ScreenKind::Starting => false,
        ScreenKind::Ask => view.ask.state != Presence::Unknown,
        ScreenKind::Input | ScreenKind::Terminal => true,
    }
}

impl Core {
    /// 子会话 `sub` 里排着的话。
    pub(super) fn side_queue(&mut self, sub: &str) -> &mut super::queue::Queue {
        &mut self.side_said.entry(sub.to_string()).or_default().0
    }

    /// 子会话 `sub` 的对话里最后一句用户的话的编号。
    fn side_last(&self, sub: &str) -> String {
        (self.side_said.get(sub)).map_or(String::new(), |(_, last)| last.clone())
    }

    /// 手上的判断还成立的话给它：从它依据的那一屏到现在，它依据的行没变过。
    fn standing(&self) -> Option<&View> {
        (self.view.as_ref()).filter(|_| !self.moved(self.view_rev))
    }

    /// 从第 `rev` 屏到现在，判断依据的行变过没有（转圈、计时的那几行不算）。
    fn moved(&self, rev: u64) -> bool {
        let noise = self.view.as_ref().map(|view| view.noise.as_slice());
        self.tracker.moved(rev, noise.unwrap_or_default())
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
    // 滑条开着时指着的就是现在这一档，没有别的记号
    let marked = panel.options.iter().any(|one| one.current);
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
        hint: option.hint.clone(),
        current: match marked {
            true => option.current,
            false => panel.id == "effort" && option.pointed,
        },
        ..AskChoice::default()
    });
    ask.choices.splice(0..0, choices);
    ask.nav = Some(Nav {
        prev: panel.prev.clone(),
        next: panel.next.clone(),
        confirm: panel.apply.clone(),
        ..Nav::default()
    });
    view.screen = ScreenKind::Ask;
}

/// 确认计划：全文换成程序存的那个文件（屏幕上的折过行、去掉了 Markdown 的记号）。文件对不上屏幕上看得见
/// 的那几行的不用；屏幕上又没读全的，只好请人到终端。
pub(super) fn planned(view: &mut View) {
    if view.ask.kind != "plan" {
        return;
    }
    let bare = |text: &str| -> String { text.chars().filter(|c| c.is_alphanumeric()).collect() };
    let file = plan_text(&view.ask.file).filter(|text| {
        let whole = bare(text);
        let seen: Vec<String> = (view.ask.body.iter().map(|line| bare(line)))
            .filter(|line| !line.is_empty())
            .collect();
        // 链接、宽的表格画出来和原文不一样：大半对得上就是它
        let found = (seen.iter().filter(|line| whole.contains(line.as_str()))).count();
        found > 0 && found * 2 >= seen.len()
    });
    match file {
        Some(text) => {
            view.ask.body = text.trim_end().lines().map(str::to_string).collect();
            view.ask.complete = true;
        }
        None if !view.ask.complete => {
            view.ask.kind = "dialog".into();
            view.ask.complete = true;
            (view.ask.choices).retain(|choice| choice.kind == "deny");
            for choice in &mut view.ask.choices {
                choice.kind = "cancel".into();
            }
            return;
        }
        None => {}
    }
    // 在终端里用编辑器改过计划的是另一个提问：看到的和批准的要是同一份
    let mut hash = std::hash::DefaultHasher::new();
    bare(&view.ask.body.concat()).hash(&mut hash);
    view.ask.mark.push_str(&format!(":{:x}", hash.finish()));
}

/// 读计划的文件：完整路径，或 `~/` 开头的。
fn plan_text(path: &str) -> Option<String> {
    const MOST: u64 = 1 << 20;
    let file = match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => std::path::Path::new(&fr_core::dir::home()).join(rest),
        None => std::path::PathBuf::from(path),
    };
    let meta = std::fs::metadata(&file).ok()?;
    (file.is_absolute() && meta.is_file() && meta.len() <= MOST)
        .then(|| std::fs::read_to_string(&file).ok())?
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

/// 框里就是交的这一句：读全了的比字（[`plain`]），屏幕上会走样的（[`tangled`]）只比大半（[`mostly`]）；放不下、只看
/// 得见一截的，要是这一句的末尾；折成摘要的比行数、字数（空白的个数各家算法不同，不计较）。
fn same(draft: &Draft, text: &str) -> bool {
    match draft.state {
        DraftState::Text => {
            plain(&draft.text) == plain(text)
                || tangled(text) && mostly(&base(&draft.text), &base(text))
        }
        DraftState::Partial => {
            let seen = plain(&draft.text);
            !seen.is_empty() && plain(text).ends_with(&seen)
        }
        DraftState::Folded => {
            let blank = text.chars().filter(|c| c.is_whitespace()).count() as u64;
            let (lines, chars) = (text.lines().count() as u64, text.chars().count() as u64);
            draft.lines.is_none_or(|told| told == lines)
                && draft.chars.is_none_or(|told| told + blank >= chars)
        }
        _ => false,
    }
}

/// 停着，原来空着的框里放回了排着的那几句（`waiting`）：依次都在。会走样的字不比；放不下、折起来了的，有字就算。
fn held(view: &View, waiting: &[String]) -> bool {
    if view.screen != ScreenKind::Input || view.busy == Tri::Yes {
        return false;
    }
    match view.draft.state {
        DraftState::Text => {
            let shown = plain(&view.draft.text);
            let mut rest = shown.as_str();
            (waiting.iter().filter(|text| !tangled(text))).all(|text| {
                let text = plain(text);
                let Some(at) = rest.find(&text) else {
                    return false;
                };
                rest = &rest[at + text.len()..];
                true
            })
        }
        DraftState::Partial | DraftState::Folded => true,
        _ => false,
    }
}

/// 输入框里该有的：这句话，附着几张图。
struct Filled {
    text: String,
    images: usize,
}

impl Filled {
    /// 框里就是它。附着的图在框里是记号（`[Image #1]`），插件数好了的不在字里；话里自己写着这样的字的，也当记号数。
    fn is(&self, draft: &Draft) -> bool {
        let (text, marks) = strip_images(&draft.text);
        let draft = Draft {
            text,
            images: draft.images + marks,
            ..draft.clone()
        };
        let (bare, marks) = strip_images(&self.text);
        let none = draft.images > 0 && draft.text.trim().is_empty();
        let count = |want: usize| match draft.state {
            // 只看得见一截的，话里写着的记号不一定看得见；附的图跟在话后面，看得见话就都看得见
            DraftState::Partial if none => draft.images <= want,
            DraftState::Partial => (self.images..=want).contains(&draft.images),
            _ => draft.images == want,
        };
        let words = |text: &str| same(&draft, text) || none && draft.state == DraftState::Partial;
        // 整句就是一个图片路径的，程序自己把它换成附件，或者加上引号
        let path = || {
            let quoted = draft.text.trim().trim_matches(['"', '\'']);
            is_path(&self.text)
                && (none && count(self.images + 1)
                    || count(self.images) && plain(quoted) == plain(self.text.trim()))
        };
        count(marks + self.images) && words(&bare) || path()
    }

    /// 是一字不差地对上的。只看得见一截的、会走样的字，没打完也可能对得上（见 [`same`]）。
    fn sure(&self, draft: &Draft) -> bool {
        match draft.state {
            DraftState::Partial => false,
            DraftState::Text => {
                let bare = |text: &str| plain(&strip_images(text).0);
                !tangled(&self.text) || bare(&draft.text) == bare(&self.text)
            }
            _ => true,
        }
    }
}

/// 比字时只看这些：不算空白（折行、缩进各家画法不同）；分开写的声调、浊点先合成一个字（有的程序会合），叠在字上的
/// 附加字符有的程序、ConPTY 不画；表情占几格程序和终端算得不一样，挨着的会互相盖掉。
fn plain(text: &str) -> String {
    text.nfc().filter(|&c| counts(c)).collect()
}

/// 同 [`plain`]，合成的字拆开、只留打底的那个：叠在上面的可能没画出来，`か` 加浊点剩下 `か`。
fn base(text: &str) -> String {
    text.nfd().filter(|&c| counts(c)).collect()
}

fn counts(c: char) -> bool {
    !c.is_whitespace() && fr_core::term_text::width(c) > 0 && !emoji(c)
}

fn emoji(c: char) -> bool {
    matches!(c as u32,
        0x2190..=0x21ff | 0x2300..=0x23ff | 0x25a0..=0x27bf | 0x2b00..=0x2bff | 0x1f000..=0x1fbff)
}

/// 里面有屏幕上会走样的字：表情和叠在别的字上的（泰文、印地文的元音等），程序和终端算的格数不一样，旁边的字会被
/// 盖掉几个；从右往左写的（希伯来文、阿拉伯文），有的程序自己倒过来画。
fn tangled(text: &str) -> bool {
    let backward = |c: char| matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff);
    text.chars().any(|c| {
        let stacked = !c.is_control() && fr_core::term_text::width(c) == 0;
        stacked || emoji(c) || backward(c)
    })
}

/// `shown` 里的每个字 `whole` 里都有，合起来不少于它的一半，不看先后。
fn mostly(shown: &str, whole: &str) -> bool {
    let mut left = std::collections::HashMap::<char, usize>::new();
    whole.chars().for_each(|c| *left.entry(c).or_default() += 1);
    let known = shown.chars().all(|c| match left.get_mut(&c) {
        Some(count) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    });
    known && shown.chars().count() * 2 >= whole.chars().count()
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

/// 现在做不了、什么都没交给程序（最多有写进输入框还没回车的字）：屏幕上不是输入框（界面没认出来、在问别的），
/// 要写的时候屏幕变了。过一会儿可以原样再试。
#[derive(Debug)]
pub struct NotReady {
    text: String,
    /// 界面没认出来（不是程序在问别的、开着菜单）
    unseen: bool,
}

impl std::fmt::Display for NotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for NotReady {}

fn not_ready(text: &str) -> anyhow::Error {
    NotReady {
        text: text.to_string(),
        unseen: false,
    }
    .into()
}

fn not_seen() -> anyhow::Error {
    NotReady {
        text: tr("尚未识别程序的界面，请切换到终端").to_string(),
        unseen: true,
    }
    .into()
}

/// 要写的时候屏幕已经不是照着判断的那一屏了：`was` 是那时的，`now` 是现在的（没看清是 None）。
fn changed(was: &View, now: Option<&View>) -> anyhow::Error {
    let asking = |view: &View| view.ask.state == Presence::Present;
    not_ready(match now.is_some_and(asking) && !asking(was) {
        true => tr("程序正在等待回答"),
        false => tr("终端中的内容已变化，请重试"),
    })
}

/// 开着的那一题（[`later`]）。
fn page(view: &View) -> Option<&LaterPage> {
    view.later.as_ref()?.page.as_ref()
}

/// 两次判断说的是不是同一个样子，照着 `a` 按的键在 `b` 上按意思一样：哪种界面、哪个提问、指着勾着哪几项、框里的
/// 字、开着的面板、状态行上写的。在不在干活、干了多久这些一直在变的不比。
fn alike(a: &View, b: &View) -> bool {
    let choices = |view: &View| -> Vec<(String, bool, bool, String)> {
        (view.ask.choices.iter())
            .map(|one| {
                let own = match one.kind == "text" {
                    true => one.label.clone(),
                    false => String::new(),
                };
                (one.id.clone(), one.selected, one.checked, own)
            })
            .collect()
    };
    a.screen == b.screen
        && (a.ask.state, &a.ask.mark) == (b.ask.state, &b.ask.mark)
        && choices(a) == choices(b)
        && a.draft == b.draft
        && a.panel == b.panel
        && a.leave == b.leave
        && page(a) == page(b)
        && a.status == b.status
        && a.visiting() == b.visiting()
}

/// 底下的列表里哪一行是 `want`（没给是主对话）。`subs` 是在跑的几个，先派的在前：名字、标题都一样的有几个时，照先后对。
fn mate_of(mates: &Mates, want: Option<&SubTalk>, subs: &[SubTalk]) -> Result<usize> {
    let gone = || unsure(tr("终端中没有列出此子任务，请切换到终端"));
    let Some(want) = want else {
        return mates.rows.iter().position(|one| one.main).ok_or_else(gone);
    };
    // 窄的窗口里名字、标题截断了，末尾是 `…`
    let same = |shown: &str, whole: &str| match shown.strip_suffix('…') {
        Some(head) => plain(whole).starts_with(&plain(head)),
        None => plain(shown) == plain(whole),
    };
    let fits = |row: &Mate| {
        !row.main
            && same(&row.title, &want.title)
            && (want.name.is_empty() || same(&row.name, &want.name))
    };
    let found: Vec<usize> = (mates.rows.iter().enumerate())
        .filter(|(_, row)| fits(row))
        .map(|(at, _)| at)
        .collect();
    let twins: Vec<&SubTalk> = (subs.iter())
        .filter(|one| (&one.name, &one.title) == (&want.name, &want.title))
        .collect();
    let nth = twins.iter().position(|one| one.id == want.id).unwrap_or(0);
    match found.len() {
        0 => Err(gone()),
        1 if twins.len() <= 1 => Ok(found[0]),
        count if count == twins.len() => Ok(found[nth]),
        _ => Err(unsure(tr("有多个同名的子任务，请切换到终端"))),
    }
}

/// 从权限模式 `now` 照先后 `order` 一下一下按到 `want`，途中经不经过「完全访问」。现在是哪种看不出的当成经过；
/// 这个会话有没有「完全访问」看不出，也当成有。
fn crosses(order: &[String], now: Option<&str>, want: &str) -> bool {
    let place = |id: &str| order.iter().position(|one| one == id);
    let Some(full) = place(FULL).filter(|_| ![Some(want), now].contains(&Some(FULL))) else {
        return false;
    };
    let (Some(from), Some(to)) = (now.and_then(place), place(want)) else {
        return true;
    };
    let steps = |at: usize| (at + order.len() - from) % order.len();
    steps(full) < steps(to)
}

/// 怪做「画面和操作」组的插件：没认出来、按了没反应。换一个插件可能就行。
#[derive(Debug)]
struct Unsure(String);

impl std::fmt::Display for Unsure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsure {}

fn unsure(text: &str) -> anyhow::Error {
    Unsure(text.to_string()).into()
}

/// 字写进去了，框里没看到这一句。没按回车，清掉可以再写一次。
#[derive(Debug)]
struct Missed;

impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("未能确认内容已输入，请到终端查看"))
    }
}

impl std::error::Error for Missed {}

/// 轮换里没有要换的那种权限模式。
#[derive(Debug)]
struct Absent;

impl std::fmt::Display for Absent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("当前会话无法切换到该权限模式，需在启动会话时选择"))
    }
}

impl std::error::Error for Absent {}

/// 状态行上写着 `now` 的，实际是哪种：以「完全访问」启动的（`loose`）在「规划」里也不问。
fn acts_as(now: &str, loose: bool) -> &str {
    match loose && now == PLAN {
        true => FULL,
        false => now,
    }
}

/// 起来时比选的权限模式宽松：写给人看的原因。
fn started_as(now: &str, want: &str) -> String {
    let name = |id: &str| tr(fr_core::agent_view::mode_text(id).map_or("", |mode| mode.name));
    tf!(
        "程序以「{now}」启动，所选的「{want}」未生效。请检查预设的命令、脚本或别名是否写有跳过确认的参数。",
        now = name(now),
        want = name(want)
    )
}

/// 这个错怪做「画面和操作」组的插件。
pub fn blamed(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Unsure>().is_some()
        || err.downcast_ref::<Missed>().is_some()
        || (err.downcast_ref::<NotReady>()).is_some_and(|err| err.unseen)
}

/// 按了回车，框里还是这句、末尾多出空行：程序当成内容里的换行了（见 [`TYPED`]）。`before` 是按之前的样子。
fn broke(now: &View, before: &View, want: &Filled) -> bool {
    let blank = |view: &View| {
        let text = &view.draft.text;
        text.len() - text.trim_end_matches('\n').len()
    };
    let shown = matches!(now.draft.state, DraftState::Text | DraftState::Partial);
    now.screen == ScreenKind::Input && shown && want.is(&now.draft) && blank(now) > blank(before)
}

/// 屏幕上是输入框、没在问。
fn on_input(view: &View) -> Result<()> {
    match (view.screen, view.ask.state) {
        (ScreenKind::Input, Presence::None) if view.can_send => Ok(()),
        (ScreenKind::Ask, _) => Err(not_ready(tr("程序正在等待回答"))),
        (ScreenKind::Unknown | ScreenKind::Starting, _) => Err(not_seen()),
        _ => Err(not_ready(tr("终端中有菜单或对话框，请切换到终端操作"))),
    }
}

impl Talk {
    /// 这个动作用默认做法的话给它的声明；没声明、要插件自己做的（还没接）都不做。
    fn default_act(&self, id: &str) -> Result<Feature> {
        (self.feature(&self.core(), id))
            .filter(|feature| feature.by == By::Default)
            .ok_or_else(|| unsure(tr("该程序暂不支持在对话中操作，请切换到终端")))
    }

    /// 能不能「立即发送」：清单里写着的，或者 `view` 说了现在按什么键。写了不做的不算。
    pub(super) fn can_push(&self, core: &Core, view: Option<&View>) -> bool {
        match self.feature(core, "act.push") {
            Some(feature) => feature.by != By::None,
            None => view.is_some_and(|view| !view.push.is_empty()),
        }
    }

    fn feature(&self, core: &Core, id: &str) -> Option<Feature> {
        let version = core.version.as_deref().and_then(Version::parse);
        (self
            .plugins
            .pick(self.program.id, Group::Screen, version.as_ref()))
        .and_then(|manifest| {
            (manifest.feature(Group::Screen, id, version.as_ref(), Os::here())).cloned()
        })
    }

    /// 这个动作清单里写的是插件自己做（它自己往终端里写，或交给程序的服务）。
    pub(super) fn by_plugin(&self, id: &str) -> bool {
        (self.feature(&self.core(), id)).is_some_and(|feature| feature.by == By::Plugin)
    }

    /// 交给插件做一个动作（`ask` 照现在这次运行的 `at` 写参数）。做完马上重新问状态、追读记录。
    fn plugin_act<P: serde::Serialize>(
        &self,
        method: &str,
        ask: impl FnOnce(At) -> P,
    ) -> Result<()> {
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        let params = ask(self.at(&self.core(), Group::Screen));
        let _: serde_json::Value =
            (plugin.call(method, &params)).map_err(|err| unsure(&err.said()))?;
        self.core().view_at = None;
        self.nudge();
        Ok(())
    }

    pub(super) fn hands(&self) -> Result<(Arc<Session>, InUse)> {
        let session = (self.session()).ok_or_else(|| anyhow!(tr("终端已结束")))?;
        let plugin = (self.plugin(Group::Screen, true)).map_err(|err| match err {
            Some(err) => unsure(&err.said()),
            None => unsure(tr("该程序暂不支持在对话中操作，请切换到终端")),
        })?;
        Ok((session, InUse::new(plugin)))
    }

    /// 一次只做一个往终端里写的动作；正要换程序的等着（见 [`Session::writing`]）。
    pub(super) fn acting(&self, session: &Session) -> (Option<Writing>, MutexGuard<'_, ()>) {
        let turn = self.acting.lock().unwrap_or_else(|e| e.into_inner());
        (session.writing(), turn)
    }

    /// 要接连做几个动作：中间不换程序。
    pub fn writing(&self) -> Option<Writing> {
        self.session()?.writing()
    }

    /// 人在对话里发话、回答、换选项：接着冒出来的菜单是他自己开的（见 [`super::OWN`]）。
    pub fn spoken(&self) {
        self.core().spoke = Some(Instant::now());
    }

    /// 说过话有一阵了。
    #[cfg(test)]
    pub fn hushed(&self) {
        self.core().spoke = None;
    }

    /// 停在输入框上才能操作（[`on_input`]）；盖着只给人看的一屏（[`View::leave`]）、人自己开着面板
    /// （`/usage`、`/model`）的先关掉。
    fn at_input(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        mut view: View,
    ) -> Result<View> {
        // 可能有几层（翻看对话时又在找字），一层按一次
        for _ in 0..LAYERS {
            if view.leave.is_empty() {
                break;
            }
            let keys = view.leaves();
            // 刚关掉、还没重新画好的一屏认不出，或者认成别的，等它画好
            view = (self.press(session, plugin, &view, &keys, |next| {
                match next.leave.is_empty() {
                    true => matches!(next.screen, ScreenKind::Input | ScreenKind::Ask),
                    false => next.hint != view.hint,
                }
            })?)
            .ok_or_else(|| unsure(tr("终端中有菜单或对话框，请切换到终端操作")))?;
        }
        for _ in 0..LAYERS {
            let Some(close) = self.own_panel(&view) else {
                break;
            };
            self.choose(session, plugin, &view, &close)?;
            view = self.now(session, plugin).ok_or_else(not_seen)?;
        }
        on_input(&view)?;
        // 人在终端里正看着一个子任务：框里的字是发给它的，先换回主对话
        match view.away() {
            true => self.turn_to(session, plugin, view, None),
            false => Ok(view),
        }
    }

    /// 在输入框底下的列表里挪到子任务 `want`（没给是主对话），看它的、跟它说话。框里有几行字时挪不进列表。
    fn turn_to(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        mut view: View,
        want: Option<&SubTalk>,
    ) -> Result<View> {
        let unable = || unsure(tr("未能切换到子任务，请切换到终端"));
        for _ in 0..WALK {
            let subs = self.core().state.info.subs.clone();
            let mates = (view.mates.as_ref())
                .ok_or_else(|| unsure(tr("终端中没有列出此子任务，请切换到终端")))?;
            let at = mate_of(mates, want, &subs)?;
            if mates.rows[at].shown {
                return Ok(view);
            }
            let pointed = mates.rows.iter().position(|one| one.pointed);
            let nav = &mates.nav;
            let key = match pointed {
                Some(now) if now == at => &nav.confirm,
                Some(now) if now > at => &nav.prev,
                _ => &nav.next,
            };
            let places = |view: &View| -> Vec<(bool, bool)> {
                (view.mates.iter().flat_map(|mates| &mates.rows))
                    .map(|one| (one.shown, one.pointed))
                    .collect()
            };
            let was = places(&view);
            let keys = [key.clone()];
            view = (self.press(session, plugin, &view, &keys, |next| {
                next.screen == ScreenKind::Input && places(next) != was
            })?)
            .ok_or_else(unable)?;
        }
        Err(unable())
    }

    /// 派出去、还在跑的子任务 `sub`。
    fn running_sub(&self, sub: &str) -> Result<SubTalk> {
        (self.core().state.info.subs.iter())
            .find(|one| one.id == sub)
            .cloned()
            .ok_or_else(|| anyhow!(tr("子任务已结束")))
    }

    /// 动作 `id` 对子任务也能做的话给它的声明。
    fn sub_feature(&self, id: &str) -> Result<Feature> {
        (self.feature(&self.core(), id))
            .filter(|feature| feature.subs && feature.by != By::None)
            .ok_or_else(|| anyhow!(tr("子任务只接受主对话的指令")))
    }

    /// 能不能对子任务做动作 `id`。
    pub(super) fn does_for_subs(&self, core: &Core, id: &str) -> bool {
        (self.feature(core, id)).is_some_and(|feature| feature.subs && feature.by != By::None)
    }

    /// 换回主对话。做完了子任务的事以后：没换回去的不算没做成，下次操作主对话时再换。
    fn come_back(&self, session: &Session, plugin: &Arc<Running>) {
        let back = (self.now(session, plugin).filter(View::away))
            .map(|view| self.turn_to(session, plugin, view, None));
        if let Some(Err(err)) = back {
            crate::daemon::log(&format!(
                "{}: could not switch back to main chat: {err:#}",
                session.id
            ));
        }
    }

    /// `chat.send` 带着 `sub`：把这句话交给派出去的子任务。它在干活的话程序排着，干完手上的一步就看到。
    pub fn say_sub(&self, sub: &str, text: &str) -> Result<()> {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_matches('\n');
        if text.trim().is_empty() {
            bail!(tr("消息不能为空"));
        }
        self.prove()?;
        let feature = self.sub_feature("act.send")?;
        let want = self.running_sub(sub)?;
        let (words, images) = split(text);
        let (count, after) = (images.len(), self.core().side_last(sub));
        if feature.by == By::Plugin {
            let (text, sub) = (words.clone(), sub.to_string());
            self.plugin_act("act.send", |at| ActSend {
                at,
                text,
                images,
                sub,
            })?;
        } else {
            // 在子任务的输入框里交的命令还是对主对话的（`/clear` 清空的是主对话），垫个空格也一样
            if fr_core::keys::is_command(text) {
                bail!(tr("子任务的对话中不能使用命令"));
            }
            let (session, plugin) = self.hands()?;
            let _acting = self.acting(&session);
            let give = || -> Result<()> {
                let view = self.now(&session, &plugin).ok_or_else(not_seen)?;
                let view = self.at_input(&session, &plugin, view)?;
                // 框是共用的，没发的字会跟过去
                let view = self.clear(&session, &plugin, view, feature.clear.clone())?;
                let view = self.turn_to(&session, &plugin, view, Some(&want))?;
                match self.program.spec().term.attach {
                    true => self.enter(&session, &plugin, &view, &words, true, &images),
                    false => self.enter(&session, &plugin, &view, text, true, &[]),
                }
            };
            let given = give().or_else(|err| match err.is::<Missed>() {
                true => give(),
                false => Err(err),
            });
            self.come_back(&session, &plugin);
            given?;
        }
        (self.core().side_queue(sub)).hand(&words, count, after);
        self.nudge();
        Ok(())
    }

    /// `chat.cancel` 带着 `sub`：停下派出去的子任务。
    pub fn interrupt_sub(&self, sub: &str) -> Result<()> {
        let feature = self.sub_feature("act.interrupt")?;
        let want = self.running_sub(sub)?;
        if feature.by == By::Plugin {
            let sub = sub.to_string();
            return self.plugin_act("act.interrupt", |at| ActInterrupt { at, sub });
        }
        let keys = match feature.keys.is_empty() {
            true => vec!["esc".to_string()],
            false => feature.keys,
        };
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        let stop = || -> Result<()> {
            let view = self.now(&session, &plugin).ok_or_else(not_seen)?;
            let view = self.at_input(&session, &plugin, view)?;
            let view = self.turn_to(&session, &plugin, view, Some(&want))?;
            if view.busy != Tri::Yes {
                bail!(tr("子任务未在工作"));
            }
            let over = |view: &View| !view.away() || view.busy != Tri::Yes;
            let mut view = view;
            for _ in 0..STOP_ROUNDS {
                self.still(&session, &plugin, &view)?;
                session.keys(&keys)?;
                if self.judge(&session, &plugin, STOP_WAIT, over).is_some() {
                    return Ok(());
                }
                view = self.now(&session, &plugin).ok_or_else(not_seen)?;
                if over(&view) {
                    return Ok(());
                }
            }
            Err(unsure(tr("子任务未停止，请到终端查看")))
        };
        let stopped = stop();
        self.come_back(&session, &plugin);
        self.nudge();
        stopped
    }

    /// `view` 上开着的菜单、对话框是人自己打开的（见 [`super::Own`]）：关掉它选哪一项。
    fn own_panel(&self, view: &View) -> Option<String> {
        let core = self.core();
        let own = core.own.as_ref().is_some_and(|own| own.ask == core.ask_id);
        if !own || view.ask.state != Presence::Present || view.ask.mark != core.ask_mark {
            return None;
        }
        let close = (view.ask.choices.iter()).find(|one| one.kind == "cancel")?;
        Some(close.id.clone())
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
        // 正歇着的（上次没问出来）马上再问一次：有人等着
        self.core().ask_again = None;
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

    /// 动手之前看一眼：现在的判断。没看清的先等一等，还是没看清就给手上的：刚改过大小、电脑又忙的时候，屏幕上是
    /// 原来那一屏裁剩下的；没画全的提问正等着改高看一眼。
    pub(super) fn now(&self, session: &Session, plugin: &Arc<Running>) -> Option<View> {
        let start = Instant::now();
        self.core().ask_again = None;
        loop {
            self.look(session, plugin);
            let (view, half) = {
                let core = self.core();
                (core.standing().cloned(), core.half)
            };
            let wait = if half { SHOWN } else { JUDGE };
            if !half && view.as_ref().is_some_and(known) || start.elapsed() >= wait {
                return view;
            }
            std::thread::sleep(POLL);
        }
    }

    /// 屏幕上没画全的提问（`view` 是照 [`super::Full`] 补全的）：把终端临时改高，等程序画全了再答，换成那时的
    /// 判断。答完放掉，改回去。
    fn unfold<'a>(
        &self,
        session: &'a Session,
        plugin: &Arc<Running>,
        view: &mut View,
    ) -> Result<Option<Stretch<'a>>> {
        if !super::partial(view) {
            return Ok(None);
        }
        let unable = || unsure(tr("未能选中该选项，请切换到终端"));
        let (at, seen, now) = {
            let core = self.core();
            let seen = core.full.as_ref().map_or(0, |full| full.rows);
            let now = core.tracker.lines.len() as u16;
            (self.at(&core, Group::Screen), seen, now)
        };
        let rows = super::tall_enough(view.above, now).max(seen);
        let found = self.peek(session, plugin, &at, rows, Some(&view.ask.mark));
        let (_, _, tall) = found.ok().flatten().ok_or_else(unable)?;
        // 要答的不是认不出的框：还是的就没画完
        let whole = |view: &View| !super::partial(view) && !super::vague(view);
        *view = (self.judge(session, plugin, JUDGE, whole)).ok_or_else(unable)?;
        Ok(Some(tall))
    }

    /// 窗口窄，程序没把状态行写全的：临时改宽，等看得到 `told` 说的，换成那时的判断。放掉就改回去。本来就够宽、
    /// 改不了的是 `None`。
    fn widen<'a>(
        &self,
        session: &'a Session,
        plugin: &Arc<Running>,
        view: &mut View,
        told: impl Fn(&View) -> bool,
    ) -> Result<Option<Stretch<'a>>> {
        let Ok(wide) = session.widen(WIDE, true) else {
            return Ok(None);
        };
        wide.drawn();
        // 有的清了屏从头画，画到一半的认不出
        let seen = |view: &View| known(view) && (view.screen != ScreenKind::Input || told(view));
        if let Some(now) = self.judge(session, plugin, SHOWN, seen) {
            on_input(&now)?;
            *view = now;
        }
        Ok(Some(wide))
    }

    /// 往终端里写以前的最后一眼：照 `view` 定下按什么键以后，屏幕还是那个样子才许写。不是的一个键也不写，报
    /// [`NotReady`]：看清了到写下去的这一会儿里，程序可能正好弹出确认框，跟着的回车就替人批准了。正重画到一半、
    /// 认不出的，等它画好再比。
    fn still(&self, session: &Session, plugin: &Arc<Running>, view: &View) -> Result<()> {
        #[cfg(test)]
        self.disturb();
        let until = Instant::now() + JUDGE;
        let mut late = false;
        loop {
            {
                let mut core = self.core();
                if let Some(shot) = session.shot() {
                    core.tracker.update(shot, plugin.colors);
                }
                if let Some(now) = core.standing() {
                    if alike(now, view) {
                        return Ok(());
                    }
                    if known(now) || late {
                        return Err(changed(view, Some(now)));
                    }
                }
                core.ask_again = None;
            }
            if late {
                return Err(changed(view, None));
            }
            self.look(session, plugin);
            late = Instant::now() >= until;
            if !self.core().standing().is_some_and(known) && !late {
                std::thread::sleep(POLL);
            }
        }
    }

    /// 打的字屏幕上看到了：再等 [`TYPED`]，给那时的样子，字还得是 `fits` 说的。不照看到字的那一屏：这一会儿里
    /// 状态行上的字可能变了（Codex 给对话起好了名字）。`sure` 说这一屏看不看得准：没打完也可能对得上的，这么久里
    /// 没再变才算打完。
    fn typed(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        sure: impl Fn(&View) -> bool,
        fits: impl Fn(&View) -> bool,
    ) -> Result<View> {
        let from = Instant::now();
        let mut last = None;
        loop {
            std::thread::sleep(TYPED);
            let view = self.now(session, plugin).ok_or_else(not_seen)?;
            let steady = view.screen != ScreenKind::Input
                || sure(&view)
                || last.as_ref() == Some(&view.draft);
            if steady && fits(&view) {
                return Ok(view);
            }
            if steady || from.elapsed() >= SLOW {
                return Err(changed(&view, Some(&view)));
            }
            last = Some(view.draft);
        }
    }

    /// 屏幕还是 `view` 那样就按 `keys`（见 [`Self::still`]），等屏幕上是 `want`（见 [`Self::after`]）。
    fn press(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        view: &View,
        keys: &[String],
        want: impl Fn(&View) -> bool,
    ) -> Result<Option<View>> {
        self.still(session, plugin, view)?;
        let from = self.core().tracker.rev;
        session.keys(keys)?;
        Ok(self.after(session, plugin, from, want))
    }

    /// 同 [`Self::press`]。屏幕动过、又 [`PASSED`] 没再动的，不是 `want` 也给。
    fn press_past(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        view: &View,
        keys: &[String],
        want: impl Fn(&View) -> bool,
    ) -> Result<Option<View>> {
        self.still(session, plugin, view)?;
        let from = self.core().tracker.rev;
        session.keys(keys)?;
        let next = self.wait(session, plugin, from, (SLOW, PASSED), want);
        let moved = next.is_none() && self.core().moved(from);
        Ok(next.or_else(|| self.now(session, plugin).filter(|_| moved)))
    }

    /// 往终端里写了以后等屏幕上是 `want`；`from` 是写之前看到第几屏。屏幕还没动过的接着等，最多
    /// [`SLOW`]；动过、又 [`SHOWN`] 没再动还不是的，不等了。
    fn after(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        from: u64,
        want: impl Fn(&View) -> bool,
    ) -> Option<View> {
        self.wait(session, plugin, from, (SLOW, SHOWN), want)
    }

    /// 同 [`Self::after`]：没动过的最多等 `slow`，动过的又 `still` 没再动就不等了。
    fn wait(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        from: u64,
        (slow, still): (Duration, Duration),
        want: impl Fn(&View) -> bool,
    ) -> Option<View> {
        let start = Instant::now();
        let (mut seen, mut moved) = (from, None);
        // 正歇着的（上次没问出来）马上再问一次：有人等着
        self.core().ask_again = None;
        loop {
            self.look(session, plugin);
            {
                let core = self.core();
                if let Some(view) = core.standing().filter(|view| want(view)) {
                    return Some(view.clone());
                }
                if core.moved(seen) {
                    (seen, moved) = (core.tracker.rev, Some(Instant::now()));
                }
            }
            let settled = moved.is_some_and(|at: Instant| at.elapsed() >= still);
            if settled || start.elapsed() >= slow {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }

    /// `chat.send`：把这句话交给程序。干活时交的由程序排着，对话里照排着的显示（[`super::queue`]）。
    pub fn say(&self, text: &str) -> Result<()> {
        let after = {
            let core = self.core();
            let busy = matches!(core.stage, Status::Running | Status::Waiting);
            busy.then(|| super::last_said(&core.state.items).to_string())
        };
        self.send(text)?;
        if let Some(after) = after {
            let text = text.replace("\r\n", "\n");
            let (words, images) = split(text.trim_matches('\n'));
            self.core().queue.hand(&words, images.len(), after);
        }
        Ok(())
    }

    /// 把这句话交给程序。末尾带着附的图片的路径（见 [`super::super::images`]）。
    pub fn send(&self, text: &str) -> Result<()> {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_matches('\n');
        if text.trim().is_empty() {
            bail!(tr("消息不能为空"));
        }
        self.prove()?;
        let (words, images) = split(text);
        if self.by_plugin("act.send") {
            let text = words;
            return self.plugin_act("act.send", |at| ActSend {
                at,
                text,
                images,
                sub: String::new(),
            });
        }
        let feature = self.default_act("act.send")?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        self.release();
        // 贴进去，等框里就是这一句，再回车
        let give = || -> Result<()> {
            let view = self.now(&session, &plugin).ok_or_else(not_seen)?;
            let view = self.at_input(&session, &plugin, view)?;
            let view = self.clear(&session, &plugin, view, feature.clear.clone())?;
            match self.program.spec().term.attach {
                true => self.enter(&session, &plugin, &view, &words, true, &images),
                false => self.enter(&session, &plugin, &view, text, true, &[]),
            }
        };
        // 没看到打进去的，清掉再打一次
        (give().or_else(|err| match err.is::<Missed>() {
            true => give(),
            false => Err(err),
        }))
        .map_err(|err| match err.is::<Missed>() && self.held(&session) {
            true => super::glimpse::Held.into(),
            false => err,
        })?;
        self.nudge();
        Ok(())
    }

    /// 记一笔：框里没看到写进去的字时是什么样。只记字数、认成什么，不记内容。
    fn log_missed(&self, session: &Session, want: &Filled, waited: Duration) {
        let core = self.core();
        let shown = match &core.view {
            None => "unrecognized screen".to_string(),
            Some(view) => {
                let (got, want) = (plain(&view.draft.text), plain(&want.text));
                let same = (got.chars().zip(want.chars()))
                    .take_while(|(a, b)| a == b)
                    .count();
                format!(
                    "screen {:?}, input {:?}, {} characters and {} images, first {same} characters match",
                    view.screen,
                    view.draft.state,
                    got.chars().count(),
                    view.draft.images,
                )
            }
        };
        let fresh = core.standing().is_some();
        crate::daemon::log(&format!(
            "{} ({}): input not found. Expected {} characters and {} images, {shown}{}, waited {:.1} seconds",
            session.id,
            self.program.id,
            plain(&want.text).chars().count(),
            want.images,
            if fresh { "" } else { " (stale screen)" },
            waited.as_secs_f32(),
        ));
    }

    /// 输入框里有没发的字：清掉。按一次 `key`（几个键的用空格隔开，依次按）清一行，照行数按，看结果，
    /// 不够再来。给框空着的那一屏。按的键程序是一个个收的：中间画到一半认不出的、只清了一截的，都接着等。
    fn clear(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        mut view: View,
        key: Option<String>,
    ) -> Result<View> {
        let mut redrawn = false;
        let other = |view: &View| matches!(view.screen, ScreenKind::Ask | ScreenKind::Terminal);
        for _ in 0..CLEAR_ROUNDS {
            let draft = &view.draft;
            match draft.state {
                DraftState::Empty => break,
                DraftState::Unknown => {
                    return Err(unsure(tr("无法识别终端输入框的内容，请切换到终端")));
                }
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
            self.still(session, plugin, &view)?;
            let from = self.core().tracker.rev;
            session.keys(&all)?;
            let slow = if redrawn { SLOW } else { SHOWN };
            let next = self.wait(session, plugin, from, (slow, SHOWN), |next| {
                other(next) || next.screen == ScreenKind::Input && next.draft != *draft
            });
            view = match next {
                Some(next) if other(&next) || next.draft.state == DraftState::Empty => next,
                Some(next) => {
                    let from = self.core().tracker.rev;
                    let empty = self.wait(session, plugin, from, (PASSED, PASSED), |next| {
                        other(next)
                            || next.screen == ScreenKind::Input
                                && next.draft.state == DraftState::Empty
                    });
                    (empty.or_else(|| self.now(session, plugin))).unwrap_or(next)
                }
                // 可能是没擦干净的残字（Windows 的控制台画泰文这类字会这样）：让程序重画一遍再看
                None if !redrawn => {
                    redrawn = true;
                    session.redraw();
                    self.now(session, plugin).ok_or_else(not_seen)?
                }
                None => bail!(unsure(tr("未能清除终端输入框中的内容，请切换到终端"))),
            };
            on_input(&view)?;
        }
        if view.draft.state != DraftState::Empty {
            return Err(unsure(tr("未能清除终端输入框中的内容，请切换到终端")));
        }
        Ok(view)
    }

    /// 把 `text` 写进空的输入框（`view` 是那一屏），等框里就是这一句，再回车、等框空。`images`：附的图片的路径。程序只把
    /// 单独贴的一个路径换成附件，跟在字后面一张张贴，框里多了一个再贴下一张。
    fn enter(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        text: &str,
        paste: bool,
        images: &[String],
    ) -> Result<()> {
        self.still(session, plugin, view)?;
        // 认不出的可能是画到一半，接着等
        let other = |view: &View| matches!(view.screen, ScreenKind::Ask | ScreenKind::Terminal);
        // 写一段，等框里是 `wants` 里的一个，返回是哪个。字还在框里、没有回车，就弹出了别的：不算交出去了
        let put = |piece: &str, wants: &[&Filled]| -> Result<usize> {
            let (from, start) = (self.core().tracker.rev, Instant::now());
            session.send(piece, paste, false);
            let more = session.intake(piece);
            let patience = (SLOW + more, SHOWN + more);
            let which = |view: &View| wants.iter().position(|want| want.is(&view.draft));
            let typed = self.wait(session, plugin, from, patience, |view| {
                other(view) || view.screen == ScreenKind::Input && which(view).is_some()
            });
            typed.as_ref().map_or(Ok(()), on_input)?;
            (typed.as_ref().and_then(which)).ok_or_else(|| {
                self.log_missed(session, wants[0], start.elapsed());
                Missed.into()
            })
        };
        let mut want = Filled {
            text: text.to_string(),
            images: 0,
        };
        // 前面一段是字，和它隔着什么
        let mut worded = !text.trim().is_empty();
        let mut apart = "";
        let said = fr_core::keys::said(text, self.program);
        let written = session.guarded(&said);
        if images.is_empty() {
            // 满意度调查弹着时，框里末尾的 0～3 过一会儿就被 Claude Code 收去当评分（`1: Bad …  0: Dismiss`）
            let rates = !text.starts_with('/') && text.ends_with(RATES);
            let space = if rates { " " } else { "" };
            put(&format!("{written}{space}"), &[&want])?;
        } else if worded {
            put(&format!("{} ", written.trim_end()), &[&want])?;
        }
        for path in images {
            let image = Filled {
                text: want.text.clone(),
                images: want.images + 1,
            };
            // 没换成附件（不认带空格的，运行环境里没有这个文件），路径留在框里：程序自己去读
            let plain = Filled {
                text: format!("{} {path}", want.text),
                images: want.images,
            };
            if worded {
                session.part();
            }
            worded = put(&format!("{apart}{path}"), &[&image, &plain])? == 1;
            (want, apart) = match worded {
                true => (plain, " "),
                false => (image, ""),
            };
        }
        let said = self.last_said();
        let seat = |view: &View| {
            let at = view.visiting();
            at.map(|(name, title)| (name.to_string(), title.to_string()))
        };
        let there = seat(&view);
        let mut presses = 0;
        let sent = loop {
            let typed = self.typed(
                session,
                plugin,
                |view| want.sure(&view.draft),
                // 换到了别人那里（那个子任务刚结束）：这一句不是给它的
                |view| other(view) || want.is(&view.draft) && seat(view) == there,
            )?;
            on_input(&typed)?;
            let idle = typed.busy != Tri::Yes;
            let gone = self.press(session, plugin, &typed, &["enter".to_string()], |view| {
                view.screen != ScreenKind::Input
                    || view.draft.state == DraftState::Empty
                    // 程序和终端算的宽度不一样的字（泰文这些），框里会留着擦不掉的：开始干活了就是交出去了
                    || idle && view.busy == Tri::Yes
                    || broke(view, &typed, &want)
            })?;
            presses += 1;
            match gone {
                Some(view) if !broke(&view, &typed, &want) => break true,
                // 当成换行了：没交出去，再按一次
                Some(_) if presses < ENTERS => {}
                _ => break false,
            }
        };
        if !sent && self.last_said() == said {
            return Err(unsure(tr("未能确认已发送，请到终端查看")));
        }
        Ok(())
    }

    /// `chat.cancel`：打断正在干的这一轮。没停下来的报错：它还在改文件、运行命令，不能当成停了。
    pub fn interrupt(&self) -> Result<()> {
        if self.by_plugin("act.interrupt") {
            return self.plugin_act("act.interrupt", |at| ActInterrupt {
                at,
                sub: String::new(),
            });
        }
        let feature = self.default_act("act.interrupt")?;
        let keys = match feature.keys.is_empty() {
            true => vec!["esc".to_string()],
            false => feature.keys,
        };
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        let waiting = self.waiting();
        let turn = {
            let core = self.core();
            core.open_turn.then_some(core.info.turn)
        };
        // 照记录这一轮已经完了：停下以后程序接着交了排队的话，又在工作，也算停了
        let over = || {
            let core = self.core();
            turn.is_some_and(|turn| !core.open_turn || core.info.turn != turn)
        };
        let idle = |view: &View| view.screen == ScreenKind::Input && view.busy != Tri::Yes;
        // 画到一半的那一下会看不出在工作：隔一会儿再看还是停着才算
        let rests = || {
            std::thread::sleep(PRESS_GAP);
            (self.judge(&session, &plugin, JUDGE, |_| true)).is_some_and(|view| idle(&view))
        };
        let (mut stopped, mut blank) = (false, false);
        for (at, key) in (keys.iter().cycle().enumerate()).take(keys.len() * STOP_ROUNDS) {
            let view = (self.now(&session, &plugin))
                .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
            let view = self.at_input(&session, &plugin, view)?;
            if view.busy != Tri::Yes && rests() {
                // 按第一下以前就没在干活
                if at == 0 {
                    bail!(tr("程序未在工作"));
                }
                stopped = true;
                break;
            }
            if view.only_subtasks {
                bail!(tr("仅子任务在运行，请切换到终端停止"));
            }
            blank = view.draft.state == DraftState::Empty;
            self.still(&session, &plugin, &view)?;
            session.keys(std::slice::from_ref(key))?;
            let wait = match (at + 1).is_multiple_of(keys.len()) {
                true => STOP_WAIT,
                false => PRESS_GAP,
            };
            stopped = self.judge(&session, &plugin, wait, idle).is_some() && rests() || over();
            if stopped {
                break;
            }
        }
        // 别的程序停下以后接着交排队的话，放回了输入框的替它交
        if stopped && blank && !waiting.is_empty() {
            self.give_back(&session, &plugin, &waiting)?;
        }
        self.nudge();
        match stopped {
            true => Ok(()),
            false => Err(unsure(tr("程序未停止，请到终端查看"))),
        }
    }

    /// 关掉 mod 开的一个面板：Claude Code 的 `ctrl+x x`，光标要先进面板（`ctrl+x tab`，横条也占一站）。关的是正显示
    /// 着的那个，开着几个时分不清是哪一个。
    pub fn close_pane(&self, key: &str) -> Result<()> {
        let open = |drawn: &crate::mods::Drawn| -> Vec<String> {
            drawn.panes().into_iter().map(|pane| pane.key).collect()
        };
        let now = open(&self.drawn.locked());
        if !now.iter().any(|one| one == key) {
            return Ok(());
        }
        if now.len() > 1 {
            bail!(tr("打开了多个面板，请到终端关闭"));
        }
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        let view = (self.now(&session, &plugin))
            .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
        let view = self.at_input(&session, &plugin, view)?;
        self.still(&session, &plugin, &view)?;
        let press = |key: &str| session.keys(&["ctrl+x".to_string(), key.to_string()]);
        for _ in 0..PANE_ROUNDS {
            press("tab")?;
            std::thread::sleep(PRESS_GAP);
            press("x")?;
            let since = Instant::now();
            while since.elapsed() < PANE_WAIT {
                std::thread::sleep(PRESS_GAP);
                let mut drawn = self.drawn.locked();
                drawn.look();
                if !open(&drawn).iter().any(|one| one == key) {
                    drop(drawn);
                    self.nudge();
                    return Ok(());
                }
            }
        }
        Err(unsure(tr("面板未关闭，请到终端查看")))
    }

    /// 有的程序（pi）停下来时把排着的话 `waiting` 放回原来空着的输入框：框里是它们就替人按回车。返回框里是不是。
    fn give_back(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        waiting: &[String],
    ) -> Result<bool> {
        let given = |view: &View| held(view, waiting);
        if !self.now(session, plugin).is_some_and(|view| given(&view)) {
            return Ok(false);
        }
        let view = self.typed(session, plugin, |_| false, given)?;
        let gone = self.press(session, plugin, &view, &["enter".to_string()], |view| {
            view.draft.state == DraftState::Empty || view.busy == Tri::Yes
        })?;
        gone.map(|_| true)
            .ok_or_else(|| unsure(tr("未能确认已发送，请到终端查看")))
    }

    /// 排着队的几句。没起来时留着的首条不算。照字认：刚发的那句读到记录以后编号会换。
    fn waiting(&self) -> Vec<String> {
        (self.core().state.info.queued.iter())
            .filter(|one| !one.is_first())
            .map(|one| one.text.clone())
            .collect()
    }

    /// `chat.push`：排着队的话马上交给程序，不等它干完手上的。都交出去了才算成。
    pub fn push(&self) -> Result<()> {
        let waiting = self.waiting();
        if waiting.is_empty() {
            bail!(tr("没有排队中的消息"));
        }
        if self.by_plugin("act.push") {
            self.plugin_act("act.push", |at| ActPush { at })?;
        } else {
            let feature = self.feature(&self.core(), "act.push");
            let (session, plugin) = self.hands()?;
            let _acting = self.acting(&session);
            let mut view = self.now(&session, &plugin).ok_or_else(not_seen)?;
            view = self.at_input(&session, &plugin, view)?;
            let keys: Vec<String> = match view.push.is_empty() {
                true => feature.map(|feature| feature.keys).unwrap_or_default(),
                false => (view.push.split_whitespace().map(str::to_string)).collect(),
            };
            let blank = view.draft.state == DraftState::Empty;
            for (at, key) in keys.iter().enumerate() {
                // 几个键的一下一下按：挨着写过去，两个 Esc 会当成别的键
                if at > 0 {
                    std::thread::sleep(PRESS_GAP);
                    view = self.now(&session, &plugin).ok_or_else(not_seen)?;
                }
                // 正好停下了：接着就轮到它们
                if view.screen != ScreenKind::Input || view.busy != Tri::Yes {
                    break;
                }
                self.still(&session, &plugin, &view)?;
                session.keys(std::slice::from_ref(key))?;
            }
            if keys.is_empty() && view.busy == Tri::Yes {
                return Err(not_ready(tr("暂时无法立即发送，请稍后重试")));
            }
            self.nudge();
            self.pushed(&waiting, || {
                blank && self.give_back(&session, &plugin, &waiting).unwrap_or(false)
            })?;
            // 停下一阵就不算排着了：还在框里的没交出去
            let left = blank
                && self
                    .now(&session, &plugin)
                    .is_some_and(|view| held(&view, &waiting));
            return match left {
                true => Err(unsure(tr("未能确认已发送，请到终端查看"))),
                false => Ok(()),
            };
        }
        self.pushed(&waiting, || true)
    }

    /// 等 `waiting` 都不排着了。`given`：放回输入框的替它交了没有，交了以后不再问。
    fn pushed(&self, waiting: &[String], given: impl Fn() -> bool) -> Result<()> {
        let until = Instant::now() + SLOW;
        let mut done = false;
        while self.waiting().iter().any(|text| waiting.contains(text)) {
            if Instant::now() >= until {
                return Err(unsure(tr("未能确认已发送，请到终端查看")));
            }
            done = done || given();
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    /// `chat.answer`：选屏幕上那个提问的一项。`message` 是拒绝时附的话，`answers` 是提问的回答（选的
    /// 选项的名字、自己写的）。返回附的话是不是已经交给程序了（没有的由上层当下一句话发）。
    pub fn answer(
        &self,
        ask: &str,
        choice: &str,
        message: &str,
        answers: &[Vec<String>],
    ) -> Result<bool> {
        if let Some(done) = self.answer_later(ask, answers) {
            return done.map(|()| true);
        }
        if self.hide(ask, choice) {
            return Ok(true);
        }
        if self.by_plugin("act.answer") {
            // 提问的记号是插件给的，照它回给插件
            let mark = {
                let core = self.core();
                match core.ask_id == ask && !core.ask_mark.is_empty() {
                    true => core.ask_mark.clone(),
                    false => bail!(tr("该提问已结束")),
                }
            };
            self.plugin_act("act.answer", |at| ActAnswer {
                at,
                mark,
                choice: choice.to_string(),
                answers: answers.to_vec(),
            })?;
            return Ok(false);
        }
        self.default_act("act.answer")?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        // 人点的时候，那一项写的是什么
        let clicked = {
            let core = self.core();
            let card = core.state.asks.iter().find(|one| one.id == ask);
            card.and_then(|card| super::choice_of(card, choice).cloned())
        };
        let mut view = (self.now(&session, &plugin))
            .filter(|view| view.ask.state != Presence::Unknown)
            .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
        let current = |view: &View| {
            let core = self.core();
            let same = core.ask_id == ask && core.ask_mark == view.ask.mark;
            same && view.ask.state == Presence::Present && view.ask.complete
        };
        if !current(&view) {
            bail!(tr("该提问已结束"));
        }
        // 只能到终端操作的：能选的只有关掉，不用看全
        let _tall = match view.ask.kind == "dialog" {
            true => None,
            false => self.unfold(&session, &plugin, &mut view)?,
        };
        let asked = &view.ask;
        if !current(&view) {
            bail!(match asked.state {
                Presence::Present => tr("选项已变化，请重新选择"),
                _ => tr("该提问已结束"),
            });
        }
        // 窗口矮了，程序可能换了写法、少了几项：批准这一次、拒绝的都一样，放开一类的要写得一样才算
        let same = |a: &Choice, b: &Choice| {
            let once = matches!(
                a.kind,
                ChoiceKind::Allow | ChoiceKind::Deny | ChoiceKind::Cancel
            );
            a.kind == b.kind && (once || a.label == b.label)
        };
        if let Some(clicked) = &clicked {
            let card = super::card(ask, &view, &self.core().state.items);
            if !super::choice_of(&card, choice).is_some_and(|now| same(clicked, now)) {
                bail!(tr("选项已变化，请重新选择"));
            }
        }
        // 提问、说计划要改什么：要挪、要勾、要打字，好几步
        let message = message.trim();
        let own = asked.kind == "plan"
            && !message.is_empty()
            && (asked.choices.iter()).any(|one| one.id == choice && one.kind == "deny")
            && asked.choices.iter().any(|one| one.kind == "text");
        if asked.kind == "question" || own {
            self.core().driving = true;
            let done = match own {
                true => (self.write(&session, &plugin, &view, message))
                    .and_then(|view| self.confirm(&session, &plugin, &view))
                    .map(|_| true),
                false => (self.reply(&session, &plugin, &view, answers)).map(|()| false),
            };
            self.shown(&session, &plugin, done.is_ok().then_some(ask));
            self.nudge();
            return done;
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
        let asked = self.shown(&session, &plugin, done.is_ok().then_some(ask));
        done?;
        if let Some((id, value)) = option {
            // 程序再问一句的，答了才知道换没换成
            match asked {
                true => self.core().pending = Some((id, value)),
                false => self.picked(&id, &value),
            }
        }
        self.nudge();
        Ok(false)
    }

    /// 回答程序的一个提问：照名字找选项，单选的挪到它确认，多选的把勾没勾对上再交；对不上名字的是自己
    /// 写的，打进程序让人写的那一项。一样都没选的是不回答。
    fn reply(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        answers: &[Vec<String>],
    ) -> Result<()> {
        let picked: Vec<&str> = (answers.iter().flatten())
            .map(|text| text.trim())
            .filter(|text| !text.is_empty())
            .collect();
        let find = |kind: &str| {
            (view.ask.choices.iter())
                .find(|one| one.kind == kind)
                .cloned()
        };
        if picked.is_empty() {
            let cancel = find("cancel").ok_or_else(|| anyhow!(tr("该选项需在终端中操作")))?;
            return self.choose(session, plugin, view, &cancel.id).map(drop);
        }
        let nav = (view.ask.nav.as_ref()).ok_or_else(|| anyhow!(tr("该选项需在终端中操作")))?;
        let options: Vec<AskChoice> = (view.ask.choices.iter())
            .filter(|one| one.kind == "other" && !one.write)
            .cloned()
            .collect();
        let own: Vec<&str> = (picked.iter().copied())
            .filter(|text| !options.iter().any(|one| one.label == *text))
            .collect();
        let own = own.join(" ");
        let text = find("text");
        // 要另开一屏写的：写完交的是它，连同勾上的
        let page = match (own.is_empty(), &text) {
            (false, None) => {
                let page = view.ask.choices.iter().find(|one| one.write);
                Some(page.ok_or_else(|| anyhow!(tr("未找到该选项")))?.id.clone())
            }
            _ => None,
        };
        let aside = |view: &View, page: &str| {
            let view = self.choose(session, plugin, view, page)?;
            let view = self.write(session, plugin, &view, &own)?;
            self.confirm(session, plugin, &view)
        };
        let after = match find("submit") {
            None if page.is_some() => aside(view, &page.unwrap_or_default())?,
            None => match own.is_empty() {
                true => {
                    let one = (options.iter())
                        .find(|one| picked.contains(&one.label.as_str()))
                        .ok_or_else(|| anyhow!(tr("未找到该选项")))?;
                    self.choose(session, plugin, view, &one.id)?
                }
                false => {
                    let view = self.write(session, plugin, view, &own)?;
                    self.confirm(session, plugin, &view)?
                }
            },
            Some(submit) => {
                let mut view = view.clone();
                for one in &options {
                    let on = |view: &View| {
                        (view.ask.choices.iter()).any(|now| now.id == one.id && now.checked)
                    };
                    let want = picked.contains(&one.label.as_str());
                    if on(&view) == want {
                        continue;
                    }
                    let there = self.point(session, plugin, &view, &one.id, nav)?;
                    let mark = there.ask.mark.clone();
                    let toggle = std::slice::from_ref(&nav.toggle);
                    view = (self.press(session, plugin, &there, toggle, |view| {
                        view.ask.mark != mark || on(view) == want
                    })?)
                    .filter(|view| view.ask.mark == mark)
                    .ok_or_else(|| unsure(tr("未能选中该选项，请切换到终端")))?;
                }
                // 终端里先写过字的那一项也要对上
                let written = text.as_ref().is_some_and(|one| !one.label.is_empty());
                match page {
                    Some(page) => aside(&view, &page)?,
                    None => {
                        if !own.is_empty() || written {
                            view = self.write(session, plugin, &view, &own)?;
                        }
                        self.choose(session, plugin, &view, &submit.id)?
                    }
                }
            }
        };
        // 几题的答完最后一题：程序列出回答再问一次交不交，都答了的替人交
        let submit = (after.ask.choices.iter())
            .find(|one| one.kind == "submit")
            .filter(|_| after.ask.kind == "menu" && after.ask.state == Presence::Present);
        if let Some(submit) = submit {
            self.choose(session, plugin, &after, &submit.id)?;
        }
        Ok(())
    }

    /// 挪到让人自己写的那一项，换成 `text`，等屏幕上就是这句。换行写成空格（那里回车是确认）。
    fn write(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        text: &str,
    ) -> Result<View> {
        let (Some(nav), Some(own)) = (
            view.ask.nav.as_ref(),
            view.ask.choices.iter().find(|one| one.kind == "text"),
        ) else {
            bail!(tr("该选项需在终端中操作"));
        };
        // 折行的地方有没有空格看不出，都不比
        let bare = |text: &str| -> String { text.split_whitespace().collect() };
        let written = |view: &View| {
            (view.ask.choices.iter())
                .find(|one| one.kind == "text")
                .map(|one| bare(&one.label))
        };
        let mark = view.ask.mark.clone();
        let mut view = self.point(session, plugin, view, &own.id, nav)?;
        let until = |from: u64, want: String| {
            (self.after(session, plugin, from, |view| {
                view.ask.mark != mark || written(view).as_deref() == Some(want.as_str())
            }))
            .filter(|view| view.ask.mark == mark)
            .ok_or_else(|| unsure(tr("未能确认内容已输入，请到终端查看")))
        };
        if written(&view).is_some_and(|text| !text.is_empty()) {
            self.still(session, plugin, &view)?;
            let from = self.core().tracker.rev;
            session.keys(&["ctrl+u".to_string()])?;
            view = until(from, String::new())?;
        }
        if text.is_empty() {
            return Ok(view);
        }
        let line: Vec<&str> = text.split_whitespace().collect();
        self.still(session, plugin, &view)?;
        let from = self.core().tracker.rev;
        session.send(&line.join(" "), false, false);
        until(from, bare(text))?;
        let fits = |view: &View| view.ask.mark == mark && written(view) == Some(bare(text));
        self.typed(session, plugin, |_| true, fits)
    }

    /// 按确认，等这个提问消失，给之后的那一屏。
    fn confirm(&self, session: &Arc<Session>, plugin: &Arc<Running>, view: &View) -> Result<View> {
        let nav = (view.ask.nav.as_ref()).ok_or_else(|| anyhow!(tr("该选项需在终端中操作")))?;
        self.gone(session, plugin, view, &nav.confirm)
    }

    /// 按 `key`，等 `view` 上的提问消失，给之后的那一屏。
    fn gone(
        &self,
        session: &Arc<Session>,
        plugin: &Arc<Running>,
        view: &View,
        key: &String,
    ) -> Result<View> {
        (self.press(session, plugin, view, std::slice::from_ref(key), |now| {
            now.ask.state != Presence::Present || now.ask.mark != view.ask.mark
        })?)
        .ok_or_else(|| unsure(tr("未能确认已回答，请到终端查看")))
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
        // 关掉对话框：有的先退回上一层（Claude Code 的 `/config` 第一次是离开搜索），还开着就再按
        if asked.kind == "dialog" && found.kind == "cancel" && !found.key.is_empty() {
            let open =
                |view: &View| view.ask.state == Presence::Present && view.ask.mark == asked.mark;
            let mut now = view.clone();
            for _ in 0..CLOSES {
                self.still(session, plugin, &now)?;
                let from = self.core().tracker.rev;
                session.keys(std::slice::from_ref(&found.key))?;
                // 屏幕没动的是程序忙着，不急着再按：多按的会落进输入框
                let closed = self.wait(session, plugin, from, (SHOWN, CLOSED), |view| !open(view));
                if let Some(view) = closed {
                    return Ok(view);
                }
                match self.judge(session, plugin, JUDGE, |_| true) {
                    Some(view) if open(&view) => now = view,
                    Some(view) => return Ok(view),
                    None => break,
                }
            }
            bail!(tr("未能确认已回答，请到终端查看"));
        }
        match (found.key.is_empty(), &asked.nav) {
            (false, _) => self.gone(session, plugin, view, &found.key),
            // 没有自己的键：挪到它再确认。确认的键照挪到以后那一屏写的（指着不同的项可以不一样）
            (true, Some(nav)) => {
                let there = self.point(session, plugin, view, choice, nav)?;
                let nav = there.ask.nav.as_ref().unwrap_or(nav);
                self.gone(session, plugin, &there, &nav.confirm)
            }
            (true, None) => bail!(tr("该选项需在终端中操作")),
        }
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
            let esc = ["esc".to_string()];
            self.press(session, plugin, after, &esc, |view| view.panel.is_none())?;
        } else if after.screen == ScreenKind::Input && !declined {
            self.picked(&id, &value);
        }
        Ok(())
    }

    /// kuaid 自己写完了（答成的是 `done` 这一问）：屏幕上现在的样子给人看。返回程序是不是在问。
    fn shown(&self, session: &Session, plugin: &Arc<Running>, done: Option<&str>) -> bool {
        let settled = {
            let mut core = self.core();
            core.driving = false;
            // 操作时认的，可能只画了一半（见 [`super::STEADY`]）：没看清的、提问变了的再看一遍
            let view = core.view.clone().filter(|view| !core.half && known(view));
            let view = view.filter(|view| core.turned(view).is_none());
            match &view {
                Some(view) => self.asking(&mut core, view, false),
                None => core.view_rev = 0,
            }
            view.is_some()
        };
        if !settled {
            self.now(session, plugin);
        }
        let mut core = self.core();
        // 答成了、画面换成了认不出的一屏：不再留着（其实还在的，认出来时会再给一张）
        let unread = (core.view.as_ref()).is_some_and(|view| view.ask.state == Presence::Unknown);
        if unread && done.is_some_and(|ask| ask == core.ask_id) {
            core.dismiss();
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
        let unable = || unsure(tr("未能选中该选项，请切换到终端"));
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
            let key = std::slice::from_ref(key);
            view = (self.press(session, plugin, &view, key, |view| {
                !same(view) || selected(view) != from
            })?)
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
            self.plugin_act("option.set", |at| OptionSet {
                at,
                id: id.to_string(),
                value: value.to_string(),
            })?;
            self.picked(id, value);
            return Ok(());
        }
        let feature = self.default_act(&format!("option:{id}"))?;
        // 程序给了轮换的键的（没有面板）：按到状态行上是要的那个为止
        if feature.cycle.is_some() {
            let unable = || unsure(tr("未能更换，请切换到终端"));
            self.cycle(id, value, &feature, &unable, &|| {
                anyhow!(tr("未找到该选项"))
            })?;
            self.picked(id, value);
            return Ok(());
        }
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        self.core().driving = true;
        let mut tall = None;
        let done = self.drive(&session, &plugin, &feature, (id, value), &mut tall);
        // 换完程序再问一句的（换模型要重读对话）：这时才给人看，答了才知道换没换成
        let asked = self.shown(&session, &plugin, None);
        drop(tall);
        if done.is_ok() {
            match asked {
                true => self.core().pending = Some((id.to_string(), value.to_string())),
                false => self.picked(id, value),
            }
        }
        done
    }

    /// `tall`：临时改高了的话，由调用的改回去。
    fn drive<'a>(
        &self,
        session: &'a Arc<Session>,
        plugin: &Arc<Running>,
        feature: &Feature,
        (id, value): (&str, &str),
        tall: &mut Option<Stretch<'a>>,
    ) -> Result<()> {
        let unable = || unsure(tr("未能更换，请切换到终端"));
        let open = feature.open.clone().ok_or_else(unable)?;
        let clear = (self.default_act("act.send").ok()).and_then(|feature| feature.clear);
        let view = (self.now(session, plugin))
            .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
        let mut view = self.at_input(session, plugin, view)?;
        // 干活时也能换，下一次请求起用新的
        let busy = view.busy != Tri::No;
        // 屏幕矮的时候面板画不全：这一段临时改高
        let cramped = (self.core().tracker.shot.as_ref())
            .is_some_and(|shot| shot.alt && shot.size.rows < CRAMPED);
        if cramped && let Ok(higher) = session.stretch(super::TALL, true) {
            tall.insert(higher).drawn();
            view = (self.now(session, plugin))
                .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
            on_input(&view)?;
        }
        let view = self.clear(session, plugin, view, clear)?;
        self.enter(session, plugin, &view, &open, false, &[])?;
        // 要换的这个选项的面板：屏幕上开着的那个，或者它上面还能调的
        let shown = |view: &View| -> Option<Panel> {
            (view.panel.iter().chain(&view.panels))
                .find(|panel| panel.id == id)
                .cloned()
        };
        let pointed = |panel: &Panel| panel.options.iter().find(|one| one.pointed).cloned();
        // 面板开着就出错的（开了、没认出来的也算）：关掉再报。面板可能有几层，一层按一次，按到停在输入框上为止。
        // 程序正好在问别的，不是面板：不按，那是替人拒绝。干活时没认出来的也不按：没有面板的话，Esc 会打断它
        let close = |err: anyhow::Error| {
            let input = |view: &View| view.screen == ScreenKind::Input;
            let blind = |view: &View| busy && view.panel.is_none() && !known(view);
            let asked = |view: &View| {
                let ours =
                    view.panel.is_some() || ["", "menu", "dialog"].contains(&&*view.ask.kind);
                view.ask.state == Presence::Present && !ours
            };
            let mut now = self.judge(session, plugin, JUDGE, |_| true);
            for _ in 0..LAYERS {
                let ours = |view: &View| !input(view) && !asked(view) && !blind(view);
                let Some(last) = now.take().filter(ours) else {
                    break;
                };
                let after = self.press(session, plugin, &last, &["esc".to_string()], |view| {
                    input(view) || view.panel != last.panel
                });
                // 回到了上一层的接着关；没有面板了、按了没变的不再按
                now = after.ok().flatten().filter(|view| view.panel.is_some());
            }
            err
        };
        // 开出来的先是别的选项的面板（先选模型、再选思考深度）：照指着的那一项确认，走过去
        let mut passed = 0;
        let (mut view, mut panel) = loop {
            let from = self.core().tracker.rev;
            let view = (self.after(session, plugin, from, |view| view.panel.is_some()))
                .ok_or_else(|| close(unable()))?;
            if let Some(found) = shown(&view) {
                break (view, found);
            }
            let any = view.panel.clone().ok_or_else(unable)?;
            if !feature.via.contains(&any.id) || passed > feature.via.len() {
                return Err(close(unable()));
            }
            passed += 1;
            let gone = |view: &View| view.panel.as_ref().is_none_or(|panel| panel.id != any.id);
            let apply = std::slice::from_ref(&any.apply);
            (self
                .press(session, plugin, &view, apply, gone)
                .map_err(&close)?)
            .ok_or_else(|| close(unable()))?;
        };
        // 挪到要的那一项。看得见的照位置挪；看不见的（列表长、还没滚到）一直往下，转回来了就是没有
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..WALK {
            let at = pointed(&panel).ok_or_else(|| close(unable()))?;
            if fits(&at, value) {
                // 这个面板没了就算按成了：接着问的别的（换了模型再选思考深度）由人回答
                let apply = std::slice::from_ref(&panel.apply);
                let done = |view: &View| shown(view).is_none();
                (self
                    .press(session, plugin, &view, apply, done)
                    .map_err(&close)?)
                .ok_or_else(|| close(unable()))?;
                self.nudge();
                return Ok(());
            }
            // 这一层没有、指着的是进下一层的那一项（更多的值在里面）：进去接着找
            let here = panel.options.iter().any(|one| fits(one, value));
            if at.more && !here {
                let apply = std::slice::from_ref(&panel.apply);
                let inner =
                    |view: &View| shown(view).is_some_and(|next| next.options != panel.options);
                view = (self
                    .press(session, plugin, &view, apply, inner)
                    .map_err(&close)?)
                .ok_or_else(|| close(unable()))?;
                panel = shown(&view).ok_or_else(|| close(unable()))?;
                seen.clear();
                continue;
            }
            if seen.contains(&at.id) {
                break;
            }
            seen.push(at.id.clone());
            let place = |pick: &dyn Fn(&PanelOption) -> bool| panel.options.iter().position(pick);
            let want = place(&|one| fits(one, value));
            let back = (want.zip(place(&|one| one.pointed))).is_some_and(|(want, now)| want < now);
            let key = match back {
                true => &panel.prev,
                false => &panel.next,
            };
            // 按了不动：看得见要的那项，是程序忙着，多等一会儿；看不见的是到头了
            let slow = if want.is_some() { SLOW } else { SHOWN };
            self.still(session, plugin, &view).map_err(&close)?;
            let from = self.core().tracker.rev;
            session.keys(std::slice::from_ref(key))?;
            let moved = self.wait(session, plugin, from, (slow, SHOWN), |view| {
                shown(view)
                    .is_none_or(|panel| pointed(&panel).map(|one| one.id) != Some(at.id.clone()))
            });
            let Some(next) = moved else {
                match want {
                    Some(_) => return Err(close(unable())),
                    None => break,
                }
            };
            panel = shown(&next).ok_or_else(|| close(unable()))?;
            view = next;
        }
        Err(close(anyhow!(tr("未找到该选项"))))
    }

    /// 在对话里能换速度档。
    pub(super) fn turns_tier(&self, core: &Core) -> bool {
        (self.feature(core, "option:tier")).is_some_and(|feature| feature.by != By::None)
    }

    /// `chat.set` 的速度档：输入程序开关这一档的命令。开着的再输一次是关掉，所以要先从状态行上看出现在是哪一档；
    /// 换成标准就是关掉现在的。
    pub fn set_tier(&self, tier: &str) -> Result<()> {
        if self.by_plugin("option:tier") {
            return self.set_option("tier", tier);
        }
        let unable = || unsure(tr("未能更换，请切换到终端"));
        let toggle = (self.default_act("option:tier")?.toggle).ok_or_else(unable)?;
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        self.core().driving = true;
        let caps = self.core().state.caps.clone();
        let on = |view: &View| {
            let shown = view.status.tier.as_deref()?;
            Some(super::tier_id(&caps, shown))
        };
        let done = (|| {
            let view = (self.now(&session, &plugin))
                .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
            let view = self.at_input(&session, &plugin, view)?;
            let now = on(&view).ok_or_else(unable)?;
            if now == tier {
                return Ok(());
            }
            let which = match tier {
                TIER_STANDARD => &now,
                _ => tier,
            };
            let line = toggle.replace("{name}", &super::tier_name(&caps, which));
            let clear = (self.default_act("act.send").ok()).and_then(|feature| feature.clear);
            let view = self.clear(&session, &plugin, view, clear)?;
            self.enter(&session, &plugin, &view, &line, false, &[])?;
            let from = self.core().tracker.rev;
            let turned = |view: &View| on(view).as_deref() == Some(tier);
            (self.after(&session, &plugin, from, turned))
                .map(drop)
                .ok_or_else(unable)
        })();
        self.shown(&session, &plugin, None);
        if done.is_ok() {
            self.picked("tier", tier);
        }
        done
    }

    /// `chat.set` 的权限模式。
    pub fn set_mode(&self, mode: &str) -> Result<()> {
        let mine = {
            let mut core = self.core();
            core.mode_asks += 1;
            core.mode_asks
        };
        while let Err(err) = self.turn_mode(mode) {
            // 刚起来时可能还没放进轮换里（Antigravity 的「自动」要等五秒左右）
            let fresh = now_ms().saturating_sub(self.started) < FRESH.as_millis() as u64;
            if !fresh || err.downcast_ref::<Absent>().is_none() {
                return Err(err);
            }
            std::thread::sleep(Duration::from_secs(1));
            // 等的时候又选了别的：照后选的
            if self.core().mode_asks != mine {
                return Ok(());
            }
        }
        // 人自己选了：启动时选的不用再看
        if let Some(session) = self.session() {
            session.prove("");
        }
        Ok(())
    }

    /// 换成 `mode`。程序给了轮换的键的：按到状态行上是它为止，转了一圈没有的不再按；开面板选的照
    /// [`Self::set_option`]。
    fn turn_mode(&self, mode: &str) -> Result<()> {
        if self.by_plugin("option:mode") {
            return self.set_option("mode", mode);
        }
        let feature = self.default_act("option:mode")?;
        if feature.cycle.is_none() {
            return self.set_option("mode", mode);
        }
        let unable = || unsure(tr("无法切换到该权限模式，请切换到终端"));
        // 转了一圈没有：启动时没开放的，到终端里也换不了
        let missing = || Absent.into();
        self.cycle("mode", mode, &feature, &unable, &missing)
    }

    /// 头一次替人发话以前：启动时选的、休眠以前的权限模式生效了没有（见 [`Self::astray`]）。没生效的报原因，再发一次
    /// 就照现在的发。
    fn prove(&self) -> Result<()> {
        let session = (self.session()).ok_or_else(|| anyhow!(tr("终端已结束")))?;
        let Some(want) = session.unproven() else {
            return Ok(());
        };
        let why = self.astray(&want)?;
        session.prove("");
        why.map_or(Ok(()), |why| Err(anyhow!(why)))
    }

    /// 替人交话以前：权限模式 `want` 生效了没有。预设的命令是包装脚本、shell 里的别名，里面自己写着跳过确认的，选的
    /// 不算数（Claude Code 只认 `--dangerously-skip-permissions`）。比它宽松的换过去；换不了的，和以「完全访问」
    /// 启动、要的是「规划」的（它在「规划」里也不问）返回原因。状态行上读不出是哪种的不管。
    pub fn astray(&self, want: &str) -> Result<Option<String>> {
        let (session, plugin) = self.hands()?;
        let shown = |view: &View| view.screen == ScreenKind::Input && view.status.mode.is_some();
        let Some(now) = (self.judge(&session, &plugin, SHOWN, shown)).and_then(|v| v.status.mode)
        else {
            return Ok(None);
        };
        let loose = self.core().loose;
        let now = acts_as(&now, loose);
        if !fr_core::agent::looser(now, want) {
            return Ok(None);
        }
        let barred = want == PLAN && (now == FULL || loose);
        if !barred {
            match self.turn_mode(want) {
                Ok(()) => return Ok(None),
                Err(err) if crate::native::not_ready(&err) => return Err(err),
                Err(err) => crate::daemon::log(&format!(
                    "Session {} could not switch to the initial selection '{want}': {err:#}",
                    self.term
                )),
            }
        }
        Ok(Some(started_as(if barred { FULL } else { now }, want)))
    }

    /// 启动时选的权限模式生效了，以后换了的是人自己换的：不用再看。刚起来的还会变，过一会儿再认。
    pub(super) fn vouch(&self, session: &Session) {
        let since = self.started.max(self.opened);
        if now_ms().saturating_sub(since) < FRESH.as_millis() as u64 {
            return;
        }
        let Some(want) = session.unproven() else {
            return;
        };
        let core = self.core();
        let view = (core.view.as_ref()).filter(|view| view.screen == ScreenKind::Input);
        let now = view.and_then(|view| view.status.mode.as_deref());
        let drifted = |now| fr_core::agent::looser(acts_as(now, core.loose), &want);
        if now.is_some_and(|now| !drifted(now)) {
            session.prove("");
        }
    }

    /// 按轮换的键，按到状态行上的 `id`（`mode`、`effort`、`model`）是 `value` 为止；转了一圈没有的不再按
    /// （报 `missing`：这个模型没有这一档）。按了没反应的报 `unable`。
    ///
    /// 轮换要途经「完全访问」的（[`Feature::order`]）：停在那里的一会儿，程序做什么都不问。干活时不换；停着时轮到一半
    /// 换不下去的，接着往前按到不是它为止。
    ///
    /// 读数不在那份次序里的，底下可能有几档（以「完全访问」启动的 Antigravity，除了规划都读成它）：按了读数没变、屏幕
    /// 变了，也算过了一档。
    fn cycle(
        &self,
        id: &str,
        value: &str,
        feature: &Feature,
        unable: &dyn Fn() -> anyhow::Error,
        missing: &dyn Fn() -> anyhow::Error,
    ) -> Result<()> {
        let key = [feature.cycle.clone().unwrap_or_default()];
        let read = |view: &View| match id {
            "mode" => view.status.mode.clone(),
            "effort" => view.status.effort.clone(),
            _ => view.status.model.clone(),
        };
        let full = |mode: &Option<String>| id == "mode" && mode.as_deref() == Some(FULL);
        let (session, plugin) = self.hands()?;
        let _acting = self.acting(&session);
        let mut view = (self.now(&session, &plugin))
            .ok_or_else(|| unsure(tr("尚未识别程序的界面，请切换到终端")))?;
        view = self.at_input(&session, &plugin, view)?;
        let mut seen: Vec<Option<String>> = Vec::new();
        let mut presses = 0;
        let mut wide = None;
        let err = loop {
            if read(&view).is_none() && wide.is_none() {
                wide = self.widen(&session, &plugin, &mut view, |view| read(view).is_some())?;
            }
            let now = read(&view);
            if now.as_deref() == Some(value) {
                return Ok(());
            }
            let same = seen.last() == Some(&now);
            if (seen.contains(&now) && !same) || presses >= CYCLE {
                break missing();
            }
            let crosses = id == "mode" && crosses(&feature.order, now.as_deref(), value);
            if crosses && view.busy != Tri::No {
                break anyhow!(tr("程序正在工作，请在本轮结束后更换"));
            }
            if !same {
                seen.push(now.clone());
            }
            presses += 1;
            let several = now
                .as_ref()
                .is_some_and(|now| !feature.order.is_empty() && !feature.order.contains(now));
            let changed = |view: &View| view.screen != ScreenKind::Input || read(view) != now;
            let next = match several {
                true => self.press_past(&session, &plugin, &view, &key, changed),
                false => self.press(&session, &plugin, &view, &key, changed),
            };
            match next {
                Ok(Some(next)) => match on_input(&next) {
                    Ok(()) => view = next,
                    Err(err) => break err,
                },
                Ok(None) => break unable(),
                Err(err) => break err,
            }
        };
        // 停在「完全访问」上了，或者最后按的那一下正要换到它。本来就是它的不用管
        let last = seen.last().cloned().flatten();
        let at = |id: &str| feature.order.iter().position(|one| one == id);
        let next = (last.as_deref().and_then(at))
            .and_then(|at| feature.order.get((at + 1) % feature.order.len()));
        if full(&seen.first().cloned().flatten()) || !full(&last) && !full(&next.cloned()) {
            return Err(err);
        }
        // 弹出了别的框、按了没反应：等它过去，看得见输入框了接着往前按
        for _ in 0..2 {
            let input = |view: &View| view.screen == ScreenKind::Input;
            let Some(now) = self.judge(&session, &plugin, SHOWN, input) else {
                // 框盖着状态行，读不到换过去没有
                return Err(anyhow!(tr(
                    "无法切换到该权限模式，当前可能为「完全访问」，请切换到终端"
                )));
            };
            if !full(&read(&now)) {
                return Err(err);
            }
            let away = |view: &View| input(view) && !full(&read(view));
            if let Ok(Some(_)) = self.press(&session, &plugin, &now, &key, away) {
                return Err(err);
            }
        }
        Err(unsure(tr(
            "无法切换到该权限模式，当前为「完全访问」，请切换到终端",
        )))
    }

    /// 换成了：会话信息里先照换的写（记录里要等下一轮才有）。
    fn picked(&self, id: &str, value: &str) {
        {
            let mut core = self.core();
            let busy = core.told || core.open_turn || core.working_since.is_some();
            // `info.turn` 是里面的值上次变的那一轮：在跑的这一轮照条目
            let now = core.state.items.iter().map(|item| item.turn).max();
            let turn = busy.then(|| now.unwrap_or_default().max(core.info.turn));
            let picked = |was: &Option<String>| {
                Some(super::Picked {
                    value: value.to_string(),
                    was: was.clone(),
                    turn,
                })
            };
            match id {
                "model" => core.picked_model = picked(&core.info.model),
                "effort" => {
                    core.picked_effort = picked(&core.info.effort);
                    core.stale_effort = (core.view.as_ref())
                        .and_then(|view| view.status.effort.clone())
                        .filter(|now| now != value);
                }
                "mode" => core.picked_mode = picked(&core.info.mode),
                "tier" => core.tier = value.to_string(),
                _ => {}
            }
        }
        self.sync();
    }

    /// 写过了：马上追读记录，接下来一阵子照干活时的间隔读。
    pub(super) fn nudge(&self) {
        let mut core = self.core();
        core.records_at = None;
        core.active_at = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 列表里认子任务_截断的照开头_重名的照先后_认不准的不发() {
        let mate = |name: &str, title: &str| Mate {
            name: name.into(),
            title: title.into(),
            main: name == "main",
            ..Mate::default()
        };
        let sub = |id: &str, name: &str, title: &str| SubTalk {
            id: id.into(),
            name: name.into(),
            title: title.into(),
            ..SubTalk::default()
        };
        let list = |rows: &[(&str, &str)]| Mates {
            rows: (rows.iter())
                .map(|(name, title)| mate(name, title))
                .collect(),
            ..Mates::default()
        };
        let subs = [
            sub("a", "", "查测试"),
            sub("b", "写文档", "补一节说明"),
            sub("c", "", "查测试"),
        ];
        let find =
            |rows: &[(&str, &str)], at: usize| mate_of(&list(rows), Some(&subs[at]), &subs).ok();
        let all = [
            ("main", ""),
            ("general-purpose", "查测试"),
            ("写文档", "补一节…"),
            ("general-purpose", "查测试"),
        ];
        assert_eq!(mate_of(&list(&all), None, &subs).ok(), Some(0));
        assert_eq!(find(&all, 0), Some(1));
        assert_eq!(find(&all, 1), Some(2));
        assert_eq!(find(&all, 2), Some(3));
        // 没列出来的；两个同名的只列着一个，分不出是哪个
        assert_eq!(find(&all[..2], 1), None);
        assert_eq!(find(&all[..3], 0), None);
        assert_eq!(find(&all[..3], 2), None);
    }

    #[test]
    fn 框里是不是交的那一句_屏幕上会走样的字只比大半() {
        let same = |shown: &str, text: &str| {
            let draft = Draft {
                state: DraftState::Text,
                text: shown.into(),
                ..Draft::default()
            };
            same(&draft, text)
        };
        assert!(same("改一下 这个\n文件", "改一下\n这个文件"));
        assert!(!same("改一下这个文", "改一下这个文件"));
        assert!(!same("改一下这个文件吗", "改一下这个文件"));
        // 合成了一个字的、没画出来的表情和附加字符
        assert!(same("caf\u{e9}", "cafe\u{301}"));
        assert!(same("看  好", "看 ⚠\u{fe0f} 好"));
        assert!(same("✅", "✅"));
        // 泰文盖掉了几个，希伯来文倒着画
        assert!(same("ที่ภาษาไทย 泰文", "ที่นี่ ภาษาไทย 泰文"));
        assert!(same("希伯来 םולש", "שלום 希伯来"));
        assert!(same("か 浊点", "か\u{3099} 浊点"));
        // 别的话、多出来的字、只剩开头的不算
        assert!(!same("另一句", "ที่นี่ ภาษาไทย 泰文"));
        assert!(!same("ที่นี่ ภาษาไทย 泰文x", "ที่นี่ ภาษาไทย 泰文"));
        assert!(!same("看", "看 ⚠\u{fe0f} 这几个文件"));
    }

    #[test]
    fn 框里放不下_看得见的是那一句的末尾就算() {
        let same = |shown: &str, text: &str| {
            let draft = Draft {
                state: DraftState::Partial,
                text: shown.into(),
                ..Draft::default()
            };
            same(&draft, text)
        };
        let text = "第一段\n第二段很长 折成几行\n第三段";
        assert!(same("很长 折\n成几行\n第三段", text));
        assert!(!same("第一段\n第二段", text) && !same("另外的\n第三段", text));
        assert!(!same("", text));
    }

    #[test]
    fn 折成了摘要的比行数_字数() {
        let folded = |lines: Option<u64>, chars: Option<u64>| {
            let draft = Draft {
                state: DraftState::Folded,
                lines,
                chars,
                ..Draft::default()
            };
            same(&draft, "ab cd\nefg")
        };
        assert!(folded(None, None) && folded(Some(2), None) && !folded(Some(3), None));
        // 还没收完的
        assert!(folded(None, Some(9)) && folded(None, Some(7)) && !folded(None, Some(6)));
    }
}
