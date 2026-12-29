//! 「远程」页上要问主机的：添加、编辑、测试连接，自动列出的来源，打开着的网页视图。列表见 [`crate::sshpage`]；
//! 表单的规矩在 [`fr_front::remote`]、[`fr_front::ssh`]，和网页版同一套。都要等主机答，在后台线程上调。
//!
//! 网页视图（[`Webs`]）是一条一直不结束的请求：返回首页还开着，点了「关闭连接」才放下。和主机断过、在后台放下的
//! 记成 `idle`，界面回到它那一页时再打开（同网页版）。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};
use std::time::Duration;

use fr_channel::{ConnectItem, Connection, Samples, WorkItem};
use fr_core::i18n::tr;
use fr_core::plugins::{Up, ViewOpen, method};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::store::{Op, Store};
use fr_core::tf;
use fr_front::form::FormSecret;
use fr_front::remote::{
    self, RemoteForm, RemoteFormView, RemoteLack, RemoteWay, SourceForm, Stored,
};
use fr_front::ssh::{self, HostForm, JumpChoice, KeyChoice, OpenView, TermState};
use fr_front::view::ViewWeb;
use futures::StreamExt as _;
use serde_json::json;
use tokio::sync::{oneshot, watch};

use crate::app::{Core, CoreError, Inner};
use crate::board::{Board, now_ms};
use crate::ssh::runtime;
use crate::sshpage::{RemoteOpened, logged_in, offline, start_ssh};

/// 切到后台这么久才放下网页视图
const LINGER: Duration = Duration::from_secs(120);

// ---------- 打开着的网页视图 ----------

/// 打开着的一个网页视图现在的样子。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct RemoteWeb {
    /// 主机的 id
    pub host: String,
    pub state: TermState,
    /// 没连上、断开的原因
    pub reason: String,
    /// 正在连接时插件报的进度
    pub note: String,
    /// 这一次打开的编号
    pub view: String,
    /// 开在主机的哪里；端口是 0 就是没了。没连上过的没有
    pub web: Option<ViewWeb>,
    /// 和主机断过、在后台放下了：看着它时再打开一次
    pub idle: bool,
}

struct WebRun {
    now: RemoteWeb,
    /// 打开过几次：旧的收到的不算
    round: u64,
    /// 连上过
    been: bool,
    /// 主机表里见过它：之后没有了就是移除了
    known: bool,
    pump: Option<tokio::task::JoinHandle<()>>,
}

impl WebRun {
    fn stop(&mut self) {
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }

    /// 连接没了：画面留着，端口记成 0。
    fn gone(&mut self, state: TermState, reason: String, idle: bool) {
        self.now.state = state;
        self.now.reason = reason;
        self.now.note.clear();
        self.now.idle = idle;
        if let Some(web) = &mut self.now.web {
            web.port = 0;
        }
    }
}

impl Drop for WebRun {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 一台主机上开着的网页视图：「远程」页的主机 → 它的。
#[derive(Default)]
pub(crate) struct Webs {
    all: BTreeMap<String, WebRun>,
    serial: u64,
}

impl Webs {
    /// 打开（再打开）主机 `id` 的，返回第几次。
    pub(crate) fn begin(&mut self, id: &str) -> u64 {
        self.serial += 1;
        self.all.insert(
            id.to_string(),
            WebRun {
                now: RemoteWeb {
                    host: id.to_string(),
                    state: TermState::Connecting,
                    ..RemoteWeb::default()
                },
                round: self.serial,
                been: false,
                known: false,
                pump: None,
            },
        );
        self.serial
    }

    fn at(&mut self, id: &str, round: u64) -> Option<&mut WebRun> {
        self.all.get_mut(id).filter(|run| run.round == round)
    }

