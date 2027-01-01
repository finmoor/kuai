//! 开成对话的会话：各端先把它显示成对话（[`SessionStart::chat`]）。
//!
//! - 「新建对话」（`chat.open`）：开一个没有客户端接着的终端，照 agent 实现给的启动计划替用户输入命令和第一句话
//! - 归档、外部对话的「继续」（带 `chat` 的 `term.open`）：命令是各端给的
//!
//! 程序起来、第一句话交给它以前由 [`Typist::tend`] 盯着：会话列表里报「正在启动」；没起来的写明原因，第一句话留着，等人
//! 点「重新启动」（`chat.restart`），或者自己在终端里把程序起来；起来了、那句话没交成的同样留着，点「重新发送」再交。
//! 每走一步记一次（[`Kept`]）：常驻进程这时升级，新程序接着做（[`resume`]），第一句话不丢也不发两遍。

use serde::{Deserialize, Serialize};

use fr_core::agent::{Open, Status};
use fr_core::program::Program;
use fr_core::protocol::TermLaunch;
use fr_core::runners::Picked;
use fr_core::task::{Launch, PromptVia};
use fr_plugin::proto::{Plan, Ref};

use super::requests::{term_env, term_source};
use super::*;
use crate::carry::{Line, Way};
use crate::deliver::{Typed, finished, last_words, taken};
use crate::native::runners::{Boxed, Want};
use crate::native::{Native, Picks};
use crate::tasks::{Within, first_line, prep_over, shell_kind, type_first, type_prep, wait_prompt};
use crate::term::{Before, Session, Starts};

/// 多久看一次程序起来没有
const TICK: Duration = Duration::from_millis(500);
/// 输入命令以后这么久还没跑起来的不等了；看得出已经运行完的（没装、参数不对）马上算
const START_WAIT: Duration = Duration::from_secs(10);
/// 连着这么多次没看到程序在跑才算退出了：起它的脚本两步之间有空档
const GONE: u32 = 2;
/// 换成新程序以后，连着这么多次还没认回来的算退出了
const UNSEEN: u32 = 40;
/// 连着这么多次都停在输入框上才交第一句话：刚起来时输入框会闪一下，接着换成别的（问信任目录）
const STEADY: u32 = 3;
/// 起了这么久还没认出来就请人到终端里看；程序家说要更久的照它
const START_PATIENCE: Duration = Duration::from_secs(30);
/// 一直认不出程序停没停在输入框上，第一句话最多拿着这么久
const HOLD: Duration = Duration::from_secs(600);

/// 转交（`chat.open` 带 `from`）时交给新程序的第一句话：一句开场白带着原来那份记录的路径，后面接用户写
/// 的。不导出原对话（换一家多半是因为原来那家额度用完了，程序自己读得懂）；原会话不动。没带 `from` 是
/// None。
pub(super) fn handoff_text(
    shared: &Shared,
    open: &fr_core::agent::Open,
) -> Result<Option<(String, String)>> {
    if open.from.is_empty() {
        return Ok(None);
    }
    let unable = || anyhow::anyhow!(tr("无法转交：未找到原会话的记录"));
    let reference = (shared.native.term_reference(&open.from))
        .or_else(|| term_source(shared, &open.from).ok()?.reference(shared))
        .ok_or_else(unable)?;
    let found = shared.native.handoff_path(&reference)?;
    let program = fr_core::program::Program::by_id(&reference.program)
        .map_or(reference.program.as_str(), |program| program.label());
    let line = match &found.conversation {
        Some(id) => tf!(
            "请接续 {path} 中的会话 {id}（{program} 的对话记录）",
            path = found.path,
            id = id,
            program = program
        ),
        None => tf!(
            "请接续会话 {path}（{program} 的对话记录）",
            path = found.path,
            program = program
        ),
    };
    let text = match open.text.trim() {
        "" => line,
        text => format!("{line}\n\n{text}"),
    };
    Ok(Some((text, found.path)))
}

/// [`chat_open_native`] 另外要知道的。
#[derive(Default)]
pub(crate) struct ChatMore {
    /// 接着用的现成的工作树（定时任务那次运行建的，已经建回原处），结束时照常处理它
    pub kept: Option<fr_core::worktree::Made>,
    /// 转交的记录在哪
    pub handoff: Option<String>,
    /// 接着聊的那次运行，任务上选的「需要确认时」
    pub confirm: fr_core::task::Confirm,
}

