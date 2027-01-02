//! 这台电脑保存的仓库列表和项目（格式和改法见 `fr_core::store`）。
//!
//! 所有客户端共用一份：`state.apply` 一次执行一串改动，改完存盘，再推给订阅 `state` 的客户端
//! （包括改的那一个，见 `events`）。几台电脑同时改，按到达的先后依次执行。
//! 第一次用到时才读文件，不用它的客户端不碰它。这台电脑的标识和状态文件放在一起，也在这里取。

use crate::sync::LockExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use fr_core::events::Topic;
use fr_core::look::{Part, SHELL};
use fr_core::store::{self, Found, Op, RepoRef, Server, Store};
use serde_json::Value;

use crate::events::{Events, Now};
use crate::out::Outbox;

pub struct Workspaces {
    path: PathBuf,
    /// 还没读文件时是 None
    store: Mutex<Option<Store>>,
    /// 插件列出来的主机（见 [`crate::sources`]）：叠在交出去、推出去的上面，不存盘
    found: Mutex<Vec<Found>>,
    /// 同步的情况变过几次（见 [`crate::replica`]）：同上，各端凭它知道该重读
    sync: AtomicU64,
    machine: OnceLock<String>,
    /// 改动推给哪（见 [`Self::attach`]）
    events: OnceLock<Arc<Events>>,
    /// 改过了告诉谁（同步，见 [`Self::on_change`]）
    changed: OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

/// 放进项目的目录是不是仓库，照盘上的：不是的不进仓库列表（各端不一定看得到这台的盘）。
fn looked(op: &Op) -> Op {
    match op {
        Op::AddToWorkspace { id, repo } if repo.server.is_none() => {
            let dir = Path::new(&repo.path);
            Op::AddToWorkspace {
                id: id.clone(),
                repo: RepoRef {
                    plain: dir.is_dir() && !dir.join(".git").exists(),
                    ..repo.clone()
                },
            }
        }
        op => op.clone(),
    }
}

impl Workspaces {
    pub fn new(path: PathBuf) -> Workspaces {
        Workspaces {
            path,
            store: Mutex::new(None),
            found: Mutex::default(),
            sync: AtomicU64::new(0),
            machine: OnceLock::new(),
            events: OnceLock::new(),
            changed: OnceLock::new(),
        }
    }

    /// 每次改完（存了盘）调 `hook`（同步引擎看要不要交换）。
    pub fn on_change(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.changed.set(hook);
    }

    /// 在跨进程的锁里直接改（合并别的主机给的一份）：`change` 返回改没改和要交回的东西。改了就存、
    /// 推快照给订阅的。返回改完的和交回的东西。
    pub fn change<T>(
        &self,
        change: impl FnOnce(&mut Store) -> Result<(bool, T)>,
    ) -> Result<(Store, T)> {
        let mut guard = self.store.locked();
        let mut out = None;
        let updated = store::update_raw(&self.path, |store| {
            let (changed, value) = change(store)?;
            // 用在哪几台变了的，这台列不列跟着
            if let Some(me) = self.machine.get() {
                (store.presets.iter_mut().flatten()).for_each(|preset| preset.settle(me));
            }
            out = Some(value);
            Ok(changed)
        })?;
        let moved = guard.as_ref() != Some(&updated.after);
        *guard = Some(updated.after.clone());
        if (updated.changed || moved)
            && let Some(events) = self.events.get()
        {
            let now = Now::State {
                store: value(&self.laid(updated.after.clone())),
                via: None,
            };
            events.publish(Topic::State, now);
        }
        drop(guard);
        if updated.changed
            && let Some(hook) = self.changed.get()
        {
            hook();
        }
        let out = out.ok_or_else(|| anyhow::anyhow!("change"))?;
        Ok((self.laid(updated.after), out))
    }

