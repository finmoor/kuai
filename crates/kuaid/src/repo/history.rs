//! 提交历史（`repo.log`、`repo.log.find`、`repo.pending`）：读 `git log`、边读边分道，按页给。
//!
//! 每个（仓库、视图、历史版本）一份 [`Snap`]：`git log` 只跑一遍，在自己的线程里读，读出的提交马上
//! 分道（[`Builder`]：泳道等的是提交的编号，不用先读完）。比要到的多读 [`AHEAD`] 行就停下：git 写
//! 不进管道自己会等，要得更多再接着读。最多留 [`KEEP`] 份，挤出去的结束它的 git。
//!
//! 页的游标是 `<快照>:<行>`。快照还在就接着给；不在了（挤出去了、常驻进程重启过）照视图和现在的
//! 历史重算，对得上就从头读到那一行，对不上回 `conflict`，前端从头取。

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use fr_core::exec::{self, Killer};
use fr_core::graph::{Builder, Segment};
use fr_core::i18n::tr;
use fr_core::log::{self as gitlog, Scope};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::refs;
use fr_core::repo::{self as r, GraphRow, LogPage, LogRow, LogView, Pending};

/// 比要到的多读这么多行再停。
const AHEAD: usize = 2000;
/// 最多留这么多份快照。
const KEEP: usize = 6;
/// 这么久没人取的快照丢掉：读到一半停着的 git 别一直挂着。
const IDLE: Duration = Duration::from_secs(300);
/// 一页默认多少行、最多多少行。
pub const PAGE: usize = 500;
pub const MAX_PAGE: usize = 5000;
/// 待推送、待拉取最多列这么多个。
const MAX_PENDING: usize = 20_000;

/// 贮藏：画在它的 HEAD 上面的一行。
#[derive(Clone)]
struct StashRow {
    id: String,
    time: i64,
    message: String,
}

/// 怎么排、怎么画。
#[derive(Default)]
struct Plan {
    /// 文件历史、找出来的提交：互相不一定是父子，连成一条线
    linear: bool,
    first_parent: bool,
    /// 贮藏，按它的 HEAD 分（新的在前）
    stashes: HashMap<String, Vec<StashRow>>,
}

/// 读出来的一个提交，还没分道。
type Raw = r::CommitRow;

/// 解析一条记录（[`gitlog`] 的格式：字段之间 0x1f）。
pub(super) fn parse_record(record: &[u8]) -> Option<Raw> {
    let text = String::from_utf8_lossy(record);
    let record = text.trim_start_matches('\n');
    if record.is_empty() {
        return None;
    }
    let mut fields = record.splitn(6, '\x1f');
    let (id, parents, author, time, refs) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    Some(Raw {
        id: id.to_string(),
        parents: parents
            .split_ascii_whitespace()
            .map(str::to_string)
            .collect(),
        author: author.to_string(),
        time: time.parse().unwrap_or(0),
        refs: refs.to_string(),
        subject: fields.next().unwrap_or_default().to_string(),
    })
}

/// 边读边分道。
struct Layout {
    plan: Plan,
    builder: Builder,
    /// 提交号 → 分道用的编号
    keys: HashMap<String, u32>,
    segments: Vec<Segment>,
    /// 连成一条线时：上一个提交等下一个来了才知道它的父提交
    held: Option<Raw>,
    rows: u32,
}

impl Layout {
    fn new(plan: Plan) -> Layout {
        Layout {
            plan,
            builder: Builder::default(),
            keys: HashMap::new(),
            segments: Vec::new(),
            held: None,
            rows: 0,
        }
    }

    fn key(&mut self, id: &str) -> u32 {
        let next = self.keys.len() as u32;
        *self.keys.entry(id.to_string()).or_insert(next)
    }

    /// 画一行。`graph_parents` 是分道用的编号。
    fn row(&mut self, key: u32, graph_parents: &[u32], raw: Raw, stash: bool) -> LogRow {
        self.segments.clear();
        let node = self.builder.push(key, graph_parents, &mut self.segments);
        self.rows += 1;
        LogRow {
            id: raw.id,
            parents: raw.parents,
            author: raw.author,
            time: raw.time,
            refs: raw.refs,
            subject: raw.subject,
            stash,
            graph: GraphRow::new(node, &self.segments),
        }
    }