/// 开成对话的 `open` 用哪个运行环境：这次说的；接着归档的会话照它原来的；别的照命令对得上的预设。
fn chat_runner(
    shared: &Shared,
    open: &fr_core::agent::Open,
    preset: Option<&fr_core::preset::Preset>,
) -> Option<fr_core::runners::Picked> {
    let archived = (!open.resume.is_empty() && open.runner.is_none())
        .then(|| shared.archive.list())
        .and_then(|list| {
            (list.into_iter()).find(|one| one.resume.as_deref() == Some(open.resume.as_str()))
        });
    match archived {
        Some(archived) => fr_core::runners::chosen(archived.start?.runner.as_ref(), None),
        None => fr_core::runners::chosen(
            open.runner.as_ref(),
            preset.and_then(|preset| preset.runner.as_ref()),
        ),
    }
}

/// 起程序要的：没起来的照它再来一次。
#[derive(Clone, Serialize, Deserialize)]
struct Begin {
    program: Program,
    how: How,
    runner: Option<Picked>,
    cwd: String,
    /// 开的哪个 shell（空着是默认的）
    shell: Vec<String>,
    /// 第一句话
    text: String,
    /// 选的权限模式：第一句话等程序起来、核对过生效了再交（[`Native::proves`]）。空着是不用核对
    #[serde(default)]
    mode: String,
}

/// 命令从哪来。
#[derive(Clone, Serialize, Deserialize)]
enum How {
    /// 程序家的启动计划给参数
    Plan {
        /// 没包的命令：预设的；没用预设的照程序表，那里也没有的是空的
        base: String,
        options: BTreeMap<String, Value>,
        resume: Option<Ref>,
        handoff: Option<String>,
    },
    /// 各端给的整条。`start` 是开它的预设的命令：前面写着配置目录
    Line { launch: Launch, start: String },
}

/// 照 [`Begin`] 起一次。
struct Ready {
    first: TermLaunch,
    /// 第一句话没写在命令里，由 kuaid 拿着
    held: bool,
    /// 没包的命令，带上启动计划给的参数
    command: String,
    /// shell 的环境里要有的
    env: Vec<(String, String)>,
    boxed: Option<Boxed>,
    /// 这么久还没认出来就请人到终端里看；放进运行环境的可能在下载镜像，不催
    patience: Option<Duration>,
}

impl Begin {
    /// 程序家的启动计划；命令是各端给的不用问。
    fn plan(&self, native: &Native) -> Result<Option<Plan>> {
        let How::Plan {
            base,
            options,
            resume,
            ..
        } = &self.how
        else {
            return Ok(None);
        };
        let (own, resume) = (options.clone(), resume.clone());
        let plan = native.plan(self.program.id, base, &self.cwd, own, resume)?;
        match crate::native::runners::unmet(&plan, options, true) {
            Some(why) => bail!("{why}"),
            None => Ok(Some(plan)),
        }
    }

    /// `planned`：已经问过的启动计划。放进运行环境的，包的时候一起问。
    fn ready(&self, native: &Native, planned: Option<Plan>) -> Result<Ready> {
        match &self.how {
            How::Plan {
                base,
                options,
                resume,
                handoff,
            } => {
                let want = Want {
                    command: match base.is_empty() {
                        true => self.program.bin(),
                        false => base,
                    },
                    options: options.clone(),
                    resume: resume.clone(),
                    handoff: handoff.clone(),
                    ..Default::default()
                };
                let boxed = self.boxed(native, want, true)?;
                self.planned(native, base, planned, boxed)
            }
            How::Line { launch, start } => {
                let own = match self.text.trim().is_empty() {
                    true => launch.clone(),
                    false => launch.typed(),
                };
                let want = Want {
                    command: &own.command,
                    env: crate::launch_env::lift(start).into_iter().collect(),
                    ..Default::default()
                };
                let boxed = self.boxed(native, want, false)?;
                let patience = START_PATIENCE;
                self.carried(own, launch.command.clone(), Vec::new(), boxed, patience)
            }
        }
    }

    /// 选了运行环境的，把 `want` 的命令包起来。`chat`：开不成对话的不包。
    fn boxed(&self, native: &Native, want: Want, chat: bool) -> Result<Option<Boxed>> {
        let Some(picked) = &self.runner else {
            return Ok(None);
        };
        let want = Want {
            picked: picked.clone(),
            program: Some(self.program),
            cwd: &self.cwd,
            chat,
            tty: true,
            ..want
        };
        native.wrap(want).map(Some)
    }

