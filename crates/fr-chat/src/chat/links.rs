//! 回复里的路径、网址：行内代码整段是一个路径或网址的、正文里写的路径，问过主机确实在才变成链接
//! （不在的不算，认字的规则和终端里一样，见 `fr_core::term_link`）。单击（按不按 Ctrl 都一样）打开，
//! 右键出菜单，菜单各项和终端里的是同一份（[`fr_ui::link_open::items`]）。
//!
//! 界面库的 Markdown 组件只认 Markdown 写法的链接（左键、右键松开时都报是哪个链接），所以画之前把
//! 认出来的那几处在源里改写成链接（[`rewrite`]），指向 `kuai:` 开头的地址（[`dest`]）；选中复制出来的
//! 是画出来的字，不带这个地址。
//!
//! - 相对路径从会话开在的目录算，再试仓库根；`a/`、`b/` 开头的（git 改动里的写法）去掉再试。
//! - 正在写的那一条回复先不问：路径可能才写了一半。一轮结束时把问过不在的忘掉（这一轮新建的文件）。
//! - 网络路径（`\\主机\共享`）不主动问，见 [`fr_ui::link_open::network_path`]。

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::term_link::{self, Place, Target};
use fr_core::tf;
use fr_ui::link_open::{self, LinkAction, Open};
use fr_ui::open_with;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::{ChatEvent, ChatView};

/// 改写出来的链接指向的地址开头
const SCHEME: &str = "kuai:";
/// 一条回复里最多问这么多个路径
const PER_ITEM: usize = 40;
/// 比这长的不当路径问
const PATH_MAX: usize = 400;
/// 菜单顶上那一行最多显示这么多个字
const SHOWN_MAX: usize = 60;

/// 回复的 Markdown 源里能当链接的一处。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Spot {
    /// 在源里的字节范围（行内代码连同两边的反引号）
    pub(crate) range: Range<usize>,
    pub(crate) target: Target,
}

/// `text`（Markdown 源）里能当链接的各处，按先后：行内代码整段是一个网址、路径的，正文里的路径。
/// 代码块里的、已经是链接的（`[字](地址)`、`<地址>`）、正文里的网址（组件自己会认）不算。
pub(super) fn scan(text: &str) -> Vec<Spot> {
    let mut spots = Vec::new();
    // 代码块开着：围栏用的字、几个
    let mut fence: Option<(char, usize)> = None;
    // 上一行有没配上对的反引号（几个）：行内代码折到了这一行
    let mut carry: Option<usize> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        // 引用、缩进里的围栏也算
        let inner = body.trim_start_matches([' ', '\t', '>']);
        let run = |mark: char| inner.chars().take_while(|&c| c == mark).count();
        if let Some((mark, len)) = fence {
            let n = run(mark);
            if n >= len && inner[n..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        fence = ['`', '~'].into_iter().find_map(|mark| {
            let n = run(mark);
            (n >= 3 && (mark == '~' || !inner[n..].contains('`'))).then_some((mark, n))
        });
        if fence.is_some() {
            carry = None;
            continue;
        }
        if inner.is_empty() {
            carry = None;
            continue;
        }
        carry = scan_line(body, start, carry, &mut spots);
    }
    spots
}

/// 一行里从 `from` 起连着的反引号有几个。
fn ticks(bytes: &[u8], from: usize) -> usize {
    bytes[from..].iter().take_while(|&&b| b == b'`').count()
}

/// 从 `from` 起找正好 `n` 个连着的反引号，返回它开始的位置。
fn closing(bytes: &[u8], mut from: usize, n: usize) -> Option<usize> {
    while from < bytes.len() {
        if bytes[from] != b'`' {
            from += 1;
            continue;
        }
        let run = ticks(bytes, from);
        if run == n {
            return Some(from);
        }
        from += run;
    }
    None
}

/// 看一行。`carry`：上一行没配上对的反引号（几个），这一行先找它的另一半。返回这一行没配上对的。
fn scan_line(
    body: &str,
    base: usize,
    carry: Option<usize>,
    spots: &mut Vec<Spot>,
) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut at = 0;
    if let Some(n) = carry {
        match closing(bytes, 0, n) {
            Some(end) => at = end + n,
            None => return carry,
        }
    }
    let mut plain = at;
    while at < bytes.len() {
        match bytes[at] {
            // 转义的那个字照原样
            b'\\' => {
                at += 1;
                at += body[at..].chars().next().map_or(0, char::len_utf8);
            }
            b'`' => {
                scan_plain(&body[plain..at], base + plain, spots);
                let n = ticks(bytes, at);
                let Some(end) = closing(bytes, at + n, n) else {
                    return Some(n);
                };
                if let Some(target) = whole(body[at + n..end].trim()) {
                    spots.push(Spot {
                        range: base + at..base + end + n,
                        target,
                    });
                }
                at = end + n;
                plain = at;
            }
            // 已经是链接、图片的：整个跳过
            b'[' => match link_end(body, at) {
                Some(end) => {
                    scan_plain(&body[plain..at], base + plain, spots);
                    at = end;
                    plain = at;
                }
                None => at += 1,
            },
            // `<https://…>`、HTML 标签
            b'<' => match body[at..].find('>') {
                Some(len) if !body[at..at + len].contains(char::is_whitespace) => {
                    scan_plain(&body[plain..at], base + plain, spots);
                    at += len + 1;
                    plain = at;
                }
                _ => at += 1,
            },
            _ => at += 1,
        }
    }
    scan_plain(
        &body[plain.min(body.len())..],
        base + plain.min(body.len()),
        spots,
    );
    None
}

