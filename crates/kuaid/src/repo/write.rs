//! 写（[`fr_core::write`]）：在后台做，进度、结果记在操作上（[`crate::operation`]，一项）。
//!
//! 同一个 git 目录（common dir，几个工作树共用）的写一次一个，后到的等着；后台的获取给别的写让路。
//! 动手前在锁里核对 [`Expect`]；每一步 git 记进 `steps`（写法、输出、退出码），联网的那步可以取消，
//! 改暂存区、工作区的做完才停（中途结束会留下锁文件）。

use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::time::{Duration, Instant};

use fr_core::exec::{self, OnStderr};
use fr_core::i18n::tr;
use fr_core::operation::{ItemState, OpStep};
use fr_core::state::InProgress;
use fr_core::write::{self as w, Expect, Write};
use fr_core::{rebase, state};
use serde_json::Value;

use crate::operation::Op;

mod content;
mod custom;
mod history;
mod index;
mod net;
mod refs;
mod snap;

pub(super) use snap::inside;

/// 一步的输出各留最后这么多（字节）：报错在最后。
const KEEP: usize = 64 * 1024;

/// 一步的标准输出交给调用方解析的最多这么多（字节，从头起）：要解析的都很短（`stash drop` 的一句），
/// 自定义命令、获取这类可能输出很多的不攒全。
const STDOUT_MAX: usize = 1 << 20;

/// 命令的写法最长这么多个字。
const COMMAND_MAX: usize = 1000;

/// 正在跑的一步多久报一次输出。
const LIVE_EVERY: Duration = Duration::from_millis(200);

/// 命令行上最多直接写这么多个路径，再多的从标准输入给（Windows 的命令行有长度上限）。
const ARG_PATHS: usize = 8;

/// 各 git 目录的写锁，和正拿着它的后台获取。
#[derive(Default)]
pub struct Locks(Mutex<HashMap<String, Slot>>);

#[derive(Default)]
struct Slot {
    lock: Weak<Mutex<()>>,
    /// 拿着锁的后台获取
    background: Weak<Op>,
    /// 在等这把锁的写（后台的不算）
    waiting: usize,
}

impl Locks {
    /// Windows 不分大小写，两种斜杠都算。
    fn key(common: &str) -> String {
        match cfg!(windows) {
            true => common.replace('\\', "/").to_lowercase(),
            false => common.to_string(),
        }
    }

    fn of(&self, common: &str) -> Arc<Mutex<()>> {
        let key = Self::key(common);
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(lock) = map.get(&key).and_then(|slot| slot.lock.upgrade()) {
            return lock;
        }
        map.retain(|_, slot| slot.lock.strong_count() > 0);
        let lock = Arc::new(Mutex::new(()));
        map.entry(key).or_default().lock = Arc::downgrade(&lock);
        lock
    }

    /// 等锁拿锁（后台的获取拿着的话叫它停下让路）。
    fn take<'a>(&self, common: &str, lock: &'a Mutex<()>) -> MutexGuard<'a, ()> {
        let background = {
            let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = map.entry(Self::key(common)).or_default();
            slot.waiting += 1;
            slot.background.upgrade()
        };
        if let Some(op) = background {
            op.cancel();
        }
        let held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = map.get_mut(&Self::key(common)) {
            slot.waiting = slot.waiting.saturating_sub(1);
        }
        held
    }

    /// 后台的获取拿到锁以后登记；有写在等就不登记（回 false，这次不做了）。`None` 是做完了。
    fn set_background(&self, common: &str, op: Option<&Arc<Op>>) -> bool {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = map.entry(Self::key(common)).or_default();
        if op.is_some() && slot.waiting > 0 {
            return false;
        }
        slot.background = op.map(Arc::downgrade).unwrap_or_default();
        true
    }

    /// 在这个仓库的写锁里做 `work`（几个仓库一起获取、拉取的每一个）。读不出 git 目录的直接做。
    pub fn with<T>(&self, root: &Path, work: impl FnOnce() -> T) -> T {
        let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let Ok(common) = fr_core::git::run(root, &args) else {
            return work();
        };
        let common = String::from_utf8_lossy(&common).trim().to_string();
        let lock = self.of(&common);
        let _held = self.take(&common, &lock);
        work()
    }
}

/// 后台获取拿着锁的这段时间登记着，做完（含提前返回）注销。
struct Background<'a> {
    locks: &'a Locks,
    common: &'a str,
}

impl Drop for Background<'_> {
    fn drop(&mut self) {
        self.locks.set_background(self.common, None);
    }
}

/// 写里的一步：一条 git。
pub struct Step {
    pub args: Vec<String>,
    pub stdin: Option<Vec<u8>>,
    /// 联网的：可以取消
    pub net: bool,
    /// 给人看的写法；空着照参数写
    pub shown: Option<String>,
}

impl Step {
    pub fn new(args: &[&str]) -> Step {
        Step::args(args.iter().map(|arg| arg.to_string()).collect())
    }

    pub fn args(args: Vec<String>) -> Step {
        Step {
            args,
            stdin: None,
            net: false,
            shown: None,
        }
    }

    pub fn input(self, stdin: Vec<u8>) -> Step {
        Step {
            stdin: Some(stdin),
            ..self
        }
    }

    pub fn net(self) -> Step {
        Step { net: true, ..self }
    }

    pub fn shown(self, text: String) -> Step {
        Step {
            shown: Some(text),
            ..self
        }
    }

