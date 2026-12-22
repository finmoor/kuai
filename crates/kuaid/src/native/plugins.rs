//! 插件管理：有哪些 agent 实现、谁做哪一组、起进程、握手、心跳、时限。
//!
//! 两种来源走同一套消息：
//!
//! - 编进来的官方几家（[`BUILTIN`]）：kuaid 用自己这个文件另起进程（`kuaid agent-impl <名字>`），不用确认。
//! - 另装的（`~/.kuai/plugins/<名字>/`，见 [`super::installed`]）：照清单里的 `run` 起，确认过、启用着的
//!   才起。开发模式的直接运行登记的那个目录，文件变了下次用到时重起，收发的消息记下来
//!   （[`super::trace`]）。
//!
//! 同一家程序的一个组有几个能做时怎么选见 [`Plugins::pick`]。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use fr_core::form;
use fr_core::i18n::tr;
use fr_core::plugins as api;
use fr_core::tf;
use fr_plugin::manifest::{Group, HostsDef, Manifest, Os, fits};
use fr_plugin::proto::{Initialize, Initialized, Lanes};
use fr_plugin::rpc::{Incoming, Peer, RpcError};
use fr_plugin::serve::Agent;
use fr_plugin::version::Version;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::installed::{Installed, Picked};
use super::trace::{Seen, Sent, Trace};

/// 编进来的一家：清单，和它怎么服务。
struct Builtin {
    manifest: &'static str,
    serve: fn(),
    /// 进程里起一个（测试用：测试程序不能把自己当插件起）
    #[cfg_attr(not(test), allow(dead_code))]
    agent: fn() -> Arc<dyn Agent>,
}

const BUILTIN: &[Builtin] = &[
    Builtin {
        manifest: agent_claude::MANIFEST,
        serve: agent_claude::serve,
        agent: || agent_claude::Claude::new(),
    },
    Builtin {
        manifest: agent_codex::MANIFEST,
        serve: agent_codex::serve,
        agent: || agent_codex::Codex::new(),
    },
    Builtin {
        manifest: agent_opencode::MANIFEST,
        serve: agent_opencode::serve,
        agent: || agent_opencode::OpenCode::new(),
    },
    Builtin {
        manifest: plugin_office::MANIFEST,
        serve: plugin_office::serve,
        agent: || plugin_office::Office::new(),
    },
    Builtin {
        manifest: plugin_notify::MANIFEST,
        serve: plugin_notify::serve,
        agent: || plugin_notify::Notify::new(),
    },
    Builtin {
        manifest: plugin_triggers::MANIFEST,
        serve: plugin_triggers::serve,
        agent: || plugin_triggers::Triggers::new(),
    },
];

/// 握手最多等多久。磁盘慢的电脑头一次载入 Node.js 就要十来秒
pub const HANDSHAKE: Duration = Duration::from_secs(30);
/// 关了标准输入等它自己退的时间，过了就结束它
const LEAVE: Duration = Duration::from_millis(500);
/// 心跳：隔这么久一次，连着这么多次没回算没了
pub const BEAT: Duration = Duration::from_secs(10);
const MISSED: u64 = 3;
/// 没人用了这么久就结束进程
const IDLE: Duration = Duration::from_secs(600);
/// 起不来、被换掉的那家过这么久再试；这期间同一个组不再自动换
const DOWN: Duration = Duration::from_secs(3600);
/// 另装的、正起着的插件，隔这么多次心跳看一眼它的目录变没变
const RECHECK: u64 = 6;
/// 边做边写的（`files.get`）这么久没动静就不等了
const STALL: Duration = Duration::from_secs(30);
/// 各个插件的设置存在哪（`~/.kuai` 下）
const SETTINGS: &str = "plugin-settings.json";
/// 没起来的插件，自己要起它的（要一直跑着的、挂着触发器的）过这么久再试
const RETRY: Duration = Duration::from_secs(300);

/// `kuaid agent-impl <名字>`：当这一家的插件进程，在标准输入输出上服务到读到头。
pub fn serve(name: &str) -> anyhow::Result<()> {
    // 起自己那家程序问（能选什么、额度）的照 kuaid 开终端那样起；设了代理的带上
    crate::proxy::init(
        crate::workspaces::Workspaces::default_file()
            .path()
            .to_path_buf(),
    );
    fr_plugin::run::set_runner(fr_plugin::run::Runner {
        spawn: spawn_program,
        text: crate::launch_env::text_of,
        noise: crate::launch_env::noise,
    });
    for builtin in BUILTIN {
        if Manifest::parse(builtin.manifest).is_ok_and(|manifest| manifest.name == name) {
            (builtin.serve)();
            return Ok(());
        }
    }
    anyhow::bail!("没有这个 agent 实现：{name}")
}

/// 插件进程里起它那家程序（[`fr_plugin::run`]）：照预设的命令（空的是程序自己的名字），在主目录里。
fn spawn_program(
    launch: &fr_plugin::run::Launch,
) -> Result<(Arc<fr_core::exec::Tree>, fr_core::exec::Pipes), String> {
    let ctx = launch.ctx;
    let bin = fr_core::program::Program::by_id(&ctx.program).map_or("", |program| program.bin());
    let command = match ctx.command.trim() {
        "" => bin,
        command => command,
    };
    let cwd = match ctx.cwd.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.cwd.clone(),
    };
    let env: Vec<(&str, String)> = (launch.env.iter())
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    let cwd = std::path::Path::new(&cwd);
    crate::launch_env::spawn(command, launch.args, cwd, launch.drop_env, &env)
        .map_err(|err| format!("{err:#}"))
}

/// 一个请求最多等多久（从交给插件算起）。
pub fn limit(method: &str, params: &Value) -> Duration {
    Duration::from_secs(match method {
        "view" | "links" => 1,
        "records.read" if params["mode"] == "open" => 60,
        "locate" | "records.read" | "session.open" | "files.list" | "files.stat" => 10,
        "notify.send" | "events.push" | "trigger.watch" | "trigger.unwatch" => 30,
        // 要起一次程序问
        "caps" | "quota" => 100,
        _ => 60,
    })
}

/// 这台主机上另有的（[`Plugins::hosted`]），照装着的插件最近一次算的：随会话列表推给各端。
static HOSTED: Mutex<Option<fr_core::program::Hosted>> = Mutex::new(None);
/// 这台主机的标识：各端按它记是哪台主机报的
static MACHINE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_machine(machine: &str) {
    let _ = MACHINE.set(machine.to_string());
}

/// 会话列表里顺带推的一项：主机上另有的 AI 程序、哪些程序能开成对话。插件变了它跟着变，连着的各端
/// 不用重连就知道。没读过插件的（单元测试）没有。
pub fn hosted_item() -> Option<crate::events::Item> {
    let hosted = HOSTED.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let hosted = fr_core::program::Hosted {
        machine: MACHINE.get().cloned().unwrap_or_default(),
        ..hosted
    };
    Some(crate::events::Item {
        kind: "programs",
        id: "host".into(),
        mark: None,
        data: serde_json::to_value(hosted).unwrap_or_default(),
    })
}

/// 能用的插件带来的程序（程序表里没有的）：「AI 程序」里也列。
pub fn hosted_programs() -> Vec<fr_core::program::Program> {
    let hosted = HOSTED.lock().unwrap_or_else(|e| e.into_inner());
    (hosted.iter())
        .flat_map(|hosted| hosted.extra.iter())
        .filter_map(|def| fr_core::program::Program::by_id(&def.id))
        .collect()
}

/// 插件自己带的程序的编号：`<插件名>/<程序名>`，整个是一个词。
fn program_id(plugin: &str, program: &str) -> String {
    format!("{plugin}/{program}")
}

/// 清单里带来的各样的名字：通知渠道、触发器、通知类型、导出格式、命令、能当目录打开的文件。
fn channel_names(manifest: &Manifest) -> Vec<String> {
    (manifest.notify.iter().chain(&manifest.trigger))
        .map(|channel| channel.shown().to_string())
        .chain((manifest.notice.iter()).map(|notice| notice.shown().to_string()))
        .chain(
            manifest
                .export
                .iter()
                .map(|format| format.shown().to_string()),
        )
        .chain(
            manifest
                .command
                .iter()
                .map(|command| command.shown().to_string()),
        )
        .chain(manifest.files.iter().map(|files| files.shown().to_string()))
        .chain(manifest.hosts.iter().map(|hosts| hosts.shown().to_string()))
        .collect()
}

/// `channel_names` 里有哪几类。
fn kinds(manifest: &Manifest) -> Vec<String> {
    [
        ("notify", manifest.notify.is_empty()),
        ("notice", manifest.notice.is_empty()),
        ("trigger", manifest.trigger.is_empty()),
        ("export", manifest.export.is_empty()),
        ("command", manifest.command.is_empty()),
        ("files", manifest.files.is_empty()),
        ("hosts", manifest.hosts.is_empty()),
    ]
    .into_iter()
    .filter(|(_, none)| !none)
    .map(|(kind, _)| kind.to_string())
    .collect()
}

/// 清单里写的能预览的文件：扩展名，小写、不带点。
fn extensions(manifest: &Manifest) -> Vec<String> {
    let mut all: Vec<String> = (manifest.preview.iter())
        .flat_map(|preview| preview.extensions.iter())
        .map(|extension| extension.trim_start_matches('.').to_lowercase())
        .filter(|extension| !extension.is_empty())
        .collect();
    all.dedup();
    all
}

/// 清单里带着程序定义（`[program]`）、`for` 写的就是这家的：换成完整的编号。
fn own_program(mut manifest: Manifest) -> Manifest {
    if let (Some(def), Some(agent)) = (&manifest.program, &mut manifest.agent)
        && agent.program == def.id
    {
        agent.program = program_id(&manifest.name, &def.id);
    }
    manifest
}

