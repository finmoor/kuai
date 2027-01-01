//! 运行环境（插件清单里的 `[[runner]]`）：起程序以前请插件把它包起来（`runner.wrap`），在终端里运行包好的；程序
//! 退出了请插件收拾（`runner.done`）。
//!
//! 里面的进程从外面看不见，所以这样的会话不照进程认：会话号由 kuaid 起，交给程序家的启动计划；终端里在跑
//! 的是包好的那条命令，照它的参数认（[`crate::term::Session::inside`]），报成里面的程序。起它的命令、选的运行
//! 环境记在会话登记里（[`Wrapped`]、`SessionStart::runner`），恢复、「继续」时重新包一次。
//!
//! 要收拾的另记在 `~/.kuai/runners.json`（[`Runs`]）：常驻进程被结束、升级、重启以后照着补。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::form;
use fr_core::i18n::{tr, trc};
use fr_core::offers::{Offer, What};
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::runners::{Kind, Kinds, Picked};
use fr_core::task::{Launch, Shell};
use fr_core::tf;
use fr_plugin::proto::{
    Ctx, Inside, LaunchAsk, Mount, MountMode, Plan, Ref, Refused, RunnerAsk, RunnerDone,
    RunnerPlan, TerminalPlan,
};
use fr_plugin::rpc::RpcError;
use serde::{Deserialize, Serialize};

use super::points::failed;
use super::running::{find_in, search_path};
use super::{Inner, MISSES, Native, ctx_of, talk};
use crate::sync::LockExt as _;
use crate::term::{Procs, Registry};

/// 包好以后最多过这么久终端要开出来。新工作树先运行准备命令，最长等半小时；开不成的马上就放手（[`Held`]）
const HOLD: Duration = Duration::from_secs(3600);
/// 常驻进程起来以后过一会儿才收拾上次留下的：接回来的终端先登记好
const SETTLE: Duration = Duration::from_secs(5);
/// 开着的终端里一直没见它起来的，过这么久当作起来过又退出了：一起来就报错的看不到
const UNSEEN: Duration = Duration::from_secs(600);
/// 没收拾成的，隔多久再叫：一次比一次久，叫了这么多次还不成的等下次启动
const AGAIN: Duration = Duration::from_secs(10);
const TRIES: u32 = 8;

/// 一次包好的：跟着会话登记（`crate::names`）存着。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrapped {
    /// `runner.wrap`、`runner.done` 的编号
    pub key: String,
    /// 哪一种：「插件/编号」
    pub runner: String,
    /// 里面跑的程序：程序表里的是它的命令名
    pub program: String,
    /// 里面的程序和参数
    pub argv: Vec<String>,
    /// 包好的
    pub outer: Vec<String>,
    pub cwd: String,
    /// 带了哪些 MCP 服务：哪次启动（[`crate::mcp::attach`]），没带的空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub carried: String,
    /// 接着、新起的会话号；程序指定不了的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 程序的配置目录
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl Wrapped {
    pub fn inside(&self) -> Inside {
        Inside {
            key: self.key.clone(),
            cwd: self.cwd.clone(),
        }
    }

    /// 命令行 `args` 是包好的那条：起它的可能是个包装脚本，后面可能接着第一句话。
    pub fn is(&self, args: &[String]) -> bool {
        let own = self.outer.get(1..).unwrap_or_default();
        !own.is_empty() && args.windows(own.len()).any(|part| part == own)
    }
}

/// 要放进运行环境的。
#[derive(Default)]
pub struct Want<'a> {
    pub picked: Picked,
    /// 没包的命令
    pub command: &'a str,
    /// 哪家程序；没给的照命令认
    pub program: Option<Program>,
    /// 不是一行命令、已经拆好的：定时任务的种类给的
    pub argv: Vec<String>,
    pub cwd: &'a str,
    /// 对话里选的模型、思考深度、权限模式
    pub options: BTreeMap<String, serde_json::Value>,
    /// 接着这个对话，参数由程序家的插件给
    pub resume: Option<Ref>,
    /// 另外要带进去的变量
    pub env: BTreeMap<String, String>,
    /// 转交的记录在哪
    pub handoff: Option<String>,
    /// 要开成对话：只能在终端里用的不包
    pub chat: bool,
    /// 接着终端
    pub tty: bool,
}