    /// 给人看的写法：前面的 `-c 名字=值` 不写，带凭据的地址遮掉，太长截断。
    fn command(&self) -> String {
        let text = match &self.shown {
            Some(text) => text.clone(),
            None => {
                let mut rest = self.args.as_slice();
                while let [flag, _, tail @ ..] = rest
                    && flag == "-c"
                {
                    rest = tail;
                }
                format!("git {}", rest.join(" "))
            }
        };
        let text = fr_core::git::redact_urls(&text).into_owned();
        match text.chars().count() > COMMAND_MAX {
            true => text.chars().take(COMMAND_MAX).collect::<String>() + "…",
            false => text,
        }
    }
}

/// 参数不对。
pub fn invalid(name: &str) -> Fail {
    Fail::Other(fr_core::tf!("参数无效：{name}", name))
}

/// 用户填的名字、写法（分支、提交、远程地址）：空的、以 `-` 开头（会被当成选项）、带换行的不收。
pub fn plain(value: &str, name: &str) -> Result<(), Fail> {
    match value.is_empty() || value.starts_with('-') || value.contains(['\n', '\0']) {
        true => Err(invalid(name)),
        false => Ok(()),
    }
}

/// 一次在命令行上最多写这么多字节的路径（Windows 的命令行上限约 32K 个字）。
const PATHS_BYTES: usize = 8 * 1024;

/// 路径只能写在命令行上的（`clean`、`diff`、`ls-files` 不认 `--pathspec-from-file`）分成几批，一批不超过
/// [`PATHS_BYTES`]。
pub fn batches(paths: &[String]) -> impl Iterator<Item = &[String]> {
    let mut rest = paths;
    std::iter::from_fn(move || {
        let mut bytes = 0;
        let fits = |path: &&String| {
            bytes += path.len() + 1;
            bytes <= PATHS_BYTES
        };
        let n = rest.iter().take_while(fits).count().max(1);
        let batch;
        (batch, rest) = rest.split_at_checked(n)?;
        Some(batch)
    })
}

/// 路径能不能交给 git：空的、读状态时认不出的字符换成了 U+FFFD 的不行（交给 git 的名字和真的对不上，
/// 碰巧和别的文件同名还会改错）。
fn check_paths(paths: &[String]) -> Result<(), Fail> {
    if paths.is_empty() {
        return Err(Fail::Other(fr_core::tf!(
            "参数无效：{name}",
            name = "paths"
        )));
    }
    if paths
        .iter()
        .any(|path| path.contains(char::REPLACEMENT_CHARACTER))
    {
        return Err(Fail::Other(
            tr("文件名不是 UTF-8 编码，请在终端中处理。").into(),
        ));
    }
    Ok(())
}

/// 带路径的一步：`base` 后面接路径。路径少的直接写在命令行上，多的从标准输入给（每个后面一个 NUL）：
/// `update-index` 用 `-z --stdin`，`add`、`reset`、`checkout` 这类用 `--pathspec-from-file`。
/// `git clean` 两样都不认，用 [`clean_steps`]。
pub fn with_paths(base: &[&str], paths: &[String]) -> Result<Step, Fail> {
    check_paths(paths)?;
    debug_assert!(base.first() != Some(&"clean"), "clean 用 clean_steps");
    let mut args: Vec<String> = base.iter().map(|arg| arg.to_string()).collect();
    if paths.len() <= ARG_PATHS {
        args.push("--".into());
        args.extend(paths.iter().cloned());
        return Ok(Step::args(args));
    }
    let shown = format!("git {} -- {}", base.join(" "), paths.join(" "));
    match base.first() {
        Some(&"update-index") => args.extend(["-z".into(), "--stdin".into()]),
        _ => args.extend([
            "--pathspec-from-file=-".into(),
            "--pathspec-file-nul".into(),
        ]),
    }
    let mut stdin = Vec::new();
    for path in paths {
        stdin.extend_from_slice(path.as_bytes());
        stdin.push(0);
    }
    Ok(Step::args(args).input(stdin).shown(shown))
}

/// `git clean <base> -- 路径`，路径多的分几次（见 [`batches`]）。
pub fn clean_steps(base: &[&str], paths: &[String]) -> Result<Vec<Step>, Fail> {
    check_paths(paths)?;
    Ok(batches(paths)
        .map(|batch| {
            let head = ["clean"].iter().chain(base).chain(&["--"]);
            let args = head.map(|arg| arg.to_string());
            Step::args(args.chain(batch.iter().cloned()).collect())
        })
        .collect())
}

/// 一步的结果。
pub struct Out {
    /// 退出码；起不来、被结束的没有
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// 两路输出按到达先后合在一起的
    pub said: String,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// git 说的话：两路输出按到达先后。
    pub fn text(&self) -> String {
        self.said.trim().to_string()
    }
}

/// 写没做成。
#[derive(Debug)]
pub enum Fail {
    /// 有一步 git 没成（记在 `steps` 里了）
    Step,
    /// 写前核对没对上：给人看的一句话（不给是通用的那句）
    Changed(Option<String>),
    /// 别的：给人看的一句话（参数不对、读不了）
    Other(String),
}

/// 写做完了：各操作自己的结果（[`fr_core::operation::OpItem::data`]）。
pub type Done = Result<Option<Value>, Fail>;

