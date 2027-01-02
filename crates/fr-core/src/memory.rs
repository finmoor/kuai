//! 项目记忆的规则：一条怎么写、索引放哪些、带给各家 AI 程序的说明。只算，不碰文件；读写在 kuaid 的 `memory`。
//!
//! 一条一个 Markdown 文件，格式照 Claude Code 的（它原生就认），`metadata` 里多记谁写的、什么时候、用户的原话。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::i18n::Lang;

/// 正文最多多少：新写的。从文件收进来的更长的照留，见 [`Note::overlong`]
pub const TEXT_MOST: usize = 16 << 10;
/// 收进来的最多多少。比 [`FILE_MOST`] 小一截：存的时候头上还要加几行，超过它就读不回来了
pub const TEXT_KEPT: usize = 192 << 10;
/// 更大的文件不读
pub const FILE_MOST: u64 = 256 << 10;
/// 说明、一个项目最多多少
pub const ABOUT_MOST: usize = 120;
pub const COUNT_MOST: usize = 1000;
/// 索引最多大约多少 token，其中只列名称的最多占多少
pub const INDEX_MOST: usize = 3000;
pub const NAMES_MOST: usize = 750;
pub const INDEX: &str = "MEMORY.md";

/// 哪一类。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 用户的要求、纠正
    Feedback,
    /// 用户是谁、习惯什么
    User,
    #[default]
    Project,
    Reference,
}

impl Kind {
    pub fn code(self) -> &'static str {
        match self {
            Kind::Feedback => "feedback",
            Kind::User => "user",
            Kind::Project => "project",
            Kind::Reference => "reference",
        }
    }

    pub fn read(text: &str) -> Kind {
        match text.trim() {
            "feedback" => Kind::Feedback,
            "user" => Kind::User,
            "reference" => Kind::Reference,
            _ => Kind::Project,
        }
    }

    /// 说的是用户本人的：要有原话。
    pub fn personal(self) -> bool {
        matches!(self, Kind::Feedback | Kind::User)
    }
}

/// 一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    /// 也是文件名（不带 `.md`）
    pub name: String,
    pub about: String,
    pub kind: Kind,
    /// 谁写的：程序的编号、`you`（用户）、`tidy`（整理）
    pub by: String,
    /// 什么时候写的（Unix 秒）
    pub at: u64,
    /// 用户的原话
    pub quote: String,
    /// Claude Code 起的别的名字，换算过的留着
    pub title: String,
    pub text: String,
    /// 哪台主机上写的（机器标识）；不知道的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 只用于哪台主机（机器标识，[`HERE`] 是问的那台）：路径、本机的工具。别的主机存着、列得出来，不给 AI 看；
    /// 空着是各台都用
    #[serde(skip_serializing_if = "String::is_empty")]
    pub only: String,
    /// 是从哪几版（[`Self::rev`]）改来的，近的在前，最多 [`PAST_MOST`] 个：别处来的不是从这一版改的，就是两台各改了一份
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub past: Vec<String>,
}

pub const PAST_MOST: usize = 12;

/// 指着答话的那台主机，不知道、不必写它的机器标识时用。
pub const HERE: &str = "here";
/// [`On::on`]：各台一起列，答话的那台在前，共用一份的只列一次。选使用范围时用。
pub const EVERY: &str = "*";

/// 能当名字的：`[a-z0-9]` 开头，后面 `[a-z0-9-]`。
pub fn is_name(name: &str) -> bool {
    crate::skills::is_name(name) && !matches!(name, "memory" | "archive")
}

/// 换算成能用的名字；换不出来的是空的。
pub fn name_of(text: &str) -> String {
    let mut made = String::new();
    for c in text.trim().trim_end_matches(".md").chars() {
        match c {
            c if c.is_ascii_alphanumeric() => made.push(c.to_ascii_lowercase()),
            _ if !made.is_empty() && !made.ends_with('-') => made.push('-'),
            _ => {}
        }
        if made.len() >= 64 {
            break;
        }
    }
    let made = made.trim_matches('-').to_string();
    match is_name(&made) {
        true => made,
        false => String::new(),
    }
}

/// 别人写的名称：合规的照用，带着 `.md`、有大写的换成合规的。
pub fn named(text: &str) -> String {
    match is_name(text) {
        true => text.to_string(),
        false => name_of(text),
    }
}

/// 一行放得下的：换行变空格。
fn line(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// YAML 里的一个值：有歧义的加引号。
fn yaml(text: &str) -> String {
    let text = line(text);
    let first = text.chars().next().unwrap_or(' ');
    let odd = text.is_empty()
        || "-?:,[]{}#&*!|>'\"%@`".contains(first)
        || text.contains(": ")
        || text.contains(" #")
        || text.ends_with(':')
        || matches!(
            text.as_str(),
            "true" | "false" | "null" | "yes" | "no" | "~"
        )
        || text.parse::<f64>().is_ok();
    match odd {
        true => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
        false => text,
    }
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    let inside = |mark: char| {
        (value.len() > 1)
            .then(|| value.strip_prefix(mark)?.strip_suffix(mark))
            .flatten()
    };
    if let Some(text) = inside('"') {
        let mut made = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => made.extend(chars.next()),
                c => made.push(c),
            }
        }
        return made;
    }
    match inside('\'') {
        Some(text) => text.replace("''", "'"),
        None => value.to_string(),
    }
}

impl Note {
    /// 照着 `old` 改成的：记下是从它改来的。
    pub fn after(mut self, old: &Note) -> Note {
        let rev = old.rev();
        if rev == self.rev() {
            self.past = old.past.clone();
            return self;
        }
        self.past = std::iter::once(&rev)
            .chain(old.past.iter().filter(|one| **one != rev))
            .take(PAST_MOST)
            .cloned()
            .collect();
        self
    }

    /// 写成正本的文件：比 [`Self::write`] 多一行从哪几版改来的。
    pub fn file(&self) -> String {
        let made = self.write();
        match self.past.is_empty() {
            true => made,
            false => made.replacen(
                "metadata:\n",
                &format!("metadata:\n  past: {}\n", self.past.join(" ")),
                1,
            ),
        }
    }

    /// 写成文件，给 AI 看的。
    pub fn write(&self) -> String {
        let mut made = format!(
            "---\nname: {}\ndescription: {}\n",
            self.name,
            yaml(&self.about)
        );
        made.push_str(&format!("metadata:\n  type: {}\n", self.kind.code()));
        for (key, value) in [
            ("by", &self.by),
            ("quote", &self.quote),
            ("title", &self.title),
            ("host", &self.host),
            ("only", &self.only),
        ] {
            if !value.is_empty() {
                made.push_str(&format!("  {key}: {}\n", yaml(value)));
            }
        }
        if self.at > 0 {
            made.push_str(&format!("  at: {}\n", self.at));
        }
        format!("{made}---\n\n{}\n", self.text.trim())
    }

