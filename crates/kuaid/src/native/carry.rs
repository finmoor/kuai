//! 各家程序怎么带上 Kuai 的 MCP 服务、项目的目录和说明，由做这家的插件说：清单里写一种参数、一个配置文件
//! （`[agent.carry]`、`[program.carry]`），或者答 `carry.apply`。插件自带的 MCP 服务（`[[mcp]]`）也从这里来。

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::mcp::Kind;
use fr_core::offers::What;
use fr_core::program::Program;
use fr_plugin::manifest::{By, CarryDef, CarryMcp, CarryNote, Group, Os};
use fr_plugin::proto::{CarryAsk, CarryOwned, CarryPlan, CarrySync, CarrySynced, Ctx, OwnServer};

use super::plugins::Plugins;
use super::{Native, running};
use crate::sync::LockExt as _;
use fr_plugin::program::{self, How};
use fr_plugin::version::Version;

/// 程序的版本隔多久再问
const ASK_AGAIN: Duration = Duration::from_secs(3600);

/// 一家程序怎么带。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Carrier {
    /// MCP 服务怎么带
    pub by: CarryBy,
    /// 认旧的 SSE 传输
    pub sse: bool,
    /// 哪个参数带上一个目录；空的是不用说
    pub dirs: String,
    /// 项目的说明怎么给
    pub note: Option<CarryNote>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum CarryBy {
    /// 不会
    #[default]
    No,
    /// 问插件
    Plugin,
    /// 清单里写了参数或文件
    Def(CarryMcp),
}

/// 插件自带的一个 MCP 服务。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Offered {
    pub plugin: String,
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// 已经代好设置的
    pub env: BTreeMap<String, String>,
    /// 设置里还没填的
    pub missing: Vec<String>,
    /// 在哪个目录里运行
    pub dir: String,
}

impl Plugins {
    fn carrier(&self, program: &str) -> Carrier {
        let picked = self.pick(program, Group::Session, None);
        let all = self.manifests_of(program);
        // 会话由谁做的先看，再看只有定义、没有会话组的
        let defs: Vec<&CarryDef> = (picked.iter().chain(&all))
            .filter_map(|manifest| manifest.carry())
            .collect();
        let by_plugin = picked.as_ref().is_some_and(|manifest| {
            manifest.does(Group::Session, "carry", None, Os::here()) == By::Plugin
        });
        let (by, sse) = match by_plugin {
            true => {
                let own = picked.as_ref().and_then(|manifest| manifest.carry());
                (CarryBy::Plugin, own.is_some_and(|carry| carry.sse))
            }
            false => (defs.iter())
                .find_map(|carry| Some((CarryBy::Def(carry.mcp.clone()?), carry.sse)))
                .unwrap_or_default(),
        };
        Carrier {
            by,
            sse,
            dirs: (defs.iter().map(|carry| carry.dirs.clone()))
                .find(|flag| !flag.is_empty())
                .unwrap_or_default(),
            note: defs.iter().find_map(|carry| carry.note.clone()),
        }
    }
}

impl Native {
    /// 进程 `pid` 是哪个会话里的 AI 程序起的：程序的编号、会话的名称。
    pub fn asker(&self, pid: u32) -> Option<(String, String)> {
        let terms = self.0.terms.get()?;
        let procs = crate::term::Procs::take();
        terms.sessions().into_iter().find_map(|info| {
            let shell = terms.get(&info.term)?.shell_pid()?;
            if !crate::term::descends(&procs, pid, shell) {
                return None;
            }
            let program = Program::all().find(|program| {
                crate::term::find_program(&procs, shell, *program)
                    .is_some_and(|agent| crate::term::descends(&procs, pid, agent))
            })?;
            let name = [info.label, info.name, info.title.unwrap_or_default()]
                .into_iter()
                .find(|name| !name.trim().is_empty());
            Some((program.id.to_string(), name.unwrap_or(info.term)))
        })
    }

    pub fn carrier(&self, program: &str) -> Carrier {
        self.0.plugins.carrier(program)
    }

    /// 按目录登记、要 `carry.sync` 的。
    pub fn carry_syncs(&self, program: &str) -> bool {
        (self.0.plugins.pick(program, Group::Session, None)).is_some_and(|manifest| {
            manifest.does(Group::Session, "carry.sync", None, Os::here()) == By::Plugin
        })
    }

    pub fn carry_apply(&self, program: &str, ask: &CarryAsk) -> Result<CarryPlan, String> {
        self.carry_call(program, "carry.apply", ask)
    }