    /// 来了一个提交：画出能画的行。
    fn push(&mut self, raw: Raw, out: &mut Vec<LogRow>) {
        if self.plan.linear {
            if let Some(held) = self.held.take() {
                let (key, next) = (self.rows, self.rows + 1);
                out.push(self.row(key, &[next], held, false));
            }
            self.held = Some(raw);
            return;
        }
        for stash in self.plan.stashes.remove(&raw.id).unwrap_or_default() {
            let (key, base) = (self.key(&stash.id), self.key(&raw.id));
            let row = Raw {
                id: stash.id,
                parents: vec![raw.id.clone()],
                author: String::new(),
                time: stash.time,
                refs: String::new(),
                subject: stash.message,
            };
            out.push(self.row(key, &[base], row, true));
        }
        let key = self.key(&raw.id);
        let mut parents: Vec<u32> = (raw.parents.iter()).map(|p| self.key(p)).collect();
        if self.plan.first_parent {
            parents.truncate(1);
        }
        out.push(self.row(key, &parents, raw, false));
    }

    /// 读完了：连成一条线时最后一个没有父提交。
    fn finish(&mut self, out: &mut Vec<LogRow>) {
        if let Some(held) = self.held.take() {
            let key = self.rows;
            out.push(self.row(key, &[], held, false));
        }
    }
}

impl State {
    /// 读完了却没读全：git 中途出错的照它的话报错；被挤掉（太久没人取、结束了 git）的回 `conflict`，
    /// 客户端从头重读。
    fn failed(&self) -> Result<()> {
        match &self.done {
            Some(Err(_)) if self.dropped => bail!(ApiError::new(
                ErrorCode::Conflict,
                tr("提交历史已变化，请重新读取。")
            )),
            Some(Err(err)) => bail!(git_failed(err)),
            _ => Ok(()),
        }
    }
}

struct State {
    rows: Vec<LogRow>,
    lanes: u16,
    /// 读完了：成功，或者 git 说的错
    done: Option<Result<(), String>>,
    /// 有人要到第几行
    wanted: usize,
    /// 挤出去了：读的线程别再等
    dropped: bool,
}

/// 一份历史。
pub struct Snap {
    id: String,
    state: Mutex<State>,
    changed: Condvar,
    killer: Mutex<Option<Killer>>,
    /// 上次有人取
    used: Mutex<Instant>,
}

impl Snap {
    /// 在后台读 `git log`。
    fn start(id: String, root: PathBuf, args: Vec<String>, plan: Plan) -> Arc<Snap> {
        let snap = Arc::new(Snap {
            id,
            state: Mutex::new(State {
                rows: Vec::new(),
                lanes: 0,
                done: None,
                wanted: 0,
                dropped: false,
            }),
            changed: Condvar::new(),
            killer: Mutex::default(),
            used: Mutex::new(Instant::now()),
        });
        let reader = snap.clone();
        std::thread::spawn(move || reader.read(&root, &args, plan));
        snap
    }

