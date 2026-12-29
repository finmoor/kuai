//! 终端屏幕上的字：认输入区、认出发出去的消息、在往回翻的记录里找到这条消息。
//!
//! 终端的三样东西用它（设计见 `docs/design/terminal-scroll/`）：往回翻时输入区固定在底下（客户端认
//! 输入区）；左边的消息刻度（kuaid 在按回车的那一刻认出消息记下来，客户端到往回翻的记录里找它在哪
//! 一行、跳过去）。kuaid 和客户端用的是同一个终端仿真库，各自把屏幕读成一行行的字交给这里，规则只有
//! 这一份。
//!
//! 都是看屏幕猜的，各家程序画法不一样，认不出来时宁可不认（不固定、不记），不出错乱：
//! - Claude Code（主屏模式）：输入框是「一整行横线、`❯ ` 开头的输入行、一整行横线」，下面一两行
//!   状态。发出去的消息在往回翻的记录里是一行 `❯ 消息`。
//! - Codex 这类：输入行 `› ` 开头，下面是提示行，没有横线。
//! - shell：提示符那一行，`PS 路径> `、`user@host:~$ `、`# `、`❯ `。

use std::ops::Range;

use crate::protocol::{TERM_MARKS, TermMark};

/// 屏幕上的一行字。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// 这一行的字（宽字符只算一次）。行尾的空格去掉，写满折到下一行的留着：那是这一行的字（命令
    /// 正好在空格那里折开），接下一行时少了它，`1..60 | %` 就成了 `1..60| %`
    pub text: String,
    /// 这一行有字且写满了，接着写到下一行
    pub wraps: bool,
    /// 行尾这么多个字是淡色的（见 [`Shade::Faint`]），不是打的字
    pub faint: usize,
}

/// 屏幕上一格字的样子：认消息时要分出哪些不是打的字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    Plain,
    /// 淡色字：PowerShell、zsh、fish 在光标后面用灰字给的建议（回车时不算），Claude Code 空输入框里的
    /// 占位提示
    Faint,
    /// 程序自己画的光标（反色的一格，Claude Code 的）：夹在淡色字中间不打断它
    Cursor,
}

impl Shade {
    /// 一格字算什么：反色的是程序自己画的光标；淡色的（SGR 2，PowerShell 的建议、Claude Code 的占位
    /// 提示），或者在光标后面（`after`）的灰色字（zsh、fish 的建议、OpenCode mini 的占位提示）。光标前面的灰色字
    /// 不算：PowerShell 把 `-Format` 这类参数也画成灰色。
    pub fn of(inverse: bool, dim: bool, gray: bool, after: bool) -> Shade {
        match (inverse, dim || (after && gray)) {
            (true, _) => Shade::Cursor,
            (false, true) => Shade::Faint,
            (false, false) => Shade::Plain,
        }
    }
}

impl Row {
    pub fn new(text: impl Into<String>) -> Row {
        Row::from_cells(text.into().chars().map(|c| (c, Shade::Plain)), false)
    }

    /// 屏幕上的一格是哪几个字：字本身，叠在上面的附加字符（`marks`：表情后面的变体选择符、连接符，声调，泰文、
    /// 印地文的元音）。空格上叠的、看不出样子的零宽字符（零宽空格、换方向的）不算。制表符当空格：它占的那几格
    /// 后面本来就是空着的。
    pub fn cell<'a>(
        c: char,
        marks: Option<&'a [char]>,
        shade: Shade,
    ) -> impl Iterator<Item = (char, Shade)> + 'a {
        let c = if c == '\t' { ' ' } else { c };
        let marks = marks.filter(|_| !c.is_whitespace()).unwrap_or_default();
        let seen = |c: &char| {
            !matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}')
                && !matches!(*c as u32, 0x202a..=0x202e | 0x2060..=0x206f)
        };
        std::iter::once(c)
            .chain(marks.iter().copied().filter(seen))
            .map(move |c| (c, shade))
    }

    /// 一格一格拼成一行，记下行尾连着的淡色字有几个（中间的空格、程序画的光标不打断）。不换行的空格
    /// 当普通空格：Claude Code 输入框里提示符后面是它（`❯` 加 U+00A0），往回翻的记录里是普通空格。
    pub fn from_cells(cells: impl IntoIterator<Item = (char, Shade)>, wraps: bool) -> Row {
        let mut cells: Vec<(char, Shade)> = cells
            .into_iter()
            .map(|(c, shade)| (if c == '\u{a0}' { ' ' } else { c }, shade))
            .collect();
        // ConPTY 会把 OpenCode mini 用空格填满的间隔行也标成折行，输入和历史里的提示符在空行后另起。
        let wraps = wraps && cells.iter().any(|(c, _)| !c.is_whitespace());
        while !wraps && cells.last().is_some_and(|(c, _)| c.is_whitespace()) {
            cells.pop();
        }
        let tail = cells
            .iter()
            .rev()
            .take_while(|(c, shade)| *shade != Shade::Plain || c.is_whitespace())
            .collect::<Vec<_>>();
        let faint = match tail.iter().any(|(_, shade)| *shade == Shade::Faint) {
            true => tail.len(),
            false => 0,
        };
        Row {
            text: cells.iter().map(|(c, _)| c).collect(),
            wraps,
            faint,
        }
    }

    /// 去掉行尾的淡色字。
    fn typed(&self) -> &str {
        let keep = self.text.chars().count().saturating_sub(self.faint);
        let end = self
            .text
            .char_indices()
            .nth(keep)
            .map_or(self.text.len(), |(at, _)| at);
        &self.text[..end]
    }
}

/// 写满折到下一行的一行，最后一格（`last`）是不是放不下宽字留的空位、不是字：下一行开头是宽字
/// （`next_wide`）、这一格是空格。终端自己折的时候会标出这一格（alacritty 的
/// `LEADING_WIDE_CHAR_SPACER`，读的时候已经跳过），经 ConPTY 来的是它写的一个普通空格，和正好打在
/// 最后一格的空格分不出来：都当成空位。中文折行时常有这一格，正好在最后一格打空格、下一行又是中文
/// 开头的少，错了也只少一个空格。
pub fn padded(last: char, next_wide: bool) -> bool {
    next_wide && last == ' '
}

/// 一条消息最多记这么多个字
const MESSAGE_MAX: usize = 2000;
/// 到往回翻的记录里找消息时，拿消息开头的这么多个字去比
const NEEDLE: usize = 24;

/// 输入区是屏幕上的哪几行：从 [`input_start`] 起，到下面最后一行有字的（再往下空着的不算，Claude
/// Code 刚开、改了窗口大小以后屏幕没写满，下面空着好几行）。认不出来，或者比屏幕的三分之一还高（比如
/// 在输入框里写了很长一段）时是 `None`：往回翻时整屏照常滚，和没有这个功能时一样。
pub fn input_area(rows: &[Row], cursor: usize, cursor_shown: bool) -> Option<Range<usize>> {
    let top = input_start(rows, cursor, cursor_shown)?;
    let last = rows
        .iter()
        .rposition(|row| !row.text.trim().is_empty())
        .map_or(top, |last| last.max(top));
    (last + 1 - top <= rows.len() / 3).then_some(top..last + 1)
}

/// 输入区从第几行起，不管多高：
/// - 光标在、停在 PowerShell 多行语句的续行（`>> `）上的：这条语句开头的提示符那一行（见
///   [`statement_start`]）。
/// - 光标在、停在提示符那一行（上面不是横线）的：这一行。shell 里刚退出 Claude Code 时，它最后的
///   输入框还留在提示符上面，不能当成输入框。
/// - 光标往上有一整行横线、下一行是提示符开头的（Claude Code 的输入框），从这条横线起。往上最多找
///   三分之一屏有字的行，空行不算：Claude Code 藏起来的真光标停在下面的状态行上，改了窗口大小以后
///   输入框画在屏幕上面、光标停在最底下。所以不是找最近的那条横线。
/// - 不然是光标所在的那一行（折到下一行的，从这一行的头起）。
fn input_start(rows: &[Row], cursor: usize, cursor_shown: bool) -> Option<usize> {
    if cursor >= rows.len() {
        return None;
    }
    let line = line_start(rows, cursor);
    let in_box = line > 0 && is_edge(&rows[line - 1].text);
    if cursor_shown && !in_box {
        if let Some(start) = statement_start(rows, line) {
            return Some(start);
        }
        if prompt_rest(&logical(rows, line)).is_some() {
            return Some(line);
        }
    }
    let mut seen = 0;
    for at in (0..=cursor).rev() {
        if rows[at].text.trim().is_empty() {
            continue;
        }
        let edge = &rows[at].text;
        if is_edge(edge) && rows.get(at + 1).is_some_and(starts_input) || clipped(edge, '↑') {
            return Some(at);
        }
        seen += 1;
        if seen > rows.len() / 3 {
            break;
        }
    }
    Some(line)
}

/// 这一行是折过来的话，往上找到它开头的那一行。
fn line_start(rows: &[Row], mut at: usize) -> usize {
    while at > 0 && rows[at - 1].wraps {
        at -= 1;
    }
    at
}

/// 从第 `start` 行起、连同写满折下去的几行连起来的字（提示符很长时，提示符自己就可能折开）。
fn logical(rows: &[Row], start: usize) -> String {
    let mut text = String::new();
    for row in &rows[start..] {
        text.push_str(&row.text);
        if !row.wraps {
            break;
        }
    }
    text
}

/// PowerShell 多行语句的续行（PSReadLine 默认的续行提示符 `>> `）后面的字。
fn continuation(text: &str) -> Option<&str> {
    let rest = unbox(text).strip_prefix(">>")?;
    match rest.is_empty() {
        true => Some(""),
        false => rest.strip_prefix(' '),
    }
}

/// PowerShell 多行语句（`if (…) {` 按回车以后一行行的 `>> `）：第 `line` 行是续行时，往上跨过别的
/// 续行，到这条语句开头 `PS …> ` 的那一行。最多往上找三分之一屏，中间夹着别的、找不到提示符那一行
/// 的是 `None`。
fn statement_start(rows: &[Row], line: usize) -> Option<usize> {
    continuation(&rows[line].text)?;
    let mut at = line;
    for _ in 0..rows.len() / 3 {
        if at == 0 {
            return None;
        }
        at = line_start(rows, at - 1);
        let text = logical(rows, at);
        if unbox(&text).trim_start().starts_with("PS ") && prompt_rest(&text).is_some() {
            return Some(at);
        }
        continuation(&text)?;
    }
    None
}

/// 光标停在 PowerShell 多行语句的续行上：按回车时读出来的消息是这条语句到现在的几行，接着上一次
/// 按回车记下的（见 [`record`]）。
pub fn continued(rows: &[Row], cursor: usize, cursor_shown: bool) -> bool {
    cursor_shown && cursor < rows.len() && statement_start(rows, line_start(rows, cursor)).is_some()
}

/// 把按回车时读出来的一条消息记进 `marks`（从早到晚，最多 [`TERM_MARKS`] 条）。光标在 PowerShell
/// 多行语句的续行上（`continued`）、上一条记的就是这条语句前面的几行时换掉它：一条语句只记一条，
/// 每按一次回车多几行，不然一条 `if` 语句能记成三四条。
pub fn record(marks: &mut Vec<TermMark>, text: String, continued: bool, at: u64) {
    let grows = |prev: &str| {
        text.strip_prefix(prev)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\n'))
    };
    match marks.last_mut() {
        Some(last) if continued && grows(&last.text) => *last = TermMark { text, at },
        _ => {
            marks.push(TermMark { text, at });
            let over = marks.len().saturating_sub(TERM_MARKS);
            marks.drain(..over);
        }
    }
}