    /// 照启动计划。
    fn planned(
        &self,
        native: &Native,
        base: &str,
        planned: Option<Plan>,
        mut boxed: Option<Boxed>,
    ) -> Result<Ready> {
        let plan = match (&mut boxed, planned) {
            (Some(boxed), _) => boxed.plan.take(),
            (None, Some(plan)) => Some(plan),
            (None, None) => self.plan(native)?,
        }
        .unwrap_or_default();
        let shell = shell_kind(&self.shell);
        let unsafe_word = |word: String| {
            ApiError::new(
                ErrorCode::BadRequest,
                tf!(
                    "无法在此主机的 shell 中原样传入参数 {word}。请将命令写成一行。",
                    word = word
                ),
            )
        };
        // 预设的命令（前面带着配置目录）后面接上计划给的参数；没用预设的整条照计划
        let command = match (&boxed, base) {
            (Some(boxed), _) => boxed.command.clone(),
            (None, "") => shell.argv_line(&plan.argv).map_err(unsafe_word)?,
            (None, base) => {
                let args = plan.argv.get(1..).unwrap_or_default();
                let args = shell.args_line(args).map_err(unsafe_word)?;
                format!("{base} {args}").trim().to_string()
            }
        };
        // 第一句话当参数传（程序自己拿着，先问信任目录也不丢）。传不了的（计划里没有这种写法；PowerShell、
        // cmd 里引号没法保证原样到达；太长）kuaid 拿着，等程序停在输入框上再交
        let tail = (plan.with_prompt.as_ref())
            .filter(|with| with.argv.last().is_some_and(|last| last == "{prompt}"))
            .and_then(|with| with.argv.get(plan.argv.len()..with.argv.len() - 1));
        let (prompt, prompt_flag) = match tail {
            Some([]) => (PromptVia::Arg, String::new()),
            Some([flag]) => (PromptVia::Arg, flag.clone()),
            _ => (PromptVia::Paste, String::new()),
        };
        let launch = Launch {
            command: command.clone(),
            prompt,
            prompt_flag,
            exits: false,
        };
        let env = plan.env.set.into_iter().collect();
        let patience = Duration::from_millis(plan.ready_ms).max(START_PATIENCE);
        self.carried(launch, command, env, boxed, patience)
    }

    /// 要输入的是 `launch`（包好的换成包好的），第一句话写得进命令的写进去。
    fn carried(
        &self,
        launch: Launch,
        command: String,
        env: Vec<(String, String)>,
        boxed: Option<Boxed>,
        patience: Duration,
    ) -> Result<Ready> {
        let shell = shell_kind(&self.shell);
        let launch = match &boxed {
            Some(boxed) => boxed.launch(&launch, shell)?,
            None => launch,
        };
        let mut launch = launch.carrying(&self.text);
        // 附着图的等程序起来再贴：写进命令的只是一行路径，图没附上。要核对权限模式的也等
        let attached = self.program.spec().term.attach && crate::native::pictured(&self.text);
        if attached || !self.mode.is_empty() {
            launch.prompt = PromptVia::Paste;
        }
        let held = launch.prompt_via(shell) == PromptVia::Paste && !self.text.trim().is_empty();
        Ok(Ready {
            first: TermLaunch {
                launch,
                prompt: match held {
                    true => String::new(),
                    false => self.text.clone(),
                },
                repo_vars: false,
            },
            held,
            command,
            env: match &boxed {
                Some(boxed) => boxed.env.clone(),
                None => env,
            },
            patience: boxed.is_none().then_some(patience),
            boxed,
        })
    }
}