/// 一个写要做的：在锁里核对完以后做 `work`。
pub struct Job {
    /// 用了 git 的自动贮藏：做完看它有没有放不回去、留在贮藏列表里
    pub autostash: bool,
    /// 会变基：做完看停在哪
    pub rebase: bool,
    /// 改写历史的：做成了在锁里读 HEAD，放进 `data.head`（撤销时核对还在这里）
    pub history: bool,
    /// 后台的（自动获取）：仓库正忙就不做，别的写来了停下
    pub background: bool,
    pub work: Box<dyn FnOnce(&Run) -> Done + Send>,
}

impl Job {
    pub fn plain(work: impl FnOnce(&Run) -> Done + Send + 'static) -> Job {
        Job {
            autostash: false,
            rebase: false,
            history: false,
            background: false,
            work: Box::new(work),
        }
    }

    /// 改写历史的；`rebase` 是会变基（带 `--autostash`，可能停下）。
    pub fn history(rebase: bool, work: impl FnOnce(&Run) -> Done + Send + 'static) -> Job {
        Job {
            autostash: rebase,
            rebase,
            history: true,
            background: false,
            work: Box::new(work),
        }
    }
}

/// 写的时候用的：仓库、记在哪个操作上、问密码的环境。
pub struct Run<'a> {
    op: &'a Arc<Op>,
    item: usize,
    pub root: PathBuf,
    env: &'a [(String, String)],
}

/// 正在跑的一步收到的输出：各只留最后一段（[`KEEP`] 到两倍之间），不随输出一直涨。
#[derive(Default)]
struct Live {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    said: Vec<u8>,
    shown: Option<Instant>,
}

/// 接上一段输出，超过两倍 [`KEEP`] 时去掉前面的，只留最后 [`KEEP`]。
fn append_tail(buf: &mut Vec<u8>, chunk: &[u8]) {
    buf.extend_from_slice(chunk);
    if buf.len() > 2 * KEEP {
        let cut = buf.len() - KEEP;
        buf.drain(..cut);
    }
}

impl Live {
    /// 记进操作：输出各留最后一段，进度是标准错误的最后一行。
    fn publish(&mut self, op: &Op, item: usize, index: usize, force: bool) {
        if !force && self.shown.is_some_and(|at| at.elapsed() < LIVE_EVERY) {
            return;
        }
        self.shown = Some(Instant::now());
        let (stdout, stderr, said) = (tail(&self.stdout), tail(&self.stderr), tail(&self.said));
        let progress = last_line(&stderr);
        op.update(item, |it| {
            if let Some(step) = it.steps.get_mut(index) {
                step.stdout = stdout;
                step.stderr = stderr;
                step.said = Some(said);
            }
            it.progress = progress;
        });
    }
}

/// 最后 [`KEEP`] 个字节（从字的边界起）。
fn tail(bytes: &[u8]) -> String {
    let mut start = bytes.len().saturating_sub(KEEP);
    while start > 0 && start < bytes.len() && bytes[start] & 0xC0 == 0x80 {
        start += 1;
    }
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// 最后一行不空的：git 用 `\r` 刷新同一行进度。
fn last_line(text: &str) -> Option<String> {
    (text.split(['\r', '\n']))
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_string)
}