    /// 来了一块；换掉了、关了的回 false。
    fn take(&mut self, id: &str, round: u64, item: ConnectItem) -> bool {
        let Some(run) = self.at(id, round) else {
            return false;
        };
        match item {
            ConnectItem::Progress { progress } => run.now.note = progress.text,
            ConnectItem::Now(got) => {
                let up = got.state == Up::Up && got.web.port != 0;
                run.been = true;
                run.now.state = match up {
                    true => TermState::Connected,
                    false => TermState::Lost,
                };
                run.now.reason = got.text;
                run.now.note.clear();
                run.now.view = got.view;
                run.now.web = Some(ViewWeb {
                    port: got.web.port,
                    path: got.web.path,
                    height: got.web.height,
                });
            }
        }
        true
    }

    /// 那条请求结束了：`said` 是插件、主机说的原因，没有的是和主机断了。
    fn end(&mut self, id: &str, round: u64, said: Option<String>) -> bool {
        let Some(run) = self.at(id, round) else {
            return false;
        };
        // 任务自己结束了，不用再叫停
        run.pump = None;
        match said {
            Some(reason) if run.been => run.gone(TermState::Lost, reason, false),
            Some(reason) => run.gone(TermState::Failed, reason, false),
            None => run.gone(TermState::Lost, String::new(), true),
        }
        true
    }

    /// 和主机断了、在后台放下：连着的、正在连的都记成 `idle`。
    fn rest(&mut self) {
        for run in self.all.values_mut() {
            let live = run.pump.is_some();
            run.stop();
            if live {
                run.gone(TermState::Lost, String::new(), true);
            }
        }
    }

    /// 连着、正在连。
    fn alive(&self, id: &str) -> bool {
        self.all.get(id).is_some_and(|run| {
            !run.now.idle && matches!(run.now.state, TermState::Connecting | TermState::Connected)
        })
    }

    /// 连着。
    pub(crate) fn up(&self, id: &str) -> bool {
        (self.all.get(id)).is_some_and(|run| run.now.state == TermState::Connected)
    }

    /// 主机移除了的跟着关。自动列出的（编号带点）等它的来源列出来，不关。
    pub(crate) fn prune(&mut self, store: &Store) {
        self.all.retain(|id, run| {
            let there = store.host(id).is_some();
            run.known |= there;
            there || !run.known || id.contains('.')
        });
    }

    /// 和主机断着的时候不知道还连没连着。
    pub(crate) fn views(&self, online: bool) -> Vec<OpenView> {
        (self.shown(online).into_iter())
            .map(|now| OpenView {
                host: now.host,
                view: "web".to_string(),
                state: now.state,
                reason: now.reason,
            })
            .collect()
    }

    pub(crate) fn shown(&self, online: bool) -> Vec<RemoteWeb> {
        (self.all.values())
            .map(|run| match online {
                true => run.now.clone(),
                false => RemoteWeb {
                    state: TermState::Unknown,
                    ..run.now.clone()
                },
            })
            .collect()
    }
}

/// 头一次的结果：连上了，或者为什么没有（取消了的是 None）。
type First = Result<(), Option<String>>;

impl Inner {
    /// 打开主机 `id` 的网页视图；已经连着、正在连的不动，`again` 是重新打开。收得到头一次的结果。
    pub(crate) fn open_web(
        self: &Arc<Self>,
        host: &str,
        id: &str,
        again: bool,
    ) -> Result<oneshot::Receiver<First>, CoreError> {
        let conn = self.conn_of(host).ok_or_else(offline)?;
        let (tx, rx) = oneshot::channel();
        let opened = self.with_webs(host, |webs| {
            if !again && webs.alive(id) {
                let _ = tx.send(Ok(()));
                return;
            }
            let round = webs.begin(id);
            let stream = conn.plugin_connect_open(&ViewOpen {
                host: id.to_string(),
                ..ViewOpen::default()
            });
            let at = At {
                inner: Arc::downgrade(self),
                host: host.to_string(),
                id: id.to_string(),
                round,
            };
            // 在锁里记下：收到的头一块要等这里放开才处理
            if let Some(run) = webs.at(id, round) {
                run.pump = Some(runtime().spawn(pump(at, stream, tx)));
            }
        });
        opened.ok_or_else(offline)?;
        self.publish(host);
        Ok(rx)
    }

