//! 程序往终端报自己在做什么（OSC 7501，Program Status Protocol 0.4 版，
//! <https://www.superlogical.com/rex/docs/build/program-status>）：在干活、等人、做完了、出错了。Antigravity
//! CLI、Claude Code、pi 这些会报，报之前先问终端认不认（[`ANSWER`]）。
//!
//! 一个终端里一份 [`Records`]：没写编号的是程序自己的，写了的是它下面的一件件活，`/` 分上下级。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 问终端认不认（`OSC 7501 ; ?`）时答的。
pub const ANSWER: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";
/// 一条最长这么多字节（从 `ESC ]` 到结束符）；超过的整条不要
pub const LONGEST: usize = 4096;
/// 最多记这么多条，再多的去掉最久没报的
const MOST: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// 闲着，等下一句
    Idle,
    Working,
    /// 做完了，还没人看
    Done,
    /// 等人处理，见 [`Kind`]
    Blocked,
    /// 出错停下了
    Error,
}

/// 等人做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 准不准做一件事
    Permission,
    /// 回答问题
    Question,
    /// 登录、输入密码
    Auth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// 给人看的一行：在做什么、为什么停下
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub msg: String,
}

impl Record {
    /// 在等人做什么；没在等的是空的。
    pub fn needs(&self) -> &'static str {
        match (self.state, self.kind) {
            (State::Blocked, Some(Kind::Question)) => tr("等待回答"),
            (State::Blocked, Some(Kind::Auth)) => tr("等待登录"),
            (State::Blocked, _) => tr("等待确认"),
            _ => "",
        }
    }
}

/// 一条 OSC 7501 说的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// 问认不认，答 [`ANSWER`]
    Ask,
    /// 去掉这一条和它下面的；空的是全去掉
    Clear(String),
    Set(Record),
}

/// `7501;` 后面的（不含结束符）。不合规矩的整条不要。
pub fn parse(body: &str) -> Option<Report> {
    if body.trim() == "?" {
        return Some(Report::Ask);
    }
    let (mut state, mut id, mut kind, mut msg) = ("", "", "", "");
    for pair in body.split(':') {
        // 不是「键=值」的跳过，别的照认
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let plain = |c: u8| c.is_ascii_alphanumeric() || b"_.,+/=-".contains(&c);
        if key.is_empty()
            || !key.bytes().all(|c| c.is_ascii_lowercase())
            || !value.bytes().all(plain)
        {
            continue;
        }
        let most = match key {
            "msg" => 2732,
            "title" => 256,
            "app" => 32,
            "id" => 128,
            _ => LONGEST,
        };
        if key.len() > 16 || value.len() > most {
            return None;
        }
        match key {
            "state" => state = value,
            "id" => id = value,
            "kind" => kind = value,
            "msg" => msg = value,
            // 名字给人看的，这里用不着，不合规矩的照样整条不要
            "title" => {
                line(value, 192)?;
            }
            _ => {}
        }
    }
    if !id.is_empty() && !id_ok(id) {
        return None;
    }
    let state = match state {
        "clear" => return Some(Report::Clear(id.to_string())),
        "idle" => State::Idle,
        "working" => State::Working,
        "done" => State::Done,
        "blocked" => State::Blocked,
        "error" => State::Error,
        _ => return None,
    };
    Some(Report::Set(Record {
        id: id.to_string(),
        state,
        kind: match (state, kind) {
            (State::Blocked, "permission") => Some(Kind::Permission),
            (State::Blocked, "question") => Some(Kind::Question),
            (State::Blocked, "auth") => Some(Kind::Auth),
            _ => None,
        },
        msg: line(msg, 2048)?,
    }))
}

/// 编号：`/` 隔开的几段，最多 8 段，一段 1～32 个字。
fn id_ok(id: &str) -> bool {
    let plain = |c: u8| c.is_ascii_alphanumeric() || b"_.+-".contains(&c);
    id.split('/').count() <= 8
        && id
            .split('/')
            .all(|part| (1..=32).contains(&part.len()) && part.bytes().all(plain))
}

/// Base64 里的一行字。解不开、有控制字符、太长的是 None；看不见的格式字符（换书写方向的那些）去掉。
fn line(value: &str, most: usize) -> Option<String> {
    let bytes = crate::b64::decode(value).filter(|bytes| bytes.len() <= most)?;
    let text = String::from_utf8(bytes).ok()?;
    let whole = !text.chars().any(char::is_control);
    whole.then(|| crate::printable::line(&text).trim().to_string())
}

/// 一个终端里报着的，先报的在前。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Records(Vec<Record>);

impl Records {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 换掉同一个编号原来的。
    pub fn set(&mut self, record: Record) {
        self.0.retain(|one| one.id != record.id);
        self.0.push(record);
        if self.0.len() > MOST {
            self.0.remove(0);
        }
    }

