//! 主机名单：手机登录的电脑和名单里别的主机，哪几台可连接其他主机，允许、移除，用加入码、SSH 添加。都是请电脑办；写给人看的
//! 在 [`fr_front::roll`]。手机自己不在名单里：它的「本机」是电脑（[`HUB`]）。

use fr_core::i18n::tr;
use fr_core::join::{StartAsk, Started};
use fr_core::pass::{PassAsk, PassState};
use fr_core::protocol::{ApiError, CAP_SYNC, Elevate, SecretKind, method};
use fr_core::store::{Op, Server, Store, now_ms};
use fr_core::sync::Status;
use fr_core::tf;
use fr_front::roll::{self, RollAct, RollRow, RollView};
use serde_json::json;

use crate::app::{Core, CoreError, HUB};
use crate::manage::failed;
use crate::ssh::runtime;

/// 允许之前要人核对的设备码。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct AccessCheck {
    pub title: String,
    pub body: String,
    /// 「一致，允许」
    pub ok: String,
    pub code: String,
}

/// 生成的加入码。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct JoinCode {
    pub id: String,
    pub code: String,
    /// 整串，复制的是它
    pub text: String,
    pub user: String,
    pub addresses: Vec<String>,
    /// 什么时候过期（1970 年以来的秒数）
    pub expires: u64,
}

#[derive(serde::Deserialize)]
struct Passed {
    #[serde(default)]
    elevate: Option<Elevate>,
}

/// 手机弹不了 UAC。登录进来的转接程序多半提了权、代写了，到不了这里。
fn written(elevate: Option<Elevate>) -> Result<(), CoreError> {
    match elevate {
        None => Ok(()),
        Some(_) => Err(failed(tr(
            "此主机须以管理员身份写入公钥，请在该主机上的 Kuai 中操作。",
        ))),
    }
}

/// 电脑那一行：手机上它也是名单里的一台。
fn hub_row(view: &RollView) -> RollRow {
    RollRow {
        machine: view.own.machine.clone(),
        name: view.own.name.clone(),
        shown: view.listed,
        on: view.can,
        note: match view.asked {
            true => tr("等待允许").to_string(),
            false => view.own.note.clone(),
        },
        ..RollRow::default()
    }
}

/// 问一句。电脑版写的「此主机」是它自己，手机上去掉。
fn says(store: &Store, status: &Status, what: &str, host: &str, live: bool) -> RollAct {
    let id = match host == HUB {
        true => status.me.as_str(),
        false => host,
    };
    let act = roll::act(store, status, what, id, live);
    let name = match (store.server(id), id == status.me) {
        (Some(server), _) => server.name.clone(),
        (None, true) => store.called.clone(),
        (None, false) => fr_core::sync_view::host_name(store, &status.me, id),
    };
    match what {
        "on" => RollAct {
            body: tf!("{name} 将能登录名单中的所有主机。", name),
            ..act
        },
        _ => act,
    }
}

/// 表单填的写成名单里的一台。
fn filled(address: &str, user: &str, password: bool) -> Option<Server> {
    let (address, user) = (address.trim(), user.trim());
    let destination = match user.is_empty() || address.contains('@') {
        true => address.to_string(),
        false => format!("{user}@{address}"),
    };
    (!address.is_empty()).then(|| Server {
        id: format!("s{}", now_ms()),
        destination,
        password_auth: password,
        ..Server::default()
    })
}

impl Core {
    /// 电脑的名单和同步情况；没连着、旧版的是错误。
    fn rolled<T>(&self, f: impl FnOnce(&Store, &Status) -> T) -> Result<T, CoreError> {
        let conn = self.live(HUB)?;
        if !conn.can(CAP_SYNC) {
            return Err(failed(tr("需要更新 Kuai")));
        }
        let status = runtime().block_on(conn.sync_status(false))?;
        let got = (self.inner).read_board(HUB, |board| f(board.store(), &status));
        got.ok_or_else(|| failed(tr("主机未连接")))
    }

    fn pass(&self, ask: PassAsk) -> Result<Option<AccessCheck>, CoreError> {
        let call = self.live(HUB)?.host_act::<Passed>(method::HOST_PASS, &ask);
        match runtime().block_on(call) {
            Ok(done) => written(done.elevate).map(|()| None),
            Err(err)
                if ask.code.is_empty() && ApiError::from_anyhow(&err).details["check"] == true =>
            {
                let (name, code) = self.rolled(|store, status| {
                    roll::check_of(store, status, &ask.machine, &ask.server)
                })?;
                match code.is_empty() {
                    true => Err(failed(tr("尚未收到该主机的设备码"))),
                    false => Ok(Some(AccessCheck {
                        title: tf!("核对 {name} 的设备码", name = name.as_str()),
                        body: tf!(
                            "在 {name} 上打开「管理此主机 › 连接」，核对底部的设备码。与下面的不一致时，请勿允许。",
                            name = name.as_str()
                        ),
                        ok: tr("一致，允许").to_string(),
                        code,
                    })),
                }
            }
            Err(err) => Err(err.into()),
        }
    }
}

#[uniffi::export]
impl Core {
    /// 电脑的主机名单。
    pub fn roll(&self) -> Result<RollView, CoreError> {
        self.rolled(roll::roll)
    }

    /// `host` 这一台的「可连接其他主机」；不在名单里的是 None。
    pub fn roll_row(&self, host: String) -> Result<Option<RollRow>, CoreError> {
        self.rolled(|store, status| match host == HUB {
            true => Some(hub_row(&roll::roll(store, status))),
            false => roll::row(store, status, &host),
        })
    }