    fn read(&self, root: &Path, args: &[String], plan: Plan) {
        let (running, killer) = match exec::spawn_env(root, args, None, None, &[]) {
            Ok(started) => started,
            Err(err) => return self.end(Vec::new(), 0, Err(format!("{err:#}"))),
        };
        *self.killer.lock().unwrap() = Some(killer);
        let mut layout = Layout::new(plan);
        let mut buf: Vec<u8> = Vec::new();
        let mut rows = Vec::new();
        let finished = running.finish(|chunk| {
            buf.extend_from_slice(chunk);
            let mut start = 0;
            while let Some(len) = buf[start..].iter().position(|&b| b == 0) {
                if let Some(raw) = parse_record(&buf[start..start + len]) {
                    layout.push(raw, &mut rows);
                }
                start += len + 1;
            }
            buf.drain(..start);
            let mut state = self.state.lock().unwrap();
            state.rows.append(&mut rows);
            state.lanes = layout.builder.max_lanes();
            self.changed.notify_all();
            // 读得够靠前了：停下等（git 写不进管道自己会等）
            while !state.dropped && state.rows.len() >= state.wanted.saturating_add(AHEAD) {
                state = self.changed.wait(state).unwrap();
            }
        });
        // 最后一条后面不一定有 NUL
        if let Some(raw) = parse_record(&buf) {
            layout.push(raw, &mut rows);
        }
        layout.finish(&mut rows);
        let done = match finished {
            Ok(end) if end.code == Some(0) => Ok(()),
            Ok(end) => Err(end.stderr),
            Err(err) => Err(format!("{err:#}")),
        };
        self.end(rows, layout.builder.max_lanes(), done);
    }

    fn end(&self, mut rows: Vec<LogRow>, lanes: u16, done: Result<(), String>) {
        let mut state = self.state.lock().unwrap();
        state.rows.append(&mut rows);
        state.lanes = state.lanes.max(lanes);
        state.done = Some(done);
        self.changed.notify_all();
    }

    /// 不要了：结束 git，读的线程不再等。
    fn drop_reader(&self) {
        self.state.lock().unwrap().dropped = true;
        self.changed.notify_all();
        if let Some(killer) = self.killer.lock().unwrap().take() {
            // Windows 上要起 taskkill，别挡着
            std::thread::spawn(move || killer.kill());
        }
    }

    /// 等到读够 `upto` 行、读完或者取消。
    fn wait(&self, upto: usize, stop: &AtomicBool) -> Result<std::sync::MutexGuard<'_, State>> {
        let mut state = self.state.lock().unwrap();
        if state.wanted < upto {
            state.wanted = upto;
            self.changed.notify_all();
        }
        while state.rows.len() < upto && state.done.is_none() {
            if stop.load(Ordering::Relaxed) {
                bail!(ApiError::new(ErrorCode::Cancelled, tr("已取消")));
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(200))
                .unwrap()
                .0;
        }
        Ok(state)
    }

    /// 第 `start` 行起的一页。多等一行：后面没有了，这一页就不给游标。
    fn page(&self, start: usize, limit: usize, stop: &AtomicBool) -> Result<LogPage> {
        // 游标是客户端给的：行号再大也不能溢出
        let state = self.wait(start.saturating_add(limit).saturating_add(1), stop)?;
        let end = start.saturating_add(limit).min(state.rows.len());
        let start = start.min(end);
        let more = end < state.rows.len() || state.done.is_none();
        // 读到这里就断了（git 中途出错、被挤掉）：报错，不当成最后一页（客户端看没有游标就当读全了）
        if !more {
            state.failed()?;
        }
        Ok(LogPage {
            snapshot: self.id.clone(),
            items: state.rows[start..end].to_vec(),
            next_cursor: more.then(|| format!("{}:{end}", self.id)),
            lanes: state.lanes,
            total: matches!(state.done, Some(Ok(()))).then_some(state.rows.len() as u32),
        })
    }

    /// 从第 `from` 行起往后（`backward` 往前）找第一个匹配的行。
    fn find(
        &self,
        from: usize,
        backward: bool,
        hit: &dyn Fn(&LogRow) -> bool,
        stop: &AtomicBool,
    ) -> Result<Option<usize>> {
        if backward {
            let state = self.wait(from.saturating_add(1), stop)?;
            let end = from.saturating_add(1).min(state.rows.len());
            return Ok((0..end).rev().find(|&ix| hit(&state.rows[ix])));
        }
        let mut at = from;
        loop {
            let state = self.wait(at.saturating_add(PAGE), stop)?;
            if let Some(ix) = (at..state.rows.len()).find(|&ix| hit(&state.rows[ix])) {
                return Ok(Some(ix));
            }
            at = state.rows.len();
            if state.done.is_some() {
                state.failed()?;
                return Ok(None);
            }
        }
    }

    /// 读到头，找出全部匹配的行。
    fn find_all(&self, hit: &dyn Fn(&LogRow) -> bool, stop: &AtomicBool) -> Result<Vec<usize>> {
        let state = self.wait(usize::MAX, stop)?;
        state.failed()?;
        Ok((0..state.rows.len())
            .filter(|&ix| hit(&state.rows[ix]))
            .collect())
    }
}