    /// 关掉主机 `id` 的网页视图。
    pub(crate) fn close_web(&self, host: &str, id: &str) {
        self.with_webs(host, |webs| webs.all.remove(id));
        self.publish(host);
    }

    /// 和主机断了：开着的网页视图等回来再开。
    pub(crate) fn rest_webs(&self, host: &str) {
        self.with_webs(host, Webs::rest);
    }

    /// App 切到后台、回到前台：在后台久了放下网页视图，回来看着它时再打开。
    pub(crate) fn linger_webs(self: &Arc<Self>, foreground: bool) {
        let mut linger = self.webs_linger.lock().unwrap();
        if let Some(waiting) = linger.take() {
            waiting.abort();
        }
        if foreground {
            return;
        }
        let weak = Arc::downgrade(self);
        *linger = Some(runtime().spawn(async move {
            tokio::time::sleep(LINGER).await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            if crate::term::foreground() {
                return;
            }
            for host in inner.run_ids() {
                inner.rest_webs(&host);
                inner.publish(&host);
            }
        }));
    }
}

/// 哪台主机上的哪一次。
struct At {
    inner: Weak<Inner>,
    host: String,
    id: String,
    round: u64,
}

async fn pump(at: At, mut stream: Samples<ConnectItem>, first: oneshot::Sender<First>) {
    let mut first = Some(first);
    let mut tell = |got: First| {
        if let Some(first) = first.take() {
            let _ = first.send(got);
        }
    };
    loop {
        let got = stream.next().await;
        let Some(inner) = at.inner.upgrade() else {
            return;
        };
        let (kept, over) = match got {
            Some(Ok(item)) => {
                match &item {
                    ConnectItem::Now(now) if now.state == Up::Up => tell(Ok(())),
                    ConnectItem::Now(now) => tell(Err(Some(now.text.clone()))),
                    ConnectItem::Progress { .. } => {}
                }
                let took = inner.with_webs(&at.host, |webs| webs.take(&at.id, at.round, item));
                (took, false)
            }
            Some(Err(err)) => {
                let code = ApiError::code_of(&err);
                let reason = format!("{err:#}");
                log::info!("Web view closed: {reason}");
                tell(Err(match code {
                    Some(ErrorCode::Cancelled) => None,
                    _ => Some(reason.clone()),
                }));
                let said = code.map(|_| reason);
                (
                    inner.with_webs(&at.host, |webs| webs.end(&at.id, at.round, said)),
                    true,
                )
            }
            None => (
                inner.with_webs(&at.host, |webs| {
                    webs.end(&at.id, at.round, Some(String::new()))
                }),
                true,
            ),
        };
        if kept != Some(true) {
            return;
        }
        inner.publish(&at.host);
        if over {
            return;
        }
    }
}

// ---------- 表单 ----------

/// 添加、编辑时交的：SSH 的一张，或者插件声明的一张。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum RemoteDraft {
    Ssh {
        form: HostForm,
        /// 密码或私钥口令：空的是没填，写成引用的、要清掉的也在这里
        secret: String,
    },
    Plug {
        form: RemoteForm,
    },
}

/// 照选的分组写留空时的说法。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct SshHints {
    pub user: String,
    /// 不选密钥、跳板机时那一项
    pub key: String,
    pub jump: String,
    /// 分组给的密钥、跳板机；没有是空的
    pub key_id: String,
    pub jump_id: String,
}

/// 打开 SSH 的表单要的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshFormView {
    pub form: HostForm,
    pub keys: Vec<KeyChoice>,
    pub jumps: Vec<JumpChoice>,
    pub hints: SshHints,
    /// 主机存着它的密码或口令
    pub stored: bool,
    /// 存着的是引用：取自哪里
    pub from: Option<FormSecret>,
}

/// 粘进地址那一格的一整串拆开的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AddressParts {
    pub host: String,
    pub user: String,
    pub port: String,
}

/// 存好了。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoteSaved {
    pub id: String,
    /// 要说一声的（密码没存上、存着的清掉了），没有是空的
    pub note: String,
}