impl Run<'_> {
    /// 跑一条 git，不记进 `steps`（读、核对）：（退出码，标准输出，标准错误）。
    fn raw(&self, args: &[String], stdin: Option<Vec<u8>>) -> (Option<i32>, Vec<u8>, String) {
        let started = exec::spawn_env(&self.root, args, stdin, None, self.env);
        match started.and_then(|(running, _killer)| running.collect()) {
            Ok((out, finished)) => (finished.code, out, finished.stderr),
            Err(err) => (None, Vec::new(), format!("{err:#}")),
        }
    }

    /// 读（不记进 `steps`）：成功时的标准输出，失败以 git 说的话失败。
    pub fn read(&self, args: &[&str]) -> Result<Vec<u8>, Fail> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        match self.raw(&args, None) {
            (Some(0), out, _) => Ok(out),
            (_, _, stderr) => Err(Fail::Other(stderr)),
        }
    }

    /// 同 [`Self::read`]，用另一个暂存区文件。
    fn read_with_index(&self, index: &Path, args: &[&str]) -> Result<Vec<u8>, Fail> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let index = (
            "GIT_INDEX_FILE".into(),
            index.to_string_lossy().into_owned(),
        );
        let env = [self.env, &[index]].concat();
        let started = exec::spawn_env(&self.root, &args, None, None, &env);
        match started.and_then(|(running, _killer)| running.collect()) {
            Ok((out, finished)) if finished.code == Some(0) => Ok(out),
            Ok((_, finished)) => Err(Fail::Other(finished.stderr)),
            Err(err) => Err(Fail::Other(format!("{err:#}"))),
        }
    }

    /// 同 [`Self::read`]，带标准输入。
    pub fn read_input(&self, args: &[&str], stdin: Vec<u8>) -> Result<Vec<u8>, Fail> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        match self.raw(&args, Some(stdin)) {
            (Some(0), out, _) => Ok(out),
            (_, _, stderr) => Err(Fail::Other(stderr)),
        }
    }

    /// 记一步不是 git 的（kuaid 自己读写文件）：写法，没成时的原因。
    pub fn record(&self, command: String, failed: Option<String>) {
        self.op.update(self.item, |it| {
            it.steps.push(OpStep {
                command,
                done: true,
                code: Some(if failed.is_some() { 1 } else { 0 }),
                stderr: failed.unwrap_or_default(),
                ..Default::default()
            });
        });
    }

    /// 读一行：成功且不空时去掉首尾空白的输出，别的都算没有（核对用）。
    fn probe(&self, args: &[&str]) -> Option<String> {
        let out = self.read(args).ok()?;
        let text = String::from_utf8_lossy(&out).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// 跑一步，记进 `steps`；联网的可以取消（取消了的不再开始）。
    pub fn step(&self, step: Step) -> Out {
        let started = Instant::now();
        let mut index = 0;
        let command = step.command();
        self.op.update(self.item, |it| {
            index = it.steps.len();
            it.steps.push(OpStep {
                command,
                net: step.net,
                ..Default::default()
            });
            it.progress = None;
        });
        let end = |code: Option<i32>, live: &mut Live| {
            live.publish(self.op, self.item, index, true);
            let both = !live.stdout.is_empty() && !live.stderr.is_empty();
            let ms = started.elapsed().as_millis() as u64;
            self.op.update(self.item, |it| {
                if let Some(step) = it.steps.get_mut(index) {
                    step.done = true;
                    step.code = code;
                    step.ms = ms;
                    if !both {
                        step.said = None;
                    }
                }
                it.progress = None;
            });
        };
        if step.net && self.op.cancelled() {
            end(None, &mut Live::default());
            return Out {
                code: None,
                stdout: Vec::new(),
                stderr: tr("已取消").into(),
                said: tr("已取消").into(),
            };
        }
        let live = Arc::new(Mutex::new(Live::default()));
        let on_stderr: OnStderr = {
            let (live, op, item) = (live.clone(), self.op.clone(), self.item);
            Box::new(move |chunk: &[u8]| {
                let mut live = live.lock().unwrap_or_else(PoisonError::into_inner);
                append_tail(&mut live.stderr, chunk);
                append_tail(&mut live.said, chunk);
                live.publish(&op, item, index, false);
            })
        };
        let spawned = exec::spawn_env(
            &self.root,
            &step.args,
            step.stdin,
            Some(on_stderr),
            self.env,
        );
        let (running, killer) = match spawned {
            Ok(started) => started,
            Err(err) => {
                let mut live = live.lock().unwrap_or_else(PoisonError::into_inner);
                let text = format!("{err:#}");
                live.stderr = text.clone().into_bytes();
                end(None, &mut live);
                return Out {
                    code: None,
                    stdout: Vec::new(),
                    stderr: text.clone(),
                    said: text,
                };
            }
        };
        if step.net {
            self.op.running(self.item, Some(killer));
        }
        let mut stdout = Vec::new();
        let finished = running.finish(|chunk| {
            let room = STDOUT_MAX.saturating_sub(stdout.len());
            stdout.extend_from_slice(&chunk[..chunk.len().min(room)]);
            let mut live = live.lock().unwrap_or_else(PoisonError::into_inner);
            append_tail(&mut live.stdout, chunk);
            append_tail(&mut live.said, chunk);
            live.publish(self.op, self.item, index, false);
        });
        if step.net {
            self.op.running(self.item, None);
        }
        let mut live = live.lock().unwrap_or_else(PoisonError::into_inner);
        let (code, stderr) = match finished {
            Ok(finished) => (finished.code, finished.stderr),
            Err(err) => {
                let text = format!("{err:#}");
                append_tail(&mut live.stderr, text.as_bytes());
                (None, text)
            }
        };
        end(code, &mut live);
        Out {
            code,
            stdout,
            stderr,
            said: String::from_utf8_lossy(&live.said).into_owned(),
        }
    }

    /// 跑一步，没成就以它失败。
    pub fn must(&self, step: Step) -> Result<Out, Fail> {
        let out = self.step(step);
        match out.ok() {
            true => Ok(out),
            false => Err(Fail::Step),
        }
    }

    /// 停在一半的操作（合并、变基、挑拣、还原）。
    fn in_progress(&self) -> Option<InProgress> {
        let (code, out, _) = self.raw(&state::args(), Some(state::stdin()));
        let rebasing = || rebase::under_way(&self.root, &self.raw(&rebase::paths_args(), None).1);
        (code == Some(0))
            .then(|| state::parse(&out, rebasing))
            .flatten()
    }

    /// 贮藏列表（[`fr_core::refs::stash_args`] 的输出）。
    fn stashes(&self) -> Vec<u8> {
        self.raw(&fr_core::refs::stash_args(), None).1
    }

    /// 变基停在哪；不在变基时 None。
    fn rebase(&self) -> Option<rebase::Paused> {
        let (code, paths, _) = self.raw(&rebase::paths_args(), None);
        if code != Some(0) {
            return None;
        }
        let head = self.probe(&["rev-parse", "-q", "--verify", "HEAD"]);
        rebase::read_state(&self.root, &paths, head.as_deref().unwrap_or_default())
    }

    /// 有停在一半的操作：合并、变基（含按清单停下的）、挑拣、还原、`git am`。
    fn busy(&self) -> bool {
        if self.in_progress().is_some() {
            return true;
        }
        let (code, paths, _) = self.raw(&rebase::paths_args(), None);
        let paths = String::from_utf8_lossy(&paths);
        code != Some(0)
            || paths
                .lines()
                .any(|path| self.root.join(path.trim()).exists())
    }
}

