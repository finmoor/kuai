//! SSH 页里不用 SSH 的主机：由插件的连接方式（`[[connect]]`）连。存的时候照清单查一遍、代好地址，密码类
//! 的挪出来另存；要用时合到一起交给插件（见 [`crate::native`] 的 `connects`）。
//!
//! 密码类的一台主机存一条（[`super::secrets`]），内容是「字段 → 值」的 JSON，和 SSH 密码一起同步。它只对
//! 存的时候那种连接方式、那个地址作数，改了就不再交出去。

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use fr_core::connect;
use fr_core::form::{self, Field, Kind, Values};
use fr_core::i18n::tr;
use fr_core::plugins::ConnectAsk;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::store::{Connect, Host, Op, Store};
use fr_core::tf;

use super::{Link, Plan, RUN_FLAG, log_path, path_text, secrets};
use crate::conn::Shared;
use crate::native::Native;
use crate::native::connects::Dial;

/// 存了这些改动以后，这几台主机的密码类要存成什么；空的是删掉。
pub type Filed = Vec<(String, Values)>;

fn secret_field(field: &Field) -> bool {
    field.kind == Kind::Secret
}

/// 填的分成两份：平常的，密码类的。
fn split(fields: &[Field], values: Values) -> (Values, Values) {
    let hidden = |id: &str| {
        fields
            .iter()
            .any(|field| field.id == id && secret_field(field))
    };
    values.into_iter().partition(|(id, _)| !hidden(id))
}