/// 清单里带来的，给人看的两栏：做哪家程序（或哪一类）、提供什么（[`api::Plugin::shown`]）。
pub fn provides(manifest: &Manifest) -> (String, String) {
    let agent = manifest.agent.as_ref();
    let shown = api::Plugin {
        program: agent.map_or(String::new(), |agent| agent.program.clone()),
        // 自己带定义的程序写它的名字
        program_name: (manifest.program.as_ref())
            .filter(|def| agent.is_some_and(|agent| agent.program == def.id))
            .map(|def| def.name.clone())
            .unwrap_or_default(),
        groups: (agent.iter().flat_map(|agent| &agent.groups))
            .map(|def| def.id.id().to_string())
            .collect(),
        previews: extensions(manifest),
        channels: channel_names(manifest),
        kinds: kinds(manifest),
        ..api::Plugin::default()
    };
    shown.shown()
}

/// 从哪来的。
enum Origin {
    /// 编进来的
    Builtin {
        #[cfg_attr(not(test), allow(dead_code))]
        agent: fn() -> Arc<dyn Agent>,
    },
    /// 另装的：装在哪个目录；`dev` 是开发模式（直接运行那个目录）
    Installed { dir: PathBuf, dev: bool },
}

struct Known {
    manifest: Arc<Manifest>,
    origin: Origin,
    /// 能起：编进来的，或确认过、启用着的。不能起的也留着：指定了它的组不落到别家
    usable: bool,
}

impl Known {
    fn does(&self, program: &str) -> bool {
        (self.manifest.agent.as_ref()).is_some_and(|agent| agent.program == program)
    }

    /// 清单里写了做这个组（不看版本），系统对得上。
    fn declares(&self, group: Group) -> bool {
        (self.manifest.agent.as_ref()).is_some_and(|agent| {
            (agent.groups.iter())
                .any(|def| def.id == group && (def.os.is_empty() || def.os.contains(&Os::here())))
        })
    }
}

pub struct Plugins {
    builtin: Vec<Arc<Known>>,
    store: Installed,
    /// 编进来的在前，另装的照装的先后
    known: RwLock<Vec<Arc<Known>>>,
    /// 各家程序指定了谁（程序的编号 → 整家的、各组的）
    picks: RwLock<BTreeMap<String, Picked>>,
    running: Mutex<HashMap<String, Arc<Running>>>,
    /// 起、停一个插件时拿它的那一把：同一个插件同时只起一次，别的插件不用等。先拿它再拿 `running`
    starting: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// 各个插件的设置现在填的（带密码类的），存在 `settings_file`（只有自己能读）
    settings: Mutex<BTreeMap<String, form::Values>>,
    settings_file: Mutex<Option<PathBuf>>,
    /// 上次没起来的、什么时候：要一直跑着的、有任务挂着触发器的过 [`RETRY`] 再试（[`Plugins::resting`]）
    failed_at: Mutex<HashMap<String, Instant>>,
    /// 自动选的那家起不来、换了下一家的：（程序，组）→ 起不来的那个、什么时候换的。过了 [`DOWN`] 再试它；
    /// 这期间新选的那家也起不来就不再换（免得来回跳）
    down: Mutex<HashMap<(String, Group), (String, Instant)>>,
    /// 心跳了几次
    beats: AtomicU64,
    /// 都停了（[`Plugins::stop_all`]），不再起新的
    closing: AtomicBool,
}

impl Default for Plugins {
    fn default() -> Plugins {
        let builtin: Vec<Arc<Known>> = (BUILTIN.iter())
            .filter_map(|builtin| match Manifest::parse(builtin.manifest) {
                Ok(manifest) => Some(Arc::new(Known {
                    manifest: Arc::new(manifest),
                    origin: Origin::Builtin {
                        agent: builtin.agent,
                    },
                    usable: true,
                })),
                Err(err) => {
                    crate::daemon::log(&format!("编进来的 agent 实现的清单读不了：{err}"));
                    None
                }
            })
            .collect();
        Plugins {
            known: RwLock::new(builtin.clone()),
            builtin,
            store: Installed::default(),
            picks: RwLock::default(),
            running: Mutex::new(HashMap::new()),
            starting: Mutex::default(),
            settings: Mutex::default(),
            settings_file: Mutex::default(),
            failed_at: Mutex::default(),
            down: Mutex::new(HashMap::new()),
            beats: AtomicU64::new(0),
            closing: AtomicBool::new(false),
        }
    }
}

impl Plugins {
    /// 读另装的插件和记下的选择（`root` 是 `~/.kuai`）。
    pub fn load(&self, root: PathBuf) {
        let file = root.join(SETTINGS);
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = crate::private::load(&file);
        *self.settings_file.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
        self.store.load(root);
        self.refresh();
    }

    /// 一个插件的设置现在填的：只给清单里声明了的那几样。
    fn settings_of(&self, manifest: &Manifest) -> form::Values {
        let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let kept = settings.get(&manifest.name).cloned().unwrap_or_default();
        form::declared(&manifest.settings, &kept)
    }

    fn save_settings(&self, settings: &BTreeMap<String, form::Values>) -> Result<(), String> {
        let file = self.settings_file.lock().unwrap_or_else(|e| e.into_inner());
        match file.as_ref() {
            Some(file) => {
                crate::private::save(file, Some(settings)).map_err(|err| format!("{err:#}"))
            }
            None => Ok(()),
        }
    }

    /// `plugin.configure`：填一个插件的设置。存下后停掉它，下次用到照新的起。
    pub fn configure(&self, name: &str, values: &form::Values) -> Result<(), String> {
        let known = (self.known().into_iter())
            .find(|known| known.manifest.name == name)
            .ok_or_else(|| tf!("插件「{name}」未安装", name = name))?;
        let fields = &known.manifest.settings;
        if fields.is_empty() {
            return Err(tf!("插件「{name}」没有设置", name = name));
        }
        {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            let kept = settings.get(name).cloned().unwrap_or_default();
            let merged = form::merge(fields, &kept, values);
            form::check(fields, &merged)?;
            settings.insert(name.to_string(), merged);
            self.save_settings(&settings)?;
        }
        self.halt(name);
        self.retry(name);
        Ok(())
    }

    /// 改过设置、换了一份、重新启用：之前起不来的不算了，下次用到就试。
    fn retry(&self, name: &str) {
        self.failed_at().remove(name);
        (self.down.lock().unwrap_or_else(|e| e.into_inner())).retain(|_, (one, _)| one != name);
    }

    fn failed_at(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.failed_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 刚才没起来，还没到再试的时候。自己要起它的（心跳时）先问这个，用户用到时照样马上试。
    pub fn resting(&self, name: &str) -> bool {
        (self.failed_at().get(name)).is_some_and(|at| at.elapsed() < RETRY)
    }

    /// 照盘上现在的重列一遍；不能用了的（停用、卸了、文件变了）结束它的进程。
    fn refresh(&self) {
        let mut known = self.builtin.clone();
        for found in self.store.all() {
            let Ok(manifest) = found.manifest else {
                continue;
            };
            // 和编进来的同名的装不进来（见 `add`）；手放进目录里的不认
            if known.iter().any(|one| one.manifest.name == manifest.name) {
                continue;
            }
            known.push(Arc::new(Known {
                manifest: Arc::new(own_program(manifest)),
                origin: Origin::Installed {
                    dir: found.dir,
                    dev: found.dev,
                },
                usable: found.state == api::State::Enabled,
            }));
        }
        let usable: HashSet<String> = (known.iter())
            .filter(|one| one.usable)
            .map(|one| one.manifest.name.clone())
            .collect();
        *self.known.write().unwrap_or_else(|e| e.into_inner()) = known;
        *self.picks.write().unwrap_or_else(|e| e.into_inner()) = self.store.picks();
        // 插件带来的程序、哪些程序能开成对话：这个进程自己先认得，握手时报给各端。单元测试里不记：
        // 记下的是整个进程的，别的测试会多看到一家程序
        if !cfg!(test) {
            let hosted = self.hosted();
            fr_core::program::hosted("", &hosted);
            *HOSTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(hosted);
        }
        let gone: Vec<Arc<Running>> = {
            let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            (running.extract_if(|name, _| !usable.contains(name)))
                .map(|(_, plugin)| plugin)
                .collect()
        };
        for plugin in gone {
            plugin.stop();
        }
    }

    fn known(&self) -> Vec<Arc<Known>> {
        self.known.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 这台主机上另有的（握手时报给各端）：能用的插件带来的程序，有插件做会话组、额度组的各家程序。
    pub fn hosted(&self) -> fr_core::program::Hosted {
        let known = self.known();
        let usable = || known.iter().filter(|one| one.usable);
        let extra = usable()
            .filter_map(|one| {
                let def = one.manifest.program.as_ref()?;
                Some(fr_core::program::Defined {
                    id: program_id(&one.manifest.name, &def.id),
                    name: def.name.clone(),
                    bins: def.bins.clone(),
                    wait: def.wait,
                    resume: def.resume.clone(),
                    setup: def.setup.clone(),
                    args: def.args.clone(),
                    config: def.config.clone(),
                })
            })
            .collect();
        let mut chats: Vec<String> = usable()
            .filter(|one| one.declares(Group::Session))
            .filter_map(|one| Some(one.manifest.agent.as_ref()?.program.clone()))
            .collect();
        chats.sort();
        chats.dedup();
        let mut quotas: Vec<String> = usable()
            .filter(|one| one.declares(Group::Quota))
            .filter_map(|one| Some(one.manifest.agent.as_ref()?.program.clone()))
            .collect();
        quotas.sort();
        quotas.dedup();
        let mut previews: Vec<String> =
            usable().flat_map(|one| extensions(&one.manifest)).collect();
        previews.sort();
        previews.dedup();
        let mut archives: Vec<String> =
            (self.archives().into_iter()).map(|(.., end)| end).collect();
        archives.sort();
        archives.dedup();
        fr_core::program::Hosted {
            archives,
            machine: String::new(),
            extra,
            chats,
            quotas,
            previews,
            commands: self.commands_with(|command| match command.name.is_empty() {
                true => &command.id,
                false => &command.name,
            }),
        }
    }

    /// 能用的插件带来的通知渠道。
    pub fn channels(&self) -> Vec<fr_core::notice::Channel> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| {
                one.manifest
                    .notify
                    .iter()
                    .map(|channel| fr_core::notice::Channel {
                        plugin: one.manifest.name.clone(),
                        id: channel.id.clone(),
                        name: channel.shown().to_string(),
                        builtin: matches!(one.origin, Origin::Builtin { .. }),
                        fields: channel.fields.clone(),
                    })
            })
            .collect()
    }