    /// 见 [`Report::Clear`]。
    pub fn clear(&mut self, id: &str) {
        let under = |one: &str| {
            one.strip_prefix(id)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        self.0
            .retain(|one| !id.is_empty() && one.id != id && !under(&one.id));
    }

    /// 程序退出了、shell 又等着输入了：在干活、等人、闲着的不作数，做完的、出错的留着。
    pub fn left(&mut self) {
        self.0
            .retain(|one| matches!(one.state, State::Done | State::Error));
    }

    /// 整个终端照哪一条：先是等人的，再是在干活的、出错的、做完的、闲着的；一样的取最近报的。
    pub fn top(&self) -> Option<&Record> {
        let rank = |one: &Record| match one.state {
            State::Blocked => 4,
            State::Working => 3,
            State::Error => 2,
            State::Done => 1,
            State::Idle => 0,
        };
        self.0.iter().max_by_key(|one| rank(one))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(body: &str) -> Record {
        match parse(body) {
            Some(Report::Set(record)) => record,
            other => panic!("{body}：{other:?}"),
        }
    }

    fn msg(text: &str) -> String {
        crate::b64::encode(text.as_bytes())
    }

    #[test]
    fn 协议里的例子() {
        assert_eq!(parse("?"), Some(Report::Ask));
        let one = set("state=working:app=brew:msg=SW5zdGFsbGluZyB1cGRhdGVz");
        assert_eq!(
            (one.state, one.msg.as_str()),
            (State::Working, "Installing updates")
        );
        let one = set(
            "state=blocked:kind=auth:app=brew:msg=UGFzc3dvcmQgcmVxdWlyZWQgdG8gaW5zdGFsbCB1cGRhdGVz",
        );
        assert_eq!((one.state, one.kind), (State::Blocked, Some(Kind::Auth)));
        let one =
            set("state=working:id=us-east:title=VVMgRWFzdA==:progress=40:msg=UHVzaGluZyBpbWFnZQ==");
        assert_eq!(
            (one.id.as_str(), one.msg.as_str()),
            ("us-east", "Pushing image")
        );
        assert_eq!(
            parse("state=clear:id=us-east"),
            Some(Report::Clear("us-east".into()))
        );
        assert_eq!(parse("state=clear"), Some(Report::Clear(String::new())));
        // 不补 `=`、两边有空格、后写的算数、不认识的键
        let one = set(" state = done : msg=SGk : state=error : later=x ");
        assert_eq!((one.state, one.msg.as_str()), (State::Error, "Hi"));
    }

    #[test]
    fn 不合规矩的() {
        for bad in [
            "",
            "inherit",
            "?:states=idle",
            "state=busy",
            "msg=SGk=",
            "state=done:id=a//b",
            "state=done:id=1/2/3/4/5/6/7/8/9",
            "state=clear:id=/",
            "state=done:msg=S",
            &format!("state=done:msg={}", msg("一行\n两行")),
            &format!("state=done:title={}", msg("\u{1b}[2J")),
            &format!("state=done:id={}", "a".repeat(33)),
            &format!("state=done:msg={}", "A".repeat(2736)),
            &format!("state=done:{}=1", "k".repeat(17)),
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        // 只去掉那一项的：不成对的、值里有别的字的、认不得的 kind、不是等人时写的 kind
        let one = set("state=blocked:what:kind=other:app=a b");
        assert_eq!((one.state, one.kind), (State::Blocked, None));
        assert_eq!(set("state=working:kind=auth").kind, None);
        // 换书写方向的字去掉
        assert_eq!(
            set(&format!("state=done:msg={}", msg("a\u{202e}b"))).msg,
            "ab"
        );
    }

    #[test]
    fn 几条一起时照哪一条() {
        let mut all = Records::default();
        assert_eq!(all.top(), None);
        let state = |all: &Records| all.top().map(|one| (one.id.clone(), one.state));
        let steps = [
            ("state=working", Some(("", State::Working))),
            ("state=working:id=a", Some(("a", State::Working))),
            ("state=blocked:id=a/x", Some(("a/x", State::Blocked))),
            ("state=done:id=b", Some(("a/x", State::Blocked))),
            ("state=clear:id=a", Some(("", State::Working))),
            ("state=idle", Some(("b", State::Done))),
            ("state=clear", None),
        ];
        for (body, want) in steps {
            match parse(body).unwrap() {
                Report::Set(record) => all.set(record),
                Report::Clear(id) => all.clear(&id),
                Report::Ask => unreachable!(),
            }
            let want = want.map(|(id, state)| (id.to_string(), state));
            assert_eq!(state(&all), want, "{body}");
        }
        // `ab` 不在 `a` 下面
        all.set(set("state=done:id=ab"));
        all.clear("a");
        assert_eq!(state(&all), Some(("ab".into(), State::Done)));

        // 程序退出以后只留做完的、出错的
        all.set(set("state=blocked"));
        all.left();
        assert_eq!(state(&all), Some(("ab".into(), State::Done)));

        for index in 0..100 {
            all.set(set(&format!("state=working:id=w{index}")));
        }
        assert_eq!(all.0.len(), MOST);
        assert_eq!(all.0[0].id, "w36");
    }
}