/// 主机存着的密码类。
fn stored(shared: &Shared, store: &Store, host: &str) -> Values {
    (secrets::one(&shared.ssh_secrets(), store, host))
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 要存的改动里插件连的主机：值查一遍，地址照清单代好，密码类的挪出来（返回，存好改动以后交给
/// [`file`]）。没装那个插件时只能改分组、备注这些，连接方式和填的要原样。
pub fn settle(shared: &Shared, ops: &mut [Op]) -> Result<Filed> {
    let store = shared.workspaces.get();
    let mut filed = Filed::new();
    for op in ops {
        let Op::PutHost { host } = op else { continue };
        let jump = host.jump.as_ref().and_then(|jump| store.host(jump));
        if let Some(jump) = jump.filter(|jump| jump.connect.is_some()) {
            let no = tf!(
                "主机 {name} 不经 SSH 连接，不能用作跳板机",
                name = jump.name
            );
            return Err(ApiError::new(ErrorCode::BadRequest, no).into());
        }
        let Some(wanted) = host.connect.take() else {
            continue;
        };
        // SSH 才有的几样不留
        *host = Host {
            id: std::mem::take(&mut host.id),
            name: std::mem::take(&mut host.name),
            jump: host.jump.take(),
            group: host.group.take(),
            note: host.note.take(),
            run: host.run.take(),
            ..Host::default()
        };
        let old = store.host(&host.id).and_then(|host| host.connect.clone());
        let connect =
            match old.filter(|old| old.kind() == wanted.kind() && old.values == wanted.values) {
                Some(old) => old,
                None => {
                    let filled = fill(shared, &store, &host.id, wanted)?;
                    if filled.changed {
                        filed.push((host.id.clone(), filled.secrets));
                    }
                    filled.connect
                }
            };
        if host.jump.is_some()
            && let Ok(offer) = shared.native.connect_offer(&connect)
            && crate::native::connects::way(&offer).tunnel.is_empty()
        {
            let no = tf!("「{name}」不支持跳板机", name = offer.shown());
            return Err(ApiError::new(ErrorCode::BadRequest, no).into());
        }
        if host.name.trim().is_empty() {
            host.name = connect.address.clone();
        }
        host.connect = Some(connect);
    }
    Ok(filed)
}

/// 照清单收下的一份：`connect` 查过、代好了地址，密码类在 `secrets` 里；`changed` 是和存着的不一样。
struct Filled {
    connect: Connect,
    secrets: Values,
    changed: bool,
}

fn fill(shared: &Shared, store: &Store, host: &str, wanted: Connect) -> Result<Filled> {
    let offer = shared.native.connect_offer(&wanted)?;
    let fields = &offer.fields;
    let (plain, _) = split(fields, form::given(fields, &wanted.values));
    let way = crate::native::connects::way(&offer);
    let address = connect::address(&way.address, fields, &plain, &wanted.kind());
    let connect = Connect {
        values: plain,
        address,
        ..wanted
    };
    // 换了连接方式、地址的，原来的密码不给它
    let same = (store.host(host).and_then(|host| host.connect.as_ref()))
        .is_some_and(|old| old.kind() == connect.kind() && old.address == connect.address);
    let kept = match same {
        true => stored(shared, store, host),
        false => Values::new(),
    };
    let whole = (form::merge(fields, &kept, &wanted.values))
        .and_then(|whole| form::check(fields, &whole).map(|()| whole))
        .map_err(|said| ApiError::new(ErrorCode::BadRequest, said))?;
    let (_, secrets) = split(fields, whole);
    Ok(Filled {
        connect,
        changed: secrets != kept,
        secrets,
    })
}

/// 改动存好了（`store` 是存好以后的）：把密码类的存下。
pub fn file(shared: &Shared, store: &Store, filed: Filed) -> Result<()> {
    for (host, values) in filed {
        keep(shared, store, &host, &values)?;
    }
    Ok(())
}

fn keep(shared: &Shared, store: &Store, host: &str, values: &Values) -> Result<Vec<String>> {
    let text = match values.is_empty() {
        true => None,
        false => Some(serde_json::to_string(values)?),
    };
    let saved = secrets::set(&shared.ssh_secrets(), store, host, text.as_deref())?;
    shared.replica.changed(shared);
    Ok(saved)
}

/// 主机 `host` 单独存、删一样密码类的（`field`；只有一样时可以不写）。返回存着密码的主机。
pub fn set_secret(
    shared: &Shared,
    store: &Store,
    host: &Host,
    field: &str,
    secret: Option<&str>,
) -> Result<Vec<String>> {
    let path = shared.ssh_secrets();
    if secret.is_none() && field.is_empty() {
        return secrets::set(&path, store, &host.id, None);
    }
    let connect = host.connect.clone().unwrap_or_default();
    let offer = shared.native.connect_offer(&connect)?;
    let hidden: Vec<&Field> = offer
        .fields
        .iter()
        .filter(|field| secret_field(field))
        .collect();
    let field = match (field, hidden.as_slice()) {
        ("", [only]) => only.id.as_str(),
        ("", []) => {
            let none = tf!("「{name}」没有密码", name = offer.shown());
            return Err(ApiError::new(ErrorCode::BadRequest, none).into());
        }
        ("", many) => {
            let ids: Vec<&str> = many.iter().map(|field| field.id.as_str()).collect();
            let which = tf!("请指定保存哪一项：{fields}", fields = ids.join(tr("、")));
            return Err(ApiError::new(ErrorCode::BadRequest, which).into());
        }
        (id, _) if hidden.iter().any(|field| field.id == id) => id,
        (id, _) => {
            let none = tf!("没有这一项：{id}", id);
            return Err(ApiError::new(ErrorCode::BadRequest, none).into());
        }
    };
    let mut values = stored(shared, store, &host.id);
    match secret {
        Some(secret) => values.insert(field.to_string(), secret.into()),
        None => values.remove(field),
    };
    keep(shared, store, &host.id, &values)
}

/// 各台插件连的主机存着哪几样密码类的（字段的编号）。
pub fn saved_fields(
    shared: &Shared,
    store: &Store,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let connects = store.every_host().filter(|host| host.connect.is_some());
    (connects)
        .map(|host| {
            let values = stored(shared, store, &host.id);
            (host.id.clone(), values.into_keys().collect::<Vec<_>>())
        })
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

/// 存着的主机 `host` 怎么连：填的和密码合到一起，没填的用默认值。
pub fn dial(shared: &Shared, store: &Store, host: &Host) -> Result<Dial> {
    let secrets = secrets::one(&shared.ssh_secrets(), store, &host.id);
    dial_with(&shared.native, host, secrets.as_deref())
}

/// 同 [`dial`]，`secrets` 是存着的密码类（那一条 JSON）。
pub fn dial_with(native: &Native, host: &Host, secrets: Option<&str>) -> Result<Dial> {
    let connect = host.connect.clone().unwrap_or_default();
    let secrets = secrets.and_then(|text| serde_json::from_str(text).ok());
    ready(
        native,
        connect,
        secrets.unwrap_or_default(),
        host.name.clone(),
    )
}

fn ready(native: &Native, connect: Connect, secrets: Values, name: String) -> Result<Dial> {
    let offer = native.connect_offer(&connect)?;
    let mut values = connect.values;
    values.extend(secrets);
    let values = form::filled(&offer.fields, &values);
    form::check(&offer.fields, &values).map_err(|said| ApiError::new(ErrorCode::Failed, said))?;
    Ok(Dial {
        offer,
        values,
        name,
    })
}

/// `plugin.connect.test`：照正填着的试一次。没填的密码用主机存着的（地址没变才给）。
pub fn test(shared: &Shared, ask: ConnectAsk) -> Result<String> {
    let store = shared.workspaces.get();
    let Filled {
        connect, secrets, ..
    } = fill(shared, &store, &ask.host, ask.connect)?;
    let name = match store.host(&ask.host) {
        Some(host) => host.name.clone(),
        None => connect.address.clone(),
    };
    shared
        .native
        .test_connect(&ready(&shared.native, connect, secrets, name)?)
}

/// 主机 `host` 的终端怎么起：在伪终端里运行插件给的命令，标准错误接到日志（同 ssh，见 [`super::run`]）。
pub fn terminal(
    shared: &Shared,
    store: &Store,
    host: &Host,
    (helper, run): (&Path, &Path),
) -> Result<Plan> {
    let (open, plan) = shared.native.open_terminal(&dial(shared, store, host)?)?;
    let log = log_path(run)?;
    let mut program = vec![path_text(helper), RUN_FLAG.to_string(), path_text(&log)];
    program.extend(plan.argv);
    Ok(Plan {
        program,
        env: plan.env.into_iter().collect(),
        cwd: Some(plan.cwd).filter(|cwd| !cwd.is_empty()),
        link: Arc::new(Link {
            host: host.id.clone(),
            hops: 1,
            log,
            tags: Vec::new(),
            plugged: true,
            open: Mutex::new(Some(open)),
            state: Mutex::default(),
        }),
    })
}

/// 看终端的输出里有没有写出字来：插件给的命令连上以后才往屏幕上写。转义序列不算，Windows 的 ConPTY 一起来
/// 就先发一串。序列拆在两段里的接着认。
#[derive(Debug, Default)]
pub enum Visible {
    #[default]
    Text,
    Escape,
    /// `ESC [ …`，到一个字母为止
    Csi,
    /// `ESC ] …` 这几种，到 BEL 或 `ESC \` 为止
    Title,
}

impl Visible {
    pub fn see(&mut self, bytes: &[u8]) -> bool {
        for &byte in bytes {
            *self = match (&*self, byte) {
                (_, 0x1b) => Visible::Escape,
                (Visible::Escape, b'[') => Visible::Csi,
                (Visible::Escape, b']' | b'P' | b'_' | b'^' | b'X') => Visible::Title,
                // `ESC ( B` 这种中间还有一个字符
                (Visible::Escape, 0x20..=0x2f) => Visible::Escape,
                (Visible::Csi, 0x40..=0x7e) | (Visible::Title, 7) => Visible::Text,
                (Visible::Escape, _) => Visible::Text,
                (Visible::Text, 0..=0x20 | 0x7f) => Visible::Text,
                (Visible::Text, _) => return true,
                (Visible::Csi, _) => Visible::Csi,
                (Visible::Title, _) => Visible::Title,
            };
        }
        false
    }
}

/// 插件给的命令写在标准错误里的，最后几行：没连上、出错退出时当原因。
pub fn reason(log: &str) -> Option<String> {
    let lines: Vec<&str> = (log.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let last = &lines[lines.len().saturating_sub(LINES)..];
    let text: String = last.join("\n").chars().take(MOST).collect();
    (!text.is_empty()).then_some(text)
}

/// 原因最多写几行、几个字
const LINES: usize = 3;
const MOST: usize = 400;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 写出字来才算连上_转义序列不算() {
        // ConPTY 一起来就发的，拆在两段里
        let mut seen = Visible::default();
        assert!(!seen.see(b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[H\x1b]0;C:\\no"));
        assert!(!seen.see(b"de.exe\x07\x1b[?25h\r\n \x1b(B\x1b]0;x\x1b\\"));
        assert!(seen.see("\x1b[32m已连接".as_bytes()));
        assert!(Visible::default().see(b"$ "));
        assert!(!Visible::default().see(b""));
    }

    #[test]
    fn 原因取标准错误的最后几行() {
        assert_eq!(reason("a\n\nb\r\nc\n d \n").as_deref(), Some("b\nc\nd"));
        assert_eq!(reason(" \n"), None);
    }
}