    /// 现在有哪几种通知类型：内置的，和能用的插件声明的。
    pub fn notice_kinds(&self) -> Vec<fr_core::notice::KindDef> {
        let mut all = fr_core::notice::builtin_kinds();
        for one in self.known().iter().filter(|one| one.usable) {
            let plugin = &one.manifest.name;
            all.extend(
                (one.manifest.notice.iter()).map(|notice| fr_core::notice::KindDef {
                    id: format!("{plugin}/{}", notice.id),
                    name: notice.shown().to_string(),
                    plugin: plugin.clone(),
                    default: notice.default,
                }),
            );
        }
        all
    }

    /// 能用的插件带来的命令。
    pub fn commands(&self) -> Vec<api::Command> {
        self.commands_with(|command| command.shown())
    }

    fn commands_with(
        &self,
        name: impl Fn(&fr_plugin::manifest::CommandDef) -> &str,
    ) -> Vec<api::Command> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| {
                one.manifest.command.iter().map(|command| api::Command {
                    plugin: one.manifest.name.clone(),
                    id: command.id.clone(),
                    name: name(command).to_string(),
                    name_en: command.name_en.clone(),
                    wheres: command.wheres.clone(),
                })
            })
            .collect()
    }

    /// 能用的插件带来的导出格式：插件、清单里的那一条。
    pub fn exports(&self) -> Vec<(String, fr_plugin::manifest::Export)> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| {
                (one.manifest.export.iter())
                    .map(|format| (one.manifest.name.clone(), format.clone()))
            })
            .collect()
    }

    /// 能用的插件带来的触发器。
    pub fn triggers(&self) -> Vec<fr_core::tasks::TriggerKind> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| {
                one.manifest
                    .trigger
                    .iter()
                    .map(|trigger| fr_core::tasks::TriggerKind {
                        plugin: one.manifest.name.clone(),
                        id: trigger.id.clone(),
                        name: trigger.shown().to_string(),
                        fields: trigger.fields.clone(),
                    })
            })
            .collect()
    }

    /// 起着的那个插件；没起着是 None，不去起它。
    pub fn up(&self, name: &str) -> Option<Arc<Running>> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        running.get(name).filter(|found| found.alive()).cloned()
    }

    /// 这个插件现在起着的是哪一个进程；没起着是 None。
    pub fn instance(&self, name: &str) -> Option<u64> {
        self.up(name).map(|found| found.instance)
    }

    /// 各个插件问 kuaid 的（`host.*`），等着答。
    pub fn take_asks(&self) -> Vec<Asked> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        (running.iter())
            .flat_map(|(name, found)| {
                let asks = std::mem::take(
                    &mut *found.inbox.asks.lock().unwrap_or_else(|e| e.into_inner()),
                );
                asks.into_iter().map(|(id, method, params)| Asked {
                    plugin: name.clone(),
                    method,
                    params,
                    id,
                    running: found.clone(),
                })
            })
            .collect()
    }

    /// 各个插件报的该运行了的触发器：插件、`key`、原因。
    pub fn take_fired(&self) -> Vec<(String, String, String)> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        (running.iter())
            .flat_map(|(name, found)| {
                (found.take_fired().into_iter()).map(|(key, summary)| (name.clone(), key, summary))
            })
            .collect()
    }

    /// 订阅了这一类事的插件（能用的）。
    pub fn subscribers(&self, kind: &str) -> Vec<String> {
        (self.known().iter())
            .filter(|one| one.usable)
            .filter(|one| one.manifest.events.subscribe.iter().any(|id| id == kind))
            .map(|one| one.manifest.name.clone())
            .collect()
    }

    /// 这个插件现在订阅着事（能用、清单里写了）。
    pub fn subscribes(&self, name: &str) -> bool {
        (self.known().iter()).any(|one| {
            one.usable && one.manifest.name == name && !one.manifest.events.subscribe.is_empty()
        })
    }

    /// 扩展名是 `extension` 的文件由谁预览：编进来的在前，另装的照装的先后。没有人做是 None。
    pub fn previewer(&self, extension: &str) -> Option<String> {
        let extension = extension.to_lowercase();
        (self.known().iter())
            .find(|one| one.usable && extensions(&one.manifest).contains(&extension))
            .map(|one| one.manifest.name.clone())
    }

    /// 能用的插件带来的主机来源：插件、清单里写的。
    pub fn host_sources(&self) -> Vec<(String, HostsDef)> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| {
                one.manifest
                    .hosts
                    .iter()
                    .map(|def| (&one.manifest.name, def))
            })
            .filter(|(_, def)| fits(&def.os))
            .map(|(name, def)| (name.clone(), def.clone()))
            .collect()
    }

    /// 能当目录打开的文件：插件、清单里的编号、后缀。编进来的在前，另装的照装的先后。
    pub fn archives(&self) -> Vec<(String, String, String)> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| {
                let plugin = &one.manifest.name;
                (one.manifest.files.iter())
                    .filter(|files| fits(&files.os))
                    .flat_map(|files| files.suffixes().map(|end| (files.id.clone(), end)))
                    .map(|(id, end)| (plugin.clone(), id, end))
            })
            .collect()
    }

    /// 程序 `program` 的 `group` 这一组，在这个版本上由谁做。没有人做是 None。
    ///
    /// 指定过的（这一组单独指定的，没有就看整家指定的）就是它：它做这个组但这个版本罩不住、现在不能
    /// 用（文件变了等重新确认）时这一组没人做，不落到别家；它根本不做这个组的照自动。自动：编进来的
    /// 在前，另装的照装的先后，取第一个罩得住这个版本的。
    pub fn pick(
        &self,
        program: &str,
        group: Group,
        version: Option<&Version>,
    ) -> Option<Arc<Manifest>> {
        let known = self.known();
        let covers = |one: &Known| one.manifest.group(group, version, Os::here()).is_some();
        if let Some(name) = self.picked(program, group)
            && let Some(one) = (known.iter()).find(|one| one.manifest.name == name)
            && one.does(program)
            && one.declares(group)
        {
            return (one.usable && covers(one)).then(|| one.manifest.clone());
        }
        let down = self.down_now(program, group);
        (known.iter())
            .find(|one| {
                one.usable
                    && one.does(program)
                    && covers(one)
                    && down.as_deref() != Some(one.manifest.name.as_str())
            })
            .map(|one| one.manifest.clone())
    }

    /// 这一组在这个版本上现在有没有人做，另外还有没有别的插件能做（「更换提供方」有没有得换）。
    pub fn standby(&self, program: &str, group: Group, version: Option<&Version>) -> (bool, bool) {
        let now = self.pick(program, group, version);
        let other = (self.known().iter()).any(|one| {
            one.usable
                && one.does(program)
                && one.manifest.group(group, version, Os::here()).is_some()
                && (now.as_ref()).is_none_or(|now| now.name != one.manifest.name)
        });
        (now.is_some(), other)
    }

    /// 随 Kuai 提供的那几个里有没有 `name`。
    pub fn is_builtin(&self, name: &str) -> bool {
        self.builtin.iter().any(|one| one.manifest.name == name)
    }

    /// 这一组里现在被跳过的那家（起不来、已经换了下一家，还没到再试的时候）。
    fn down_now(&self, program: &str, group: Group) -> Option<String> {
        let down = self.down.lock().unwrap_or_else(|e| e.into_inner());
        (down.get(&(program.to_string(), group)))
            .filter(|(_, at)| at.elapsed() < DOWN)
            .map(|(name, _)| name.clone())
    }

    /// 自动选的 `name` 起不来：这一组还有别的候选就换下一家，返回 true。指定的不换；[`DOWN`] 里已经换过
    /// 一次的不再换。
    pub fn failed(
        &self,
        program: &str,
        group: Group,
        name: &str,
        version: Option<&Version>,
    ) -> bool {
        if self.picked(program, group).is_some() {
            return false;
        }
        let known = self.known();
        let other = known.iter().any(|one| {
            one.usable
                && one.does(program)
                && one.manifest.name != name
                && one.manifest.group(group, version, Os::here()).is_some()
        });
        let mut down = self.down.lock().unwrap_or_else(|e| e.into_inner());
        let key = (program.to_string(), group);
        let recent = down.get(&key).is_some_and(|(_, at)| at.elapsed() < DOWN);
        if !other || recent {
            return false;
        }
        crate::daemon::log(&format!(
            "{program} 的{}：{name} 起不来，换下一家",
            api::group_label(group.id())
        ));
        down.insert(key, (name.to_string(), Instant::now()));
        true
    }

    /// 这一组指定了谁：单独指定的，没有就是整家指定的。
    fn picked(&self, program: &str, group: Group) -> Option<String> {
        let picks = self.picks.read().unwrap_or_else(|e| e.into_inner());
        let picked = picks.get(program)?;
        (picked.groups.get(group.id()))
            .or(Some(&picked.all).filter(|all| !all.is_empty()))
            .cloned()
    }

    /// 这家程序有没有人做（不看版本）：要不要去认它的进程。
    pub fn knows(&self, program: &str) -> bool {
        (self.known().iter()).any(|known| known.usable && known.does(program))
    }

    /// 起、停 `name` 时拿的那一把（[`Plugins::starting`]）。
    fn start_lock(&self, name: &str) -> Arc<Mutex<()>> {
        let mut starting = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        starting.entry(name.to_string()).or_default().clone()
    }

    /// 起着的那个插件；没起、没了就起一个。握手最多等 [`HANDSHAKE`]，这期间不占着别的插件。
    pub fn get(&self, name: &str) -> Result<Arc<Running>, RpcError> {
        let closing = || both(|| tr("kuaid 正在更新。请稍后重试。").to_string());
        if self.closing() {
            return Err(closing());
        }
        let lock = || self.running.lock().unwrap_or_else(|e| e.into_inner());
        let alive = || lock().get(name).filter(|found| found.alive()).cloned();
        let old = match alive() {
            // 开发模式的：目录变了，照新的代码重起
            Some(found) if found.outdated(&self.store, name) => Some(found.instance),
            Some(found) => {
                found.touch();
                return Ok(found);
            }
            None => None,
        };
        let starting = self.start_lock(name);
        let _starting = starting.lock().unwrap_or_else(|e| e.into_inner());
        // 等的时候别人把它起来了就用那一个
        match alive() {
            Some(found) if Some(found.instance) == old => {
                crate::daemon::log(&format!("插件 {name} 的文件变了，重新起它"));
                lock().remove(name);
                found.stop();
                self.refresh();
            }
            Some(found) => {
                found.touch();
                return Ok(found);
            }
            None => {}
        }
        let known = (self.known().into_iter())
            .find(|known| known.usable && known.manifest.name == name)
            .ok_or_else(|| both(|| tf!("插件「{name}」未安装或未启用", name)))?;
        let mut start = Start {
            data: self.store.data_dir(name),
            settings: form::filled(&known.manifest.settings, &self.settings_of(&known.manifest)),
            ..Start::default()
        };
        if let Origin::Installed { dev, .. } = known.origin {
            // 还是确认过的那一份才起
            if let Err(err) = self.store.usable(name) {
                self.refresh();
                return Err(RpcError::other(err));
            }
            start.path = search_path();
            start.stamp = (dev.then(|| self.store.dev_stamp(name)).flatten()).unwrap_or_default();
            start.trace = dev;
        }
        let started = Running::start(&known, start).inspect_err(|_| {
            self.failed_at().insert(name.to_string(), Instant::now());
        })?;
        self.failed_at().remove(name);
        let mut running = lock();
        // 起的这一阵里都停了
        if self.closing() {
            drop(running);
            started.stop();
            return Err(closing());
        }
        // 起的这一阵里停用了、卸了
        if !(self.known().iter()).any(|one| one.usable && one.manifest.name == name) {
            drop(running);
            started.stop();
            return Err(both(|| tf!("插件「{name}」未安装或未启用", name)));
        }
        running.insert(name.to_string(), started.clone());
        Ok(started)
    }

    // ---------- 装、确认、选（`plugin.*`） ----------

    /// `plugin.list`：装着哪些、各家程序的各组由谁做。顺带照盘上现在的重列一遍（文件变了的停下来）。
    pub fn list(&self) -> api::Plugins {
        self.refresh();
        let known = self.known();
        let groups = |manifest: &Manifest| -> Vec<String> {
            (manifest.agent.iter())
                .flat_map(|agent| agent.groups.iter())
                .map(|def| def.id.id().to_string())
                .collect()
        };
        let program = |manifest: &Manifest| {
            (manifest.agent.as_ref()).map_or(String::new(), |agent| agent.program.clone())
        };
        let mut plugins: Vec<api::Plugin> = (self.builtin.iter())
            .map(|one| api::Plugin {
                name: one.manifest.name.clone(),
                version: one.manifest.version.clone(),
                builtin: true,
                program: program(&one.manifest),
                groups: groups(&one.manifest),
                previews: extensions(&one.manifest),
                channels: channel_names(&one.manifest),
                kinds: kinds(&one.manifest),
                resident: one.manifest.resident,
                ..self.settings_shown(&one.manifest)
            })
            .collect();
        for found in self.store.all() {
            let manifest = found.manifest.clone().ok().map(own_program);
            let manifest = manifest.as_ref();
            let shown = manifest
                .map(|one| self.settings_shown(one))
                .unwrap_or_default();
            let taken = self
                .builtin
                .iter()
                .any(|one| one.manifest.name == found.name);
            plugins.push(api::Plugin {
                name: found.name.clone(),
                version: manifest.map_or(String::new(), |one| one.version.clone()),
                builtin: false,
                state: match taken {
                    true => api::State::Broken,
                    false => found.state,
                },
                note: match taken {
                    true => tr("与随 Kuai 提供的插件同名").to_string(),
                    false => found.note.clone(),
                },
                dev: found.dev,
                newer: found.newer.clone(),
                unchecked: found.unchecked,
                data: self.store.data_size(&found.name),
                source: found.source.clone(),
                dir: crate::dirs::shown(&found.dir.to_string_lossy()),
                digest: found.digest.clone(),
                program: manifest.map_or(String::new(), program),
                program_name: manifest
                    .and_then(|one| {
                        let def = one.program.as_ref()?;
                        (program(one) == program_id(&one.name, &def.id)).then(|| def.name.clone())
                    })
                    .unwrap_or_default(),
                groups: manifest.map_or(Vec::new(), groups),
                previews: manifest.map_or(Vec::new(), extensions),
                channels: manifest.map_or(Vec::new(), channel_names),
                kinds: manifest.map_or(Vec::new(), kinds),
                resident: manifest.is_some_and(|one| one.resident),
                settings: shown.settings,
                values: shown.values,
                set: shown.set,
                run: manifest.map_or(Vec::new(), |one| one.run.clone()),
                needs: manifest.map_or(String::new(), |one| one.needs.clone()),
            });
        }
        // 有人做的各家程序：程序表里的在前
        let mut programs: Vec<String> = Vec::new();
        for id in (fr_core::program::Program::all().map(|program| program.id.to_string()))
            .chain(known.iter().map(|one| program(&one.manifest)))
        {
            let done = known.iter().any(|one| one.usable && one.does(&id));
            if done && !programs.contains(&id) {
                programs.push(id);
            }
        }
        let picks = self.picks.read().unwrap_or_else(|e| e.into_inner()).clone();
        let programs = (programs.into_iter())
            .map(|id| {
                let picked = picks.get(&id).cloned().unwrap_or_default();
                let groups = (Group::ALL.iter())
                    .filter_map(|group| {
                        let candidates: Vec<String> = (known.iter())
                            .filter(|one| one.usable && one.does(&id) && one.declares(*group))
                            .map(|one| one.manifest.name.clone())
                            .collect();
                        let pick = picked.groups.get(group.id()).cloned().unwrap_or_default();
                        (!candidates.is_empty() || !pick.is_empty()).then(|| api::GroupImpl {
                            group: group.id().to_string(),
                            by: (self.pick(&id, *group, None))
                                .map_or(String::new(), |manifest| manifest.name.clone()),
                            down: match pick.is_empty() && picked.all.is_empty() {
                                true => self.down_now(&id, *group).unwrap_or_default(),
                                false => String::new(),
                            },
                            pick,
                            candidates,
                        })
                    })
                    .collect();
                api::ProgramImpl {
                    program: id,
                    pick: picked.all,
                    groups,
                }
            })
            .collect();
        api::Plugins { plugins, programs }
    }

    /// 一个插件的设置给各端看的那几样（别的字段空着）。
    fn settings_shown(&self, manifest: &Manifest) -> api::Plugin {
        let (values, set) = form::public(&manifest.settings, &self.settings_of(manifest));
        api::Plugin {
            settings: manifest.settings.clone(),
            values,
            set,
            ..api::Plugin::default()
        }
    }

    /// 要一直跑着的（清单 `resident`）、能用而没起着的：起它。没起来的过 [`RETRY`] 再试。握手可能等
    /// 很久（[`HANDSHAKE`]），另起线程，不挡着调用的人。
    fn keep_residents(self: &Arc<Self>) {
        let wanted: Vec<String> = {
            let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            (self.known().iter())
                .filter(|one| one.usable && one.manifest.resident)
                .map(|one| one.manifest.name.clone())
                .filter(|name| !running.get(name).is_some_and(|found| found.alive()))
                .collect()
        };
        for name in wanted {
            if self.resting(&name) {
                continue;
            }
            // 先记上：起的这一阵里下一次心跳不再起一个
            self.failed_at().insert(name.clone(), Instant::now());
            let plugins = self.clone();
            let _ = std::thread::Builder::new()
                .name("plugin-resident".into())
                .spawn(move || {
                    if let Err(err) = plugins.get(&name) {
                        crate::daemon::log(&format!("常驻的插件没起来：{}", err.message));
                    }
                });
        }
    }

    /// `plugin.add`：装一个（目录或 git 地址）。装上是未确认的。`dev`：开发模式，不拷进来，直接运行那个
    /// 目录里的代码，不用确认。
    pub fn add(&self, source: &str, dev: bool) -> Result<String, String> {
        let name = match dev {
            true => self.store.add_dev(source),
            false => self.store.add(source),
        }?;
        if self.builtin.iter().any(|one| one.manifest.name == name) {
            let _ = self.store.remove(&name, false);
            return Err(tf!(
                "插件「{name}」与随 Kuai 提供的插件同名，无法安装",
                name = name.as_str()
            ));
        }
        self.refresh();
        Ok(name)
    }

    pub fn update(&self, name: &str) -> Result<(), String> {
        let done = self.store.update(name, &|| self.halt(name));
        self.retry(name);
        self.refresh();
        done
    }

    /// 看一遍各个另装的插件的来源里有没有新版（要联网，慢）。结果和上次不一样返回 true。
    pub fn check_updates(&self) -> bool {
        self.store.check_updates()
    }

    /// `plugin.export`：把一个另装的插件打成一份。
    pub fn export(&self, name: &str) -> Result<(api::Pack, Vec<u8>), String> {
        self.store.export(name)
    }

    /// `plugin.import`：装一份打好的。装上是未确认的。
    pub fn import(&self, pack: &api::Pack, bytes: &[u8]) -> Result<String, String> {
        if self
            .builtin
            .iter()
            .any(|one| one.manifest.name == pack.name)
        {
            return Err(tf!(
                "插件「{name}」与随 Kuai 提供的插件同名，无法安装",
                name = pack.name.as_str()
            ));
        }
        let name = self.store.import(pack, bytes)?;
        self.refresh();
        Ok(name)
    }

    /// `data`：它保存的数据、填的设置（里面有口令、令牌）一起删。
    pub fn remove(&self, name: &str, data: bool) -> Result<(), String> {
        self.halt(name);
        let done = self.store.remove(name, data);
        if done.is_ok() && data {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            if settings.remove(name).is_some() {
                self.save_settings(&settings)?;
            }
        }
        self.retry(name);
        self.refresh();
        done
    }

    /// 停下它的进程：Windows 上运行着的，目录删不掉、改不了名，数据目录里它开着的文件也是。正在起的等它
    /// 起完再停。
    fn halt(&self, name: &str) {
        let starting = self.start_lock(name);
        let _starting = starting.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = (self.running.lock().unwrap_or_else(|e| e.into_inner())).remove(name);
        if let Some(stopped) = stopped {
            stopped.stop();
        }
    }

    pub fn enable(&self, name: &str, digest: &str) -> Result<(), String> {
        let done = self.store.enable(name, digest);
        self.retry(name);
        self.refresh();
        done
    }

    pub fn disable(&self, name: &str) -> Result<(), String> {
        let done = self.store.disable(name);
        self.refresh();
        done
    }

    /// `plugin.pick`：指定 `program` 整家（`group` 是空的）或其中一个组由 `plugin` 做，`plugin` 是空的改回
    /// 自动。指定的得是能用的、做这家（这一组）的。
    pub fn set_pick(&self, program: &str, group: &str, plugin: &str) -> Result<(), String> {
        let group_id = match group {
            "" => None,
            id => Some(
                (Group::ALL.iter().copied().find(|one| one.id() == id))
                    .ok_or_else(|| tf!("没有这个组：{group}", group = id))?,
            ),
        };
        if !plugin.is_empty() {
            let known = self.known();
            let one = (known.iter())
                .find(|one| one.usable && one.manifest.name == plugin)
                .ok_or_else(|| tf!("插件「{name}」未安装或未启用", name = plugin))?;
            if !one.does(program) || group_id.is_some_and(|group| !one.declares(group)) {
                return Err(tf!("插件「{name}」不提供这一项", name = plugin));
            }
        }
        self.store.pick(program, group, plugin);
        self.refresh();
        Ok(())
    }

    /// 心跳，顺带结束没人用的。隔 [`BEAT`] 调用一次；`used` 是有会话在用的插件。
    pub fn beat(self: &Arc<Self>, used: &HashSet<String>) {
        self.keep_residents();
        let residents: HashSet<String> = (self.known().iter())
            .filter(|one| one.usable && one.manifest.resident)
            .map(|one| one.manifest.name.clone())
            .collect();
        // 另装的、正起着的：隔一阵看一眼目录变没变，变了的停下来等重新确认
        if self.beats.fetch_add(1, Ordering::Relaxed) % RECHECK == RECHECK - 1 {
            let names: Vec<String> = {
                let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
                running.keys().cloned().collect()
            };
            let changed = (names.iter())
                .filter(|name| !self.builtin.iter().any(|one| one.manifest.name == **name))
                .any(|name| self.store.usable(name).is_err());
            if changed {
                self.refresh();
            }
        }
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let gone: Vec<Arc<Running>> = (running.extract_if(|name, plugin| {
            if used.contains(name) || residents.contains(name) {
                plugin.touch();
            }
            !plugin.alive() || plugin.idle() >= IDLE || !plugin.ping()
        }))
        .map(|(_, plugin)| plugin)
        .collect();
        drop(running);
        if !gone.is_empty() {
            // 卡住的要等一阵才结束：不挡着调用的人
            let _ = std::thread::Builder::new()
                .name("plugin-stop".into())
                .spawn(move || gone.iter().for_each(|plugin| plugin.stop()));
        }
    }

    /// 都停了、不再起新的：常驻进程要退出、换成新程序了，再起的没人等它退出。
    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// 没退出、没换成：又可以起了。
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn reopen(&self) {
        self.closing.store(false, Ordering::SeqCst);
    }

    /// 都停掉，等它们退出，之后不再起新的（[`Self::closing`]）。
    pub fn stop_all(&self) {
        // 先拦住再拿：正在起的要么已经在表里，要么起完看到不该起了
        self.closing.store(true, Ordering::SeqCst);
        let all: Vec<Arc<Running>> = {
            let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            running.drain().map(|(_, plugin)| plugin).collect()
        };
        // 先都关了标准输入再一个个等
        all.iter().for_each(|plugin| plugin.peer.close());
        all.iter().for_each(|plugin| plugin.stop());
    }
}