/// 按回车的那一刻，屏幕上的输入区里写着的消息（去掉提示符和末尾的淡色字）。空的、认出是在选菜单
/// （Claude Code 问「要不要执行」时的「❯ 1. Yes」、问「信任这个文件夹吗」时的「❯ No, exit」）的
/// 不算。`cursor_shown`：程序没把光标藏起来。
pub fn message(rows: &[Row], cursor: usize, cursor_shown: bool) -> Option<String> {
    let top = input_start(rows, cursor, cursor_shown)?;
    let boxed = is_edge(&rows[top].text);
    // 框放不下，开头几行没画出来
    if clipped(&rows[top].text, '↑') {
        return None;
    }
    let mut lines: Vec<&Row> = match boxed {
        // 输入框：两条横线之间
        true => rows[top + 1..]
            .iter()
            .take_while(|row| !is_edge(&row.text))
            .collect(),
        // 提示符那一行，连同折到下面的
        false => {
            let mut end = cursor;
            while end + 1 < rows.len() && rows[end].wraps {
                end += 1;
            }
            if !cursor_shown && is_pointer_menu(rows, top, end) {
                return None;
            }
            rows[top..=end].iter().collect()
        }
    };
    // 末尾整行都是淡色字的不算，剩下的最后一行去掉行尾的淡色字
    while lines
        .last()
        .is_some_and(|row| row.faint >= row.text.chars().count())
    {
        lines.pop();
    }
    let last = lines.len().checked_sub(1)?;
    let texts: Vec<&str> = lines
        .iter()
        .enumerate()
        .map(|(at, row)| match at == last {
            true => row.typed(),
            false => row.text.as_str(),
        })
        .collect();
    if is_menu(rows, top, &lines[0].text) {
        return None;
    }
    // 认不出提示符、以冒号结尾的一行：程序在问密码、用户名（打的字不显示），不是发出去的消息
    let first = unbox(texts[0]).trim();
    if texts.len() == 1 && prompt_rest(first).is_none() && first.ends_with([':', '：']) {
        return None;
    }
    // 写满折下去的几行连成一行。行尾的空格是字（见 [`Row::text`]）：去掉方框时跟着去掉了，补回去
    let mut logical: Vec<String> = Vec::new();
    let mut joined = false;
    for (row, line) in lines.iter().zip(&texts) {
        let trailing = match row.wraps {
            true => &line[line.trim_end().len()..],
            false => "",
        };
        let line = unbox(line);
        match logical.last_mut() {
            Some(last) if joined => last.push_str(line),
            _ => logical.push(line.to_string()),
        }
        if let Some(last) = logical.last_mut() {
            last.push_str(trailing);
        }
        joined = row.wraps;
    }
    // 去掉开头的提示符（提示符很长、自己折开了也认得）、shell 多行语句的续行提示符；程序换的行去掉
    // 行首的缩进
    let text = logical
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let line = line.as_str();
            let line = match at {
                0 => prompt_rest(line).unwrap_or(line),
                _ if !boxed => continuation(line).unwrap_or(line),
                _ => line,
            };
            line.trim()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MESSAGE_MAX).collect())
}

/// 是不是在选菜单：这一行去掉提示符是「1. 」这样的编号，紧下面一行也是。
fn is_menu(rows: &[Row], top: usize, first: &str) -> bool {
    let numbered = |text: &str| {
        let text = text
            .trim_start()
            .trim_start_matches(['❯', '>', '›'])
            .trim_start();
        let digits = text.chars().take_while(char::is_ascii_digit).count();
        digits > 0 && text[digits..].starts_with(". ")
    };
    if !numbered(unbox(first)) {
        return false;
    }
    rows.iter()
        .skip(top)
        .skip_while(|row| unbox(&row.text) != unbox(first))
        .nth(1)
        .is_some_and(|row| numbered(unbox(&row.text)))
}

/// 是不是在不带编号的菜单里选（Claude Code 问「信任这个文件夹吗」时的「❯ No, exit」）：`top..=end`
/// 这一行是指针 `❯ ` 开头，紧挨着的上一行或者下一行缩进到指针后面的字那里、写着另一个选项。只在光标
/// 藏起来时看：shell 的 `❯ ` 提示符、Codex 的 `› ` 输入行（折下去的行也缩进两格）光标都在。
fn is_pointer_menu(rows: &[Row], top: usize, end: usize) -> bool {
    let text = &rows[top].text;
    let indent = text.len() - text.trim_start_matches(' ').len();
    let rest = &text[indent..];
    let pointer = rest.chars().next().filter(|c| matches!(c, '❯' | '›' | '>'));
    if !pointer.is_some_and(|pointer| rest[pointer.len_utf8()..].starts_with(' ')) {
        return false;
    }
    let option = |row: &Row| {
        let spaces = row.text.len() - row.text.trim_start_matches(' ').len();
        spaces == indent + 2 && row.text.len() > spaces
    };
    (top > 0 && option(&rows[top - 1])) || rows.get(end + 1).is_some_and(option)
}

/// 去掉输入框的边（老版 Claude Code 的 `│ > 字 │`、OpenCode mini 的 `┃ 字`）。
fn unbox(text: &str) -> &str {
    let text = text.trim_end();
    let text = text.strip_prefix(['│', '┃']).unwrap_or(text);
    text.strip_suffix('│').unwrap_or(text).trim_end()
}

/// 一整行横线（可以带方框的角），至少 8 个字。
fn is_rule(text: &str) -> bool {
    let text = text.trim();
    let mut count = 0;
    for c in text.chars() {
        match c {
            '─' | '━' | '═' | '╌' | '┄' | '▔' => count += 1,
            '╭' | '╮' | '╰' | '╯' | '┌' | '┐' | '└' | '┘' | '├' | '┤' => {}
            _ => return false,
        }
    }
    count >= 8
}

/// Claude Code 输入框的边上写着的字。框放不下时上边写 `─── ↑ 7 more ───`、下边写 `─── ↓ 1 more ───`，翻以前发的话时
/// 上边写 `─── History 3/100 ───`；看着一个子任务、话是发给它的时候，上边右头写 `────── @它的名字 ─`，没起名字的
/// 写派它做什么。
fn edge_label(text: &str) -> Option<&str> {
    let long = |line: &str| is_rule(line) && line.ends_with('─');
    if let Some((line, label)) = text.trim().split_once(' ')
        && long(line)
        && let Some((label, "─" | "──")) = label.rsplit_once(' ')
    {
        return Some(label.trim()).filter(|label| !label.is_empty());
    }
    let rest = text.trim().strip_prefix("─── ")?;
    let label = rest.trim_end_matches('─');
    let ruled = rest.len() - label.len() >= "───".len();
    let known = label.starts_with(['↑', '↓']) || label.starts_with("History ");
    (ruled && known).then(|| label.trim_end())
}

/// 输入框的上边、下边：一整行横线，中间可以写着字（[`edge_label`]）。
fn is_edge(text: &str) -> bool {
    is_rule(text) || edge_label(text).is_some()
}

/// 框的这条边外面还有几行没画出来：`mark` 是 `↑`（上边）、`↓`（下边）。
fn clipped(edge: &str, mark: char) -> bool {
    (edge_label(edge).and_then(|label| label.strip_prefix(mark)))
        .and_then(|rest| rest.trim().strip_suffix(" more"))
        .is_some_and(|count| count.parse::<u32>().is_ok())
}