/// 包好的一次。记进会话（`Session::wrap`）以前不要放手：放手了就当没用上，请插件收拾。
pub struct Boxed {
    pub wrapped: Wrapped,
    /// 没包的命令，带上启动计划加的参数，去掉会话号：记进会话登记，恢复、「继续」照它再包
    pub command: String,
    /// 带上插件给的那一句
    pub picked: Picked,
    /// 程序家的启动计划；没有 agent 实现的没有
    pub plan: Option<Plan>,
    /// 开终端时设上
    pub env: Vec<(String, String)>,
    _held: Held,
}

/// 占着：包好了、终端还没开出来。
struct Held(Arc<Inner>, String);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.wraps.release(&self.1);
    }
}

impl Boxed {
    /// 第一句话能接在后面当参数。
    pub fn takes_prompt(&self) -> bool {
        self.wrapped.outer.ends_with(&self.wrapped.argv)
    }

    /// 在 `shell` 里要输入的：原来是 `own`，换成包好的。
    pub fn launch(&self, own: &Launch, shell: Shell) -> Result<Launch> {
        let outer = shell.argv_line(&self.wrapped.outer).map_err(|word| {
            refused(tf!(
                "无法在此主机的 shell 中原样传入参数 {word}。请将命令写成一行。",
                word = word
            ))
        })?;
        let launch = own.wrapped(outer, self.takes_prompt());
        match launch.exits && launch.prompt != own.prompt {
            // 答完就退出的程序只能在命令里带上提示词
            true => Err(refused(tr("此运行环境不支持传入提示词"))),
            false => Ok(launch),
        }
    }
}

/// 程序家的启动计划里有做不到的：回给人看的一句。
pub fn unmet(
    plan: &Plan,
    options: &BTreeMap<String, serde_json::Value>,
    chat: bool,
) -> Option<String> {
    let given = |name: &str| options.get(name).and_then(|value| value.as_str());
    // 启动时指定不了速度的：选了标准的不用管
    let fine = |one: &Refused| match one.option.as_str() {
        "tier" => given("tier") == Some(fr_core::agent::TIER_STANDARD),
        "chat" => !chat,
        _ => false,
    };
    let one = plan.refused.iter().find(|one| !fine(one))?;
    Some(match one.option.as_str() {
        "tier" => tr("暂不支持在对话中更换速度，请切换到终端").to_string(),
        _ => fr_core::i18n::either(&one.why, &one.why_en, &one.option).to_string(),
    })
}

fn missing(plugin: &str) -> anyhow::Error {
    let text = tf!("需要插件「{name}」", name = plugin);
    ApiError::new(ErrorCode::Unsupported, text)
        .with_details(serde_json::json!({ "plugin": plugin }))
        .into()
}

fn refused(text: impl Into<String>) -> anyhow::Error {
    ApiError::new(ErrorCode::Failed, text).into()
}

/// 命令拆不开，放不进去。
fn knotted(knot: fr_core::runners::Knot) -> anyhow::Error {
    refused(knot.refused(trc("句首", "命令")))
}

impl Native {
    /// `runner.kinds`：能用的运行环境。
    pub fn runner_kinds(&self) -> Kinds {
        let own = |offer: &Offer| matches!(offer.what, What::Runner {});
        let kind = |offer: Offer| Kind {
            key: offer.key(),
            name: offer.shown().to_string(),
            fields: offer.fields,
        };
        Kinds {
            runners: (self.0.plugins.offers().into_iter())
                .filter(own)
                .map(kind)
                .collect(),
        }
    }

    fn runner(&self, picked: &Picked) -> Result<(Offer, form::Values)> {
        let (plugin, id) = picked.split();
        let offer = (self.0.plugins.offer(plugin, "runner", id)).ok_or_else(|| missing(plugin))?;
        let values = form::filled(&offer.fields, &picked.values);
        form::check(&offer.fields, &values).map_err(refused)?;
        Ok((offer, values))
    }

    /// 选的 `picked` 在不在、要填的填了没有，命令 `command` 拆不拆得开。
    pub fn check_runner(&self, picked: &Picked, command: Option<&str>) -> Result<()> {
        self.runner(picked)?;
        if let Some(command) = command {
            fr_core::runners::parts(command, &fr_core::dir::home(), cfg!(windows))
                .map_err(knotted)?;
        }
        Ok(())
    }

