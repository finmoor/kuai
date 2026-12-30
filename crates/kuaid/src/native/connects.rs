//! 连接方式（插件的 `[[connect]]`）：测试、打开、关上一条连接。填的值查好、密码合好由
//! [`crate::sshx::plugged`] 交来，这里只管问插件。
//!
//! 打开着的一条登记在 [`super::open`]，丢掉 [`Open`] 就告诉插件关了。

use std::sync::{Arc, Mutex, MutexGuard, mpsc};

use anyhow::Result;
use fr_core::connect::{View, Way};
use fr_core::form::Values;
use fr_core::offers::{Offer, What};
use fr_core::plugins::{Up, ViewNow};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::store::Connect;
use fr_core::{i18n, tf};
use fr_plugin::proto::{
    ConnectClose, ConnectOpen, ConnectOpened, ConnectTest, FilesOpened, TerminalPlan, Tested,
};
use fr_plugin::rpc::RpcError;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Native;
use super::caller::{self, Caller};
use super::open::Held;
use super::points::failed;
use super::running::{Running, find_in, search_path};
use crate::sshx::forward::Tunnel;
use crate::sshx::plugged;

/// 要连的一条：用哪种、交给插件的值（默认值填好了，密码也在）、给人看的名字。
pub struct Dial {
    pub offer: Offer,
    pub values: Values,
    pub name: String,
    /// 列表里写的地址
    pub address: String,
    /// 经跳板机的：转发开着，`values` 里换成了本机的地址
    pub tunnel: Option<Arc<Tunnel>>,
}

impl Dial {
    pub fn way(&self) -> Way {
        way(&self.offer)
    }

    /// 插件报的错。经跳板机的，插件只看得到连上本机又断了：那边连不过去的，写跳板机说的原因。
    fn explain(&self, err: ApiError) -> anyhow::Error {
        match self.tunnel.as_ref().and_then(|tunnel| tunnel.refused()) {
            Some(reason) => ApiError::new(err.code, plugged::refused(&reason)).into(),
            None => err.into(),
        }
    }
}

/// 清单里写的那几样。
pub fn way(offer: &Offer) -> Way {
    match &offer.what {
        What::Connect(way) => way.clone(),
        _ => Way::default(),
    }
}

/// 打开着的一条；丢掉就关。
pub struct Open {
    plugin: String,
    held: Held,
    /// 开在哪一个进程里：插件重起过就是新的那个
    running: Arc<Mutex<Arc<Running>>>,
    _tunnel: Option<Arc<Tunnel>>,
}

fn locked(running: &Mutex<Arc<Running>>) -> MutexGuard<'_, Arc<Running>> {
    running.lock().unwrap_or_else(|e| e.into_inner())
}

impl Open {
    pub fn key(&self) -> &str {
        &self.held.key
    }

    /// 在这条连接上问插件。`size` 是做到多大了，变了就是有动静，见 [`Running::call_moving`]。
    pub fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        size: impl Fn() -> u64,
    ) -> Result<T, RpcError> {
        let running = locked(&self.running).clone();
        running.call_moving(method, params, || Ok(size()))
    }

    /// 插件报的错写成给人看的；原话进日志。
    pub fn failed(&self, err: RpcError) -> anyhow::Error {
        failed(&self.plugin, "file operation")(err).into()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // 先从登记里去掉：这时正好在重新打开的，打开后自己关
        self.held.release();
        let key = self.held.key.clone();
        locked(&self.running).notify("connect.close", ConnectClose { key });
    }
}

impl Native {
    /// 主机用的那种连接方式。插件没装、停用了的写明要哪个。
    pub fn connect_offer(&self, connect: &Connect) -> Result<Offer> {
        (self
            .0
            .plugins
            .offer(&connect.plugin, "connect", &connect.id))
        .ok_or_else(|| {
            let missing = tf!("需要插件「{name}」", name = connect.plugin.as_str());
            ApiError::new(ErrorCode::Unsupported, missing).into()
        })
    }

    /// `connect.test`：连得上就回插件说的一句。
    pub fn test_connect(&self, dial: &Dial) -> Result<String> {
        let ask = ConnectTest {
            connect: dial.offer.id.clone(),
            values: dial.values.clone(),
            address: dial.address.clone(),
            by: Default::default(),
        };
        let running = self.plugin_for(dial)?;
        match running.call::<Tested>("connect.test", &ask) {
            Ok(done) => Ok(done.message),
            Err(err) if err.missing() => {
                let no = i18n::tr("此连接方式不支持测试连接。请直接连接。");
                Err(ApiError::new(ErrorCode::Unsupported, no).into())
            }
            Err(err) => {
                let err = failed(&dial.offer.plugin, "connection test")(err);
                Err(dial.explain(err))
            }
        }
    }

    fn plugin_for(&self, dial: &Dial) -> Result<Arc<Running>> {
        let name = &dial.offer.plugin;
        let running = (self.0.plugins.get(name)).map_err(failed(name, "connection"))?;
        running.hide(&dial.offer.fields, &dial.values);
        Ok(running)
    }

