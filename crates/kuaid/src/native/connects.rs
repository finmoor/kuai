//! 连接方式（插件的 `[[connect]]`）：测试、打开、关上一条连接。填的值查好、密码合好由
//! [`crate::sshx::plugged`] 交来，这里只管问插件。
//!
//! 打开着的一条登记在 [`super::open`]，丢掉 [`Open`] 就告诉插件关了。

use std::sync::Arc;

use anyhow::Result;
use fr_core::connect::{View, Way};
use fr_core::form::Values;
use fr_core::offers::{Offer, What};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::store::Connect;
use fr_core::tf;
use fr_plugin::proto::{
    ConnectClose, ConnectOpen, ConnectOpened, ConnectTest, FilesOpened, TerminalPlan, Tested,
};
use fr_plugin::rpc::RpcError;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Native;
use super::open::Held;
use super::points::failed;
use super::running::{Running, find_in, search_path};

/// 要连的一条：用哪种、交给插件的值（默认值填好了，密码也在）、给人看的名字。
pub struct Dial {
    pub offer: Offer,
    pub values: Values,
    pub name: String,
}

impl Dial {
    pub fn way(&self) -> Way {
        way(&self.offer)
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
    running: Arc<Running>,
}

impl Open {
    pub fn key(&self) -> &str {
        &self.held.key
    }

    /// 在这条连接上问插件。`size` 见 [`Running::call_moving`]。
    pub fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        size: impl Fn() -> u64,
    ) -> Result<T, RpcError> {
        self.running.call_moving(method, params, size)
    }

    /// 插件报的错写成给人看的；原话进日志。
    pub fn failed(&self, err: RpcError) -> anyhow::Error {
        failed(&self.plugin, "文件操作")(err).into()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let key = self.held.key.clone();
        self.running.notify("connect.close", ConnectClose { key });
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
            by: Default::default(),
        };
        let done: Tested = (self.plugin_for(dial)).and_then(|running| {
            (running.call("connect.test", &ask))
                .map_err(failed(&dial.offer.plugin, "连接测试"))
                .map_err(Into::into)
        })?;
        Ok(done.message)
    }

    fn plugin_for(&self, dial: &Dial) -> Result<Arc<Running>> {
        let name = &dial.offer.plugin;
        let running = (self.0.plugins.get(name)).map_err(failed(name, "连接"))?;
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
        let ask = ConnectOpen {
            key: held.key.clone(),
            connect: dial.offer.id.clone(),
            values: dial.values.clone(),
            view,
            by: Default::default(),
        };
        let done: ConnectOpened =
            (running.call("connect.open", &ask)).map_err(failed(name, "连接"))?;
        held.opened(&running);
        let plugin = name.clone();
        let open = Open {
            plugin,
            held,
            running,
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
        Ok((open, plan))
    }
}

/// 要运行的程序在哪：照用户的 PATH 找。
fn find_program(plan: &mut TerminalPlan) -> Result<()> {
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