    /// 包起来。包不成的写明为什么。
    pub fn wrap(&self, want: Want) -> Result<Boxed> {
        let home = fr_core::dir::home();
        let (offer, values) = self.runner(&want.picked)?;
        let parts = match want.argv.is_empty() {
            true => fr_core::runners::parts(want.command, &home, cfg!(windows)).map_err(knotted)?,
            false => fr_core::runners::Parts {
                argv: want.argv.clone(),
                ..Default::default()
            },
        };
        let program = match want.argv.is_empty() {
            true => want.program.or_else(|| Program::of_command(want.command)),
            false => None,
        };
        let key = format!("k{}", &uuid()?.replace('-', "")[..12]);
        let mut env = want.env;
        env.extend(parts.env.clone());
        // 配置目录：命令前面写的，没写的照用户的 shell 里设的
        let vars: Vec<&str> = program.into_iter().flat_map(Program::config_vars).collect();
        let set = (vars.iter().any(|var| !env.contains_key(*var)))
            .then(|| crate::launch_env::Env::for_command(want.command));
        for var in &vars {
            if let Some(value) = set.as_ref().and_then(|set| set.get(var)) {
                env.entry(var.to_string()).or_insert(value.to_string());
            }
        }
        let config = |env: &BTreeMap<String, String>| -> BTreeMap<String, String> {
            (env.iter())
                .filter(|(name, _)| vars.contains(&name.as_str()))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        };

        let resumed = program.and_then(|program| resumed(program, want.command));
        let plan = match program.filter(|program| self.launches(program.id)) {
            Some(program) => {
                let fresh = want.resume.is_none() && resumed.is_none();
                let ask = LaunchAsk {
                    ctx: Ctx {
                        argv: parts.argv.clone(),
                        env: config(&env),
                        ..ctx_of(program.id, want.cwd)
                    },
                    options: want.options.clone(),
                    conversation: fresh.then(uuid).transpose()?,
                    reference: want.resume,
                    runner: Some(Inside {
                        key: key.clone(),
                        cwd: want.cwd.to_string(),
                    }),
                };
                let plan = self.ask_plan(program.id, &ask)?;
                if let Some(why) = unmet(&plan, &want.options, want.chat) {
                    return Err(refused(why));
                }
                Some(plan)
            }
            None => None,
        };
        let mut argv = (plan.as_ref()).map_or_else(|| parts.argv.clone(), |plan| plan.argv.clone());
        let root = crate::dirs::kuai_root();
        let mut mounts = around(Path::new(want.cwd), &home, &root);
        let mut own = Vec::new();
        if let Some(plan) = &plan {
            env.extend(plan.env.set.clone());
            own.clone_from(&plan.mounts);
        }
        // 没有 agent 实现的、插件没说的，照程序表带它的配置目录
        if own.is_empty() {
            own.extend(program.and_then(|program| {
                let set = program.config_env.and_then(|var| env.get(var).cloned());
                let under = |dir| Path::new(&home).join(dir).to_string_lossy().into_owned();
                let dir = set.or_else(|| program.config_dir.map(under))?;
                Some(Mount::rw("config", dir))
            }));
        }
        mounts.extend(own);
        mounts.extend(want.handoff.map(|path| Mount::ro("handoff", path)));
        let config = config(&env);
        let command = recorded(program, &parts.env, &argv).unwrap_or(want.command.to_string());
        let mut mounts = neat(mounts);
        if exposes(&mounts, &root) {
            return Err(refused(tr(
                "此目录包含 Kuai 的数据，无法在运行环境中打开。请选择其中的子目录",
            )));
        }
        // MCP 服务：要经 Kuai 的走它专用的套接字（[`crate::mcp::boxed`]）
        let mut carried = String::new();
        if let (Some(hub), Some(program)) = (crate::mcp::hub(), program)
            && let Some((edited, given, dir)) = hub.carry_boxed(
                Ctx {
                    argv: argv.clone(),
                    env: config.clone(),
                    ..ctx_of(program.id, want.cwd)
                },
                &key,
            )
        {
            argv = edited;
            env.extend(given.env);
            mounts.push(Mount::ro("carry", dir));
            carried = given.key;
        }
        // 代理：终端的环境里本来就有，这里只说要带进去哪些
        let mut inner: Vec<(String, String)> = env.clone().into_iter().collect();
        crate::proxy::add_env(&mut inner);

        let (plugin, id) = want.picked.split();
        self.0.wraps.hold(&key, plugin, id);
        let held = Held(self.0.clone(), key.clone());
        let ask = RunnerAsk {
            key: key.clone(),
            runner: id.to_string(),
            values,
            argv: argv.clone(),
            env: inner.into_iter().collect(),
            cwd: want.cwd.to_string(),
            mounts,
            tty: want.tty,
            by: Default::default(),
        };
        let made: RunnerPlan = (self.0.plugins.get(plugin))
            .and_then(|running| running.call("runner.wrap", &ask))
            .map_err(|err| {
                // 它说包不成的没有留下什么；没等到回答、做到一半退出的不知道，照样请它收拾
                let unsure = [RpcError::TIMEOUT, RpcError::CANCELLED, RpcError::CLOSED];
                if !unsure.iter().any(|code| err.is(*code)) {
                    self.0.wraps.called(&key, true);
                }
                failed(plugin, "environment")(err)
            })?;
        checked(&made, plugin)?;
        env.extend(made.env);
        let command_name = |argv: &[String]| {
            fr_core::task::program_name(argv.first().map_or("", String::as_str)).to_string()
        };
        Ok(Boxed {
            wrapped: Wrapped {
                key,
                runner: want.picked.runner.clone(),
                program: program.map_or_else(|| command_name(&argv), |one| one.bin().to_string()),
                argv,
                outer: made.argv,
                cwd: want.cwd.to_string(),
                carried,
                conversation: (plan.as_ref().and_then(|plan| plan.conversation.clone()))
                    .or(resumed.flatten()),
                env: config,
            },
            picked: Picked {
                label: match made.label.trim() {
                    "" => offer.shown().to_string(),
                    label => label.to_string(),
                },
                ..want.picked
            },
            command,
            plan,
            env: env.into_iter().collect(),
            _held: held,
        })
    }

