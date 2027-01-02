//! 插件管理：有哪些 agent 实现、谁做哪一组、带来哪些功能点、起和停。起着的那个见 [`super::running`]。
//!
//! 两种来源走同一套消息：
//!
//! - 编进来的官方几家（[`BUILTIN`]）：kuaid 用自己这个文件另起进程（`kuaid agent-impl <名字>`），不用确认。
//! - 另装的（`~/.kuai/plugins/<名字>/`，见 [`super::installed`]）：照清单里的 `run` 起，确认过、启用着的
//!   才起。开发模式的直接运行登记的那个目录，文件变了下次用到时重起，收发的消息记下来
//!   （[`super::trace`]）。
//!
//! 同一家程序的一个组有几个能做时怎么选见 [`Plugins::pick`]，同一种文件有几个能打开时见 [`offers::openers`]。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, TryLockError};
use std::time::{Duration, Instant};

use fr_core::form;
use fr_core::i18n::tr;
use fr_core::lack::{Lack, Why};
use fr_core::library::{self as shelves, Intro, ShowAsk, key};
use fr_core::offers::{self, Offer, What};
use fr_core::plugins as api;
use fr_core::span::Span;
use fr_core::tf;
use fr_plugin::manifest::{Group, HostsDef, Manifest, Os, fits, valid_name};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Builtin;
use fr_plugin::version::Version;

use super::forges::Forges;
use super::host::{Host, Outside};
use super::installed::{Found, Installed, Picked};
use super::library::Library;
use super::open::Opens;
use super::running::{
    Origin, Running, Start, TriggerNews, both, exited, known_path, missing, search_path,
};
use super::safe::{Owner, Safe};
use super::secrets::own_refs;
use super::share::Share;
use super::trace::Journal;
use crate::private::Stored;
use crate::sync::LockExt as _;
use fr_core::source as sources;

pub mod places;
mod sync;

/// 编进来的，一个包一份。
const BUILTIN: &[&[Builtin]] = &[
    agent_claude::PLUGINS,
    agent_codex::PLUGINS,
    agent_opencode::PLUGINS,
    plugin_office::PLUGINS,
    plugin_notify::PLUGINS,
    plugin_triggers::PLUGINS,
    plugin_git::PLUGINS,
    agent_agy::PLUGINS,
    agent_pi::PLUGINS,
    plugin_wsl::PLUGINS,
    plugin_prompts::PLUGINS,
];

/// 心跳隔这么久一次
pub const BEAT: Duration = Duration::from_secs(10);
/// 没人用了这么久就结束进程
const IDLE: Duration = Duration::from_secs(600);
/// 起不来、被换掉的那家过这么久再试；这期间同一个组不再自动换
const DOWN: Duration = Duration::from_secs(3600);
/// 另装的、正起着的插件，隔这么多次心跳看一眼它的目录变没变
const RECHECK: u64 = 6;
/// 图标最大几个字节：随列表推给各端
pub const ICON: u64 = 32 * 1024;
/// 各个插件的设置存在哪（`~/.kuai` 下）；密码类的在 [`Safe`] 里
const SETTINGS: &str = "plugin-settings.json";
/// 来源（git 地址）的登录在 [`Safe`] 里的编号
const LOGIN: &str = "source/login";

/// 插件源 `url` 的登录归谁：`@` 开头的不是插件的名字。
fn source_owner(url: &str) -> Owner {
    Owner::new("@source", &key(url))
}
/// 没起来的插件过多久再试：头两次快些（电脑刚开机、正忙），之后每次一样。照它来的是自己要起的（有会话
/// 用着、要一直跑着、挂着触发器），用户用到时照样马上试
const RETRY: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(300),
];
/// 代理改了、要换的：这么久没人用才停它，刚取走、还没发请求的不落空
const SETTLED: Duration = Duration::from_millis(50);
/// 起来不到这么久就自己退了的，也算没起来
const QUICK: Duration = Duration::from_secs(30);

/// 哪种文件由谁打开（[`offers::opener`]），照现在装着的、指定的。
pub struct Openers {
    offers: Vec<Offer>,
    /// 指定的：后缀 → `插件/编号`
    picks: BTreeMap<String, String>,
}

impl Openers {
    /// 有没有 `kind`（`preview`、`files`）这一种。
    pub fn any(&self, kind: &str) -> bool {
        self.offers.iter().any(|one| one.what.kind() == kind)
    }

    /// 文件 `name` 由谁打开；归别的种类打开的没有。
    pub fn of(&self, kind: &str, name: &str) -> Option<&Offer> {
        offers::opener(&self.offers, &self.picks, name).filter(|one| one.what.kind() == kind)
    }
}

/// 起着的为什么要换一个。
#[derive(Clone, Copy, PartialEq)]
enum Stale {
    /// 开发模式的：目录变了，照新的代码重起
    Files,
    /// 代理改了
    Proxy,
}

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
    for builtin in BUILTIN.iter().copied().flatten() {
        if Manifest::parse(builtin.manifest).is_ok_and(|manifest| manifest.name == name) {
            fr_plugin::serve::serve((builtin.agent)());
            return Ok(());
        }
    }
    anyhow::bail!("没有这个 agent 实现：{name}")
}

/// 随 Kuai 提供的各个插件叫什么。
pub fn builtin_names() -> impl Iterator<Item = String> {
    (BUILTIN.iter().copied().flatten())
        .filter_map(|one| Some(Manifest::parse(one.manifest).ok()?.name))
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

/// 清单里带来的各样功能点。图标读进来（`dir` 是插件的目录，还没确认的不读它的文件；读不了、不是 SVG 的
/// 当没有）。
fn offers_of(manifest: &Manifest, dir: Option<&Path>) -> Vec<Offer> {
    manifest.offers(|icon| dir.map_or(String::new(), |dir| icon_in(dir, icon)))
}

/// 插件目录 `dir` 里的图标 `file`；读不了、不是 SVG 的是空的。
fn icon_in(dir: &Path, file: &str) -> String {
    (super::tree::read(dir, file, ICON).ok())
        .filter(|text| text.contains("<svg"))
        .unwrap_or_default()
}

/// 编进来的一个；`Known` 的 `usable` 照没停用的写。
/// 编进来的各个，和它的清单。
pub fn built_ins() -> impl Iterator<Item = (&'static Builtin, Manifest)> {
    let all = BUILTIN.iter().copied().flatten();
    all.filter_map(|one| Some((one, Manifest::parse(one.manifest).ok()?)))
}

fn built_in(builtin: &Builtin) -> Option<Arc<Known>> {
    let manifest = match Manifest::parse(builtin.manifest) {
        Ok(manifest) => own_program(manifest),
        Err(err) => {
            crate::daemon::log(&format!("Could not read bundled plugin manifest: {err}"));
            return None;
        }
    };
    let icon = |name: &str| {
        let found = builtin.icons.iter().find(|(file, _)| *file == name);
        found.map_or(String::new(), |(_, text)| text.to_string())
    };
    Some(Arc::new(Known {
        // 官方插件源里也有的，密码照那边的归属存：装过的接着读得到
        owner: Owner::new(
            &manifest.name,
            if builtin.shelf { shelves::OFFICIAL } else { "" },
        ),
        offers: (manifest.offers(icon).into_iter())
            .map(|offer| Offer {
                builtin: true,
                ..offer
            })
            .collect(),
        icon: String::new(),
        manifest: Arc::new(manifest),
        origin: Origin::Builtin {
            agent: builtin.agent,
        },
        shelf: builtin.shelf,
        usable: true,
    }))
}

/// 测试里让开的那几个：官方插件源里也有的，要装上那一份来测（`FR_TEST_NO_BUILTIN` 是逗号隔开的名字，
/// `*` 是全部，前面写 `!` 的留着）。单元测试里没有 `wsl-reach`：它会列这台电脑真的发行版。
fn left_out(name: &str) -> bool {
    (cfg!(test) && name == "wsl-reach")
        || cfg!(debug_assertions)
            && std::env::var("FR_TEST_NO_BUILTIN").is_ok_and(|names| {
                let kept = (names.split(',')).any(|one| one.strip_prefix('!') == Some(name));
                !kept && names.split(',').any(|one| one == "*" || one == name)
            })
}

/// 清单里带着程序定义（`[program]`）、`for` 写的就是这家的：换成完整的编号。程序表里已经有这家的照表里的，它的定义
/// 不要。
fn own_program(mut manifest: Manifest) -> Manifest {
    (manifest.program).take_if(|def| fr_core::program::Program::in_table(&def.id));
    if let (Some(def), Some(agent)) = (&manifest.program, &mut manifest.agent)
        && agent.program == def.id
    {
        agent.program = program_id(&manifest.name, &def.id);
    }
    if let Some(def) = &manifest.program {
        let own = manifest.link.iter_mut().flat_map(|link| &mut link.programs);
        (own.filter(|one| **one == def.id))
            .for_each(|one| *one = program_id(&manifest.name, &def.id));
    }
    manifest
}

/// 清单里带来的，给人看的两栏：做哪家程序（或哪一类）、提供什么（[`api::Plugin::shown`]）。
pub fn provides(manifest: &Manifest) -> (String, String) {
    let shown = api::Plugin {
        program: manifest.program().unwrap_or_default().to_string(),
        // 自己带定义的程序写它的名字
        program_name: (manifest.program.as_ref())
            .filter(|def| manifest.program() == Some(&def.id))
            .map(|def| def.name.clone())
            .unwrap_or_default(),
        groups: (manifest.agent.iter().flat_map(|agent| &agent.groups))
            .map(|def| def.id.id().to_string())
            .collect(),
        offers: offers_of(manifest, None),
        ..api::Plugin::default()
    };
    shown.shown()
}

#[derive(Clone)]
struct Known {
    manifest: Arc<Manifest>,
    origin: Origin,
    /// 随 Kuai 提供的里，官方插件源也有的那种（[`Builtin::shelf`]）
    shelf: bool,
    owner: Owner,
    offers: Vec<Offer>,
    /// 它带来的程序的标志（SVG）
    icon: String,
    /// 能起：编进来的，或确认过、启用着的。不能起的也留着：指定了它的组不落到别家
    usable: bool,
}

impl Known {
    fn builtin(&self) -> bool {
        matches!(self.origin, Origin::Builtin { .. })
    }

    /// 随 Kuai 提供的里，官方插件源也有的那种。
    fn shipped(&self) -> bool {
        self.builtin() && self.shelf
    }

    /// 这种系统上有东西可提供：`wsl-reach` 只在 Windows 上有，别处不列出来。
    fn has_any(&self) -> bool {
        self.manifest.program().is_some() || !self.offers.is_empty()
    }

    /// 随 Kuai 提供的现在是什么样。
    fn state(&self) -> api::State {
        match self.usable {
            true => api::State::Enabled,
            false => api::State::Disabled,
        }
    }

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

    /// 能开成对话：读得了记录的。会话组里只报能选什么（`caps`）的不算。
    fn talks(&self) -> bool {
        let mut groups = self.manifest.agent.iter().flat_map(|agent| &agent.groups);
        let reads = groups.any(|def| {
            def.id == Group::Session && def.features.iter().any(|one| one.id == "records")
        });
        reads && self.declares(Group::Session)
    }
}

/// 没起来的一个插件。
struct Failed {
    /// 接连第几次
    times: usize,
    at: Instant,
    error: RpcError,
    /// 起来过，没多久自己退了
    quit: bool,
    /// 开发模式的：那时目录的样子，和上次看它变没变是什么时候
    stamp: Option<String>,
    checked: Instant,
}

impl Failed {
    /// 还没到再试的时候。
    fn resting(&self) -> bool {
        self.at.elapsed() < RETRY[self.times.clamp(1, RETRY.len()) - 1]
    }
}

/// 装着的各个的名字、状态、文件的摘要、来源里的新版；各家程序指定了谁；停用了的内置的。
type Seen = (
    Vec<(String, api::State, String, Option<String>)>,
    BTreeMap<String, Picked>,
    BTreeSet<String>,
);

pub struct Plugins {
    builtin: Vec<Arc<Known>>,
    /// 换代码、卸载、改设置的时候拿着：同步的照现在的核对过再换，中间不让别处改
    changing: Mutex<()>,
    store: Installed,
    /// 照别的主机正在取的
    pub fetches: sync::Fetches,
    pub library: Library,
    /// 哪个主机名是哪种托管平台、读到的合并请求和检查
    pub forges: Forges,
    /// 各个插件在各台主机之间共用的数据
    pub share: Share,
    /// 各台各填各的设置
    pub places: places::Places,
    /// 编进来的在前，另装的照装的先后
    known: RwLock<Vec<Arc<Known>>>,
    /// 各家程序指定了谁（程序的编号 → 整家的、各组的）
    picks: RwLock<BTreeMap<String, Picked>>,
    running: Mutex<HashMap<String, Arc<Running>>>,
    /// 起、停一个插件时拿它的那一把：同一个插件同时只起一次，别的插件不用等。先拿它再拿 `running`
    starting: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// 各个插件的设置现在填的；密码类的在 `safe` 里
    settings: Mutex<Stored<BTreeMap<String, form::Values>>>,
    safe: Arc<Safe>,
    /// 插件问的里面要会话列表、要通知渠道的那几件怎么答（[`Plugins::set_outside`]）
    outside: Arc<OnceLock<Outside>>,
    /// 上次没起来的，过 [`RETRY`] 再试（[`Plugins::resting`]）
    failures: Mutex<HashMap<String, Failed>>,
    /// 自动选的那家起不来、换了下一家的：（程序，组）→ 起不来的那个、什么时候换的。过了 [`DOWN`] 再试它；
    /// 这期间新选的那家也起不来就不再换（免得来回跳）
    down: Mutex<HashMap<(String, Group), (String, Instant)>>,
    /// 各个插件里开着的东西
    pub opens: Opens,
    /// 各个插件的日志，重起了接着记
    journals: Mutex<HashMap<String, Arc<Journal>>>,
    /// 装着的变过几次，和上次看到的（[`Plugins::count`]）
    turn: Mutex<(u64, Seen)>,
    /// 心跳了几次
    beats: AtomicU64,
    /// 从什么时候起有插件订阅了会话启动（1970 年以来的毫秒数）；没有的是 0
    starts_since: AtomicU64,
    /// 都停了（[`Plugins::stop_all`]），不再起新的
    closing: AtomicBool,
}

#[cfg(test)]
thread_local! {
    /// 这个线程上接着建的 [`Plugins`] 里，当成编进来的另几个
    pub static ALSO: std::cell::Cell<&'static [Builtin]> = const { std::cell::Cell::new(&[]) };
}

impl Default for Plugins {
    fn default() -> Plugins {
        let all = BUILTIN.iter().copied();
        #[cfg(test)]
        let all = all.chain([ALSO.get()]);
        Plugins::with(all.flatten())
    }
}

impl Plugins {
    fn with<'a>(builtin: impl Iterator<Item = &'a Builtin>) -> Plugins {
        let builtin: Vec<Arc<Known>> = (builtin.filter_map(built_in))
            .filter(|one| one.has_any() && !(one.shelf && left_out(&one.manifest.name)))
            .collect();
        Plugins {
            known: RwLock::new(builtin.clone()),
            builtin,
            changing: Mutex::default(),
            store: Installed::default(),
            fetches: sync::Fetches::default(),
            library: Library::default(),
            forges: Forges::default(),
            share: Share::default(),
            places: places::Places::default(),
            picks: RwLock::default(),
            running: Mutex::new(HashMap::new()),
            starting: Mutex::default(),
            settings: Mutex::default(),
            safe: Arc::default(),
            outside: Arc::default(),
            failures: Mutex::default(),
            down: Mutex::new(HashMap::new()),
            opens: Opens::default(),
            journals: Mutex::default(),
            turn: Mutex::default(),
            beats: AtomicU64::new(0),
            starts_since: AtomicU64::new(0),
            closing: AtomicBool::new(false),
        }
    }
}