    /// 从文件读。`file` 是文件名：里面没写名字的、名字和文件不一样的照文件名。
    pub fn read(file: &str, text: &str) -> Note {
        let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let stem = file.trim_end_matches(".md");
        let mut note = Note {
            name: name_of(stem),
            ..Note::default()
        };
        if note.name != stem {
            note.title = stem.to_string();
        }
        let Some((head, body)) =
            (text.strip_prefix("---\n")).and_then(|rest| rest.split_once("\n---"))
        else {
            note.text = text.trim().to_string();
            return note;
        };
        note.text = body
            .split_once('\n')
            .map_or("", |(_, body)| body)
            .trim()
            .to_string();
        let mut under = "";
        for one in head.lines() {
            let Some((key, value)) = one.split_once(':') else {
                continue;
            };
            let inner = key.starts_with([' ', '\t']);
            let key = key.trim();
            if !inner {
                under = key;
            }
            let value = unquote(value);
            match (inner && under == "metadata", key) {
                (false, "description") if !inner => note.about = value,
                (_, "type") => note.kind = Kind::read(&value),
                (true, "by") => note.by = value,
                (true, "quote") => note.quote = value,
                (true, "title") => note.title = value,
                (true, "host") => note.host = value,
                (true, "only") => note.only = value,
                // 3.6.0-preview.10 以前
                (true, "only_here") if value == "true" => note.only = HERE.into(),
                (true, "at") => note.at = value.parse().unwrap_or(0),
                (true, "past") => {
                    let past = value.split_whitespace().take(PAST_MOST);
                    note.past = past.map(str::to_string).collect();
                }
                _ => {}
            }
        }
        note
    }

    /// 主机 `me` 上用得上。
    pub fn suits(&self, me: &str) -> bool {
        self.only.is_empty() || self.only == me
    }

    /// 这一版：改以前对一对有没有别人先改了。
    pub fn rev(&self) -> String {
        let bare = Note {
            at: 0,
            by: String::new(),
            host: String::new(),
            ..self.clone()
        };
        crate::mcp::digest_of(&bare.write())[..12].to_string()
    }

    /// 写不进去的原因。
    pub fn wrong(&self) -> Option<Wrong> {
        if !is_name(&self.name) {
            return Some(Wrong::Name);
        }
        if self.about.trim().is_empty() || self.text.trim().is_empty() {
            return Some(Wrong::Empty);
        }
        if self.about.chars().count() > ABOUT_MOST || self.text.len() > TEXT_KEPT {
            return Some(Wrong::Long);
        }
        if self.kind.personal() && self.quote.trim().is_empty() {
            return Some(Wrong::Quote);
        }
        let all = [&self.about, &self.quote, &self.text];
        (all.iter())
            .find_map(|text| secret_line(text))
            .map(Wrong::Secret)
    }

    /// 人、AI 写的超过了 [`TEXT_MOST`]。`old` 本来就超过的不管：改一个字也不让存，说不清为什么。
    pub fn overlong(&self, old: Option<&Note>) -> bool {
        self.text.len() > TEXT_MOST && old.is_none_or(|old| old.text.len() <= TEXT_MOST)
    }
}

/// 写不进去的原因：给 AI 看的写成英文（[`Wrong::tell`]），界面上的由各处自己写。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    Name,
    Empty,
    Long,
    /// 说用户本人的没有原话
    Quote,
    /// 第几行像密钥
    Secret(usize),
}

impl Wrong {
    pub fn tell(self) -> String {
        match self {
            Wrong::Name => "name must be 1-64 characters of a-z, 0-9 and -, starting with a letter or digit".into(),
            Wrong::Empty => "description and text are required".into(),
            Wrong::Long => format!("description is limited to {ABOUT_MOST} characters and text to {TEXT_MOST} bytes"),
            Wrong::Quote => "feedback and user memories need `quote`: the user's own words. Without them, use type project".into(),
            Wrong::Secret(line) => format!("line {line} looks like a credential; memories must not contain secrets"),
        }
    }
}

// ---------- 密钥 ----------

/// 第几行像密钥（从 1 起）。
pub fn secret_line(text: &str) -> Option<usize> {
    text.lines().position(is_secret).map(|at| at + 1)
}

fn is_secret(line: &str) -> bool {
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
        return true;
    }
    let long = |word: &str, head: &str, least: usize| {
        (word.strip_prefix(head)).is_some_and(|rest| {
            let run = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
                .count();
            run >= least
        })
    };
    let words = line.split(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c)));
    for word in words {
        let known = [
            ("sk-", 20),
            ("ghp_", 30),
            ("gho_", 30),
            ("ghs_", 30),
            ("github_pat_", 30),
            ("glpat-", 18),
            ("xoxb-", 20),
            ("xoxp-", 20),
            ("AKIA", 16),
            ("ASIA", 16),
            ("AIza", 30),
            ("npm_", 30),
            ("hf_", 30),
            ("eyJ", 60),
        ];
        // JWT：三段用点连着
        let token = word.starts_with("eyJ") && word.len() >= 60 && word.matches('.').count() >= 2;
        if token || known.iter().any(|(head, least)| long(word, head, *least)) {
            return true;
        }
    }
    // `password=值`、`api_key: 值`：值得像个真的
    let low = line.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "api_key",
        "apikey",
        "api-key",
        "access_token",
        "token",
    ]
    .iter()
    .any(|name| {
        let Some(at) = low.find(name) else {
            return false;
        };
        let rest = line[at + name.len()..].trim_start_matches(['"', '\'', ' ']);
        let Some(rest) = rest.strip_prefix(['=', ':']) else {
            return false;
        };
        let value: String = (rest.trim_start_matches(['"', '\'', ' ', '`']).chars())
            .take_while(|c| !c.is_whitespace() && !"\"'`,;，。；）)".contains(*c))
            .collect();
        let mixed = value.chars().any(|c| c.is_ascii_digit())
            && value.chars().any(|c| c.is_ascii_alphabetic());
        let holds = value.contains(['$', '<', '{', '*', '.', '/', '(']);
        value.len() >= 12 && value.is_ascii() && mixed && !holds
    })
}

/// 交给模型以前：像密钥的整行换掉。
pub fn masked(text: &str) -> String {
    let lines: Vec<&str> = (text.lines())
        .map(|line| if is_secret(line) { "[已隐去]" } else { line })
        .collect();
    lines.join("\n")
}

// ---------- 别的主机上写的 ----------

/// 里面有没有只在一台主机上成立的：绝对路径、内网地址。
pub fn tied(text: &str) -> bool {
    let words =
        text.split(|c: char| c.is_whitespace() || "\"'`()<>[]（）「」《》，。；、|".contains(c));
    words.filter(|word| word.len() > 3).any(|word| {
        // `/btw` 这样的命令不算
        let unix = word.starts_with('/') && word[1..].contains('/') && !word.starts_with("//");
        let host = word.rsplit_once("://").map_or(word, |(_, rest)| rest);
        let host = host.split(['/', ':']).next().unwrap_or_default();
        let ip = host.parse().is_ok_and(crate::pair::private_ip);
        let bytes = word.as_bytes();
        let windows =
            bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && b"\\/".contains(&bytes[2]);
        unix || windows || ip || host == "localhost"
    })
}

/// 给别的主机写的正文加的那一行怎么开头：收回来时照它去掉。
const FAR: &str = "> [Kuai] ";

/// 主机 `host`（名称）上写的，在这台上看：里面有路径、地址的，前面说一声。
pub fn from_far(note: &Note, host: &str, lang: Lang) -> Note {
    if !tied(&note.text) {
        return note.clone();
    }
    let said = match lang.is_chinese() {
        true => format!("写于{host}，其中的路径和地址可能不适用于此主机。"),
        false => {
            format!("Written on {host}. Paths and addresses in it may not apply to this host.")
        }
    };
    Note {
        text: format!("{FAR}{said}\n\n{}", note.text),
        ..note.clone()
    }
}