/// 一条道：同时最多放进去几个请求，多的排队。
struct Lane {
    free: Mutex<u32>,
    freed: Condvar,
}

impl Lane {
    fn new(size: u32) -> Lane {
        Lane {
            free: Mutex::new(size.max(1)),
            freed: Condvar::new(),
        }
    }

    fn enter(&self) {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
    }

    fn leave(&self) {
        *self.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.freed.notify_one();
    }
}

/// 另装的插件照登录 shell 的 PATH 找解释器（`node`、`python`）：开机时起的常驻进程自己的 PATH 里多半
/// 没有 nvm 这类装的。
fn search_path() -> Option<String> {
    // 单元测试里不问登录 shell
    if cfg!(test) {
        return None;
    }
    // 集成测试里插件要找到的是替身程序，不是这台机器上装的
    #[cfg(debug_assertions)]
    if let Ok(path) = std::env::var("FR_TEST_PATH") {
        return Some(path);
    }
    let env = crate::launch_env::Env::for_command("");
    env.get("PATH").map(str::to_string)
}

/// 命令 `name` 在 `path` 的哪个目录里。Windows 上没写扩展名的试几个。
fn find_in(path: &str, name: &str) -> Option<PathBuf> {
    if name.contains(['/', '\\']) {
        return None;
    }
    let tails: &[&str] = match cfg!(windows) && std::path::Path::new(name).extension().is_none() {
        true => &[".exe", ".cmd", ".bat", ".com"],
        false => &[""],
    };
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| {
            tails
                .iter()
                .map(move |tail| dir.join(format!("{name}{tail}")))
        })
        .find(|file| file.is_file())
}