/// 在锁里核对写前的样子：对不上 [`Fail::Changed`]。
fn check(run: &Run, expect: &Expect) -> Result<(), Fail> {
    if let Some(head) = &expect.head {
        let branch = run.probe(&["symbolic-ref", "-q", "HEAD"]);
        let id = run.probe(&["rev-parse", "-q", "--verify", "HEAD"]);
        if branch != head.branch || id != head.id {
            return Err(Fail::Changed(None));
        }
    }
    for rev in &expect.revs {
        if rev.rev.starts_with('-') || rev.rev.is_empty() {
            return Err(Fail::Other(fr_core::tf!("参数无效：{name}", name = "rev")));
        }
        if run.probe(&["rev-parse", "-q", "--verify", &rev.rev]) != rev.id {
            return Err(Fail::Changed(None));
        }
    }
    if let Some(content) = &expect.content {
        let token = fingerprint(&run.root, &content.tracked, &content.untracked, run.env)
            .map_err(|err| Fail::Other(format!("{err:#}")))?;
        if token != content.token {
            let text = tr("文件在确认期间有新的改动，未执行。请查看最新改动后重试。");
            return Err(Fail::Changed(Some(text.into())));
        }
    }
    if expect.idle && run.busy() {
        return Err(Fail::Changed(None));
    }
    if let Some(staged) = &expect.staged {
        let args = [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=no",
        ];
        let out = run.read(&args)?;
        let status = fr_core::status::parse(&out);
        if w::staged_digest(status.head.as_deref(), status.entries.iter()) != *staged {
            let text = tr("暂存内容已变化，未执行。请检查后重试。");
            return Err(Fail::Changed(Some(text.into())));
        }
    }
    Ok(())
}

/// `repo.fingerprint`（见 [`w::FingerprintAsk`]）。git 的退出码和报错也算进去：两次报同样的错算
/// 一样，交给后面真正执行时报。起不来 git 才出错。
pub fn fingerprint(
    root: &Path,
    tracked: &[String],
    untracked: &[String],
    env: &[(String, String)],
) -> anyhow::Result<String> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut feed = |code: Option<i32>, out: &[u8], err: &str| {
        code.hash(&mut hasher);
        out.hash(&mut hasher);
        err.hash(&mut hasher);
    };
    let run = |args: Vec<String>, stdin: Option<Vec<u8>>| -> anyhow::Result<_> {
        let (running, _killer) = exec::spawn_env(root, &args, stdin, None, env)?;
        let (out, finished) = running.collect()?;
        Ok((finished.code, out, finished.stderr))
    };
    let list = |base: &[&str], paths: &[String]| {
        let mut args: Vec<String> = base.iter().map(|arg| arg.to_string()).collect();
        args.extend(paths.iter().cloned());
        args
    };
    if !tracked.is_empty() {
        let base = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--full-index",
            "--",
        ];
        for batch in batches(tracked) {
            let (code, out, err) = run(list(&base, batch), None)?;
            feed(code, &out, &err);
        }
        // git diff 按过滤后的内容比：只改了换行写法这类原样字节的变化看不出来，点名的文件再看大小、
        // 修改时间（目录不看：里面多个文件就会变）
        for path in tracked {
            if let Ok(meta) = std::fs::symlink_metadata(root.join(path))
                && !meta.is_dir()
            {
                let stamp = format!("{path}\0{}\0{:?}", meta.len(), meta.modified().ok());
                feed(None, stamp.as_bytes(), "");
            }
        }
    }
    if !untracked.is_empty() {
        let base = ["ls-files", "--others", "--exclude-standard", "-z", "--"];
        let (mut code, mut listed) = (Some(0), Vec::new());
        for batch in batches(untracked) {
            let (ended, out, err) = run(list(&base, batch), None)?;
            feed(ended, &out, &err);
            listed.extend(out);
            code = code.and(ended).filter(|code| *code == 0);
        }
        // 原样字节（--no-filters，和撤销用的快照一样）。--stdin-paths 一行一个：名字里带换行的单独算
        let (plain, odd): (Vec<&[u8]>, Vec<&[u8]>) = (listed.split(|b| *b == 0))
            .filter(|name| !name.is_empty())
            .partition(|name| !name.contains(&b'\n'));
        if code == Some(0) && !plain.is_empty() {
            let args = ["hash-object", "--no-filters", "--stdin-paths"]
                .map(String::from)
                .to_vec();
            let (code, out, err) = run(args, Some(plain.join(&b'\n')))?;
            feed(code, &out, &err);
        }
        for name in odd.iter().filter(|_| code == Some(0)) {
            let mut args = ["hash-object", "--no-filters", "--"]
                .map(String::from)
                .to_vec();
            args.push(String::from_utf8_lossy(name).into_owned());
            let (code, out, err) = run(args, None)?;
            feed(code, &out, &err);
        }
    }
    Ok(format!("{:016x}", hasher.finish()))
}