    /// 常驻进程起来了：接着收拾上次留下的。别的 kuaid（一条连接一个的）不管，那些不是它的。
    pub fn start_runners(&self, root: &Path) {
        self.0.wraps.load(root);
    }

    /// 常驻进程要退出了：还在跑的都收拾掉，最多等 `wait`；没等到的下次起来接着。
    pub fn stop_runners(&self, wait: Duration) {
        let left = self.0.wraps.list.locked().clone();
        let (done, waiting) = std::sync::mpsc::channel();
        for one in &left {
            let (inner, one, done) = (self.0.clone(), one.clone(), done.clone());
            std::thread::spawn(move || {
                let over = finish(&inner, &one);
                inner.wraps.called(&one.key, over);
                let _ = done.send(());
            });
        }
        let until = Instant::now() + wait;
        for _ in &left {
            let _ = waiting.recv_timeout(until.saturating_duration_since(Instant::now()));
        }
    }

    /// 包好的直接运行（不经 shell）时的参数表和环境：程序照用户的 PATH 找好。
    pub fn boxed_program(&self, boxed: &Boxed) -> Result<TerminalPlan> {
        let mut plan = TerminalPlan {
            argv: boxed.wrapped.outer.clone(),
            env: boxed.env.iter().cloned().collect(),
            cwd: boxed.wrapped.cwd.clone(),
        };
        super::connects::find_program(&mut plan)?;
        Ok(plan)
    }
}

/// 插件给的参数表能用：不空，程序在这台主机上。
fn checked(made: &RunnerPlan, plugin: &str) -> Result<()> {
    let program = made.argv.first().map_or("", String::as_str);
    if program.is_empty() {
        let empty = tf!("插件「{name}」未给出要运行的命令", name = plugin);
        return Err(refused(empty));
    }
    let found = match program.contains(['/', '\\']) {
        true => Path::new(program).exists(),
        false => search_path().is_none_or(|path| find_in(&path, program).is_some()),
    };
    match found {
        true => Ok(()),
        false => Err(refused(tf!("主机上未找到 {program}", program))),
    }
}

/// 命令里写着接哪个对话：没写是 None，写了没指名（`--continue`）的里面是 None。
fn resumed(program: Program, command: &str) -> Option<Option<String>> {
    let words = |line: &str| fr_core::task::words(line);
    let kept = words(&fr_core::preset::without_resume(program, command));
    let mut kept = kept.iter().peekable();
    // 去掉的那几个词
    let gone: Vec<String> = (words(command).into_iter())
        .filter(|word| kept.next_if_eq(&word).is_none())
        .collect();
    let subcommands = program.spec().term.resume.as_ref()?.subcommands;
    let id = |word: &String| {
        let text = word.split_once('=').map_or(word.as_str(), |(_, id)| id);
        let named = !text.starts_with('-') && !subcommands.contains(&text);
        (named && fr_core::claude_code::valid_session(text)).then(|| text.to_string())
    };
    (!gone.is_empty()).then(|| gone.iter().find_map(id))
}

