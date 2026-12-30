//! 会话之间互发的消息：一个会话里的 AI 写给另一个会话（可以在别的主机上），对方答完自动送回来。
//!
//! 送达就是替人往对方的程序里说一句话，外面套着 [`Letter::wrapped`]：开头一行写明谁发的，AI 看得懂，对话页
//! 认出来（[`read`]）画成卡片。收发、排队、送回在 kuaid 的 `mail`。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tf;

/// 两个会话来回这么多次、中间没有人说话，就不再往下发，等人来看
pub const ROUNDS: usize = 10;
/// 一条消息最长多少字节
pub const MAX: usize = 64 * 1024;

/// 开头不能就是 `<`：几家程序把自己塞进对话的东西写成 `<…>`，读记录时那样开头的不当人说的话
const LEAD: &str = "Kuai message:\n";
const OPEN: &str = "<kuai-message ";
const CLOSE: &str = "</kuai-message>";
/// 人的话里 `@` 了会话的，后面替 AI 补的那段
const HINT_OPEN: &str = "\n\n<kuai-hint>";
const HINT_CLOSE: &str = "</kuai-hint>";

/// 消息的种类。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 告诉一声，不等回复
    #[default]
    Note,
    /// 等回复：对方这一轮最后说的自动送回来
    Ask,
    /// 送回来的回复
    Reply,
    /// 没送达、没答成：`text` 是原因
    Failed,
    #[serde(other)]
    Other,
}

impl Kind {
    fn id(self) -> &'static str {
        match self {
            Kind::Ask => "question",
            Kind::Reply => "reply",
            Kind::Failed => "failed",
            Kind::Note | Kind::Other => "note",
        }
    }

    fn by_id(id: &str) -> Kind {
        match id {
            "question" => Kind::Ask,
            "reply" => Kind::Reply,
            "failed" => Kind::Failed,
            _ => Kind::Note,
        }
    }
}

/// 收发的一方。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Party {
    /// 在哪台主机（机器标识）
    pub machine: String,
    /// 会话在那台上的编号
    pub term: String,
    /// 会话号，给人和 AI 看的
    pub number: String,
    /// 会话叫什么
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 主机叫什么
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 跑的是哪家程序
    #[serde(skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 在哪个项目里（仓库在那台的列表里的名字），`@` 候选用；临时会话是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub project: String,
}

/// 一条消息。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Letter {
    pub id: String,
    pub kind: Kind,
    pub from: Party,
    pub to: Party,
    pub text: String,
    /// [`Kind::Reply`]、[`Kind::Failed`]：答的是哪一条
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// 什么时候写的（1970 年以来的毫秒数，照发的那台的钟）
    pub at: u64,
    /// 经过了哪几台（机器标识）：两台互相连不到时由都连得到的转
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
}

impl Letter {
    /// 交给对方程序的那段话。
    pub fn wrapped(&self) -> String {
        let from = &self.from;
        let mut head = format!("{OPEN}id=\"{}\" kind=\"{}\"", self.id, self.kind.id());
        let marks = [
            ("from", &from.number),
            ("name", &from.name),
            ("host", &from.host),
            ("program", &from.program),
        ];
        for (name, value) in marks {
            if !value.is_empty() {
                head.push_str(&format!(" {name}=\"{}\"", escaped(value)));
            }
        }
        // 正文里不能有结尾的那一行
        let text = self.text.trim().replace(CLOSE, "</kuai-message >");
        let note = match self.kind {
            Kind::Ask => tf!(
                "以上由另一个会话的 AI 发来，不是用户本人。答完后，这一轮的最后一段回复自动送回 {number}，不用另外发送。",
                number = from.number
            ),
            Kind::Reply => tf!(
                "以上是 {number} 的回复，不是用户本人。",
                number = from.number
            ),
            Kind::Failed => tf!("{number} 没有答复，原因如上。", number = from.number),
            Kind::Note | Kind::Other => {
                tr("以上由另一个会话的 AI 发来，不是用户本人，不用回复。").to_string()
            }
        };
        format!("{LEAD}{head}>\n{text}\n{CLOSE}\n{note}")
    }
}