    /// 做 `what`（`on`、`off`、`remove`）之前问的话。`host` 是名单里的，或者请求的那台的机器标识。
    pub fn roll_act(&self, what: String, host: String, live: bool) -> Result<RollAct, CoreError> {
        self.rolled(|store, status| says(store, status, &what, &host, live))
    }

    /// 允许、不允许 `host` 连接其他主机。要先核对设备码的回那个码，核对过带着 `code` 再来。电脑自己：打开是向别的主机
    /// 请求。
    pub fn set_access(
        &self,
        host: String,
        on: bool,
        code: String,
    ) -> Result<Option<AccessCheck>, CoreError> {
        if host == HUB {
            let call = self.live(HUB)?;
            let ask =
                call.host_act::<serde_json::Value>(method::HOST_ASK, json!({ "cancel": !on }));
            runtime().block_on(ask)?;
            return Ok(None);
        }
        self.pass(PassAsk {
            server: host,
            state: state(on),
            code,
            ..PassAsk::default()
        })
    }

    /// 答复 `machine` 的请求；回的同 [`Self::set_access`]。
    pub fn answer_access(
        &self,
        machine: String,
        on: bool,
        code: String,
    ) -> Result<Option<AccessCheck>, CoreError> {
        self.pass(PassAsk {
            machine,
            state: state(on),
            code,
            ..PassAsk::default()
        })
    }

    /// 从各台主机的名单里移除 `host`。
    pub fn remove_listed(&self, host: String) -> Result<(), CoreError> {
        let op = Op::RemoveServer { id: host };
        runtime().block_on(self.live(HUB)?.state_apply(vec![op]))?;
        Ok(())
    }

    /// 在电脑上生成加入码。
    pub fn join_start(&self) -> Result<JoinCode, CoreError> {
        let address = self.rolled(|store, status| roll::roll(store, status).own.public)?;
        let conn = self.live(HUB)?;
        let call = conn.host_act::<Started>(method::HOST_JOIN_START, StartAsk { address });
        let made = runtime().block_on(call)?;
        if let Err(err) = written(made.elevate) {
            let _ = runtime().block_on(conn.join_cancel(&made.id));
            return Err(err);
        }
        Ok(JoinCode {
            id: made.id,
            code: made.code,
            text: made.text,
            user: made.user,
            addresses: made.addresses,
            expires: made.expires,
        })
    }

    /// 用加入码 `id` 加入的那台叫什么；还没用的是 None。
    pub fn join_name(&self, id: String) -> Result<Option<String>, CoreError> {
        let state = runtime().block_on(self.live(HUB)?.join_state(&id))?;
        Ok(Some(state.name).filter(|name| !name.is_empty()))
    }

    pub fn join_cancel(&self, id: String) {
        if let Ok(conn) = self.live(HUB) {
            let _ = runtime().block_on(conn.join_cancel(&id));
        }
    }

    /// 经电脑添加一台主机，回它在名单里的编号。加完电脑就去连，要核对主机密钥、问密码的照常问。
    pub fn add_listed(
        &self,
        address: String,
        user: String,
        password: String,
        access: bool,
    ) -> Result<String, CoreError> {
        let server = filled(&address, &user, !password.is_empty())
            .ok_or_else(|| failed(tr("主机地址为空")))?;
        let conn = self.live(HUB)?;
        let id = server.id.clone();
        runtime().block_on(conn.state_apply(vec![Op::AddServer { server }]))?;
        if !password.is_empty() {
            let kind = Some(SecretKind::Password);
            runtime().block_on(conn.host_secret_set(&id, &password, kind))?;
        }
        if access {
            // 还没连上过：电脑记着，连上再办
            self.set_access(id.clone(), true, String::new())?;
        }
        Ok(id)
    }
}

fn state(on: bool) -> PassState {
    match on {
        true => PassState::Login,
        false => PassState::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> (Store, Status) {
        let store = Store {
            servers: vec![Server {
                id: "s1".into(),
                name: "laptop".into(),
                destination: "dev@10.0.0.2".into(),
                machine: Some("m1".into()),
                ..Server::default()
            }],
            called: "tower".into(),
            ..Store::default()
        };
        let status = Status {
            me: "me".into(),
            passes: [("m1".to_string(), PassState::Login)].into(),
            ..Status::default()
        };
        (store, status)
    }

    #[test]
    fn 电脑也是一行_关了的等允许() {
        let (store, mut status) = hub();
        let row = hub_row(&roll::roll(&store, &status));
        assert!(row.shown && row.on && row.name == "tower" && row.machine == "me");
        status.passes.insert("me".into(), PassState::None);
        assert!(!hub_row(&roll::roll(&store, &status)).on);
        status.asks = vec!["me".into()];
        let row = hub_row(&roll::roll(&store, &status));
        assert_eq!(row.note, tr("等待允许"));
        // 名单里只有它自己：不显示
        assert!(!hub_row(&roll::roll(&Store::default(), &status)).shown);
    }

    #[test]
    fn 问的话_不说此主机() {
        let (store, status) = hub();
        let on = says(&store, &status, "on", "s1", true);
        assert_eq!(on.body, "laptop 将能登录名单中的所有主机。");
        assert!(
            says(&store, &status, "off", HUB, true)
                .title
                .contains("tower")
        );
        assert!(says(&store, &status, "remove", "s1", false).danger);
    }

    #[test]
    fn 填的写成名单里的一台() {
        assert_eq!(filled(" ", "dev", true), None);
        let one = filled(" 10.0.0.2 ", "dev", true).unwrap();
        assert_eq!(
            (one.destination.as_str(), one.password_auth),
            ("dev@10.0.0.2", true)
        );
        assert_eq!(
            filled("ops@10.0.0.2", "dev", false).unwrap().destination,
            "ops@10.0.0.2"
        );
        assert_eq!(filled("nas", "", false).unwrap().destination, "nas");
    }
}