fn git_failed(stderr: &str) -> ApiError {
    let mut error = ApiError::new(
        ErrorCode::Failed,
        fr_core::tf!("读取提交历史失败：{err}", err = stderr),
    );
    error.details = serde_json::json!({ "stderr": stderr });
    error
}

/// 留着的快照，最近用的在后面。
#[derive(Default)]
pub struct Logs(Mutex<VecDeque<Arc<Snap>>>);

/// 算视图、历史版本要的：引用、HEAD、贮藏。
pub struct Basis {
    pub history: String,
    pub head: Option<String>,
    pub stashes: Vec<refs::Stash>,
}

impl Logs {
    fn get(&self, id: &str) -> Option<Arc<Snap>> {
        self.prune();
        let mut snaps = self.0.lock().unwrap();
        let at = snaps.iter().position(|snap| snap.id == id)?;
        let snap = snaps.remove(at)?;
        *snap.used.lock().unwrap() = Instant::now();
        snaps.push_back(snap.clone());
        Some(snap)
    }

    fn insert(&self, snap: Arc<Snap>) {
        let mut snaps = self.0.lock().unwrap();
        snaps.push_back(snap);
        while snaps.len() > KEEP {
            if let Some(old) = snaps.pop_front() {
                old.drop_reader();
            }
        }
    }

    /// 丢掉 [`IDLE`] 没人取的。
    pub fn prune(&self) {
        let mut snaps = self.0.lock().unwrap();
        snaps.retain(|snap| {
            let fresh = snap.used.lock().unwrap().elapsed() < IDLE;
            if !fresh {
                snap.drop_reader();
            }
            fresh
        });
    }

    /// 找快照：游标里的还在就用它；不然照现在的历史算（`basis` 现读），游标对不上回 `conflict`。
    fn snap(
        &self,
        root: &str,
        view: &LogView,
        cursor: Option<&str>,
        basis: &dyn Fn() -> Result<Basis>,
    ) -> Result<(Arc<Snap>, usize)> {
        let at = match cursor {
            Some(cursor) => {
                let (id, row) = cursor.rsplit_once(':').ok_or_else(bad_cursor)?;
                let row: usize = row.parse().map_err(|_| bad_cursor())?;
                if let Some(snap) = self.get(id) {
                    return Ok((snap, row));
                }
                Some((id.to_string(), row))
            }
            None => None,
        };
        let basis = basis()?;
        let id = snapshot_id(root, view, &basis);
        let row = match at {
            Some((wanted, _)) if wanted != id => bail!(ApiError::new(
                ErrorCode::Conflict,
                tr("提交历史已变化，请重新读取。")
            )),
            Some((_, row)) => row,
            None => 0,
        };
        if let Some(snap) = self.get(&id) {
            return Ok((snap, row));
        }
        let snap = match log_args(view, &basis) {
            Some((args, plan)) => Snap::start(id, PathBuf::from(root), args, plan),
            // 还没有提交：列不出什么
            None => Snap::start_empty(id),
        };
        self.insert(snap.clone());
        Ok((snap, row))
    }

    /// `repo.log`。
    pub fn page(
        &self,
        root: &str,
        view: &LogView,
        cursor: Option<&str>,
        limit: usize,
        basis: &dyn Fn() -> Result<Basis>,
        stop: &AtomicBool,
    ) -> Result<LogPage> {
        let (snap, row) = self.snap(root, view, cursor, basis)?;
        snap.page(row, limit.clamp(1, MAX_PAGE), stop)
    }