impl Plugins {
    /// 这台的机器标识：插件用在哪几台按它认。
    pub fn meet(&self, machine: &str) {
        self.store.meet(machine);
    }

    /// 移除了几台（机器标识 → 接替它的那台）：用在哪几台里跟着换。
    pub fn hand_on(&self, removed: &BTreeMap<String, String>) {
        let _changing = self.changing.locked();
        self.hand_places_on(removed);
        let changed = self.store.hand_on(removed);
        if changed.is_empty() {
            return;
        }
        for (name, span) in changed {
            if let Err(err) = self.store.set_span(&name, span, self.is_builtin(&name)) {
                crate::daemon::log(&format!("Plugin {name}: {err}"));
            }
            self.retry(&name);
        }
        self.refresh();
    }

    /// 读另装的插件和记下的选择（`root` 是 `~/.kuai`）。
    pub fn load(&self, root: PathBuf) {
        *self.settings.locked() = Stored::open(root.join(SETTINGS));
        self.safe.load(&root);
        let login = |url: &str| self.safe.get(&source_owner(url), LOGIN);
        (self.library).load(&root, &|url| login(url).ok().flatten().unwrap_or_default());
        self.forges.load(&root);
        self.share.load(&root);
        self.places.load(&root);
        self.store.load(root);
        self.take_over();
        for (owner, login) in self.store.take_logins() {
            if let Err(err) = self.safe.set(&owner, LOGIN, &login) {
                crate::daemon::log(&format!(
                    "Could not save plugin source credentials: {err:#}"
                ));
            }
        }
        self.refresh();
    }

    /// 从官方插件源装过、现在随 Kuai 提供的：换成随 Kuai 提供的那份。目录被占着的下次启动再换，先用着装的。
    fn take_over(&self) {
        for one in self.builtin.iter().filter(|one| one.shelf) {
            let name = &one.manifest.name;
            let found = self.store.shelved(name);
            let Some((_, owner)) = found.filter(|(source, _)| self.library.official(source)) else {
                continue;
            };
            // 官方插件源的地址换过的，密码记在原来的地址下
            let shared = self.safe.share(&owner, &one.owner);
            let done = (shared.map_err(|err| format!("{err:#}")))
                .and_then(|()| self.store.hand_over(name));
            crate::daemon::log(&match done {
                Ok(()) => format!("Switched plugin {name} to the bundled version"),
                Err(err) => format!("Could not switch plugin {name} to the bundled version: {err}"),
            });
        }
    }

    /// 官方的插件源换成了测试里的：照它再认一遍装着的。
    #[cfg(test)]
    pub fn look_again(&self) {
        self.take_over();
        self.refresh();
    }

    /// `host.sessions`、`host.notice` 这几件怎么答。
    pub fn set_outside(&self, outside: Outside) {
        let _ = self.outside.set(outside);
    }

    /// 一个插件的设置现在填的（带密码类的）：只给清单里声明了的那几样。
    fn settings_of(&self, known: &Known) -> form::Values {
        let kept = (self.settings.locked().get().get(&known.manifest.name)).cloned();
        let fields = &known.manifest.settings;
        (self.safe).whole(&known.owner, "setting", fields, &kept.unwrap_or_default())
    }

    /// 以前写在设置文件里的密码类搬走。
    fn move_secrets(&self) {
        let mut settings = self.settings.locked();
        let mut all = settings.get().clone();
        let mut changed = false;
        for one in self.known() {
            if let Some(kept) = all.get_mut(&one.manifest.name) {
                changed |= (self.safe).take_in(&one.owner, "setting", &one.manifest.settings, kept);
            }
        }
        if changed {
            settings.apply(|now| *now = all);
        }
    }

    /// 插件 `name` 的一份值合起来的样子，密码类的也在（见 [`Safe::whole`]）。没装着的照原样。
    pub fn whole(
        &self,
        name: &str,
        what: &str,
        fields: &[form::Field],
        kept: &form::Values,
    ) -> form::Values {
        match self.find(name) {
            Some(known) => self.safe.whole(&known.owner, what, fields, kept),
            None => kept.clone(),
        }
    }

    /// 存插件 `name` 的一份值里密码类的，返回剩下的（见 [`Safe::put`]）。
    pub fn put_away(
        &self,
        name: &str,
        what: &str,
        fields: &[form::Field],
        values: form::Values,
    ) -> Result<form::Values, String> {
        let known = (self.find(name)).ok_or_else(|| tf!("插件「{name}」未安装", name = name))?;
        (self.safe.put(&known.owner, what, fields, values)).map_err(|err| format!("{err:#}"))
    }

    /// 见 [`Safe::take_in`]。
    pub fn take_in(
        &self,
        name: &str,
        what: &str,
        fields: &[form::Field],
        kept: &mut form::Values,
    ) -> bool {
        (self.find(name)).is_some_and(|known| self.safe.take_in(&known.owner, what, fields, kept))
    }

    /// 插件 `name` 的那份值（`what`）里密码类的不要了。
    pub fn forget(&self, name: &str, what: &str) {
        if let Err(err) = self.safe.forget(name, &format!("{what}/")) {
            crate::daemon::log(&format!(
                "Could not delete saved password for plugin {name}: {err:#}"
            ));
        }
    }

    /// 装着这个插件（随 Kuai 提供的也算）。
    pub fn installed(&self, name: &str) -> bool {
        self.find(name).is_some() || self.store.one(name).is_some()
    }

    /// 插件现在是什么样；没装着的是 None。
    pub fn state(&self, name: &str) -> Option<api::State> {
        match self.find(name).filter(|one| one.builtin()) {
            Some(one) => Some(one.state()),
            None => self.store.one(name).map(|found| found.state),
        }
    }

    /// 插件自己的设置有哪几样。
    pub fn settings_fields(&self, name: &str) -> Vec<form::Field> {
        (self.find(name)).map_or(Vec::new(), |known| known.manifest.settings.clone())
    }

    fn find(&self, name: &str) -> Option<Arc<Known>> {
        (self.known().into_iter()).find(|known| known.manifest.name == name)
    }

