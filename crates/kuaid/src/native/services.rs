//! 后台服务由几个窗口共用的程序，各套配置的服务该怎么设（插件的 `service.sync`）。什么时候说见 [`crate::services`]。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fr_core::program::Program;
use fr_plugin::manifest::{By, Group, Manifest, Os};
use fr_plugin::proto::{Ctx, ServiceSync, ServiceSynced, SharedService};

use super::Native;

const SYNC: &str = "service.sync";

fn syncs(manifest: &Manifest) -> bool {
    manifest.does(Group::Session, SYNC, None, Os::here()) == By::Plugin
}

impl Native {
    /// 做 `program` 的插件接了 `service.sync`。
    pub fn syncs_service(&self, program: &str) -> bool {
        (self.0.plugins.pick(program, Group::Session, None))
            .is_some_and(|manifest| syncs(&manifest))
    }

    /// `env` 是代理的变量，没设的空着；`commands` 是用着的命令，各用哪套配置从里面看。
    pub fn service_sync(
        &self,
        program: Program,
        commands: &BTreeSet<String>,
        env: &BTreeMap<String, String>,
    ) -> Result<ServiceSynced, String> {
        let mut places: Vec<Ctx> = Vec::new();
        for command in commands {
            let ctx = self.carry_ctx(program.id, command, "");
            if !places.iter().any(|one| one.env == ctx.env) {
                places.push(ctx);
            }
        }
        let env = env.clone();
        let plugin = (self.session_plugin(program.id)).map_err(|err| format!("{err:#}"))?;
        (plugin.call(SYNC, ServiceSync { places, env })).map_err(|err| err.said())
    }
}

/// 卸载 Kuai 时：编进来的插件在这个进程里把写过的代理去掉。`root` 是 `~/.kuai`。
pub fn forget_services(root: &Path) -> Vec<SharedService> {
    let mut services = Vec::new();
    for (builtin, manifest) in super::plugins::built_ins().filter(|(_, one)| syncs(one)) {
        let data = root.join("plugin-data").join(&manifest.name);
        // SAFETY: 卸载时只有这一个线程
        unsafe { std::env::set_var("KUAI_PLUGIN_DATA", data) };
        match (builtin.agent)().service_sync(ServiceSync::default()) {
            Ok(synced) => services.extend(synced.services),
            Err(err) => crate::daemon::log(err.log_message()),
        }
    }
    services
}