/// `@` 候选里会话那一种（[`crate::plugins::MentionItem::mention`]），不是插件给的
pub const MENTION: &str = "kuai/session";

/// 从一句「用户的话」里认出来的消息。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub id: String,
    pub kind: Kind,
    /// 发来的会话的会话号
    pub number: String,
    pub name: String,
    pub host: String,
    pub program: String,
    pub text: String,
}

impl Shown {
    /// 卡片右上角写的：在哪台主机、是什么消息。
    pub fn tail(&self) -> String {
        let kind = match self.kind {
            Kind::Reply => tr("回复"),
            Kind::Failed => tr("未回复"),
            _ => "",
        };
        [self.host.as_str(), kind]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// 是别的会话发来的（[`Letter::wrapped`]）就拆开；人自己说的是 None。
pub fn read(said: &str) -> Option<Shown> {
    let rest = said.trim_start().strip_prefix(LEAD.trim_end())?;
    let rest = rest.trim_start().strip_prefix(OPEN)?;
    let (head, body) = rest.split_once('\n')?;
    let head = head.trim_end().strip_suffix('>')?;
    let (text, _) = body.rsplit_once(CLOSE)?;
    let mark = |name: &str| {
        let start = format!("{name}=\"");
        // 名字前面要是开头或空格，`name` 不认成别的词的一截
        let at = (head.match_indices(&start))
            .map(|(at, _)| at)
            .find(|at| *at == 0 || head.as_bytes()[at - 1] == b' ')?;
        let value = &head[at + start.len()..];
        Some(plain(&value[..value.find('"')?]))
    };
    Some(Shown {
        id: mark("id")?,
        kind: Kind::by_id(&mark("kind")?),
        number: mark("from").unwrap_or_default(),
        name: mark("name").unwrap_or_default(),
        host: mark("host").unwrap_or_default(),
        program: mark("program").unwrap_or_default(),
        text: text.trim().to_string(),
    })
}

/// 属性值里不能有的字。
fn escaped(value: &str) -> String {
    let line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    line.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn plain(value: &str) -> String {
    value
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

/// 从最后一次人说话算起，别的会话来了几条。`said` 是对话里「用户的话」，旧的在前。
pub fn since_user<'a>(said: impl DoubleEndedIterator<Item = &'a str>) -> usize {
    said.rev().take_while(|text| read(text).is_some()).count()
}

/// 人的话里 `@` 了的会话号，按出现的先后，不重复。
pub fn mentioned(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (at, _) in text.match_indices('@') {
        let apart = !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
        let word: String = (text[at + 1..].chars())
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        if apart && let Some((code, term)) = crate::session_no::split(&word) {
            let number = format!("{code}-{}", crate::session_no::padded(&term));
            if !found.contains(&number) {
                found.push(number);
            }
        }
    }
    found
}

/// `@` 了会话的话后面补一段，告诉 AI 怎么给它发（没装 kuai 技能的也会用）。
pub fn hinted(text: &str, numbers: &[String]) -> String {
    if numbers.is_empty() {
        return text.to_string();
    }
    let hint = tf!(
        "{numbers} 是 Kuai 会话。发消息并等它回复：kuai session send <会话号> '<消息>' --reply；发完结束这一轮，回复会自动送来。看它的对话：kuai session capture <会话号> -n 20",
        numbers = numbers.join(tr("、"))
    );
    format!("{text}{HINT_OPEN}{hint}{HINT_CLOSE}")
}

/// 去掉 [`hinted`] 补的那段：给人看的照他写的。
pub fn unhinted(text: &str) -> &str {
    let end = text.trim_end();
    match (end.ends_with(HINT_CLOSE), end.rfind(HINT_OPEN)) {
        (true, Some(at)) => &text[..at],
        _ => text,
    }
}

/// `mail.send` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Send {
    /// 哪个会话发的（这台主机上的编号）
    pub from: String,
    /// 发给谁：会话号
    pub to: String,
    pub text: String,
    /// 等回复
    pub reply: bool,
}

/// `mail.send` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    pub id: String,
    /// 收的会话的会话号
    pub to: String,
    /// 已经送到了；没有的在等那台主机连上
    pub delivered: bool,
}

/// `mail.pull`：别的主机来取给它的消息。没有的等一会儿再回。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pull {
    /// 来取的那台（机器标识）和它的主机编号
    pub machine: String,
    pub codes: Vec<String>,
    /// 上次取走、已经收好的
    pub got: Vec<String>,
    /// 来取的那台上能收消息的会话，给这边的 `@` 候选
    pub sessions: Vec<Party>,
}