    /// `plugin.configure`：填一个插件的设置。存下后停掉它，下次用到照新的起。
    pub fn configure(&self, name: &str, values: &form::Values) -> Result<(), String> {
        let _changing = self.changing.locked();
        let known = (self.find(name)).ok_or_else(|| tf!("插件「{name}」未安装", name = name))?;
        let fields = &known.manifest.settings;
        if fields.is_empty() {
            return Err(tf!("插件「{name}」没有设置", name = name));
        }
        let others = Self::of_others(fields, values)?;
        let before = self.settings_of(&known);
        let merged = form::merge(fields, &before, values)?;
        form::check(fields, &merged)?;
        own_refs(&known.manifest, &merged).map_err(|err| err.said())?;
        self.vouch_all(fields, &merged, &before)?;
        let saved = self
            .put_away(name, "setting", fields, merged)
            .and_then(|mut rest| {
                let mut settings = self.settings.locked();
                (settings.change(|all| {
                    // 清单里没有的留着：别的主机装的是别的版本，那一版里有
                    let kept = all.remove(name).unwrap_or_default().into_iter();
                    rest.extend(kept.filter(|(id, _)| !fields.iter().any(|field| field.id == *id)));
                    all.insert(name.to_string(), rest);
                }))
                .map_err(|err| format!("{err:#}"))
            });
        if let Err(err) = saved {
            // 没存成的整个不算：密码也换回去
            let _ = self.put_away(name, "setting", fields, before);
            return Err(err);
        }
        self.halt(name);
        self.retry(name);
        self.announce();
        self.put_others(name, others)
            .map_err(|err| format!("{err:#}"))
    }

    /// 改过设置、换了一份、重新启用：之前起不来的不算了，下次用到就试。
    fn retry(&self, name: &str) {
        self.failures().remove(name);
        (self.down.lock().unwrap_or_else(|e| e.into_inner())).retain(|_, (one, _)| one != name);
    }

    fn failures(&self) -> std::sync::MutexGuard<'_, HashMap<String, Failed>> {
        self.failures.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 记下 `name` 没起来（`quit`：起来过，没多久自己退了）。
    fn note_failed(&self, name: &str, error: RpcError, quit: bool) {
        // 自己退了的，停它的时候记过了
        if !quit {
            self.journal(name).told(&error);
        }
        let stamp = self.store.dev_stamp(name);
        let now = Instant::now();
        let mut failures = self.failures();
        let times = failures.get(name).map_or(0, |one| one.times) + 1;
        let failed = Failed {
            times,
            at: now,
            error,
            quit,
            stamp,
            checked: now,
        };
        failures.insert(name.to_string(), failed);
    }

    /// 自己退了的从表里拿掉。没活多久的记成没起来：一用到就起、一起就退的，不接着起。
    fn bury(&self, name: &str) {
        let gone = {
            let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            match running.get(name) {
                Some(found) if !found.alive() => running.remove(name),
                _ => None,
            }
        };
        let Some(gone) = gone else {
            return;
        };
        if gone.quit() {
            crate::daemon::log(&format!("Plugin {name} exited on its own"));
            match gone.started.elapsed() < QUICK {
                true => self.note_failed(name, exited(), true),
                false => drop(self.failures().remove(name)),
            }
        }
        // 它起的、还占着端口和文件的也结束
        gone.stop();
    }

    /// 刚才没起来，还没到再试的时候。自己要起它的先问这个，用户用到时照样马上试。
    pub fn resting(&self, name: &str) -> bool {
        self.rest(name).is_some()
    }

    /// 同 [`Self::resting`]，回的是上次为什么没起来。
    fn rest(&self, name: &str) -> Option<RpcError> {
        self.bury(name);
        if self.up(name).is_some() {
            return None;
        }
        let mut failures = self.failures();
        let one = failures.get_mut(name).filter(|one| one.resting())?;
        // 开发模式的改了文件马上再试
        if one.stamp.is_some() && one.checked.elapsed() >= Duration::from_secs(1) {
            one.checked = Instant::now();
            if self.store.dev_stamp(name) != one.stamp {
                failures.remove(name);
                return None;
            }
        }
        Some(one.error.clone())
    }

    /// 照盘上现在的重列一遍；不能用了的（停用、卸了、文件变了）结束它的进程。
    fn refresh(&self) {
        let (all, picks, off) = (self.store.all(), self.store.picks(), self.store.off());
        self.count(&all, &picks, &off);
        // 另装了同名的，官方插件源里也有的那几个让开
        let mut known: Vec<Arc<Known>> = (self.builtin.iter())
            .filter(|one| !one.shelf || all.iter().all(|found| found.name != one.manifest.name))
            .map(|one| match one.shelf && off.contains(&one.manifest.name) {
                true => Arc::new(Known {
                    usable: false,
                    ..Known::clone(one)
                }),
                false => one.clone(),
            })
            .collect();
        for found in all {
            let Ok(manifest) = found.manifest else {
                continue;
            };
            // 和编进来的同名的装不进来（见 `add`）；手放进目录里的不认
            if known.iter().any(|one| one.manifest.name == manifest.name) {
                continue;
            }
            let usable = found.state == api::State::Enabled;
            known.push(Arc::new(Known {
                owner: found.owner,
                offers: offers_of(&manifest, usable.then_some(&*found.dir)),
                icon: (manifest.program.as_ref())
                    .filter(|def| usable && !def.icon.is_empty())
                    .map_or(String::new(), |def| icon_in(&found.dir, &def.icon)),
                manifest: Arc::new(own_program(manifest)),
                origin: Origin::Installed {
                    dir: found.dir,
                    dev: found.dev,
                },
                shelf: false,
                usable,
            }));
        }
        let usable: HashSet<String> = (known.iter())
            .filter(|one| one.usable)
            .map(|one| one.manifest.name.clone())
            .collect();
        *self.known.write().unwrap_or_else(|e| e.into_inner()) = known;
        *self.picks.write().unwrap_or_else(|e| e.into_inner()) = picks;
        match self.subscribers(fr_core::notice::START).is_empty() {
            true => self.starts_since.store(0, Ordering::SeqCst),
            false => {
                let now = fr_core::store::now_ms();
                let (set, seen) = (Ordering::SeqCst, Ordering::SeqCst);
                let _ = self.starts_since.compare_exchange(0, now, set, seen);
            }
        }
        self.move_secrets();
        self.forges.changed();
        // 插件带来的程序、哪些程序能开成对话：这个进程自己先认得，握手时报给各端。单元测试里不记：
        // 记下的是整个进程的，别的测试会多看到一家程序
        self.announce();
        let gone: Vec<Arc<Running>> = {
            let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            (running.extract_if(|name, _| !usable.contains(name)))
                .map(|(_, plugin)| plugin)
                .collect()
        };
        for plugin in gone {
            plugin.stop();
        }
        // 插件自带的技能跟着放上、收回
        if let Some(lib) = crate::skills::lib() {
            std::thread::spawn(move || lib.settle());
        }
    }

    /// 装着的、指定的、停用的和上次看到的不一样：记一次，各端照它重读列表。
    fn count(&self, all: &[Found], picks: &BTreeMap<String, Picked>, off: &BTreeSet<String>) {
        let all = (all.iter()).map(|one| {
            let (name, digest) = (one.name.clone(), one.digest.clone());
            (name, one.state, digest, one.newer.clone())
        });
        let now: Seen = (all.collect(), picks.clone(), off.clone());
        let mut turn = self.turn.locked();
        if turn.1 != now {
            *turn = (turn.0 + 1, now);
        }
    }