/// 这一行是不是提示符开头的输入行（Claude Code、Codex 的输入框里那一行）。
fn starts_input(row: &Row) -> bool {
    let text = unbox(&row.text).trim_start();
    matches!(text.chars().next(), Some('❯' | '>' | '›' | '»'))
        && text[text.chars().next().map_or(0, char::len_utf8)..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ')
}

/// Claude Code 的命令模式：输入框里的提示符换成了 `!`。
fn starts_shell(row: &Row) -> bool {
    (row.text.strip_prefix('!'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\u{a0}']))
}

/// 去掉行首的提示符，给后面的字；认不出提示符时是 `None`。
pub fn prompt_rest(text: &str) -> Option<&str> {
    let text = unbox(text);
    let trimmed = text.trim_start();
    if let Some(typed) = crate::shell::typed(trimmed) {
        return Some(typed);
    }
    // Claude Code、Codex、Python、starship 这类；`>> ` 是 PowerShell 多行语句的续行
    for prefix in ["❯ ", "› ", "» ", "> ", ">>> ", "... ", ">> "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(rest);
        }
    }
    if matches!(trimmed, "❯" | "›" | "»" | ">" | ">>") {
        return Some("");
    }
    // PowerShell：`PS C:\path> `（后面没打字时行尾的空格去掉了）
    if let Some(rest) = trimmed.strip_prefix("PS ") {
        if let Some(at) = rest.find("> ") {
            return Some(&rest[at + 2..]);
        }
        if rest.ends_with('>') {
            return Some("");
        }
    }
    // sh、bash、zsh：`user@host:~/dir$ `、`# `、`% `，提示符最多 80 个字
    let head: String = trimmed.chars().take(80).collect();
    for mark in ["$ ", "# ", "% "] {
        if let Some(at) = head.find(mark)
            && (at == 0 || !head[..at].ends_with(' '))
        {
            return Some(&trimmed[at + mark.len()..]);
        }
    }
    None
}

/// 提示符里写着的当前目录：这一行（折开的连起来）是带目录的 shell 提示符时，返回提示符里写的目录，
/// 原样返回（`C:\…`、`/…`、`~/…`），不是提示符、提示符里没写目录的是 `None`。认这几种默认的写法：
/// - PowerShell：`PS C:\path> `（`Microsoft.PowerShell.Core\FileSystem::\\主机\共享` 这种去掉前缀；
///   `HKLM:\` 这类不是文件系统的不算）。
/// - bash、sh（Debian、Ubuntu 默认）：`user@host:/path$ `、`root@host:~/dir# `，前面可以有 `(环境名) `。
/// - fish：`user@host ~/dir> `。
/// - 插件带来的 shell（[`crate::shell`]）：照它写的，先于上面几种。
///
/// 终端里点相对路径时，往上找最近的一行，按它写的目录算（命令打出来的路径是相对它当时所在的目录的）。
pub fn prompt_dir(text: &str) -> Option<String> {
    let text = unbox(text).trim_start();
    if let Some(dir) = crate::shell::dir(text) {
        return Some(dir.to_string());
    }
    if let Some(rest) = text.strip_prefix("PS ") {
        let dir = match rest.find("> ") {
            Some(at) => &rest[..at],
            None => rest.strip_suffix('>')?,
        };
        let dir = dir
            .strip_prefix("Microsoft.PowerShell.Core\\FileSystem::")
            .unwrap_or(dir);
        let b = dir.as_bytes();
        let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
        return (drive || dir.starts_with("\\\\") || dir.starts_with('/')).then(|| dir.to_string());
    }
    // `(base) `、`(chroot) ` 这类前缀
    let text = match text.strip_prefix('(') {
        Some(rest) => rest.split_once(") ")?.1,
        None => text,
    };
    let name = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let (user, rest) = text.split_once('@')?;
    if !name(user) {
        return None;
    }
    let host_end = rest.find([':', ' '])?;
    let (host, rest) = rest.split_at(host_end);
    if !name(host) {
        return None;
    }
    let (rest, ends) = match rest.split_at(1) {
        (":", rest) => (rest, ["$ ", "# "]),
        (" ", rest) => (rest, ["> ", "> "]),
        _ => return None,
    };
    if !rest.starts_with(['/', '~']) {
        return None;
    }
    let at = ends.iter().filter_map(|end| rest.find(end)).min();
    let dir = match at {
        Some(at) => &rest[..at],
        None => rest
            .strip_suffix(ends[0].trim_end())
            .or_else(|| rest.strip_suffix(ends[1].trim_end()))?,
    };
    Some(dir.to_string())
}

/// 空白连成一个空格、去掉两头的空白和叠在别的字上的附加字符：比较消息和屏幕上的字时用（屏幕上换行、多出来的空格
/// 不算；表情后面的变体选择符、连接符，有的程序不画）。
pub fn normalize(text: &str) -> String {
    let mark = |c: char| {
        matches!(c as u32,
            0x300..=0x36f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f
            | 0x20d0..=0x20ff | 0xfe00..=0xfe0f | 0xfeff)
    };
    let bare = text.replace(mark, "");
    bare.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 一串发出去的消息（从早到晚）各在往回翻的记录（`rows`，从上到下）里的哪一行。
///
/// 从最后一条往前找，每条只在后一条的上面找：先找提示符后面就是这条消息的行（Claude Code 记录里的
/// `❯ 消息`、shell 的 `PS …> 命令`），找不到再找含有它的行（回复里提到同样几个字的不会抢在前面）。
/// 拿消息第一行开头的 [`NEEDLE`] 个字去比：长的消息在屏幕上折成了几行。写满折到下一行的几行连起来
/// 当一行比：提示符很长时命令从哪里折开都有可能，第一行可能只剩一两个字。找不到的是 `None`（往回翻
/// 的记录只留那么多行、程序清过屏，早的已经没了；最新的一条还排着队、没显示出来），跳过它接着往上找；
/// 有一条找不到以后，更早的只认提示符后面的：早的记录丢了，回复里碰巧有同样几个字的行不能冒充。
/// 给的是消息开头那一行。
pub fn locate_all(rows: &[Row], messages: &[&str]) -> Vec<Option<usize>> {
    // 连起来的每一行从第几行开始、连起来的字
    let mut starts: Vec<usize> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if rows[at - 1].wraps => line.push_str(&row.text),
            _ => {
                starts.push(at);
                lines.push(row.text.clone());
            }
        }
    }
    let norms: Vec<String> = lines.iter().map(|line| normalize(line)).collect();
    let prompts: Vec<Option<String>> = lines
        .iter()
        .map(|line| prompt_rest(line).map(normalize))
        .collect();
    let mut found = vec![None; messages.len()];
    let mut end = lines.len();
    let mut missed = false;
    for (at, message) in messages.iter().enumerate().rev() {
        let first = message.lines().next().unwrap_or_default();
        let needle: String = normalize(first).chars().take(NEEDLE).collect();
        if needle.is_empty() {
            continue;
        }
        let after_prompt = (0..end).rev().find(|&line| {
            prompts[line]
                .as_ref()
                .is_some_and(|rest| rest.starts_with(&needle))
        });
        let hit = match missed {
            true => after_prompt,
            false => {
                after_prompt.or_else(|| (0..end).rev().find(|&line| norms[line].contains(&needle)))
            }
        };
        match hit {
            Some(line) => {
                found[at] = Some(starts[line]);
                end = line;
            }
            None => missed = true,
        }
    }
    found
}

/// 消息后面的回复开头（悬停时的卡片上写）：消息那一行（连同折下去的）之后、`end` 之前，前 `count` 行
/// 有字的，去掉两头的空白。
pub fn reply_after(rows: &[Row], at: usize, end: usize, count: usize) -> Vec<String> {
    let mut start = at;
    while start < rows.len() && rows[start].wraps {
        start += 1;
    }
    rows.iter()
        .take(end.min(rows.len()))
        .skip(start + 1)
        .map(|row| row.text.trim())
        .filter(|text| !text.is_empty() && !is_rule(text))
        .take(count)
        .map(str::to_string)
        .collect()
}

/// Claude Code 在终端里问的确认（对话视图画成按钮，见 `docs/design/chat-view/`）。2.1.334 的样子：
///
/// ```text
/// ────────────────────────────────
///  Bash command
///  Run calc.py to check the output
/// ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
///  │ python calc.py
/// ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
///  This command requires approval
///
///  Do you want to proceed?
///  ❯ 1. Yes
///    2. Yes, and always allow access to C:\work\repo
///       from this project
///    3. No
///
///  Esc to cancel · Tab to amend
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// 问的那一句
    pub question: String,
    /// 选项，按先后；有编号的按那个数字键就是选它并确认
    pub options: Vec<PromptOption>,
    /// 底下写着「Tab to amend」：选项可以补一句说明
    pub amend: bool,
    /// 框顶上的实线到第一条虚线之间：第一行是做什么（`Bash command`、`Edit file`、`Create file`），下面是
    /// 说明或文件名（`Tip:` 开头的提示不要）。顶上的实线不在屏幕上（框比屏幕高）时它和 `body` 都是空的
    pub head: Vec<String>,
    /// 两条虚线中间：要运行的命令（去掉了 `│`）、带行号的对比或新文件的内容，去掉了框的缩进。一条回复里
    /// 有几次调用时，问第一次时记录里还没有这次调用，要做什么只能从这里看
    pub body: Vec<String>,
    /// 第二条虚线到问话之间的说明（要当心什么、MCP 工具是做什么的），去掉了 `│`。中间的空行留着：隔开的是
    /// 两段
    pub foot: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptOption {
    /// 编号。没编号的是 0，要挪过去再回车
    pub key: u32,
    /// 选项的字（折行的接起来）
    pub label: String,
    /// 现在指着的（`❯`）
    pub selected: bool,
}

/// 确认框最多这么多个选项（再多不像确认框）
const PROMPT_OPTIONS: usize = 9;

/// 一个选项最多折成这么多行：「不再询问」的那项写着整条命令、整个路径，窄窗口里有十几行
const OPTION_ROWS: usize = 24;

/// 屏幕上（最下面那一截）Claude Code 问的确认：一句问话，下面 `1.`、`2.`……连着编号的选项，再往下
/// 不远是「Esc to cancel」。规划模式里没法自动判断的那种选项没有编号，指着「No」：
///
/// ```text
///  Do you want to proceed?
///  ❯ No
///    Yes
///
///  tab to amend · esc to cancel
/// ```
///
/// 认不出是 `None`，宁可不认：对话里正好有编号列表的不能当成确认框。
pub fn claude_prompt(rows: &[Row]) -> Option<Prompt> {
    let rows = above_blank(rows);
    // 从下往上找「Esc to cancel」，它上面最近的几行是选项
    let bottom = rows.len().saturating_sub(rows.len() / 2 + 8);
    let footer = (bottom..rows.len())
        .rev()
        .find(|&at| rows[at].text.to_lowercase().contains("esc to cancel"))?;
    let amend = rows[footer].text.to_lowercase().contains("tab to amend");
    // 选项的最后一行：往上跳过空行，最多隔两行
    let mut end = footer;
    for _ in 0..3 {
        end = end.checked_sub(1)?;
        if !rows[end].text.trim().is_empty() {
            break;
        }
    }
    // 框的线有多宽，窗口就有多宽。滚出屏幕了的不知道
    let ruled = (rows[..end].iter().rev())
        .find(|row| is_solid_rule(&row.text) || is_dashed_rule(&row.text));
    let cols = ruled.map_or(usize::MAX, |row| cells(row.text.trim_end()));
    let (mut at, options) = match numbered_options(rows, end, cols) {
        Some(found) => found,
        None => plain_options(rows, end).filter(|_| amend)?,
    };
    let mut question = rows[at].text.trim().to_string();
    if !(question.ends_with('?') || question.ends_with('？')) {
        return None;
    }
    // 窗口窄时问话也折行：上一行放不下这一行的头一个词的接回来
    while !question.starts_with("Do you ") {
        let Some(line) = at.checked_sub(1).map(|at| rows[at].text.trim_end()) else {
            break;
        };
        let own = line.trim().is_empty() || line.trim_start().starts_with(['│', '╌', '─', '▔']);
        let word = cells(question.split(' ').next().unwrap_or_default());
        if own || cells(line) + 1 + word + 3 <= cols {
            break;
        }
        let mut text = line.trim().to_string();
        rejoin(&mut text, &question, cells(line) + 2 >= cols, cols - 2);
        question = text;
        at -= 1;
    }
    let [head, body, foot] = prompt_box(&rows[..at]);
    Some(Prompt {
        question,
        options,
        amend,
        head,
        body,
        foot,
    })
}

/// 最后一项在第 `end` 行的一列编号的选项：1、2、3……连着，至少两个。返回上面那一行（问话）在哪和各项。`cols`
/// 是窗口多宽。
fn numbered_options(rows: &[Row], end: usize, cols: usize) -> Option<(usize, Vec<PromptOption>)> {
    // 往上收：编号的行是一个选项的开头；不带编号、比编号缩进得深的行是上面那个选项折下来的字，先攒着，见到
    // 它上面的编号再接上
    let mut options: Vec<(u32, bool, usize, String)> = Vec::new();
    let mut pending: Vec<&str> = Vec::new();
    let mut at = end + 1;
    loop {
        at = at.checked_sub(1)?;
        let text = rows[at].text.trim_end();
        if let Some((key, selected, column, label)) = numbered_option(text) {
            let mut label = label.to_string();
            let mut before = text;
            for more in pending.drain(..).rev() {
                let full = cells(before) + 2 >= cols;
                rejoin(
                    &mut label,
                    more.trim(),
                    full,
                    cols.saturating_sub(column + 2),
                );
                before = more;
            }
            options.push((key, selected, column, label));
            if options.len() > PROMPT_OPTIONS {
                return None;
            }
            continue;
        }
        let indent = text.len() - text.trim_start().len();
        // 还没见到编号时不知道它在第几列：缩进至少 4 格才像折下来的
        let deeper = match options.last() {
            Some(&(_, _, column, _)) => indent > column,
            None => indent >= 4,
        };
        if !text.trim().is_empty() && deeper && pending.len() < OPTION_ROWS {
            pending.push(text);
            continue;
        }
        // 折下来的字上面不是编号：不是确认框
        if !pending.is_empty() {
            return None;
        }
        break;
    }
    options.reverse();
    let ordered = options.len() >= 2
        && options
            .iter()
            .enumerate()
            .all(|(index, (key, ..))| *key as usize == index + 1);
    let options = (options.into_iter())
        .map(|(key, selected, _, label)| PromptOption {
            key,
            label,
            selected,
        })
        .collect();
    ordered.then_some((at, options))
}

/// 同上，没编号的：几行一样齐，正好指着一个。
fn plain_options(rows: &[Row], end: usize) -> Option<(usize, Vec<PromptOption>)> {
    let mut options: Vec<PromptOption> = Vec::new();
    // 选项的字从第几列开始
    let mut column = None;
    let mut at = end + 1;
    loop {
        at = at.checked_sub(1)?;
        let text = rows[at].text.trim_end();
        let bare = text.trim_start();
        let label = bare.strip_prefix('❯').map(str::trim_start);
        let start = text[..text.len() - label.unwrap_or(bare).len()]
            .chars()
            .count();
        if bare.is_empty() || column.is_some_and(|column| column != start) {
            break;
        }
        column = Some(start);
        options.push(PromptOption {
            key: 0,
            label: label.unwrap_or(bare).to_string(),
            selected: label.is_some(),
        });
        if options.len() > PROMPT_OPTIONS {
            return None;
        }
    }
    options.reverse();
    let pointed = options.iter().filter(|option| option.selected).count();
    (options.len() >= 2 && pointed == 1).then_some((at, options))
}

/// 确认框里问话上面那一截（`above` 是问话以上的行）：往上找到框顶上的实线，里面第一条虚线以上是
/// [`Prompt::head`]，两条虚线中间是 [`Prompt::body`]，再下面是 [`Prompt::foot`]。找不到实线（滚出屏幕了）就
/// 都不要，不拿半截。
fn prompt_box(above: &[Row]) -> [Vec<String>; 3] {
    let Some(top) = above.iter().rposition(|row| is_solid_rule(&row.text)) else {
        return Default::default();
    };
    let inside = &above[top + 1..];
    let dashed: Vec<usize> = (0..inside.len())
        .filter(|&at| is_dashed_rule(&inside[at].text))
        .collect();
    let none = &inside[..0];
    let (head, body, foot) = match dashed.as_slice() {
        [first, .., last] => (
            &inside[..*first],
            &inside[*first + 1..*last],
            &inside[*last + 1..],
        ),
        [first] => (&inside[..*first], none, none),
        [] => (inside, none, none),
    };
    let said = |rows: &[Row]| -> Vec<String> {
        (rows.iter())
            .map(|row| row.text.trim())
            // 命令有几行的，说明也以 `│` 开头（2.1.357）
            .map(|text| text.strip_prefix('│').unwrap_or(text).trim())
            .map(str::to_string)
            .collect()
    };
    let mut head = said(head);
    head.retain(|text| !text.is_empty() && !text.starts_with("Tip:"));
    let mut foot = said(foot);
    while foot.last().is_some_and(String::is_empty) {
        foot.pop();
    }
    let blank = foot.iter().take_while(|text| text.is_empty()).count();
    foot.drain(..blank);
    [head, box_lines(body), foot]
}

/// 框里的几行：去掉前后的空行和各行共有的缩进；每行都以 `│` 开头的（2.1.334 的命令）再去掉它和后面的一个空格。
fn box_lines(rows: &[Row]) -> Vec<String> {
    let texts: Vec<&str> = rows.iter().map(|row| row.text.trim_end()).collect();
    let (Some(start), Some(last)) = (
        texts.iter().position(|text| !text.trim().is_empty()),
        texts.iter().rposition(|text| !text.trim().is_empty()),
    ) else {
        return Vec::new();
    };
    let texts = &texts[start..=last];
    let indent = texts
        .iter()
        .filter(|text| !text.trim().is_empty())
        .map(|text| text.len() - text.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let mut lines: Vec<String> = texts
        .iter()
        .map(|text| text.get(indent..).unwrap_or_default().to_string())
        .collect();
    if lines
        .iter()
        .filter(|line| !line.is_empty())
        .all(|line| line.starts_with('│'))
    {
        for line in &mut lines {
            if let Some(rest) = line.strip_prefix('│') {
                *line = rest.strip_prefix(' ').unwrap_or(rest).to_string();
            }
        }
    }
    lines
}

/// 占几格宽（中日韩的字、表情占两格，叠在别的字上的不占）。
pub fn cells(text: &str) -> usize {
    text.chars().map(width).sum()
}

/// 一个字在屏幕上占几格。
pub fn width(c: char) -> usize {
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
}

/// 中日韩的字：词之间不写空格。
fn cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6)
}