/// [`Boxed::command`]：照 POSIX 的写法加引号，[`fr_core::runners::parts`] 拆得回来。参数里有换行的写不成一行，
/// 是 None。
fn recorded(program: Option<Program>, env: &[(String, String)], argv: &[String]) -> Option<String> {
    let line = Shell::Posix.argv_line(argv).ok()?;
    let line = match program {
        Some(program) => fr_core::preset::without_resume(program, &line),
        None => line,
    };
    let named = program.filter(|_| Program::of_command(&line) != program);
    let own = named.map(|program| (fr_core::task::PROGRAM_ENV, program.id));
    let set = env
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()));
    let mut words: Vec<String> = (own.into_iter().chain(set))
        .map(|(name, value)| fr_core::task::env_word(name, value))
        .collect();
    words.push(line);
    Some(words.join(" "))
}

/// 随机的 UUID（第 4 版）：Claude Code 的 `--session-id` 只收它。
pub(crate) fn uuid() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|err| anyhow::anyhow!("{err}"))?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let part = |from: usize, to: usize| &hex[from..to];
    Ok([
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32),
    ]
    .join("-"))
}

/// 不管运行什么都要带的：仓库（不在仓库里的是那个目录）、工作树的主仓库的 Git 目录、Git 的用户设置、发给程序的
/// 附件放在哪。仓库里有 Kuai 的数据 `root` 的（整个主目录是一个仓库），只带那个目录。
fn around(cwd: &Path, home: &str, root: &Path) -> Vec<Mount> {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let mut mounts = Vec::new();
    let whole =
        talk::worktree_of(cwd).filter(|(top, _)| !exposes(&[Mount::rw("repo", top.clone())], root));
    match whole {
        Some((top, common)) => {
            if !cwd.starts_with(&top) {
                // 经链接进来的：里面也要有这个写法的路径
                mounts.push(Mount::rw("repo", text(cwd)));
            }
            mounts.push(Mount::rw("repo", top));
            mounts.push(Mount::rw("git", common));
        }
        None => mounts.push(Mount::rw("repo", text(cwd))),
    }
    let home = Path::new(home);
    for own in [".gitconfig", ".config/git"] {
        mounts.push(Mount::ro("config", text(&home.join(own))));
    }
    let drops = crate::files::default_dir();
    let _ = std::fs::create_dir_all(&drops);
    mounts.push(Mount::ro("drop", text(&drops)));
    mounts
}

/// 去掉不在的、已经在别的一处里面的，照路径排（外面的在前）。
fn neat(mounts: Vec<Mount>) -> Vec<Mount> {
    let mut kept: Vec<Mount> = Vec::new();
    let mut mounts = mounts;
    // 同一处写了两次的，能改的那次算
    mounts.sort_by(|a, b| {
        let key = |one: &Mount| (one.path.clone(), one.mode == MountMode::Ro);
        key(a).cmp(&key(b))
    });
    for mount in mounts {
        let path = Path::new(&mount.path);
        // 最里面的那一处说了算
        let around = (kept.iter().rev()).find(|one| path.starts_with(&one.path));
        let covered = around.is_some_and(|one| one.mode == mount.mode || one.path == mount.path);
        if !covered && path.is_absolute() && path.exists() {
            kept.push(mount);
        }
    }
    kept
}

/// 带进去的里面有 Kuai 自己的数据目录 `root`（会话开在主目录、`/`）：常驻进程的套接字、保存的密码都在那里，
/// 里面的程序拿着它们就能控制整台主机。
fn exposes(mounts: &[Mount], root: &Path) -> bool {
    // 经链接指到的也算
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let (root, run) = (real(root), real(&root.join("run")));
    (mounts.iter().map(|one| real(Path::new(&one.path))))
        .any(|path| root.starts_with(&path) || path.starts_with(&run))
}