    /// 叠上不存盘的几样。
    fn laid(&self, mut store: Store) -> Store {
        store.found = self.found.locked().clone();
        store.sync = self.sync.load(Ordering::SeqCst);
        // 机器标识还没取的不为它新建文件：名字先不看名单
        let machine = self.machine.get().map(String::as_str);
        store.called = store.name_on(machine, fr_core::pair::computer_name());
        store.lay_own(machine);
        let terminal = store.look.get(Part::Terminal.id());
        let shell = terminal.and_then(|fields| fields.get(SHELL)?.as_str());
        crate::term::choose_shell(shell.unwrap_or_default());
        store
    }

    /// 文件里存着的，不叠东西：同步要的是它（名单里有自己）。
    pub fn kept(&self) -> Store {
        let mut guard = self.store.locked();
        guard.insert(store::load(&self.path)).clone()
    }

    /// 这台电脑叫什么（[`Store::name_on`]）。
    pub fn called(&self) -> String {
        self.get().called
    }

    /// 主机编号（[`Store::codes`]）。还没有的随机挑一个存下来，常驻进程启动时就有了。
    pub fn codes(&self) -> Vec<String> {
        let codes = self.get().codes;
        if !codes.is_empty() {
            return codes;
        }
        let code = String::new();
        match self.apply(&[Op::SetCode { code }]) {
            Ok(store) => store.codes,
            Err(err) => {
                crate::daemon::log(&format!("Could not save host code: {err:#}"));
                Vec::new()
            }
        }
    }

    /// 连上了名单里的 `server`，它说自己是 `machine`、主机编号是 `codes`：和记着的不一样就记下。回标识是不是换了。
    pub fn seen(&self, server: &Server, machine: &str, codes: &[String]) -> Result<bool> {
        // 名单里的这台就是自己：编号不记在这条上，免得和自己的重复
        let mine = machine == self.machine();
        let codes = match mine {
            true => Vec::new(),
            false => fr_core::session_no::kept(codes),
        };
        let moved = server.machine.as_deref() != Some(machine);
        if moved || server.codes != codes {
            self.apply(&[Op::SeenServer {
                id: server.id.clone(),
                machine: machine.into(),
                codes,
            }])?;
        }
        Ok(moved)
    }

    /// 换掉插件列出来的主机，推给订阅的。回换之前、换之后的名单。
    pub fn lay_found(&self, found: Vec<Found>) -> (Store, Store) {
        self.lay(|| *self.found.locked() = found)
    }

    /// 同步的情况又变了：`turn` 是第几次，推给订阅的。
    pub fn lay_sync(&self, turn: u64) {
        self.lay(|| self.sync.store(turn, Ordering::SeqCst));
    }

    /// 换叠着的，推快照。回换之前、换之后的。
    fn lay(&self, change: impl FnOnce()) -> (Store, Store) {
        let mut guard = self.store.locked();
        let store = guard.insert(store::load(&self.path)).clone();
        let before = self.laid(store.clone());
        change();
        let after = self.laid(store);
        if let Some(events) = self.events.get() {
            let now = Now::State {
                store: value(&after),
                via: None,
            };
            events.publish(Topic::State, now);
        }
        (before, after)
    }

    /// 改动推给 `events`（建 `Shared` 时接上）。
    pub fn attach(&self, events: Arc<Events>) {
        let _ = self.events.set(events);
    }

    /// 状态文件在哪（任务文件放在它旁边）。
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// 平时用的那个文件（见 `fr_core::store::path`）。
    pub fn default_file() -> Workspaces {
        Self::new(store::path())
    }

    /// 这台电脑的标识（`fr_core::store::machine_id`），第一次握手时才取。存不下（配置目录写不进去）
    /// 就用这次运行现生成的：别的电脑这次照样认得出它，重启以后要重新认。
    pub fn machine(&self) -> &str {
        self.machine.get_or_init(|| {
            store::machine_id(&self.path).unwrap_or_else(|err| {
                crate::daemon::log(&format!("{err:#}"));
                store::new_machine_id()
            })
        })
    }