/// 程序照窗口宽度折下来的一行 `next` 接回 `text` 后面。照词折的中间加空格；一个词长得一行放不下、写到右边
/// （`full`）从中间断开的，中文，直接接上。`room`：一行放得下几格。
pub fn rejoin(text: &mut String, next: &str, full: bool, room: usize) {
    let last = text.rsplit(' ').next().unwrap_or_default();
    let first = next.split(' ').next().unwrap_or_default();
    let broken = full && cells(last) + cells(first) > room;
    let tight = text.chars().last().is_none_or(cjk) || first.chars().next().is_none_or(cjk);
    if !broken && !tight {
        text.push(' ');
    }
    text.push_str(next);
}

/// 去掉图片的记号（`[Image #1]`，连同后面的一个空格），数一数有几个。
pub fn strip_images(text: &str) -> (String, usize) {
    strip_images_of(text, |_| true)
}

/// 同 [`strip_images`]，只去掉编号是 `ours` 的：别的是人自己写的字。
pub fn strip_images_of(text: &str, ours: impl Fn(u64) -> bool) -> (String, usize) {
    let (mut out, mut count, mut rest) = (String::with_capacity(text.len()), 0, text);
    while let Some(from) = rest.find('[') {
        let mark = image_mark(&rest[from..]).filter(|(nth, _)| ours(*nth));
        let Some((_, after)) = mark else {
            out.push_str(&rest[..=from]);
            rest = &rest[from + 1..];
            continue;
        };
        out.push_str(&rest[..from]);
        count += 1;
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    out.push_str(rest);
    (out, count)
}

/// `text` 开头就是一个图片的记号的话，给它的编号和后面的字。输入框的右边放不下时记号折成两行，多半断在中间那个空格处。
fn image_mark(text: &str) -> Option<(u64, &str)> {
    let wrapped = |rest: &mut &'_ str| {
        if let Some(next) = rest.strip_prefix('\n') {
            *rest = next.trim_start_matches(' ');
        }
    };
    let mut rest = text.strip_prefix('[')?;
    for want in "Image".chars() {
        wrapped(&mut rest);
        rest = rest.strip_prefix(want)?;
    }
    let spaced = rest.trim_start_matches([' ', '\n']);
    rest = (spaced.strip_prefix('#')).filter(|_| spaced.len() < rest.len())?;
    let mut number = String::new();
    loop {
        wrapped(&mut rest);
        let next = rest.chars().next()?;
        rest = &rest[next.len_utf8()..];
        match next {
            ']' => return Some((number.parse().ok()?, rest)),
            digit if digit.is_ascii_digit() => number.push(digit),
            _ => return None,
        }
    }
}

/// 一整行实线（确认框的顶边），至少 8 个字。
fn is_solid_rule(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() >= 8 && text.chars().all(|c| matches!(c, '─' | '━' | '▔'))
}

/// 一整行虚线（确认框里框住要做的事的上下两条），至少 8 个字。
fn is_dashed_rule(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() >= 8 && text.chars().all(|c| matches!(c, '╌' | '┄'))
}

/// `❯ 1. Yes`、`  2. No` 这样的一行：编号、指着没有、编号在第几列（按字算，指着的那一行前面多一个
/// `❯`）、后面的字。
fn numbered_option(text: &str) -> Option<(u32, bool, usize, &str)> {
    let mut rest = text.trim_start();
    let selected = rest.starts_with('❯') || rest.starts_with('›');
    if selected {
        rest = rest[rest.chars().next()?.len_utf8()..].trim_start();
    }
    let column = text[..text.len() - rest.len()].chars().count();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 2 {
        return None;
    }
    let key: u32 = rest[..digits].parse().ok()?;
    let label = rest[digits..].strip_prefix(". ")?.trim();
    (!label.is_empty()).then_some((key, selected, column, label))
}

/// Claude Code 干活时转圈的那一行（`✻ Creating… (5s · ↓ 231 tokens)`）：已经干了几秒、收了多少 token
/// （认不出是 None）。2.1.332 不在屏幕上逐字显示回复，写完一段才画出来，所以干活时能看的只有它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spinner {
    pub secs: u64,
    pub tokens: Option<u64>,
}

pub fn claude_spinner(rows: &[Row]) -> Option<Spinner> {
    let rows = above_blank(rows);
    let bottom = rows.len().saturating_sub(24);
    rows[bottom..]
        .iter()
        .rev()
        .find_map(|row| spinner_line(&row.text))
}

fn spinner_line(text: &str) -> Option<Spinner> {
    let text = text.trim();
    // 开头一个转圈的符号（不是回复、工具调用的「●」），接着一个英文的动词和「…」
    let first = text.chars().next()?;
    if first.is_alphanumeric() || first.is_whitespace() || matches!(first, '●' | '⎿') {
        return None;
    }
    let rest = text[first.len_utf8()..].trim_start();
    let open = rest.find("… (")?;
    let verb = &rest[..open];
    if verb.is_empty() || !verb.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
        return None;
    }
    let inside = rest[open + "… (".len()..].strip_suffix(')')?;
    let mut parts = inside.split(" · ");
    let secs = duration_secs(parts.next()?)?;
    let tokens = parts.find_map(|part| {
        let part = part.trim_start_matches(['↓', '↑', ' ']);
        let number = part.strip_suffix(" tokens")?;
        let (number, scale) = match number.strip_suffix('k') {
            Some(number) => (number, 1000.),
            None => (number, 1.),
        };
        Some((number.parse::<f64>().ok()? * scale) as u64)
    });
    Some(Spinner { secs, tokens })
}

/// 屏幕底下 Claude Code 的输入框里的字（一条横线下面 `❯` 开头的那一行，到下一条横线为止，几行用
/// 换行连起来）；没有输入框是 `None`。确认框、`/model` 这类菜单、信任目录的询问出来时没有：对话视图
/// 拿它看终端里是不是有要在终端里操作的界面，发图时数里面有几个 `[Image #`。输入框里写了好几行时
/// 横线往上挪，所以看最下面 20 行（下面空着的行不算，见 [`above_blank`]）。
pub fn claude_input_text(rows: &[Row]) -> Option<String> {
    let rows = above_blank(rows);
    input_box(rows).map(|input| {
        (rows[input.start..input.end].iter())
            .map(|row| row.text.trim_end())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// 输入框里真正打的字（不含淡色的占位提示、提示符）；没有输入框是 `None`，空框是空串。命令模式的带着前面的 `!`。
pub fn claude_input_typed(rows: &[Row]) -> Option<String> {
    let rows = above_blank(rows);
    let input = input_box(rows)?;
    let lines: Vec<String> = rows[input.start..input.end]
        .iter()
        .enumerate()
        .map(|(at, row)| {
            let keep = row.text.chars().count().saturating_sub(row.faint);
            let text: String = row.text.chars().take(keep).collect();
            let mut text = unbox(&text).trim_start();
            if at == 0 && !input.above {
                text = text.strip_prefix(['❯', '>', '›']).unwrap_or(text);
            }
            text.trim().to_string()
        })
        .collect();
    Some(lines.join("\n").trim().to_string())
}

/// 输入框的上边在第几行；没有输入框是 `None`。
pub fn claude_input_top(rows: &[Row]) -> Option<usize> {
    input_box(above_blank(rows)).map(|input| input.start - 1)
}

/// 输入框里的话是发给哪个子任务的：Claude Code 终端里正看着它。没有是发给主对话的。
pub fn claude_input_mate(rows: &[Row]) -> Option<&str> {
    let top = claude_input_top(rows)?;
    edge_label(&rows[top].text)?.strip_prefix('@')
}

/// 输入框放不下，字只看得见一截。
pub fn claude_input_clipped(rows: &[Row]) -> bool {
    input_box(above_blank(rows)).is_some_and(|input| input.above || input.below)
}

/// 输入框在去掉下面空行（[`above_blank`]）以后的第 `start` 行到第 `end` 行（不含）：上边在 `start` 的上一行，
/// 下边就在 `end` 那一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InputBox {
    start: usize,
    end: usize,
    /// 上面、下面还有没画出来的行
    above: bool,
    below: bool,
}

/// 找输入框：最下面 20 行，窗口高的看下半屏（框最高占到差不多半屏）。
fn input_box(rows: &[Row]) -> Option<InputBox> {
    let bottom = rows.len().saturating_sub(20.max(rows.len() / 2)).max(1);
    let start = (bottom..rows.len()).find(|&at| {
        let edge = &rows[at - 1].text;
        (starts_input(&rows[at]) || starts_shell(&rows[at])) && is_edge(edge) || clipped(edge, '↑')
    })?;
    let above = clipped(&rows[start - 1].text, '↑');
    let end =
        (start + 1..rows.len()).find(|&at| is_edge(&rows[at].text) || is_stacked(&rows[at].text));
    // `!` 开头的在对话里也常见，要两条线夹着才是
    let shell = !above && starts_shell(&rows[start]);
    (!shell || end.is_some()).then(|| InputBox {
        start,
        end: end.unwrap_or(rows.len()),
        above,
        below: end.is_none_or(|at| clipped(&rows[at].text, '↓')),
    })
}

/// 输入框的底边和它下面的状态行叠在一行（`──⏸ manual mode on · ? for shortcuts───`）：Windows 的控制台算错泰文这类
/// 字占几格，重画时会这样。
fn is_stacked(text: &str) -> bool {
    let text = text.trim_end();
    let inner = text.trim_matches('─');
    let edge = text
        .strip_suffix("──")
        .and_then(|text| text.strip_prefix("──"));
    edge.is_some_and(|rest| !rest.starts_with(['─', ' '])) && inner.contains(' ')
}

/// Claude Code 状态行（输入框下面）写的权限模式：`⏵⏵ accept edits on`、`⏸ plan mode on`、
/// `⏵⏵ auto mode on`、`⏵⏵ bypass permissions on`，写法和会话记录里的 `permissionMode` 一样；输入框在、
/// 状态行上没写的是 `default`。看不到输入框（确认框、菜单开着）、在命令模式（那一行换成了别的）、窗口太矮没画
/// 状态行的是 None。
pub fn claude_mode(rows: &[Row]) -> Option<&'static str> {
    const MODES: [(&str, &str); 4] = [
        ("accept edits on", "acceptEdits"),
        ("plan mode on", "plan"),
        ("auto mode on", "auto"),
        ("bypass permissions on", "bypassPermissions"),
    ];
    let all = rows.len();
    let rows = above_blank(rows);
    let input = input_box(rows).filter(|input| input.above || !starts_shell(&rows[input.start]))?;
    let stacked = (rows.get(input.end)).is_some_and(|row| is_stacked(&row.text));
    let status = (rows.get(input.end + usize::from(!stacked)..)).unwrap_or_default();
    if status.is_empty() && rows.len() == all {
        return None;
    }
    let found = status.iter().find_map(|row| {
        let text = row.text.to_lowercase();
        MODES
            .iter()
            .find(|(phrase, _)| text.contains(phrase))
            .map(|(_, mode)| *mode)
    });
    Some(found.unwrap_or("default"))
}

/// 去掉最下面空着的行。Claude Code 的画面变矮以后（关掉 `/model` 这类菜单、改了窗口大小）下面
/// 留着空行，输入框、确认框、转圈的那一行都在空行上面，按「最下面几行」找要从有字的地方算。
fn above_blank(rows: &[Row]) -> &[Row] {
    let end = rows
        .iter()
        .rposition(|row| !row.text.trim().is_empty())
        .map_or(0, |last| last + 1);
    &rows[..end]
}

/// 思考深度的写法（`/effort` 后面跟的）。
const EFFORTS: [&str; 6] = ["auto", "low", "medium", "high", "xhigh", "max"];

/// Claude Code 现在的思考深度：状态行上写的（`◉ xhigh · /effort`），没有就看开头那几行
/// （`Opus 5.5 with xhigh effort`）。都看不到是 None。
pub fn claude_effort(rows: &[Row]) -> Option<&'static str> {
    let rows = above_blank(rows);
    let status = input_box(rows)
        .and_then(|input| rows.get(input.end + 1..))
        .unwrap_or_default();
    let word = |text: &str| EFFORTS.iter().copied().find(|level| *level == text);
    status
        .iter()
        .find_map(|row| {
            let before = row.text.split(" · /effort").next()?;
            (before.len() < row.text.len())
                .then(|| before.split_whitespace().last())
                .flatten()
                .and_then(word)
        })
        .or_else(|| {
            rows.iter().find_map(|row| {
                let (_, rest) = banner_line(&row.text)?;
                let rest = rest.strip_prefix(" with ")?;
                rest.split_whitespace().next().and_then(word)
            })
        })
}

