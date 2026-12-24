//! 从「新建对话」开的会话（`chat.open`）：开一个没有客户端接着的终端，照 agent 实现给的启动计划替用户输入命令
//! 和第一句话。各端先把它显示成对话（[`SessionStart::chat`]）。
//!
//! 程序起来、第一句话交给它以前由 [`Typist::tend`] 盯着：会话列表里报「正在启动」；没起来的写明原因，第一句话留着，等人
//! 点「重新启动」（`chat.restart`），或者自己在终端里把程序起来。

use fr_core::agent::{Open, Status};
use fr_core::program::Program;
use fr_core::protocol::TermLaunch;
use fr_core::runners::Picked;
use fr_core::task::{Launch, PromptVia, Shell};
use fr_plugin::proto::{Plan, Ref};

use super::requests::{log_failed, term_env, term_source};
use super::*;
use crate::deliver::{Typed, finished, last_words, taken};
use crate::native::Native;
use crate::native::runners::{Boxed, Want};
use crate::tasks::{Within, type_first_now, type_prep_now};
use crate::term::Session;

/// 多久看一次程序起来没有
const TICK: Duration = Duration::from_millis(500);
/// 输入命令以后这么久还没跑起来的不等了；看得出已经运行完的（没装、参数不对）马上算
const START_WAIT: Duration = Duration::from_secs(10);
/// 连着这么多次没看到程序在跑才算退出了：起它的脚本两步之间有空档
const GONE: u32 = 2;
/// 连着这么多次都停在输入框上才交第一句话：刚起来时输入框会闪一下，接着换成别的（问信任目录）
const STEADY: u32 = 3;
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
struct Begin {
    program: Program,
    /// 没包的命令：预设的；没用预设的照程序表，那里也没有的是空的
    base: String,
    runner: Option<Picked>,
    options: BTreeMap<String, Value>,
    resume: Option<Ref>,
    handoff: Option<String>,
    cwd: String,
    shell: Shell,
    /// 第一句话
    text: String,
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
    /// 程序家的启动计划。
    fn plan(&self, native: &Native) -> Result<Plan> {
        let (options, resume) = (self.options.clone(), self.resume.clone());
        let plan = native.plan(self.program.id, &self.base, &self.cwd, options, resume)?;
        match crate::native::runners::unmet(&plan, &self.options, true) {
            Some(why) => bail!("{why}"),
            None => Ok(plan),
        }
    }

    /// `planned`：已经问过的启动计划。放进运行环境的，包的时候一起问。
    fn ready(&self, native: &Native, planned: Option<Plan>) -> Result<Ready> {
        let own = self.program.bin();
        let mut boxed = match &self.runner {
            Some(picked) => Some(native.wrap(Want {
                picked: picked.clone(),
                command: if self.base.is_empty() {
                    own
                } else {
                    &self.base
                },
                program: Some(self.program),
                cwd: &self.cwd,
                options: self.options.clone(),
                resume: self.resume.clone(),
                handoff: self.handoff.clone(),
                chat: true,
                tty: true,
                ..Default::default()
            })?),
            None => None,
        };
        let plan = match (&mut boxed, planned) {
            (Some(boxed), _) => boxed.plan.take().unwrap_or_default(),
            (None, Some(plan)) => plan,
            (None, None) => self.plan(native)?,
        };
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
        let command = match (&boxed, self.base.as_str()) {
            (Some(boxed), _) => boxed.command.clone(),
            (None, "") => self.shell.argv_line(&plan.argv).map_err(unsafe_word)?,
            (None, base) => {
                let args = plan.argv.get(1..).unwrap_or_default();
                let args = self.shell.args_line(args).map_err(unsafe_word)?;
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
        let launch = match &boxed {
            Some(boxed) => boxed.launch(&launch, self.shell)?,
            None => launch,
        };
        let launch = launch.carrying(&self.text);
        let held =
            launch.prompt_via(self.shell) == PromptVia::Paste && !self.text.trim().is_empty();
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
                None => plan.env.set.into_iter().collect(),
            },
            patience: (boxed.is_none())
                .then(|| Duration::from_millis(plan.ready_ms).max(Duration::from_secs(30))),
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
        base: base.to_string(),
        runner,
        options: (picks.into_iter())
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| (name.to_string(), json!(value)))
            .collect(),
        resume,
        handoff: more.handoff,
        cwd: open.cwd.clone(),
        shell: crate::tasks::shell_kind(&open.shell),
        text: open.text.clone(),
    };
    // 建工作树以前先看起不起得了。选了运行环境的要知道开在哪个目录才问得了计划：先看能不能包。没选的也要等
    // 工作树建好再问：OpenCode 答计划时就照问的那个目录建好了会话
    let planned = match (&begin.runner, &open.worktree) {
        (Some(picked), _) => {
            (shared.native).check_runner(picked, Some(base).filter(|base| !base.is_empty()))?;
            None
        }
        (None, Some(_)) => None,
        (None, None) => Some(begin.plan(&shared.native)?),
    };
    // 新开工作树：照仓库的设置建，终端开在里面，先运行准备命令
    let (mut made, mut prep, mut fresh) = (more.kept, None, None);
    if let Some(new) = &open.worktree {
        let setup = (shared.workspaces.get()).worktree_of(&open.cwd, cfg!(windows));
        let (tree, failed) = (shared.repos).with_write_lock(Path::new(&open.cwd), || {
            crate::worktree::for_session(&open.cwd, new, &setup, &conn.env())
        })?;
        log_failed(&tree, &failed);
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
    env.extend(fr_core::task::prompt_env(&begin.text));
    env.extend(ready.env.iter().cloned());
    // 进列表以前先记下：列表里头一次出现就带着「正在启动」
    let native = shared.native.clone();
    let first = Some(begin.text.clone()).filter(|text| !text.trim().is_empty());
    let held = ready.held;
    let picks = crate::native::Picks {
        model: open.model.clone(),
        effort: open.effort.clone(),
        mode: shown,
    };
    let within = Within::opened(ready.env.clone());
    let opened = (shared.terms).open_detached_made(
        &open.key,
        &begin.cwd,
        Size::new(120, 32),
        env,
        open.shell.clone(),
        Some(start),
        made.clone(),
        Some(Box::new(move |term| {
            native.expect(term, program, first, held, picks)
        })),
    );
    let session = opened.inspect_err(|_| undo())?;
    let id = session.id.clone();
    let (shared, term) = (shared.clone(), id.clone());
    let watched = std::thread::Builder::new()
        .name(format!("chat-open-{id}"))
        .spawn(move || {
            let mut typist = Typist {
                native: &shared.native,
                session,
                begin,
                shell: open.shell,
                within,
                keys: 0,
            };
            typist.tend(ready, prep);
            shared.native.unexpect(&term);
        });
    if let Err(err) = watched {
        crate::daemon::log(&format!("起不了等 {id} 启动的线程：{err}"));
    }
    Ok(id)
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
    session: Arc<Session>,
    begin: Begin,
    /// 开终端时指定的 shell
    shell: Vec<String>,
    within: Within,
    /// 没起来的那时人在终端里敲过几次键
    keys: u64,
}

impl Typist<'_> {
    /// 从输入命令（新工作树先运行准备命令 `prep`）盯到第一句话交给程序，或者会话结束。
    fn tend(&mut self, ready: Ready, prep: Option<String>) {
        if prep.is_some_and(|prep| !type_prep_now(&self.session, prep)) {
            return;
        }
        let mut patience = ready.patience;
        let mut typed = self.type_in(ready);
        // 输入了、shell 还没收下的那一行；为它等过一次了
        let (mut unread, mut waited): (Option<Typed>, bool) = (None, false);
        loop {
            let line = match typed {
                Ok(typed) => typed,
                Err(why) => {
                    if !self.session.glance().alive {
                        return;
                    }
                    self.keys = self.session.keystrokes();
                    // 待查看从这时算
                    self.session.turn(false);
                    self.native.fell(&self.session.id, why, self.keys);
                    match self.next() {
                        Next::Over => return,
                        Next::Begun => Typed::default(),
                        Next::Again => {
                            // 再输入一次的话，先那一行起来的程序会把后一行当成人说的话：先接着等它一次
                            let unread = unread.take().filter(|_| !waited);
                            waited = unread.is_some();
                            typed = match unread {
                                Some(line) if !self.touched() => Ok(line),
                                _ => self.again(&mut patience),
                            };
                            continue;
                        }
                    }
                }
            };
            if !self.stumbles(&line, patience) {
                return;
            }
            typed = Err(last_words(&self.session, &line));
            unread = Some(line).filter(|line| !taken(&self.session, line));
        }
    }