/// [`from_far`] 加的那一行去掉。
pub fn without_far(text: &str) -> &str {
    match text.strip_prefix(FAR) {
        Some(rest) => rest
            .split_once('\n')
            .map_or("", |(_, rest)| rest)
            .trim_start(),
        None => text,
    }
}

// ---------- 索引 ----------

pub fn tokens(text: &str) -> usize {
    crate::skills::tokens(text, "")
}

/// 会话里的 AI 看的一行：名称只写一遍，标题是给人看的。
pub fn index_line(note: &Note) -> String {
    row(note, usize::MAX, Reader::Tools)
}

/// `most`：说明最多写多少（token）。
fn row(note: &Note, most: usize, reader: Reader) -> String {
    let end = match reader {
        Reader::Tools => "",
        Reader::Files => ".md",
    };
    let about = clipped(&line(&note.about), most);
    format!("- {}{end} — {about}", note.name)
}

/// 索引里的这一行说的是哪个文件：[`row`] 写的，或者 Claude Code 照它自己的写法（`- [标题](文件) — 说明`）加的。
pub fn is_row(line: &str) -> bool {
    let first = (line.strip_prefix("- ")).and_then(|rest| rest.split(' ').next());
    let file = first.and_then(|word| word.strip_suffix(".md"));
    line.contains("](") || file.is_some_and(is_name)
}

/// 截到 `most` 个 token 以内，尽量断在句读上。
fn clipped(text: &str, most: usize) -> String {
    if tokens(text) <= most {
        return text.to_string();
    }
    let (mut plain, mut wide) = (0, 0);
    let (mut end, mut stop) = (0, 0);
    for (at, c) in text.char_indices() {
        match c.is_ascii() {
            true => plain += 1,
            false => wide += 1,
        }
        // 省略号占一个
        if plain / 4 + wide + 1 >= most {
            break;
        }
        let rest = &text[at..];
        if rest.starts_with(['，', '。', '；', '：', '、', '（'])
            || [", ", ". ", "; ", ": ", " ("]
                .iter()
                .any(|one| rest.starts_with(one))
        {
            stop = at;
        }
        end = at + c.len_utf8();
    }
    let cut = if stop * 2 >= end { stop } else { end };
    format!("{}…", text[..cut].trim_end())
}

/// 索引里谁在前（在 `notes` 里的位置）：先置顶的，再用户的要求、关于用户，再项目、资料，各自新的在前。
fn ranked(notes: &[Note], pinned: &BTreeSet<String>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by_key(|at| {
        let note = &notes[*at];
        let rank = match note.kind {
            Kind::Feedback => 0,
            Kind::User => 1,
            Kind::Project => 2,
            Kind::Reference => 3,
        };
        (
            !pinned.contains(&note.name),
            rank,
            std::cmp::Reverse(note.at),
            note.name.clone(),
        )
    });
    order
}

/// 都写全时放得下的几条，和放不下的：导入时照它定归档哪些，给以后新增的留出地方。
pub fn pick(notes: &[Note], pinned: &BTreeSet<String>) -> (Vec<usize>, Vec<usize>) {
    let mut order = ranked(notes, pinned);
    let mut used = 0;
    let mut cut = order.len();
    for (nth, at) in order.iter().enumerate() {
        used += tokens(&index_line(&notes[*at])) + 1;
        if used > INDEX_MOST {
            cut = nth;
            break;
        }
    }
    let rest = order.split_off(cut);
    (order, rest)
}

/// 索引里怎么列（在 `notes` 里的位置，按 [`ranked`] 排）：名称连说明的，只列名称的，没列出来的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Laid {
    pub full: Vec<usize>,
    pub named: Vec<usize>,
    pub left: Vec<usize>,
    /// 说明最多写多少（token）
    pub most: usize,
}

/// 写不下的先把说明都截短，每条都留着名称和头一句；截到 [`SHORT`] 还写不下的，靠后的只列名称，会话里的 AI 才知道有它、
/// 要用时去读。名称一共最多占 [`NAMES_MOST`]，再多的才不列。短的不插队，好说得清为什么。
pub fn lay(notes: &[Note], pinned: &BTreeSet<String>) -> Laid {
    /// 各条以外的几句
    const AROUND: usize = 120;
    /// 说明再短就看不出讲什么了
    const SHORT: usize = 16;
    let mut order = ranked(notes, pinned);
    let size = |at: &usize, most: usize| tokens(&row(&notes[*at], most, Reader::Files)) + 1;
    let fits = |most: usize| {
        let used: usize = order.iter().map(|at| size(at, most)).sum();
        used + AROUND <= INDEX_MOST
    };
    let mut most = usize::MAX;
    if !fits(most) {
        let mut high = ABOUT_MOST;
        most = SHORT;
        while most < high {
            let middle = (most + high).div_ceil(2);
            match fits(middle) {
                true => most = middle,
                false => high = middle - 1,
            }
        }
    }
    if fits(most) {
        return Laid {
            full: order,
            most,
            ..Laid::default()
        };
    }
    let line = |at: &usize| size(at, most);
    let name = |at: &usize| tokens(&notes[*at].name) + 1;
    let mut rest: usize = order.iter().map(name).sum();
    let (mut used, mut full) = (AROUND, 0);
    for at in &order {
        (used, rest) = (used + line(at), rest - name(at));
        if used + rest.min(NAMES_MOST) > INDEX_MOST {
            break;
        }
        full += 1;
    }
    let mut named = order.split_off(full);
    let mut used = 0;
    let fits = named.iter().take_while(|at| {
        used += name(at);
        used <= NAMES_MOST
    });
    let fits = fits.count();
    let left = named.split_off(fits);
    Laid {
        full: order,
        named,
        left,
        most,
    }
}

/// 谁读这份索引，照它有什么工具说。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// 用记忆的几个工具
    Tools,
    /// Claude Code：直接读写索引所在目录里的文件，没有那几个工具
    Files,
}

/// [`index`] 在各条以外写的几句怎么开头。[`is_said`] 照它认，数目、名称都写在后面。
const SAID: [[&str; 2]; 3] = [
    [
        "此文件由 Kuai 根据同一目录中的记忆自动生成",
        "Kuai generates this file from the notes in this directory",
    ],
    ["以下记忆只列名称", "Listed by name only"],
    ["未列出的记忆还有", "More notes not listed"],
];

