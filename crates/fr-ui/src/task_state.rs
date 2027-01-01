//! 定时任务在客户端这边的状态：各台主机上的任务、常驻进程、模型列表、信任，挂在应用状态上
//! （[`AppState`] 的这些方法）。界面在 `tasks`。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use fr_channel::{Connection, DaemonStatus};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::tasks::{Clock, ModelAsk, ModelList, Run, TaskFile, TaskOp, TrustAsk};
use fr_core::tf;
use futures::StreamExt as _;
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus};
use crate::mapping::Notice;

/// 一台主机上的任务，这次运行里读到的。
pub struct Book {
    pub file: TaskFile,
    /// 在收这台的改动。断开了就是假：留着最后读到的，只读
    pub live: bool,
}

/// 一台主机的常驻进程的情况（`daemon.status`）和问到的时刻。
pub struct Daemon {
    pub status: DaemonStatus,
    pub at: Instant,
}

/// 主机上读到的一个程序的模型列表（`models.list`）。
pub enum Models {
    Loading,
    Ready(ModelList),
    /// 「重新读取」：读着的时候照旧列上次读到的
    Refreshing(ModelList),
    /// 读不到：原因
    Failed(String),
}

/// 模型列表按主机、程序、命令里到程序名为止的那段分开存（同一个程序的几个预设共用）。
type ModelKey = (String, Program, String);

/// 问程序信任了一个目录没有（`task_trust`）：按主机、程序、命令里到程序名为止的那段
/// （前面设的 `CLAUDE_CONFIG_DIR` 决定信任记在哪）、仓库或任务目录分开存。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrustKey {
    pub(crate) machine: String,
    pub program: Program,
    pub(crate) command: String,
    pub(crate) repo: String,
    pub(crate) dir: String,
}

impl TrustKey {
    /// 任务 `task`（在主机 `machine` 上）的；运行的程序不问信任的是 None。
    pub fn of(machine: &str, task: &fr_core::tasks::Task) -> Option<TrustKey> {
        TrustKey::new(
            machine,
            task.program()?,
            task.program_command(),
            &task.repo,
            &task.dir,
        )
    }

    pub fn new(
        machine: &str,
        program: Program,
        command: &str,
        repo: &str,
        dir: &str,
    ) -> Option<TrustKey> {
        if !program.asks_trust() || (repo.is_empty() && dir.is_empty()) {
            return None;
        }
        Some(TrustKey {
            machine: machine.to_string(),
            program,
            command: fr_core::task::program_prefix(command)?.to_string(),
            repo: repo.to_string(),
            dir: dir.to_string(),
        })
    }

    fn ask(&self, grant: bool) -> TrustAsk {
        TrustAsk {
            command: self.command.clone(),
            repo: self.repo.clone(),
            dir: self.dir.clone(),
            grant,
        }
    }
}

/// 问到的信任。
pub struct TrustLook {
    /// 信任了没有；看不出来（配置文件还没有）、还没问到、问不到的是 None
    pub trusted: Option<bool>,
    /// 正在问
    asking: bool,
    /// 上次问到的时刻：问过一阵了的再问一遍（可能在别处信任了）
    at: Option<Instant>,
}

/// 读模型列表失败以后多久再开编辑器会重新读。
const MODELS_RETRY: std::time::Duration = std::time::Duration::from_secs(10);

/// 问过多久以后再问
const TRUST_STALE: std::time::Duration = std::time::Duration::from_secs(20);

/// 连上 Windows 主机后，本机 kuaid 在后台用保存的 SSH 密码设置它的 Windows 密码（kuaid 的 `dial`），
/// 一两秒办完：过这么久再问一次常驻进程的情况
const LOGON_AUTO_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// 各台主机的任务和常驻进程，键和 `AppState::machines` 一样。
#[derive(Default)]
pub(crate) struct TaskState {
    books: HashMap<String, Book>,
    watches: HashMap<String, Task<()>>,
    daemons: HashMap<String, Daemon>,
    /// 正在问 `daemon.status` 的
    asking: HashSet<String>,
    /// 正在重启、关闭、启动常驻进程的
    turns: HashMap<String, Turn>,
    /// 常驻进程被人关闭了的：不自己拉起来，等点「启动」
    closed: HashSet<String>,
    /// 读到的模型列表，这次运行里一直留着，「重新读取」时再读
    models: HashMap<ModelKey, Models>,
    /// 读模型列表失败的时刻：过了 [`MODELS_RETRY`] 再开编辑器就重新读，不一直守着失败的缓存
    models_failed: HashMap<ModelKey, Instant>,
    trust: HashMap<TrustKey, TrustLook>,
}