/// `[字](地址)`、`[字][名]` 从 `[` 起到哪结束；不是这两种写法是 None。
fn link_end(body: &str, open: usize) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut depth = 0usize;
    let mut at = open;
    let close = loop {
        match bytes.get(at)? {
            b'\\' => at += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break at;
                }
            }
            _ => {}
        }
        at += 1;
    };
    let (end_mark, mut depth) = match bytes.get(close + 1)? {
        b'(' => (b')', 0usize),
        b'[' => return body[close + 1..].find(']').map(|len| close + 1 + len + 1),
        _ => return None,
    };
    let mut at = close + 1;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 1,
            b'(' => depth += 1,
            b if *b == end_mark => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
        at += 1;
    }
}

/// 行内代码里的字整段是一个网址、路径（前面的 `@` 不算）。
fn whole(code: &str) -> Option<Target> {
    let lead = code.chars().take_while(|&c| c == '@').count();
    let covers =
        |link: &term_link::Link| link.span.start <= lead && link.span.end == code.chars().count();
    // 路径里有成对的括号（`教程（新版）.pdf`）时 link_at 在括号处断开、盖不满整段
    (term_link::link_at(code, lead).filter(covers))
        .or_else(|| term_link::bracketed_path_at(code, lead).filter(covers))
        .map(|link| link.target)
}

/// 正文的一段（没有行内代码、链接）里的路径。
fn scan_plain(seg: &str, base: usize, spots: &mut Vec<Spot>) {
    let mut chars = seg.char_indices().peekable();
    while let Some(&(start, c)) = chars.peek() {
        if !term_link::path_char(c) {
            chars.next();
            continue;
        }
        // 连着的一串能出现在路径里的字，后面紧跟着的 `(12,5)` 一起看
        let mut end = start;
        while let Some(&(at, c)) = chars.peek() {
            if !term_link::path_char(c) {
                break;
            }
            end = at + c.len_utf8();
            chars.next();
        }
        let tail = match seg[end..].starts_with('(') {
            true => seg[end..].find(')').map_or(0, |len| len + 1),
            false => 0,
        };
        let token = &seg[start..end + tail];
        let lead = token.chars().take_while(|&c| c == '@').count();
        let Some(link) = term_link::link_at(token, lead) else {
            continue;
        };
        if !matches!(link.target, Target::Path { .. }) {
            continue;
        }
        let byte = |n: usize| {
            token
                .char_indices()
                .nth(n)
                .map_or(token.len(), |(at, _)| at)
        };
        let range = base + start + byte(link.span.start)..base + start + byte(link.span.end);
        // 括号里的行号用上了：跳过它；没用上的照常往后看
        let with_tail = range.end > base + end;
        spots.push(Spot {
            range,
            target: link.target,
        });
        while with_tail && chars.peek().is_some_and(|&(at, _)| at < end + tail) {
            chars.next();
        }
    }
}