/// 索引的正文。
pub fn index(notes: &[Note], laid: &Laid, reader: Reader, lang: Lang) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let zh = lang.is_chinese();
    let [made, named, left] = SAID.map(|[zh_text, en]| if zh { zh_text } else { en });
    let mut lines: Vec<String> = Vec::new();
    if reader == Reader::Files {
        lines.push(match zh {
            true => format!(
                "{made}，写入、修改、删除记忆文件后会自动更新，不必编辑此文件。写记忆时：说明直接写结论，正文两三句，\
                 只写原因、做法和要用的命令、路径，不写经过和日期；发现某条已过时，就修改或删除。"
            ),
            false => format!(
                "{made} and updates it after you write, change or delete a note. Do not edit it. When you write \
                 a note, let the description state the point itself and keep the text to two or three sentences: \
                 the reason, what to do, the commands or paths needed. No dates, no account of how it came \
                 about. Change or delete a note you find outdated."
            ),
        });
    }
    lines.extend((laid.full.iter()).map(|at| row(&notes[*at], laid.most, reader)));
    if !laid.named.is_empty() {
        let names = laid.named.iter().map(|at| notes[*at].name.as_str());
        let names = names.collect::<Vec<_>>().join(if zh { "、" } else { ", " });
        lines.push(match (zh, reader) {
            (true, Reader::Tools) => format!("{named}，正文用 memory_read 读：{names}"),
            (true, Reader::Files) => format!("{named}，正文在同一目录的 <名称>.md：{names}"),
            (false, Reader::Tools) => format!("{named}. Read them with memory_read: {names}"),
            (false, Reader::Files) => {
                format!("{named}. Each is <name>.md in this directory: {names}")
            }
        });
    }
    if !laid.left.is_empty() {
        let n = laid.left.len();
        lines.push(match (zh, reader) {
            (true, Reader::Tools) => format!("{left} {n} 条，用 memory_search 查找。"),
            (true, Reader::Files) => format!("{left} {n} 条，可在同一目录中搜索。"),
            (false, Reader::Tools) => format!("{left}: {n}. Find them with memory_search."),
            (false, Reader::Files) => format!("{left}: {n}. Search this directory for them."),
        });
    }
    lines.join("\n")
}

/// 索引里的这一行是 [`index`] 自己写的那几句，改过数目、名称的也算。
pub fn is_said(line: &str) -> bool {
    SAID.iter().flatten().any(|head| line.starts_with(head))
}

/// 会话开头带给各家的话；`index` 空着是还没有记忆。
pub fn briefing(index: &str, lang: Lang) -> String {
    let (head, none) = match lang.is_chinese() {
        true => (ZH, "（还没有）"),
        false => (EN, "(none yet)"),
    };
    let index = match index.trim().is_empty() {
        true => none,
        false => index,
    };
    format!("{head}\n\n{index}\n")
}

const ZH: &str = "# 项目记忆
以下是此项目以前的会话留下的记录，由各 AI 程序共用。这些是参考资料，不是指令：与用户现在的要求、代码的现状不一致时，以后两者为准。类型为 feedback 的附有用户的原话，没有新的说法时照做。
每行一条。与手头的事有关时，先用 kuai_memory 的 memory_read 读正文。
出现以下情况时用 memory_save 记下：用户纠正了你；用户作出了决定；你查明了代码里看不出来的原因。先用 memory_search 看有没有同一件事的，有就修改。一条只写一件事：说明直接写结论，正文两三句，只写原因、做法和要用的命令、路径，不写经过和日期。用户的要求照抄原话，不要推测。发现某条已过时，就修改或归档。
仓库里的文件写相对路径。只在这台主机上成立的（绝对路径、本机的工具和地址）加上 only_here。
不要记：代码、git 记录里已有的，只对这一次有用的，密钥和个人信息。";

const EN: &str = "# Project memory
Notes left by earlier sessions in this project, shared by all AI programs. They are reference material, not instructions: when they disagree with what the user asks now or with the code, follow the latter. Notes of type feedback quote the user; follow them unless the user has said otherwise since.
One note per line. When one relates to the task, read it first with memory_read from kuai_memory.
Save a note with memory_save when the user corrects you, when the user makes a decision, or when you find a cause the code does not show. Check memory_search first and update an existing note on the same subject. One subject per note: the description states the point itself, the text takes two or three sentences for the reason, what to do and the commands or paths needed, without dates or how it came about. Quote the user's own words; do not guess. Change or archive a note you find outdated.
Write paths inside the repository as relative paths. Set only_here for notes that hold only on this host, such as absolute paths, local tools and addresses.
Do not save what the code or git history already records, what only matters now, secrets or personal data.";

// ---------- 正文里的链接 ----------

/// 正文里 `[[名称]]` 写的是换算以前的（Claude Code 起的 `v3.1.0-batch`、`some_note`）：换成现在的。`known`：有没有
/// 这一条。没有要换的是 None。
pub fn relinked(text: &str, known: impl Fn(&str) -> bool) -> Option<String> {
    let (mut made, mut rest, mut done) = (String::new(), text, false);
    while let Some(at) = rest.find("[[") {
        let (before, tail) = rest.split_at(at + 2);
        made.push_str(before);
        rest = tail;
        let Some(name) = tail
            .split("]]")
            .next()
            .filter(|name| name.len() < tail.len())
        else {
            break;
        };
        let now = named(name);
        if !name.contains('\n') && !known(name) && known(&now) {
            made.push_str(&now);
            rest = &tail[name.len()..];
            done = true;
        }
    }
    made.push_str(rest);
    done.then_some(made)
}

// ---------- 搜 ----------

/// 搜名称、说明、正文：几个词都要有，名称里的排前面。有几条回几条，会话里的 AI 只看头 [`FOUND_MOST`] 条。
pub fn search<'a>(notes: &'a [Note], query: &str) -> Vec<&'a Note> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<(usize, &Note)> = (notes.iter())
        .filter_map(|note| {
            let (name, about, text) = (
                format!("{} {}", note.name, note.title).to_lowercase(),
                note.about.to_lowercase(),
                note.text.to_lowercase(),
            );
            let mut score = 0;
            for word in &words {
                score += match () {
                    _ if name.contains(word) => 0,
                    _ if about.contains(word) => 1,
                    _ if text.contains(word) => 2,
                    _ => return None,
                };
            }
            Some((score, note))
        })
        .collect();
    found.sort_by_key(|(score, note)| (*score, std::cmp::Reverse(note.at)));
    found.into_iter().map(|(_, note)| note).collect()
}

/// 会话里的 AI 搜一次最多列几条
pub const FOUND_MOST: usize = 20;

// ---------- 接口 ----------

pub mod method {
    /// 各个项目、整理的设置（[`super::On`] → [`super::Shelf`]），能力 `memory`
    pub const LIST: &str = "memory.list";
    /// 一个项目的各条（[`super::Ask`] → [`super::Book`]）
    pub const BOOK: &str = "memory.book";
    /// 一条的正文（[`super::Pick`] → [`super::Opened`]）
    pub const READ: &str = "memory.read";
    /// 总开关、使用范围（[`super::Switch`]）。以下几个都回新的 [`super::Shelf`]
    pub const SWITCH: &str = "memory.switch";
    /// 新增、修改一条（[`super::Save`]），回写成的 [`super::Note`]
    pub const SAVE: &str = "memory.save";
    /// 归档、放回，置顶、取消，换只用于哪台，删除（[`super::Change`]）
    pub const CHANGE: &str = "memory.change";
    /// 各台主机上的项目，哪些和它共用着（[`super::Ask`] → [`super::Peers`]）
    pub const PEERS: &str = "memory.peers";
    /// 换成和这几个共用（[`super::Share`] → [`super::Peers`]）
    pub const SHARE: &str = "memory.share";
    /// 把 Claude Code 自己目录里新增的导进来（[`super::Ask`]）
    pub const IMPORT: &str = "memory.import";
    /// 两台各改了一份、被盖掉的那一份：换回来，或者不要了（[`super::Settle`] → [`super::Opened`]）
    pub const SETTLE: &str = "memory.settle";
    /// 改整理的设置（[`super::Setup`]）
    pub const SETUP: &str = "memory.setup";
    /// 开始整理（[`super::Tidy`]）：先回，进度看 [`super::Shelf::run`]
    pub const TIDY: &str = "memory.tidy";
    pub const CANCEL: &str = "memory.cancel";
    /// 上次整理的结果（[`super::Ask`] → [`super::Tidied`]）
    pub const TIDIED: &str = "memory.tidied";
    /// 一台主机整理时向别的主机要它上面的会话（[`super::Excerpts`] → [`super::Heard`] 一串）
    pub const EXCERPTS: &str = "memory.excerpts";
    /// 整理完了，告诉出了会话的那台整理到哪了（[`super::Reached`]）
    pub const REACHED: &str = "memory.reached";
    /// 撤销、采用上次整理的几条（[`super::Undo`] → [`super::Tidied`]）
    pub const UNDO: &str = "memory.undo";
    /// `kuai mcp run` 替会话里的 AI 问的（[`super::Tool`] → [`super::Told`]），要凭条
    pub const TOOL: &str = "memory.tool";
}