impl TaskState {
    /// 这几台不要了（删掉、改了地址、认出来是重复的）。
    pub(crate) fn forget(&mut self, gone: impl Fn(&String) -> bool) {
        self.books.retain(|key, _| !gone(key));
        self.watches.retain(|key, _| !gone(key));
        self.daemons.retain(|key, _| !gone(key));
        self.asking.retain(|key| !gone(key));
        self.turns.retain(|key, _| !gone(key));
        self.closed.retain(|key| !gone(key));
        self.models.retain(|(key, ..), _| !gone(key));
        self.models_failed.retain(|(key, ..), _| !gone(key));
        self.trust.retain(|key, _| !gone(&key.machine));
    }
}

impl AppState {
    /// 和一台主机接上了（`machine_connected`）：订阅它的任务。
    pub(crate) fn watch_tasks(&mut self, key: &str, conn: Arc<Connection>, cx: &mut Context<Self>) {
        let key = key.to_string();
        let windows = conn.hello.os == "windows";
        self.tasks.turns.remove(&key);
        // 本机的又在运行了：经它连的别的主机不等下一轮
        if self.tasks.closed.remove(&key) && key == crate::machines::LOCAL {
            self.retry_now(cx);
        }
        let task = cx.spawn({
            let key = key.clone();
            async move |this, cx| {
                let mut updates = conn.task_watch();
                while let Some(update) = updates.next().await {
                    let Ok(file) = update else {
                        break;
                    };
                    let arrived = this.update(cx, |this, cx| this.tasks_arrived(&key, file, cx));
                    if arrived.is_err() {
                        return;
                    }
                }
                this.update(cx, |this, cx| {
                    if let Some(book) = this.tasks.books.get_mut(&key) {
                        book.live = false;
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        self.tasks.watches.insert(key.clone(), task);
        self.refresh_daemon(&key, cx);
        if windows && key != crate::machines::LOCAL && !key.contains('>') {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOGON_AUTO_WAIT).await;
                this.update(cx, |this, cx| this.refresh_daemon(&key, cx))
                    .ok();
            })
            .detach();
        }
    }

    /// 和一台主机断开了：读到的留着、只读。
    pub(crate) fn tasks_dropped(&mut self, key: &str) {
        self.tasks.watches.remove(key);
        if let Some(book) = self.tasks.books.get_mut(key) {
            book.live = false;
        }
        self.tasks.daemons.remove(key);
        if self.daemon_turn(key) == Some(Turn::Closing) {
            self.tasks.turns.remove(key);
        }
    }

    /// 这几台不要了。
    pub(crate) fn forget_tasks(&mut self, gone: impl Fn(&String) -> bool) {
        self.tasks.forget(gone);
    }

    fn tasks_arrived(&mut self, key: &str, file: TaskFile, cx: &mut Context<Self>) {
        // 启用的任务个数变了：常驻进程那一栏跟着
        let count = |file: &TaskFile| file.tasks.iter().filter(|t| t.enabled).count();
        let changed = self
            .tasks
            .books
            .get(key)
            .is_none_or(|old| count(&old.file) != count(&file));
        self.tasks
            .books
            .insert(key.to_string(), Book { file, live: true });
        if changed && self.tasks.daemons.contains_key(key) {
            self.refresh_daemon(key, cx);
        }
        cx.notify();
    }

    /// 主机 `key` 上的任务；没读到过是 None。
    pub fn task_book(&self, key: &str) -> Option<&Book> {
        self.tasks.books.get(key)
    }

    /// 有任务可列的主机（读到过任务的，连着、断开的都算），按主机页的先后。
    pub fn task_machines(&self) -> Vec<String> {
        self.machine_keys()
            .into_iter()
            .filter(|key| self.tasks.books.contains_key(key))
            .collect()
    }

    /// 能在上面新建任务的主机：连着、kuaid 认得定时任务的。
    pub fn task_hosts(&self) -> Vec<String> {
        self.machine_keys()
            .into_iter()
            .filter(|key| self.tasks.books.get(key).is_some_and(|book| book.live))
            .collect()
    }

    /// 主机 `key` 现在连着的连接；没连着是 None。和 [`AppState::status`] 说的一致：刚连上、还没登记进 `links`
    /// 的那一下也给，不然界面写着连上了、点了却说「主机未连接」。
    pub fn live_conn(&self, key: &str) -> Option<Arc<Connection>> {
        let linked = self.links.get(key).filter(|conn| conn.is_alive()).cloned();
        linked.or_else(|| match self.status(key) {
            ConnStatus::Ready(conn) => Some(conn),
            _ => None,
        })
    }

    /// 主机 `key` 是 Windows；没连着的别的主机不知道，当成不是。
    pub fn is_windows(&self, key: &str) -> bool {
        match self.live_conn(key) {
            Some(conn) => conn.hello.os == "windows",
            None => key == crate::machines::LOCAL && cfg!(windows),
        }
    }

    /// 主机 `key` 报的钟；没读到过它的任务是 None。
    pub fn task_clock(&self, key: &str) -> Option<&Clock> {
        self.tasks.books.get(key)?.file.clock.as_ref()
    }

    /// 终端 `term`（主机 `key` 上的）是哪个任务的哪一次运行。已经结束、转成了普通会话的不算。
    pub fn task_run_of(&self, key: &str, term: &str) -> Option<(&fr_core::tasks::Task, &Run)> {
        let book = self.tasks.books.get(key)?;
        let run = book.file.runs.iter().find(|run| {
            run.term.as_deref() == Some(term) && run.ended.is_none() || run.own_chat() == Some(term)
        })?;
        Some((book.file.task(&run.task)?, run))
    }

    fn task_conn(&self, key: &str, cx: &mut Context<Self>) -> Option<Arc<Connection>> {
        let conn = self.live_conn(key);
        if conn.is_none() {
            let text = tf!("{name} 未连接，无法修改。", name = self.machine_name(key));
            cx.emit(Notice::Warning(text.into()));
        }
        conn
    }

    /// 改主机 `key` 上的任务，返回改完的整份；做不了的说一声，返回 None。
    pub fn apply_tasks(
        &mut self,
        key: &str,
        ops: Vec<TaskOp>,
        cx: &mut Context<Self>,
    ) -> Task<Option<TaskFile>> {
        if self.task_conn(key, cx).is_none() {
            return Task::ready(None);
        }
        let asking = self.apply_tasks_heard(key, ops, cx);
        cx.spawn(async move |this, cx| match asking.await {
            Ok(file) => Some(file),
            Err(err) => {
                this.update(cx, |_, cx| {
                    cx.emit(Notice::Error(tf!("保存失败：{err}", err).into()))
                })
                .ok();
                None
            }
        })
    }

    /// 同 [`Self::apply_tasks`]，做不了的不弹提示，回原因。
    pub fn apply_tasks_heard(
        &mut self,
        key: &str,
        ops: Vec<TaskOp>,
        cx: &mut Context<Self>,
    ) -> Task<Result<TaskFile, String>> {
        let Some(conn) = self.live_conn(key) else {
            return Task::ready(Err(tr("主机未连接").to_string()));
        };
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let file = conn.task_apply(ops).await;
            let file = file.map_err(|err| format!("{err:#}"))?;
            this.update(cx, |this, cx| this.tasks_arrived(&key, file.clone(), cx))
                .ok();
            Ok(file)
        })
    }

    /// 在等代理的那次运行不再等（记成「已跳过」，随订阅推来）。
    pub fn cancel_task_wait(&mut self, key: &str, run: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.task_conn(key, cx) else {
            return;
        };
        let call = conn.task_cancel(run);
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |_, cx| {
                    let text = tf!("取消失败：{err}", err = format!("{err:#}"));
                    cx.emit(Notice::Error(text.into()));
                })
                .ok();
            }
        })
        .detach();
    }

    /// 重试运行后失败的那一步，接着做后面的。
    pub fn redo_task_step(&mut self, key: &str, run: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.task_conn(key, cx) else {
            return;
        };
        let call = conn.task_redo(run);
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |_, cx| {
                    let text = tf!("重试失败：{err}", err = format!("{err:#}"));
                    cx.emit(Notice::Error(text.into()));
                })
                .ok();
            }
        })
        .detach();
    }

    /// 立即运行一次。跳过了、没运行成的说一声原因。
    pub fn run_task(&mut self, key: &str, id: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.task_conn(key, cx) else {
            return;
        };
        let run = conn.task_run(id);
        cx.spawn(async move |this, cx| {
            let result = run.await;
            this.update(cx, |_, cx| {
                use fr_core::tasks::Outcome;
                match result {
                    Ok(run) if run.outcome == Outcome::Skipped => {
                        let text = tf!(
                            "未运行：{reason}",
                            reason = fr_core::task_text::reason(&run.reason)
                        );
                        cx.emit(Notice::Info(text.into()));
                    }
                    Ok(run) if run.outcome == Outcome::Failed => {
                        let why = fr_core::task_text::reason(&run.reason);
                        let text = tf!("运行失败：{reason}", reason = why);
                        cx.emit(Notice::Error(text.into()));
                    }
                    Ok(_) => {}
                    Err(err) => {
                        let text = tf!("运行失败：{reason}", reason = format!("{err:#}"));
                        cx.emit(Notice::Error(text.into()));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 主机 `machine` 上程序 `program`（预设的命令是 `command`）的模型列表；还没去读过是 None。
    pub fn task_models(&self, machine: &str, program: Program, command: &str) -> Option<&Models> {
        let command = models_command(command)?;
        self.tasks
            .models
            .get(&(machine.to_string(), program, command))
    }

    /// 去主机上读模型列表：没读过的读，`refresh` 时读过的也重新读（正在读的不重复读）。
    pub fn load_task_models(
        &mut self,
        machine: &str,
        program: Program,
        command: &str,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = models_command(command) else {
            return;
        };
        let key = (machine.to_string(), program, command.clone());
        let skip = match self.tasks.models.get(&key) {
            Some(Models::Loading | Models::Refreshing(_)) => true,
            // 失败的缓存过一阵就重读，编辑器里不必有「重新读取」也能再试
            Some(Models::Failed(_)) => {
                !refresh
                    && self
                        .tasks
                        .models_failed
                        .get(&key)
                        .is_some_and(|at| at.elapsed() < MODELS_RETRY)
            }
            Some(_) => !refresh,
            None => false,
        };
        if skip || !program.lists_models() {
            return;
        }
        let Some(conn) = self.live_conn(machine) else {
            return;
        };
        let ask = ModelAsk {
            command,
            refresh,
            wait: false,
        };
        let read = conn.task_models(&ask);
        let reading = match self.tasks.models.remove(&key) {
            Some(Models::Ready(list)) => Models::Refreshing(list),
            _ => Models::Loading,
        };
        // 重新读失败时保留上次读到的列表
        let previous = match &reading {
            Models::Refreshing(list) => Some(list.clone()),
            _ => None,
        };
        self.tasks.models.insert(key.clone(), reading);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            // 主机给的是存着的：先列着，等它重读完换上，没读成照旧
            let stale = matches!(&result, Ok(list) if list.stale);
            this.update(cx, |this, cx| {
                let models = match (result, previous) {
                    (Ok(list), _) => Models::Ready(list),
                    (Err(err), Some(previous)) => {
                        let text = tf!("无法重新读取模型列表：{err}", err = format!("{err:#}"));
                        cx.emit(Notice::Error(text.into()));
                        Models::Ready(previous)
                    }
                    (Err(err), None) => {
                        this.tasks.models_failed.insert(key.clone(), Instant::now());
                        Models::Failed(format!("{err:#}"))
                    }
                };
                this.tasks.models.insert(key.clone(), models);
                cx.notify();
            })
            .ok();
            if !stale {
                return;
            }
            let settled = conn.task_models(&ModelAsk { wait: true, ..ask }).await;
            this.update(cx, |this, cx| {
                if let (Ok(list), Some(Models::Ready(_))) = (settled, this.tasks.models.get(&key)) {
                    this.tasks.models.insert(key, Models::Ready(list));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 问到的信任；还没问过是 None。
    pub fn task_trust(&self, key: &TrustKey) -> Option<&TrustLook> {
        self.tasks.trust.get(key)
    }

    /// 问一下程序信任了没有：没问过的、问过一阵了的再问（问的时候照旧显示上次问到的）。
    pub fn look_trust(&mut self, key: &TrustKey, cx: &mut Context<Self>) {
        let fresh = self.tasks.trust.get(key).is_some_and(|look| {
            look.asking || look.at.is_some_and(|at| at.elapsed() < TRUST_STALE)
        });
        if fresh {
            return;
        }
        let Some(conn) = self.live_conn(&key.machine) else {
            return;
        };
        let ask = conn.task_trust(&key.ask(false));
        let look = self.tasks.trust.entry(key.clone()).or_insert(TrustLook {
            trusted: None,
            asking: false,
            at: None,
        });
        look.asking = true;
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| {
                let Some(look) = this.tasks.trust.get_mut(&key) else {
                    return;
                };
                look.asking = false;
                match result {
                    Ok(state) => {
                        look.trusted = state.trusted;
                        look.at = Some(Instant::now());
                    }
                    Err(err) => log::warn!("Could not read trust status: {err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 替程序信任：返回信任了没有（看不出来是 None）；做不了是错误。问到的跟着改。
    pub fn grant_trust(
        &mut self,
        key: &TrustKey,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<Option<bool>>> {
        let Some(conn) = self.live_conn(&key.machine) else {
            return Task::ready(Err(anyhow::anyhow!(tr("主机未连接"))));
        };
        let grant = conn.task_trust(&key.ask(true));
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let state = grant.await?;
            this.update(cx, |this, cx| {
                this.tasks.trust.insert(
                    key,
                    TrustLook {
                        trusted: state.trusted,
                        asking: false,
                        at: Some(Instant::now()),
                    },
                );
                cx.notify();
            })
            .ok();
            Ok(state.trusted)
        })
    }

    /// 一次运行结束时存下的画面（还原屏幕用的输出）；没连着是 None。
    pub fn task_screen(
        &self,
        key: &str,
        run: &str,
    ) -> Option<futures::future::BoxFuture<'static, anyhow::Result<Vec<u8>>>> {
        let conn = self.live_conn(key)?;
        Some(conn.task_screen(run))
    }

    /// 主机 `key` 上一次运行里第 `index` 步的输出；没连着是 None。
    pub fn task_step(
        &self,
        key: &str,
        run: &str,
        index: u32,
    ) -> Option<futures::future::BoxFuture<'static, anyhow::Result<fr_core::steps::StepOutput>>>
    {
        let conn = self.live_conn(key)?;
        Some(conn.task_step(run, index))
    }

    /// 「继续对话」：主机 `key` 上开对话会话接着这次运行，返回会话编号；没连着是 None。
    pub fn task_continue(
        &self,
        key: &str,
        run: &str,
    ) -> Option<futures::future::BoxFuture<'static, anyhow::Result<String>>> {
        let conn = self.live_conn(key)?;
        Some(conn.task_continue(run))
    }

    // ---- 常驻进程 ----

    /// 主机 `key` 的常驻进程的情况，问到过的话。
    pub fn daemon(&self, key: &str) -> Option<&Daemon> {
        self.tasks.daemons.get(key)
    }

    /// 正在重启、关闭、启动这台的常驻进程。
    pub fn daemon_turn(&self, key: &str) -> Option<Turn> {
        self.tasks.turns.get(key).copied()
    }

    /// 这台的常驻进程被人关闭了（在这里、在托盘、在命令行），还没启动。
    pub fn daemon_closed(&self, key: &str) -> bool {
        self.tasks.closed.contains(key)
    }

    /// 主机 `key` 用不了，是因为哪台的常驻进程被关闭了：本机的（别的主机都由它去连）、转接的那台的，或者它
    /// 自己的。启动要发给它（[`Self::start_daemon`]）。
    pub fn closed_for(&self, key: &str) -> Option<String> {
        let via = crate::machines::split_relay(key).map(|(via, _)| via);
        [Some(crate::machines::LOCAL), via, Some(key)]
            .into_iter()
            .flatten()
            .find(|key| self.daemon_closed(key))
            .map(str::to_string)
    }

    /// 没连着的主机 `key` 上的终端怎么样了：断线的还在那台上跑，常驻进程被关闭了的跟着结束了。
    pub fn terms_off(&self, key: &str) -> String {
        let host = self.machine_name(key);
        match self.daemon_closed(key) {
            true => tf!("{host} 的常驻进程已关闭，终端已结束。", host),
            false => tf!("{host} 未连接，终端仍在主机上运行。", host),
        }
    }

    /// 再问一遍常驻进程的情况（主机页显示着、改了开机时启动、任务个数变了时）。
    pub fn refresh_daemon(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.live_conn(key) else {
            return;
        };
        if !self.tasks.asking.insert(key.to_string()) {
            return;
        }
        let key = key.to_string();
        let ask = conn.daemon_status();
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| {
                this.tasks.asking.remove(&key);
                match result {
                    Ok(status) => {
                        this.tasks.daemons.insert(
                            key,
                            Daemon {
                                status,
                                at: Instant::now(),
                            },
                        );
                    }
                    Err(err) => log::warn!("Could not query daemon on {key}: {err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 打开、关掉主机 `key` 的开机时启动。
    pub fn set_autostart(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        let Some(conn) = self.task_conn(key, cx) else {
            return;
        };
        let key = key.to_string();
        let set = conn.autostart_set(on);
        cx.spawn(async move |this, cx| {
            let result = set.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(status) => {
                        this.tasks.daemons.insert(
                            key,
                            Daemon {
                                status,
                                at: Instant::now(),
                            },
                        );
                    }
                    Err(err) => {
                        let text = tf!("无法设置开机时启动：{err}", err = format!("{err:#}"));
                        cx.emit(Notice::Error(text.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 保存（`password` 有）、清除主机 `key` 的 Windows 密码，办完更新「常驻进程」一栏。本机的常驻
    /// 进程没提权时以管理员身份办（弹 UAC），在 UAC 里取消了是「已取消」。
    pub fn set_logon(
        &mut self,
        key: &str,
        password: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let Some(conn) = self.task_conn(key, cx) else {
            return Task::ready(Err(anyhow::anyhow!(tr("未连接"))));
        };
        let key = key.to_string();
        let ask = fr_core::protocol::LogonAsk {
            clear: password.is_none(),
            password,
            auto: false,
        };
        let call = conn.daemon_logon(ask);
        cx.spawn(async move |this, cx| {
            let reply = call.await?;
            let status = match reply.elevate {
                None => reply.status.unwrap_or_default(),
                Some(elevate) => {
                    let token = elevate.token.clone();
                    let ran = (cx.background_executor())
                        .spawn(async move { crate::elevate::run(&elevate.program, &elevate.args) })
                        .await;
                    match ran {
                        Ok(true) => conn.daemon_logon_wait(&token, false).await?,
                        other => {
                            let _ = conn.daemon_logon_wait(&token, true).await;
                            other?;
                            anyhow::bail!("{}", tr("已取消"));
                        }
                    }
                }
            };
            this.update(cx, |this, cx| {
                let at = Instant::now();
                this.tasks.daemons.insert(key, Daemon { status, at });
                cx.notify();
            })?;
            Ok(())
        })
    }

    /// 打开、关掉主机 `key` 的「AI 工作时阻止系统睡眠」：存到那台主机上，过一秒再问一遍情况（它照新的
    /// 挡住或放开睡眠）。
    pub fn set_awake(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        log::info!("Keep awake while AI is working ({key}): {on}");
        if !self.apply(key, vec![fr_core::store::Op::SetAwake { on }], cx) {
            return;
        }
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let wait = std::time::Duration::from_secs(1);
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| this.refresh_daemon(&key, cx))
                .ok();
        })
        .detach();
    }

    /// 主机 `key` 的常驻进程在不在通知区显示图标（Windows）。
    pub fn set_tray(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        self.apply(key, vec![fr_core::store::Op::SetTray { on }], cx);
    }

    /// 主机 `key` 的「休眠闲置的 AI 会话」：开关、闲置多少分钟（0 不改），存到那台主机上。
    pub fn set_sleep(&mut self, key: &str, on: bool, after: u32, cx: &mut Context<Self>) {
        log::info!("Suspend idle AI sessions ({key}): {on} {after}");
        self.apply(key, vec![fr_core::store::Op::SetSleep { on, after }], cx);
    }

    /// 主机 `key` 上查不查订阅额度、隔多少分钟查一次（0 不改），存到那台主机上。
    pub fn set_quota(&mut self, key: &str, on: bool, every: u32, cx: &mut Context<Self>) {
        log::info!("Quota polling ({key}): {on} {every}");
        self.apply(key, vec![fr_core::store::Op::SetQuota { on, every }], cx);
    }

    /// 主机 `key` 上因额度用完停下的会话，重置后自动不自动继续，存到那台主机上。
    pub fn set_go_on(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        log::info!("Continue after quota reset ({key}): {on}");
        self.apply(key, vec![fr_core::store::Op::SetGoOn { on }], cx);
    }

    /// 自动更新官方插件，见 [`fr_core::store::Store::plugin_auto_off`]。
    pub fn set_plugin_auto(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        self.apply(key, vec![fr_core::store::Op::SetPluginAuto { on }], cx);
    }

    /// 重启主机 `key` 的常驻进程，会话留着：断开以后照常重连。
    pub fn restart_daemon(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.task_conn(key, cx) else {
            return;
        };
        self.turn_daemon(key, Turn::Restarting, conn.restart(), cx);
    }

    /// 关闭主机 `key` 的常驻进程：全部会话结束，点「启动」（[`Self::start_daemon`]）之前一直关着。
    pub fn close_daemon(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.task_conn(key, cx) else {
            return;
        };
        self.turn_daemon(key, Turn::Closing, conn.shutdown(), cx);
    }

    /// 启动主机 `key` 被关闭了的常驻进程，连上它。
    pub fn start_daemon(&mut self, key: &str, cx: &mut Context<Self>) {
        log::info!("Starting daemon on {key}");
        self.tasks.turns.insert(key.to_string(), Turn::Starting);
        match key == crate::machines::LOCAL {
            true => {
                fr_channel::Connection::start_local();
                drop(self.connect_local(cx));
            }
            false => drop(self.connect_starting(key, cx)),
        }
        cx.notify();
    }

    fn turn_daemon(
        &mut self,
        key: &str,
        turn: Turn,
        done: futures::future::BoxFuture<'static, anyhow::Result<()>>,
        cx: &mut Context<Self>,
    ) {
        log::info!("Daemon action {turn:?} on {key}");
        self.tasks.turns.insert(key.to_string(), turn);
        cx.notify();
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                match result {
                    // 它收下了：连接一断就是关了，不用再连一次去问
                    Ok(()) if turn == Turn::Closing => {
                        this.tasks.closed.insert(key);
                    }
                    Ok(()) => {}
                    Err(err) => {
                        this.tasks.turns.remove(&key);
                        let err = format!("{err:#}");
                        let text = match turn {
                            Turn::Closing => tf!("无法关闭常驻进程：{err}", err),
                            _ => tf!("无法重启常驻进程：{err}", err),
                        };
                        cx.emit(Notice::Error(text.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 连 `key` 没连上：是它的常驻进程被人关闭了就记下，返回 true。
    pub(crate) fn daemon_unready(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let closed = matches!(self.last_fault(key), crate::app_state::Fault::Closed);
        let starting = self.daemon_turn(key) == Some(Turn::Starting);
        let changed = match closed {
            true => self.tasks.closed.insert(key.to_string()),
            false => self.tasks.closed.remove(key),
        };
        if changed || starting {
            cx.notify();
        }
        // 点「启动」时正好有一次重连在路上，它没带着启动：再连一次
        let again = closed
            && starting
            && key == crate::machines::LOCAL
            && fr_channel::Connection::local_starting();
        match again {
            true => drop(self.connect_local(cx)),
            // 正在重启的接着等重连
            false if starting || closed => drop(self.tasks.turns.remove(key)),
            false => {}
        }
        closed
    }
}

/// 常驻进程正在做的一件事：做完以前「常驻进程」一栏留着，写着在做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// 等它断开、重连上
    Restarting,
    /// 等它把会话收拾完、断开
    Closing,
    /// 等连上
    Starting,
}

/// 读模型列表时交给主机的命令，也是缓存的键：程序前缀加连的服务（不同服务的模型不一样）。
fn models_command(command: &str) -> Option<String> {
    let prefix = fr_core::task::program_prefix(command)?;
    Some(format!("{prefix}{}", fr_core::task::server_args(command)))
}

/// 现在是 1970 年以来的第几秒（算还在运行的那一次已经运行了多久）。
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// 新任务的 id：`t` 加毫秒数，同一台上不重。
pub fn new_task_id(file: &TaskFile) -> String {
    let base = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut id = format!("t{base}");
    let mut n = 2;
    while file.task(&id).is_some() {
        id = format!("t{base}-{n}");
        n += 1;
    }
    id
}

/// 「未运行」「运行失败」这些说法在没有连上时用的：主机未连接。
pub fn offline_text() -> &'static str {
    tr("主机未连接，显示断开前的内容。")
}