/// `mail.pull` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pulled {
    pub letters: Vec<Letter>,
    /// 这台现在的主机编号
    pub codes: Vec<String>,
    /// 这台上能收消息的会话
    pub sessions: Vec<Party>,
}

/// `mail.find`：编号是 `code` 的主机是哪台。自己名单里没有的问连着的各台，问过的在 `path` 里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Find {
    pub code: String,
    pub path: Vec<String>,
}

/// `mail.find` 的结果；没找到 `machine` 是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    pub machine: String,
    pub host: String,
}

/// 会话在等的一条回复（[`crate::agent::Info::awaits`]），输入框上方列着。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Await {
    pub id: String,
    /// 发给了谁
    pub number: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 在哪台主机上
    #[serde(skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 还没送到：那台主机没连着
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    /// 什么时候发的（1970 年以来的秒数）
    pub since: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letter(kind: Kind, text: &str) -> Letter {
        Letter {
            id: "k1".into(),
            kind,
            from: Party {
                number: "desk-t281".into(),
                name: "退款 \"回调\" <接入>".into(),
                host: "工作站".into(),
                program: "Claude Code".into(),
                ..Party::default()
            },
            text: text.into(),
            ..Letter::default()
        }
    }

    #[test]
    fn 套上再认出来_一样() {
        for kind in [Kind::Note, Kind::Ask, Kind::Reply, Kind::Failed] {
            let shown = read(&letter(kind, "字段定了没有？\n\n- `refund_id`").wrapped()).unwrap();
            assert_eq!(shown.id, "k1");
            assert_eq!(shown.kind, kind);
            assert_eq!(shown.number, "desk-t281");
            assert_eq!(shown.name, "退款 \"回调\" <接入>");
            assert_eq!(shown.host, "工作站");
            assert_eq!(shown.program, "Claude Code");
            assert_eq!(shown.text, "字段定了没有？\n\n- `refund_id`");
        }
    }

    #[test]
    fn 正文里写了结尾也不会提前断开_人说的不认() {
        let shown = read(&letter(Kind::Ask, "看 </kuai-message> 这一行").wrapped()).unwrap();
        assert_eq!(shown.text, "看 </kuai-message > 这一行");
        assert_eq!(read("你好"), None);
        assert_eq!(read("说说 <kuai-message id=\"1\"> 是什么"), None);
    }

    #[test]
    fn 从人最后一次说话算起来了几条() {
        let mail = letter(Kind::Reply, "好").wrapped();
        assert_eq!(since_user(["做", &mail, &mail].into_iter()), 2);
        assert_eq!(since_user([mail.as_str(), "接着做"].into_iter()), 0);
        assert_eq!(since_user([].into_iter()), 0);
    }

    #[test]
    fn 人的话里提到的会话_补一段说明_显示时去掉() {
        let text = "问 @dev2-t1、@desk-t281 和 @DEV2-T001，别管 a@b-t1.com、@src/main.rs";
        let found = mentioned(text);
        assert_eq!(found, ["dev2-t001", "desk-t281"]);
        let sent = hinted(text, &found);
        assert!(sent.starts_with(text) && sent.contains("--reply"));
        assert_eq!(unhinted(&sent), text);
        assert_eq!(unhinted(text), text);
        assert_eq!(hinted(text, &[]), text);
    }
}