/// `chat.open`：回终端的编号。
pub(crate) fn chat_open_native(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    mut open: Open,
    more: ChatMore,
) -> Result<String> {
    // 第一句话里 `@` 了会话的，同以后发的一样补上怎么发
    let numbers = fr_core::mail::mentioned(&open.text);
    open.text = fr_core::mail::hinted(&open.text, &numbers);
    // 第一句话附的图片：存到主机上，路径接在话后面
    if !open.images.is_empty() {
        let images = std::mem::take(&mut open.images);
        open.text = shared.native.attach(&open.text, &images)?;
    }
    let program = open.agent;
    // 和读归档的一样认是哪一套配置、哪个目录，插件照它找记录
    let resume = (!open.resume.is_empty()).then(|| {
        (shared.native)
            .reference(program.id, &open.command, &open.cwd, &open.resume)
            .unwrap_or_else(|| Ref {
                program: program.id.to_string(),
                conversation: open.resume.clone(),
                ..Default::default()
            })
    });
    // 没用预设的照程序表里的命令（进不进备用屏这些写在那里）
    let builtin = program.spec().preset.as_ref().map_or("", |own| own.command);
    let base = match open.command.trim() {
        "" => builtin,
        base => base,
    };
    // 会话照开它的预设起名、画图标（同从预设开的终端）：命令对得上的那个预设；对不上的照程序的名字
    let presets = fr_core::preset::resolved("", &shared.workspaces.get());
    let preset = presets.iter().find(|preset| preset.run() == base);
    let runner = chat_runner(shared, &open, preset);
    // 选的权限模式，没选的看预设的命令里写着的
    let mode = match open.mode.is_empty() {
        true => (fr_core::task::own_confirm(program, base).flatten())
            .and_then(|own| program.mode_of(own))
            .unwrap_or_default(),
        false => &open.mode,
    };
    let mode = match shared.native.proves(program, mode) {
        true => mode.to_string(),
        false => String::new(),
    };
    // 没选权限模式的新对话照 Kuai 定的，接着旧对话的照程序自己的设置
    let mut shown = open.mode.clone();
    if open.mode.is_empty() && open.resume.is_empty() {
        let unpicked = shared.native.unpicked(program, base);
        (open.mode, shown) = (unpicked.mode, unpicked.shown);
    }
    // 要写明的，命令里自己写着的去掉：两条都在时有的程序只认原来那条，有的报错
    let base = match open.mode.is_empty() {
        true => fr_core::task::with_confirm(program, base, more.confirm),
        false => fr_core::task::without_confirm(program, base),
    };
    let base = base.as_str();
    let picks = [
        ("model", &open.model),
        ("effort", &open.effort),
        ("mode", &open.mode),
        ("tier", &open.tier),
    ];
    let mut begin = Begin {
        program,
        how: How::Plan {
            base: base.to_string(),
            options: (picks.into_iter())
                .filter(|(_, value)| !value.is_empty())
                .map(|(name, value)| (name.to_string(), json!(value)))
                .collect(),
            resume,
            handoff: more.handoff,
        },
        runner,
        cwd: open.cwd.clone(),
        shell: open.shell.clone(),
        text: open.text.clone(),
        mode,
    };
    // 建工作树以前先看起不起得了。选了运行环境的要知道开在哪个目录才问得了计划：先看能不能包。没选的也要等
    // 工作树建好再问：OpenCode 答计划时就照问的那个目录建好了会话
    let planned = match (&begin.runner, &open.worktree) {
        (Some(picked), _) => {
            (shared.native).check_runner(picked, Some(base).filter(|base| !base.is_empty()))?;
            None
        }
        (None, Some(_)) => None,
        (None, None) => begin.plan(&shared.native)?,
    };
    // 新开工作树：照仓库的设置建，终端开在里面，先运行准备命令
    let (mut made, mut prep, mut fresh) = (more.kept, None, None);
    if let Some(new) = &open.worktree {
        let setup = (shared.workspaces.get()).worktree_of(&open.cwd, cfg!(windows));
        let (tree, failed) = (shared.repos).with_write_lock(Path::new(&open.cwd), || {
            crate::worktree::for_session(&open.cwd, new, &setup, &conn.env())
        })?;
        crate::worktree::log_failed(&tree, &failed);
        begin.cwd.clone_from(&tree.path);
        prep = (!setup.prep.is_empty()).then(|| setup.prep.clone());
        fresh = Some(tree.clone());
        made = Some(tree);
    }
    // 开不成：刚建的工作树和分支一起删掉（还没人动过）
    let undo = || {
        if let Some(tree) = &fresh {
            let repo = Path::new(&tree.repo);
            crate::worktree::remove(repo, &tree.path, Some(&tree.branch), Some(&tree.base));
        }
    };
    let ready = begin
        .ready(&shared.native, planned)
        .inspect_err(|_| undo())?;
    let start = SessionStart {
        command: ready.command.clone(),
        chat: true,
        runner: ready.boxed.as_ref().map(|boxed| boxed.picked.clone()),
        ..match preset {
            Some(preset) => SessionStart::of(preset),
            None => SessionStart::command(&ready.command),
        }
    };
    let mut env = term_env(shared, conn);
    env.extend(fr_core::task::prompt_env(&ready.command, &begin.text));
    env.extend(ready.env.iter().cloned());
    let cwd = begin.cwd.clone();
    let picks = Picks {
        model: open.model.clone(),
        effort: open.effort.clone(),
        mode: shown,
    };
    let poised = Poised::new(begin, picks, ready, prep);
    let opened = (shared.terms).open_detached_made(
        &open.key,
        &cwd,
        Size::new(120, 32),
        env,
        open.shell.clone(),
        Some(start),
        made.clone(),
        poised.expected(shared),
    );
    let session = opened.inspect_err(|_| undo())?;
    let id = session.id.clone();
    poised.go(shared, session);
    Ok(id)
}