    /// `repo.log.find`：从游标那一行起找；`by_id` 按提交号的开头，不然按说明、作者、提交号（不分
    /// 大小写）。`all` 时读到头，另回全部匹配的行。
    pub fn find(
        &self,
        root: &str,
        ask: &r::FindAsk,
        basis: &dyn Fn() -> Result<Basis>,
        stop: &AtomicBool,
    ) -> Result<r::FindResult> {
        let (snap, from) = self.snap(root, &ask.view, ask.cursor.as_deref(), basis)?;
        let needle = ask.text.trim().to_lowercase();
        let hit = |row: &LogRow| match ask.by_id {
            true => row.id.starts_with(&needle),
            false => {
                row.id.starts_with(&needle)
                    || row.subject.to_lowercase().contains(&needle)
                    || row.author.to_lowercase().contains(&needle)
            }
        };
        let (row, rows) = match ask.all {
            true => {
                let rows = snap.find_all(&hit, stop)?;
                let row = match ask.backward {
                    true => rows.iter().rev().find(|&&ix| ix <= from),
                    false => rows.iter().find(|&&ix| ix >= from),
                };
                (row.copied(), rows)
            }
            false => (snap.find(from, ask.backward, &hit, stop)?, Vec::new()),
        };
        Ok(r::FindResult {
            snapshot: snap.id.clone(),
            row,
            rows,
        })
    }
}

impl Snap {
    /// 没有提交的仓库：一页空的、读完了。
    fn start_empty(id: String) -> Arc<Snap> {
        Arc::new(Snap {
            id,
            state: Mutex::new(State {
                rows: Vec::new(),
                lanes: 0,
                done: Some(Ok(())),
                wanted: 0,
                dropped: false,
            }),
            changed: Condvar::new(),
            killer: Mutex::default(),
            used: Mutex::new(Instant::now()),
        })
    }
}

fn bad_cursor() -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, tr("游标无效")).into()
}

/// 快照的编号：仓库、视图、历史版本（列贮藏的还有贮藏）的散列。
fn snapshot_id(root: &str, view: &LogView, basis: &Basis) -> String {
    let mut text = format!(
        "{root}\n{}\n{}",
        serde_json::to_string(view).unwrap_or_default(),
        basis.history
    );
    if view.stashes {
        text.push('\n');
        text.push_str(&refs::stash_key(&basis.stashes));
    }
    r::history_key(text.as_bytes(), "")
}

/// 读这个视图的 `git log` 参数和画法。从 HEAD 往回、HEAD 又还没有提交的：None。
fn log_args(view: &LogView, basis: &Basis) -> Option<(Vec<String>, Plan)> {
    let linear = view.file.is_some() || view.find.is_some();
    let scope = match &view.refs {
        Some(refs) => Scope::Refs(refs.clone()),
        None => Scope::All,
    };
    // 文件历史从给的第一个引用往回（逐行追溯往前翻），没给是 HEAD
    let file_from = (view.refs.as_ref()).and_then(|refs| refs.first().cloned());
    let from_head = (view.file.is_some() && file_from.is_none())
        || matches!(scope, Scope::All)
        || view
            .refs
            .as_ref()
            .is_some_and(|refs| refs.iter().any(|r| r == "HEAD"));
    if from_head && basis.head.is_none() {
        return None;
    }
    let mut args = match (&view.file, &view.find) {
        (Some(path), _) => gitlog::file_log_args(path, file_from.as_deref().unwrap_or("HEAD")),
        (None, Some(find)) => gitlog::find_log_args(&scope, &view.hidden, find.by, &find.text),
        (None, None) => gitlog::scoped_log_args(&scope, &view.hidden),
    };
    let first_parent = view.first_parent && !linear;
    if first_parent {
        let at = args.iter().position(|a| a == "log").map_or(1, |at| at + 1);
        args.insert(at, "--first-parent".into());
    }
    let mut stashes: HashMap<String, Vec<StashRow>> = HashMap::new();
    if view.stashes && !linear {
        for stash in &basis.stashes {
            let Some(base) = &stash.base else {
                continue;
            };
            stashes.entry(base.clone()).or_default().push(StashRow {
                id: stash.target.clone(),
                time: stash.time,
                message: stash.message.clone(),
            });
        }
    }
    Some((
        args,
        Plan {
            linear,
            first_parent,
            stashes,
        },
    ))
}