/// Claude Code 开头那几行写的模型（`Opus 5.5 with xhigh effort · Claude Max`，左边是图标）；
/// 看不到是 None。
pub fn claude_model(rows: &[Row]) -> Option<String> {
    rows.iter()
        .find_map(|row| banner_line(&row.text).map(|(name, _)| name.to_string()))
}

/// 开头那几行里写模型的那一行：去掉左边的图标，模型名（四家之一开头）和后面的部分。
fn banner_line(text: &str) -> Option<(&str, &str)> {
    let text = text
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim_end();
    let family = ["Fable ", "Opus ", "Sonnet ", "Haiku "];
    if !family.iter().any(|name| text.starts_with(name)) {
        return None;
    }
    let end = [" with ", " · "]
        .iter()
        .filter_map(|mark| text.find(mark))
        .min()?;
    let name = text[..end].trim();
    (name.chars().count() <= 32).then_some((name, &text[end..]))
}

/// 屏幕底下有没有 Claude Code 的输入框（见 [`claude_input_text`]）。
pub fn claude_input_box(rows: &[Row]) -> bool {
    claude_input_text(rows).is_some()
}

/// `5s`、`1m 5s`、`1h 2m 3s`、`1d 4h 2m` 这样的时长。
pub fn duration_secs(text: &str) -> Option<u64> {
    let mut total: u64 = 0;
    for part in text.split_whitespace() {
        // 按后缀剥单位，不按字节切：单位可能是多字节字符
        let (number, scale) = if let Some(n) = part.strip_suffix('s') {
            (n, 1)
        } else if let Some(n) = part.strip_suffix('m') {
            (n, 60)
        } else if let Some(n) = part.strip_suffix('h') {
            (n, 3600)
        } else {
            (part.strip_suffix('d')?, 86400)
        };
        let number: u64 = number.parse().ok()?;
        total = total.checked_add(number.checked_mul(scale)?)?;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 图片的记号_去掉并数个数() {
        assert_eq!(strip_images("[Image #1] 看这张"), ("看这张".to_string(), 1));
        assert_eq!(strip_images("[Image #1] [Image #12]"), (String::new(), 2));
        assert_eq!(
            strip_images_of("[Image #1] 是什么 [Image #2]", |nth| nth == 2),
            ("[Image #1] 是什么 ".to_string(), 1)
        );
        assert_eq!(
            strip_images("前面 [Image #3] 后面"),
            ("前面 后面".to_string(), 1)
        );
        // 长得像、不是记号的照留
        for text in [
            "[Image #] [Image #x]",
            "[Image#1]",
            "[Image 1]",
            "[[Imag",
            "[Image #1",
        ] {
            assert_eq!(strip_images(text), (text.to_string(), 0));
        }
        assert_eq!(strip_images("[[Image #1]"), ("[".to_string(), 1));
    }

    #[test]
    fn 图片的记号_折成两行也认() {
        for mark in [
            "[Image\n#15]",
            "[Image\n  #15]",
            "[Image \n#15]",
            "[Image #1\n5]",
            "[Image #15\n]",
            "[Ima\n  ge #15]",
        ] {
            let found = strip_images(&format!("前面 {mark} 后面"));
            assert_eq!(found, ("前面 后面".to_string(), 1), "{mark:?}");
        }
    }

    fn rows(lines: &[&str]) -> Vec<Row> {
        lines.iter().map(|line| Row::new(*line)).collect()
    }

    #[test]
    fn 输入框里打的字不含淡色占位提示() {
        let rule = "────────────────────────────────────────";
        let placeholder = Row {
            text: "❯ Try \"fix\"".into(),
            faint: 9,
            ..Row::default()
        };
        let empty = vec![Row::new(rule), placeholder, Row::new(rule)];
        assert_eq!(claude_input_typed(&empty).as_deref(), Some(""));
        let typed = rows(&[rule, "❯ 你好 abc", rule]);
        assert_eq!(claude_input_typed(&typed).as_deref(), Some("你好 abc"));
        assert_eq!(claude_input_typed(&rows(&["随便一行"])), None);
        // 底边和状态行叠在一起的；自己打的横线缩进着
        let stacked = "──⏸ plan mode on (shift+tab to cycle)───────────";
        let line = "────────────────────────";
        let empty = rows(&[line, "❯ ", stacked]);
        assert_eq!(claude_input_typed(&empty).as_deref(), Some(""));
        assert_eq!(claude_mode(&empty), Some("plan"));
        let own = rows(&[line, "❯ 看", "  ──一 二──", line]);
        assert_eq!(claude_input_typed(&own).as_deref(), Some("看\n──一 二──"));
    }

    /// Claude Code 2.1.358 实测（50×20、40×12）。
    #[test]
    fn 输入框放不下时边上写着还有几行_翻以前的话时写着第几句() {
        const EDGE: &str = "──────────────────────────────────────────────────";
        let screen = |top: &str, lines: &[&str], bottom: &str, more: &[&str]| {
            let mut all = vec!["  前面的输出"; 12];
            all.extend(["● 好", "", "✻ Cooked for 0s · done 7:05 PM", "", top]);
            all.extend(lines);
            all.push(bottom);
            all.extend(more);
            rows(&all)
        };
        let status = ["  ⏸ plan mode on (shift+tab to cycle)"];
        // 光标在末尾：上面还有
        let up = "─── ↑ 7 more ─────────────────────────────────────";
        let tail = screen(up, &["  倒数第二行，", "  > 最后一行"], EDGE, &status);
        assert_eq!(
            claude_input_typed(&tail).as_deref(),
            Some("倒数第二行，\n> 最后一行")
        );
        assert_eq!(claude_input_top(&tail), Some(16));
        assert!(claude_input_clipped(&tail));
        assert_eq!(claude_mode(&tail), Some("plan"));
        assert_eq!(message(&tail, 19, false), None);
        // 两头都有；光标在开头：下面还有
        let down = "─── ↓ 13 more ────────────────────────────────────";
        let middle = screen(up, &["  中间一行"], down, &status);
        assert_eq!(claude_input_typed(&middle).as_deref(), Some("中间一行"));
        assert!(claude_input_clipped(&middle));
        let first = screen(EDGE, &["❯ 第一行", "  第二行"], down, &status);
        assert_eq!(
            claude_input_typed(&first).as_deref(),
            Some("第一行\n第二行")
        );
        assert!(claude_input_clipped(&first));
        // 翻以前发的话：框里是整句
        let history = "─── History 100/100 ──────────────────────────────";
        let old = screen(history, &["❯ 以前的话"], EDGE, &status);
        assert_eq!(claude_input_typed(&old).as_deref(), Some("以前的话"));
        assert!(!claude_input_clipped(&old));
        assert_eq!(message(&old, 18, false).as_deref(), Some("以前的话"));
        // 窗口太矮，状态行没画：不知道是哪种权限模式；底下空着的是没写
        let low = screen(EDGE, &["❯ "], EDGE, &[]);
        assert_eq!(claude_mode(&low), None);
        let blank = screen(EDGE, &["❯ "], EDGE, &["", ""]);
        assert_eq!(claude_mode(&blank), Some("default"));
        // 别的写着字的横线不是输入框的边
        for text in [
            "─── 小结 ─────────────",
            "─── ↑ 3 more",
            "↑ 3 more ───",
            "─── ↑ 几行 more ───",
        ] {
            let other = screen(text, &["  不是输入框"], EDGE, &status);
            assert_eq!(claude_input_typed(&other), None, "{text}");
        }
    }

    /// 窗口高时输入框能长到二十多行。
    #[test]
    fn 高的窗口里输入框超过二十行也认() {
        let mut lines = vec!["输出".to_string(); 34];
        lines.push(RULE.into());
        lines.extend((0..22).map(|at| format!("{} 第 {at} 行", ["❯", " "][at.min(1)])));
        lines.push(RULE.into());
        lines.push("  ⏸ plan mode on (shift+tab to cycle)".into());
        let screen: Vec<Row> = lines.iter().map(|line| Row::new(line.as_str())).collect();
        assert_eq!(claude_input_top(&screen), Some(34));
        assert_eq!(claude_mode(&screen), Some("plan"));
        let typed = claude_input_typed(&screen).unwrap();
        assert!(typed.starts_with("第 0 行\n") && typed.ends_with("第 21 行"));
    }

    #[test]
    fn 时长单位是多字节字符时不崩() {
        assert_eq!(duration_secs("3秒"), None);
        assert_eq!(duration_secs("1m 5秒"), None);
        assert_eq!(duration_secs("1m 5s"), Some(65));
        assert_eq!(duration_secs("1h 2m 3s"), Some(3723));
        assert_eq!(duration_secs("18446744073709551615h"), None);
        assert_eq!(spinner_line("✻ Waiting… (3秒 · ↓ 5 tokens)"), None);
    }

    #[test]
    fn 干了一天以上_不写秒() {
        assert_eq!(duration_secs("1d 4h 2m"), Some(100_920));
        assert_eq!(duration_secs("2d"), Some(172_800));
        let found = spinner_line("✻ Smooshing… (1d 4h 2m · ↓ 35.9k tokens)");
        assert_eq!(
            found,
            Some(Spinner {
                secs: 100_920,
                tokens: Some(35_900)
            })
        );
    }

    #[test]
    fn claude_code_的确认框() {
        // 2.1.332 实测：运行命令，第 2 项折行
        let screen = rows(&[
            "● Bash(echo kuai > out.txt)",
            "  ⎿  Waiting…",
            "",
            "────────────────────────────────────────────────────────────",
            " Bash command",
            " Write \"kuai\" into out.txt in the working directory",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " echo kuai > out.txt",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and always allow access to C:\\work\\repo",
            "      from this project",
            "   3. Yes, and switch to auto mode · auto mode handles these prompts for you",
            "   4. No",
            "",
            " Esc to cancel · Tab to amend",
            "",
        ]);
        let prompt = claude_prompt(&screen).unwrap();
        assert_eq!(prompt.question, "Do you want to proceed?");
        assert!(prompt.amend);
        let labels: Vec<&str> = prompt.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Yes",
                "Yes, and always allow access to C:\\work\\repo from this project",
                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                "No",
            ]
        );
        assert!(prompt.options[0].selected && !prompt.options[1].selected);
        assert_eq!(prompt.options[3].key, 4);
        assert_eq!(
            prompt.head,
            [
                "Bash command",
                "Write \"kuai\" into out.txt in the working directory"
            ]
        );
        assert_eq!(prompt.body, ["echo kuai > out.txt"]);
        // 新建文件的：选项折了好几行也认
        let create = rows(&[
            " Do you want to create note.txt?",
            " ❯ 1. Yes",
            "   2. Yes, and switch to accept edits (auto-approve file edits and common file",
            "      commands) for this session (shift+tab)",
            "   3. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        let prompt = claude_prompt(&create).unwrap();
        assert_eq!(prompt.question, "Do you want to create note.txt?");
        assert_eq!(prompt.options.len(), 3);
        assert!(
            prompt.options[1]
                .label
                .ends_with("for this session (shift+tab)")
        );
        // 框顶上的实线不在屏幕上：框里的字不拿
        assert!(prompt.head.is_empty() && prompt.body.is_empty());
    }

    #[test]
    fn claude_code_确认框里要做的事() {
        // 2.1.334 实测（从 kuaid 还原的屏幕里读的）：改文件，两条虚线中间是带行号的对比
        let edit = rows(&[
            "● Update(calc.py)",
            "",
            "────────────────────────────────────────────────────────────",
            " Edit file",
            " calc.py",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " 1  def add(a, b):",
            " 2 -    return a - b",
            " 2 +    return a + b",
            " 3",
            " 4",
            " 5  def mul(a, b):",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " Do you want to make this edit to calc.py?",
            " ❯ 1. Yes",
            "   2. Yes, and switch to accept edits (auto-approve file edits and common file commands) for this session (shift+tab)",
            "   3. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        let prompt = claude_prompt(&edit).unwrap();
        assert_eq!(prompt.head, ["Edit file", "calc.py"]);
        assert_eq!(
            prompt.body,
            [
                "1  def add(a, b):",
                "2 -    return a - b",
                "2 +    return a + b",
                "3",
                "4",
                "5  def mul(a, b):",
            ]
        );
        // 运行命令：提示不要；命令带着 `│`；下面那条虚线和问话之间还有一句
        let bash = rows(&[
            "● Bash(python calc.py)",
            "  ⎿  Waiting…",
            "",
            "────────────────────────────────────────────────────────────",
            " Bash command",
            " Tip: auto mode handles these prompts for you — choose \"switch to auto mode\" below",
            " Run calc.py to check the output",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " │ cd \"C:/work/repo\" && python calc.py",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " This command requires approval",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and don’t ask again for: python calc.py",
            "   3. Yes, and switch to auto mode · auto mode handles these prompts for you",
            "   4. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        let prompt = claude_prompt(&bash).unwrap();
        assert_eq!(
            prompt.head,
            ["Bash command", "Run calc.py to check the output"]
        );
        assert_eq!(prompt.body, ["cd \"C:/work/repo\" && python calc.py"]);
        assert_eq!(prompt.options.len(), 4);
        // 新建文件：行号后面直接是内容
        let create = rows(&[
            "● Write(note.txt)",
            "",
            "────────────────────────────────────────────────────────────",
            " Create file",
            " note.txt",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            "  1 alpha",
            "  2 beta",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " Do you want to create note.txt?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        let prompt = claude_prompt(&create).unwrap();
        assert_eq!(prompt.head, ["Create file", "note.txt"]);
        assert_eq!(prompt.body, ["1 alpha", "2 beta"]);
    }

    #[test]
    fn claude_code_没编号的确认框_和命令底下的提醒() {
        // 2.1.357 实测：规划模式里没法自动判断的，选项没有编号
        let plain = |foot: &str| {
            rows(&[
                "● 看看是谁",
                "",
                "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔",
                " Bash command",
                " Write who",
                "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
                " echo $(whoami) > out.txt",
                "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
                " │ Runs in ~/work",
                " │",
                " │ Auto mode can't check actions in this session, so",
                " │ this one needs your approval",
                "",
                " Do you want to proceed?",
                " ❯ No",
                "   Yes",
                "",
                foot,
            ])
        };
        let prompt = claude_prompt(&plain(" tab to amend · esc to cancel")).unwrap();
        assert_eq!(prompt.question, "Do you want to proceed?");
        let options: Vec<(u32, &str, bool)> = (prompt.options.iter())
            .map(|one| (one.key, one.label.as_str(), one.selected))
            .collect();
        assert_eq!(options, [(0, "No", true), (0, "Yes", false)]);
        assert_eq!(prompt.head, ["Bash command", "Write who"]);
        assert_eq!(prompt.body, ["echo $(whoami) > out.txt"]);
        // 隔开的两段分得开
        let foot = [
            "Runs in ~/work",
            "",
            "Auto mode can't check actions in this session, so",
            "this one needs your approval",
        ];
        assert_eq!(prompt.foot, foot);
        // 别的菜单也是一列没编号的选项：不是确认
        assert!(claude_prompt(&plain(" enter to confirm · esc to cancel")).is_none());
    }

    #[test]
    fn claude_code_窄窗口里的确认框_折开的问话和选项接回来() {
        // 45 列：网址写到右边从中间断开，别的照词折
        let screen = rows(&[
            "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔",
            " Edit file",
            " notes/today.txt",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " 1  alpha",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " Do you want to make this edit to",
            " today.txt?",
            " ❯ 1. Yes",
            "   2. Yes, and don't ask again for curl -s",
            "      https://example.com/api/v1/items?limit=1",
            "      00&offset=20&sort=created_at -H",
            "      \"Accept: application/json\"",
            "   3. No",
            "",
            " esc to cancel · tab to amend",
        ]);
        let prompt = claude_prompt(&screen).unwrap();
        assert_eq!(
            prompt.question,
            "Do you want to make this edit to today.txt?"
        );
        assert!(prompt.foot.is_empty());
        assert_eq!(
            prompt.options[1].label,
            "Yes, and don't ask again for curl -s \
             https://example.com/api/v1/items?limit=100&offset=20&sort=created_at -H \
             \"Accept: application/json\""
        );
    }

    #[test]
    fn 折下来的一行接回去_照词折的加空格_断开的和中文直接接() {
        let joined = |text: &str, next: &str, full: bool| {
            let mut text = text.to_string();
            rejoin(&mut text, next, full, 20);
            text
        };
        assert_eq!(joined("one two", "three", false), "one two three");
        // 写到了右边，但一行放得下这个词：正好在空格那里折开
        assert_eq!(joined("one two three", "four", true), "one two three four");
        assert_eq!(
            joined("see /very/long/path", "/to/file.txt", true),
            "see /very/long/path/to/file.txt"
        );
        assert_eq!(joined("先看一下", "这个文件", true), "先看一下这个文件");
        // 表情后面的英文是另一个词
        assert_eq!(joined("ship it 🚀", "now", true), "ship it 🚀 now");
        assert_eq!(cells("a中🙂"), 5);
        // 叠在别的字上的不占格子
        assert_eq!(cells("⚠\u{fe0f}e\u{301}ที่✅"), 5);
    }

    #[test]
    fn 带表情的消息在屏幕上找得到_画没画附加字符都一样() {
        let shown = rows(&["❯ 看 ⚠ 这个 1\u{20e3}", "● 好", "❯ 再看 ❤\u{fe0f}", "● 好"]);
        let sent = ["看 ⚠\u{fe0f} 这个 1\u{fe0f}\u{20e3}", "再看 ❤"];
        assert_eq!(locate_all(&shown, &sent), [Some(0), Some(2)]);
    }

    #[test]
    fn 一格里叠着的附加字符跟着那个字_看不见的不要() {
        let cell = |c: char, marks: &[char]| -> String {
            Row::cell(c, Some(marks), Shade::Plain)
                .map(|(c, _)| c)
                .collect()
        };
        assert_eq!(cell('⚠', &['\u{fe0f}']), "⚠\u{fe0f}");
        assert_eq!(cell('1', &['\u{fe0f}', '\u{20e3}']), "1\u{fe0f}\u{20e3}");
        assert_eq!(cell('ท', &['\u{e35}', '\u{e48}']), "ที่");
        assert_eq!(cell('a', &['\u{200b}', '\u{202e}', '\u{301}']), "a\u{301}");
        assert_eq!(cell(' ', &['\u{200d}']), " ");
        let row = Row::from_cells(Row::cell(' ', Some(&['\u{200d}']), Shade::Plain), false);
        assert_eq!(row.text, "");
    }

    #[test]
    fn 不是确认框的不认() {
        // 回复里的编号列表，下面是输入框
        let reply = rows(&[
            "● 步骤如下：",
            "  1. 安装",
            "  2. 运行",
            "",
            "────────────────────────────────────────",
            "❯ ",
            "────────────────────────────────────────",
            "  ⏸ manual mode on · ? for shortcuts",
        ]);
        assert!(claude_prompt(&reply).is_none());
        // 信任目录的框：选项没有编号
        let trust = rows(&[
            " Quick safety check: Is this a project you created or one you trust?",
            " ❯ No, exit",
            "   Yes, I trust this folder",
            "",
            " Enter to confirm · Esc to cancel",
        ]);
        assert!(claude_prompt(&trust).is_none());
        // 编号不连着
        let gap = rows(&[" Pick one?", " ❯ 1. A", "   3. C", "", " Esc to cancel"]);
        assert!(claude_prompt(&gap).is_none());
    }

    #[test]
    fn claude_code_干活时转圈的那一行() {
        let screen = rows(&[
            "● Bash(echo kuai > out.txt)",
            "  ⎿  (No output)",
            "",
            "· Creating… (3s · ↓ 172 tokens)",
            "  ⎿  Tip: Use alt+v to paste images from your clipboard",
            "",
            "────────────────────────────────────────",
            "❯ ",
            "────────────────────────────────────────",
            "  ⏸ manual mode on · esc to interrupt",
        ]);
        assert_eq!(
            claude_spinner(&screen),
            Some(Spinner {
                secs: 3,
                tokens: Some(172)
            })
        );
        assert_eq!(
            spinner_line("✶ Pondering… (1m 5s · ↑ 1.2k tokens · thinking)"),
            Some(Spinner {
                secs: 65,
                tokens: Some(1200)
            })
        );
        assert_eq!(
            spinner_line("✻ Cooking… (12s)"),
            Some(Spinner {
                secs: 12,
                tokens: None
            })
        );
        // 干完以后的那一行不是
        assert!(spinner_line("✻ Cogitated for 6s · done 2:03 PM").is_none());
        assert!(spinner_line("● 回复里写着 Creating… (3s)").is_none());
    }

    #[test]
    fn claude_code_的输入框在不在() {
        // 2.1.332 闲着时的最下面几行
        let idle = rows(&[
            "  类错误无法通过编译。",
            "",
            "✻ Cogitated for 5s · done 2:05 PM",
            "",
            RULE,
            "❯",
            RULE,
            "  ⏸ manual mode on · ? for shortcuts                       /rc",
            "",
        ]);
        assert!(claude_input_box(&idle));
        // 关掉 /model 的菜单以后画面变矮，输入框下面空着二十多行
        let mut shrunk = idle.clone();
        shrunk.extend((0..26).map(|_| Row::new("")));
        assert!(claude_input_box(&shrunk));
        // 输入框里写了几行、贴了图
        let mut typed = rows(&[RULE, "❯ [Image #1] 第一行", "  第二行", "  第三行", RULE]);
        typed.push(Row::new("  ⏸ manual mode on · ? for shortcuts"));
        assert_eq!(
            claude_input_text(&typed).as_deref(),
            Some("❯ [Image #1] 第一行\n  第二行\n  第三行")
        );
        // 确认框、信任目录的询问出来时没有输入框
        let prompt = rows(&[
            "────────────────────────────────────────────────────────────",
            " Do you want to create note.txt?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        assert!(!claude_input_box(&prompt));
        let trust = rows(&[
            " Quick safety check: Is this a project you created or one you trust?",
            " ❯ 1. Yes, I trust this folder",
            "   2. No, exit",
            "",
            " Enter to confirm · Esc to cancel",
        ]);
        assert!(!claude_input_box(&trust));
    }

    const RULE: &str = "────────────────────────────────────────────────";

    /// Claude Code 2.1.330 的屏幕最下面几行（从 kuaid 还原的屏幕里读的）。
    fn claude(prompt: &str) -> Vec<Row> {
        let mut screen = rows(&[
            "● 上一条回复的最后一行",
            "",
            "✻ Churned for 21m 10s · done 11:48 AM",
            "",
        ]);
        // 补满到 18 行，输入框连状态行一共 5 行，不超过三分之一
        while screen.len() < 13 {
            screen.insert(0, Row::new("  前面的输出"));
        }
        screen.extend(rows(&[
            RULE,
            prompt,
            RULE,
            "  ⏵⏵ auto mode on (shift+tab to cycle) · esc to interrupt    ✔ Update installed",
            "                                                            /rc failed",
        ]));
        screen
    }

    #[test]
    fn claude_code_的模型和思考深度() {
        let mut screen = rows(&[
            "PS C:\\work\\mochi> claude",
            " ▐▛███▜▌   Claude Code v2.1.335",
            "▝▜█████▛▘  Opus 5.5 with xhigh effort · Claude Max",
            "  ▘▘ ▝▝    ~\\work\\mochi",
            "",
        ]);
        assert_eq!(claude_model(&screen).as_deref(), Some("Opus 5.5"));
        assert_eq!(claude_effort(&screen), Some("xhigh"));
        // 状态行上写着的优先（改过以后开头那几行还是旧的）
        screen.extend(rows(&[
            RULE,
            "❯ ",
            RULE,
            "  ⏵⏵ auto mode on (shift+tab to cycle) · ← for agents      ◉ high · /effort",
        ]));
        assert_eq!(claude_effort(&screen), Some("high"));
        // 没有思考深度的模型
        let screen = rows(&["▝▜█████▛▘  Haiku 5.5 · Claude Max"]);
        assert_eq!(claude_model(&screen).as_deref(), Some("Haiku 5.5"));
        assert_eq!(claude_effort(&screen), None);
        // 回复里提到的不算
        let screen = rows(&["● Opus 5.5 is a model", "> Sonnet 4 is fine"]);
        assert_eq!(claude_model(&screen), None);
    }

    #[test]
    fn claude_code_状态行上的权限模式() {
        assert_eq!(claude_mode(&claude("❯ ")), Some("auto"));
        let mut screen = claude("❯ ");
        screen.truncate(16);
        screen.push(Row::new("  ⏸ plan mode on (shift+tab to cycle)"));
        assert_eq!(claude_mode(&screen), Some("plan"));
        // 状态行上没写：默认
        let mut screen = claude("❯ ");
        screen.truncate(16);
        screen.push(Row::new("  ? for shortcuts"));
        assert_eq!(claude_mode(&screen), Some("default"));
        // 确认框里的「switch to auto mode」不算；没有输入框认不出
        let screen = rows(&[
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and switch to auto mode · auto mode handles these prompts for you",
            "   3. No",
        ]);
        assert_eq!(claude_mode(&screen), None);
    }

    #[test]
    fn claude_code_输入框里提示符后面是不换行空格_下面列着命令() {
        // 测试终端里 /status 原来记成了「❯\u{a0}/status」，/exit 没记上
        let screen = claude("❯\u{a0}/status");
        assert_eq!(input_area(&screen, 17, false), Some(13..18));
        assert_eq!(message(&screen, 17, false).as_deref(), Some("/status"));
        // 打着斜杠命令时输入框下面列着命令，藏着的光标停在选中的那一项上
        let mut screen = claude("❯\u{a0}/exit");
        screen.truncate(16);
        screen.extend(rows(&[
            "  ⚠ Transcript saving is off",
            "  ❯ /exit                               Exit the CLI",
            "    /context                            Show what fills the context",
            "    /usage-credits                      Configure usage credits",
        ]));
        assert_eq!(message(&screen, 17, false).as_deref(), Some("/exit"));
    }

    #[test]
    fn claude_code_的输入框_从上面那条横线起() {
        let screen = claude("❯ 帮我看看");
        // 闲着时真光标在输入行上；忙着时停在状态行上：都从上面那条横线起
        assert_eq!(input_area(&screen, 14, false), Some(13..18));
        assert_eq!(input_area(&screen, 16, false), Some(13..18));
        assert_eq!(message(&screen, 14, true).as_deref(), Some("帮我看看"));
        assert_eq!(message(&screen, 16, true).as_deref(), Some("帮我看看"));
        // 空的输入框按回车不算
        assert_eq!(message(&claude("❯"), 14, true), None);
        assert_eq!(message(&claude("❯ "), 14, true), None);
    }

    #[test]
    fn 多行的消息_折过来的接上_换行的分开() {
        let mut screen = claude("❯ 第一行很长很长");
        screen[14].wraps = true;
        screen.insert(15, Row::new("接着写"));
        screen.insert(16, Row::new("  第二行"));
        screen.drain(..2);
        assert_eq!(
            message(&screen, 13, true).as_deref(),
            Some("第一行很长很长接着写\n第二行")
        );
    }

    #[test]
    fn 老版的方框输入框() {
        let mut screen = rows(&["输出"; 12]);
        screen.extend(rows(&[
            "╭──────────────────────────╮",
            "│ > fix the build          │",
            "╰──────────────────────────╯",
            "  ? for shortcuts",
        ]));
        assert_eq!(input_area(&screen, 13, true), Some(12..16));
        assert_eq!(message(&screen, 13, true).as_deref(), Some("fix the build"));
    }

    #[test]
    fn shell_的提示符那一行() {
        let mut screen = rows(&["输出"; 11]);
        screen.push(Row::new(r"PS C:\Users\me\repo> git status"));
        assert_eq!(input_area(&screen, 11, true), Some(11..12));
        assert_eq!(message(&screen, 11, true).as_deref(), Some("git status"));
        screen[11] = Row::new("me@box:~/code$ cargo build --release");
        assert_eq!(
            message(&screen, 11, true).as_deref(),
            Some("cargo build --release")
        );
        screen[11] = Row::new("root@box:/# ls");
        assert_eq!(message(&screen, 11, true).as_deref(), Some("ls"));
        // 认不出提示符：整行
        screen[11] = Row::new("mysql> select 1;");
        assert_eq!(
            message(&screen, 11, true).as_deref(),
            Some("mysql> select 1;")
        );
        // 问密码、用户名的（打的字不显示）
        screen[11] = Row::new("Enter passphrase for key '/home/me/.ssh/id_ed25519':");
        assert_eq!(message(&screen, 11, true), None);
        screen[11] = Row::new("Username for 'https://github.com':");
        assert_eq!(message(&screen, 11, true), None);
        // 空着按回车
        screen[11] = Row::new(r"PS C:\Users\me\repo>");
        assert_eq!(message(&screen, 11, true), None);
    }

    #[test]
    fn opencode_mini_输入与横幅和状态行分开() {
        let mut screen = rows(&[""; 24]);
        screen[1] = wrapped("▪ oc mini v2.3.2 · repo   ");
        screen[2] = wrapped("                          ");
        screen[3] = wrapped("┃ Render probe references ");
        screen[4] = wrapped("                          ");
        screen[5] = Row::new("Build · Fixture · ctrl+p menu");

        assert_eq!(input_area(&screen, 3, true), Some(3..6));
        let mark = message(&screen, 3, true).unwrap();
        assert_eq!(mark, "Render probe references");

        screen[3] = wrapped("› Render probe references ");
        assert_eq!(locate_all(&screen, &[&mark]), vec![Some(3)]);
    }

    #[test]
    fn 命令折成两行() {
        let mut screen = rows(&["输出"; 10]);
        screen.push(Row {
            text: r"PS C:\a\very\long\path> echo aaaa".into(),
            wraps: true,
            ..Row::default()
        });
        screen.push(Row::new("bbbb"));
        // 光标在折下来的那一行
        assert_eq!(input_area(&screen, 11, true), Some(10..12));
        assert_eq!(message(&screen, 11, true).as_deref(), Some("echo aaaabbbb"));
    }

    /// 一格一格都是打的字的一行，写满了折到下一行（行尾的空格留着）。
    fn wrapped(text: &str) -> Row {
        Row::from_cells(text.chars().map(|c| (c, Shade::Plain)), true)
    }

    #[test]
    fn 命令正好在空格那里折开_空格不丢() {
        // 测试终端里：提示符很长，`1..60 ` 正好写满第一行，原来记成了 `1..60| % …`
        let mut screen = rows(&["输出"; 10]);
        screen.push(wrapped(r"PS C:\Users\me\code\demo> 1..60 "));
        screen.push(Row::new(r#"| % { "after $_" }"#));
        assert_eq!(input_area(&screen, 11, true), Some(10..12));
        assert_eq!(
            message(&screen, 11, true).as_deref(),
            Some(r#"1..60 | % { "after $_" }"#)
        );
        // 程序换的行照样去掉行尾的空格
        assert_eq!(Row::new("abc  ").text, "abc");
    }

    #[test]
    fn powershell_多行语句记成一条() {
        let mut screen = rows(&["输出"; 9]);
        screen.push(Row::new(r"PS C:\repo> if ($true) {"));
        screen.push(Row::new(">> echo 2"));
        screen.push(Row::new(">> }"));
        // 光标在续行上：输入区从提示符那一行起，消息是整条语句、不带续行提示符
        assert_eq!(input_area(&screen, 11, true), Some(9..12));
        assert_eq!(
            message(&screen, 11, true).as_deref(),
            Some("if ($true) {\necho 2\n}")
        );
        assert!(continued(&screen, 11, true));
        assert!(!continued(&screen, 9, true), "提示符那一行不是续行");
        // 每按一次回车记一次：同一条语句换掉上一条
        let mut marks = Vec::new();
        record(&mut marks, "if ($true) {".into(), false, 1);
        record(&mut marks, "if ($true) {\necho 2".into(), true, 2);
        record(&mut marks, "if ($true) {\necho 2\n}".into(), true, 3);
        assert_eq!(marks.len(), 1);
        assert_eq!(
            (marks[0].text.as_str(), marks[0].at),
            ("if ($true) {\necho 2\n}", 3)
        );
        // 空着的续行上按回车（结束语句）：还是那一条
        record(&mut marks, "if ($true) {\necho 2\n}".into(), true, 4);
        assert_eq!(marks.len(), 1);
        // 不在续行上：一样的命令敲两次是两条
        record(&mut marks, "git status".into(), false, 5);
        record(&mut marks, "git status".into(), false, 6);
        assert_eq!(marks.len(), 3);
        // 在续行上、但上一条是别的（一次写好几行才按回车）：另记一条
        record(&mut marks, "echo 1\necho 2".into(), true, 7);
        assert_eq!(marks.len(), 4);
        // 提示符改过、认不出语句开头：只算光标这一行，去掉续行提示符
        let mut screen = rows(&["输出"; 10]);
        screen.push(Row::new("❯ if ($true) {"));
        screen.push(Row::new(">> echo 2"));
        assert_eq!(message(&screen, 11, true).as_deref(), Some("echo 2"));
        assert!(!continued(&screen, 11, true));
    }

    #[test]
    fn 提示符自己折开了也认得() {
        let mut screen = rows(&["输出"; 10]);
        screen.push(wrapped(r"PS C:\Users\me\a\very\long\pa"));
        screen.push(Row::new(r"th\to\repo> git status"));
        assert_eq!(input_area(&screen, 11, true), Some(10..12));
        assert_eq!(message(&screen, 11, true).as_deref(), Some("git status"));
    }

    #[test]
    fn 找消息时折开的几行连起来比() {
        // 第一行提示符后面只剩 5 个字：原来只看第一行认不出来，它和更早的刻度都跳不过去
        let history = vec![
            Row::new(r"PS C:\repo> echo alpha"),
            Row::new("alpha"),
            wrapped(r"PS C:\Users\me\code\demo> 1..60 "),
            Row::new(r#"| % { "after $_" }"#),
            Row::new("after 1"),
        ];
        assert_eq!(
            locate_all(&history, &["echo alpha", r#"1..60 | % { "after $_" }"#]),
            [Some(0), Some(2)]
        );
        // 提示符正好写满一行、命令整个在下一行的也认得
        let history = vec![
            wrapped(r"PS C:\Users\me\code\demo> "),
            Row::new("git status"),
        ];
        assert_eq!(locate_all(&history, &["git status"]), [Some(0)]);
    }

    #[test]
    fn 输入区下面空着的行不算_太高的不固定() {
        // 屏幕没满，提示符在第 1 行，下面全空着：只算提示符那一行
        let mut screen = rows(&["PS C:\\>"]);
        screen.extend(rows(&[""; 11]));
        assert_eq!(input_area(&screen, 0, true), Some(0..1));
        // Claude Code 刚开：输入框连状态行下面还空着几行
        let mut screen = claude("❯");
        screen.drain(..3);
        screen.extend(rows(&["", "", ""]));
        assert_eq!(input_area(&screen, 15, false), Some(10..15));
        // 改了窗口大小：输入框画在屏幕上面，藏起来的真光标停在最底下（49 行的屏幕上
        // 输入框在第 2～6 行、光标在第 48 行）。中间的空行不算进往上找的行数
        let mut screen = rows(&["", ""]);
        screen.extend(claude("❯").drain(13..));
        screen.extend(rows(&[""; 42]));
        assert_eq!(screen.len(), 49);
        assert_eq!(input_area(&screen, 48, false), Some(2..7));
        screen[3] = Row::new("❯ 改完了吗");
        assert_eq!(message(&screen, 48, false).as_deref(), Some("改完了吗"));
        // 输入框里写了很长一段，比三分之一高
        let mut screen = claude("❯ 第一行");
        for _ in 0..6 {
            screen.insert(15, Row::new("  又一行"));
        }
        assert_eq!(input_area(&screen, 14, false), None);
        assert_eq!(
            message(&screen, 14, false).as_deref(),
            Some("第一行\n又一行\n又一行\n又一行\n又一行\n又一行\n又一行")
        );
    }

    #[test]
    fn 退出_claude_code_以后_提示符上面留着的输入框不算() {
        let mut screen = claude("❯ 最后一条");
        screen.drain(..4);
        screen.push(Row::new(r"PS C:\repo> git log"));
        let prompt = screen.len() - 1;
        assert_eq!(input_area(&screen, prompt, true), Some(prompt..prompt + 1));
        assert_eq!(message(&screen, prompt, true).as_deref(), Some("git log"));
    }

    /// 按格子拼一行：`plain` 是打的字，`faint` 是跟在后面的淡色字。
    fn shaded(plain: &str, faint: &str) -> Row {
        let cells = plain
            .chars()
            .map(|c| (c, Shade::Plain))
            .chain(faint.chars().map(|c| (c, Shade::Faint)))
            .chain("   ".chars().map(|c| (c, Shade::Plain)));
        Row::from_cells(cells, false)
    }

    #[test]
    fn 光标后面的灰字建议_占位提示不算() {
        // PowerShell 的灰字建议（测试终端里只打了 claude，原来记成了 claude update）
        let mut screen = rows(&["输出"; 11]);
        screen.push(shaded(r"PS C:\repo> claude", " update"));
        assert_eq!(screen[11].faint, 7);
        assert_eq!(message(&screen, 11, true).as_deref(), Some("claude"));
        // 建议长到折到下一行：下一行整行都是灰字
        screen[11] = shaded(r"PS C:\repo> git", " log --oneline --graph");
        screen[11].wraps = true;
        screen.push(shaded("", "--all"));
        assert_eq!(message(&screen, 11, true).as_deref(), Some("git"));
        // Claude Code 空输入框里的占位提示，第一格是它画的反色光标
        let mut placeholder = Row::from_cells(
            [
                ('❯', Shade::Plain),
                (' ', Shade::Plain),
                ('T', Shade::Cursor),
            ]
            .into_iter()
            .chain("ry \"fix lint errors\"".chars().map(|c| (c, Shade::Faint))),
            false,
        );
        let mut screen = claude("");
        assert_eq!(placeholder.faint, 22);
        std::mem::swap(&mut screen[14], &mut placeholder);
        assert_eq!(message(&screen, 16, false), None);
        // 淡色字夹在中间的照样算；只有反色光标、没有淡色字的不去掉
        let row = Row::from_cells(
            "❯ a"
                .chars()
                .map(|c| (c, Shade::Faint))
                .chain([('b', Shade::Plain), ('c', Shade::Cursor)]),
            false,
        );
        assert_eq!(row.faint, 0);
    }

    /// Claude Code 2.1.330 问信任文件夹的样子（指针挪到了第二项上）。
    fn trust(pointer_on_yes: bool) -> Vec<Row> {
        let (no, yes) = match pointer_on_yes {
            true => ("   No, exit", " ❯ Yes, I trust this folder"),
            false => (" ❯ No, exit", "   Yes, I trust this folder"),
        };
        let mut screen = rows(&["输出"; 4]);
        screen.extend(rows(&[
            RULE,
            " Accessing workspace:",
            "",
            r" C:\repos\demo",
            "",
            " Quick safety check: Is this a project you created or one you trust?",
            "",
            " Security guide",
            "",
            no,
            yes,
            "",
            " Enter to confirm · Esc to cancel",
        ]));
        screen
    }

    #[test]
    fn 不带编号的菜单按的回车不算() {
        assert_eq!(message(&trust(true), 14, false), None);
        assert_eq!(message(&trust(false), 13, false), None);
        // 光标在的（shell 的 ❯ 提示符，上面一行碰巧缩进两格）照样算
        let screen = rows(&["  上一条命令的输出", "❯ git status"]);
        assert_eq!(message(&screen, 1, true).as_deref(), Some("git status"));
        assert_eq!(message(&screen, 1, false), None);
    }

    #[test]
    fn 选菜单时按的回车不算() {
        let mut screen = rows(&["输出"; 8]);
        screen.extend(rows(&[
            RULE,
            " Bash command",
            "   git push",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and don't ask again for git push commands",
            "   3. No, and tell Claude what to do differently (esc)",
        ]));
        assert_eq!(message(&screen, 12, true), None);
        // 只是以数字开头的消息照样算
        assert_eq!(
            message(&claude("❯ 1. 先改这个"), 14, true).as_deref(),
            Some("1. 先改这个")
        );
    }

    #[test]
    fn 提示符() {
        assert_eq!(prompt_rest("❯ hi"), Some("hi"));
        assert_eq!(prompt_rest("› hi"), Some("hi"));
        assert_eq!(prompt_rest("» hi"), Some("hi"));
        assert_eq!(prompt_rest(">>> 1+1"), Some("1+1"));
        assert_eq!(prompt_rest(r"PS C:\x y> ls"), Some("ls"));
        assert_eq!(prompt_rest("a@b:~/x y$ make"), Some("make"));
        // PowerShell 多行语句的续行
        assert_eq!(prompt_rest(">> echo 2"), Some("echo 2"));
        assert_eq!(prompt_rest(">>"), Some(""));
        assert_eq!(prompt_rest("普通的一行字"), None);
        // 「$ 」前面是空格的不是提示符（说明里的价格之类）
        assert_eq!(prompt_rest("costs about $ 5"), None);
    }

    #[test]
    fn 在记录里找消息_先找提示符后面的() {
        let history = rows(&[
            "❯ 发版",
            "● 好的，发版前先看清单。",
            "  发版的步骤：",
            "❯ 发版",
            "● 已发版。",
            r"PS C:\repo> git status",
        ]);
        // 回复里提到「发版」的行不算；两条一样的按先后对上
        assert_eq!(locate_all(&history, &["发版", "发版"]), [Some(0), Some(3)]);
        assert_eq!(
            locate_all(&history, &["发版", "git status"]),
            [Some(3), Some(5)]
        );
        // 只有正文里有的：退回找含有它的行
        assert_eq!(locate_all(&history, &["发版的步骤"]), [Some(2)]);
        // 多行的消息按第一行找；空白不算
        assert_eq!(locate_all(&history, &["git   status\n第二行"]), [Some(5)]);
        // 找不到的一条跳过，更早的接着找（最新的一条还排着队、没显示出来时，前面的照样找得到）
        assert_eq!(
            locate_all(&history, &["发版", "没有的", "git status"]),
            [Some(3), None, Some(5)]
        );
        assert_eq!(
            locate_all(&history, &["发版", "git status", "还在排队的"]),
            [Some(3), Some(5), None]
        );
        // 有一条找不到以后，更早的只认提示符后面的：只在回复里有的不算
        assert_eq!(
            locate_all(&history, &["发版的步骤", "git status", "还在排队的"]),
            [None, Some(5), None]
        );
        // 空的消息（只按了回车）跳过
        assert_eq!(
            locate_all(&history, &["发版", "", "git status"]),
            [Some(3), None, Some(5)]
        );
    }

    #[test]
    fn 长消息的开头折到了下一行() {
        let history = vec![
            Row {
                text: r"PS C:\Users\me\Documents\workspace\repo> echo 一二".into(),
                wraps: true,
                ..Row::default()
            },
            Row::new("三四五六七八九十一二三四五六七八九十"),
        ];
        assert_eq!(
            locate_all(&history, &["echo 一二三四五六七八九十一二三四五六七八九十"]),
            [Some(0)]
        );
    }

    #[test]
    fn 回复的开头() {
        let history = rows(&[
            "❯ 问一句",
            "",
            "● 第一行回复",
            RULE,
            "  第二行",
            "  第三行",
            "❯ 下一句",
        ]);
        assert_eq!(reply_after(&history, 0, 6, 2), ["● 第一行回复", "第二行"]);
        assert_eq!(reply_after(&history, 5, 6, 2), Vec::<String>::new());
    }

    #[test]
    fn 插件带来的_shell_照它的提示符认() {
        crate::shell::tests::install(crate::shell::tests::nu());
        for (line, typed, dir) in [
            ("~/app> ls -a", "ls -a", Some("~/app")),
            ("~/app>", "", Some("~/app")),
            (r"C:\a b\c> git status", "git status", Some(r"C:\a b\c")),
            // 自带的几种照旧
            (r"PS C:\x> ls", "ls", Some(r"C:\x")),
            ("me@box:~/a$ ls", "ls", Some("~/a")),
            ("❯ 你好", "你好", None),
        ] {
            assert_eq!(super::prompt_rest(line), Some(typed), "{line}");
            assert_eq!(super::prompt_dir(line).as_deref(), dir, "{line}");
        }
        assert_eq!(super::prompt_rest("a> b"), None);
    }

    #[test]
    fn 提示符里写着的目录() {
        use super::prompt_dir;
        let cases = [
            ("PS C:\\Users\\me\\repo> ", Some("C:\\Users\\me\\repo")),
            ("PS C:\\Users\\me\\repo>", Some("C:\\Users\\me\\repo")),
            ("PS C:\\> Get-Content a.txt", Some("C:\\")),
            (
                "PS Microsoft.PowerShell.Core\\FileSystem::\\\\nas\\share\\x> ls",
                Some("\\\\nas\\share\\x"),
            ),
            ("PS /home/me/repo> ls", Some("/home/me/repo")),
            ("PS HKLM:\\Software> ", None),
            (">> echo 2", None),
            ("root@dev:/data/repo# ls -la", Some("/data/repo")),
            ("me@box:~/code/x$ ", Some("~/code/x")),
            ("me@box:~$", Some("~")),
            ("(base) me@box:/opt/app$ python x.py", Some("/opt/app")),
            ("me@box ~/code> ", Some("~/code")),
            ("me@box:~/a dir$ ls", Some("~/a dir")),
            ("❯ ls", None),
            ("> fix the bug", None),
            ("mail me@example.com: /etc/hosts is fine", None),
            ("src/main.rs:3:5", None),
        ];
        for (line, expected) in cases {
            assert_eq!(prompt_dir(line).as_deref(), expected, "{line}");
        }
    }
}