/// 接着聊的程序没有 agent 实现（agy），开不成对话：开一个没有客户端接着的终端运行 `open` 的命令（已经带着会话
/// 号）。`named`：原来那条命令，会话照对得上它的预设起名、画图标。回终端的编号。
pub(crate) fn term_open_native(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    open: Open,
    named: &str,
    made: Option<fr_core::worktree::Made>,
) -> Result<String> {
    let begin = Begin {
        program: open.agent,
        how: How::Line {
            launch: Launch {
                command: open.command.clone(),
                prompt: PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            },
            start: open.command.clone(),
        },
        runner: fr_core::runners::chosen(open.runner.as_ref(), None),
        cwd: open.cwd.clone(),
        shell: open.shell.clone(),
        text: String::new(),
        mode: String::new(),
    };
    let ready = begin.ready(&shared.native, None)?;
    let presets = fr_core::preset::resolved("", &shared.workspaces.get());
    let preset = presets.iter().find(|preset| preset.run() == named);
    let start = SessionStart {
        command: open.command.clone(),
        chat: false,
        runner: ready.boxed.as_ref().map(|boxed| boxed.picked.clone()),
        ..preset.map_or_else(|| SessionStart::command(named), SessionStart::of)
    };
    let mut env = term_env(shared, conn);
    env.extend(ready.env.iter().cloned());
    let mut poised = Poised::new(begin, Picks::default(), ready, None);
    poised.bare = true;
    let session = (shared.terms).open_detached_made(
        &open.key,
        &open.cwd,
        Size::new(120, 32),
        env,
        open.shell,
        Some(start),
        made,
        None,
    )?;
    let id = session.id.clone();
    poised.go(shared, session);
    Ok(id)
}

/// `term.open` 开的是「继续」的对话、有 agent 实现认得它：哪家程序。
pub(super) fn continued(shared: &Shared, params: &TermOpen) -> Option<Program> {
    let start = params.start.as_ref().filter(|start| start.chat)?;
    let launch = &params.launch.as_ref()?.launch;
    let program = Program::of_command(&start.command)
        .or_else(|| Program::of_command(&launch.command))
        .filter(|program| shared.native.launches(program.id))?;
    Some(program)
}

/// 「继续」的对话 `params`（[`continued`]）准备好，终端还没开；开终端要设的环境加进 `env`。
pub(super) fn poise(
    shared: &Shared,
    params: &mut TermOpen,
    program: Program,
    runner: Option<Picked>,
    prep: Option<String>,
    env: &mut Vec<(String, String)>,
) -> Result<Poised> {
    let first = params.launch.take().context("no launch")?;
    let begin = Begin {
        program,
        how: How::Line {
            launch: first.launch,
            start: (params.start.as_ref()).map_or_else(String::new, |start| start.command.clone()),
        },
        runner,
        cwd: params.cwd.clone(),
        shell: params.shell.clone(),
        text: first.prompt,
        mode: String::new(),
    };
    let ready = begin.ready(&shared.native, None)?;
    env.extend(ready.env.iter().cloned());
    if let (Some(boxed), Some(start)) = (&ready.boxed, &mut params.start) {
        start.runner = Some(boxed.picked.clone());
    }
    Ok(Poised::new(begin, Picks::default(), ready, prep))
}

/// 准备好了、等终端开出来的。
pub(super) struct Poised {
    kept: Kept,
    boxed: Option<Boxed>,
    /// 放进这个运行环境只能在终端里用：输入命令就完了
    bare: bool,
}

impl Poised {
    fn new(begin: Begin, picks: Picks, ready: Ready, prep: Option<String>) -> Poised {
        let refused = |plan: &Plan| plan.refused.iter().any(|one| one.option == "chat");
        Poised {
            bare: (ready.boxed.as_ref())
                .and_then(|boxed| boxed.plan.as_ref())
                .is_some_and(refused),
            kept: Kept {
                begin,
                picks,
                first: ready.first,
                held: ready.held,
                patience: ready.patience,
                within: Within::opened(ready.env),
                step: match prep {
                    Some(prep) => Step::Prep(prep),
                    None => Step::Enter,
                },
                waited: false,
                keys: 0,
                told: false,
            },
            boxed: ready.boxed,
        }
    }