/// 一次还没收拾的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Left {
    key: String,
    plugin: String,
    runner: String,
    /// 见过它在跑：再看不到就是退出了
    #[serde(default)]
    seen: bool,
    #[serde(skip)]
    missed: u32,
    /// 从什么时候起终端开着、没见它在跑
    #[serde(skip)]
    absent: Option<Instant>,
    /// 终端还没开出来的、常驻进程刚起来的，等到这时候
    #[serde(skip)]
    held: Option<Instant>,
    /// 叫过几次没成，下一次什么时候
    #[serde(skip)]
    tries: u32,
    #[serde(skip)]
    next: Option<Instant>,
    /// 正在叫
    #[serde(skip)]
    calling: bool,
}

/// 要收拾的（`runners.json`）。
#[derive(Default)]
pub(super) struct Runs {
    path: Mutex<Option<PathBuf>>,
    list: Mutex<Vec<Left>>,
}

impl Runs {
    fn load(&self, root: &Path) {
        let path = root.join("runners.json");
        let read = std::fs::read(&path).ok();
        let mut list = (read.and_then(|bytes| serde_json::from_slice::<Vec<Left>>(&bytes).ok()))
            .unwrap_or_default();
        for one in &mut list {
            one.held = Some(Instant::now() + SETTLE);
        }
        *self.list.locked() = list;
        *self.path.locked() = Some(path);
    }

    fn save(&self, list: &[Left]) {
        let Some(path) = self.path.locked().clone() else {
            return;
        };
        let temp = path.with_extension("tmp");
        let written = serde_json::to_vec_pretty(list)
            .map_err(std::io::Error::from)
            .and_then(|bytes| std::fs::write(&temp, bytes))
            .and_then(|()| std::fs::rename(&temp, &path));
        if let Err(err) = written {
            crate::daemon::log(&format!("Could not write {}: {err}", path.display()));
        }
    }

    /// 要包了：先记下，包到一半常驻进程没了也收拾得到。
    fn hold(&self, key: &str, plugin: &str, runner: &str) {
        let mut list = self.list.locked();
        list.push(Left {
            key: key.to_string(),
            plugin: plugin.to_string(),
            runner: runner.to_string(),
            held: Some(Instant::now() + HOLD),
            ..Left::default()
        });
        self.save(&list);
    }

    /// 包好的命令没起来：不等了，下一次看就请插件收拾。
    pub(super) fn fell(&self, key: &str) {
        let mut list = self.list.locked();
        if let Some(one) = list.iter_mut().find(|one| one.key == key) {
            (one.seen, one.missed) = (true, MISSES);
        }
    }

    fn release(&self, key: &str) {
        let mut list = self.list.locked();
        if let Some(one) = list.iter_mut().find(|one| one.key == key) {
            one.held = None;
        }
    }

    /// 对一遍开着的终端里在跑的 `running`（编号 → 哪种运行环境、包好的那条命令在跑没有），回该收拾的。插件不在的
    /// （`offers` 说没有）留着，等它启用。
    fn due(
        &self,
        running: &HashMap<String, (String, bool)>,
        offers: impl Fn(&Left) -> bool,
    ) -> Vec<Left> {
        let mut list = self.list.locked();
        let mut changed = false;
        // 等了很久才起来的、收拾过一次又起来的：接着记
        let known: HashSet<String> = list.iter().map(|one| one.key.clone()).collect();
        for (key, (runner, up)) in running {
            if *up && !known.contains(key) {
                let (plugin, id) = runner.split_once('/').unwrap_or((runner, ""));
                list.push(Left {
                    key: key.clone(),
                    plugin: plugin.to_string(),
                    runner: id.to_string(),
                    ..Left::default()
                });
                changed = true;
            }
        }
        let now = Instant::now();
        let mut due = Vec::new();
        for one in list.iter_mut() {
            if running.contains_key(&one.key) {
                // 终端开出来了
                one.held = None;
            }
            let over = match running.get(&one.key) {
                Some((_, true)) => {
                    changed |= !one.seen;
                    (one.seen, one.missed, one.absent) = (true, 0, None);
                    false
                }
                // 没见过的多半是命令还没输入：等着
                Some((_, false)) => {
                    one.missed += 1;
                    let since = *one.absent.get_or_insert(now);
                    match one.seen {
                        true => one.missed >= MISSES,
                        false => now.duration_since(since) >= UNSEEN,
                    }
                }
                None => one.held.is_none_or(|until| now >= until),
            };
            let idle = !one.calling && one.tries < TRIES && one.next.is_none_or(|at| now >= at);
            if over && idle && offers(one) {
                one.calling = true;
                due.push(one.clone());
            }
        }
        if changed {
            self.save(&list);
        }
        due
    }