/// 做一个写：等锁、核对、做，把结果记在 `op` 的第一项上。动过手的，记结果前先 `reread`（重读仓库、
/// 推给订阅的）：等结果的收到回话时已经推了。
pub fn run(
    locks: &Locks,
    op: &Arc<Op>,
    root: &str,
    expect: &Expect,
    job: Job,
    env: &[(String, String)],
    reread: &dyn Fn(),
) {
    let run = Run {
        op,
        item: 0,
        root: PathBuf::from(root),
        env,
    };
    let common = match common_dir(&run) {
        Ok(common) => common,
        Err(fail) => return finish(op, Err(fail), Extra::default()),
    };
    let lock = locks.of(&common);
    let _held = match job.background {
        // 后台的：仓库正忙、有写在等就不做（这一项记成取消）
        true => match lock.try_lock() {
            Ok(held) => held,
            Err(TryLockError::Poisoned(held)) => held.into_inner(),
            Err(TryLockError::WouldBlock) => return op.cancel(),
        },
        false => locks.take(&common, &lock),
    };
    let _background = match job.background {
        true if !locks.set_background(&common, Some(op)) => return op.cancel(),
        true => Some(Background {
            locks,
            common: &common,
        }),
        false => None,
    };
    // 等锁时取消了：什么都没做（取消和开始是同一次转换，见 `Op::begin`）
    if !op.begin(0) {
        return;
    }
    let was = run.in_progress();
    let watch_stash = job.autostash || was.is_some();
    let stashed: Vec<String> = match watch_stash {
        true => fr_core::refs::parse(&[], &run.stashes())
            .stashes
            .into_iter()
            .map(|stash| stash.target)
            .collect(),
        false => Vec::new(),
    };
    if let Err(fail) = check(&run, expect) {
        return finish(op, Err(fail), Extra::default());
    }
    let result = (job.work)(&run);
    let cancelled = op.cancelled() && result.is_err();
    let mut extra = Extra::default();
    if !cancelled {
        // 没成：看是不是合并、变基这类遇到冲突停下了
        if matches!(result, Err(Fail::Step)) {
            extra.in_progress = run.in_progress();
        }
        // 变基按清单停下（停下修改、拆分）时退出码是 0：看变基目录还在不在。只给会推进变基的写：
        // 停着时做的普通写（丢弃、提交、拆分时的重置）带上它，界面会当成「这次停下了」，漏掉自己的结果
        if job.rebase {
            extra.rebase = run.rebase();
        }
        if job.history && result.is_ok() {
            extra.head = run.probe(&["rev-parse", "-q", "--verify", "HEAD"]);
        }
        extra.kept_autostash =
            watch_stash && fr_core::stash::kept_autostash(&run.stashes(), &stashed);
    }
    reread();
    finish(op, result, extra);
}

/// 克隆（`repo.clone`）：不在哪个仓库里，不排队。
pub fn clone(op: &Arc<Op>, ask: w::CloneAsk, env: &[(String, String)]) {
    let result = net::clone(op, ask, env);
    finish(op, result, Extra::default());
}

