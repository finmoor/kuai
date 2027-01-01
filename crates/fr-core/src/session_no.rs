//! 会话号：`<主机编号>-<会话编号>`，比如 `dev2-t001`。几台主机的会话放在一起也分得清。
//!
//! - 主机编号（[`crate::store::Store::codes`]）存在主机上，人可以改；没设过的由它的 kuaid 随机挑四个字母。
//!   改了以后以前的留作别名：对话里写过的旧会话号仍找得到。别的主机连上它时记进自己的名单
//!   （[`crate::store::Server::codes`]）。
//! - 会话编号是 kuaid 分的 `t1`、`t281`（[`crate::protocol::TermInfo::term`]），重启接着编、不重复用。写进会话号
//!   时不足三位补零，`t1`、`t001` 都认。

use crate::i18n::tr;

/// 编号最短、最长几个字
pub const MIN: usize = 2;
pub const MAX: usize = 12;
/// 以前的编号最多留几个
pub const KEPT: usize = 8;
/// 随机的几个字母：没有元音，免得拼出词；没有容易看混的 `l`
const LETTERS: &[u8] = b"bcdfghjkmnpqrstvwxz";

/// 会话的编号照会话号里的写法：`t1` 是 `t001`。不是 `t` 加数字的原样。
pub fn padded(term: &str) -> String {
    match number(term) {
        Some(number) => format!("t{number:03}"),
        None => term.to_string(),
    }
}

/// 会话号；主机没有编号（旧版的 kuaid）是 None。
pub fn full(codes: &[String], term: &str) -> Option<String> {
    let code = codes.first().filter(|code| !code.is_empty())?;
    number(term)?;
    Some(format!("{code}-{}", padded(term)))
}

/// 拆开会话号：主机编号、会话编号（`t1` 这样没补零的）。不分大小写；不是会话号的是 None。
pub fn split(text: &str) -> Option<(String, String)> {
    let text = text.trim().to_ascii_lowercase();
    let (code, term) = text.rsplit_once('-')?;
    checked(code).ok()?;
    Some((code.to_string(), plain(term)?))
}

/// 会话编号去掉补的零：`t001` 是 `t1`。不是 `t` 加数字的是 None。
pub fn plain(term: &str) -> Option<String> {
    number(term.trim().to_ascii_lowercase().as_str()).map(|number| format!("t{number}"))
}

fn number(term: &str) -> Option<u64> {
    let digits = term.strip_prefix('t')?;
    let all = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    all.then(|| digits.parse().ok()).flatten()
}

/// 人填的主机编号规整过：去掉首尾空白、换成小写。不能用的是 Err，说为什么。
pub fn checked(code: &str) -> Result<String, &'static str> {
    let code = code.trim().to_ascii_lowercase();
    let mut bytes = code.bytes();
    let first = bytes.next().is_some_and(|b| b.is_ascii_lowercase());
    if !first || !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
        return Err(tr("以字母开头，只能包含字母和数字"));
    }
    if !(MIN..=MAX).contains(&code.len()) {
        return Err(tr("长度须为 2 到 12 位"));
    }
    if number(&code).is_some() {
        return Err(tr("不能与会话编号的格式相同"));
    }
    Ok(code)
}

/// 一台主机说的自己的主机编号（现用的在前，后面是别名）里收得下的：不合规矩的不要，最多留 [`KEPT`] 个别名。
pub fn kept(codes: &[String]) -> Vec<String> {
    let codes = codes.iter().filter_map(|code| checked(code).ok());
    codes.take(KEPT + 1).collect()
}

/// 随机的四位字母，不和 `taken` 里的重复。
pub fn random(taken: impl Fn(&str) -> bool) -> String {
    loop {
        let seed = crate::store::new_machine_id();
        let code: String = (seed.as_bytes().chunks(4).take(4))
            .filter_map(|hex| u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok())
            .map(|n| LETTERS[n as usize % LETTERS.len()] as char)
            .collect();
        if !taken(&code) {
            return code;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 会话号_补零_拆开两种写法都认() {
        let codes = ["dev2".to_string(), "old".to_string()];
        assert_eq!(full(&codes, "t1").as_deref(), Some("dev2-t001"));
        assert_eq!(full(&codes, "t1234").as_deref(), Some("dev2-t1234"));
        assert_eq!(full(&[], "t1"), None);
        assert_eq!(full(&codes, "view-1"), None);
        let split = |text| split(text).map(|(code, term)| format!("{code}/{term}"));
        assert_eq!(split("dev2-t001").as_deref(), Some("dev2/t1"));
        assert_eq!(split(" DEV2-T281 ").as_deref(), Some("dev2/t281"));
        for wrong in ["t281", "dev2-", "dev2-281", "a b-t1", "-t1", "dev2-t"] {
            assert_eq!(split(wrong), None, "{wrong}");
        }
        assert_eq!(plain("t001").as_deref(), Some("t1"));
        assert_eq!(plain("mochi"), None);
    }

    #[test]
    fn 主机编号_规整_不能用的说原因() {
        assert_eq!(checked(" DEV2 ").as_deref(), Ok("dev2"));
        assert_eq!(checked("desk").as_deref(), Ok("desk"));
        for wrong in ["", "a", "1abc", "a-b", "工作站", "t14", "abcdefghijklm"] {
            assert!(checked(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn 随机的四位字母_不和已有的重复() {
        let first = random(|_| false);
        assert_eq!(checked(&first).as_deref(), Ok(first.as_str()));
        assert_eq!(first.len(), 4);
        let mut asked = 0;
        let next = std::cell::RefCell::new(&mut asked);
        random(|_| {
            **next.borrow_mut() += 1;
            **next.borrow() < 3
        });
        assert_eq!(asked, 3);
    }
}
