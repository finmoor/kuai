//! 「管理此主机 → 会话互联」：这台主机的编号，和名单里各台的编号（见 [`fr_core::session_no`]）。会话号点了打开哪个会话
//! 也在这里找。

use fr_core::i18n::tr;
use fr_core::session_no;
use fr_core::store::Store;
use fr_core::tf;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct InterlinkPage {
    /// 这台的编号；旧版主机没有是空的，这一页不列
    pub code: String,
    /// 编号下面的说明：`会话号的前一段，如 dev2-t001`
    pub note: String,
    pub hosts: Vec<InterlinkHost>,
}

/// 名单里的一台。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct InterlinkHost {
    pub id: String,
    pub name: String,
    /// 没连过、版本旧的是空的，写 `note`
    pub code: String,
    pub note: String,
}

/// 名单是 `store` 的那台主机上的这一页。
pub fn page(store: &Store) -> InterlinkPage {
    let code = store.codes.first().cloned().unwrap_or_default();
    InterlinkPage {
        note: note(&code),
        hosts: (store.servers.iter())
            .filter(|server| !server.disabled)
            .map(|server| {
                let code = server.codes.first().cloned().unwrap_or_default();
                let note = match (code.is_empty(), &server.machine) {
                    (false, _) => "",
                    (true, None) => tr("尚未连接过"),
                    (true, Some(_)) => tr("连接后显示。旧版本需要升级"),
                };
                InterlinkHost {
                    id: server.id.clone(),
                    name: server.name.clone(),
                    note: note.to_string(),
                    code,
                }
            })
            .collect(),
        code,
    }
}

fn note(code: &str) -> String {
    let number = session_no::full(&[code.to_string()], "t1").unwrap_or_default();
    tf!("会话号的前一段，如 {number}", number = number)
}

/// 改编号时输入框下面写的：能不能用（`ok`）、写什么。留空是随机换一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CodeCheck {
    pub ok: bool,
    pub note: String,
}

pub fn check(store: &Store, typed: &str) -> CodeCheck {
    if typed.trim().is_empty() {
        return CodeCheck {
            ok: true,
            note: tr("留空时随机生成四位字母").to_string(),
        };
    }
    let code = match session_no::checked(typed) {
        Ok(code) => code,
        Err(why) => {
            return CodeCheck {
                ok: false,
                note: why.to_string(),
            };
        }
    };
    let taken = (store.servers.iter()).find(|server| server.codes.first() == Some(&code));
    match taken {
        Some(server) => CodeCheck {
            ok: false,
            note: tf!("与主机 {name} 的编号重复", name = server.name),
        },
        None => CodeCheck {
            ok: true,
            note: note(&code),
        },
    }
}

/// 会话号指的会话：在名单里的哪台（空的是名单的主人自己）、它在那台上的编号。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NumberAt {
    pub server: String,
    pub term: String,
}

/// 名单是 `store` 的那台主机上写的会话号 `number` 指的是哪个；不认得那台主机的是 None。
pub fn locate(store: &Store, number: &str) -> Option<NumberAt> {
    let (code, term) = session_no::split(number)?;
    let server = store.by_code(&code)?.unwrap_or_default().to_string();
    Some(NumberAt { server, term })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Server;

    fn store() -> Store {
        let server = |id: &str, name: &str, machine: Option<&str>, codes: &[&str]| Server {
            id: id.into(),
            name: name.into(),
            machine: machine.map(Into::into),
            codes: codes.iter().map(|code| code.to_string()).collect(),
            ..Server::default()
        };
        Store {
            codes: vec!["desk".into(), "qmzk".into()],
            servers: vec![
                server("s1", "DEV2", Some("m1"), &["dev2", "old"]),
                server("s2", "新加的", None, &[]),
                server("s3", "旧版本", Some("m3"), &[]),
            ],
            ..Store::default()
        }
    }

    #[test]
    fn 各台的编号_没连过和旧版本的写原因() {
        let page = page(&store());
        assert_eq!(page.code, "desk");
        assert!(page.note.contains("desk-t001"), "{}", page.note);
        let codes: Vec<&str> = page.hosts.iter().map(|host| host.code.as_str()).collect();
        assert_eq!(codes, ["dev2", "", ""]);
        assert!(page.hosts[0].note.is_empty());
        assert_ne!(page.hosts[1].note, page.hosts[2].note);
    }

    #[test]
    fn 改编号_能不能用当场说() {
        let store = store();
        assert!(check(&store, "").ok);
        assert!(check(&store, " Work ").note.contains("work-t001"));
        assert!(!check(&store, "dev2").ok);
        assert!(check(&store, "dev2").note.contains("DEV2"));
        // 别处以前用过的可以用
        assert!(check(&store, "old").ok);
        assert!(!check(&store, "工作站").ok);
    }

    #[test]
    fn 会话号指的是哪台的哪个会话() {
        let store = store();
        let at = |number: &str| locate(&store, number).map(|at| (at.server, at.term));
        assert_eq!(at("dev2-t001"), Some(("s1".into(), "t1".into())));
        assert_eq!(at("desk-t281"), Some((String::new(), "t281".into())));
        assert_eq!(at("qmzk-t2"), Some((String::new(), "t2".into())));
        assert_eq!(at("none-t1"), None);
        assert_eq!(at("t1"), None);
    }
}