    /// 没起来以后，人在终端里敲过键。
    fn touched(&self) -> bool {
        self.session.keystrokes() != self.keys
    }

    /// 「重新启动」：照原来的再输入一次。起不了的是原因。
    fn again(&mut self, patience: &mut Option<Duration>) -> Result<Typed, String> {
        let ready = (self.begin.ready(self.native, None)).map_err(|err| err.to_string())?;
        self.native.retried(&self.session.id, ready.held);
        // 在终端里敲了一半的不要接在命令前面
        if self.touched() {
            self.session.input(vec![3]);
        }
        self.within.want(ready.env.clone());
        *patience = ready.patience;
        self.type_in(ready)
    }

    /// 输入命令。等代理时取消了的是原因。
    fn type_in(&mut self, ready: Ready) -> Result<Typed, String> {
        if let Some(boxed) = ready.boxed {
            self.session.wrap(boxed.wrapped, &boxed.picked.label);
        }
        let shell = &self.shell;
        type_first_now(&self.session, ready.first, "", shell, &mut self.within)
            .ok_or_else(|| tr("已取消等待代理").to_string())
    }

    /// 等程序起来，把第一句话交给它。没起来的、还没交就退出了的是真；交了、会话结束了的是假。
    fn stumbles(&self, typed: &Typed, mut patience: Option<Duration>) -> bool {
        let term = &self.session.id;
        let since = Instant::now();
        let mut lost = Instant::now();
        let (mut ran, mut busy, mut gone, mut steady) = (false, false, 0, 0);
        loop {
            std::thread::sleep(TICK);
            if !self.session.glance().alive {
                return false;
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
                return true;
            }
            if stage.is_none() && patience.is_some_and(|patience| since.elapsed() >= patience) {
                patience = None;
                self.native.slow(term);
            }
            let Some(text) = self.native.holding(term) else {
                // 写在命令里的，起来就是收到了
                match self.native.begun(term) {
                    true => return false,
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
            let sent = match steady >= STEADY {
                true => self.native.hand(term, &text),
                false if lost.elapsed() < HOLD => continue,
                false => Err(anyhow::anyhow!("没等到程序停在输入框上")),
            };
            if let Err(err) = &sent {
                // 刚看到的输入框又被盖住了、程序正好退出了：什么都还没写
                let unwritten = crate::native::not_ready(err) || !self.session.busy();
                if unwritten && lost.elapsed() < HOLD {
                    continue;
                }
                let why = format!("会话 {term} 的第一句话没交给程序：{err:#}");
                crate::daemon::log(&why);
            }
            self.native.held_done(term, sent.is_ok());
            return false;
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
                Some(false) => return Next::Begun,
                None => return Next::Over,
            }
        }
    }
}