    /// 叫过了：成了的不再记，没成的过一会儿再叫。
    fn called(&self, key: &str, done: bool) {
        let mut list = self.list.locked();
        match done {
            true => list.retain(|one| one.key != key),
            false => {
                for one in list.iter_mut().filter(|one| one.key == key) {
                    one.next = Some(Instant::now() + AGAIN * (1 << one.tries));
                    one.tries += 1;
                    one.calling = false;
                }
            }
        }
        if done {
            self.save(&list);
        }
    }
}

/// 照进程表 `procs`（没有终端的是 None）看一遍：里面的程序退出了、终端没了的，请插件收拾。
pub(super) fn sweep(inner: &Arc<Inner>, terms: &Registry, procs: Option<&Procs>) {
    let idle = inner.wraps.list.locked().is_empty();
    let wrapped: Vec<_> = (terms.all().into_iter())
        .filter(|session| session.is_alive() && session.asleep().is_none())
        .filter_map(|session| Some((session.wrapped()?, session)))
        .collect();
    if idle && wrapped.is_empty() {
        return;
    }
    let running: HashMap<String, (String, bool)> = (wrapped.into_iter())
        .map(|(one, session)| {
            let up = procs.is_some_and(|procs| session.inside(procs).is_some());
            (one.key, (one.runner, up))
        })
        .collect();
    let offers = |left: &Left| {
        let offer = (inner.plugins).offer(&left.plugin, "runner", &left.runner);
        offer.is_some()
    };
    for left in inner.wraps.due(&running, offers) {
        let calling = inner.clone();
        let spawned = std::thread::Builder::new()
            .name("runner-done".into())
            .spawn(move || {
                let done = finish(&calling, &left);
                calling.wraps.called(&left.key, done);
            });
        if spawned.is_err() {
            crate::daemon::log("Could not start environment cleanup thread");
        }
    }
}