/// 「连接」「测试连接」的结果；填得不对的是报错，不在这里。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum RemoteTried {
    /// 添加的连上了
    Opened { opened: RemoteOpened },
    /// 测试的能连上；`text` 是插件说的一句，可以是空的
    Passed { text: String },
    /// 没连上：原因
    Refused { reason: String },
    /// 点了取消、弹框里不答
    Cancelled,
}

/// 一次「测试连接」「连接」，能取消。
#[derive(uniffi::Object)]
pub struct RemoteRun {
    stop: watch::Sender<bool>,
}

#[uniffi::export]
impl RemoteRun {
    #[uniffi::constructor]
    pub fn new() -> Arc<RemoteRun> {
        Arc::new(RemoteRun {
            stop: watch::Sender::new(false),
        })
    }

    pub fn cancel(&self) {
        self.stop.send_replace(true);
    }
}

impl RemoteRun {
    /// 等 `work`；先取消了的是 None。
    async fn or_stopped<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut stop = self.stop.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|on| *on) => None,
            done = work => Some(done),
        }
    }
}

/// 拆开粘进地址那一格的 `用户名@地址:端口`、`ssh 用户名@地址 -p 端口`；拆不出别的是 None。
#[uniffi::export]
pub fn split_address(text: String) -> Option<AddressParts> {
    ssh::split_pasted(&text).map(|target| AddressParts {
        host: target.host,
        user: target.user,
        port: target.port,
    })
}

fn hints_of(hints: ssh::Hints) -> SshHints {
    SshHints {
        user: hints.user,
        key: hints.key,
        jump: hints.jump,
        key_id: hints.key_id,
        jump_id: hints.jump_id,
    }
}

/// 主机 `id` 存着的密码类；读不到的按没存过写。
pub(crate) fn stored(conn: &Connection, id: &str) -> Stored {
    kept(conn, id).0
}

/// 同 [`stored`]，和用 SSH 连的存没存着密码。
fn kept(conn: &Connection, id: &str) -> (Stored, bool) {
    if id.is_empty() {
        return Default::default();
    }
    match runtime().block_on(conn.ssh_kept()) {
        Ok(mut kept) => (
            Stored {
                // SSH 主机自己的那格是空的
                fields: (kept.fields.remove(id).unwrap_or_default().into_iter())
                    .chain(kept.items.contains(&id.to_string()).then(String::new))
                    .collect(),
                refs: kept.refs.remove(id).unwrap_or_default(),
            },
            kept.items.iter().any(|one| one == id),
        ),
        Err(err) => {
            log::warn!("Could not list passwords stored on the host: {err:#}");
            Default::default()
        }
    }
}

/// 新 id 里的随机数：各台同时新建不撞号。
fn salt() -> u16 {
    use std::hash::{BuildHasher as _, Hasher as _};
    std::hash::RandomState::new().build_hasher().finish() as u16
}

fn said(reason: String) -> CoreError {
    CoreError::Failed { reason }
}

#[uniffi::export]
impl Core {
    /// 添加主机时能选的连接方式：SSH 在最前，手机上打不开的不列。
    pub fn remote_ways(&self, host: String) -> Vec<RemoteWay> {
        (self
            .inner
            .read_board(&host, |board| remote::ways(board.machine())))
        .unwrap_or_default()
    }

    /// SSH 的表单；`id` 是空的是新建。
    pub fn ssh_form(&self, host: String, id: String) -> Result<SshFormView, CoreError> {
        let conn = self.live(&host)?;
        let (stored, has) = kept(&conn, &id);
        let home = self.inner.name_of(&host);
        let view = (self
            .inner
            .read_board(&host, |board| board.ssh_form(&id, "", &home)))
        .ok_or_else(offline)?;
        Ok(SshFormView {
            form: view.form,
            keys: view.keys,
            jumps: view.jumps,
            hints: hints_of(view.hints),
            stored: has,
            from: stored.refs.get("").map(|one| FormSecret {
                from: one.from.clone(),
                name: one.name.clone(),
            }),
        })
    }