/// 纯文字（不是 Markdown）里能当链接的各处，按先后：网址、路径。
pub(super) fn scan_text(text: &str) -> Vec<Spot> {
    let mut spots: Vec<Spot> = Vec::new();
    let lower = text.to_ascii_lowercase();
    for (byte, _) in lower.match_indices("http") {
        if spots.last().is_some_and(|last| last.range.end > byte) {
            continue;
        }
        let at = text[..byte].chars().count();
        let Some(link) = term_link::link_at(text, at) else {
            continue;
        };
        if link.span.start != at || !matches!(link.target, Target::Url(_)) {
            continue;
        }
        let end = text[byte..]
            .char_indices()
            .nth(link.span.end - at)
            .map_or(text.len(), |(len, _)| byte + len);
        spots.push(Spot {
            range: byte..end,
            target: link.target,
        });
    }
    let mut paths = Vec::new();
    scan_plain(text, 0, &mut paths);
    paths.retain(|path| {
        !spots
            .iter()
            .any(|url| url.range.start < path.range.end && path.range.start < url.range.end)
    });
    spots.extend(paths);
    spots.sort_by_key(|spot| spot.range.start);
    spots
}

/// 纯文字的一段照原样交给 Markdown：ASCII 标点前加反斜杠（Windows 路径里的 `\.`、`\_`、`<…>` 不会
/// 被当成 Markdown），换行写成硬换行，行首的空格换成不换行空格（Markdown 会吃掉行首的空格，多行命令的
/// 缩进就没了）。`line_start`：这一段是不是从行首开始，写完时跟着更新。
fn escape_into(seg: &str, line_start: &mut bool, out: &mut String) {
    for c in seg.chars() {
        match c {
            '\r' => continue,
            '\n' => {
                out.push_str("  \n");
                *line_start = true;
                continue;
            }
            ' ' if *line_start => {
                out.push('\u{a0}');
                continue;
            }
            '\t' if *line_start => {
                out.push_str("\u{a0}\u{a0}\u{a0}\u{a0}");
                continue;
            }
            c if c.is_ascii_punctuation() => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
        *line_start = false;
    }
}

/// 纯文字改写成 Markdown：`keep` 说算数的各处变成链接（显示的字照原样），别的照原样（见
/// [`escape_into`]）。
pub(super) fn rewrite_plain(text: &str, spots: &[Spot], keep: impl Fn(&Spot) -> bool) -> String {
    let mut out = String::with_capacity(text.len() + spots.len() * 32 + 16);
    let (mut done, mut line_start) = (0, true);
    for spot in spots {
        if spot.range.start < done || !keep(spot) {
            continue;
        }
        escape_into(&text[done..spot.range.start], &mut line_start, &mut out);
        out.push('[');
        escape_into(&text[spot.range.clone()], &mut line_start, &mut out);
        out.push_str("](");
        out.push_str(&dest(&spot.target));
        out.push(')');
        done = spot.range.end;
    }
    escape_into(&text[done..], &mut line_start, &mut out);
    out
}

/// 把 `spots` 里 `keep` 说算数的各处改写成链接。
pub(super) fn rewrite(text: &str, spots: &[Spot], keep: impl Fn(&Spot) -> bool) -> String {
    let mut out = String::with_capacity(text.len() + spots.len() * 32);
    let mut done = 0;
    for spot in spots {
        if spot.range.start < done || !keep(spot) {
            continue;
        }
        out.push_str(&text[done..spot.range.start]);
        out.push('[');
        out.push_str(&text[spot.range.clone()]);
        out.push_str("](");
        out.push_str(&dest(&spot.target));
        out.push(')');
        done = spot.range.end;
    }
    out.push_str(&text[done..]);
    out
}

/// 链接指向的地址：`kuai:u:网址`、`kuai:p:行:列:路径`（没有行号、列号写 0），网址、路径里字母数字和
/// `-._~/` 以外的字节写成 `%XX`（括号、空格会让 Markdown 把地址截断）。
fn dest(target: &Target) -> String {
    let encode = |text: &str| {
        let mut out = String::with_capacity(text.len() + 8);
        for byte in text.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                    out.push(byte as char)
                }
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out
    };
    match target {
        Target::Url(url) => format!("{SCHEME}u:{}", encode(url)),
        Target::Path { path, line, col } => format!(
            "{SCHEME}p:{}:{}:{}",
            line.unwrap_or(0),
            col.unwrap_or(0),
            encode(path)
        ),
    }
}