/// `runner.done`。没做这个方法的没有要收拾的。
fn finish(inner: &Inner, left: &Left) -> bool {
    let ask = RunnerDone {
        key: left.key.clone(),
        runner: left.runner.clone(),
    };
    let done = (inner.plugins.get(&left.plugin))
        .and_then(|running| running.call::<serde_json::Value>("runner.done", &ask));
    match done {
        Ok(_) => true,
        Err(err) if err.missing() => true,
        Err(err) => {
            crate::daemon::log(&format!(
                "Plugin {} failed to clean up environment {}: {}",
                left.plugin,
                left.key,
                err.log_message()
            ));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 命令里写着接哪个对话() {
        let id = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
        let claude = |command: &str| resumed(Program::CLAUDE, command);
        assert_eq!(claude("claude --model opus"), None);
        assert_eq!(claude("claude -c"), Some(None));
        assert_eq!(
            claude(&format!("A=1 claude --resume {id} --verbose")),
            Some(Some(id.into()))
        );
        assert_eq!(
            claude(&format!("claude --resume={id}")),
            Some(Some(id.into()))
        );
        let codex = Program::by_bin("codex").unwrap();
        assert_eq!(resumed(codex, "codex --no-alt-screen"), None);
        assert_eq!(resumed(codex, "codex resume --last"), Some(None));
        assert_eq!(
            resumed(codex, &format!("codex resume {id} --no-alt-screen")),
            Some(Some(id.into()))
        );
        let env = [("CODEX_HOME".to_string(), "/x y".to_string())];
        let argv = ["my codex", "resume", id, "-m", "gpt"].map(String::from);
        let kept = recorded(Some(codex), &env, &argv).unwrap();
        let parts = fr_core::runners::parts(&kept, "/home/me", false).unwrap();
        assert_eq!(parts.argv, ["my codex", "-m", "gpt"], "{kept}");
        assert_eq!(
            (Program::of_command(&kept), parts.env),
            (Some(codex), env.to_vec())
        );
        let made = uuid().unwrap();
        assert!(made.len() == 36 && made.as_bytes()[14] == b'4', "{made}");
    }

    #[test]
    fn 里面有常驻进程套接字的目录不带进去() {
        let home = std::env::temp_dir().join(format!("kuaid-exposes-{}", std::process::id()));
        let root = home.join(".kuai");
        for dir in ["app", ".kuai/run", ".kuai/tasks/t1"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        let bad = |dir: &str| {
            let path = home.join(dir).to_string_lossy().into_owned();
            exposes(&[Mount::rw("repo", path)], &root)
        };
        assert!(bad("") && bad(".kuai") && bad(".kuai/run"));
        assert!(bad("app/.."), "绕一下也认得出");
        assert!(!bad("app") && !bad(".kuai/tasks/t1"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&home, home.join("app/up")).unwrap();
            assert!(bad("app/up"), "经链接指到的也算");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 带进去的_不在的和已经包着的不写() {
        let root = std::env::temp_dir().join(format!("kuaid-mounts-{}", std::process::id()));
        let path = |name: &str| root.join(name).to_string_lossy().into_owned();
        std::fs::create_dir_all(root.join("a/b/c")).unwrap();
        std::fs::create_dir_all(root.join("ab")).unwrap();
        let mounts = neat(vec![
            Mount::ro("drop", path("a/b")),
            Mount::rw("repo", path("a")),
            Mount::ro("config", path("a")),
            Mount::rw("config", path("a/b/c")),
            Mount::rw("config", path("gone")),
            Mount::rw("git", path("ab")),
        ]);
        assert_eq!(
            mounts,
            [
                Mount::rw("repo", path("a")),
                Mount::ro("drop", path("a/b")),
                Mount::rw("config", path("a/b/c")),
                Mount::rw("git", path("ab")),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 退出了的才收拾_没成的过一会儿再来() {
        let root = std::env::temp_dir().join(format!("kuaid-runs-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let runs = Runs::default();
        runs.load(&root);
        runs.hold("k1", "box", "one");
        let at = |key: &str, up: bool| HashMap::from([(key.into(), ("box/one".into(), up))]);
        let keys = |runs: &Runs, now: &HashMap<_, _>| -> Vec<String> {
            let due = runs.due(now, |_| true);
            due.into_iter().map(|one| one.key).collect()
        };
        // 终端还没开出来
        assert!(keys(&runs, &HashMap::new()).is_empty());
        // 开了、命令还没起来，起来了
        for _ in 0..3 {
            assert!(keys(&runs, &at("k1", false)).is_empty());
        }
        assert!(keys(&runs, &at("k1", true)).is_empty());
        // 退出了：看两次；正在叫的不重复叫
        assert!(keys(&runs, &at("k1", false)).is_empty());
        assert_eq!(keys(&runs, &at("k1", false)), ["k1"]);
        assert!(keys(&runs, &at("k1", false)).is_empty());
        runs.called("k1", false);
        assert!(keys(&runs, &at("k1", false)).is_empty());
        runs.list.locked()[0].next = None;
        assert_eq!(keys(&runs, &HashMap::new()), ["k1"]);

        // 常驻进程重启：照盘上的补
        let next = Runs::default();
        next.load(&root);
        // 刚起来的一阵不看：终端还没接回来
        assert!(keys(&next, &HashMap::new()).is_empty());
        next.list.locked()[0].held = None;
        // 插件停用着：留着
        assert!(next.due(&HashMap::new(), |_| false).is_empty());
        assert_eq!(keys(&next, &HashMap::new()), ["k1"]);
        next.called("k1", true);
        // 没记着又在跑的接着记
        assert!(keys(&next, &at("k2", true)).is_empty());
        assert_eq!(keys(&next, &HashMap::new()), ["k2"]);
        // 没用上的马上收拾
        next.called("k2", true);
        next.hold("k3", "box", "one");
        next.release("k3");
        assert_eq!(keys(&next, &HashMap::new()), ["k3"]);
        // 报了没起来的：不等
        next.hold("k5", "box", "one");
        assert!(keys(&next, &at("k5", false)).is_empty());
        next.fell("k5");
        assert_eq!(keys(&next, &at("k5", false)), ["k5"]);
        next.called("k5", true);
        // 一直没见它起来
        next.called("k3", true);
        next.hold("k4", "box", "one");
        assert!(keys(&next, &at("k4", false)).is_empty());
        if let Some(long) = Instant::now().checked_sub(UNSEEN) {
            next.list.locked()[0].absent = Some(long);
            assert_eq!(keys(&next, &at("k4", false)), ["k4"]);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