    /// 会话进列表以前先记下：列表里头一次出现就带着「正在启动」。
    pub fn expected(&self, shared: &Arc<Shared>) -> Option<Before> {
        if self.bare {
            return None;
        }
        let (shared, kept) = (shared.clone(), self.kept.clone());
        Some(Box::new(move |term| {
            shared.terms.starts().keep(term, kept.note());
            kept.expect(&shared.native, term);
        }))
    }

    /// 终端开好了：接着起。
    pub fn go(self, shared: &Arc<Shared>, session: Arc<Session>) {
        if let Some(boxed) = self.boxed {
            session.wrap(boxed.wrapped, &boxed.picked.label);
        }
        if !self.bare {
            return self.kept.go(shared, session);
        }
        let Kept {
            begin, first, step, ..
        } = self.kept;
        let first = TermLaunch {
            prompt: begin.text,
            ..first
        };
        let (native, shell) = (&shared.native, &begin.shell);
        match step {
            Step::Prep(prep) => type_prep(native, session, prep, Some(first), "", shell),
            _ => type_first(native, session, first, "", shell),
        }
    }
}

/// 起到哪一步了，要接着做的都在里面。
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    begin: Begin,
    picks: Picks,
    /// 要输入的命令
    first: TermLaunch,
    /// 第一句话由 kuaid 拿着
    held: bool,
    /// 见 [`Ready::patience`]
    patience: Option<Duration>,
    within: Within,
    step: Step,
    /// 为没收下的那一行等过一次了
    waited: bool,
    /// 没起来的那时人在终端里敲过几次键
    keys: u64,
    /// 说过选的权限模式没生效：点了「重新发送」就照现在的发
    #[serde(default)]
    told: bool,
}

#[derive(Clone, Serialize, Deserialize)]
enum Step {
    /// 新工作树的准备命令：还没输入
    Prep(String),
    /// 准备命令输入了，等它运行完
    Prepping,
    /// 起程序的命令还没输入
    Enter,
    /// 输入了：等程序起来，把第一句话交给它
    Wait(Typed),
    /// 没起来：原因，输入了、shell 还没收下的那一行
    Fell { why: String, unread: Option<Typed> },
    /// 起来了，第一句话没交成：原因
    Unsent(String),
}

impl Kept {
    fn note(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// 会话列表里从这时报「正在启动」。
    fn expect(&self, native: &Native, term: &str) {
        let first = Some(self.begin.text.clone()).filter(|text| !text.trim().is_empty());
        native.expect(
            term,
            self.begin.program,
            first,
            self.held,
            self.picks.clone(),
        );
        match &self.step {
            Step::Fell { why, .. } => native.fell(term, why.clone(), self.keys),
            Step::Unsent(why) => native.unsent(term, why.clone()),
            _ => {}
        }
    }

    /// 另起线程接着做。
    fn go(self, shared: &Arc<Shared>, session: Arc<Session>) {
        if !self.told {
            session.prove(&self.begin.mode);
        }
        let (id, shared) = (session.id.clone(), shared.clone());
        let term = id.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("chat-open-{id}"))
            .spawn(move || {
                let (native, starts) = (&shared.native, shared.terms.starts());
                let mut typist = Typist {
                    native,
                    starts,
                    session,
                    kept: self,
                };
                typist.tend();
                starts.done(&term);
                native.unexpect(&term);
            });
        if let Err(err) = spawned {
            crate::daemon::log(&format!("Could not start thread to wait for {id}: {err}"));
        }
    }
}

/// 常驻进程升级以后：上一个程序正起到一半的接着起。要在开始盯终端（`Native::start`）以前，不然先认出来的不知道还有
/// 第一句话要交。
pub(super) fn resume(shared: &Arc<Shared>) {
    for (term, note) in shared.terms.starts().all() {
        let kept: std::result::Result<Kept, _> = serde_json::from_value(note);
        match (shared.terms.get(&term), kept) {
            (Some(session), Ok(kept)) => {
                kept.expect(&shared.native, &term);
                kept.go(shared, session);
            }
            (_, kept) => {
                shared.terms.starts().done(&term);
                if let Err(err) = kept {
                    let why = format!("Could not finish starting session {term}: {err}");
                    crate::daemon::log(&why);
                }
            }
        }
    }
}