/// 怎么起一个插件。
#[derive(Default)]
struct Start {
    /// 给它放数据的目录
    data: Option<PathBuf>,
    /// 照哪个 PATH 找解释器、给它什么 PATH；None 是常驻进程自己的
    path: Option<String>,
    /// 开发模式的：起它时目录的样子
    stamp: String,
    /// 收发的消息记下来
    trace: bool,
    /// 插件的设置现在填的
    settings: form::Values,
}

/// 插件发来、等着取的。
#[derive(Default)]
struct Inbox {
    /// 记录变了的会话（`records.dirty`）
    dirty: Mutex<HashSet<String>>,
    /// 该运行了的触发器（`trigger.fired`）：`key`、原因
    fired: Mutex<Vec<(String, String)>>,
    /// 它问 kuaid 的（`host.*`）：请求的编号、方法、参数
    asks: Mutex<Vec<(Value, String, Value)>>,
}

/// 插件问 kuaid 的一件（`host.*`）。
pub struct Asked {
    pub plugin: String,
    pub method: String,
    pub params: Value,
    id: Value,
    running: Arc<Running>,
}

impl Asked {
    pub fn answer(self, result: Result<Value, RpcError>) {
        self.running.peer.respond(self.id, result);
    }
}

/// 一个起着的插件。
pub struct Running {
    /// `名字@版本`
    pub label: String,
    /// 这个进程里第几个起来的插件进程：同一个插件重起以后是另一个数
    pub instance: u64,
    /// 开发模式的：起它时目录的样子（[`Installed::dev_stamp`]）；别的是空的
    stamp: String,
    /// 上次看目录变没变是什么时候
    checked: Mutex<Instant>,
    peer: Arc<Peer>,
    child: Mutex<Option<std::process::Child>>,
    watch: Lane,
    dead: AtomicBool,
    pings: AtomicU64,
    pongs: Arc<AtomicU64>,
    used: Mutex<Instant>,
    /// 插件发来、等着取的
    inbox: Arc<Inbox>,
}

/// 给人看的错，两种语言各写一份：记下来的（触发器没交成的原因）到给人看时才知道用哪种。
fn both(words: impl Fn() -> String) -> RpcError {
    use fr_core::i18n::{Lang, scoped};
    let said = |lang: Lang| {
        let _lang = scoped(Some(lang));
        words()
    };
    RpcError::other(said(Lang::Zh)).en(said(Lang::En))
}

impl Running {
    /// 起一个、握手。起不来的写明原因和它需要什么。
    fn start(known: &Known, start: Start) -> Result<Arc<Running>, RpcError> {
        Running::open(known, start).map_err(|err| {
            let (name, needs) = (&known.manifest.name, &known.manifest.needs);
            both(|| match needs.is_empty() {
                true => tf!("无法启动插件「{name}」：{err}", name, err = err.said()),
                false => tf!(
                    "无法启动插件「{name}」：{err}（需要 {needs}）",
                    name,
                    err = err.said(),
                    needs
                ),
            })
        })
    }