    /// 选了别的分组：留空时的说法跟着变。
    pub fn ssh_hints(&self, host: String, group: String, id: String) -> SshHints {
        let home = self.inner.name_of(&host);
        let hints = |board: &Board| hints_of(board.ssh_hints(&group, &id, "", &home));
        self.inner.read_board(&host, hints).unwrap_or_default()
    }

    /// 连接方式 `way`（`插件/编号`）的表单；`id` 是空的是新建。
    pub fn remote_form(
        &self,
        host: String,
        way: String,
        id: String,
    ) -> Result<RemoteFormView, CoreError> {
        let conn = self.live(&host)?;
        let stored = stored(&conn, &id);
        self.inner
            .read_board(&host, |board| {
                let store = board.store();
                let old = store.host(&id);
                remote::open_form(store, board.machine(), &way, old, "", &stored)
            })
            .flatten()
            .ok_or_else(|| said(tr("未找到此连接方式").to_string()))
    }

    /// 主机 `id` 存着的密码、口令原文（插件连的主机的那一格 `field`）：点了「显示」「复制」才读。
    pub fn ssh_secret_show(
        &self,
        host: String,
        id: String,
        field: String,
    ) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.ssh_secret_show(&id, &field))?)
    }

    /// 存一台主机。`base` 是打开表单时的样子：只存改过的几样。
    pub fn remote_save(
        &self,
        host: String,
        draft: RemoteDraft,
        base: Option<RemoteDraft>,
    ) -> Result<RemoteSaved, CoreError> {
        let conn = self.live(&host)?;
        self.save_remote(&host, &conn, &draft, base.as_ref())
    }

    /// 添加一台并连上：连上了才算加好，回打开了哪一样。没连上的删掉刚加的主机和密码。
    pub fn remote_add(
        &self,
        host: String,
        draft: RemoteDraft,
        run: Arc<RemoteRun>,
    ) -> Result<RemoteTried, CoreError> {
        let conn = self.live(&host)?;
        let view = match &draft {
            RemoteDraft::Ssh { .. } => "terminal".to_string(),
            RemoteDraft::Plug { form } => (self.remote_ways(host.clone()).into_iter())
                .find(|way| way.id == form.way)
                .and_then(|way| way.views.into_iter().next())
                .map(|view| view.id)
                .ok_or_else(|| said(tr("未找到此连接方式").to_string()))?,
        };
        let id = self.save_remote(&host, &conn, &draft, None)?.id;
        let declined = crate::prompts::declined();
        let done = match view.as_str() {
            "web" => self.add_web(&host, &id, &run),
            _ => self.add_term(&host, &conn, &id, &run),
        };
        let why = match done {
            Ok(term) => {
                let opened = RemoteOpened {
                    host: id,
                    view,
                    term,
                };
                return Ok(RemoteTried::Opened { opened });
            }
            Err(why) => why,
        };
        if view == "web" {
            self.inner.close_web(&host, &id);
        }
        let removed = conn.state_apply(vec![Op::RemoveHost { id: id.clone() }]);
        if let Err(err) = runtime().block_on(removed) {
            log::warn!("Could not remove newly added host after connection failure: {err:#}");
        }
        if matches!(&draft, RemoteDraft::Ssh { secret, .. } if !secret.is_empty()) {
            let _ = runtime().block_on(conn.ssh_secret(&id, None));
        }
        Ok(match why {
            Some(reason) if crate::prompts::declined() == declined => {
                RemoteTried::Refused { reason }
            }
            _ => RemoteTried::Cancelled,
        })
    }

    /// 照正填着的试一次能不能连上。
    pub fn remote_test(
        &self,
        host: String,
        form: RemoteForm,
        run: Arc<RemoteRun>,
    ) -> Result<RemoteTried, CoreError> {
        let conn = self.live(&host)?;
        let stored = stored(&conn, &form.id);
        let ask = (self.inner)
            .read_board(&host, |board| {
                remote::test_form(board.machine(), &form, &stored)
            })
            .ok_or_else(offline)?
            .map_err(said)?;
        let mut work = conn.plugin_connect_test(&ask);
        let done = runtime().block_on(run.or_stopped(async {
            while let Some(item) = work.next().await {
                if let WorkItem::Done(done) = item? {
                    return fr_channel::plugin_connected(done);
                }
            }
            Err(anyhow::anyhow!(tr("主机连接已断开")))
        }));
        Ok(match done {
            Some(Ok(done)) => RemoteTried::Passed { text: done.message },
            Some(Err(err)) if ApiError::code_of(&err) != Some(ErrorCode::Cancelled) => {
                let CoreError::Failed { reason } = err.into();
                RemoteTried::Refused { reason }
            }
            _ => RemoteTried::Cancelled,
        })
    }

    /// 自动列出的主机 `id` 另存一份，之后和来源没有关系；返回新的编号。
    pub fn remote_keep(
        &self,
        host: String,
        id: String,
        name: String,
        group: String,
    ) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let made = self
            .inner
            .read_board(&host, |board| {
                let new = ssh::new_id(board.store(), 'h', now_ms(), salt());
                remote::keep(board.store(), &id, &new, &name, &group)
            })
            .flatten()
            .ok_or_else(|| said(tf!("未找到主机 {id}", id)))?;
        let new = made.id.clone();
        runtime().block_on(conn.state_apply(vec![Op::PutHost { host: made }]))?;
        Ok(new)
    }

    /// 缺插件 `name` 的主机写什么、能怎么办；`way` 是它的连接方式。
    pub fn remote_lack(
        &self,
        host: String,
        name: String,
        way: String,
    ) -> Result<RemoteLack, CoreError> {
        let conn = self.live(&host)?;
        let plugins = runtime().block_on(conn.plugins(method::LIST, json!({})))?;
        Ok(remote::lack(&plugins, &name, &way))
    }

    /// 「重新连接」「重试」网页视图。
    pub fn remote_retry(&self, host: String, id: String) -> Result<(), CoreError> {
        self.inner.open_web(&host, &id, true).map(drop)
    }

    /// 关掉主机 `id` 的网页视图。
    pub fn remote_close(&self, host: String, id: String) {
        self.inner.close_web(&host, &id);
    }

    /// 自动列出的来源 `source` 的设置、什么时候更新的；`refresh`：现在再列一遍。
    pub fn remote_source(
        &self,
        host: String,
        source: String,
        refresh: bool,
    ) -> Result<SourceView, CoreError> {
        let found = runtime().block_on(self.live(&host)?.plugin_hosts(&source, refresh))?;
        let one = (found.sources.iter()).find(|one| one.found.id == source);
        one.map(|one| self.source_view(&host, one))
            .ok_or_else(|| said(tr("未找到此来源").to_string()))
    }

    /// 存来源的设置，主机马上照新的再列一次。
    pub fn remote_source_save(
        &self,
        host: String,
        source: String,
        typed: HashMap<String, String>,
        user: String,
        key: String,
    ) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        let found = runtime().block_on(conn.plugin_hosts(&source, false))?;
        let one = (found.sources.iter())
            .find(|one| one.found.id == source)
            .ok_or_else(|| said(tr("未找到此来源").to_string()))?;
        let typed = typed.into_iter().collect();
        let set = remote::source_set(one, &typed, &user, &key).map_err(said)?;
        runtime().block_on(conn.plugin_hosts_set(&set))?;
        Ok(())
    }
}