    /// 现在的。每次从文件读：连不上 kuaid 时 Kuai 会直接改文件（见 `fr_core::store::update`），
    /// 内存里的那份可能是旧的。文件不大，存的时候是整份换上的，不会读到半截。
    pub fn get(&self) -> Store {
        let mut guard = self.store.locked();
        let store = store::load(&self.path);
        *guard = Some(store.clone());
        self.laid(store)
    }

    /// 执行一串改动：在跨进程的锁里读最新的文件、改、存。有改动（或者文件被别处改过）就推给所有
    /// 订阅的；存不了盘就不算（报错）。
    pub fn apply(&self, ops: &[Op]) -> Result<Store> {
        self.apply_at(ops, None)
    }

    /// 同 [`Self::apply`]；`rev` 是发改动的一方看到的修订号，和现在的对不上就整串不做
    /// （回 `conflict`：别处改过了，几个前端不互相覆盖）。
    pub fn apply_at(&self, ops: &[Op], rev: Option<u64>) -> Result<Store> {
        Ok(self.apply_seen(ops, rev)?.1)
    }

    /// 同 [`Self::apply_at`]，连改之前的那份一起给（前一项）。
    pub fn apply_seen(&self, ops: &[Op], rev: Option<u64>) -> Result<(Store, Store)> {
        let mut guard = self.store.locked();
        let laid = self.laid(Store::default());
        if let Some(message) = ops.iter().find_map(|op| laid.refuses(op)) {
            anyhow::bail!(fr_core::protocol::ApiError::new(
                fr_core::protocol::ErrorCode::Unsupported,
                message
            ));
        }
        // 修订号在跨进程的锁里对：锁外对完再改，中间插进来的改动（连不上 kuaid 时 Kuai 直接写文件）
        // 会被这串盖掉
        let updated = store::update_with(&self.path, cfg!(windows), |now| {
            if let Some(rev) = rev
                && now.version != rev
            {
                anyhow::bail!(
                    fr_core::protocol::ApiError::new(
                        fr_core::protocol::ErrorCode::Conflict,
                        fr_core::i18n::tr("数据已被修改。请刷新后重试。"),
                    )
                    .with_details(serde_json::json!({ "rev": now.version }))
                );
            }
            let machine = self.machine.get().map(String::as_str);
            Ok((ops.iter())
                .flat_map(|op| now.unlaid(looked(op), machine))
                .collect())
        })?;
        let moved = guard.as_ref() != Some(&updated.after);
        *guard = Some(updated.after.clone());
        // 持着锁推：两次改动推出去的先后和执行的先后一致。订阅的手上是改之前的那份才推改动，
        // 文件被别处改过时推快照（见 `events`）
        if (updated.changed || moved)
            && let Some(events) = self.events.get()
        {
            // 各端照这串改动改自己手里的那份，改出来的名单要和这里的一样；不一样的（认出哪条是自己）推整份
            let laid = self.laid(updated.before.clone());
            let after = self.laid(updated.after.clone());
            let mut theirs = laid.clone();
            let same = theirs.apply(ops, cfg!(windows)).is_ok()
                && (&theirs.servers, &theirs.own, &theirs.called)
                    == (&after.servers, &after.own, &after.called);
            let via = (updated.changed && same)
                .then(|| (value(&laid), serde_json::to_value(ops).unwrap_or_default()));
            let now = Now::State {
                store: value(&after),
                via,
            };
            events.publish(Topic::State, now);
        }
        drop(guard);
        if updated.changed
            && let Some(hook) = self.changed.get()
        {
            hook();
        }
        Ok((self.laid(updated.before), self.laid(updated.after)))
    }

    /// 订阅 `state`：持着锁登记、推快照（从文件读，见 `get`），和改动的推送不会交错。
    pub fn join(&self, events: &Events, conn: u64, id: u64, out: &Outbox, since: Option<u64>) {
        let mut guard = self.store.locked();
        let store = guard.insert(store::load(&self.path));
        let now = Now::State {
            store: value(&self.laid(store.clone())),
            via: None,
        };
        events.join(conn, id, out, Topic::State, now, since);
    }
}

fn value(store: &Store) -> Value {
    serde_json::to_value(store).unwrap_or_default()
}