/// [`dest`] 写的地址换回来；不是它写的是 None。
fn parse_dest(url: &str) -> Option<Target> {
    let decode = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let hex = (bytes[at] == b'%')
                .then(|| text.get(at + 1..at + 3))
                .flatten()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            match hex {
                Some(byte) => {
                    out.push(byte);
                    at += 3;
                }
                None => {
                    out.push(bytes[at]);
                    at += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    let rest = url.strip_prefix(SCHEME)?;
    if let Some(url) = rest.strip_prefix("u:") {
        return Some(Target::Url(decode(url)));
    }
    let mut parts = rest.strip_prefix("p:")?.splitn(3, ':');
    let line: u32 = parts.next()?.parse().ok()?;
    let col: u32 = parts.next()?.parse().ok()?;
    Some(Target::Path {
        path: decode(parts.next()?),
        line: (line > 0).then_some(line),
        col: (col > 0).then_some(col),
    })
}

/// 点的链接指向哪、菜单顶上写什么：改写出来的按 [`parse_dest`]，回复里自己写的 Markdown 链接按
/// 终端里超链接的规则认。
fn clicked(url: &str) -> Option<(String, Target)> {
    let target = parse_dest(url).or_else(|| term_link::hyperlink_target(url.trim()))?;
    let shown = match &target {
        Target::Url(url) => url.clone(),
        Target::Path {
            path,
            line: Some(line),
            ..
        } => format!("{path}:{line}"),
        Target::Path { path, .. } => path.clone(),
    };
    Some((shown, target))
}

/// 点了链接要做什么。
#[derive(Clone, Copy)]
enum Want {
    Open,
    /// 右键：在这里弹菜单
    Menu(Point<Pixels>),
}

/// 点的时候那个路径还没问过：问到了再做。
struct Pending {
    path: String,
    at: Option<(u32, u32)>,
    shown: String,
    want: Want,
    window: AnyWindowHandle,
}

/// 链接这一块的状态（[`ChatView`] 里的 `links`）。
#[derive(Default)]
pub(super) struct Links {
    /// 问过的路径（回复里的写法）：在哪、是不是目录；不在的是 None
    checked: HashMap<String, Option<(Place, bool)>>,
    asking: HashSet<String>,
    /// 攒着要问的（连同点了以后才问的网络路径）、正在问的那一批
    queue: Vec<(String, bool)>,
    task: Option<Task<()>>,
    /// 改写好的回复（按行的 key）：原文多长、改写成什么。问到新结果时清掉
    cache: HashMap<String, (usize, SharedString)>,
    pending: Option<Pending>,
    /// 开着的链接菜单：开在哪
    menu: Option<(Point<Pixels>, Entity<PopupMenu>)>,
    menu_closed: Option<Subscription>,
}

impl ChatView {
    /// 程序换了工作树（[`fr_core::agent::Info::work`]）：问过的路径照原来的算的，全部重问。
    pub(super) fn rebase_links(&mut self) {
        self.links.checked.clear();
        self.links.cache.clear();
    }

    /// 仓库通道：问路径在不在、读主机上的文件。
    fn link_channel(&self) -> Channel {
        match self.local() {
            true => Channel::Local,
            false => Channel::Remote(self.conn.clone()),
        }
    }

    /// 回复 `text` 里确实在的路径、行内代码里的网址改写成链接；没问过的路径去问，问到了重画。
    /// `key` 是这一行的 key。
    pub(super) fn linked(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> SharedString {
        if let Some((len, done)) = self.links.cache.get(key)
            && *len == text.len()
        {
            return done.clone();
        }
        let spots = scan(text);
        // 正在写的那一条：路径可能才写了一半，先不问
        let writing = self.state.info.status.busy()
            && self.state.items.last().is_some_and(|last| last.id == key);
        if !writing {
            self.ask_spots(&spots, cx);
        }
        let checked = &self.links.checked;
        let done: SharedString = rewrite(text, &spots, |spot| match &spot.target {
            Target::Url(_) => true,
            Target::Path { path, .. } => matches!(checked.get(path), Some(Some(_))),
        })
        .into();
        if !writing {
            self.links
                .cache
                .insert(key.to_string(), (text.len(), done.clone()));
        }
        done
    }

    /// 纯文字（卡片的标题、说明、程序的提问、提示）改写成交给 Markdown 组件的写法：确实在的路径、
    /// 网址变成链接，别的照原样显示（见 [`rewrite_plain`]）。`key` 每段不同。
    pub(super) fn linked_plain(
        &mut self,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> SharedString {
        if let Some((len, done)) = self.links.cache.get(key)
            && *len == text.len()
        {
            return done.clone();
        }
        let spots = scan_text(text);
        self.ask_spots(&spots, cx);
        let checked = &self.links.checked;
        let done: SharedString = rewrite_plain(text, &spots, |spot| match &spot.target {
            Target::Url(_) => true,
            Target::Path { path, .. } => matches!(checked.get(path), Some(Some(_))),
        })
        .into();
        self.links
            .cache
            .insert(key.to_string(), (text.len(), done.clone()));
        done
    }

    /// 没问过的路径去问在不在（一段最多问 [`PER_ITEM`] 个），问到了重画。
    fn ask_spots(&mut self, spots: &[Spot], cx: &mut Context<Self>) {
        let mut asked = 0;
        for spot in spots {
            let Target::Path { path, .. } = &spot.target else {
                continue;
            };
            if asked >= PER_ITEM
                || path.len() > PATH_MAX
                || self.links.checked.contains_key(path)
                || !self.links.asking.insert(path.clone())
            {
                continue;
            }
            asked += 1;
            self.links.queue.push((path.clone(), true));
        }
        self.ask_links(cx);
    }

    /// 路径 `raw` 可能指的几处，挨个问：从会话开在的目录算、从仓库根算；程序切到了别的工作树
    /// （[`fr_core::agent::Info::work`]）的只从那个工作树算，不回落到原来的；`a/`、`b/` 开头的去掉
    /// 再试。`passive`：不是人点的，不碰网络路径。
    fn link_places(&self, raw: &str, passive: bool) -> Vec<Place> {
        let root = &self.entry.path;
        let home = Some(self.conn.hello.home.as_str()).filter(|home| !home.is_empty());
        let (cwd, work) = (&self.state.info.cwd, &self.state.info.work);
        let mut tries: Vec<Place> = Vec::new();
        let mut add = |place: Option<Place>| {
            if let Some(place) = place
                && !tries.contains(&place)
            {
                tries.push(place);
            }
        };
        for path in term_link::alternatives(raw) {
            if !work.is_empty() {
                add(term_link::resolve_at(root, work, home, path));
                continue;
            }
            if !cwd.is_empty() {
                add(term_link::resolve_at(root, cwd, home, path));
            }
            add(term_link::resolve(root, "", path));
        }
        if passive {
            tries.retain(
                |place| !matches!(place, Place::Outside(path) if link_open::network_path(path)),
            );
        }
        tries
    }

    /// 攒着的路径去问（一批一起问）；正在问时等这一批回来再问下一批。
    fn ask_links(&mut self, cx: &mut Context<Self>) {
        if self.links.task.is_some() || self.links.queue.is_empty() {
            return;
        }
        let batch: Vec<(String, Vec<Place>)> = std::mem::take(&mut self.links.queue)
            .into_iter()
            .map(|(path, passive)| {
                let places = self.link_places(&path, passive);
                (path, places)
            })
            .collect();
        let channel = self.link_channel();
        let (root, local) = (self.entry.path.clone(), self.local());
        self.links.task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let found = futures::future::join_all(batch.into_iter().map(|(path, places)| {
                let (channel, root, executor) = (&channel, &root, &executor);
                async move {
                    for place in places {
                        let dir =
                            link_open::is_dir(Some(channel), root, local, &place, executor).await;
                        if let Some(dir) = dir {
                            return (path, Some((place, dir)));
                        }
                    }
                    (path, None)
                }
            }))
            .await;
            let clicked = this
                .update(cx, |this, cx| {
                    this.links.task = None;
                    for (path, found) in found {
                        this.links.asking.remove(&path);
                        this.links.checked.insert(path, found);
                    }
                    this.links.cache.clear();
                    this.ask_links(cx);
                    cx.notify();
                    this.links
                        .pending
                        .take_if(|pending| this.links.checked.contains_key(&pending.path))
                })
                .ok()
                .flatten();
            if let Some(pending) = clicked {
                cx.update_window(pending.window, |_, window, cx| {
                    this.update(cx, |this, cx| this.link_answered(pending, window, cx))
                        .ok();
                })
                .ok();
            }
        }));
    }

    /// 点的时候还没问过的路径问到了。
    fn link_answered(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        let Pending {
            path,
            at,
            shown,
            want,
            ..
        } = pending;
        match self.links.checked.get(&path).cloned().flatten() {
            Some(found) => self.link_do(want, shown, link_open::opening(found, at), window, cx),
            None => fr_ui::shell::report(Err(tf!("无法打开：{path}", path)), window, cx),
        }
    }

    /// 一轮结束：问过不在的忘掉（这一轮可能新建了），下次画到时再问。
    pub(super) fn forget_missing_links(&mut self) {
        let before = self.links.checked.len();
        self.links.checked.retain(|_, found| found.is_some());
        if self.links.checked.len() != before {
            self.links.cache.clear();
        }
    }

    /// 回复里的链接上松开了鼠标：左键打开，右键弹菜单。网址在浏览器里打开（主机上的本地地址先转发到
    /// 本机）；仓库里的文件到文件页打开，仓库外的用系统的程序打开（主机上的取一份副本）。
    pub(super) fn link_clicked(
        &mut self,
        url: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let want = match event {
            ClickEvent::Mouse(click) => match click.up.button {
                MouseButton::Left => Want::Open,
                MouseButton::Right => Want::Menu(click.up.position),
                _ => return,
            },
            _ => Want::Open,
        };
        let Some((shown, target)) = clicked(url) else {
            // 别的协议（`mailto:`）：交给系统
            if matches!(want, Want::Open) {
                fr_ui::shell::report(fr_ui::shell::open_link(url.trim()), window, cx);
            }
            return;
        };
        let (path, at) = match target {
            Target::Url(url) => return self.link_do(want, shown, Open::Url(url), window, cx),
            Target::Path { path, line, col } => (path, line.map(|line| (line, col.unwrap_or(1)))),
        };
        if let Some(Some(found)) = self.links.checked.get(&path).cloned() {
            return self.link_do(want, shown, link_open::opening(found, at), window, cx);
        }
        // 没问过，或者问过不在（可能后来有了）：现在问，问到了再做
        if self.links.asking.insert(path.clone()) {
            self.links.queue.push((path.clone(), false));
        }
        self.links.pending = Some(Pending {
            path,
            at,
            shown,
            want,
            window: window.window_handle(),
        });
        self.ask_links(cx);
    }

    fn link_do(
        &mut self,
        want: Want,
        shown: String,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match want {
            Want::Menu(position) => self.link_menu(position, shown, open, window, cx),
            Want::Open => match open {
                Open::Url(url) => self.link_action(LinkAction::Url(url), window, cx),
                Open::Repo { path, at, dir } => {
                    self.link_action(LinkAction::Files { path, at, dir }, window, cx)
                }
                Open::Outside { path, dir: true } => {
                    self.link_action(LinkAction::OutsideDir(path), window, cx)
                }
                Open::Outside { path, dir: false } => {
                    self.link_action(LinkAction::OutsideFile(path), window, cx)
                }
            },
        }
    }

    /// 在 `position` 弹出链接的菜单：顶上一行是认出来的写法，下面是它能做的事。
    fn link_menu(
        &mut self,
        position: Point<Pixels>,
        shown: String,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let (root, local) = (self.entry.path.clone(), self.local());
        let back = self.input.focus_handle(cx);
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            let menu = menu
                .action_context(back)
                .label(link_open::middle_cut(&shown, SHOWN_MAX))
                .separator();
            link_open::items(
                menu,
                open,
                Some((root.as_str(), local)),
                &|label, action, _| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.link_action(action.clone(), window, cx))
                            .ok();
                    })
                },
            )
        });
        self.links.menu_closed = Some(cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
            this.links.menu = None;
            cx.notify();
        }));
        menu.focus_handle(cx).focus(window, cx);
        self.links.menu = Some((position, menu));
        cx.notify();
    }

    /// 开着的链接菜单（画在最上面一层）。
    pub(super) fn render_link_menu(&self) -> Option<AnyElement> {
        let (position, menu) = self.links.menu.clone()?;
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.))
                    .child(menu),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element(),
        )
    }

    /// 链接菜单里点了一项（单击链接是其中的第一项）。
    fn link_action(&mut self, action: LinkAction, window: &mut Window, cx: &mut Context<Self>) {
        let unreachable = || Err(tr("主机未连接，无法读取此文件。").to_string());
        match action {
            LinkAction::Files { path, at, dir } => cx.emit(ChatEvent::OpenFile { path, at, dir }),
            LinkAction::Browser(path) => {
                let channel = Some(self.link_channel());
                open_with::open_in_browser(&self.entry, channel, &path, window, cx);
            }
            LinkAction::Default(path) if self.local() => {
                let full = open_with::full_path(&self.entry.path, false, &path);
                fr_ui::shell::open_file(&full, window, cx);
            }
            LinkAction::Default(path) => {
                open_with::open_copy(self.link_channel(), &self.entry.path, &path, window, cx)
            }
            LinkAction::Url(url) => match self.entry.server.clone() {
                Some(host) if fr_ui::port_forward::loopback(&url).is_some() => {
                    fr_ui::hooks::with_app(cx, move |app, window, cx| {
                        fr_ui::port_forward::open(app, host, url, window, cx);
                    });
                }
                _ => fr_ui::shell::report(fr_ui::shell::open_link(&url), window, cx),
            },
            LinkAction::OutsideFile(path) if self.local() => {
                fr_ui::shell::open_file(&path, window, cx)
            }
            // 主机上仓库外的文件：取一份副本用默认程序打开
            LinkAction::OutsideFile(path) => match link_open::remote_split(&path) {
                Some((root, rel)) => {
                    open_with::open_copy(self.link_channel(), &root, &rel, window, cx)
                }
                None => fr_ui::shell::report(unreachable(), window, cx),
            },
            LinkAction::OutsideDir(path) if self.local() => {
                fr_ui::shell::report(fr_ui::shell::open_folder(&path), window, cx)
            }
            LinkAction::OutsideDir(path) => {
                cx.write_to_clipboard(ClipboardItem::new_string(path));
                let text = tr("主机上仓库外的目录无法在此打开，已复制路径。");
                fr_ui::shell::report(Err(text.into()), window, cx);
            }
            LinkAction::Reveal(path) => {
                fr_ui::shell::report(fr_ui::shell::reveal_in_explorer(&path), window, cx)
            }
            LinkAction::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        }
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：`gpui_kit::*` 里有一个叫 `test` 的属性宏
    use super::{Target, dest, parse_dest, rewrite, rewrite_plain, scan, scan_text};

    fn path(path: &str) -> Target {
        Target::Path {
            path: path.into(),
            line: None,
            col: None,
        }
    }

    /// 认出来的各处：源里的那几个字、指向哪。
    fn found(text: &str) -> Vec<(&str, Target)> {
        scan(text)
            .into_iter()
            .map(|spot| (&text[spot.range], spot.target))
            .collect()
    }

    #[test]
    fn 行内代码整段是路径或网址的算() {
        let text =
            "打开 `docs/design/a.html`（双击），截图在 `shots/v1-*.png`，运行 `cargo test -p x`。";
        assert_eq!(
            found(text),
            vec![("`docs/design/a.html`", path("docs/design/a.html"))]
        );
        assert_eq!(
            found("见 `src/main.rs:12:5` 和 ``http://localhost:3000/a``"),
            vec![
                (
                    "`src/main.rs:12:5`",
                    Target::Path {
                        path: "src/main.rs".into(),
                        line: Some(12),
                        col: Some(5),
                    }
                ),
                (
                    "``http://localhost:3000/a``",
                    Target::Url("http://localhost:3000/a".into())
                ),
            ]
        );
        // 路径里有成对的括号
        assert_eq!(
            found("PDF：`docs/教程（新版）.pdf`"),
            vec![("`docs/教程（新版）.pdf`", path("docs/教程（新版）.pdf"))]
        );
    }

    #[test]
    fn 正文里的路径算_网址和已有的链接不算() {
        let text = "改了 crates/fr-app/src/chat/mod.rs 和 README.md。见 https://example.com/a/b.html \
                    和 [架构](docs/架构.md)、<https://x.dev/y.md>。";
        assert_eq!(
            found(text),
            vec![
                (
                    "crates/fr-app/src/chat/mod.rs",
                    path("crates/fr-app/src/chat/mod.rs")
                ),
                ("README.md", path("README.md")),
            ]
        );
        // 行号写在括号里的
        assert_eq!(
            found("错误在 Foo.cs(12,5) 附近"),
            vec![(
                "Foo.cs(12,5)",
                Target::Path {
                    path: "Foo.cs".into(),
                    line: Some(12),
                    col: Some(5),
                }
            )]
        );
    }

    #[test]
    fn 代码块里的不算() {
        let text =
            "看 a/b.rs\n\n```sh\ncat src/main.rs\n```\n\n> ~~~\n> x/y.md\n> ~~~\n\n再看 c/d.rs\n";
        assert_eq!(
            found(text),
            vec![("a/b.rs", path("a/b.rs")), ("c/d.rs", path("c/d.rs"))]
        );
        // 折到下一行的行内代码：里面的不单独认
        assert_eq!(
            found("运行 `cat a/b.rs\nc/d.rs` 后看 e/f.rs"),
            vec![("e/f.rs", path("e/f.rs"))]
        );
    }

    #[test]
    fn 改写成链接_地址能换回来() {
        let text = "见 `docs/a.md:3` 和 docs/架构.md。";
        let spots = scan(text);
        assert_eq!(
            rewrite(text, &spots, |_| true),
            "见 [`docs/a.md:3`](kuai:p:3:0:docs/a.md) 和 \
             [docs/架构.md](kuai:p:0:0:docs/%E6%9E%B6%E6%9E%84.md)。"
        );
        // 不算数的照原样
        assert_eq!(rewrite(text, &spots, |_| false), text);
        for target in [
            Target::Url("http://localhost:3000/a?b=1&c=(2)".into()),
            Target::Path {
                path: r"C:\work\a b(1).txt".into(),
                line: Some(3),
                col: None,
            },
            path("docs/架构.md"),
        ] {
            let url = dest(&target);
            assert!(!url.contains(['(', ')', ' ', '\\']), "{url}");
            assert_eq!(parse_dest(&url), Some(target));
        }
        assert_eq!(parse_dest("docs/a.md"), None);
    }

    /// 纯文字（卡片、提示）：路径、网址都认，网址里的路径不另算。
    #[test]
    fn 纯文字里的路径和网址() {
        let text = "截图在 C:\\Users\\dev\\.config\\shots\\v2-shut.png（五栏），见 https://x.dev/a/b.md 和 docs/架构.md。";
        let spots: Vec<(&str, Target)> = scan_text(text)
            .into_iter()
            .map(|spot| (&text[spot.range], spot.target))
            .collect();
        assert_eq!(
            spots,
            vec![
                (
                    "C:\\Users\\dev\\.config\\shots\\v2-shut.png",
                    path("C:\\Users\\dev\\.config\\shots\\v2-shut.png")
                ),
                (
                    "https://x.dev/a/b.md",
                    Target::Url("https://x.dev/a/b.md".into())
                ),
                ("docs/架构.md", path("docs/架构.md")),
            ]
        );
    }

    /// 纯文字交给 Markdown 前：标点转义（反斜杠、`<…>`、`*` 照原样显示），换行是硬换行；算数的变成
    /// 链接，显示的字照原样。
    #[test]
    fn 纯文字照原样显示() {
        let text = "运行 <cmd> 前看 a\\_b*c\n1. 第二行";
        assert_eq!(
            rewrite_plain(text, &scan_text(text), |_| false),
            "运行 \\<cmd\\> 前看 a\\\\\\_b\\*c  \n1\\. 第二行"
        );
        let text = "改 C:\\a\\.b\\x.rs？";
        let linked = rewrite_plain(text, &scan_text(text), |_| true);
        assert_eq!(
            linked,
            format!(
                "改 [C\\:\\\\a\\\\\\.b\\\\x\\.rs]({})？",
                dest(&path("C:\\a\\.b\\x.rs"))
            )
        );
        // 多行命令的缩进留着（行首空格换成不换行空格），行中间的空格、Windows 的 \r\n 照常
        let text = "if a:\r\n  run  x\n\tend";
        assert_eq!(
            rewrite_plain(text, &scan_text(text), |_| false),
            "if a\\:  \n\u{a0}\u{a0}run  x  \n\u{a0}\u{a0}\u{a0}\u{a0}end"
        );
    }
}