/// 一个来源的设置、什么时候更新的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SourceView {
    pub form: SourceForm,
    /// 「3 分钟前更新」；还没列成过是空的
    pub when: String,
    /// 上次没更新成的原因
    pub trouble: String,
    /// 默认密钥能选的；没有的用默认的
    pub keys: Vec<KeyChoice>,
    pub hints: SshHints,
}

impl Core {
    fn source_view(&self, host: &str, one: &fr_core::plugins::HostSource) -> SourceView {
        let now = now_ms() / 1000;
        let home = self.inner.name_of(host);
        let form = self
            .inner
            .read_board(host, |board| board.ssh_form("", "", &home));
        let (keys, hints) = form.map(|view| (view.keys, view.hints)).unwrap_or_default();
        SourceView {
            form: remote::source_form(one),
            when: remote::source_when(one, now),
            trouble: remote::source_trouble(one, now),
            keys,
            hints: hints_of(hints),
        }
    }

    fn save_remote(
        &self,
        host: &str,
        conn: &Connection,
        draft: &RemoteDraft,
        base: Option<&RemoteDraft>,
    ) -> Result<RemoteSaved, CoreError> {
        let (id, note) = match draft {
            RemoteDraft::Ssh { form, secret } => {
                let base = match base {
                    Some(RemoteDraft::Ssh { form, .. }) => Some(form),
                    _ => None,
                };
                let saved = self
                    .inner
                    .read_board(host, |board| {
                        ssh::save_form(board.store(), form, base, now_ms(), salt())
                    })
                    .ok_or_else(offline)?
                    .map_err(said)?;
                runtime().block_on(conn.state_apply(vec![saved.op]))?;
                let note = keep_secret(conn, &saved.id, secret, saved.moved);
                (saved.id, note)
            }
            RemoteDraft::Plug { form } => {
                let base = match base {
                    Some(RemoteDraft::Plug { form }) => Some(form),
                    _ => None,
                };
                let stored = stored(conn, &form.id);
                let made = self
                    .inner
                    .read_board(host, |board| {
                        let store = board.store();
                        let id = match store.host(&form.id) {
                            Some(old) => old.id.clone(),
                            None => ssh::new_id(store, 'h', now_ms(), salt()),
                        };
                        remote::save_form(store, board.machine(), form, base, &stored, &id)
                    })
                    .ok_or_else(offline)?
                    .map_err(said)?;
                let id = made.id.clone();
                runtime().block_on(conn.state_apply(vec![Op::PutHost { host: made }]))?;
                (id, String::new())
            }
        };
        Ok(RemoteSaved { id, note })
    }