    /// 带来的东西变了：记下来，随会话列表推给各端。
    pub(super) fn announce(&self) {
        if !cfg!(test) {
            let hosted = self.hosted();
            fr_core::program::hosted("", &hosted);
            *HOSTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(hosted);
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
                    icon: one.icon.clone(),
                    color: def.color.clone(),
                    wait: def.wait,
                    resume: def.resume.clone(),
                    setup: def.setup.clone(),
                    args: def.args.clone(),
                    config: def.config.clone(),
                    busy: def.busy.clone(),
                    reply: def.reply.clone(),
                    newline: def.newline.clone(),
                    attach: def.attach,
                })
            })
            .collect();
        let mut chats: Vec<String> = usable()
            .filter(|one| one.talks())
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
        fr_core::program::Hosted {
            machine: String::new(),
            extra,
            chats,
            quotas,
            offers: self.offers(),
            idle: (known.iter().filter(|one| !one.usable))
                .flat_map(|one| one.offers.iter().filter_map(offers::Idle::of))
                .collect(),
            openers: self.store.openers(),
            forges: self.forges.picked(),
            turn: self.turn.locked().0,
        }
    }

    /// 能用的插件带来的各样功能点，照系统筛过（哪一端不用的由那一端自己筛）。编进来的在前，另装的照装的
    /// 先后。
    pub fn offers(&self) -> Vec<Offer> {
        (self.known().iter())
            .filter(|one| one.usable)
            .flat_map(|one| self.settled(one))
            .collect()
    }

    /// 照设置来的代好，各端不知道插件的设置：链接的网址里写着的（`{base}`），没填的留着花括号，各端当它不算
    /// 链接；页面让用户起的名字（`name_from`）。
    fn settled(&self, one: &Known) -> Vec<Offer> {
        let mut offers = one.offers.clone();
        let linked = |offer: &Offer| matches!(offer.what, What::Link { .. });
        let named = |id: &str| {
            (one.manifest.page.iter()).find(|page| page.id == id && !page.name_from.is_empty())
        };
        if !offers.iter().any(linked)
            && one
                .manifest
                .page
                .iter()
                .all(|page| named(&page.id).is_none())
        {
            return offers;
        }
        let values = form::filled(&one.manifest.settings, &self.settings_of(one));
        for offer in &mut offers {
            if let (What::Page { .. }, Some(page)) = (&offer.what, named(&offer.id))
                && let Some(name) = values.get(&page.name_from).and_then(|name| name.as_str())
                && let Some(name) = name.lines().map(str::trim).find(|line| !line.is_empty())
            {
                (offer.name, offer.name_en) = (name.chars().take(40).collect(), String::new());
            }
            if let What::Link { url, .. } = &mut offer.what {
                *url = fr_core::link_rule::fill(url, |name| {
                    let text = match values.get(name)? {
                        serde_json::Value::String(text) => text.trim().trim_end_matches('/').into(),
                        other => other.to_string(),
                    };
                    (!text.is_empty()).then_some(text)
                });
            }
        }
        offers
    }

    /// 功能点 `插件/编号`。
    pub fn offer(&self, plugin: &str, kind: &str, id: &str) -> Option<Offer> {
        let same = |one: &Offer| one.plugin == plugin && one.what.kind() == kind && one.id == id;
        self.offers().into_iter().find(same)
    }

    /// 能用的插件里做 `program` 这家的清单。
    pub fn manifests_of(&self, program: &str) -> Vec<Arc<Manifest>> {
        (self.known().iter())
            .filter(|one| one.usable && one.does(program))
            .map(|one| one.manifest.clone())
            .collect()
    }

    /// 用着的插件 `plugin` 有哪些权限。
    pub fn grant(&self, plugin: &str) -> fr_core::uses::Grant {
        let known = self.find(plugin).filter(|known| known.usable);
        known.map_or_else(Default::default, |known| known.manifest.grant.clone())
    }

    /// 插件 `plugin` 自带的技能 `id` 在哪个目录；随 Kuai 提供的插件没有目录，带不了。
    pub fn skill_dir(&self, plugin: &str, id: &str) -> Option<std::path::PathBuf> {
        let known = self.find(plugin)?;
        let def = known.manifest.skill.iter().find(|one| one.id == id)?;
        match &known.origin {
            Origin::Installed { dir, .. } => Some(dir.join(&def.dir)),
            Origin::Builtin { .. } => None,
        }
    }

    /// 插件 `plugin` 自带的 MCP 服务 `id`：设置代好了，命令在它的目录里运行。
    pub fn mcp_offer(&self, plugin: &str, id: &str, name: &str) -> Option<super::carry::Offered> {
        let known = self.find(plugin)?;
        let def = known.manifest.mcp.iter().find(|one| one.id == id)?;
        let values = self.settings_of(&known);
        let mut missing = Vec::new();
        let env = (def.env.iter())
            .map(|(var, text)| {
                let mut text = text.clone();
                for field in &known.manifest.settings {
                    let mark = format!("{{setting:{}}}", field.id);
                    if !text.contains(&mark) {
                        continue;
                    }
                    let value = values
                        .get(&field.id)
                        .map_or(String::new(), |value| match value {
                            serde_json::Value::String(text) => text.clone(),
                            serde_json::Value::Null => String::new(),
                            other => other.to_string(),
                        });
                    if value.is_empty() {
                        missing.push(field.shown().to_string());
                    }
                    text = text.replace(&mark, &value);
                }
                (var.clone(), text)
            })
            .collect();
        let dir = match &known.origin {
            Origin::Installed { dir, .. } => dir.to_string_lossy().into_owned(),
            Origin::Builtin { .. } => String::new(),
        };
        let kind = match def.run.split_first() {
            Some((command, args)) => fr_core::mcp::Kind::Cmd {
                command: command.clone(),
                args: args.to_vec(),
            },
            None => fr_core::mcp::Kind::Url {
                url: def.url.clone(),
                sse: false,
            },
        };
        Some(super::carry::Offered {
            plugin: plugin.to_string(),
            id: id.to_string(),
            name: name.to_string(),
            kind,
            env,
            missing,
            dir,
        })
    }

    /// 说登记的 MCP 没了的程序（`carry.lost`）。
    pub fn take_carry_lost(&self) -> Vec<String> {
        let running = self.running.locked();
        (running.values())
            .flat_map(|one| one.take_carry_lost())
            .collect()
    }

    /// 能用的插件带来的通知渠道。
    pub fn channels(&self) -> Vec<fr_core::notice::Channel> {
        (self.of_kind("notify"))
            .map(|offer| fr_core::notice::Channel {
                name: offer.shown().to_string(),
                builtin: self.is_builtin(&offer.plugin),
                plugin: offer.plugin,
                id: offer.id,
                fields: offer.fields,
            })
            .collect()
    }

    /// 现在有哪几种通知类型：内置的，和能用的插件声明的。
    pub fn notice_kinds(&self) -> Vec<fr_core::notice::KindDef> {
        let plugged = (self.of_kind("notice")).map(|offer| fr_core::notice::KindDef {
            id: offer.key(),
            name: offer.shown().to_string(),
            default: matches!(offer.what, What::Notice { default: true }),
            plugin: offer.plugin,
        });
        (fr_core::notice::builtin_kinds().into_iter())
            .chain(plugged)
            .collect()
    }

    /// 能用的插件带来的 `kind` 这一种。
    pub fn of_kind(&self, kind: &str) -> impl Iterator<Item = Offer> {
        (self.offers().into_iter()).filter(move |offer| offer.what.kind() == kind)
    }

    /// 能用的插件带来的触发器。
    pub fn triggers(&self) -> Vec<fr_core::tasks::TriggerKind> {
        (self.of_kind("trigger"))
            .map(|offer| fr_core::tasks::TriggerKind {
                name: offer.shown().to_string(),
                plugin: offer.plugin,
                id: offer.id,
                fields: offer.fields,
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

    /// 各个插件说的触发器的事：插件、什么事。
    pub fn take_triggers(&self) -> Vec<(String, TriggerNews)> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        (running.iter())
            .flat_map(|(name, found)| {
                (found.take_triggers().into_iter()).map(|news| (name.clone(), news))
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

    /// 从什么时候起有插件订阅了会话启动；没有的是 0。
    pub fn starts_since(&self) -> u64 {
        self.starts_since.load(Ordering::SeqCst)
    }

    /// 这个插件现在订阅着事（能用、清单里写了）。
    pub fn subscribes(&self, name: &str) -> bool {
        (self.known().iter()).any(|one| {
            one.usable && one.manifest.name == name && !one.manifest.events.subscribe.is_empty()
        })
    }

    /// 哪种文件由谁打开。
    pub fn openers(&self) -> Openers {
        Openers {
            offers: self.offers(),
            picks: self.store.openers(),
        }
    }

    /// `plugin.opener.set`：指定某种后缀的文件由谁打开，空的改回自动。只写插件的名字也行：它那里认这个
    /// 后缀的头一样。
    pub fn set_opener(&self, ask: &api::Opener) -> Result<(), String> {
        let end = ask.extension.trim().trim_start_matches('.').to_lowercase();
        let pick = match ask.offer.as_str() {
            "" => String::new(),
            offer => (self.offers().iter())
                .find(|one| (one.plugin == offer || one.key() == offer) && one.opens(&end))
                .map(Offer::key)
                .ok_or_else(|| tf!("插件「{name}」不能打开 .{end} 文件", name = offer, end))?,
        };
        self.store.set_opener(&end, &pick)?;
        self.refresh();
        Ok(())
    }

    /// 能打开的不止一个、或者指定过的那些后缀。
    fn contested(&self) -> Vec<api::OpenerImpl> {
        let Openers { offers, picks } = self.openers();
        let ends: BTreeSet<&String> = (offers.iter())
            .flat_map(|offer| offer.what.extensions())
            .collect();
        (ends.into_iter())
            .filter_map(|end| {
                let name = format!("a.{end}");
                let (_, able) = offers::openers(&offers, &name);
                let pick = picks.get(end).cloned().unwrap_or_default();
                (able.len() > 1 || !pick.is_empty()).then(|| api::OpenerImpl {
                    extension: end.clone(),
                    by: offers::opener(&offers, &picks, &name).map_or(String::new(), Offer::key),
                    pick,
                    candidates: able.into_iter().map(Offer::key).collect(),
                })
            })
            .collect()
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

    /// 现在的 `name` 是不是随 Kuai 提供的那个（另装了同名的、让开了的不是）。
    pub fn is_builtin(&self, name: &str) -> bool {
        self.find(name).is_some_and(|one| one.builtin())
    }

    /// 随 Kuai 提供的里有 `name`：不能再装同名的。
    pub fn reserved(&self, name: &str) -> bool {
        self.builtin.iter().any(|one| one.manifest.name == name)
    }

    /// 同 [`Self::reserved`]，不算能让开的那几个（开发模式可以关联同名的）。
    fn fixed(&self, name: &str) -> bool {
        (self.builtin.iter()).any(|one| one.manifest.name == name && !one.shelf)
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
            "{program} ({}): {name} failed to start, trying next provider",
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

    /// `name` 的日志记在哪；还没有的起一份。
    fn journal(&self, name: &str) -> Arc<Journal> {
        let mut journals = self.journals.lock().unwrap_or_else(|e| e.into_inner());
        journals.entry(name.to_string()).or_default().clone()
    }

    /// `plugin.log` 看的那一份；没装的是 None。
    pub fn journal_of(&self, name: &str) -> Option<Arc<Journal>> {
        let there = self.is_builtin(name) || self.store.all().iter().any(|one| one.name == name);
        there.then(|| self.journal(name))
    }

    /// 同 [`Self::get`]，给隔一会就来要一次的（会话的线程）用：刚才没起来的先歇着，回那次的错。
    pub fn steady(&self, name: &str) -> Result<Arc<Running>, RpcError> {
        match self.rest(name) {
            Some(error) => Err(error),
            None => self.get(name),
        }
    }

    /// 起着的那个插件；没起、没了就起一个。握手最多等 [`HANDSHAKE`]，这期间不占着别的插件。
    pub fn get(&self, name: &str) -> Result<Arc<Running>, RpcError> {
        let closing = || both(|| tr("kuaid 正在更新。请稍后重试。").to_string());
        if self.closing() {
            return Err(closing());
        }
        let lock = || self.running.lock().unwrap_or_else(|e| e.into_inner());
        let alive = || lock().get(name).filter(|found| found.alive()).cloned();
        if let Some(found) = alive() {
            self.settle(&found);
        }
        let old = match alive() {
            Some(found) if self.outdated(&found, name) => Some((found.instance, Stale::Files)),
            Some(found) if self.rerouted(&found) => Some((found.instance, Stale::Proxy)),
            Some(found) => {
                found.touch();
                return Ok(found);
            }
            None => None,
        };
        let since = Instant::now();
        let starting = self.start_lock(name);
        let _starting = starting.lock().unwrap_or_else(|e| e.into_inner());
        // 等的时候别人把它起来了就用那一个
        match alive() {
            Some(found) if old == Some((found.instance, Stale::Files)) => {
                crate::daemon::log(&format!(
                    "Restarting plugin {name} because its files changed"
                ));
                found.note(|| tr("文件已更改，重新启动").to_string());
                lock().remove(name);
                found.stop();
                self.refresh();
            }
            // 等的时候又用上了的，下次再换
            Some(found) if old == Some((found.instance, Stale::Proxy)) && self.rerouted(&found) => {
                crate::daemon::log(&format!(
                    "Restarting plugin {name} because the proxy changed"
                ));
                found.note(|| tr("代理已更改，重新启动").to_string());
                lock().remove(name);
                found.stop();
            }
            Some(found) => {
                found.touch();
                return Ok(found);
            }
            None => {}
        }
        // 等的时候别人起过、没起来：再起一遍也一样，不接着等
        let failed = (self.failures().get(name))
            .filter(|one| one.at >= since && !one.quit)
            .map(|one| one.error.clone());
        if let Some(error) = failed {
            return Err(error);
        }
        self.bury(name);
        let known = (self.known().into_iter())
            .find(|known| known.usable && known.manifest.name == name)
            .ok_or_else(|| both(|| tf!("插件「{name}」未安装或未启用", name)))?;
        let fields = &known.manifest.settings;
        let settings = self.settings_of(&known);
        let settings = own_refs(&known.manifest, &settings)
            .and_then(|()| self.reveal(fields, settings))
            .inspect_err(|err| self.note_failed(name, err.clone(), false))?;
        let mut start = Start {
            data: self.store.data_dir(name),
            settings: form::filled(fields, &settings),
            ..Start::default()
        };
        // 运行主机上的程序（`gh`、`curl`、`wsl`）的，照登录 shell 的 PATH 找
        if known.shelf || matches!(known.origin, Origin::Installed { .. }) {
            start.path = search_path();
        }
        if let Origin::Installed { dev, .. } = known.origin {
            // 还是确认过的那一份才起
            if let Err(err) = self.store.usable(name) {
                self.refresh();
                return Err(RpcError::other(err));
            }
            start.stamp = (dev.then(|| self.store.dev_stamp(name)).flatten()).unwrap_or_default();
        }
        let mut host = Host::new(
            name,
            known.owner.clone(),
            self.safe.clone(),
            self.outside.clone(),
        );
        host.opens = self.opens.clone();
        host.builtin = matches!(known.origin, Origin::Builtin { .. });
        let dev = matches!(known.origin, Origin::Installed { dev: true, .. });
        host.log_to(self.journal(name), dev);
        let started =
            Running::start(&known.manifest, &known.origin, start, host).inspect_err(|err| {
                crate::daemon::log(err.log_message());
                self.note_failed(name, err.clone(), false);
            })?;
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

    /// 开发模式的：起它以后目录变了没有。最多一秒看一次。
    fn outdated(&self, running: &Running, name: &str) -> bool {
        if running.stamp.is_empty() {
            return false;
        }
        let mut checked = running.checked.lock().unwrap_or_else(|e| e.into_inner());
        if checked.elapsed() < Duration::from_secs(1) {
            return false;
        }
        *checked = Instant::now();
        self.store.dev_stamp(name).as_deref() != Some(running.stamp.as_str())
    }

    /// 起它以后改了、清了代理，现在停得下来。正在做事的、有连接和文件开着的先不换，等它们完了。
    fn rerouted(&self, running: &Running) -> bool {
        running.dated() && running.idle() >= SETTLED && !self.opens.held_in(running.instance)
    }

    /// 代理改了、又刚用过的：等它静下来再看换不换。不等的话，改完代理紧接着用到的还是旧的那个。正在做事的、有连接
    /// 和文件开着的不等，那样的换不了。
    fn settle(&self, running: &Running) {
        let busy = || self.opens.held_in(running.instance);
        if let Some(rested) = running.rested().filter(|_| running.dated() && !busy())
            && let Some(left) = SETTLED.checked_sub(rested)
        {
            std::thread::sleep(left);
        }
    }

    // ---------- 装、确认、选（`plugin.*`） ----------

    /// `plugin.list`：装着哪些、各家程序的各组由谁做。顺带照盘上现在的重列一遍（文件变了的停下来）。
    pub fn list(&self) -> api::Plugins {
        self.refresh();
        let known = self.known();
        let path = known_path();
        let groups = |manifest: &Manifest| -> Vec<String> {
            (manifest.agent.iter())
                .flat_map(|agent| agent.groups.iter())
                .map(|def| def.id.id().to_string())
                .collect()
        };
        let program = |manifest: &Manifest| match (&manifest.agent, &manifest.program) {
            (Some(agent), _) => agent.program.clone(),
            (None, Some(def)) => program_id(&manifest.name, &def.id),
            (None, None) => String::new(),
        };
        let mut plugins: Vec<api::Plugin> = (known.iter().filter(|one| one.builtin()))
            .map(|one| api::Plugin {
                name: one.manifest.name.clone(),
                version: one.manifest.version.clone(),
                builtin: true,
                fixed: !one.shelf,
                state: one.state(),
                span: self.store.span(&one.manifest.name),
                about: one.manifest.about.clone(),
                about_en: one.manifest.about_en.clone(),
                data: self.store.data_size(&one.manifest.name),
                program: program(&one.manifest),
                groups: groups(&one.manifest),
                offers: one.offers.clone(),
                resident: one.manifest.resident,
                uses: one.manifest.uses.clone(),
                grant: one.manifest.grant.clone(),
                ..self.settings_listed(one)
            })
            .collect();
        for found in self.store.all() {
            // 清单读得了的都在（和内置的同名的除外）
            let installed = (known.iter()).find(|one| {
                one.manifest.name == found.name && matches!(one.origin, Origin::Installed { .. })
            });
            let manifest = installed.map(|one| one.manifest.as_ref());
            let shown = (installed.map(|one| self.settings_listed(one))).unwrap_or_default();
            let taken = self.fixed(&found.name);
            plugins.push(api::Plugin {
                name: found.name.clone(),
                version: manifest.map_or(String::new(), |one| one.version.clone()),
                builtin: false,
                fixed: false,
                state: match taken {
                    true => api::State::Broken,
                    false => found.state,
                },
                span: self.store.span(&found.name),
                note: match taken {
                    true => tr("与随 Kuai 提供的插件同名").to_string(),
                    false => found.note.clone(),
                },
                dev: found.dev,
                newer: found.newer.clone(),
                unchecked: found.unchecked,
                data: self.store.data_size(&found.name),
                source: found.source.clone(),
                store: found.store,
                official: found.store && found.proven && self.library.official(&found.source),
                from: found.from.clone(),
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
                offers: installed.map_or(Vec::new(), |one| self.settled(one)),
                about: manifest.map_or(String::new(), |one| one.about.clone()),
                about_en: manifest.map_or(String::new(), |one| one.about_en.clone()),
                events: manifest.map_or(Vec::new(), |one| one.events.subscribe.clone()),
                unknown: manifest.map_or(Vec::new(), |one| one.unknown.clone()),
                wrong: (manifest.filter(|_| found.dev))
                    .map_or(Vec::new(), |one| super::lint::wrong(&found.dir, one)),
                resident: manifest.is_some_and(|one| one.resident),
                settings: shown.settings,
                values: shown.values,
                set: shown.set,
                run: manifest.map_or(Vec::new(), |one| one.run.clone()),
                needs: manifest.map_or(String::new(), |one| one.needs.clone()),
                needs_en: manifest.map_or(String::new(), |one| one.needs_en.clone()),
                uses: manifest.and_then(|one| one.uses.clone()),
                grant: manifest.map_or_else(Default::default, |one| one.grant.clone()),
                missing: missing(manifest.and_then(|one| one.uses.as_ref()), path.as_deref()),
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
        api::Plugins {
            plugins,
            programs,
            openers: self.contested(),
        }
    }

    /// 启用着、这台上用不了的：声明会运行的程序没有，必填的设置没填。
    pub fn lacks(&self, path: &str) -> Vec<(String, Lack)> {
        let lack = |one: &Known| {
            if let Some(program) = missing(one.manifest.uses.as_ref(), Some(path)).first() {
                return Some(Lack::new(Why::Command, program));
            }
            let shown = self.settings_shown(one);
            let empty = |field: &&fr_core::form::Field| {
                let given = shown.values.contains_key(&field.id) || shown.set.contains(&field.id);
                field.required && field.default.is_none() && !given
            };
            let field = shown.settings.iter().find(empty)?;
            Some(Lack::new(Why::Setting, field.shown()))
        };
        (self.known().iter().filter(|one| one.usable))
            .filter_map(|one| Some((one.manifest.name.clone(), lack(one)?)))
            .collect()
    }

    /// 同 [`Self::settings_shown`]，各台各填的一台一格。
    fn settings_listed(&self, known: &Known) -> api::Plugin {
        let mut shown = self.settings_shown(known);
        self.per_host(known, &mut shown);
        shown
    }

    /// 一个插件的设置给各端看的那几样（别的字段空着）。
    fn settings_shown(&self, known: &Known) -> api::Plugin {
        let fields = &known.manifest.settings;
        let (values, set) = form::public(fields, &self.settings_of(known));
        api::Plugin {
            settings: fields.clone(),
            values,
            set,
            ..api::Plugin::default()
        }
    }

    /// 要一直跑着的（清单 `resident`）、能用而没起着的：起它，歇着的（[`Self::resting`]）不起。代理改了的也要换
    /// （[`Self::get`]）：没有人来取它。握手可能等很久（[`HANDSHAKE`]），另起线程，不挡着调用的人。
    fn keep_residents(self: &Arc<Self>) {
        let wanted: Vec<String> = (self.known().iter())
            .filter(|one| one.usable && one.manifest.resident)
            .map(|one| one.manifest.name.clone())
            .filter(|name| self.up(name).is_none_or(|found| self.rerouted(&found)))
            .collect();
        for name in wanted {
            let lock = self.start_lock(&name);
            let starting = matches!(lock.try_lock(), Err(TryLockError::WouldBlock));
            if starting || self.resting(&name) {
                continue;
            }
            let plugins = self.clone();
            let _ = std::thread::Builder::new()
                .name("plugin-resident".into())
                .spawn(move || drop(plugins.get(&name)));
        }
    }

    /// `plugin.add`：装一个（目录或 git 地址）。装上是未确认的。`dev`：开发模式，不拷进来，直接运行那个
    /// 目录里的代码，不用确认。
    pub fn add(&self, source: &str, dev: bool) -> Result<String, String> {
        let taken = |name: &str| self.reserved(name);
        let name = match dev {
            true => self.store.add_dev(source, &|name| self.fixed(name))?,
            false => {
                let (source, login) = super::source::split_login(source.trim());
                if !login.is_empty()
                    && let Some(name) = self.store.from_source(&source)
                {
                    // 装着了，又给了登录：换令牌。先看看能不能用
                    self.store.remote_head(&source, &login)?;
                    (self.safe.set(&self.store.owner(&name), LOGIN, &login))
                        .map_err(|err| format!("{err:#}"))?;
                    return Ok(name);
                }
                let name = self.store.add(&source, &login, &taken)?;
                // 存不下来的照样装上：更新时再给
                if let Err(err) = self.safe.set(&self.store.owner(&name), LOGIN, &login) {
                    crate::daemon::log(&format!(
                        "Could not save source credentials for plugin {name}: {err:#}"
                    ));
                }
                name
            }
        };
        self.retry(&name);
        self.refresh();
        Ok(name)
    }

    /// `plugin.add` 带 `store`：装插件源 `source`（空的照 [`fr_core::library::choose`] 选）里的 `name`。
    /// 装上是未确认的。
    pub fn add_shelved(&self, name: &str, source: &str) -> Result<(), String> {
        if self.is_builtin(name) && (source.is_empty() || self.library.official(source)) {
            return Err(tf!("插件「{name}」随 Kuai 提供，无需安装", name));
        }
        let shelf = self.library.holding(source, name)?;
        (self.store).add_shelved(name, &shelf, &|name| self.reserved(name))?;
        self.retry(name);
        self.refresh();
        Ok(())
    }

    /// `plugin.store.show`。没说哪个源的，装着的看它自己来的那个源里的；别处装的、源里读不到的，读装着的
    /// 那一份。
    pub fn intro(&self, ask: &ShowAsk) -> Result<Intro, String> {
        let name = ask.name.as_str();
        let found = (ask.source.is_empty())
            .then(|| self.store.one(name))
            .flatten();
        let Some(found) = found else {
            let intro = self.library.intro(&ask.source, name)?;
            return intro.ok_or_else(|| super::library::lost(name));
        };
        let shelved = (found.store).then(|| self.library.intro(&found.source, name));
        Ok(match shelved {
            Some(Ok(Some(intro))) => intro,
            _ => super::library::intro_in(&found.dir),
        })
    }

    /// `plugin.store.shot`：一张配图和它的内容。
    pub fn shot(&self, ask: &shelves::ShotAsk) -> Result<(shelves::ShotInfo, Vec<u8>), String> {
        self.library.shot(ask)
    }

    /// `source.add`：地址里可以带登录。
    pub fn add_source(&self, ask: &sources::Add) -> Result<sources::Source, String> {
        let (url, login) = super::source::split_login(ask.url.trim());
        let login = match ask.header.is_empty() {
            true => login,
            false => ask.value.clone(),
        };
        let ask = sources::Add { url, ..ask.clone() };
        let row = self.library.add(&ask, &login)?;
        // 存不下来的照样加上：重启以后再给
        if let Err(err) = (self.safe).set(&source_owner(&row.url), LOGIN, &login) {
            crate::daemon::log(&format!(
                "Could not save credentials for source {}: {err:#}",
                row.url
            ));
        }
        Ok(row)
    }

    /// `source.remove`：从它装的插件、技能留着，不再有新版。
    pub fn remove_source(&self, url: &str) -> Result<(), String> {
        let (url, _) = super::source::split_login(url.trim());
        self.library.remove(&url)?;
        (self.safe.set(&source_owner(&url), LOGIN, "")).map_err(|err| format!("{err:#}"))
    }

    /// 插件 `name` 来源的登录；没有、读不了是空的。
    fn login(&self, name: &str) -> String {
        let kept = self.safe.get(&self.store.owner(name), LOGIN);
        kept.ok().flatten().unwrap_or_default()
    }

    pub fn update(&self, name: &str) -> Result<(), String> {
        if self.is_builtin(name) {
            return Err(tf!("插件「{name}」随 Kuai 提供，随 Kuai 更新", name));
        }
        // 取的时候照常能用，只在换的那一下停着
        let latest = |url: &str| self.library.latest(url);
        let staged = (self.store).fetch_again(name, &self.login(name), &latest)?;
        // 换上就用不了的不换，现在这份接着用
        let manifest = super::installed::runnable(staged.dir())?;
        if let Some(program) = super::running::lacks(&manifest, staged.dir()) {
            return Err(tf!(
                "新版需要 {program}，此主机上未找到，已保留当前版本",
                program
            ));
        }
        let _changing = self.changing.locked();
        let done = self.halted(name, || self.store.swap(name, staged, None));
        self.retry(name);
        self.refresh();
        done
    }

    /// 装着的、有新版的变没变：开着的页面据此重读。
    pub fn mark(&self) -> String {
        self.store.mark()
    }

    /// 自动更新：Kuai 官方来源里有新版、现在没有开着的连接的。没成的记在 `tried`（名字 → 哪一版、什么时候），
    /// `again` 以后再试。回更新了几个。
    pub fn update_idle(
        &self,
        tried: &mut HashMap<String, (String, Instant)>,
        again: Duration,
    ) -> usize {
        tried.retain(|_, (_, at)| at.elapsed() < again);
        let mut done = 0;
        let official = self.library.official_url();
        for (name, newer, official) in self.store.outdated(&official) {
            let failed = tried
                .get(&name)
                .is_some_and(|(version, _)| *version == newer);
            if !official || failed || self.is_builtin(&name) || self.opens.held(&name) {
                continue;
            }
            match self.update(&name) {
                Ok(()) => {
                    crate::daemon::log(&format!("Updated plugin {name} to {newer}"));
                    done += 1;
                }
                Err(err) => {
                    crate::daemon::log(&format!("Could not update plugin {name}: {err}"));
                    tried.insert(name, (newer, Instant::now()));
                }
            }
        }
        done
    }

    /// `plugin.store.list`。读回来的有新版的，记在装着的那些上：接着的 `plugin.list` 就带着。
    pub fn shelf(&self, ask: &shelves::ListAsk) -> shelves::Listing {
        let (listing, shelves) = self.library.list(ask);
        for shelf in &shelves {
            self.store.check_shelf(shelf);
        }
        listing
    }

    /// 看一遍各个另装的插件的来源里有没有新版（要联网，慢）。`now`：插件源没旧也重新读。结果和上次不一样
    /// 返回 true。
    pub fn check_updates(&self, now: bool) -> bool {
        // 用得着的源各读一遍
        let wanted = self.store.shelves();
        let read = (self.library).read(now, |one| wanted.contains(&key(one.url())));
        let shelved = |url: &str| {
            let one = read.iter().find(|(one, _)| key(one.url()) == key(url));
            one.map(|(_, now)| super::library::whole(now.clone()))
        };
        (self.store).check_updates(&|name| self.login(name), &shelved)
    }

    /// `plugin.export`：把一个另装的插件打成一份。
    pub fn export(&self, name: &str) -> Result<(api::Pack, Vec<u8>), String> {
        self.store.export(name)
    }

    /// `plugin.import`：装一份打好的。装上是未确认的。
    pub fn import(&self, pack: &api::Pack, bytes: &[u8]) -> Result<String, String> {
        let has = |source: &str, name: &str, tree: &str| self.library.has(source, name, tree);
        let name = (self.store).import(pack, bytes, &|name| self.reserved(name), &has)?;
        self.retry(&name);
        self.refresh();
        Ok(name)
    }

    /// 早就卸载了的 `name`：删掉那时留下的设置、密码、数据。
    fn clear(&self, name: &str) -> Result<(), String> {
        let dir = (self.store.data_dir(name)).filter(|dir| valid_name(name) && dir.is_dir());
        let said = |err: anyhow::Error| format!("{err:#}");
        let secrets = self.safe.forget(name, "").map_err(said)?;
        let mut settings = self.settings.locked();
        let kept = settings.get().contains_key(name);
        if kept {
            (settings.change(|all| drop(all.remove(name)))).map_err(said)?;
        }
        drop(settings);
        let shared = self.share.clear(name).map_err(said)?;
        let places = self.places.clear(name);
        if !(secrets || kept || shared || places || dir.is_some()) {
            return Err(tf!("插件「{name}」未安装，也没有留下设置和数据", name));
        }
        if let Some(dir) = dir {
            super::tree::remove(&dir);
        }
        self.forges.dropped(name);
        Ok(())
    }

    /// `data`：它保存的数据、填的设置（里面有口令、令牌）一起删；已经卸载了的，删留下的那些。
    pub fn remove(&self, name: &str, data: bool) -> Result<(), String> {
        let _changing = self.changing.locked();
        self.take_out(name, data)
    }

    fn take_out(&self, name: &str, data: bool) -> Result<(), String> {
        if self.is_builtin(name) {
            return Err(tf!("插件「{name}」随 Kuai 提供，不能卸载", name));
        }
        if data && self.store.one(name).is_none() {
            return self.clear(name);
        }
        let owner = self.store.owner(name);
        let rest = || {
            let mut settings = self.settings.locked();
            let done = match data {
                true => (self.safe.forget(name, "")).and_then(|_| {
                    match settings.get().contains_key(name) {
                        true => settings.change(|all| drop(all.remove(name))),
                        false => Ok(()),
                    }
                }),
                // 来源不记着了，它的登录留着没用
                false => self.safe.set(&owner, LOGIN, ""),
            };
            done.map_err(|err| format!("{err:#}"))
        };
        let done = self.halted(name, || self.store.remove(name, data, rest));
        if data && done.is_ok() {
            self.forges.dropped(name);
            self.places.clear(name);
            if let Err(err) = self.share.clear(name) {
                crate::daemon::log(&format!("Plugin {name}: {err:#}"));
            }
        }
        self.retry(name);
        self.refresh();
        if done.is_ok() {
            // 有人正跟着看的，重新装上了接着看
            self.journal(name).clear();
        }
        done
    }

    /// 停下它的进程（[`Self::halted`]）。
    fn halt(&self, name: &str) {
        self.halted(name, || ());
    }

    /// 停下它的进程，做完 `then` 之前不再起：Windows 上运行着的，目录删不掉、改不了名，数据目录里它开着的
    /// 文件也是。正在起的等它起完再停。
    fn halted<T>(&self, name: &str, then: impl FnOnce() -> T) -> T {
        let starting = self.start_lock(name);
        let _starting = starting.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = (self.running.lock().unwrap_or_else(|e| e.into_inner())).remove(name);
        if let Some(stopped) = stopped {
            stopped.stop();
        }
        then()
    }

    pub fn enable(&self, name: &str, digest: &str) -> Result<(), String> {
        let _changing = self.changing.locked();
        let done = match self.is_builtin(name) {
            true => {
                let span = self.store.span(name).with(self.store.me());
                self.store.set_span(name, span, true)
            }
            false => self.store.enable(name, digest),
        };
        self.retry(name);
        self.refresh();
        done
    }

    /// 在各台上都停用。
    pub fn disable(&self, name: &str) -> Result<(), String> {
        self.spread(name, Span::none())
    }

    /// `plugin.span`：改成用在 `span` 这几台上，各台共用。
    pub fn spread(&self, name: &str, span: Span) -> Result<(), String> {
        let _changing = self.changing.locked();
        let builtin = self.is_builtin(name);
        let done = match builtin || self.store.one(name).is_some() {
            false => Err(tf!("插件「{name}」未安装", name)),
            true if self.fixed(name) && span.hosts().is_some() => {
                Err(tf!("Kuai 依赖插件「{name}」，不能停用", name))
            }
            true => self.store.set_span(name, span, builtin),
        };
        self.retry(name);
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
        self.store.pick(program, group, plugin)?;
        self.refresh();
        Ok(())
    }

    /// 心跳，顺带结束没人用的。隔 [`BEAT`] 调用一次；`used` 是有会话在用的插件；有东西开着的
    /// （[`Opens`]）也不算没人用。
    pub fn beat(self: &Arc<Self>, used: &HashSet<String>) {
        // 别处直接改了状态文件的，这时看到
        crate::proxy::current();
        self.keep_residents();
        let opens = self.opens.used();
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
                .filter(|name| !self.is_builtin(name))
                .any(|name| self.store.usable(name).is_err());
            if changed {
                self.refresh();
            }
        }
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let quit: Vec<String> = (running.iter())
            .filter(|(_, plugin)| !plugin.alive())
            .map(|(name, _)| name.clone())
            .collect();
        let gone: Vec<Arc<Running>> = (running.extract_if(|name, plugin| {
            // 不记成刚用过：代理改了要换的，看的是真的闲没闲着（[`Self::rerouted`]）
            let kept = used.contains(name) || opens.contains(name) || residents.contains(name);
            plugin.alive() && (!kept && plugin.idle() >= IDLE || !plugin.ping())
        }))
        .map(|(_, plugin)| plugin)
        .collect();
        let steady: Vec<String> = (running.iter())
            .filter(|(_, plugin)| plugin.alive() && plugin.started.elapsed() >= QUICK)
            .map(|(name, _)| name.clone())
            .collect();
        drop(running);
        (self.failures()).retain(|name, _| !steady.contains(name));
        if !gone.is_empty() || !quit.is_empty() {
            // 卡住的要等一阵才结束：不挡着调用的人
            let plugins = self.clone();
            let _ = std::thread::Builder::new()
                .name("plugin-stop".into())
                .spawn(move || {
                    quit.iter().for_each(|name| plugins.bury(name));
                    gone.iter().for_each(|plugin| plugin.stop());
                });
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

    /// 都停掉，等它们退出，之后不再起新的（[`Self::closing`]）。返回还没取走的、停的时候说的触发器的事。
    pub fn stop_all(&self) -> Vec<(String, TriggerNews)> {
        // 先拦住再拿：正在起的要么已经在表里，要么起完看到不该起了
        self.closing.store(true, Ordering::SeqCst);
        let all: Vec<(String, Arc<Running>)> = {
            let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            running.drain().collect()
        };
        // 一起停：卡住的要等一阵，升级时新的常驻进程在等着接手
        std::thread::scope(|scope| {
            let stopping: Vec<_> = (all.iter())
                .map(|(name, plugin)| {
                    scope.spawn(move || {
                        plugin.stop();
                        let last = plugin.last_triggers();
                        last.into_iter().map(|news| (name.clone(), news))
                    })
                })
                .collect();
            (stopping.into_iter())
                .filter_map(|one| one.join().ok())
                .flatten()
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::{Screen, View, ViewAsk};
    use serde_json::{Value, json};

    /// 官方插件源里也有同名的一个：带图标、密码类的设置。
    const SHARED: Builtin = Builtin {
        manifest: r#"
protocol = 4
name = "shared"
version = "2.0.0"

[[setting]]
id = "token"
label = "令牌"
kind = "secret"

[[link]]
id = "issue"
name = "议题"
icon = "issue.svg"
pattern = '#(\d+)'
url = "https://example.com/{1}"
"#,
        icons: &[("issue.svg", "<svg id=\"own\"/>")],
        agent: || agent_claude::Claude::new(),
        shelf: true,
    };

    /// 只在别的系统上有用的不列出来。
    #[test]
    fn 这种系统上什么都不提供的_不登记() {
        let listed = |os: &str| {
            let own = format!("name = \"议题\"\nos = [\"{os}\"]");
            let text = SHARED.manifest.replace("name = \"议题\"", &own);
            let one = Builtin {
                manifest: text.leak(),
                ..SHARED
            };
            !Plugins::with([one].iter()).builtin.is_empty()
        };
        assert_eq!(listed("windows"), cfg!(windows));
        assert_eq!(listed("linux"), cfg!(target_os = "linux"));
    }

    /// 编进来的和官方插件源里同名的那个：功能点、设置、图标都一样，版本更新。装过那一份的换过来，存着的都接得上。
    #[test]
    fn 编进来的和插件库里的同名插件对得上() {
        let shelf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/official/plugins");
        for one in (BUILTIN.iter().copied().flatten()).filter(|one| one.shelf) {
            let own = built_in(one).unwrap();
            let name = &own.manifest.name;
            let dir = shelf.join(name);
            let text = std::fs::read_to_string(dir.join("plugin.toml")).unwrap();
            let theirs = own_program(Manifest::parse(&text).unwrap());
            // 随 Kuai 提供的页面不放在标题栏上：人人都有的，用得着再打开。提交的菜单里 Kuai 自己就有
            // 「复制提交链接」，不放 permalink 的
            let plain = |mut offers: Vec<Offer>| {
                for one in &mut offers {
                    one.plugin.clear();
                    one.builtin = false;
                    match &mut one.what {
                        What::Page { bar } => *bar = false,
                        What::Command { wheres, .. } if name == "permalink" => {
                            wheres.retain(|place| place != "commit");
                        }
                        _ => {}
                    }
                }
                serde_json::to_value(offers).unwrap()
            };
            let offers = offers_of(&theirs, Some(&dir));
            assert_eq!(plain(own.offers.clone()), plain(offers), "{name}");
            let own = &own.manifest;
            assert_eq!(own.settings, theirs.settings, "{name}");
            assert_eq!(own.agent, theirs.agent, "{name}");
            if name != "permalink" {
                assert_eq!(
                    (&own.about, &own.about_en),
                    (&theirs.about, &theirs.about_en)
                );
            }
            assert_eq!(
                (own.resident, &own.events),
                (theirs.resident, &theirs.events)
            );
            let version = |manifest: &Manifest| Version::parse(&manifest.version).unwrap();
            assert!(version(own) > version(&theirs), "{name}");
            assert!(own.run.is_empty() && own.needs.is_empty(), "{name}");
        }
    }

    #[test]
    fn 随_kuai_提供的_能停用_另装了同名的让开_从官方源装过的换成它() {
        let root = std::env::temp_dir().join(format!("kuai-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let own = Builtin {
            manifest: agent_claude::MANIFEST,
            icons: &[],
            shelf: false,
            ..SHARED
        };
        let open = || {
            let plugins = Plugins::with([own, SHARED].iter());
            plugins.load(home.clone());
            plugins
        };
        let plugins = open();
        let row = |plugins: &Plugins, name: &str| {
            let list = plugins.list().plugins;
            let mut found = list.into_iter().filter(|one| one.name == name);
            let one = found.next().unwrap();
            assert!(found.next().is_none(), "{name} 只有一行");
            one
        };
        let icon = |plugins: &Plugins| {
            let offers = plugins.offers();
            let found = offers.iter().find(|one| one.plugin == "shared");
            found.map(|one| one.icon.clone())
        };

        // 停用、启用：重开还在；别处依赖着的不能停用；都不能卸载，也不用装
        assert_eq!(icon(&plugins).as_deref(), Some("<svg id=\"own\"/>"));
        let one = row(&plugins, "shared");
        assert!(one.builtin && !one.fixed && one.state == api::State::Enabled);
        plugins.disable("shared").unwrap();
        assert!(plugins.disable("claude-official").is_err());
        assert_eq!(plugins.state("shared"), Some(api::State::Disabled));
        assert!(icon(&plugins).is_none() && plugins.get("shared").is_err());
        let plugins = open();
        assert_eq!(row(&plugins, "shared").state, api::State::Disabled);
        plugins.enable("shared", "").unwrap();
        assert!(icon(&plugins).is_some());
        assert!(row(&plugins, "claude-official").fixed);
        assert!(plugins.remove("shared", false).is_err());
        assert!(plugins.add_shelved("shared", "").is_err());

        // 从别处装同名的不行，开发模式可以：它在的时候随 Kuai 提供的让开
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let text = SHARED.manifest.replace("2.0.0", "1.0.0");
        std::fs::write(source.join("plugin.toml"), &text).unwrap();
        std::fs::write(source.join("issue.svg"), "<svg id=\"dev\"/>").unwrap();
        let from = source.to_string_lossy().into_owned();
        assert!(plugins.add(&from, false).is_err());
        plugins.add(&from, true).unwrap();
        assert_eq!(icon(&plugins).as_deref(), Some("<svg id=\"dev\"/>"));
        let one = row(&plugins, "shared");
        assert!(!one.builtin && one.dev && one.version == "1.0.0");
        plugins.remove("shared", false).unwrap();
        assert!(row(&plugins, "shared").builtin);
        drop(plugins);

        // 从官方源装过的：换成随 Kuai 提供的，存着的密码、数据接着用；停用着的还是停用
        let installed = |enabled: bool| {
            let dir = home.join("plugins/shared");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("plugin.toml"), &text).unwrap();
            let entry = json!({
                "source": shelves::OFFICIAL, "path": "plugins/shared", "taken": "x",
                "enabled": enabled, "confirmed": "y",
            });
            let file = json!({ "plugins": { "shared": entry } });
            std::fs::write(home.join("plugins.json"), file.to_string()).unwrap();
        };
        let owner = Owner::new("shared", shelves::OFFICIAL);
        for (enabled, state) in [(true, api::State::Enabled), (false, api::State::Disabled)] {
            installed(enabled);
            let data = home.join("plugin-data/shared");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("kept.json"), "{}").unwrap();
            let plugins = open();
            plugins.safe.set(&owner, "setting/token", "s3cret").unwrap();
            let one = row(&plugins, "shared");
            assert!(one.builtin && one.version == "2.0.0" && one.data == Some(2));
            assert_eq!((one.state, one.set), (state, vec!["token".to_string()]));
            assert!(!home.join("plugins/shared").exists());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 起不来的_歇着的时候不再起_自己要起的和用户要的分开() {
        let root = std::env::temp_dir().join(format!("kuai-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let manifest = |run: &str| {
            format!("protocol = 4\nname = \"broken\"\nversion = \"0.1.0\"\nrun = [\"{run}\"]\n")
        };
        std::fs::write(source.join("plugin.toml"), manifest("kuai-no-such-program")).unwrap();
        let plugins = Arc::new(Plugins::default());
        plugins.load(root.join("home"));
        plugins.add(&source.to_string_lossy(), true).unwrap();
        let times = || plugins.failures().get("broken").map_or(0, |one| one.times);
        let first = plugins.steady("broken").err().unwrap();
        // 隔一会就来要一次的：歇着，回上次的错；用户要的马上再试
        assert_eq!(plugins.steady("broken").err().unwrap(), first);
        assert!(times() == 1 && plugins.resting("broken"));
        assert!(plugins.get("broken").is_err() && times() == 2);
        // 几个一起等的：前面那个没起来，后面的不再各起一遍
        let lock = plugins.start_lock("broken");
        let held = lock.lock().unwrap();
        let ready = Arc::new(std::sync::Barrier::new(4));
        let waiting: Vec<_> = (0..3)
            .map(|_| {
                let (plugins, ready) = (plugins.clone(), ready.clone());
                std::thread::spawn(move || {
                    ready.wait();
                    plugins.get("broken").is_err()
                })
            })
            .collect();
        ready.wait();
        std::thread::sleep(Duration::from_millis(100));
        drop(held);
        assert!(waiting.into_iter().all(|one| one.join().unwrap()));
        assert_eq!(times(), 3);
        // 开发模式的改了文件，不等歇完就再试
        std::fs::write(
            source.join("plugin.toml"),
            manifest("kuai-no-such-program-2"),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        assert!(!plugins.resting("broken"));

        // 起来没多久就自己退了的，也算没起来；被停下的不算
        let up = plugins.get("claude-official").unwrap();
        up.close();
        let err = plugins.steady("claude-official").err().unwrap();
        assert_eq!(err, exited());
        assert!(plugins.get("claude-official").unwrap().alive());
        assert!(!plugins.resting("claude-official"));
        plugins.retry("claude-official");
        plugins.halt("claude-official");
        assert!(plugins.steady("claude-official").unwrap().alive());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 文件预览_照扩展名找插件_坏文件报的是坏文件() {
        let plugins = Plugins::default();
        let openers = plugins.openers();
        let by = |name: &str| openers.of("preview", name).map(|one| one.plugin.clone());
        assert_eq!(by("a.DOCX").as_deref(), Some("office-official"));
        assert_eq!(by("b.xlsm").as_deref(), Some("office-official"));
        assert!(by("a.txt").is_none() && by("docx").is_none());
        let hosted = plugins.hosted().offers;
        assert!(hosted.iter().any(|one| one.plugin == "office-official"));
        // 只做预览的不算哪家程序的提供方
        let list = plugins.list();
        assert!(list.programs.iter().all(|one| !one.program.is_empty()));
        let office = (list.plugins.iter()).find(|one| one.name == "office-official");
        assert_eq!(office.unwrap().offers.len(), 4);

        let file = std::env::temp_dir().join(format!("kuai-preview-{}.docx", std::process::id()));
        std::fs::write(&file, b"not a zip").unwrap();
        let ask = fr_plugin::proto::PreviewAsk {
            path: file.to_string_lossy().into_owned(),
            limit: 1024,
            ..Default::default()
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
        while running.pongs() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(running.pongs(), 1);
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
name = "opencode-alt"
version = "0.3.0"
run = ["node", "main.js"]

[agent]
for = "opencode"

[[agent.group]]
id = "screen"
ranges = [{ since = "2.0.0" }]
features = [{ id = "view" }]

[[agent.group]]
id = "quota"
features = [{ id = "quota" }]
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
        let digest = plugins.store.one("opencode-alt").unwrap().digest;
        plugins.enable("opencode-alt", &digest).unwrap();
        let by = |group: Group| {
            (plugins.pick("opencode", group, None)).map(|manifest| manifest.name.clone())
        };
        assert_eq!(by(Group::Screen).as_deref(), Some("opencode-official"));
        // 有没有得换：画面这一组有第二家，会话那一组没有
        assert_eq!(
            plugins.standby("opencode", Group::Screen, None),
            (true, true)
        );
        assert_eq!(
            plugins.standby("opencode", Group::Session, None),
            (true, false)
        );

        // 这一组只有它一家：不换（换了就没人做了）
        assert!(!plugins.failed("opencode", Group::Quota, "opencode-alt", None));
        assert_eq!(by(Group::Quota).as_deref(), Some("opencode-alt"));
        // 有别的候选：换下一家，「AI 程序」页写着谁起不来
        assert!(plugins.failed("opencode", Group::Screen, "opencode-official", None));
        assert_eq!(by(Group::Screen).as_deref(), Some("opencode-alt"));
        let listed = plugins.list();
        let opencode = (listed.programs.iter()).find(|one| one.program == "opencode");
        let screen = (opencode.unwrap().groups.iter()).find(|group| group.group == "screen");
        assert_eq!(screen.unwrap().down, "opencode-official");
        assert_eq!(screen.unwrap().by, "opencode-alt");
        // 别的组不受影响；新选的那家也起不来：不再换
        assert_eq!(by(Group::Session).as_deref(), Some("opencode-official"));
        assert!(!plugins.failed("opencode", Group::Screen, "opencode-alt", None));
        assert_eq!(by(Group::Screen).as_deref(), Some("opencode-alt"));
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
        let offers: Vec<&str> = one.offers.iter().map(|one| one.shown()).collect();
        assert_eq!(offers, ["写入文件"]);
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
        // 密码没带来是不改，带来空的是清掉（必填的不让清）；别的没带来就是清掉。另一个进程读得到存下的
        let cleared = plugins.configure("events-test", &values(&[("token", "")]));
        assert!(cleared.is_err());
        plugins.configure("events-test", &values(&[])).unwrap();
        let again = Plugins::default();
        again.load(root.join("home"));
        let known = again.find("events-test").unwrap();
        assert_eq!(again.settings_of(&known), values(&[("token", "s3cret")]));
        // 密码不在设置文件里；以前写在里面的，读进来就搬走
        let kept = || std::fs::read_to_string(root.join("home").join(SETTINGS)).unwrap();
        assert!(kept().contains("events-test") && !kept().contains("s3cret"));
        let old = r#"{"events-test":{"token":"0ld","prefix":"b"}}"#;
        std::fs::write(root.join("home").join(SETTINGS), old).unwrap();
        let again = Plugins::default();
        again.load(root.join("home"));
        assert!(kept().contains("prefix") && !kept().contains("0ld"));
        assert_eq!(
            again.settings_of(&known),
            values(&[("token", "0ld"), ("prefix", "b")])
        );
        assert!(plugins.configure("claude-official", &filled).is_err());

        // 起不来的过一阵才自己再试；改了设置、重新启用的马上试
        let rest = || plugins.note_failed("events-test", RpcError::other("没起来"), false);
        rest();
        assert!(plugins.resting("events-test"));
        plugins.configure("events-test", &filled).unwrap();
        assert!(!plugins.resting("events-test"));
        rest();
        let digest = find(&plugins).digest;
        plugins.enable("events-test", &digest).unwrap();
        assert!(!plugins.resting("events-test"));

        // 卸载：设置留着，再装回来还在；连数据一起删的，设置（里面有令牌）也删
        plugins.remove("events-test", false).unwrap();
        assert!(kept().contains("events-test"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        assert_eq!(find(&plugins).set, ["token"]);
        plugins.remove("events-test", true).unwrap();
        assert!(!kept().contains("events-test"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        assert!(find(&plugins).set.is_empty());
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
            (plugins.pick("opencode", group, None)).map(|manifest| manifest.name.clone())
        };
        let official = Some("opencode-official".to_string());
        let alt = Some("opencode-alt".to_string());

        // 装上是未确认的：不参加选择，也指定不了
        assert_eq!(
            plugins.add(&source.to_string_lossy(), false).unwrap(),
            "opencode-alt"
        );
        let listed = plugins.list();
        let one = listed.plugins.iter().find(|one| one.name == "opencode-alt");
        let one = one.unwrap().clone();
        assert_eq!(one.state, api::State::Unconfirmed);
        assert_eq!((one.program.as_str(), one.groups.len()), ("opencode", 2));
        assert_eq!(by(Group::Quota), None);
        assert!(plugins.set_pick("opencode", "", "opencode-alt").is_err());
        assert!(plugins.get("opencode-alt").is_err());

        // 确认以后：编进来的在前；编进来的不做的组由它做
        plugins.enable("opencode-alt", &one.digest).unwrap();
        assert_eq!(by(Group::Screen), official);
        assert_eq!(by(Group::Quota), alt);
        let opencode = |list: &api::Plugins| {
            (list.programs.iter())
                .find(|one| one.program == "opencode")
                .unwrap()
                .clone()
        };
        let screen = |program: &api::ProgramImpl| {
            (program.groups.iter())
                .find(|group| group.group == "screen")
                .unwrap()
                .clone()
        };
        let listed = opencode(&plugins.list());
        assert_eq!(
            screen(&listed).candidates,
            ["opencode-official", "opencode-alt"]
        );
        assert_eq!(screen(&listed).by, "opencode-official");

        // 整家指定它：它做的组归它，它不做的组照自动
        plugins.set_pick("opencode", "", "opencode-alt").unwrap();
        assert_eq!(by(Group::Screen), alt);
        assert_eq!(by(Group::Session), official);
        // 版本罩不住的：这一组没人做，不落到别家
        let old = Version::parse("1.9.0");
        assert!(
            plugins
                .pick("opencode", Group::Screen, old.as_ref())
                .is_none()
        );
        // 单个组另选
        plugins
            .set_pick("opencode", "screen", "opencode-official")
            .unwrap();
        assert_eq!(by(Group::Screen), official);
        let listed = opencode(&plugins.list());
        assert_eq!(listed.pick, "opencode-alt");
        assert_eq!(screen(&listed).pick, "opencode-official");
        plugins.set_pick("opencode", "screen", "").unwrap();
        assert_eq!(by(Group::Screen), alt);
        // 指定的得做这家、这一组
        assert!(plugins.set_pick("codex", "", "opencode-alt").is_err());
        assert!(
            plugins
                .set_pick("opencode", "session", "opencode-alt")
                .is_err()
        );
        assert!(
            plugins
                .set_pick("opencode", "nope", "opencode-alt")
                .is_err()
        );

        // 文件变了：要重新确认，起不来；指定着它的组没人做
        let dir = root.join("home/plugins/opencode-alt");
        std::fs::write(dir.join("main.js"), "// changed").unwrap();
        let err = plugins.get("opencode-alt").err().unwrap();
        assert!(err.message.contains("opencode-alt"), "{}", err.message);
        assert_eq!(by(Group::Screen), None);
        assert_eq!(by(Group::Session), official);
        let listed = plugins.list();
        let one = listed.plugins.iter().find(|one| one.name == "opencode-alt");
        assert_eq!(one.unwrap().state, api::State::Changed);

        // 停用：指定它的选择去掉，回到编进来的
        plugins.disable("opencode-alt").unwrap();
        assert_eq!(by(Group::Screen), official);
        assert_eq!(opencode(&plugins.list()).pick, "");

        // 和编进来的同名的装不上
        let same = root.join("same");
        std::fs::create_dir_all(&same).unwrap();
        std::fs::write(
            same.join("plugin.toml"),
            ALT.replace("opencode-alt", "opencode-official"),
        )
        .unwrap();
        assert!(plugins.add(&same.to_string_lossy(), false).is_err());
        assert!(!root.join("home/plugins/opencode-official").exists());

        plugins.remove("opencode-alt", false).unwrap();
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
name = "aide-agent"
version = "1.0.0"
run = ["node", "main.js"]

[program]
id = "aide"
name = "Aide"
bins = ["aide"]
wait = 4

[agent]
for = "aide"

[[agent.group]]
id = "session"
features = [{ id = "launch" }, { id = "records" }]
"#;
        std::fs::write(source.join("plugin.toml"), text).unwrap();
        let plugins = Plugins::default();
        plugins.load(root.join("home"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        // 没启用：不报，各端照次数知道多了一个
        let before = plugins.hosted();
        assert_eq!(before.turn, 1);
        assert!(before.extra.is_empty());
        assert_eq!(before.chats, ["agy", "claude", "codex", "opencode", "pi"]);
        let listed = plugins.list();
        let one = listed.plugins.iter().find(|one| one.name == "aide-agent");
        let one = one.unwrap();
        assert_eq!(one.program, "aide-agent/aide");
        // 没启用时各端的程序表里还没有它：名字随列表带上
        assert_eq!(one.program_name, "Aide");
        assert!(
            listed.plugins[0].program_name.is_empty(),
            "做表里的程序的不带"
        );
        plugins.enable("aide-agent", &one.digest).unwrap();
        let hosted = plugins.hosted();
        assert_eq!(hosted.turn, 2, "读列表不算");
        assert_eq!(hosted.extra.len(), 1);
        let own = &hosted.extra[0];
        assert_eq!(
            (own.id.as_str(), own.name.as_str()),
            ("aide-agent/aide", "Aide")
        );
        assert_eq!(
            (own.bins.as_slice(), own.wait),
            (&["aide".to_string()][..], Some(4))
        );
        assert!(hosted.chats.contains(&"aide-agent/aide".to_string()));
        let by = plugins.pick("aide-agent/aide", Group::Session, None);
        assert_eq!(by.unwrap().name, "aide-agent");
        assert!(plugins.knows("aide-agent/aide") && !plugins.knows("aide"));
        let listed = plugins.list();
        assert!(
            listed
                .programs
                .iter()
                .any(|one| one.program == "aide-agent/aide")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 自己定义的程序后来进了程序表_照表里的() {
        let own = |id: &str| {
            let text = format!(
                "protocol = 4\nname = \"x-agent\"\nversion = \"1.0.0\"\nrun = [\"node\", \"main.js\"]\n\
                 [program]\nid = \"{id}\"\nname = \"X\"\nbins = [\"{id}\"]\n[agent]\nfor = \"{id}\"\n\
                 [[agent.group]]\nid = \"session\"\nfeatures = [{{ id = \"caps\" }}]\n"
            );
            let manifest = own_program(Manifest::parse(&text).unwrap());
            let agent = manifest.agent.unwrap().program;
            (agent, manifest.program.is_some())
        };
        assert_eq!(own("aide"), ("x-agent/aide".to_string(), true));
        assert_eq!(own("pi"), ("pi".to_string(), false));
    }
}