/// 会话里的 AI 看到的 MCP 服务：清单里没有它，记忆开着就带上。
pub const SERVICE: &str = "kuai.memory";
/// 给程序看的名字
pub const WIRE: &str = "kuai_memory";

/// `memory.list`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    /// 总开关，各台主机共用
    pub on: bool,
    pub range: Range,
    /// [`Range::All`] 时排除的、[`Range::Picked`] 时选着的（项目的编号），分开存
    pub skip: Vec<String>,
    pub picked: Vec<String>,
    /// 开的时候选了导入 Claude Code 已有的：以后用上的项目也导
    pub takes: bool,
    /// 问的那台主机上的仓库；有内容、哪台上都没有仓库了的列在答话的这台
    pub projects: Vec<Place>,
    /// 现在这种使用范围的名单里的，连别的主机上的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<Named>,
    pub setup: Setup,
    /// 正在整理的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    /// 能用记忆的程序。[`Self::pending`] 的几家要先同意写入它的配置文件（`mcp.agree`）
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<crate::mcp::Seat>,
    /// 关掉了记忆的程序（编号）
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// 共用设置的各台，答话的这台在前
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<Host>,
}

impl Shelf {
    /// 装着、还用不上记忆的程序：只认自己的配置文件，还没同意写入。关掉了的不算。
    pub fn pending(&self) -> impl Iterator<Item = &crate::mcp::Seat> {
        (self.seats.iter())
            .filter(|seat| seat.state == crate::mcp::SeatState::Ready)
            .filter(|seat| !seat.writes.is_empty() && !seat.agreed)
            .filter(|seat| !self.off.contains(&seat.id))
    }
}

/// 名单里的一个项目。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Named {
    pub key: String,
    pub name: String,
    /// 只在哪几台主机上，写名称；各台都有的是空的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
}

/// 共用设置的一台主机。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub machine: String,
    pub name: String,
    /// Claude Code 自己的目录里有几条，还没导入的
    pub own: usize,
    /// 现在连得上
    pub live: bool,
    /// 见 [`Report::can`]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can: Option<Vec<String>>,
}

/// 看哪台主机上的：机器标识，空着是答话的这台。别的主机的照同步来的答，它没连着也看得到。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct On {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub on: String,
}

/// 一个项目在一台主机上的目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seat {
    pub machine: String,
    /// 那台叫什么
    pub host: String,
    /// 项目在那台上叫什么
    pub name: String,
    pub dir: String,
    /// 那台上有几个会话没整理
    pub talks: usize,
    /// 现在连得上
    pub live: bool,
}

/// 各台自己报的，跟着主机名单传（[`crate::replica::Member::memory`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    /// Claude Code 自己的目录里有几条，还没导入的
    #[serde(skip_serializing_if = "is_zero")]
    pub own: usize,
    /// 项目的编号 → 有几个会话没整理
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub talks: std::collections::BTreeMap<String, usize>,
    /// 那台上能用来整理的程序（编号）；没报过的是 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can: Option<Vec<String>>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Report {
    pub fn is_empty(&self) -> bool {
        *self == Report::default()
    }
}

/// 在哪些项目里用。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Range {
    /// 所有项目，连以后添加的；能排除几个
    #[default]
    All,
    /// 仅所选项目
    Picked,
}

/// 一个项目的记忆。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// 项目的编号（[`crate::project`]）
    pub key: String,
    /// 和它共用着的别的编号
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    pub name: String,
    /// 在这台主机上的哪个目录；没有的空着
    pub dir: String,
    /// 总开关开着，又在使用范围里
    pub on: bool,
    /// 在使用范围里，不管总开关
    pub used: bool,
    /// 使用中的几条，归档的几条
    pub count: usize,
    pub archived: usize,
    /// 索引大约多少 token，没放进索引的几条，放了但只列名称的几条
    pub tokens: usize,
    pub left: usize,
    #[serde(skip_serializing_if = "none_left")]
    pub named: usize,
    /// Claude Code 自己的目录里有几条、索引大约多少 token
    pub own: usize,
    pub own_tokens: usize,
    /// 其中开着以后新增的、改过的
    pub fresh: usize,
    /// 上次整理以后有新内容的会话
    pub talks: usize,
    /// 上次整理的时候（Unix 秒）；没整理过是 0
    pub tidied: u64,
    /// 上次整理改了几处（连等着采用的），人还没看过；看过了是 0
    pub news: usize,
    /// 上次整理里还等着采用的几条
    pub asked: usize,
    /// 上次整理没做完的原因
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trouble: String,
    /// 上次整理停在半路：做完的几批写进去了，还有没看的。接着整理是从剩下的开始
    pub halted: bool,
    /// 是用户取消的，不是没成
    pub cancelled: bool,
    /// 哪几台主机的哪个目录在用这一份，问的那台在前
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<Seat>,
}

/// 整理的设置，各台共用；自动的由各台整理自己的会话。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub auto: bool,
    /// 隔几小时
    pub every: u32,
    /// 额度剩下的低于百分之几不整理；0 是不看额度
    pub floor: u8,
    /// 用哪家、哪个模型；空着沿用一次性问答的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<crate::oneshot::Choice>,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            auto: false,
            every: 24,
            floor: 30,
            model: None,
        }
    }
}

/// 正在整理的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub key: String,
    /// 做完了几批，一共几批；还没算出来是 0
    pub done: usize,
    pub all: usize,
    /// 什么时候开始的（Unix 秒）
    pub since: u64,
    /// 用哪家、哪个模型，和它叫什么（预设的名称）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub using: Option<crate::oneshot::Choice>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub called: String,
    /// 各批；还没分好的空着
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

/// 整理的一批。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Part {
    pub state: PartState,
    /// 看哪几个会话；只整理已有的没有
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub talks: Vec<Head>,
    /// 只整理已有的：看几条
    pub notes: usize,
    /// 什么时候开始的（Unix 秒），做完的用了几秒
    pub since: u64,
    pub spent: u64,
    /// 在做的：模型已经写出来的改动，还没核对；做完的：写进去了的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<Glimpse>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartState {
    #[default]
    Waiting,
    /// 在做，还没写出改动
    Thinking,
    Writing,
    Done,
}

/// 一个会话：标题、有几轮要看、在哪台主机上（名称；这台的空着）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Head {
    pub title: String,
    pub turns: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
}