    /// 刚添加的 `id` 连上，返回终端的编号；没连上的是原因（取消了是 None）。
    fn add_term(
        &self,
        host: &str,
        conn: &Arc<Connection>,
        id: &str,
        run: &RemoteRun,
    ) -> Result<String, Option<String>> {
        let slot = self.inner.read_board(host, |board| board.ssh_slot(id));
        let key = slot.ok_or_else(|| Some(tr("主机未连接").to_string()))?.key;
        let mut opened = None;
        let done = runtime().block_on(run.or_stopped(async {
            let (term, mut stream) = start_ssh(conn, id, &key).await?;
            opened = Some(term.clone());
            logged_in(&mut stream).await?;
            anyhow::Ok(term)
        }));
        if let Some(Ok(term)) = done {
            return Ok(term);
        }
        if let Some(term) = opened {
            let _ = runtime().block_on(conn.term_close(&term));
        }
        Err(done
            .and_then(Result::err)
            .filter(|err| ApiError::code_of(err) != Some(ErrorCode::Cancelled))
            .map(|err| format!("{err:#}")))
    }

    fn add_web(&self, host: &str, id: &str, run: &RemoteRun) -> Result<String, Option<String>> {
        let first = (self.inner.open_web(host, id, true)).map_err(|err| Some(err.to_string()))?;
        match runtime().block_on(run.or_stopped(first)) {
            Some(Ok(done)) => done.map(|()| String::new()),
            Some(Err(_)) => Err(Some(tr("主机连接已断开").to_string())),
            None => Err(None),
        }
    }
}

