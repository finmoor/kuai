//! 仓库（主题 `repo`、`repo.status`）：替前端读 git、解析，推结构化的数据（[`fr_core::repo`]）。
//!
//! 有人订阅的仓库各一份 [`Model`]：监听到变化，合成一次重读（几个前端都订阅也只跑一遍），交给
//! [`Events`] 比出改动推出去。没人订阅了就停掉监听、丢掉（[`Repos::tidy`]）。

use crate::sync::LockExt as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::UNIX_EPOCH;

use anyhow::{Context as _, Result, bail};
use fr_core::events::Topic;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::repo::{self as r, Counts, Head, StatusItem};
use fr_core::{exec, rebase, refs, state, status, worktree};
use serde_json::{Value, json};

use crate::events::{Events, Item, Now};

mod forge;
mod history;
mod message;
mod prep;
mod read;
mod remote;
mod versions;
mod write;

pub use forge::{
    commit_at, draft_request, known_branch, known_commit, preview_request, remote_at, request_base,
    webs_at,
};
pub use message::{clean as clean_message, draft as draft_message};
pub use versions::{Version, save as save_version, versions};

/// 主题 `repo` 里这个仓库的那一路：详情是仓库根，只要头部的前面加 `?`（路径不会以它开头）。
fn line(root: &str, summary: bool) -> String {
    match summary {
        true => format!("?{root}"),
        false => root.to_string(),
    }
}

/// 跑一条 git、读完标准输出。退出码不是 0 的以 git 说的话失败。
fn git(root: &Path, args: Vec<String>, stdin: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let (running, _killer) = exec::spawn_env(root, &args, stdin, None, &[])?;
    let (out, finished) = running.collect()?;
    match finished.code {
        Some(0) => Ok(out),
        _ => bail!("{}", finished.stderr),
    }
}

/// 成功的输出；失败、起不来的是空的。
fn git_ok(root: &Path, args: Vec<String>, stdin: Option<Vec<u8>>) -> Vec<u8> {
    git(root, args, stdin).unwrap_or_default()
}