    fn open(known: &Known, start: Start) -> Result<Arc<Running>, RpcError> {
        let name = known.manifest.name.clone();
        let pongs = Arc::new(AtomicU64::new(0));
        let inbox: Arc<Inbox> = Arc::default();
        let stamp = start.stamp.clone();
        let (peer, child) = match &known.origin {
            Origin::Builtin { agent } => spawn_builtin(*agent, &name, pongs.clone(), inbox.clone()),
            Origin::Installed { dir, dev } => {
                if *dev {
                    crate::daemon::log(&format!(
                        "插件 {name} 是开发模式：直接运行 {} 里未经确认的代码",
                        dir.display()
                    ));
                }
                let trace = (start.data.as_deref().filter(|_| start.trace)).map(Trace::open);
                let command = external(&known.manifest, dir, &start)?;
                spawn_process(command, &name, pongs.clone(), inbox.clone(), trace)
            }
        }?;
        let init = Initialize {
            protocol: fr_plugin::PROTOCOL,
            kuaid: crate::VERSION.to_string(),
            os: Os::here().id().to_string(),
            settings: start.settings.clone(),
        };
        let stop = |child: Option<std::process::Child>| {
            peer.close();
            if let Some(mut child) = child {
                let _ = child.kill();
                let _ = child.wait();
            }
        };
        let answer = (peer.call("initialize", json!(init), HANDSHAKE))
            .and_then(|value| fr_plugin::rpc::params::<Initialized>(value));
        let lanes = match answer {
            Ok(answer) if answer.protocol == fr_plugin::PROTOCOL => answer.lanes,
            Ok(answer) => {
                stop(child);
                return Err(both(|| {
                    tf!(
                        "协议版本不一致：插件为 {theirs}，此版本的 Kuai 为 {ours}",
                        theirs = answer.protocol,
                        ours = fr_plugin::PROTOCOL
                    )
                }));
            }
            Err(err) => {
                stop(child);
                // 一起来就退出了：原因在它写到标准错误输出的那几行里，已经进了日志
                return Err(match err.is(RpcError::CLOSED) {
                    true => both(|| tr("插件已退出，请运行 kuai log 查看日志").to_string()),
                    false => err,
                });
            }
        };
        let Lanes { watch } = lanes;
        crate::daemon::log(&format!("agent 实现 {} 起来了", known.manifest.label()));
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Ok(Arc::new(Running {
            label: known.manifest.label(),
            instance: NEXT.fetch_add(1, Ordering::Relaxed),
            stamp,
            checked: Mutex::new(Instant::now()),
            peer,
            child: Mutex::new(child),
            watch: Lane::new(watch),
            dead: AtomicBool::new(false),
            pings: AtomicU64::new(0),
            pongs,
            used: Mutex::new(Instant::now()),
            inbox,
        }))
    }

    /// 发一个请求，等回答。排队的时间不算进时限。
    pub fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<T, RpcError> {
        if !self.alive() {
            return Err(RpcError::new(RpcError::CLOSED, "插件已退出").en("The plugin has exited"));
        }
        let params = fr_plugin::rpc::result(params)?;
        let limit = limit(method, &params);
        self.watch.enter();
        let answer = self.peer.call(method, params, limit);
        self.watch.leave();
        fr_plugin::rpc::params(answer?)
    }