/// 存 SSH 主机的密码、口令：没填的不动，要清掉的、换了地址的清掉。返回要说一声的。
fn keep_secret(conn: &Connection, id: &str, secret: &str, moved: bool) -> String {
    let forget = secret == fr_front::form::form_cleared();
    if !secret.is_empty() && !forget {
        return match runtime().block_on(conn.ssh_secret(id, Some(secret))) {
            Ok(_) => String::new(),
            Err(err) => tf!(
                "密码保存失败：{err}。连接时请重新输入。",
                err = format!("{err:#}")
            ),
        };
    }
    if !(forget || moved && kept(conn, id).1) {
        return String::new();
    }
    match runtime().block_on(conn.ssh_secret(id, None)) {
        Err(err) => format!("{err:#}"),
        Ok(_) if forget => String::new(),
        Ok(_) => tr("地址已修改，保存的密码已清除。").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::plugins::{ViewNow, WebPage};
    use fr_core::store::Host;

    fn now(port: u16, state: Up, text: &str) -> ConnectItem {
        ConnectItem::Now(ViewNow {
            view: "k".into(),
            web: WebPage {
                port,
                path: "/a/".into(),
                height: 0,
            },
            state,
            text: text.into(),
        })
    }

    fn seen(webs: &Webs) -> RemoteWeb {
        webs.shown(true).remove(0)
    }

    #[test]
    fn 网页视图_连上_插件说断了_请求结束() {
        let mut webs = Webs::default();
        let round = webs.begin("desk");
        assert!(webs.alive("desk") && !webs.up("desk"));
        assert!(webs.take("desk", round, now(5000, Up::Up, "")));
        assert!(webs.up("desk"));
        assert_eq!(seen(&webs).web.unwrap().port, 5000);
        // 插件说断了：网页还在，归它自己写原因、重新连接
        webs.take("desk", round, now(5000, Up::Down, "对方关机了"));
        let one = seen(&webs);
        assert_eq!(
            (one.state, one.reason.as_str()),
            (TermState::Lost, "对方关机了")
        );
        assert_eq!(one.web.unwrap().port, 5000);
        assert!(!webs.alive("desk"));
        webs.end("desk", round, Some("插件停用了".into()));
        let one = seen(&webs);
        assert_eq!(
            (one.state, one.idle, one.web.unwrap().port),
            (TermState::Lost, false, 0)
        );
    }

    #[test]
    fn 网页视图_没连上的写原因_旧的一次不算() {
        let mut webs = Webs::default();
        let first = webs.begin("desk");
        let second = webs.begin("desk");
        assert!(!webs.end("desk", first, Some("旧的".into())));
        assert!(webs.end("desk", second, Some("口令不正确".into())));
        let one = seen(&webs);
        assert_eq!(
            (one.state, one.reason.as_str()),
            (TermState::Failed, "口令不正确")
        );
        assert_eq!(one.web, None);
    }

    #[test]
    fn 网页视图_和主机断了等回来再开_没连上的原因留着() {
        let mut webs = Webs::default();
        let round = webs.begin("desk");
        webs.take("desk", round, now(5000, Up::Up, ""));
        let bad = webs.begin("other");
        webs.end("other", bad, Some("拒绝连接".into()));
        webs.all.get_mut("desk").unwrap().pump = Some(runtime().spawn(async {}));
        webs.rest();
        let all = webs.shown(true);
        assert!(all[0].idle && all[0].state == TermState::Lost);
        assert!(!all[1].idle && all[1].state == TermState::Failed);
        // 和主机断着：不知道
        assert!((webs.shown(false).iter()).all(|one| one.state == TermState::Unknown));
    }

    #[test]
    fn 网页视图_主机移除了跟着关_刚加的不关() {
        let mut webs = Webs::default();
        webs.begin("desk");
        webs.begin("tail.b");
        let mut store = Store::default();
        webs.prune(&store);
        assert_eq!(webs.all.len(), 2);
        store.hosts.push(Host {
            id: "desk".into(),
            ..Host::default()
        });
        webs.prune(&store);
        store.hosts.clear();
        webs.prune(&store);
        assert_eq!(webs.all.keys().collect::<Vec<_>>(), ["tail.b"]);
    }

    #[test]
    fn 取消了的不等() {
        let run = RemoteRun::new();
        runtime().block_on(async {
            assert_eq!(run.or_stopped(async { 1 }).await, Some(1));
            let stop = run.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                stop.cancel();
            });
            assert_eq!(run.or_stopped(std::future::pending::<()>()).await, None);
        });
    }
}