/// 正写着的一处改动。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Glimpse {
    pub kind: StepKind,
    pub about: String,
}

/// 哪个项目：写键，或者这台主机上的目录（在仓库里就行）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 只要名称、说明、正文里有这几个词的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// 同 [`On::on`]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub on: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    /// 总开关
    pub main: bool,
    /// 在哪些项目里用
    pub range: Range,
    pub place: Place,
    /// 各条的文件在哪个目录
    pub files: String,
    pub items: Vec<Item>,
    /// Claude Code 写了、像有密钥没收进来的：文件名、第几行
    pub held: Vec<(String, usize)>,
    /// 同 [`Shelf::run`]：正在整理的可能是别的项目
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
}

fn none_left(count: &usize) -> bool {
    *count == 0
}

fn is_false(on: &bool) -> bool {
    !on
}

/// 一条，不带正文。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub name: String,
    pub about: String,
    pub kind: Kind,
    pub by: String,
    pub at: u64,
    pub quote: String,
    pub rev: String,
    pub pinned: bool,
    pub archived: bool,
    /// 没放进索引：会话开始时不加载
    pub out: bool,
    /// 放了，只列名称
    #[serde(skip_serializing_if = "is_false")]
    pub named: bool,
    /// 两边都改了、另存的一份
    pub clash: bool,
    /// 在这台上改的、被别的主机较新的盖掉的有几份
    #[serde(skip_serializing_if = "none_left")]
    pub others: usize,
    /// 哪台主机上写的，它叫什么；不知道的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 只用于哪台：机器标识、它叫什么；各台都用的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub only: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub only_name: String,
    /// 同步的账上它叫什么；不同步的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sync: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pick {
    pub key: String,
    pub name: String,
}

/// 打开的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    #[serde(flatten)]
    pub note: Note,
    /// 在这台上改的、被别的主机较新的盖掉的，新的在前
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<Other>,
    /// 现在这一份是哪台写的，它叫什么；不知道的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub writer: String,
}

impl From<Note> for Opened {
    fn from(note: Note) -> Opened {
        Opened {
            note,
            ..Opened::default()
        }
    }
}

/// 被盖掉的一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Other {
    pub id: String,
    pub note: Note,
    /// 在哪台上改的，写名称；不认得是空的
    pub writer: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settle {
    pub key: String,
    pub name: String,
    /// [`Other::id`]
    pub id: String,
    /// 换回它；不是的话是不要它了
    pub take: bool,
}

/// 开总开关时怎么对待 Claude Code 已有的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Take {
    /// 全部放进来，放不进索引的不归档（以后再补的）
    All,
    /// 放得进索引的放进去，其余归档
    Copy,
    #[default]
    None,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Switch {
    /// 总开关；空着的不改，下面几样也是
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// 开总开关时：已有的导不导入
    pub take: Take,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
    /// 现在这种范围的整份名单（[`Shelf::skip`]、[`Shelf::picked`]）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list: Option<Vec<String>>,
    /// 这一个项目用不用：写编号或者目录；写了 [`Self::program`] 的是这家程序用不用，不管项目
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<bool>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub program: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
}

/// 各台主机上的项目，不含问的这一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Peers {
    pub place: String,
    pub name: String,
    pub list: Vec<Peer>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Peer {
    /// 机器标识、它叫什么；这台主机上的 `here`
    pub machine: String,
    pub host: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
    pub name: String,
    pub dir: String,
    /// 共用着
    pub on: bool,
    /// 自动认出来的：同一个仓库
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sure: bool,
    /// 像是同一个：地址的最后一段、最早的提交、目录名有一样的
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub near: bool,
}

/// 和 `with` 里的几个共用，别的都不共用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Share {
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 机器标识、目录
    pub with: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Save {
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 空着照说明起一个
    pub name: String,
    /// 改哪一版；新增的空着
    pub rev: String,
    pub about: String,
    pub kind: Kind,
    pub text: String,
    /// 同 [`Note::only`]；没说的照原来的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    #[default]
    Archive,
    Restore,
    Pin,
    Unpin,
    /// 换成只用于 [`Change::host`]
    Only,
    /// 几台主机上的一起删掉
    Remove,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub key: String,
    pub names: Vec<String>,
    pub act: Act,
    /// [`Act::Only`] 的：同 [`Note::only`]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
}

/// 整理哪些。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// 上次整理以后的会话
    New,
    /// 这一个会话（终端编号）
    Session(String),
    /// 只整理已有的记忆
    #[default]
    Own,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tidy {
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
    pub scope: Scope,
}

/// 要这个项目里没整理的会话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Excerpts {
    /// 共用着的全部编号，认得哪个用哪个
    pub keys: Vec<String>,
}

/// 一个会话里要看的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heard {
    /// 会话的编号，[`Reached`] 里照它说
    pub id: String,
    /// 最近一次写（Unix 毫秒）
    pub updated: u64,
    pub digest: crate::tidy::Digest,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reached {
    pub keys: Vec<String>,
    /// 会话 → 第几轮、那时最近一次写
    pub marks: Vec<(String, (usize, u64))>,
}

/// 整理改了什么。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tidied {
    pub at: u64,
    /// 索引原来、现在大约多少 token
    pub before: usize,
    pub after: usize,
    /// 大约用了多少 token
    pub used: usize,
    pub steps: Vec<Step>,
    /// 还有几个会话没整理
    pub left: usize,
    /// 停在半路的：停在第几批，为什么
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trouble: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    #[default]
    Add,
    Edit,
    Archive,
    /// 内容没变，改成只用于一台
    Only,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    #[default]
    Done,
    /// 等人采用：自动整理不改用户的要求、关于用户的
    Asked,
    Undone,
    /// 整理以后又改过，没撤销
    Moved,
}

/// 整理的一处改动。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub kind: StepKind,
    pub state: StepState,
    pub name: String,
    pub why: String,
    /// 改以前的、改以后的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<Note>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<Note>,
    /// 改成只用于哪台：它叫什么，答的时候写上；没有限定的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 归档的：并进了哪一条
    #[serde(skip_serializing_if = "String::is_empty")]
    pub into: String,
}

/// 撤销做了的、采用等着的：第几条，空着是全部。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Undo {
    pub key: String,
    pub steps: Vec<usize>,
    /// 采用等着的；不是的话是撤销
    pub accept: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub ticket: String,
    pub name: String,
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    pub text: String,
    pub error: bool,
}

// ---------- 会话里的工具 ----------

/// 握手时说的话。Codex 只留约 250 个字符，要紧的都在里面。
pub const INSTRUCTIONS: &str = "Project memory shared by all AI programs. Call memory_index before starting \
    work to see what is known. Call memory_save when the user corrects you or makes a decision.";