/// 现读历史版本要的：引用、HEAD，列贮藏的还要贮藏。
pub fn read_basis(root: &str, stashes: bool) -> Result<Basis> {
    let dir = Path::new(root);
    let refs_out = super::git(dir, refs::args(), None)?;
    let head = super::git(
        dir,
        ["rev-parse", "-q", "--verify", "HEAD"]
            .map(String::from)
            .to_vec(),
        None,
    )
    .ok()
    .map(|out| String::from_utf8_lossy(&out).trim().to_string())
    .filter(|head| !head.is_empty());
    let stash_out = match stashes {
        true => super::git_ok(dir, refs::stash_args(), None),
        false => Vec::new(),
    };
    Ok(Basis {
        history: r::history_key(&refs_out, head.as_deref().unwrap_or_default()),
        head,
        stashes: refs::parse(&[], &stash_out).stashes,
    })
}

/// `repo.pending`：当前分支和上游各多出的提交。没有上游、上游没了的都是空的。
pub fn pending(root: &str) -> Pending {
    let args = [
        "rev-list",
        "--left-right",
        &format!("--max-count={MAX_PENDING}"),
        "HEAD...@{upstream}",
        "--",
    ]
    .map(String::from)
    .to_vec();
    let out = super::git_ok(Path::new(root), args, None);
    let (ahead, behind) = gitlog::parse_pending(&out);
    Pending {
        ahead: ahead.into_iter().map(String::from).collect(),
        behind: behind.into_iter().map(String::from).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::graph::Graph;

    /// 读了几行就断了的一份：`dropped` 是被挤掉的。
    fn broken(rows: usize, dropped: bool) -> Snap {
        let row = |n: usize| LogRow {
            id: format!("{n:040x}"),
            ..LogRow::default()
        };
        Snap {
            id: "s".into(),
            state: Mutex::new(State {
                rows: (0..rows).map(row).collect(),
                lanes: 1,
                done: Some(Err("fatal: bad object".into())),
                wanted: 0,
                dropped,
            }),
            changed: Condvar::new(),
            killer: Mutex::default(),
            used: Mutex::new(Instant::now()),
        }
    }

    /// git 中途出错：前面完整的几页照给（带游标），读到断的地方报错，不给一页没有游标的当读完了；
    /// 找全部也报错；被挤掉的回 conflict（客户端从头重读）。
    #[test]
    fn 读到一半出错不当成读完了() {
        let stop = AtomicBool::new(false);
        let snap = broken(5, false);
        let page = snap.page(0, 2, &stop).unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(page.next_cursor.is_some());
        assert_eq!(page.total, None);
        let err = snap.page(4, 2, &stop).unwrap_err();
        assert!(format!("{err:#}").contains("bad object"), "{err:#}");
        assert!(snap.find_all(&|_| true, &stop).is_err());
        assert!(snap.find(0, false, &|_| false, &stop).is_err());
        let gone = broken(5, true);
        let err = gone.page(4, 2, &stop).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Conflict));
    }

    /// 文件历史给了引用：从它往回（逐行追溯翻到的旧版本），HEAD 还没有提交也照读；没给从 HEAD。
    #[test]
    fn 文件历史从给的引用往回() {
        let basis = Basis {
            history: String::new(),
            head: None,
            stashes: Vec::new(),
        };
        let view = |refs: Option<Vec<String>>| LogView {
            refs,
            file: Some("src/a.rs".into()),
            ..LogView::default()
        };
        let (args, plan) = log_args(&view(Some(vec!["abc^".into()])), &basis).unwrap();
        assert!(plan.linear);
        let at = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(args[at - 1], "abc^");
        assert_eq!(args[at + 1], "src/a.rs");
        assert!(log_args(&view(None), &basis).is_none());
        let head = Basis {
            head: Some("h".into()),
            ..basis
        };
        let (args, _) = log_args(&view(None), &head).unwrap();
        assert!(args.contains(&"HEAD".to_string()));
    }

    fn raw(id: &str, parents: &[&str]) -> Raw {
        Raw {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: "a".into(),
            time: 0,
            refs: String::new(),
            subject: id.into(),
        }
    }

    /// 边读边画和读完再画（桌面端原来的 `Graph::build`）画出来一样。
    #[test]
    fn 边读边分道_和整体算的一样() {
        let list = [
            ("m", vec!["b", "c"]),
            ("b", vec!["d"]),
            ("c", vec!["e"]),
            ("d", vec!["f", "e"]),
            ("e", vec!["f"]),
            ("f", vec!["g"]),
            ("g", vec![]),
        ];
        let mut layout = Layout::new(Plan::default());
        let mut rows = Vec::new();
        for (id, parents) in &list {
            layout.push(raw(id, parents), &mut rows);
        }
        layout.finish(&mut rows);
        let text: String = (list.iter())
            .map(|(id, parents)| format!("{id}\x1f{}\x1fa\x1f0\x1f\x1f{id}\0", parents.join(" ")))
            .collect();
        let commits = gitlog::parse(text.as_bytes());
        let graph = Graph::build(&commits);
        assert_eq!(rows.len(), commits.len());
        for (ix, row) in rows.iter().enumerate() {
            let want = graph.rows[ix];
            assert_eq!(
                (row.graph.lane, row.graph.color),
                (want.lane, want.color),
                "第 {ix} 行"
            );
            let segs: Vec<Segment> = row.graph.segments().collect();
            assert_eq!(segs, graph.segments(ix), "第 {ix} 行");
        }
        assert_eq!(layout.builder.max_lanes(), graph.max_lanes);
    }

    #[test]
    fn 贮藏插在它的_head_上面_新的在上() {
        let mut plan = Plan::default();
        plan.stashes.insert(
            "b".into(),
            vec![
                StashRow {
                    id: "s0".into(),
                    time: 2,
                    message: "new".into(),
                },
                StashRow {
                    id: "s1".into(),
                    time: 1,
                    message: "old".into(),
                },
            ],
        );
        let mut layout = Layout::new(plan);
        let mut rows = Vec::new();
        for (id, parents) in [("a", vec!["b"]), ("b", vec!["c"]), ("c", vec![])] {
            layout.push(raw(id, &parents), &mut rows);
        }
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["a", "s0", "s1", "b", "c"]);
        assert!(rows[1].stash && rows[2].stash && !rows[3].stash);
        assert_eq!(rows[1].parents, ["b"]);
        // 贮藏另开一条泳道，汇到它的 HEAD 上
        assert_ne!(rows[1].graph.lane, rows[0].graph.lane);
    }

    #[test]
    fn 连成一条线时_最后一个没有父提交() {
        let mut layout = Layout::new(Plan {
            linear: true,
            ..Plan::default()
        });
        let mut rows = Vec::new();
        // 互相不是父子
        for (id, parents) in [("x", vec!["p"]), ("y", vec!["q"]), ("z", vec![])] {
            layout.push(raw(id, &parents), &mut rows);
        }
        assert_eq!(rows.len(), 2, "最后一个等读完");
        layout.finish(&mut rows);
        assert!(rows.iter().all(|row| row.graph.lane == 0));
        let last: Vec<Segment> = rows[2].graph.segments().collect();
        assert!(
            last.iter()
                .all(|s| s.kind != fr_core::graph::SegmentKind::FromNode)
        );
        // 列表里的父提交照旧是真的
        assert_eq!(rows[0].parents, ["p"]);
    }

    #[test]
    fn 只看第一父_合并进来的那边不画() {
        let mut layout = Layout::new(Plan {
            first_parent: true,
            ..Plan::default()
        });
        let mut rows = Vec::new();
        for (id, parents) in [("m", vec!["a", "b"]), ("a", vec![])] {
            layout.push(raw(id, &parents), &mut rows);
        }
        assert_eq!(layout.builder.max_lanes(), 1);
        assert_eq!(rows[0].parents, ["a", "b"]);
    }
}