/// 仓库的 git 目录：几个工作树共用的那个。
fn common_dir(run: &Run) -> Result<String, Fail> {
    let out = run.read(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// 结果里除了成没成以外的。
#[derive(Default)]
struct Extra {
    in_progress: Option<InProgress>,
    rebase: Option<rebase::Paused>,
    kept_autostash: bool,
    /// 改写历史的做完时的 HEAD
    head: Option<String>,
}

fn finish(op: &Op, result: Done, extra: Extra) {
    let cancelled = op.cancelled() && result.is_err();
    op.update(0, |it| {
        let (state, outcome, message) = match &result {
            _ if cancelled => (ItemState::Cancelled, "cancelled", tr("已取消").to_string()),
            Ok(_) => (ItemState::Done, "done", String::new()),
            Err(Fail::Step) => (ItemState::Failed, "failed", String::new()),
            Err(Fail::Changed(text)) => (
                ItemState::Failed,
                "changed",
                (text.clone()).unwrap_or_else(|| tr("仓库在确认期间有变化，未执行。").into()),
            ),
            Err(Fail::Other(text)) => (ItemState::Failed, "failed", text.clone()),
        };
        it.state = state;
        it.outcome = Some(outcome.into());
        it.message = (!message.is_empty()).then_some(message);
        it.progress = None;
        it.in_progress = extra.in_progress;
        it.rebase = extra.rebase;
        it.kept_autostash = extra.kept_autostash;
        if let Ok(data) = result {
            it.data = match (data, extra.head) {
                (Some(Value::Object(mut map)), Some(head)) => {
                    map.insert("head".into(), Value::String(head));
                    Some(Value::Object(map))
                }
                (None, Some(head)) => Some(serde_json::json!({ "head": head })),
                (data, _) => data,
            };
        }
    });
}

/// 写什么 → 怎么做；`payload` 是随请求带的字节。
pub fn job(write: Write, payload: Vec<u8>) -> Job {
    match write {
        Write::Stage(ask) => Job::plain(move |run| index::stage(run, ask)),
        Write::Unstage(ask) => Job::plain(move |run| index::unstage(run, ask)),
        Write::Discard(ask) => Job::plain(move |run| index::discard(run, ask)),
        Write::Apply(ask) => Job::plain(move |run| index::apply(run, ask)),
        Write::UndoOverwrite(ask) => Job::plain(move |run| snap::undo(run, ask.record)),
        Write::Commit(ask) => Job::history(false, move |run| index::commit(run, ask)),
        Write::BranchCreate(ask) => Job::plain(move |run| refs::branch_create(run, ask)),
        Write::Checkout(ask) => Job::plain(move |run| refs::checkout(run, ask)),
        Write::BranchRename(ask) => Job::plain(move |run| refs::branch_rename(run, ask)),
        Write::BranchDelete(ask) => Job::plain(move |run| refs::branch_delete(run, ask)),
        Write::Upstream(ask) => Job::plain(move |run| refs::upstream(run, ask)),
        Write::TagCreate(ask) => Job::plain(move |run| refs::tag_create(run, ask)),
        Write::TagDelete(ask) => Job::plain(move |run| refs::tag_delete(run, ask)),
        Write::StashPush(ask) => Job::plain(move |run| refs::stash_push(run, ask)),
        Write::StashApply(ask) => Job::plain(move |run| refs::stash_one(run, "apply", ask)),
        Write::StashPop(ask) => Job::plain(move |run| refs::stash_one(run, "pop", ask)),
        Write::StashDrop(ask) => Job::plain(move |run| refs::stash_one(run, "drop", ask)),
        Write::StashRename(ask) => Job::plain(move |run| refs::stash_rename(run, ask)),
        Write::StashBranch(ask) => Job::plain(move |run| refs::stash_branch(run, ask)),
        Write::WorktreeCreate(ask) => Job::plain(move |run| refs::worktree_create(run, ask)),
        Write::WorktreeDelete(ask) => Job::plain(move |run| refs::worktree_delete(run, ask)),
        Write::WorktreePrune(_) => Job::plain(refs::worktree_prune),
        Write::WorktreeLock(ask) => Job::plain(move |run| refs::worktree_lock(run, ask)),
        Write::RemoteCreate(ask) => Job::plain(move |run| refs::remote_create(run, ask)),
        Write::RemoteUpdate(ask) => Job::plain(move |run| refs::remote_update(run, ask)),
        Write::RemoteDelete(ask) => Job::plain(move |run| refs::remote_delete(run, ask)),
        Write::IdentSet(ask) => Job::plain(move |run| refs::ident_set(run, ask)),
        Write::IgnoreAdd(ask) => Job::plain(move |run| refs::ignore_add(run, ask)),
        Write::SubmoduleUpdate(ask) => Job::plain(move |run| refs::submodule_update(run, ask)),
        Write::Merge(ask) => Job::history(false, move |run| history::merge(run, ask)),
        Write::Rebase(ask) => Job::history(true, move |run| history::rebase(run, ask)),
        Write::Curate(ask) => Job::history(true, move |run| history::curate(run, ask)),
        Write::Fixup(ask) => Job::history(true, move |run| history::fixup(run, ask)),
        Write::CherryPick(ask) => {
            Job::history(false, move |run| history::picks(run, "cherry-pick", ask))
        }
        Write::Revert(ask) => Job::history(false, move |run| history::picks(run, "revert", ask)),
        Write::Reset(ask) => Job::history(false, move |run| history::reset(run, ask)),
        Write::Continue(ask) => Job::history(true, move |run| history::resume(run, ask)),
        Write::Skip(ask) => Job::history(true, move |run| history::skip_abort(run, ask, "--skip")),
        Write::Abort(ask) => {
            Job::history(true, move |run| history::skip_abort(run, ask, "--abort"))
        }
        Write::ConflictTake(ask) => Job::plain(move |run| content::take(run, ask)),
        Write::ConflictReopen(ask) => Job::plain(move |run| content::reopen(run, ask)),
        Write::ConflictSave(ask) => Job::plain(move |run| content::save(run, ask, payload)),
        Write::PatchApply(ask) => match ask.commits {
            true => Job::history(false, move |run| content::am(run, ask, payload)),
            false => Job::plain(move |run| content::apply(run, ask, payload)),
        },
        Write::FileRestore(ask) => Job::plain(move |run| content::restore(run, ask)),
        Write::Fetch(ask) => {
            let background = ask.background;
            Job {
                background,
                ..Job::plain(move |run| net::fetch(run, ask))
            }
        }
        Write::Pull(ask) => Job {
            autostash: ask.autostash,
            rebase: true,
            history: true,
            background: false,
            work: Box::new(move |run| net::pull(run, ask)),
        },
        Write::FastForward(ask) => Job::plain(move |run| net::fast_forward(run, ask)),
        Write::Push(ask) => Job::plain(move |run| net::push(run, ask)),
        Write::Custom(ask) => Job::plain(move |run| custom::run(run, ask)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::LockExt as _;

    /// 几个工作树共用一个 git 目录：写锁是同一把；别的仓库是另一把。
    #[test]
    fn 同一个git目录同一把锁() {
        let dir = crate::files::tests::TempDir::new();
        let git = |dir: &Path, args: &[&str]| {
            fr_core::git::run(dir, args).unwrap();
        };
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "1").unwrap();
        git(&repo, &["add", "-A"]);
        let who = ["-c", "user.name=t", "-c", "user.email=t@e"];
        git(&repo, &[&who[..], &["commit", "-q", "-m", "1"]].concat());
        let tree = dir.0.join("tree");
        let tree_arg = tree.to_string_lossy().to_string();
        git(&repo, &["worktree", "add", "-q", "-b", "side", &tree_arg]);
        let other = dir.0.join("other");
        std::fs::create_dir_all(&other).unwrap();
        git(&other, &["init", "-q"]);

        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let common = |root: &Path| {
            let run = Run {
                op: &op,
                item: 0,
                root: root.to_path_buf(),
                env: &[],
            };
            common_dir(&run).unwrap()
        };
        let locks = Locks::default();
        let (a, b) = (locks.of(&common(&repo)), locks.of(&common(&tree)));
        assert!(Arc::ptr_eq(&a, &b));
        let c = locks.of(&common(&other));
        assert!(!Arc::ptr_eq(&a, &c));
    }

    /// 后台的获取拿着锁时来了写：叫它停下；有写在等时，后台的拿到锁也不登记（不做）。
    #[test]
    fn 后台获取给写让路() {
        let ops = crate::operation::Operations::default();
        let locks = Locks::default();
        let lock = locks.of("x");
        let waiting = || locks.0.locked().get("x").map_or(0, |slot| slot.waiting);
        let background = ops.start("test", &["x".into()]);
        let held = lock.try_lock().unwrap();
        assert!(locks.set_background("x", Some(&background)));
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| drop(locks.take("x", &lock)));
            while !background.cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            locks.set_background("x", None);
            drop(held);
            writer.join().unwrap();
        });
        assert_eq!(waiting(), 0);

        let held = lock.locked();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| drop(locks.take("x", &lock)));
            while waiting() == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let late = ops.start("test", &["y".into()]);
            assert!(!locks.set_background("x", Some(&late)));
            drop(held);
            writer.join().unwrap();
        });
    }

    /// 输出很多的一步：攒着的只留最后一段，不随输出一直涨。
    #[test]
    fn 正在跑的输出不攒全() {
        let mut buf = Vec::new();
        for _ in 0..100 {
            append_tail(&mut buf, &[b'x'; 10 * 1024]);
            assert!(buf.len() <= 2 * KEEP);
        }
        append_tail(&mut buf, b"end");
        assert!(buf.ends_with(b"end") && buf.len() >= KEEP);
    }

    /// 确认时的指纹：只改了换行写法、名字带换行的未跟踪文件改了内容，都要看得出来。
    #[test]
    fn 指纹看得出原样字节的变化() {
        let dir = crate::files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            fr_core::git::run(&repo, args).unwrap();
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "core.autocrlf", "true"]);
        std::fs::write(repo.join("a.txt"), "x\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "1"]);
        std::fs::write(repo.join("a.txt"), "y\n").unwrap();
        let tracked = vec!["a.txt".to_string()];
        let first = fingerprint(&repo, &tracked, &[], &[]).unwrap();
        assert_eq!(fingerprint(&repo, &tracked, &[], &[]).unwrap(), first);
        std::fs::write(repo.join("a.txt"), "y\r\n").unwrap();
        assert_ne!(fingerprint(&repo, &tracked, &[], &[]).unwrap(), first);
        #[cfg(unix)]
        {
            std::fs::write(repo.join("odd\nname"), "1").unwrap();
            let untracked = vec!["odd\nname".to_string()];
            let first = fingerprint(&repo, &[], &untracked, &[]).unwrap();
            std::fs::write(repo.join("odd\nname"), "2").unwrap();
            assert_ne!(fingerprint(&repo, &[], &untracked, &[]).unwrap(), first);
        }
    }

    #[test]
    fn 输出只留最后一段_从字的边界起() {
        let text = "一".repeat(KEEP);
        let kept = tail(text.as_bytes());
        assert!(kept.len() <= KEEP);
        assert!(kept.chars().all(|c| c == '一'));
        assert_eq!(tail(b"abc"), "abc");
    }

    #[test]
    fn 路径多的从标准输入给() {
        let few: Vec<String> = vec!["a b".into(), "c".into()];
        let step = with_paths(&["add", "-A"], &few).unwrap();
        assert_eq!(step.args, ["add", "-A", "--", "a b", "c"]);
        assert!(step.stdin.is_none());
        assert_eq!(step.command(), "git add -A -- a b c");
        let many: Vec<String> = (0..9).map(|n| n.to_string()).collect();
        let step = with_paths(&["reset", "-q"], &many).unwrap();
        assert_eq!(
            step.args[2..],
            ["--pathspec-from-file=-", "--pathspec-file-nul"]
        );
        assert_eq!(
            step.stdin.as_deref(),
            Some(&b"0\x001\x002\x003\x004\x005\x006\x007\x008\x00"[..])
        );
        assert!(step.command().starts_with("git reset -q -- 0 1 2"));
        // update-index 不认 --pathspec-from-file：用 -z --stdin
        let step = with_paths(&["update-index", "--add", "--remove"], &many).unwrap();
        assert_eq!(step.args[3..], ["-z", "--stdin"]);
        assert!(step.stdin.is_some());
        assert!(matches!(with_paths(&["add"], &[]), Err(Fail::Other(_))));
        let lossy = vec![format!("a{}", char::REPLACEMENT_CHARACTER)];
        assert!(matches!(with_paths(&["add"], &lossy), Err(Fail::Other(_))));
    }

    /// clean 两样都不认：路径写在命令行上，多了分几次，一次不超过 [`PATHS_BYTES`]。
    #[test]
    fn clean_路径多的分几次() {
        let few: Vec<String> = vec!["a".into(), "d/".into()];
        let steps = clean_steps(&["-f", "-d"], &few).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].args, ["clean", "-f", "-d", "--", "a", "d/"]);
        assert!(steps[0].stdin.is_none());
        let long: Vec<String> = (0..300).map(|n| format!("{n:0>60}")).collect();
        let steps = clean_steps(&["-f"], &long).unwrap();
        assert!(steps.len() > 1);
        let mut all = Vec::new();
        for step in &steps {
            let paths = &step.args[3..];
            assert!(paths.iter().map(|p| p.len() + 1).sum::<usize>() <= PATHS_BYTES);
            all.extend(paths.iter().cloned());
        }
        assert_eq!(all, long);
        assert!(matches!(clean_steps(&["-f"], &[]), Err(Fail::Other(_))));
    }
}