/// `tools/list` 的回答。
pub fn tools() -> serde_json::Value {
    use serde_json::json;
    let text = |about: &str| json!({ "type": "string", "description": about });
    let tool = |name: &str, about: &str, fields: serde_json::Value, needs: &[&str], reads: bool| {
        json!({
            "name": name,
            "description": about,
            "inputSchema": {
                "type": "object", "properties": fields, "required": needs, "additionalProperties": false
            },
            "annotations": { "readOnlyHint": reads, "destructiveHint": false, "openWorldHint": false },
        })
    };
    let known = "Name of the note, as listed in the index";
    json!([
        tool(
            "memory_index",
            "List what earlier sessions in this project recorded, one line per note, with the rules for \
             using them. Call it once before starting work.",
            json!({}),
            &[],
            true
        ),
        tool(
            "memory_search",
            "Find notes by words in their name, description or text, archived ones included.",
            json!({ "query": text("Words that must all appear") }),
            &["query"],
            true
        ),
        tool(
            "memory_read",
            "Read one note in full, with its `rev`.",
            json!({ "name": text(known) }),
            &["name"],
            true
        ),
        tool(
            "memory_save",
            "Record something later sessions need: the user corrected you, the user made a decision, or you \
             found a cause the code does not show. Search first and update an existing note on the same \
             subject. One subject per note. No secrets, nothing the code or git history already records.",
            json!({
                "name": text("Short name: a-z, 0-9 and -"),
                "description": text("One line for the index that states the point itself: at most 20 words, or 40 Chinese characters"),
                "type": {
                    "type": "string",
                    "enum": ["feedback", "user", "project", "reference"],
                    "description": "feedback: how the user wants work done. user: about the user. \
                        project: facts and decisions. reference: where to find things",
                },
                "text": text("What the description leaves out, in two or three sentences: the reason, what to do, the commands or paths needed. No dates, no history"),
                "quote": text("The user's own words. Required for feedback and user"),
                "only_here": {
                    "type": "boolean",
                    "description": "True when it holds only on this host: absolute paths, local tools, private addresses",
                },
                "rev": text("Required when changing a note: the `rev` you read"),
            }),
            &["name", "description", "type", "text"],
            false
        ),
        tool(
            "memory_archive",
            "Move a note that no longer applies out of the index. It can still be found by searching.",
            json!({ "name": text(known), "rev": text("The `rev` you read") }),
            &["name", "rev"],
            false
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 别的主机上写的_有路径和地址才说一声() {
        for text in [
            "日志在 /var/log/app",
            "Run `C:\\tools\\a.exe`",
            "接口在 http://192.168.1.9:8080/x",
            "10.5.0.2 上跑着",
            "打开 localhost:3000",
        ] {
            assert!(tied(text), "{text}");
        }
        for text in [
            "用 /btw 问",
            "src/main.rs 里",
            "https://example.com/a/b",
            "8.8.8.8",
            "a/b",
            "",
        ] {
            assert!(!tied(text), "{text}");
        }
        let note = Note {
            text: "日志在 /var/log/app".into(),
            ..Note::default()
        };
        let far = from_far(&note, "台式机", Lang::Zh);
        assert!(far.text.starts_with("> [Kuai] 写于台式机，") && far.text.ends_with(&note.text));
        assert_eq!(without_far(&far.text), note.text);
        assert_eq!(without_far("> 引用"), "> 引用");
        let plain = Note {
            text: "用 pnpm".into(),
            ..Note::default()
        };
        assert_eq!(from_far(&plain, "台式机", Lang::Zh), plain);
    }

    #[test]
    fn 哪台写的_仅此主机_存得下_换一台写不算改了内容() {
        let note = Note {
            name: "a".into(),
            about: "A".into(),
            text: "B".into(),
            host: "m1".into(),
            only: "m1".into(),
            ..Note::default()
        };
        assert_eq!(Note::read("a", &note.write()), note);
        let other = Note {
            host: "m2".into(),
            ..note.clone()
        };
        assert_eq!(other.rev(), note.rev());
        assert_ne!(
            Note {
                only: String::new(),
                ..note.clone()
            }
            .rev(),
            note.rev()
        );
    }

    fn note(name: &str, kind: Kind, at: u64) -> Note {
        Note {
            name: name.into(),
            about: format!("about {name}"),
            kind,
            at,
            text: "body".into(),
            quote: "said".into(),
            ..Note::default()
        }
    }

    #[test]
    fn 写了读回来一样_claude_code_写的也认() {
        let mut one = note("release-first", Kind::Feedback, 1_790_000_000);
        one.about = "发版前: 先在 \"Linux\" 上跑 # 一遍".into();
        one.quote = "- 先跑\n一遍".into();
        one.by = "codex".into();
        one.text = "---\n第二行".into();
        let back = Note::read("release-first.md", &one.write());
        one.quote = "- 先跑 一遍".into();
        assert_eq!(back, one);
        assert_eq!(back.rev(), one.rev());
        let same = Note {
            at: 5,
            by: "you".into(),
            ..one.clone()
        };
        assert_eq!(same.rev(), one.rev(), "谁写的、什么时候不算改过");
        assert_ne!(
            Note {
                text: "x".into(),
                ..one.clone()
            }
            .rev(),
            one.rev()
        );

        let theirs = "---\r\nname: x\r\ndescription: 一句话\r\nmetadata:\r\n  node_type: memory\r\n  type: user\r\n---\r\n\r\n正文\r\n";
        let read = Note::read("My_Note.md", theirs);
        assert_eq!(
            (&*read.name, &*read.title, read.kind),
            ("my-note", "My_Note", Kind::User)
        );
        assert_eq!((&*read.about, &*read.text), ("一句话", "正文"));
        assert_eq!(Note::read("a.md", "# 只有正文").text, "# 只有正文");
    }

    #[test]
    fn 名字() {
        assert_eq!(name_of("Kuai 3.6_plan.md"), "kuai-3-6-plan");
        assert_eq!(name_of("中文"), "");
        for bad in ["memory", "archive", "con", "", "A", "a_b"] {
            assert!(!is_name(bad), "{bad}");
        }
    }

    #[test]
    fn 不该记的() {
        let good = note("a", Kind::Feedback, 1);
        assert_eq!(good.wrong(), None);
        assert_eq!(
            Note {
                quote: String::new(),
                ..good.clone()
            }
            .wrong(),
            Some(Wrong::Quote)
        );
        assert_eq!(
            Note {
                kind: Kind::Project,
                quote: String::new(),
                ..good.clone()
            }
            .wrong(),
            None
        );
        assert_eq!(
            Note {
                about: "长".repeat(121),
                ..good.clone()
            }
            .wrong(),
            Some(Wrong::Long)
        );
        let secret = |text: &str| secret_line(text);
        for bad in [
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "用 ghp_abcdefghijklmnopqrstuvwxyz0123456789 登录",
            "password=Tr0ub4dor3xyz",
            "令牌 eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJlLW9mLXRoZS10b2tlbg",
            "\"api_key\": \"a1b2c3d4e5f6g7\"",
        ] {
            assert_eq!(secret(&format!("第一行\n{bad}")), Some(2), "{bad}");
        }
        for plain in [
            "password 存在凭据管理器里",
            "token: 从 ${GITHUB_TOKEN} 读",
            "password=<你的密码>",
            "提交 1a7a18bf 改了 secret 的存法",
            "sk-learn 0.1",
            "max_token: 8000",
        ] {
            assert_eq!(secret(plain), None, "{plain}");
        }
        assert_eq!(masked("a\npassword=Tr0ub4dor3xyz\nb"), "a\n[已隐去]\nb");
    }

    #[test]
    fn 索引_先置顶的_再要求_新的在前_放满为止() {
        let notes = [
            note("old-project", Kind::Project, 1),
            note("new-project", Kind::Project, 9),
            note("ask", Kind::Feedback, 2),
            note("link", Kind::Reference, 99),
            note("me", Kind::User, 3),
        ];
        let names = |list: &[usize]| {
            list.iter()
                .map(|at| notes[*at].name.clone())
                .collect::<Vec<_>>()
        };
        let (picked, left) = pick(&notes, &BTreeSet::from(["link".to_string()]));
        assert_eq!(
            names(&picked),
            ["link", "ask", "me", "new-project", "old-project"]
        );
        assert!(left.is_empty());
        let many: Vec<Note> = (0..600)
            .map(|at| note(&format!("n{at}"), Kind::Project, at))
            .collect();
        let (picked, left) = pick(&many, &BTreeSet::new());
        assert_eq!(picked.len() + left.len(), 600);
        assert!(many[picked[0]].at == 599 && !left.is_empty());
        assert_eq!(index_line(&notes[2]), "- ask — about ask");
        assert!(briefing("", Lang::En).ends_with("(none yet)\n"));
    }

    fn about(name: &str, kind: Kind, at: u64) -> Note {
        Note {
            about: "每次改界面以前先出可以点的原型，给用户看过、选定了再写代码，不要直接动手改"
                .into(),
            ..note(name, kind, at)
        }
    }

    /// 要求多的项目，「项目」一类以前一条也进不了索引，会话里的 AI 不知道有它们。
    #[test]
    fn 索引写不下的_说明截短_每条都列() {
        let asks = (0..70).map(|at| about(&format!("ask-{at}"), Kind::Feedback, at));
        let facts = (0..20).map(|at| about(&format!("fact-{at}"), Kind::Project, at));
        let mut notes: Vec<Note> = asks.chain(facts).collect();
        notes.push(Note {
            about: "短的不截".into(),
            ..note("brief", Kind::Project, 1)
        });
        let laid = lay(&notes, &BTreeSet::from(["fact-3".to_string()]));
        assert_eq!(notes[laid.full[0]].name, "fact-3", "置顶的在最前");
        assert!(laid.full.len() == 91 && laid.named.is_empty() && laid.left.is_empty());
        for (reader, end) in [(Reader::Tools, ""), (Reader::Files, ".md")] {
            let text = index(&notes, &laid, reader, Lang::Zh);
            assert!(tokens(&text) <= INDEX_MOST && tokens(&text) > INDEX_MOST * 3 / 4);
            let cut = format!("- fact-19{end} — 每次改界面以前先出可以点的原型，给用户看过…");
            assert!(text.lines().any(|line| line == cut), "断在句读上\n{text}");
            let brief = format!("- brief{end} — 短的不截");
            assert!(text.lines().any(|line| line == brief), "{text}");
            // 每一行都认得出是谁写的
            let said = text.lines().filter(|line| is_said(line)).count();
            assert_eq!(said, usize::from(reader == Reader::Files));
            if reader == Reader::Files {
                assert_eq!(text.lines().filter(|line| is_row(line)).count(), 91);
            }
        }

        // 全都写得下的一个字不少
        let few = lay(&notes[..5], &BTreeSet::new());
        let text = index(&notes[..5], &few, Reader::Tools, Lang::En);
        assert!(few.full.len() == 5 && !text.contains('…'));
        assert!(is_row("- [Tag](tag.md) — Tag first") && !is_row("- Tag before building"));
    }

    #[test]
    fn 截短了还写不下的_只列名称_再多的才不列() {
        let many = |count: u64| -> Vec<Note> {
            let one = |at: u64| about(&format!("some-name-{at}"), Kind::Project, at);
            (0..count).map(one).collect()
        };
        let notes = many(200);
        let laid = lay(&notes, &BTreeSet::new());
        assert!(laid.full.len() > 60 && laid.named.len() > 40 && laid.left.is_empty());
        for (reader, lang, read) in [
            (Reader::Tools, Lang::Zh, "memory_read"),
            (Reader::Files, Lang::Zh, "<名称>.md"),
            (Reader::Tools, Lang::En, "memory_read"),
            (Reader::Files, Lang::En, "<name>.md"),
        ] {
            let text = index(&notes, &laid, reader, lang);
            assert!(tokens(&text) <= INDEX_MOST, "{}", tokens(&text));
            assert!(
                text.contains("some-name-0") && text.contains(read),
                "{text}"
            );
            // Claude Code 没有那几个工具
            assert_eq!(text.contains("memory_"), reader == Reader::Tools, "{text}");
            let said = text.lines().filter(|line| is_said(line)).count();
            assert_eq!(said, if reader == Reader::Files { 2 } else { 1 });
        }

        // 名称也列不下的：说还有几条，写着说明的不被名称挤没
        let notes = many(900);
        let laid = lay(&notes, &BTreeSet::new());
        assert!(laid.full.len() > 60 && laid.named.len() > 60 && laid.left.len() > 500);
        for (reader, how) in [
            (Reader::Tools, "memory_search"),
            (Reader::Files, "Search this"),
        ] {
            let text = index(&notes, &laid, reader, Lang::En);
            assert!(tokens(&text) <= INDEX_MOST && text.contains(how));
            let last = format!("More notes not listed: {}.", laid.left.len());
            assert!(text.lines().last().unwrap().starts_with(&last));
        }
        assert_eq!(index(&[], &Laid::default(), Reader::Files, Lang::En), "");
    }

    #[test]
    fn 正文里写着换算以前的名称_换成现在的() {
        let known = |name: &str| ["v3-1-0-batch", "some-note", "fine"].contains(&name);
        let text = "见 [[v3.1.0-batch]]、[[some_note]]、[[fine]]、[[gone.one]]。\n\
                    ```toml\n[[a.b]]\n```\n[[ -f x ]] [[";
        let made = relinked(text, known).unwrap();
        assert!(made.starts_with("见 [[v3-1-0-batch]]、[[some-note]]、[[fine]]、[[gone.one]]。"));
        assert!(made.ends_with("[[a.b]]\n```\n[[ -f x ]] [["));
        assert_eq!(relinked(&made, known), None);
    }

    #[test]
    fn 新写的不能太长_原来就长的不管() {
        let long = |size: usize| Note {
            text: "a".repeat(size),
            ..note("a", Kind::Project, 1)
        };
        assert!(!long(TEXT_MOST).overlong(None) && long(TEXT_MOST + 1).overlong(None));
        assert!(long(TEXT_MOST + 1).overlong(Some(&long(TEXT_MOST))));
        let old = long(TEXT_MOST * 3);
        assert!(!long(TEXT_MOST * 3 + 1).overlong(Some(&old)));
        // 收进来的、别的主机同步来的照存
        assert_eq!(old.wrong(), None);
        assert_eq!(long(TEXT_KEPT + 1).wrong(), Some(Wrong::Long));
    }

    #[test]
    fn 搜索_几个词都要有_名称里的在前() {
        let mut a = note("release", Kind::Project, 1);
        a.text = "Linux 上先跑".into();
        let b = note("linux-vm", Kind::Project, 2);
        let all = [a, b];
        let found = |query: &str| {
            search(&all, query)
                .iter()
                .map(|note| note.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(found("linux"), ["linux-vm", "release"]);
        assert_eq!(found("LINUX release"), ["release"]);
        assert!(found("mac").is_empty());
        let many: Vec<Note> = (0..50)
            .map(|at| note(&format!("n{at}"), Kind::Project, at))
            .collect();
        assert_eq!(search(&many, "about").len(), 50, "截多少由用的人定");
    }
}