    pub fn carry_sync(&self, program: &str, ask: &CarrySync) -> Result<CarrySynced, String> {
        self.carry_call(program, "carry.sync", ask)
    }

    /// 它自己配了哪些；插件没做的是 None。
    pub fn carry_own(&self, program: &str, ctx: &Ctx) -> Option<Vec<OwnServer>> {
        let manifest = self.0.plugins.pick(program, Group::Session, None)?;
        let does = manifest.does(Group::Session, "carry.own", None, Os::here());
        (does == By::Plugin).then(|| {
            let owned: Result<CarryOwned, String> = self.carry_call(program, "carry.own", ctx);
            owned.map(|owned| owned.mcp).unwrap_or_default()
        })
    }

    fn carry_call<T: serde::de::DeserializeOwned>(
        &self,
        program: &str,
        method: &str,
        ask: &impl serde::Serialize,
    ) -> Result<T, String> {
        let plugin = (self.session_plugin(program)).map_err(|err| format!("{err:#}"))?;
        plugin.call(method, ask).map_err(|err| err.said())
    }

    /// 重启过、登记的没了的那几家（`carry.lost`）。
    pub fn take_carry_lost(&self) -> Vec<String> {
        self.0.plugins.take_carry_lost()
    }

    /// 起 `program` 时给插件看的：在哪、哪套配置目录。
    pub fn carry_ctx(&self, program: &str, command: &str, cwd: &str) -> Ctx {
        Ctx {
            env: super::config_dirs(program, command),
            ..super::ctx_of(program, cwd)
        }
    }

    /// 这台主机上装着：照预设的命令，没有预设的照程序的名字。
    pub fn has_program(&self, program: Program, presets: &[fr_core::preset::Preset]) -> bool {
        let command = super::oneshot::command_of(program, presets);
        super::oneshot::installed(&command, running::search_path().as_deref())
    }

    /// 这台主机上的 `program` 认不认技能目录里的链接：清单写了从哪版起的，问它现在是哪版；问不到的当不认。
    pub fn skill_links(&self, program: Program, presets: &[fr_core::preset::Preset]) -> bool {
        let since = (self.0.plugins.manifests_of(program.id).iter())
            .filter_map(|manifest| manifest.carry())
            .map(|carry| carry.skill_links.clone())
            .find(|since| !since.is_empty());
        let Some(since) = since.as_deref().and_then(Version::parse) else {
            return true;
        };
        let command = super::oneshot::command_of(program, presets);
        let Some(word) = fr_core::task::program_word(&command) else {
            return false;
        };
        let word = word.trim_matches(['"', '\'']);
        let word = crate::launch_env::expand_home(word).unwrap_or_else(|| word.to_string());
        // 每分钟对一次，不能每次都起它
        static ASKED: Mutex<BTreeMap<String, (Instant, Option<String>)>> =
            Mutex::new(BTreeMap::new());
        let mut asked = ASKED.locked();
        let fresh = (asked.get(&word)).filter(|(at, _)| at.elapsed() < ASK_AGAIN);
        let version = match fresh {
            Some((_, version)) => version.clone(),
            None => {
                let path = running::search_path().unwrap_or_default();
                let env = [("PATH", path.as_str())];
                let how = How {
                    limit: Duration::from_secs(10),
                    env: if path.is_empty() { &[] } else { &env },
                    ..How::default()
                };
                let ran = program::run(&word, &["--version"], how).ok();
                let version =
                    ran.map(|ran| String::from_utf8_lossy(&ran.stdout).trim().to_string());
                asked.insert(word, (Instant::now(), version.clone()));
                version
            }
        };
        let version = version.as_deref().and_then(Version::parse);
        version.is_some_and(|version| version >= since)
    }

    /// 用着的插件自带的技能：哪个插件的、编号、在哪个目录。
    pub fn skill_offers(&self) -> Vec<(String, String, std::path::PathBuf)> {
        let plugins = &self.0.plugins;
        (plugins.of_kind("skill"))
            .filter_map(|offer| {
                let dir = plugins.skill_dir(&offer.plugin, &offer.id)?;
                Some((offer.plugin.clone(), offer.id.clone(), dir))
            })
            .collect()
    }

    /// 用着的插件自带的 MCP 服务。
    pub fn mcp_offers(&self) -> Vec<Offered> {
        let plugins = &self.0.plugins;
        (plugins.of_kind("mcp"))
            .filter(|offer| matches!(offer.what, What::Mcp { .. }))
            .filter_map(|offer| plugins.mcp_offer(&offer.plugin, &offer.id, offer.shown()))
            .collect()
    }
}