    /// 同 [`Self::call`]，没有总的时限：`size` 说做到哪了，[`STALL`] 没动就不等了，请它停手。
    pub fn call_moving<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        size: impl Fn() -> u64,
    ) -> Result<T, RpcError> {
        let params = fr_plugin::rpc::result(params)?;
        self.watch.enter();
        let mut last = (size(), Instant::now());
        let answer = self.peer.call_while(method, params, || {
            let now = size();
            if now != last.0 {
                last = (now, Instant::now());
            }
            last.1.elapsed() >= STALL
        });
        self.watch.leave();
        fr_plugin::rpc::params(answer?)
    }

    pub fn notify(&self, method: &str, params: impl Serialize) {
        if let Ok(params) = serde_json::to_value(params) {
            self.peer.notify(method, params);
        }
    }

    pub fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && !self.peer.is_closed()
    }

    /// 开发模式的：起它以后目录变了没有。最多一秒看一次。
    fn outdated(&self, store: &Installed, name: &str) -> bool {
        if self.stamp.is_empty() {
            return false;
        }
        let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        if checked.elapsed() < Duration::from_secs(1) {
            return false;
        }
        *checked = Instant::now();
        store.dev_stamp(name).as_deref() != Some(self.stamp.as_str())
    }

    /// 它报的该运行了的触发器（取走）。
    fn take_fired(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.inbox.fired.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// 插件说过这个会话的记录变了没有（问过就清掉）。
    pub fn take_dirty(&self, session: &str) -> bool {
        (self.inbox.dirty.lock().unwrap_or_else(|e| e.into_inner())).remove(session)
    }

    fn touch(&self) {
        *self.used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    fn idle(&self) -> Duration {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    /// 发一次心跳；连着 [`MISSED`] 次没回的当它没了，返回 false。
    fn ping(&self) -> bool {
        let sent = self.pings.load(Ordering::SeqCst);
        if sent.saturating_sub(self.pongs.load(Ordering::SeqCst)) >= MISSED {
            crate::daemon::log(&format!("agent 实现 {} 没有回心跳，结束它", self.label));
            return false;
        }
        let n = self.pings.fetch_add(1, Ordering::SeqCst) + 1;
        self.peer.notify("ping", json!({ "n": n }));
        true
    }

    fn stop(&self) {
        self.dead.store(true, Ordering::SeqCst);
        self.peer.close();
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            // 关了它的标准输入它自己会退；等不到就结束它
            let deadline = Instant::now() + LEAVE;
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 插件发来的：心跳的回话、日志、记录变了、触发器该运行了当场收下；它问 kuaid 的（`host.*`）记下，
/// 由盯终端的线程来答。
fn incoming(peer: &Peer, name: &str, pongs: &AtomicU64, inbox: &Inbox, incoming: Incoming) {
    match incoming {
        Incoming::Notify { method, params } => match method.as_str() {
            "pong" => {
                if let Some(n) = params["n"].as_u64() {
                    pongs.fetch_max(n, Ordering::SeqCst);
                }
            }
            "host.log" => {
                let text = params["text"].as_str().unwrap_or_default();
                crate::daemon::log(&format!("[{name}] {text}"));
            }
            "records.dirty" => {
                if let Some(session) = params["at"]["session"].as_str() {
                    (inbox.dirty.lock().unwrap_or_else(|e| e.into_inner()))
                        .insert(session.to_string());
                }
            }
            "trigger.fired" => {
                if let Ok(fired) = serde_json::from_value::<fr_plugin::proto::TriggerFired>(params)
                {
                    (inbox.fired.lock().unwrap_or_else(|e| e.into_inner()))
                        .push((fired.key, fired.summary));
                }
            }
            _ => {}
        },
        Incoming::Request { id, method, params } if method.starts_with("host.") => {
            (inbox.asks.lock().unwrap_or_else(|e| e.into_inner())).push((id, method, params));
        }
        Incoming::Request { id, method, .. } => peer.respond(
            id,
            Err(RpcError::new(
                RpcError::METHOD_NOT_FOUND,
                format!("没有这个方法：{method}"),
            )),
        ),
    }
}

/// 把读的那一头接上：一个线程读到头为止。
fn read_from(
    peer: Arc<Peer>,
    name: String,
    input: impl BufRead + Send + 'static,
    pongs: Arc<AtomicU64>,
    inbox: Arc<Inbox>,
) {
    let spawned = std::thread::Builder::new()
        .name(format!("plugin-{name}"))
        .spawn(move || {
            let reader = peer.clone();
            reader.read(input, |message| {
                incoming(&peer, &name, &pongs, &inbox, message)
            });
        });
    if let Err(err) = spawned {
        crate::daemon::log(&format!("起不了读插件的线程：{err}"));
    }
}

/// 另装的插件怎么起：照清单的 `run`，在它自己的目录里。第一个词是目录里的文件就用它，不是的照
/// PATH 找（`node`、`python`；`start.path` 是登录 shell 里的）。告诉它自己装在哪、数据放哪
/// （`KUAI_PLUGIN_DIR`、`KUAI_PLUGIN_DATA`）。
fn external(
    manifest: &Manifest,
    dir: &std::path::Path,
    start: &Start,
) -> Result<std::process::Command, RpcError> {
    let (first, rest) = (manifest.run.split_first())
        .ok_or_else(|| RpcError::other(format!("{} 的清单没写怎么运行", manifest.name)))?;
    let inside = dir.join(first);
    let found = (start.path.as_deref()).and_then(|path| find_in(path, first));
    let mut command = match (inside.is_file(), found) {
        (true, _) => std::process::Command::new(inside),
        (false, Some(found)) => std::process::Command::new(found),
        (false, None) => std::process::Command::new(first),
    };
    command.args(rest).current_dir(dir);
    command.env("KUAI_PLUGIN_DIR", dir);
    if let Some(path) = &start.path {
        command.env("PATH", path);
    }
    if let Some(data) = &start.data {
        let _ = std::fs::create_dir_all(data);
        command.env("KUAI_PLUGIN_DATA", data);
    }
    let mut env = Vec::new();
    crate::proxy::add_env(&mut env);
    if !env.is_empty() {
        // Node.js 的 fetch 默认不看代理变量，设了这个才看（22.21、24.5 起）
        env.push(("NODE_USE_ENV_PROXY".into(), "1".into()));
    }
    command.envs(env);
    Ok(command)
}

/// 照常驻进程起它的办法拼出命令（`kuai plugin check` 用）：数据放 `data`。
pub fn plugin_command(
    manifest: &Manifest,
    dir: &std::path::Path,
    data: PathBuf,
) -> Result<std::process::Command, RpcError> {
    let start = Start {
        data: Some(data),
        path: search_path(),
        ..Start::default()
    };
    let mut command = external(manifest, dir, &start)?;
    hide_window(&mut command);
    Ok(command)
}

/// Windows 上不给它新开控制台（CREATE_NO_WINDOW）：常驻进程自己没有控制台，不加就会开一个。
fn hide_window(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// 起编进来的那一家：`kuaid agent-impl <名字>`。
#[cfg(not(test))]
fn spawn_builtin(
    _agent: fn() -> Arc<dyn Agent>,
    name: &str,
    pongs: Arc<AtomicU64>,
    inbox: Arc<Inbox>,
) -> Result<(Arc<Peer>, Option<std::process::Child>), RpcError> {
    let exe = crate::exe().map_err(|err| RpcError::other(format!("找不到 kuaid 自己：{err}")))?;
    let mut command = std::process::Command::new(exe);
    command.args(["agent-impl", name]);
    // 要联网的（通知渠道）照主机设的代理走
    let mut env = Vec::new();
    crate::proxy::add_env(&mut env);
    command.envs(env);
    spawn_process(command, name, pongs, inbox, None)
}

/// 起插件进程：标准输入输出接成管子，标准错误输出进日志。`trace`：收发的每一行另记一份。
fn spawn_process(
    mut command: std::process::Command,
    name: &str,
    pongs: Arc<AtomicU64>,
    inbox: Arc<Inbox>,
    trace: Option<Trace>,
) -> Result<(Arc<Peer>, Option<std::process::Child>), RpcError> {
    use std::process::Stdio;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut command);
    let mut child = fr_core::exe::launch(&mut command).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => {
            let program = std::path::Path::new(command.get_program());
            let program = program.file_name().unwrap_or_default().to_string_lossy();
            both(|| tf!("未找到 {program} 命令", program))
        }
        _ => RpcError::other(err.to_string()),
    })?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        return Err(both(|| tr("无法运行插件").to_string()));
    };
    let (label, stdout) = (name.to_string(), BufReader::new(stdout));
    let peer = match &trace {
        Some(trace) => {
            let peer = Peer::new(Sent::new(stdin, trace.clone()));
            let seen = Seen::new(stdout, trace.clone());
            read_from(peer.clone(), label.clone(), seen, pongs, inbox);
            peer
        }
        None => {
            let peer = Peer::new(stdin);
            read_from(peer.clone(), label.clone(), stdout, pongs, inbox);
            peer
        }
    };
    let _ = std::thread::Builder::new()
        .name(format!("plugin-{name}-err"))
        .spawn(move || {
            // 不是 UTF-8 的（Windows 上它起的程序报的错）也要读完：没人读了它再写就出错
            fr_plugin::rpc::lines(BufReader::new(stderr), |line| {
                let line = crate::launch_env::text_of(line);
                if let Some(trace) = &trace {
                    trace.line('!', line.as_bytes());
                }
                crate::daemon::log(&format!("[{label}] {line}"));
            });
        });
    Ok((peer, Some(child)))
}

/// 测试里编进来的：在进程里起，用两根管子接上，走的还是那一套收发。
#[cfg(test)]
fn spawn_builtin(
    agent: fn() -> Arc<dyn Agent>,
    name: &str,
    pongs: Arc<AtomicU64>,
    inbox: Arc<Inbox>,
) -> Result<(Arc<Peer>, Option<std::process::Child>), RpcError> {
    let pipe = || std::io::pipe().map_err(|err| RpcError::other(err.to_string()));
    let (to_plugin_read, to_plugin_write) = pipe()?;
    let (from_plugin_read, from_plugin_write) = pipe()?;
    let agent = agent();
    std::thread::spawn(move || {
        fr_plugin::serve::serve_on(agent, BufReader::new(to_plugin_read), from_plugin_write);
    });
    let peer = Peer::new(to_plugin_write);
    read_from(
        peer.clone(),
        name.to_string(),
        BufReader::new(from_plugin_read),
        pongs,
        inbox,
    );
    Ok((peer, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::{Screen, View, ViewAsk};

    #[test]
    fn 文件预览_照扩展名找插件_坏文件报的是坏文件() {
        let plugins = Plugins::default();
        assert_eq!(
            plugins.previewer("DOCX").as_deref(),
            Some("office-official")
        );
        assert_eq!(
            plugins.previewer("xlsm").as_deref(),
            Some("office-official")
        );
        assert!(plugins.previewer("txt").is_none() && plugins.previewer("").is_none());
        assert!(plugins.hosted().previews.contains(&"pptx".to_string()));
        // 只做预览的不算哪家程序的提供方
        let list = plugins.list();
        assert!(list.programs.iter().all(|one| !one.program.is_empty()));
        let office = (list.plugins.iter()).find(|one| one.name == "office-official");
        assert_eq!(office.unwrap().previews, ["docx", "xlsx", "xlsm", "pptx"]);

        let file = std::env::temp_dir().join(format!("kuai-preview-{}.docx", std::process::id()));
        std::fs::write(&file, b"not a zip").unwrap();
        let ask = fr_plugin::proto::PreviewAsk {
            path: file.to_string_lossy().into_owned(),
            limit: 1024,
            purpose: Default::default(),
            by: Default::default(),
        };
        let running = plugins.get("office-official").unwrap();
        let err = running
            .call::<fr_core::preview::Preview>("preview.open", &ask)
            .unwrap_err();
        let _ = std::fs::remove_file(&file);
        assert!(err.is(RpcError::BROKEN), "{err:?}");
    }

    #[test]
    fn 编进来的那一家_起得来_问得通_心跳有回() {
        let plugins = Arc::new(Plugins::default());
        let version = Version::parse("2.1.353");
        let manifest = plugins
            .pick("claude", Group::Screen, version.as_ref())
            .unwrap();
        assert_eq!(manifest.name, "claude-official");
        // 太旧的版本没人做；认不出版本当最新
        let old = Version::parse("1.0.0");
        assert!(
            plugins
                .pick("claude", Group::Session, old.as_ref())
                .is_none()
        );
        assert!(plugins.pick("claude", Group::Session, None).is_some());
        let codex = plugins.pick("codex", Group::Session, None).unwrap();
        assert_eq!(codex.name, "codex-official");
        assert!(plugins.pick("opencode", Group::Session, None).is_some());
        assert!(plugins.pick("gemini", Group::Session, None).is_none());
        assert!(plugins.knows("claude") && plugins.knows("codex") && !plugins.knows("gemini"));

        let running = plugins.get("claude-official").unwrap();
        let ask = ViewAsk {
            at: Default::default(),
            screen: Screen::default(),
        };
        let view: View = running.call("view", &ask).unwrap();
        assert_eq!(view.screen, fr_plugin::proto::ScreenKind::Unknown);
        // 没有的方法照协议报错，不当成插件坏了
        let err = running.call::<Value>("nope", json!({})).unwrap_err();
        assert!(err.is(RpcError::METHOD_NOT_FOUND));
        assert!(running.alive());

        let used: HashSet<String> = ["claude-official".to_string()].into();
        plugins.beat(&used);
        let deadline = Instant::now() + Duration::from_secs(5);
        while running.pongs.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(running.pongs.load(Ordering::SeqCst), 1);
        // 再要一次是同一个；结束以后再要是新起的
        assert!(Arc::ptr_eq(
            &running,
            &plugins.get("claude-official").unwrap()
        ));
        plugins.stop_all();
        assert!(!running.alive());
        // 要退出、换成新程序了，不再起；没换成又可以了
        assert!(plugins.get("claude-official").is_err());
        plugins.reopen();
        assert!(plugins.get("claude-official").unwrap().alive());
        assert!(plugins.get("nobody").is_err());
    }

    /// 另装的一个：做 Claude Code 的画面和操作、路径和网址两组。
    const ALT: &str = r#"
protocol = 4
name = "claude-alt"
version = "0.3.0"
run = ["node", "main.js"]

[agent]
for = "claude"

[[agent.group]]
id = "screen"
ranges = [{ since = "2.0.0" }]
features = [{ id = "view" }]

[[agent.group]]
id = "links"
features = [{ id = "links" }]
"#;

    #[test]
    fn 自动选的那家起不来_换下一家_一小时里只换一次_指定的不换() {
        let root = std::env::temp_dir().join(format!("kuaid-plugins-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.toml"), ALT).unwrap();
        std::fs::write(source.join("main.js"), "// 1").unwrap();
        let plugins = Plugins::default();
        plugins.load(root.join("home"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        let digest = plugins.store.one("claude-alt").unwrap().digest;
        plugins.enable("claude-alt", &digest).unwrap();
        let by = |group: Group| {
            (plugins.pick("claude", group, None)).map(|manifest| manifest.name.clone())
        };
        assert_eq!(by(Group::Screen).as_deref(), Some("claude-official"));
        // 有没有得换：画面这一组有第二家，会话那一组没有
        assert_eq!(plugins.standby("claude", Group::Screen, None), (true, true));
        assert_eq!(
            plugins.standby("claude", Group::Session, None),
            (true, false)
        );

        // 这一组只有它一家：不换（换了就没人做了）
        assert!(!plugins.failed("claude", Group::Links, "claude-alt", None));
        assert_eq!(by(Group::Links).as_deref(), Some("claude-alt"));
        // 有别的候选：换下一家，「AI 程序」页写着谁起不来
        assert!(plugins.failed("claude", Group::Screen, "claude-official", None));
        assert_eq!(by(Group::Screen).as_deref(), Some("claude-alt"));
        let listed = plugins.list();
        let claude = (listed.programs.iter()).find(|one| one.program == "claude");
        let screen = (claude.unwrap().groups.iter()).find(|group| group.group == "screen");
        assert_eq!(screen.unwrap().down, "claude-official");
        assert_eq!(screen.unwrap().by, "claude-alt");
        // 别的组不受影响；新选的那家也起不来：不再换
        assert_eq!(by(Group::Session).as_deref(), Some("claude-official"));
        assert!(!plugins.failed("claude", Group::Screen, "claude-alt", None));
        assert_eq!(by(Group::Screen).as_deref(), Some("claude-alt"));
        // 指定的不换
        plugins.set_pick("codex", "", "codex-official").unwrap();
        assert!(!plugins.failed("codex", Group::Session, "codex-official", None));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 插件的设置_存下读得回_密码不给各端_订阅和渠道照清单认() {
        const EVENTS: &str = r#"
protocol = 4
name = "events-test"
version = "0.1.0"
run = ["node", "main.js"]
resident = true

[events]
subscribe = ["ask"]

[[setting]]
id = "token"
label = "令牌"
kind = "secret"
required = true

[[setting]]
id = "prefix"
label = "前缀"

[[notify]]
id = "file"
name = "写入文件"
name_en = "Append to file"
"#;
        let root = std::env::temp_dir().join(format!("kuaid-plugins-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.toml"), EVENTS).unwrap();
        std::fs::write(source.join("main.js"), "// 1").unwrap();
        let plugins = Plugins::default();
        plugins.load(root.join("home"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        let find = |plugins: &Plugins| {
            let list = plugins.list();
            (list.plugins.into_iter())
                .find(|one| one.name == "events-test")
                .unwrap()
        };
        // 没确认的：不订阅、不带渠道
        assert!(plugins.subscribers("ask").is_empty() && !plugins.subscribes("events-test"));
        assert!(
            plugins
                .channels()
                .iter()
                .all(|one| one.plugin != "events-test")
        );
        let one = find(&plugins);
        assert!(one.resident && one.settings.len() == 2);
        assert_eq!(one.channels, ["写入文件"]);
        plugins.enable("events-test", &one.digest).unwrap();
        assert_eq!(plugins.subscribers("ask"), ["events-test"]);
        assert!(plugins.subscribers("done").is_empty());
        assert!(
            plugins
                .channels()
                .iter()
                .any(|one| one.plugin == "events-test")
        );

        // 必填的没填不存；填了的读得回，密码类的只说填了
        let values = |pairs: &[(&str, &str)]| -> form::Values {
            (pairs.iter())
                .map(|(id, value)| (id.to_string(), json!(value)))
                .collect()
        };
        assert!(
            plugins
                .configure("events-test", &values(&[("prefix", "a")]))
                .is_err()
        );
        let filled = values(&[("prefix", "a"), ("token", "s3cret")]);
        plugins.configure("events-test", &filled).unwrap();
        let one = find(&plugins);
        assert_eq!(one.values, values(&[("prefix", "a")]));
        assert_eq!(one.set, ["token"]);
        // 密码空着是不改；别的空着是清掉。另一个进程读得到存下的
        plugins
            .configure("events-test", &values(&[("token", "")]))
            .unwrap();
        let again = Plugins::default();
        again.load(root.join("home"));
        let known = again.known();
        let manifest = &known
            .iter()
            .find(|one| one.manifest.name == "events-test")
            .unwrap()
            .manifest;
        assert_eq!(again.settings_of(manifest), values(&[("token", "s3cret")]));
        assert!(plugins.configure("claude-official", &filled).is_err());

        // 起不来的过一阵才自己再试；改了设置、重新启用的马上试
        let rest = || {
            plugins
                .failed_at()
                .insert("events-test".into(), Instant::now())
        };
        rest();
        assert!(plugins.resting("events-test"));
        plugins.configure("events-test", &filled).unwrap();
        assert!(!plugins.resting("events-test"));
        rest();
        let digest = find(&plugins).digest;
        plugins.enable("events-test", &digest).unwrap();
        assert!(!plugins.resting("events-test"));

        // 卸载：设置留着，再装回来还在；连数据一起删的，设置（里面有令牌）也删
        let kept = || std::fs::read_to_string(root.join("home").join(SETTINGS)).unwrap();
        plugins.remove("events-test", false).unwrap();
        assert!(kept().contains("s3cret"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        assert_eq!(find(&plugins).set, ["token"]);
        plugins.remove("events-test", true).unwrap();
        assert!(!kept().contains("s3cret") && !kept().contains("events-test"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 另装的插件_确认过才参加选择_指定的不落到别家() {
        let root = std::env::temp_dir().join(format!("kuaid-plugins-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.toml"), ALT).unwrap();
        std::fs::write(source.join("main.js"), "// 1").unwrap();

        let plugins = Plugins::default();
        plugins.load(root.join("home"));
        let by = |group: Group| {
            (plugins.pick("claude", group, None)).map(|manifest| manifest.name.clone())
        };
        let official = Some("claude-official".to_string());
        let alt = Some("claude-alt".to_string());

        // 装上是未确认的：不参加选择，也指定不了
        assert_eq!(
            plugins.add(&source.to_string_lossy(), false).unwrap(),
            "claude-alt"
        );
        let listed = plugins.list();
        let one = listed.plugins.iter().find(|one| one.name == "claude-alt");
        let one = one.unwrap().clone();
        assert_eq!(one.state, api::State::Unconfirmed);
        assert_eq!((one.program.as_str(), one.groups.len()), ("claude", 2));
        assert_eq!(by(Group::Links), None);
        assert!(plugins.set_pick("claude", "", "claude-alt").is_err());
        assert!(plugins.get("claude-alt").is_err());

        // 确认以后：编进来的在前；编进来的不做的组由它做
        plugins.enable("claude-alt", &one.digest).unwrap();
        assert_eq!(by(Group::Screen), official);
        assert_eq!(by(Group::Links), alt);
        let claude = |list: &api::Plugins| {
            (list.programs.iter())
                .find(|one| one.program == "claude")
                .unwrap()
                .clone()
        };
        let screen = |program: &api::ProgramImpl| {
            (program.groups.iter())
                .find(|group| group.group == "screen")
                .unwrap()
                .clone()
        };
        let listed = claude(&plugins.list());
        assert_eq!(
            screen(&listed).candidates,
            ["claude-official", "claude-alt"]
        );
        assert_eq!(screen(&listed).by, "claude-official");

        // 整家指定它：它做的组归它，它不做的组照自动
        plugins.set_pick("claude", "", "claude-alt").unwrap();
        assert_eq!(by(Group::Screen), alt);
        assert_eq!(by(Group::Session), official);
        // 版本罩不住的：这一组没人做，不落到别家
        let old = Version::parse("1.9.0");
        assert!(
            plugins
                .pick("claude", Group::Screen, old.as_ref())
                .is_none()
        );
        // 单个组另选
        plugins
            .set_pick("claude", "screen", "claude-official")
            .unwrap();
        assert_eq!(by(Group::Screen), official);
        let listed = claude(&plugins.list());
        assert_eq!(listed.pick, "claude-alt");
        assert_eq!(screen(&listed).pick, "claude-official");
        plugins.set_pick("claude", "screen", "").unwrap();
        assert_eq!(by(Group::Screen), alt);
        // 指定的得做这家、这一组
        assert!(plugins.set_pick("codex", "", "claude-alt").is_err());
        assert!(plugins.set_pick("claude", "session", "claude-alt").is_err());
        assert!(plugins.set_pick("claude", "nope", "claude-alt").is_err());

        // 文件变了：要重新确认，起不来；指定着它的组没人做
        let dir = root.join("home/plugins/claude-alt");
        std::fs::write(dir.join("main.js"), "// changed").unwrap();
        let err = plugins.get("claude-alt").err().unwrap();
        assert!(err.message.contains("claude-alt"), "{}", err.message);
        assert_eq!(by(Group::Screen), None);
        assert_eq!(by(Group::Session), official);
        let listed = plugins.list();
        let one = listed.plugins.iter().find(|one| one.name == "claude-alt");
        assert_eq!(one.unwrap().state, api::State::Changed);

        // 停用：指定它的选择去掉，回到编进来的
        plugins.disable("claude-alt").unwrap();
        assert_eq!(by(Group::Screen), official);
        assert_eq!(claude(&plugins.list()).pick, "");

        // 和编进来的同名的装不上
        let same = root.join("same");
        std::fs::create_dir_all(&same).unwrap();
        std::fs::write(
            same.join("plugin.toml"),
            ALT.replace("claude-alt", "claude-official"),
        )
        .unwrap();
        assert!(plugins.add(&same.to_string_lossy(), false).is_err());
        assert!(!root.join("home/plugins/claude-official").exists());

        plugins.remove("claude-alt", false).unwrap();
        assert!(plugins.list().plugins.iter().all(|one| one.builtin));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 插件自己带的程序_编号是插件名加程序名_启用了才报给各端() {
        let root = std::env::temp_dir().join(format!("kuaid-plugins-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let text = r#"
protocol = 4
name = "pi-agent"
version = "1.0.0"
run = ["node", "main.js"]

[program]
id = "pi"
name = "Pi"
bins = ["pi"]
wait = 4

[agent]
for = "pi"

[[agent.group]]
id = "session"
features = [{ id = "launch" }, { id = "records" }]
"#;
        std::fs::write(source.join("plugin.toml"), text).unwrap();
        let plugins = Plugins::default();
        plugins.load(root.join("home"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        // 没启用：不报
        let before = plugins.hosted();
        assert!(before.extra.is_empty());
        assert_eq!(before.chats, ["claude", "codex", "opencode"]);
        let listed = plugins.list();
        let one = listed.plugins.iter().find(|one| one.name == "pi-agent");
        let one = one.unwrap();
        assert_eq!(one.program, "pi-agent/pi");
        // 没启用时各端的程序表里还没有它：名字随列表带上
        assert_eq!(one.program_name, "Pi");
        assert!(
            listed.plugins[0].program_name.is_empty(),
            "做表里的程序的不带"
        );
        plugins.enable("pi-agent", &one.digest).unwrap();
        let hosted = plugins.hosted();
        assert_eq!(hosted.extra.len(), 1);
        let pi = &hosted.extra[0];
        assert_eq!((pi.id.as_str(), pi.name.as_str()), ("pi-agent/pi", "Pi"));
        assert_eq!(
            (pi.bins.as_slice(), pi.wait),
            (&["pi".to_string()][..], Some(4))
        );
        assert!(hosted.chats.contains(&"pi-agent/pi".to_string()));
        let by = plugins.pick("pi-agent/pi", Group::Session, None).unwrap();
        assert_eq!(by.name, "pi-agent");
        assert!(plugins.knows("pi-agent/pi") && !plugins.knows("pi"));
        let listed = plugins.list();
        assert!(
            listed
                .programs
                .iter()
                .any(|one| one.program == "pi-agent/pi")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