/// 看网页、推送时用哪个远程：上游所在的，没有上游是 origin 或第一个；没有远程是 None。
fn remote_of(read: impl Fn(&[&str]) -> String) -> Option<String> {
    let remotes = read(&["remote"]);
    let remotes: Vec<&str> = remotes.lines().filter(|name| !name.is_empty()).collect();
    let upstream = read(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
    (remotes.iter())
        .filter(|name| {
            upstream
                .strip_prefix(**name)
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|name| name.len())
        .or_else(|| remotes.iter().find(|name| **name == "origin"))
        .or_else(|| remotes.first())
        .map(|name| name.to_string())
}

/// 目录 `dir` 所在仓库的网页首页；不是仓库、没有网页的是空的。
pub fn web_at(dir: &str) -> String {
    if dir.is_empty() {
        return String::new();
    }
    remote_at(dir, "")
        .and_then(|(_, url)| fr_core::hosting::web(&url))
        .map_or(String::new(), |web| web.base)
}

/// 预设命令里的仓库变量照目录 `dir` 所在的仓库换成什么（同 Git 页：当前分支、HEAD、仓库的名字、
/// 上游所在的远程，没有上游是 origin 或第一个远程）。`$file` 没有，是空的；不是仓库的都是空的。
pub fn vars_at(dir: &str, store: &fr_core::store::Store) -> fr_core::preset::Vars {
    let root = Path::new(dir);
    let read = |args: &[&str]| -> String {
        let args = args.iter().map(|arg| arg.to_string()).collect();
        String::from_utf8_lossy(&git_ok(root, args, None))
            .trim()
            .to_string()
    };
    let top = read(&["rev-parse", "--show-toplevel"]);
    if top.is_empty() {
        return fr_core::preset::Vars::default();
    }
    let remote = remote_of(read).unwrap_or_else(|| "origin".to_string());
    let windows = cfg!(windows);
    let repo = (store
        .name_of(dir, windows)
        .or_else(|| store.name_of(&top, windows)))
    .map(str::to_string)
    .unwrap_or_else(|| {
        let path = Path::new(dir);
        let name = path.file_name().unwrap_or(path.as_os_str());
        name.to_string_lossy().into_owned()
    });
    fr_core::preset::Vars {
        sha: read(&["rev-parse", "-q", "--verify", "HEAD"]),
        branch: read(&["symbolic-ref", "--short", "-q", "HEAD"]),
        file: String::new(),
        repo,
        remote,
    }
}

/// 同 [`git`]，打开仓库这类入口用：起不来（没有 git）时再找一次（[`crate::conn::refind_git`]），找到了
/// 重跑。主机上装好 git 以后点「重试」就行。
fn git_refind(root: &Path, args: Vec<String>) -> Result<Vec<u8>> {
    match git(root, args.clone(), None) {
        Err(err) if fr_core::git::is_missing(&err) && crate::conn::refind_git().is_some() => {
            git(root, args, None)
        }
        result => result,
    }
}

/// 读不了状态：不是仓库了、git 出错。
fn status_failed(err: anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "{}",
        fr_core::tf!("读取仓库状态失败：{err}", err = format!("{err:#}"))
    )
}

/// 仓库根和 `FETCH_HEAD` 在哪。`path` 可以是仓库里的目录。
fn locate(path: &str) -> Result<(String, PathBuf)> {
    let dir = Path::new(path);
    let args = ["rev-parse", "--show-toplevel", "--git-path", "FETCH_HEAD"].map(String::from);
    let out = match git_refind(dir, args.to_vec()) {
        Ok(out) => out,
        // 没有 git 不是「不是仓库」：照实说
        Err(err) if fr_core::git::is_missing(&err) => return Err(err),
        Err(_) => Vec::new(),
    };
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    match (lines.next(), lines.next()) {
        (Some(root), Some(fetch_head)) if !root.trim().is_empty() => {
            let fetch_head = Path::new(fetch_head.trim());
            let fetch_head = match fetch_head.is_absolute() {
                true => fetch_head.to_path_buf(),
                false => dir.join(fetch_head),
            };
            Ok((root.trim().to_string(), fetch_head))
        }
        _ => bail!(ApiError::new(
            ErrorCode::NotFound,
            fr_core::tf!("{dir} 不是 Git 仓库", dir = path)
        )),
    }
}

/// `repo.locate`：`path` 所在仓库的根；不在仓库里是 None。目录不在、进不去，仓库打不开（不归自己、
/// `safe.directory` 没放行）的照 git 的原话报错，没有 git 的报没有：当成不是仓库的话前端会问要不要
/// 初始化，`git init` 会把不在的目录建出来。
fn locate_root(path: &str) -> Result<r::Located> {
    let dir = Path::new(path);
    if !dir.is_dir() {
        bail!(ApiError::new(
            ErrorCode::NotFound,
            fr_core::tf!("目录不存在：{dir}", dir = path)
        ));
    }
    let args = ["rev-parse", "--show-toplevel"].map(String::from).to_vec();
    let err = match git_refind(dir, args) {
        Ok(out) => {
            let root = String::from_utf8_lossy(&out).trim().to_string();
            let worktree = fr_core::files::linked_worktree(Path::new(&root));
            return Ok(r::Located {
                root: (!root.is_empty()).then_some(root),
                worktree,
            });
        }
        Err(err) => err,
    };
    if fr_core::git::is_missing(&err) {
        return Err(err);
    }
    // 是仓库只是打不开的，放行所有目录再问一次就认得出
    let probe = ["-c", "safe.directory=*", "rev-parse", "--git-dir"].map(String::from);
    match git(dir, probe.to_vec(), None) {
        Ok(_) => Err(err),
        Err(_) => Ok(r::Located::default()),
    }
}

/// 改的时间（Unix 秒）。
fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// 读到的一个仓库：头部和全部对象（种类、编号、内容）。
struct Snapshot {
    head: Head,
    stashes: Vec<refs::Stash>,
    items: Vec<(&'static str, String, Value)>,
}

/// 停在一半的操作：`out` 是 [`state::args`] 的输出。
fn in_progress(dir: &Path, out: &[u8]) -> Option<state::InProgress> {
    state::parse(out, || {
        rebase::under_way(dir, &git_ok(dir, rebase::paths_args(), None))
    })
}

/// 读一遍：几条 git 一起跑。读不了状态（不是仓库了）算失败，别的读不了按空的算。
fn read(root: &str, fetch_head: &Path) -> Result<Snapshot> {
    let dir = Path::new(root);
    let nul = worktree::has_nul(fr_core::git::local_version());
    let (st, rf, sh, op, sm, names, urls, trees, last) = std::thread::scope(|s| {
        let st = s.spawn(|| git(dir, status::args(), None));
        let rf = s.spawn(|| git_ok(dir, refs::args(), None));
        let sh = s.spawn(|| git_ok(dir, refs::stash_args(), None));
        let op = s.spawn(|| git_ok(dir, state::args(), Some(state::stdin())));
        let sm = s.spawn(|| git_ok(dir, r::submodule_args(), None));
        let names = s.spawn(|| git_ok(dir, r::remote_args(), None));
        let urls = s.spawn(|| git_ok(dir, r::remote_urls_args(), None));
        let trees = s.spawn(|| git_ok(dir, worktree::list_args(nul), None));
        let last = s.spawn(|| git_ok(dir, r::last_args(), None));
        let join = |h: std::thread::ScopedJoinHandle<'_, Vec<u8>>| h.join().unwrap_or_default();
        (
            st.join().unwrap_or_else(|_| bail!("git status")),
            join(rf),
            join(sh),
            join(op),
            join(sm),
            join(names),
            join(urls),
            join(trees),
            join(last),
        )
    });
    let st = st.map_err(status_failed)?;
    let parsed = status::parse(&st);
    let found = refs::parse(&rf, &sh);
    let counts = Counts::of(&parsed.entries);
    let op = in_progress(dir, &op);
    // 分离的 HEAD 上、在变基时读变基停在哪（按清单停下时没有 REBASE_HEAD）
    let detached = parsed.branch.is_none() && parsed.head.is_some();
    let rebase = match detached || op == Some(state::InProgress::Rebase) {
        true => {
            let paths = git_ok(dir, rebase::paths_args(), None);
            rebase::read_state(dir, &paths, parsed.head.as_deref().unwrap_or_default())
        }
        false => None,
    };
    let head = Head {
        history: r::history_key(&rf, parsed.head.as_deref().unwrap_or_default()),
        branch: parsed.branch,
        head: parsed.head,
        upstream: parsed.upstream,
        ahead: parsed.ahead,
        behind: parsed.behind,
        op,
        rebase,
        counts,
        changes: parsed.entries.len() as u32,
        files_truncated: parsed.entries.len() > r::MAX_FILES,
        last: r::parse_last(&last),
        fetched: modified(fetch_head),
    };
    let mut items: Vec<(&'static str, String, Value)> = Vec::new();
    items.push(("head", String::new(), value(&head)));
    for entry in parsed.entries.iter().take(r::MAX_FILES) {
        items.push(("file", entry.path.clone(), value(entry)));
    }
    for branch in &found.branches {
        items.push(("branch", branch.name.clone(), value(branch)));
    }
    for branch in &found.remotes {
        items.push(("remote_branch", branch.name.clone(), value(branch)));
    }
    for tag in &found.tags {
        items.push(("tag", tag.name.clone(), value(tag)));
    }
    for stash in &found.stashes {
        items.push(("stash", stash.selector.clone(), value(stash)));
    }
    for tree in worktree::parse(&trees, nul) {
        items.push(("worktree", tree.path.clone(), value(&tree)));
    }
    for path in r::parse_submodules(&sm) {
        items.push(("submodule", path, json!({})));
    }
    let heads = refs::remote_heads(&rf);
    for (name, mut remote) in r::parse_remotes(&names, &urls) {
        remote.head = (heads.iter())
            .find(|(of, _)| *of == name)
            .map(|(_, branch)| branch.clone());
        items.push(("remote", name, value(&remote)));
    }
    Ok(Snapshot {
        head,
        stashes: found.stashes,
        items,
    })
}

/// 序列化成 JSON 值（读到的东西都能序列化，失败按空的算）。
fn value(data: &impl serde::Serialize) -> Value {
    serde_json::to_value(data).unwrap_or_default()
}

/// 一个有人订阅的仓库。
pub struct Model {
    root: String,
    fetch_head: PathBuf,
    watcher: Mutex<Option<fr_core::watch::Watcher>>,
    /// 同一时间只有一次在读
    reading: Mutex<()>,
    /// （后台在读，读完再读一次）：监听到的变化合成一次
    pending: Mutex<(bool, bool)>,
    last: Mutex<Option<Arc<Snapshot>>>,
}

impl Model {
    /// 主题 `repo` 里的那一路（[`Events::join_at`] 的对象）。
    pub fn line(&self, summary: bool) -> String {
        line(&self.root, summary)
    }

    /// 客户端 `conn` 的请求 `id` 订阅这个仓库：取现在的、登记，和读完推出去（[`Self::refresh`]）
    /// 不交错。锁外取的话，取完以后推出去的新的会被登记时当成改动的这一份盖回旧的。
    pub fn join(
        &self,
        events: &Events,
        conn: u64,
        id: u64,
        out: &crate::out::Outbox,
        summary: bool,
    ) {
        let _reading = self.reading.locked();
        let now = Now::Items(self.items(summary));
        events.join_at(conn, id, out, (Topic::Repo, &self.line(summary)), now, None);
    }

    /// 现在的对象：只要头部的只有 `head`。
    pub fn items(&self, summary: bool) -> Vec<Item> {
        let last = self.last.locked().clone();
        let Some(last) = last else {
            return Vec::new();
        };
        (last.items.iter())
            .filter(|(kind, ..)| !summary || *kind == "head")
            .map(|(kind, id, data)| Item {
                kind,
                id: id.clone(),
                data: data.clone(),
                mark: None,
            })
            .collect()
    }

    /// 读一遍，推出去。读不了的留着上一份。
    fn refresh(&self, events: &Events) -> Result<()> {
        let _reading = self.reading.locked();
        let snapshot = Arc::new(read(&self.root, &self.fetch_head)?);
        *self.last.locked() = Some(snapshot);
        events.publish_at(
            Topic::Repo,
            &self.line(false),
            Now::Items(self.items(false)),
        );
        events.publish_at(Topic::Repo, &self.line(true), Now::Items(self.items(true)));
        Ok(())
    }

    /// 监听到变化：后台读一遍。正在读的话读完再读一次，中间的变化合成一次。
    fn schedule(self: &Arc<Self>, events: &Arc<Events>) {
        {
            let mut pending = self.pending.locked();
            if pending.0 {
                pending.1 = true;
                return;
            }
            *pending = (true, false);
        }
        let (model, events) = (self.clone(), events.clone());
        std::thread::spawn(move || {
            loop {
                if let Err(err) = model.refresh(&events) {
                    crate::daemon::log(&format!("{err:#}"));
                }
                let mut pending = model.pending.locked();
                match std::mem::take(&mut pending.1) {
                    true => continue,
                    false => {
                        pending.0 = false;
                        break;
                    }
                }
            }
        });
    }
}

/// 有人订阅的仓库，按仓库根。
pub struct Repos {
    events: Arc<Events>,
    models: Arc<Mutex<HashMap<String, Arc<Model>>>>,
    /// 问过的路径在哪个仓库（仓库根、`FETCH_HEAD`），每页历史不用都问一遍 git。写不用它（见
    /// [`Repos::locate_now`]）；监听结束（仓库目录没了、换了）时去掉指向那个仓库的
    located: Arc<Mutex<HashMap<String, (String, PathBuf)>>>,
    logs: history::Logs,
    /// 各 git 目录的写锁
    locks: write::Locks,
}

impl Repos {
    pub fn new(events: Arc<Events>) -> Repos {
        Repos {
            events,
            models: Arc::default(),
            located: Arc::default(),
            logs: history::Logs::default(),
            locks: write::Locks::default(),
        }
    }

    /// 写（[`fr_core::write`]）：在后台做，进度、结果记在 `op` 上；做完先重读这个仓库、推给订阅的，
    /// 再记结果（等结果的收到回话时已经推了，不用再要 `repo.refresh`）。`env` 带发起的客户端的标记，
    /// 要密码时问它。
    pub fn write(
        self: &Arc<Self>,
        op: Arc<crate::operation::Op>,
        ask: fr_core::write::WriteAsk,
        env: Vec<(String, String)>,
    ) {
        let repos = self.clone();
        let lang = fr_core::i18n::lang();
        std::thread::spawn(move || {
            let _lang = fr_core::i18n::scoped(Some(lang));
            let root = match repos.locate_now(&ask.repo) {
                Ok((root, _)) => root,
                Err(err) => {
                    let state = fr_core::operation::ItemState::Failed;
                    return op.finish(0, state, "failed", format!("{err:#}"), None);
                }
            };
            let job = write::job(ask.write, ask.payload);
            let reread = || {
                if let Err(err) = repos.refresh(&root) {
                    crate::daemon::log(&format!("{err:#}"));
                }
            };
            write::run(&repos.locks, &op, &root, &ask.expect, job, &env, &reread);
        });
    }

    /// `path` 所在的仓库：（仓库根，`FETCH_HEAD`）。问过的记着；记着的目录没了重新问。
    fn locate(&self, path: &str) -> Result<(String, PathBuf)> {
        let known = self.located.locked().get(path).cloned();
        if let Some((root, fetch_head)) = known
            && Path::new(&root).is_dir()
        {
            return Ok((root, fetch_head));
        }
        self.locate_now(path)
    }

    /// 同 [`Self::locate`]，不用记着的：写、写前核对用。路径被挪走、链接改了指向、里面的目录自己成了
    /// 仓库时，原来的仓库根还在，记着的照样「对」，写会落到原来的仓库上。
    fn locate_now(&self, path: &str) -> Result<(String, PathBuf)> {
        let found = locate(path)?;
        let mut located = self.located.locked();
        if located.len() > 1000 {
            located.clear();
        }
        located.insert(path.to_string(), found.clone());
        Ok(found)
    }

    /// 订阅着的那份读到的（没订阅、还没读到的没有）。
    fn cached(&self, root: &str) -> Option<Arc<Snapshot>> {
        let model = self.models.locked().get(root).cloned()?;
        model.last.locked().clone()
    }

    /// 算历史版本要的：订阅着的用现成的，不然现读。
    fn basis(&self, root: &str, stashes: bool) -> Result<history::Basis> {
        match self.cached(root) {
            Some(last) => Ok(history::Basis {
                history: last.head.history.clone(),
                head: last.head.head.clone(),
                stashes: last.stashes.clone(),
            }),
            None => history::read_basis(root, stashes),
        }
    }

    /// `repo.log`：一页提交历史。会跑 git、等 git，别在读请求的线程里调；`stop` 是取消。
    pub fn log(
        &self,
        path: &str,
        view: &r::LogView,
        cursor: Option<&str>,
        limit: usize,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<r::LogPage> {
        read::check_view(view)?;
        let (root, _) = self.locate(path)?;
        let basis = || self.basis(&root, view.stashes);
        self.logs.page(&root, view, cursor, limit, &basis, stop)
    }

    /// `repo.log.find`：在提交历史里找。
    pub fn find(
        &self,
        ask: &r::FindAsk,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<r::FindResult> {
        read::check_view(&ask.view)?;
        let (root, _) = self.locate(&ask.repo)?;
        let basis = || self.basis(&root, ask.view.stashes);
        self.logs.find(&root, ask, &basis, stop)
    }

    /// `repo.refresh`：订阅着的那份马上重读、推出去（正在读的读完再读一遍）；没人订阅的不用读。
    pub fn refresh(&self, path: &str) -> Result<()> {
        let (root, _) = self.locate(path)?;
        let model = self.models.locked().get(&root).cloned();
        match model {
            Some(model) => model.refresh(&self.events),
            None => Ok(()),
        }
    }

    /// `repo.pending`：当前分支和上游各多出的提交。
    pub fn pending(&self, path: &str) -> Result<r::Pending> {
        let (root, _) = self.locate(path)?;
        Ok(history::pending(&root))
    }

    /// `repo.fetch`、`repo.pull`：在后台做，进度、结果记在 `op` 上。`env` 带发起的客户端的标记，
    /// 要密码时问它。
    pub fn remote(
        self: &Arc<Self>,
        op: Arc<crate::operation::Op>,
        pull: bool,
        prune: bool,
        env: Vec<(String, String)>,
    ) {
        let repos = self.clone();
        let lang = fr_core::i18n::lang();
        crate::operation::run(op, remote::PARALLEL, move |op, ix| {
            let _lang = fr_core::i18n::scoped(Some(lang));
            let target = op.snapshot().0.items[ix].target.clone();
            let root = match repos.locate_now(&target) {
                Ok((root, _)) => PathBuf::from(root),
                Err(err) => {
                    let state = fr_core::operation::ItemState::Failed;
                    return op.finish(ix, state, "failed", format!("{err:#}"), None);
                }
            };
            repos.locks.with(&root, || match pull {
                true => remote::pull(op, ix, &root, &env),
                false => remote::fetch(op, ix, &root, prune, &env),
            });
            if let Err(err) = repos.refresh(&root.to_string_lossy()) {
                crate::daemon::log(&format!("{err:#}"));
            }
        });
    }

    /// 克隆（[`fr_core::write::CloneAsk`]）：在后台做，同写。
    pub fn clone_repo(
        &self,
        op: Arc<crate::operation::Op>,
        ask: fr_core::write::CloneAsk,
        env: Vec<(String, String)>,
    ) {
        let lang = fr_core::i18n::lang();
        std::thread::spawn(move || {
            let _lang = fr_core::i18n::scoped(Some(lang));
            write::clone(&op, ask, &env);
        });
    }

    /// 仓库的读请求（[`fr_core::protocol::method::REPO_READS`]）：（结果，载荷）。会跑 git、等 git，
    /// 别在读请求的线程里调；`stop` 是取消。
    pub fn handle(
        &self,
        method: &str,
        params: Value,
        payload: Vec<u8>,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<(Value, Vec<u8>)> {
        use fr_core::protocol::method as m;
        fn ask<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
            serde_json::from_value(params).map_err(|err| {
                ApiError::new(
                    ErrorCode::BadRequest,
                    fr_core::tf!("参数无效：{err}", err = err),
                )
                .into()
            })
        }
        let plain = |value: Value| Ok((value, Vec::new()));
        let root = |repo: &str| self.locate(repo).map(|(root, _)| PathBuf::from(root));
        match method {
            m::REPO_STATUS => {
                let ask: r::StatusAsk = ask(params)?;
                plain(json!({ "items": self.status(&ask.repos) }))
            }
            m::REPO_LOG => {
                let ask: r::LogAsk = ask(params)?;
                let limit = ask.limit.unwrap_or(history::PAGE);
                let page = self.log(&ask.repo, &ask.view, ask.cursor.as_deref(), limit, stop)?;
                plain(serde_json::to_value(page)?)
            }
            m::REPO_LOG_FIND => {
                let ask: r::FindAsk = ask(params)?;
                plain(serde_json::to_value(self.find(&ask, stop)?)?)
            }
            m::REPO_PENDING => {
                let ask: r::RepoAsk = ask(params)?;
                plain(serde_json::to_value(self.pending(&ask.repo)?)?)
            }
            m::REPO_DIFF => {
                let ask: r::DiffAsk = ask(params)?;
                let (result, patch) = read::diff(&root(&ask.repo)?, &ask)?;
                Ok((serde_json::to_value(result)?, patch))
            }
            m::REPO_DIFF_FILES => {
                let ask: r::DiffAsk = ask(params)?;
                plain(json!({ "items": read::diff_files(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_COMMIT_GET => {
                let ask: r::CommitAsk = ask(params)?;
                plain(json!({ "items": read::commits(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_BLAME => {
                let ask: r::BlameAsk = ask(params)?;
                let (result, lines) = read::blame(&root(&ask.repo)?, &ask)?;
                Ok((serde_json::to_value(result)?, lines))
            }
            m::REPO_TREE_LIST => {
                let ask: r::TreeAsk = ask(params)?;
                plain(json!({ "items": read::tree(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_BLOB_GET => {
                let ask: r::BlobAsk = ask(params)?;
                let (result, content) = read::blob(&root(&ask.repo)?, &ask, stop)?;
                Ok((serde_json::to_value(result)?, content))
            }
            m::REPO_COMPARE => {
                let ask: r::CompareAsk = ask(params)?;
                plain(serde_json::to_value(read::compare(
                    &root(&ask.repo)?,
                    &ask,
                )?)?)
            }
            m::REPO_REFRESH => {
                let ask: r::RepoAsk = ask(params)?;
                self.refresh(&ask.repo)?;
                plain(json!({}))
            }
            m::REPO_COMMIT_UNREACHABLE => {
                let ask: r::CommitAsk = ask(params)?;
                plain(json!({ "items": read::unreachable(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_LOCATE => {
                let ask: r::LocateAsk = ask(params)?;
                plain(serde_json::to_value(locate_root(&ask.path)?)?)
            }
            m::REPO_FILES => {
                let ask: r::FilesAsk = ask(params)?;
                let items = match root(&ask.repo).and_then(|root| read::files(&root, &ask)) {
                    // 不是仓库的目录（会话里点到的）：照目录列
                    Err(_) if ask.kind == r::FilesKind::All && Path::new(&ask.repo).is_dir() => {
                        fr_core::files::walk_files(&ask.repo)?
                    }
                    items => items?,
                };
                plain(json!({ "items": items }))
            }
            m::REPO_REFLOG => {
                let ask: r::ReflogAsk = ask(params)?;
                plain(json!({ "items": read::reflog(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_DANGLING => {
                let ask: r::RepoAsk = ask(params)?;
                plain(json!({ "items": read::dangling(&root(&ask.repo)?, stop)? }))
            }
            m::REPO_IMPACT => {
                let ask: r::ImpactAsk = ask(params)?;
                plain(serde_json::to_value(read::impact(
                    &root(&ask.repo)?,
                    &ask,
                )?)?)
            }
            m::REPO_IDENT => {
                let ask: r::RepoAsk = ask(params)?;
                plain(serde_json::to_value(read::ident(&root(&ask.repo)?)?)?)
            }
            m::REPO_HOOKS => {
                let ask: r::HooksAsk = ask(params)?;
                plain(json!({ "items": read::hooks(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_OP_MESSAGE => {
                let ask: r::RepoAsk = ask(params)?;
                plain(serde_json::to_value(read::op_message(&root(&ask.repo)?)?)?)
            }
            m::REPO_BRANCH_CONTAINS => {
                let ask: r::ContainsAsk = ask(params)?;
                plain(json!({ "items": read::contains(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_STAGED => {
                let ask: r::RepoAsk = ask(params)?;
                plain(serde_json::to_value(read::staged(&root(&ask.repo)?)?)?)
            }
            m::REPO_FINGERPRINT => {
                let ask: fr_core::write::FingerprintAsk = ask(params)?;
                let (root, _) = self.locate_now(&ask.repo)?;
                let token =
                    write::fingerprint(Path::new(&root), &ask.tracked, &ask.untracked, &[])?;
                plain(json!({ "token": token }))
            }
            m::REPO_REBASE_PLAN => {
                let ask: r::PlanAsk = ask(params)?;
                plain(serde_json::to_value(prep::plan(&root(&ask.repo)?, &ask)?)?)
            }
            m::REPO_FILE_READ => {
                let ask: r::PathAsk = ask(params)?;
                let (result, bytes) = prep::file_read(&root(&ask.repo)?, &ask)?;
                Ok((serde_json::to_value(result)?, bytes))
            }
            m::REPO_FILE_VERSION => {
                let ask: r::VersionAsk = ask(params)?;
                plain(serde_json::to_value(prep::version(
                    &root(&ask.repo)?,
                    &ask,
                )?)?)
            }
            m::REPO_CONFLICT_MERGE => {
                let ask: r::ConflictMergeAsk = ask(params)?;
                Ok((json!({}), prep::conflict_merge(&root(&ask.repo)?, &ask)?))
            }
            m::REPO_CONFLICT_RESOLVED => {
                let ask: r::RepoAsk = ask(params)?;
                plain(json!({ "items": prep::resolved(&root(&ask.repo)?)? }))
            }
            m::REPO_PATCH_CHECK => {
                let ask: r::RepoAsk = ask(params)?;
                let check = prep::patch_check(&root(&ask.repo)?, payload)?;
                plain(serde_json::to_value(check)?)
            }
            m::REPO_PATCH_EXPORT => {
                let ask: r::ExportAsk = ask(params)?;
                Ok((json!({}), read::patch_export(&root(&ask.repo)?, &ask)?))
            }
            m::REPO_MERGE_PREVIEW => {
                let ask: r::PreviewAsk = ask(params)?;
                plain(serde_json::to_value(prep::merge_preview(
                    &root(&ask.repo)?,
                    &ask,
                )?)?)
            }
            m::REPO_REV_PARSE => {
                let ask: r::RevsAsk = ask(params)?;
                plain(json!({ "items": prep::revs(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_CONFIG_GET => {
                let ask: r::ConfigAsk = ask(params)?;
                plain(json!({ "items": read::config(&root(&ask.repo)?, &ask)? }))
            }
            m::REPO_INIT => {
                let ask: r::InitAsk = ask(params)?;
                plain(serde_json::to_value(prep::init(&ask)?)?)
            }
            _ => bail!(ApiError::new(ErrorCode::UnknownMethod, method.to_string())),
        }
    }

    /// 订阅前：找到（没有就建）`path` 所在仓库的那一份，第一次读完才返回。会跑 git，别在读请求的
    /// 线程里调。
    pub fn open(&self, path: &str) -> Result<Arc<Model>> {
        let (root, fetch_head) = self.locate(path)?;
        let (model, fresh) = {
            let mut models = self.models.locked();
            match models.get(&root) {
                Some(model) => (model.clone(), false),
                None => {
                    let model = Arc::new(Model {
                        root: root.clone(),
                        fetch_head,
                        watcher: Mutex::default(),
                        reading: Mutex::default(),
                        pending: Mutex::default(),
                        last: Mutex::default(),
                    });
                    models.insert(root.clone(), model.clone());
                    (model, true)
                }
            }
        };
        if fresh {
            self.watch(&model)?;
        }
        // 新建的读第一遍；别的订阅正在读第一遍的，`refresh` 等它读完再读。先看完再读：`refresh`
        // 也要拿 `last` 的锁
        let empty = model.last.locked().is_none();
        if empty && let Err(err) = model.refresh(&self.events) {
            let still = model.last.locked().is_none();
            if still {
                self.drop_model(&model.root);
                return Err(err);
            }
        }
        Ok(model)
    }

    /// 开始监听。仓库目录没了、换了：订阅的各回一个错误结束（客户端过一会儿再订阅），丢掉这份。
    fn watch(&self, model: &Arc<Model>) -> Result<()> {
        let weak: Weak<Model> = Arc::downgrade(model);
        let events = self.events.clone();
        let (models, ended) = (self.models.clone(), self.events.clone());
        let located = self.located.clone();
        let root = model.root.clone();
        let watcher = fr_core::watch::watch(
            Path::new(&model.root),
            move || {
                if let Some(model) = weak.upgrade() {
                    model.schedule(&events);
                }
            },
            move |reason| {
                models.locked().remove(&root);
                located.locked().retain(|_, (known, _)| *known != root);
                let error = ApiError::new(ErrorCode::Failed, reason);
                for summary in [false, true] {
                    ended.close_at(Topic::Repo, &line(&root, summary), &error);
                }
            },
        )
        .with_context(|| tr("无法监听文件变化"));
        match watcher {
            Ok(watcher) => {
                *model.watcher.locked() = Some(watcher);
                Ok(())
            }
            Err(err) => {
                self.drop_model(&model.root);
                Err(err)
            }
        }
    }

    fn drop_model(&self, root: &str) {
        self.models.locked().remove(root);
        for summary in [false, true] {
            self.events.forget(Topic::Repo, &line(root, summary));
        }
    }

    /// 在 `root` 所在仓库的写锁里做 `work`（和 Git 页的写排队，见 `write::Locks::with`）。
    pub fn with_write_lock<T>(&self, root: &Path, work: impl FnOnce() -> T) -> T {
        self.locks.with(root, work)
    }

    /// 没人订阅的停掉监听、丢掉；久没人取的提交历史也丢掉。退订、客户端断开后调用。
    pub fn tidy(&self) {
        self.logs.prune();
        // 看和拿掉在同一把锁里，别人手上还拿着的（刚打开、还没登记订阅）不收：收了的话它登记上了
        // 也没人监听，一直停在第一份
        let idle: Vec<String> = {
            let mut models = self.models.locked();
            let idle: Vec<String> = (models.values())
                .filter(|model| {
                    Arc::strong_count(*model) == 1
                        && !(self.events).wanted_at(Topic::Repo, &model.line(false))
                        && !(self.events).wanted_at(Topic::Repo, &model.line(true))
                })
                .map(|model| model.root.clone())
                .collect();
            for root in &idle {
                models.remove(root);
            }
            idle
        };
        for root in idle {
            for summary in [false, true] {
                self.events.forget(Topic::Repo, &line(&root, summary));
            }
        }
    }

    /// `repo.status`：几个仓库的头部。订阅着的用现成的，别的现读（几个一起读）。
    pub fn status(&self, paths: &[String]) -> Vec<StatusItem> {
        let one = |path: &String| {
            // 列的是登记的仓库（根目录）：它自己的 `.git` 没了的不是仓库了，不往上找到外面那个仓库
            let gone = !Path::new(path).join(".git").exists();
            let found = match self.locate(path) {
                Ok(_) if gone => Err(anyhow::anyhow!(ApiError::new(
                    ErrorCode::NotFound,
                    fr_core::tf!("{dir} 不是 Git 仓库", dir = path.as_str())
                ))),
                Ok((root, fetch_head)) => match self.cached(&root) {
                    Some(snapshot) => Ok(snapshot.head.clone()),
                    None => read_head(&root, &fetch_head),
                },
                Err(err) => Err(err),
            };
            match found {
                Ok(head) => StatusItem {
                    repo: path.clone(),
                    head: Some(head),
                    error: None,
                },
                Err(err) => StatusItem {
                    repo: path.clone(),
                    head: None,
                    error: Some(format!("{err:#}")),
                },
            }
        };
        let mut items = Vec::with_capacity(paths.len());
        for chunk in paths.chunks(8) {
            let done: Vec<StatusItem> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|path| s.spawn(move || one(path)))
                    .collect();
                (handles.into_iter())
                    .zip(chunk)
                    .map(|(handle, path)| {
                        handle.join().unwrap_or_else(|_| StatusItem {
                            repo: path.clone(),
                            head: None,
                            error: Some(tr("读取失败").to_string()),
                        })
                    })
                    .collect()
            });
            items.extend(done);
        }
        items
    }
}

/// 只读头部（`repo.status` 没订阅着的）：状态、停在一半的操作、最近的提交。
fn read_head(root: &str, fetch_head: &Path) -> Result<Head> {
    let dir = Path::new(root);
    let (st, op, last) = std::thread::scope(|s| {
        let st = s.spawn(|| git(dir, status::args(), None));
        let op = s.spawn(|| git_ok(dir, state::args(), Some(state::stdin())));
        let last = s.spawn(|| git_ok(dir, r::last_args(), None));
        (
            st.join().unwrap_or_else(|_| bail!("git status")),
            op.join().unwrap_or_default(),
            last.join().unwrap_or_default(),
        )
    });
    let st = st.map_err(status_failed)?;
    let parsed = status::parse(&st);
    Ok(Head {
        counts: Counts::of(&parsed.entries),
        changes: parsed.entries.len() as u32,
        branch: parsed.branch,
        head: parsed.head,
        upstream: parsed.upstream,
        ahead: parsed.ahead,
        behind: parsed.behind,
        op: in_progress(dir, &op),
        last: r::parse_last(&last),
        fetched: modified(fetch_head),
        ..Head::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 记着的仓库根还在，路径却已经归了别的仓库（里面的目录自己成了仓库）：写用的重新问，问到的记下来。
    #[test]
    fn 写前重新找仓库() {
        let dir = crate::files::tests::TempDir::new();
        let outer = dir.0.join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        fr_core::git::run(&outer, &["init", "-q"]).unwrap();
        let repos = Repos::new(Arc::new(Events::default()));
        let path = inner.to_string_lossy().to_string();
        let same =
            |a: &str, b: &Path| Path::new(a).canonicalize().unwrap() == b.canonicalize().unwrap();
        assert!(same(&repos.locate(&path).unwrap().0, &outer));
        fr_core::git::run(&inner, &["init", "-q"]).unwrap();
        // 读用记着的（原来的仓库根还在）
        assert!(same(&repos.locate(&path).unwrap().0, &outer));
        // 写重新问
        assert!(same(&repos.locate_now(&path).unwrap().0, &inner));
        assert!(same(&repos.locate(&path).unwrap().0, &inner));
    }

    /// 写做完时订阅的那份已经是写完的样子：等结果的收到回话不用再要 `repo.refresh`。
    #[test]
    fn 写做完时订阅的已经重读过() {
        let dir = crate::files::tests::TempDir::new();
        let root = dir.0.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        fr_core::git::run(&root, &["init", "-q"]).unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        let path = root.to_string_lossy().to_string();
        let repos = Arc::new(Repos::new(Arc::new(Events::default())));
        let model = repos.open(&path).unwrap();
        let staged = |model: &Model| {
            let last = model.last.locked().clone().unwrap();
            let file = (last.items.iter()).find(|(kind, key, _)| *kind == "file" && key == "a.txt");
            file.is_some_and(|(_, _, value)| value.get("staged").is_some())
        };
        assert!(!staged(&model));
        let ops = crate::operation::Operations::default();
        let op = ops.start("repo.index.stage", std::slice::from_ref(&path));
        let ask = fr_core::write::WriteAsk {
            repo: path.clone(),
            expect: Default::default(),
            write: fr_core::write::Write::Stage(Default::default()),
            payload: Vec::new(),
        };
        repos.write(op.clone(), ask, Vec::new());
        op.wait_done(std::time::Duration::from_secs(30));
        assert!(op.snapshot().0.done);
        assert!(staged(&model));
    }
}