/// 起程序、交第一句话等到的。
enum Came {
    /// 没起来，或者还没交就退出了
    Fell,
    /// 起来了，那句话没交成：原因
    Unsent(String),
    /// 交了，或者会话结束了
    Over,
}

/// 没起来以后等到的。
enum Next {
    /// 点了「重新启动」
    Again,
    /// 人自己在终端里把程序起来了
    Begun,
    /// 会话结束了
    Over,
}

/// 替人在终端里起程序、交第一句话的。
struct Typist<'a> {
    native: &'a Native,
    starts: &'a Starts,
    session: Arc<Session>,
    kept: Kept,
}

impl Typist<'_> {
    /// 从记着的那一步盯到第一句话交给程序，或者会话结束。
    fn tend(&mut self) {
        loop {
            match self.kept.step.clone() {
                Step::Prep(prep) => {
                    if !wait_prompt(&self.session) {
                        return;
                    }
                    self.enter(Line::plain(prep), Step::Prepping);
                }
                Step::Prepping => {
                    if !prep_over(&self.session) {
                        return;
                    }
                    self.turn(Step::Enter);
                }
                Step::Enter => {
                    let first = self.kept.first.clone();
                    let shell = &self.kept.begin.shell;
                    let within = &mut self.kept.within;
                    match first_line(&self.session, first, Way::Linked, "", shell, within) {
                        Some((typed, paste)) => {
                            // 改过的命令带不了第一句话：也由 kuaid 拿着
                            if paste.is_some() {
                                self.kept.held = true;
                                self.native.retried(&self.session.id, true);
                            }
                            self.enter(typed.line.clone(), Step::Wait(typed));
                        }
                        None => self.fell(tr("已取消等待代理").to_string(), None),
                    }
                }
                Step::Wait(typed) => match self.hand_over(&typed) {
                    Came::Over => return,
                    Came::Fell => {
                        let why = last_words(&self.session, &typed);
                        let unread = Some(typed).filter(|typed| !taken(&self.session, typed));
                        self.fell(why, unread);
                    }
                    Came::Unsent(why) => {
                        // 待查看从这时算
                        self.session.turn(false);
                        self.native.unsent(&self.session.id, why);
                    }
                },
                Step::Unsent(_) => match self.resend() {
                    true => self.turn(Step::Wait(Typed::default())),
                    false => return,
                },
                Step::Fell { unread, .. } => match self.next() {
                    Next::Over => return,
                    Next::Begun => self.turn(Step::Wait(Typed::default())),
                    Next::Again => {
                        // 再输入一次的话，先那一行起来的程序会把后一行当成人说的话：先接着等它一次
                        let unread = unread.filter(|_| !self.kept.waited);
                        self.kept.waited = unread.is_some();
                        match unread.filter(|_| !self.touched()) {
                            Some(typed) => self.turn(Step::Wait(typed)),
                            None => self.again(),
                        }
                    }
                },
            }
            if !self.session.glance().alive {
                return;
            }
        }
    }

    /// 到了下一步。
    fn turn(&mut self, step: Step) {
        self.kept.step = step;
        self.starts.keep(&self.session.id, self.kept.note());
    }

    /// 输入一行、回车，就到了 `step`。
    fn enter(&mut self, line: Line, step: Step) {
        let (session, kept) = (&self.session, &mut self.kept);
        self.starts.act(&session.id, || {
            session.input(line.keys());
            kept.step = step;
            ((), Some(kept.note()))
        });
    }

    /// 没起来，写明原因。
    fn fell(&mut self, why: String, unread: Option<Typed>) {
        if !self.session.glance().alive {
            return;
        }
        self.kept.keys = self.session.keystrokes();
        // 待查看从这时算
        self.session.turn(false);
        (self.native).fell(&self.session.id, why.clone(), self.kept.keys);
        self.turn(Step::Fell { why, unread });
    }

    /// 没起来以后，人在终端里敲过键。
    fn touched(&self) -> bool {
        self.session.keystrokes() != self.kept.keys
    }

    /// 「重新启动」：照原来的再输入一次。
    fn again(&mut self) {
        let ready = match self.kept.begin.ready(self.native, None) {
            Ok(ready) => ready,
            Err(err) => return self.fell(err.to_string(), None),
        };
        self.native.retried(&self.session.id, ready.held);
        // 另起了一个，它的权限模式重新看
        self.kept.told = false;
        self.session.prove(&self.kept.begin.mode);
        if let Some(boxed) = ready.boxed {
            self.session.wrap(boxed.wrapped, &boxed.picked.label);
        }
        let touched = self.touched();
        let (session, kept) = (&self.session, &mut self.kept);
        self.starts.act(&session.id, || {
            // 在终端里敲了一半的不要接在命令前面
            if touched {
                session.input(vec![3]);
            }
            kept.within.want(ready.env);
            (kept.first, kept.held) = (ready.first, ready.held);
            (kept.patience, kept.step) = (ready.patience, Step::Enter);
            ((), Some(kept.note()))
        });
    }

    /// 等程序起来，把第一句话交给它。
    fn hand_over(&mut self, typed: &Typed) -> Came {
        let (term, kept) = (&self.session.id, &mut self.kept);
        let mut patience = kept.patience;
        let since = Instant::now();
        let mut lost = Instant::now();
        let (mut ran, mut busy, mut gone, mut steady) = (false, false, 0, 0);
        loop {
            std::thread::sleep(TICK);
            if !self.session.glance().alive {
                return Came::Over;
            }
            let stage = self.native.stage(term);
            ran |= stage.is_some();
            match stage.is_some() || self.session.busy() {
                true => (busy, gone) = (true, 0),
                false => gone += 1,
            }
            // 没跑起来（没装、参数不对），跑起来又退出了。shell 收下命令以前跑的是它的启动脚本
            let quit = || busy && taken(&self.session, typed) || finished(&self.session, typed);
            if gone >= GONE && (ran || since.elapsed() >= START_WAIT || quit()) {
                return Came::Fell;
            }
            if stage.is_none() && patience.is_some_and(|patience| since.elapsed() >= patience) {
                patience = None;
                self.native.slow(term);
            }
            let Some(text) = self.native.holding(term) else {
                // 写在命令里的，起来就是收到了
                match self.native.begun(term) {
                    true => return Came::Over,
                    false => continue,
                }
            };
            // 在问人（信任目录、登录）、人自己先用上了：接着等
            if matches!(stage, Some(Status::Waiting | Status::Running)) {
                lost = Instant::now();
            }
            steady = match stage {
                Some(Status::Idle) => steady + 1,
                _ => 0,
            };
            let left = lost.elapsed() < HOLD;
            if steady < STEADY && left {
                continue;
            }
            let came = self.starts.act(term, || {
                let sent = match steady >= STEADY {
                    true => self.native.hand(term, &text),
                    false => Err(anyhow::anyhow!(tr("尚未识别程序的界面，请切换到终端"))),
                };
                let Err(err) = sent else {
                    self.native.held_sent(term);
                    return (Some(Came::Over), None);
                };
                // 刚看到的输入框又被盖住了、程序正好退出了：什么都还没写
                let unwritten = crate::native::not_ready(&err) || !self.session.busy();
                if unwritten && left {
                    return (None, Some(kept.note()));
                }
                crate::daemon::log(&format!(
                    "Could not deliver the first message for session {term}: {err:#}"
                ));
                let why = err.to_string();
                kept.told = self.session.unproven().is_none();
                kept.step = Step::Unsent(why.clone());
                (Some(Came::Unsent(why)), Some(kept.note()))
            });
            if let Some(came) = came {
                return came;
            }
        }
    }

    /// 第一句话没交成以后：点了「重新发送」的是真；人接着说了别的、程序退出了、会话结束了的不用再等。
    fn resend(&self) -> bool {
        let term = &self.session.id;
        // 刚换成新程序的，对话要过一阵才认回来
        let (mut seen, mut gone) = (false, 0);
        loop {
            std::thread::sleep(TICK);
            if !self.session.glance().alive {
                return false;
            }
            if self.native.again(term) {
                return true;
            }
            match self.native.stuck(term) {
                Some(true) => (seen, gone) = (true, 0),
                // 正好在这时点的
                Some(false) => return self.native.again(term),
                None => gone += 1,
            }
            if gone >= if seen { GONE } else { UNSEEN } {
                return false;
            }
        }
    }

    /// 没起来：等人。
    fn next(&self) -> Next {
        let term = &self.session.id;
        loop {
            std::thread::sleep(TICK);
            if !self.session.glance().alive {
                return Next::Over;
            }
            if self.native.again(term) {
                return Next::Again;
            }
            match self.native.expected(term) {
                Some(true) => {}
                // 正好在这时点的
                Some(false) if self.native.again(term) => return Next::Again,
                Some(false) => return Next::Begun,
                None => return Next::Over,
            }
        }
    }
}