    /// `connect.open`：打开，拿到要的那种视图。
    fn open_connect(&self, dial: &Dial, view: View) -> Result<(Open, ConnectOpened)> {
        let name = &dial.offer.plugin;
        if !dial.way().views.contains(&view) {
            let no = tf!(
                "「{name}」没有此视图：{view}",
                name = dial.offer.shown(),
                view = dial.way().view_name(view)
            );
            return Err(ApiError::new(ErrorCode::Unsupported, no).into());
        }
        let running = self.plugin_for(dial)?;
        let held = self.0.plugins.opens.add(name, "connect", &dial.name);
        let ask = ask_open(dial, &held.key, view);
        let close = ("connect.close", &held.key[..]);
        let done: ConnectOpened = (running.call_open("connect.open", &ask, close, None))
            .map_err(failed(name, "connection"))
            .map_err(|err| dial.explain(err))?;
        held.opened(&running);
        let plugin = name.clone();
        let open = Open {
            plugin,
            held,
            running: Arc::new(Mutex::new(running)),
            _tunnel: dial.tunnel.clone(),
        };
        Ok((open, done))
    }

    /// 打开文件视图。
    pub fn open_files(&self, dial: &Dial) -> Result<(Open, FilesOpened)> {
        let (open, done) = self.open_connect(dial, View::Files)?;
        let files = done.files.ok_or_else(|| {
            let name = &dial.offer.plugin;
            ApiError::new(ErrorCode::Failed, tf!("插件「{name}」未打开文件", name))
        })?;
        Ok((open, files))
    }

    /// 打开网页视图：开在哪、连着没有，变了再来一份。插件重起过照原样再打开一次。
    pub fn open_web(&self, dial: &Dial) -> Result<(Open, mpsc::Receiver<ViewNow>)> {
        let name = &dial.offer.plugin;
        let (open, done) = self.open_connect(dial, View::Web)?;
        let failure = |why| ApiError::new(ErrorCode::Failed, why);
        let web = (done.web)
            .ok_or_else(|| failure(tf!("插件「{name}」未打开网页", name = name.as_str())))?;
        open.held.web(web).map_err(failure)?;
        let now = open.held.watch();
        let ask = ConnectOpen {
            again: true,
            ..ask_open(dial, &open.held.key, View::Web)
        };
        let (fields, key) = (dial.offer.fields.clone(), open.held.key.clone());
        let (opens, slot) = (self.0.plugins.opens.clone(), open.running.clone());
        // 还是这一端开的，但不再问他：网页里自己说
        let caller = caller::current().map(Caller::silent);
        let (lang, plugin) = (i18n::lang(), name.clone());
        open.held.on_restart(move |running| {
            let _caller = caller::scoped(caller.clone());
            let _lang = i18n::scoped(Some(lang));
            running.hide(&fields, &ask.values);
            let done = (running.call_open("connect.open", &ask, ("connect.close", &key), None))
                .map_err(failed(&plugin, "connection"))
                .map_err(|err| err.message)
                .and_then(|done: ConnectOpened| {
                    let web = done.web.unwrap_or_default();
                    *locked(&slot) = running.clone();
                    opens.web(&key, web)
                });
            match done {
                Ok(true) => {}
                // 打开的这一阵里关了
                Ok(false) => {
                    let key = key.clone();
                    running.notify("connect.close", ConnectClose { key });
                }
                Err(why) => opens.state(&plugin, &key, Up::Down, why),
            }
        });
        Ok((open, now))
    }

    /// 打开终端视图：在伪终端里运行什么。程序照起插件时那样找好，把 PATH 带上。
    pub fn open_terminal(&self, dial: &Dial) -> Result<(Open, TerminalPlan)> {
        let name = &dial.offer.plugin;
        let (open, done) = self.open_connect(dial, View::Terminal)?;
        let mut plan = (done.terminal)
            .filter(|plan| plan.argv.first().is_some_and(|program| !program.is_empty()))
            .ok_or_else(|| {
                let empty = tf!("插件「{name}」未给出连接命令", name);
                ApiError::new(ErrorCode::Failed, empty)
            })?;
        find_program(&mut plan)?;
        open.held.apart();
        Ok((open, plan))
    }
}

fn ask_open(dial: &Dial, key: &str, view: View) -> ConnectOpen {
    ConnectOpen {
        key: key.to_string(),
        connect: dial.offer.id.clone(),
        values: dial.values.clone(),
        address: dial.address.clone(),
        view,
        ..ConnectOpen::default()
    }
}

/// 要运行的程序在哪：照用户的 PATH 找。
pub(super) fn find_program(plan: &mut TerminalPlan) -> Result<()> {
    let program = &mut plan.argv[0];
    let bare = !program.contains(['/', '\\']);
    if let Some(path) = search_path() {
        match find_in(&path, program) {
            Some(found) => *program = found.to_string_lossy().into_owned(),
            None if bare => {
                let missing = tf!("主机上未找到 {program}", program = program.as_str());
                return Err(ApiError::new(ErrorCode::Failed, missing).into());
            }
            None => {}
        }
        let known = (plan.env.keys()).any(|name| name.eq_ignore_ascii_case("PATH"));
        if !known {
            plan.env.insert("PATH".into(), path);
        }
    }
    if !plan.cwd.is_empty() && !std::path::Path::new(&plan.cwd).is_dir() {
        let missing = tf!("目录不存在：{dir}", dir = plan.cwd.as_str());
        return Err(ApiError::new(ErrorCode::Failed, missing).into());
    }
    Ok(())
}
