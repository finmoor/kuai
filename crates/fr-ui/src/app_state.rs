//! 全局状态：设置和各台服务器的连接。界面各部分共用一个 [`AppState`] 实体。

use fr_core::i18n::tr;
use fr_core::tf;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_channel::{Channel, Connection, HostOptions, SecretKind};
use fr_core::store::Op;
use futures::FutureExt as _;
use futures::future::{LocalBoxFuture, Shared};
use gpui_kit::*;

use crate::machines::{LOCAL, Machine, split_relay};
use crate::settings::{self, Auth, Layout, RepoEntry, RepoMemo, Server, Settings, WindowState};

/// 正在进行或已经结束的连接；多处等同一个连接时共用。
pub type Connecting = Shared<Task<Result<Arc<Connection>, SharedString>>>;

/// 存设置、批注这类本机文件出的问题往这里送（见 [`AppState::save`]、[`report_problem`]），整句。
static SAVE_FAILED: std::sync::OnceLock<futures::channel::mpsc::UnboundedSender<String>> =
    std::sync::OnceLock::new();

/// 收存设置、批注出的问题（主窗口收，弹通知）。只能要一次。
pub fn save_failures() -> futures::channel::mpsc::UnboundedReceiver<String> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let _ = SAVE_FAILED.set(tx);
    rx
}

/// 同一件事：记英文日志，界面上按当前语言显示。
pub(crate) fn report_problem(message: impl Fn() -> String) {
    {
        let _english = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::En));
        log::error!("{}", message());
    }
    if let Some(tx) = SAVE_FAILED.get() {
        let _ = tx.unbounded_send(message());
    }
}

/// 一次连接没成，错在哪一段。留给诊断和后台重连看（见 [`AppState::last_fault`]）。
#[derive(Debug, Clone, Default)]
pub(crate) enum Fault {
    /// 登录阶段：连不上、登录不了哪台跳板机或者目标主机
    Login(fr_channel::LoginFailure),
    /// 本机这一段：本机的 kuaid 用不了、等结果时和它的连接断了，没走到主机
    Local,
    /// 没去连：名单里没有这台，它或者它要经过的哪台停用着
    Refused,
    /// 主机的常驻进程被关闭了，没人说启动
    Closed,
    /// 登录上以后：装不上、启动不了 kuaid，握手不成，git 太旧……还没出结果时也是它
    #[default]
    After,
}

impl Fault {
    /// 请本机的 kuaid 连主机、测试连接没成的错误是哪一种。
    pub(crate) fn of(err: &anyhow::Error) -> Fault {
        use fr_core::protocol::{ApiError, ErrorCode};
        if let Some(failure) = fr_channel::login_failure(err) {
            return Fault::Login(failure.clone());
        }
        if fr_channel::local_trouble(err) {
            return Fault::Local;
        }
        if ApiError::closed_in(err) {
            return Fault::Closed;
        }
        // 本机的 kuaid 没受理（拨号以前它就回了这几种错误码）
        match ApiError::code_of(err) {
            Some(
                ErrorCode::NotFound
                | ErrorCode::Conflict
                | ErrorCode::BadRequest
                | ErrorCode::Unsupported,
            ) => Fault::Refused,
            _ => Fault::After,
        }
    }

    /// 在登录阶段的哪一步；别的是 None。
    pub(crate) fn login(&self) -> Option<&fr_channel::LoginFailure> {
        match self {
            Fault::Login(failure) => Some(failure),
            _ => None,
        }
    }

    /// 等一下再试可能就好：登录阶段连不上（超时、连接被拒绝、对方断开），或者毛病在本机这一段。
    /// 登录被拒绝、主机密钥不对、取消了输入的再试也一样，还会再弹窗；没去连的、登录上以后才出的错
    /// （kuaid 起不来、git 太旧）等也等不好。
    fn brief(&self) -> bool {
        match self {
            Fault::Login(failure) => !failure.needs_user(),
            Fault::Local => true,
            Fault::Refused | Fault::Closed | Fault::After => false,
        }
    }
}

type FailureSlot = Arc<std::sync::Mutex<Fault>>;

/// 这一次怎么连（见 [`AppState::connect_with`]、[`AppState::reconnect_server`]）。
#[derive(Clone, Copy, Default)]
struct How {
    /// 要密码、口令、确认主机密钥时不弹窗
    no_prompt: bool,
    /// 本机的 kuaid 到这台主机现成的那条 ssh 不用，断开重拨
    redial: bool,
    /// 主机的常驻进程被关闭了也拉起来
    start: bool,
}

/// 直接连的服务器 ssh 连不上（超时、连接被拒绝、对方断开，多半是网络抖了一下、电脑刚醒）时，同一次
/// 连接里再试几次，都不行才算连不上。登录被拒绝、主机密钥不对的不再试（见 [`Fault::brief`]）。
const CONNECT_RETRIES: u32 = 5;
/// 每次连接里再试几次；界面测试设 `FR_TEST_RETRIES` 少试几次。
pub fn connect_retries() -> u32 {
    let set = std::env::var("FR_TEST_RETRIES").ok();
    (set.and_then(|count| count.parse().ok())).unwrap_or(CONNECT_RETRIES)
}
/// 每次重试前等多久
const CONNECT_RETRY_GAP: Duration = Duration::from_secs(2);
/// 一次就等了这么久才失败的不再试：多半是登录上以后主机那头卡住了（启动脚本卡在挂死的网络盘上，
/// 等到握手期限 60 秒才结束），再试也一样，五次就是五六分钟。断网时 ssh 10 秒就超时
const CONNECT_RETRY_SLOW: Duration = Duration::from_secs(50);

/// 接连这么多次（每次里已经重试过几回）没连上就不再自己连，等人点「重新连接」
const GIVE_UP: u32 = 2;

/// 后台连接线程报给界面的进度
enum Progress {
    /// 经跳板机的：登录上几台了
    Stage(usize),
    /// 连不上，开始第几次重试（从 1 数）
    Retry(u32),
}

/// 一台服务器的连接状态。
pub enum ConnStatus {
    Idle,
    Connecting,
    Ready(Arc<Connection>),
    Failed(SharedString),
}

/// 一台电脑（重新）连上了，键同 `machines`（本机是 [`crate::machines::LOCAL`]）。断网、睡眠以后
/// 在后台连回来时，它上面停着的仓库标签页、终端听到这个自己接上。
pub struct HostConnected(pub String);

impl EventEmitter<HostConnected> for AppState {}

/// 连上了一台主机，用的是这次在弹窗里输入的密码（`passphrase` 时是私钥口令）：问一下要不要存下来，
/// 以后连接不再问（见 [`AppState::save_typed_secret`]）。键是主机的 id。
pub struct SecretTyped {
    pub id: String,
    pub passphrase: bool,
}

impl EventEmitter<SecretTyped> for AppState {}

pub struct AppState {
    pub settings: Settings,
    conns: HashMap<String, Connecting>,
    /// 经跳板机连接、还在连的：已经登录上几台了（跳板机按顺序算）
    stages: HashMap<String, usize>,
    /// 还在连的：连不上、在第几次重试了（见 [`CONNECT_RETRIES`]）
    retrying: HashMap<String, u32>,
    /// 最近一次连接没成、错在哪一段（见 [`Fault`]）。开始连接时就放进来，后台线程在连接结果出来
    /// 之前写好：等同一个结果的诊断框读到的一定是这一次的
    faults: HashMap<String, FailureSlot>,
    /// 最近一次连接失败的原因，连上、改了设置时去掉。后台重连的那几轮在连的时候主机页照样显示它和
    /// 「诊断…」（原来每轮重试时整个提示框都没了，点不到）
    last_failures: HashMap<String, SharedString>,
    /// 每次连接一个「不要了」的标记（[`Self::drop_conns`] 时立起）：还在连、还在重试的那一次看到它就
    /// 停下，不再按旧的设置连；它报的进度也不再写到同一台的新连接上
    conn_dropped: HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
    /// 过一会儿再存设置的任务（拖动窗口时位置一直在变，不每次都写文件）
    save_later: Option<Task<()>>,
    /// 映射到本机的目录（见 `mapping`）
    pub(crate) mounts: crate::mapping::Mounts,
    /// 各台电脑保存的仓库列表和工作区，这次运行里读到的（见 `machines`）
    pub machines: HashMap<String, Machine>,
    /// 各台电脑那边已经接好的连接：改动经它交过去，改动经它推过来
    pub links: HashMap<String, Arc<Connection>>,
    /// 还没接好就要交的改动（第一次连上时一起交）
    pub(crate) pending: HashMap<String, Vec<fr_core::store::Op>>,
    /// 各台电脑上正在交、还没回话的那几批改动（各一个号，见 `AppState::sending_batch`）。这期间那台
    /// 推过来的那份可能还不含它们，先放在 `held` 里不换上：界面、按主机名单做的事（断开、卸映射）
    /// 不来回跳
    pub(crate) sending: HashMap<String, Vec<u64>>,
    /// 下一批改动的号
    pub(crate) next_batch: u64,
    /// 往本机 kuaid 交界面设置的情况（见 `look_sync.rs`）
    pub(crate) look: crate::look_sync::LookSync,
    /// 见 `sending`：交的这会儿收到的最新一份
    pub(crate) held: HashMap<String, fr_core::store::Store>,
    /// 等某台电脑的改动都交到它那里的，按电脑（见 `AppState::synced`）
    pub(crate) waiters: HashMap<String, Vec<futures::channel::oneshot::Sender<()>>>,
    /// 订阅各台电脑改动的任务；丢弃就不订阅了
    pub(crate) watches: HashMap<String, Task<()>>,
    /// 断开、连不上以后在后台重连的任务（见 `AppState::schedule_reconnect`），连上、不用了就去掉
    pub(crate) reconnects: HashMap<String, Task<()>>,
    /// 从上次连上以后去连了几次，见 [`Self::gave_up`]
    tries: HashMap<String, u32>,
    /// 不再自己连的那几台里，正悄悄试一次的（见 [`Self::try_given_up`]）：界面上照旧写没连上
    hushed: std::collections::HashSet<String>,
    /// 上一次因为窗口回到前台试那几台是什么时候
    pub(crate) given_up_kicked: Option<Instant>,
    /// 上一次因为窗口回到前台马上重连是什么时候（`AppState::retry_now`）
    pub(crate) reconnect_kicked: Option<Instant>,
    /// 本机的标识（`fr_core::store::machine_id`）：启动时读文件，本机的 kuaid 握手时报的为准
    pub(crate) local_machine: Option<String>,
    /// 这次运行里连上的各台电脑握手时报的标识（直接配置的、经别的电脑连的都记）
    pub(crate) machine_ids: HashMap<String, String>,
    /// 预设照哪一次的程序表算的（[`fr_core::program::turn`]）
    pub(crate) programs_turn: u64,
    /// 连上时用的、在弹窗里输入的密码或口令（哪一种、内容），等用户点「保存」（见 [`SecretTyped`]）。
    /// 只在内存里，下次连接这台时换掉；主机改了地址、跳板机就丢掉，不会绑到新地址上
    /// 连接时弹窗里输入的密码、口令（见 `offer_typed_secret`）：哪一种、内容、输入时那种登录
    /// （[`fr_core::secrets::binding_of`]，存的时候核对）
    typed_secrets: HashMap<String, (SecretKind, String, String)>,
    /// 这次运行里并掉的主机（原来的编号 → 现在的），见 [`Self::moved`]
    moved: HashMap<String, String>,
    /// 各台主机上的定时任务和常驻进程的情况（见 `tasks`）
    pub(crate) tasks: crate::task_state::TaskState,
}

impl AppState {
    pub fn new(settings: Settings, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            settings,
            conns: HashMap::new(),
            stages: HashMap::new(),
            retrying: HashMap::new(),
            faults: HashMap::new(),
            last_failures: HashMap::new(),
            conn_dropped: HashMap::new(),
            save_later: None,
            mounts: crate::mapping::Mounts::new(),
            machines: HashMap::new(),
            links: HashMap::new(),
            pending: HashMap::new(),
            sending: HashMap::new(),
            next_batch: 0,
            look: Default::default(),
            held: HashMap::new(),
            waiters: HashMap::new(),
            watches: HashMap::new(),
            reconnects: HashMap::new(),
            tries: HashMap::new(),
            hushed: Default::default(),
            given_up_kicked: None,
            reconnect_kicked: None,
            local_machine: None,
            machine_ids: HashMap::new(),
            programs_turn: 0,
            typed_secrets: HashMap::new(),
            moved: HashMap::new(),
            tasks: crate::task_state::TaskState::default(),
        };
        this.start_machines(cx);
        this
    }

    pub fn server(&self, id: &str) -> Option<&Server> {
        self.settings.server(id)
    }

    /// 主机 `id` 和名单里的哪台认出是同一台、并进去了：现在的编号。
    pub fn moved(&self, id: &str) -> Option<&String> {
        self.moved.get(id).filter(|to| self.server(to).is_some())
    }

    /// 仓库 `entry` 所在的主机并掉了的（[`Self::moved`]），写成现在的。
    pub fn moved_entry(&self, entry: &RepoEntry) -> Option<RepoEntry> {
        let to = self.moved(entry.server.as_deref()?)?.clone();
        Some(RepoEntry {
            server: Some(to),
            path: entry.path.clone(),
        })
    }

    /// 窗口看的主机 `id` 不在了：移除了，或者来源不再列出它。
    pub fn server_gone(&self, id: &str) -> bool {
        id != LOCAL && self.settings.surely_gone(id)
    }

    /// 主机 `id` 依次经过的跳板机的 id 和名字：本机的 kuaid 连它、转发它的端口时替哪台跳板机问的话，
    /// 照这个写明。
    pub(crate) fn host_jumps(&self, id: &str) -> Vec<(String, String)> {
        (self.settings.route(id).iter())
            .map(|jump| (jump.id.clone(), jump.name.clone()))
            .collect()
    }

    /// 请本机的 kuaid 转发主机 `key` 的端口时，途中替哪几台问的话怎么写明：它的名字，依次经过的
    /// 跳板机（id、名字）。经别的主机连的（`sa>sb`）：`sa` 和它的跳板机算途中的。不认得的是 None。
    pub fn forward_names(&self, key: &str) -> Option<(String, Vec<(String, String)>)> {
        match split_relay(key) {
            None => Some((self.server(key)?.name.clone(), self.host_jumps(key))),
            Some((via, _)) => {
                let mut jumps = self.host_jumps(via);
                jumps.push((via.to_string(), self.server(via)?.name.clone()));
                Some((self.machine_name(key).to_string(), jumps))
            }
        }
    }

    /// 连上了：途中用的是弹窗里输入的密码、口令（存着的答得上就不会弹窗，所以输入过就是没存或存的
    /// 不对），而且和这台主机现在的登录方式对得上，就留在内存里，发 [`SecretTyped`] 问要不要存。
    /// 原来重装、凭据被删以后每次启动都要输，弹窗里也没有「记住」。
    fn offer_typed_secret(&mut self, id: &str, conn: &Connection, cx: &mut Context<Self>) {
        let Some((kind, secret)) = conn.typed_secret() else {
            return;
        };
        let Some(server) = self.server(id) else {
            return;
        };
        let kind = match (server.auth, kind) {
            (Auth::Password, fr_core::askpass::PromptKind::Password) => SecretKind::Password,
            (Auth::Key, fr_core::askpass::PromptKind::Passphrase) => SecretKind::Passphrase,
            _ => return,
        };
        let binding = server.binding();
        self.typed_secrets
            .insert(id.to_string(), (kind, secret, binding));
        cx.emit(SecretTyped {
            id: id.to_string(),
            passphrase: kind == SecretKind::Passphrase,
        });
    }

    /// 把连上时输入的密码、口令交给本机的 kuaid 存下（它存进系统的凭据管理器）。主机的登录方式
    /// 这中间改过、和输入的那一种对不上时它不存。
    pub fn save_typed_secret(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some((kind, secret, binding)) = self.typed_secrets.remove(id) else {
            return Task::ready(Err(tr("未找到要保存的密码").to_string()));
        };
        self.set_host_secret(id, secret, Some(kind), Some(binding), cx)
    }

    /// 请本机的 kuaid 存下主机 `id` 登录用的密码或私钥口令。`kind` 给了就和主机现在的登录方式核对；
    /// `binding` 是填的时候那种登录（[`fr_core::secrets::binding_of`]）：之后在别处改了地址、登录方式、
    /// 私钥文件的，它不存。这边刚改的名单先等交到它那里：它只给名单里的主机存。
    pub fn set_host_secret(
        &mut self,
        id: &str,
        secret: String,
        kind: Option<SecretKind>,
        binding: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let (local, synced, id) = (self.connect_local(cx), self.local_synced(), id.to_string());
        cx.background_executor().spawn(async move {
            let local = local.await.map_err(|err| err.to_string())?;
            synced.await;
            let saved = local
                .host_secret_put(fr_core::protocol::HostSecretSet {
                    host: id,
                    secret,
                    kind,
                    binding,
                    keep_usable: false,
                })
                .await;
            saved.map(drop).map_err(|err| format!("{err:#}"))
        })
    }

    /// 请本机的 kuaid 删掉主机 `id` 存着的密码、口令（这次运行里输入过的也不留）。
    pub fn delete_host_secret(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        self.typed_secrets.remove(id);
        let (local, synced, id) = (self.connect_local(cx), self.local_synced(), id.to_string());
        cx.background_executor().spawn(async move {
            let local = local.await.map_err(|err| err.to_string())?;
            synced.await;
            let deleted = local.host_secret_delete(&id).await;
            deleted.map(drop).map_err(|err| format!("{err:#}"))
        })
    }

    /// 主机 `id` 存着的密码、口令原文（问本机的 kuaid）：点了「显示」才读。
    pub fn host_secret_show(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let (local, id) = (self.connect_local(cx), id.to_string());
        cx.background_executor().spawn(async move {
            let local = local.await.map_err(|err| err.to_string())?;
            let shown = local.host_secret_show(&id).await;
            shown.map_err(|err| format!("{err:#}"))
        })
    }

    /// 主机 `id` 的密码、口令存没存、连接时用不用得上（问本机的 kuaid）。
    pub fn host_secret_status(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<fr_core::protocol::HostSecret, String>> {
        let (local, synced, id) = (self.connect_local(cx), self.local_synced(), id.to_string());
        cx.background_executor().spawn(async move {
            let local = local.await.map_err(|err| err.to_string())?;
            synced.await;
            let status = local.host_secret_saved(&id).await;
            status.map_err(|err| format!("{err:#}"))
        })
    }

    /// 正在连接时显示的那句话：经跳板机的写明走到哪一台了。
    pub fn connecting_text(&self, id: &str) -> SharedString {
        // 经服务器连的：跳板机按那台服务器的配置
        if let Some((via, server)) = split_relay(id) {
            let names: Vec<String> = self
                .machines
                .get(via)
                .and_then(|m| m.store.route(server).ok())
                .map(|(_, route)| route.iter().map(|jump| jump.name.clone()).collect())
                .unwrap_or_default();
            let done = self.stages.get(id).copied().unwrap_or(0);
            return match names.get(done) {
                Some(name) => tf!("正在连接跳板机 {name}…", name).into(),
                None => tf!("正在经由 {name} 连接…", name = self.machine_name(via)).into(),
            };
        }
        let route = self.settings.route(id);
        let done = self.stages.get(id).copied().unwrap_or(0);
        // 重试的这一次还没登录上第一台
        if let Some(retry) = self.retrying(id)
            && done == 0
        {
            return tf!(
                "正在重试（{retry}/{total}）…",
                retry,
                total = connect_retries()
            )
            .into();
        }
        match (route.get(done), route.last()) {
            (Some(jump), _) => tf!("正在连接跳板机 {name}…", name = jump.name).into(),
            // 跳板机都登录上了：在连目标服务器；它也登录上以后是启动 kuaid
            (None, Some(last)) if done == route.len() => {
                tf!("正在经由 {name} 连接…", name = last.name).into()
            }
            (None, Some(_)) => tr("正在启动 kuaid…").into(),
            (None, None) => tr("正在连接…").into(),
        }
    }

    /// 正在连的这一次连不上、在第几次重试了（见 [`CONNECT_RETRIES`]）；没在连、没重试的是 None。
    pub fn retrying(&self, id: &str) -> Option<u32> {
        let connecting = matches!(self.status(id), ConnStatus::Connecting);
        connecting.then(|| self.retrying.get(id).copied()).flatten()
    }

    pub fn status(&self, id: &str) -> ConnStatus {
        match self.conns.get(id).map(|c| c.peek()) {
            None => ConnStatus::Idle,
            Some(None) if self.hushed.contains(id) => {
                let why = self.last_failure(id);
                ConnStatus::Failed(why.unwrap_or_else(|| tr("连接失败").into()))
            }
            Some(None) => ConnStatus::Connecting,
            Some(Some(Ok(conn))) if conn.is_alive() => ConnStatus::Ready(conn.clone()),
            Some(Some(Ok(_))) => ConnStatus::Failed(tr("连接已断开").into()),
            Some(Some(Err(err))) => ConnStatus::Failed(err.clone()),
        }
    }

    /// 最近一次连这台失败在登录阶段的哪一步；没失败、登录上以后才失败的是 None。
    pub(crate) fn last_login_failure(&self, id: &str) -> Option<fr_channel::LoginFailure> {
        self.last_fault(id).login().cloned()
    }

    /// 最近一次连这台没成，错在哪一段。连上了的、没连过的没人看（是 [`Fault::After`]）。
    pub(crate) fn last_fault(&self, id: &str) -> Fault {
        let fault = self
            .faults
            .get(id)
            .map(|fault| fault.lock().unwrap().clone());
        fault.unwrap_or_default()
    }

    /// 最近一次连这台没成，等一下再试可能就好（见 [`Fault::brief`]）。
    pub(crate) fn failed_briefly(&self, id: &str) -> bool {
        self.last_fault(id).brief()
    }

    /// 最近一次连这台失败的原因（还在重连时也留着）；连上了、改过设置的是 None。
    pub fn last_failure(&self, id: &str) -> Option<SharedString> {
        self.last_failures.get(id).cloned()
    }

    /// 最近一次连这台是不是没连上（连上以后又断开的不算）。
    pub fn connect_failed(&self, id: &str) -> bool {
        self.hushed.contains(id)
            || matches!(self.conns.get(id).map(|c| c.peek()), Some(Some(Err(_))))
    }

    /// 接连几次没连上这台，不再自己连了（多半是关机了）：等人点「重新连接」。
    pub fn gave_up(&self, id: &str) -> bool {
        id != crate::machines::LOCAL && self.tries.get(id).is_some_and(|n| *n >= GIVE_UP)
    }

    /// 正等着自己再连这台。
    pub fn reconnecting(&self, id: &str) -> bool {
        self.reconnects.contains_key(id)
    }

    /// 没连上的 `id` 还要不要自己接着连。几次都没连上的就停；窗口正看着它、别的主机也都没连着的，多半是
    /// 这台电脑断网了，网回来要能自己接上，不停。
    pub(crate) fn keep_on(&self, id: &str, cx: &App) -> bool {
        if !self.gave_up(id) {
            return true;
        }
        // 不经 ssh 的（容器这类）多半就在这台电脑上，连着也说明不了网是通的
        let far = |key: &str| self.server(key).is_none_or(|server| server.reach.is_none());
        let online = (self.links.iter())
            .any(|(key, conn)| key != crate::machines::LOCAL && far(key) && conn.is_alive());
        !online && crate::hooks::shows_host(id, cx)
    }

    /// 不再自己连的那几台各悄悄试一次：窗口回到前台了，或者别的主机刚连上（网回来了）。
    pub(crate) fn try_given_up(&mut self, cx: &mut Context<Self>) {
        let idle = |key: &&String| {
            matches!(self.conns.get(*key).map(|c| c.peek()), Some(Some(Err(_))))
                && !self.reconnects.contains_key(*key)
        };
        let keys: Vec<String> = (self.tries.keys())
            .filter(|key| self.gave_up(key) && self.worth_retrying(key) && self.keep_trying(key))
            .filter(idle)
            .cloned()
            .collect();
        for key in keys {
            drop(self.connect_with(&key, true, cx));
        }
    }

    /// 连这台电脑上的 kuaid（本机仓库的终端开在它里面）；已经连上或正在连就沿用。和本机仓库的读
    /// 共用一条（[`Connection::shared_local`]）。
    pub fn connect_local(&mut self, cx: &mut Context<Self>) -> Connecting {
        if let Some(existing) = self.conns.get(LOCAL) {
            match existing.peek() {
                None => return existing.clone(),
                Some(Ok(conn)) if conn.is_alive() => return existing.clone(),
                _ => {}
            }
        }
        let slot = FailureSlot::default();
        self.faults.insert(LOCAL.to_string(), slot.clone());
        let connecting = cx
            .background_executor()
            .spawn(async move {
                (Connection::shared_local().await).map_err(|err| {
                    *slot.lock().unwrap() = Fault::of(&err);
                    SharedString::from(format!("{err:#}"))
                })
            })
            .shared();
        self.conns.insert(LOCAL.to_string(), connecting.clone());
        let done = connecting.clone();
        cx.spawn(async move |this, cx| {
            let result = done.await;
            match &result {
                Ok(conn) => log::info!(
                    "Connected to local kuaid in {} ms, {}{}",
                    conn.connect_time.as_millis(),
                    conn.hello.version,
                    if conn.installed { ", installed" } else { "" },
                ),
                Err(err) => log::warn!("Could not connect to local kuaid: {err}"),
            }
            // 本机的仓库列表和工作区经它读写；连不上就直接读写状态文件
            this.update(cx, |this, cx| match result {
                Ok(conn) => {
                    this.learn_machine(LOCAL, &conn.hello.machine, cx);
                    this.machine_connected(LOCAL, conn, cx)
                }
                Err(_) => {
                    this.local_unavailable(cx);
                    this.daemon_unready(LOCAL, cx);
                    // 多半是常驻进程正在换新版：不等人点「重试」，过一会儿自己再连
                    this.schedule_reconnect(LOCAL, cx);
                }
            })
            .ok();
        })
        .detach();
        connecting
    }

    /// 连接服务器；已经连上或正在连就沿用。返回等连接结果的 future。
    /// `id` 可以是经别的电脑连的服务器（`A 的 id>B 的 id`，见 `machines`）：先连那台，再请它的 kuaid 转接。
    pub fn connect(&mut self, id: &str, cx: &mut Context<Self>) -> Connecting {
        self.connect_with(id, false, cx)
    }

    /// 没连过的悄悄连一次：要输密码、确认主机密钥的算连不上（设置里按主机列内容时）。
    pub fn connect_quietly(&mut self, id: &str, cx: &mut Context<Self>) {
        if matches!(self.status(id), ConnStatus::Idle) {
            drop(self.connect_with(id, true, cx));
        }
    }

    /// 没连着就连，正在连的那一次不沿用（多半是后台的重连：不许问人，用的还是原来存着的密码），
    /// 停下重新连；已经连着的不动。表单里刚存了新的密码、口令时用。
    pub fn connect_fresh(&mut self, id: &str, cx: &mut Context<Self>) -> Connecting {
        if !matches!(self.status(id), ConnStatus::Ready(_)) {
            self.drop_conns(|key| key == id, cx);
        }
        self.connect(id, cx)
    }

    /// 同 [`Self::connect`]。`no_prompt`：要密码、口令、确认主机密钥时不弹窗，存着的答不了这一次就算
    /// 连不上（启动时自动连接用）。已经在连的沿用它原来的连法。
    pub(crate) fn connect_with(
        &mut self,
        id: &str,
        no_prompt: bool,
        cx: &mut Context<Self>,
    ) -> Connecting {
        let how = How {
            no_prompt,
            ..How::default()
        };
        self.dial(id, how, cx)
    }

    /// 连主机，它的常驻进程被关闭了就启动（人点了「启动」）。
    pub(crate) fn connect_starting(&mut self, id: &str, cx: &mut Context<Self>) -> Connecting {
        let how = How {
            start: true,
            ..How::default()
        };
        self.dial(id, how, cx)
    }

    /// [`Self::connect_with`]，怎么连见 [`How`]。
    fn dial(&mut self, id: &str, how: How, cx: &mut Context<Self>) -> Connecting {
        if id == LOCAL {
            return self.connect_local(cx);
        }
        // 停用着的不连（经它连的那几台也是）：不记成一次失败，状态还是「已停用」
        if self.server_disabled(id) {
            let refused = Arc::new(std::sync::Mutex::new(Fault::Refused));
            self.faults.insert(id.to_string(), refused);
            return cx
                .background_executor()
                .spawn(async { Err(SharedString::from(tr("主机已停用"))) })
                .shared();
        }
        if let Some(existing) = self.conns.get(id) {
            match existing.peek() {
                None => {
                    let existing = existing.clone();
                    // 正悄悄试着的，人点了：写出来
                    if !how.no_prompt && self.hushed.remove(id) {
                        cx.notify();
                    }
                    return existing;
                }
                Some(Ok(conn)) if conn.is_alive() => return existing.clone(),
                _ => {}
            }
        }
        // 经跳板机的：后台线程每登录上一台报一次；连不上要重试时也报。这边记下来、刷新列表上的那句话
        self.stages.remove(id);
        self.retrying.remove(id);
        match how.no_prompt && self.gave_up(id) {
            true => self.hushed.insert(id.to_string()),
            false => self.hushed.remove(id),
        };
        *self.tries.entry(id.to_string()).or_default() += 1;
        let failure_slot = FailureSlot::default();
        self.faults.insert(id.to_string(), failure_slot.clone());
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Some(old) = self.conn_dropped.insert(id.to_string(), dropped.clone()) {
            old.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let is_dropped = {
            let dropped = dropped.clone();
            move || dropped.load(std::sync::atomic::Ordering::Relaxed)
        };
        let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded::<Progress>();
        let retry_tx = progress_tx.clone();
        let on_stage =
            Arc::new(move |done: usize| drop(progress_tx.unbounded_send(Progress::Stage(done))))
                as fr_channel::StageHandler;
        let stage_id = id.to_string();
        let progress_dropped = is_dropped.clone();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(progress) = progress_rx.next().await {
                // 这次连接不要了（改了、删了主机）：它的进度不写，免得盖掉同一台的新连接
                if progress_dropped() {
                    return;
                }
                let updated = this.update(cx, |this, cx| {
                    match progress {
                        Progress::Stage(done) => {
                            this.stages.insert(stage_id.clone(), done);
                        }
                        // 重试从第一台跳板机连起
                        Progress::Retry(retry) => {
                            this.stages.remove(&stage_id);
                            this.retrying.insert(stage_id.clone(), retry);
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
        // 上一次连接时输入、还没存的密码、口令不留：这一次要是又输入了，连上以后再问要不要存
        self.typed_secrets.remove(id);
        // 都由本机的 kuaid 去连。名单里的主机照它那份名单（地址、登录方式、跳板机、存着的密码都在它
        // 那里），这边刚改的（加了主机、改了地址）先等交到它那里。别的主机名下的（`sa>sb`）由它经
        // 那台转接：先把那台连上（自己在重连、不许问人的，那台也照这样连），怎么连、密码都照那台的
        let relay = split_relay(id).map(|(via, server)| {
            let name = self.machine_name(via).to_string();
            let connecting = self.connect_with(via, how.no_prompt, cx);
            (via.to_string(), server.to_string(), name, connecting)
        });
        let synced = self.local_synced();
        let listed = self.server(id).map(|server| server.name.clone());
        let known = relay.is_some() || listed.is_some();
        let listed_jumps = self.host_jumps(id);
        let slot = failure_slot.clone();
        let executor = cx.background_executor().clone();
        let host = id.to_string();
        let connecting = cx
            .background_executor()
            .spawn(async move {
                if !known {
                    *slot.lock().unwrap() = Fault::Refused;
                    return Err(SharedString::from(tr("未找到主机设置")));
                }
                // 途中替哪几台问的话，弹窗里写明是哪一台
                let (name, jumps) = match relay {
                    None => (listed, listed_jumps),
                    Some((via, server, name, connecting)) => {
                        let conn = connecting.await?;
                        let failed = |err: anyhow::Error| SharedString::from(format!("{err:#}"));
                        // 那台的名单现读一份：要连的这台、它那边要经过的跳板机叫什么
                        let store = conn.state_get().await.map_err(failed)?;
                        let (target, route) = store.route(&server).map_err(failed)?;
                        let beyond = (route.iter())
                            .map(|jump| (format!("{via}>{}", jump.id), jump.name.clone()));
                        let jumps = [(via.clone(), name)].into_iter().chain(beyond).collect();
                        (Some(target.name.clone()), jumps)
                    }
                };
                synced.await;
                let mut options = HostOptions {
                    quiet: how.no_prompt,
                    on_stage: (!jumps.is_empty()).then_some(on_stage),
                    name,
                    jumps,
                    bundle: None,
                    redial: how.redial,
                    start: how.start,
                };
                let mut retry = 0;
                loop {
                    // 等的时候主机被改了、删了：不再按旧的设置连
                    if is_dropped() {
                        return Err(SharedString::from(tr("主机设置已更改，已断开")));
                    }
                    let started = Instant::now();
                    let connected = Connection::connect_host(&host, options.clone());
                    let err = match connected.await {
                        Ok(conn) => return Ok(Arc::new(conn)),
                        Err(err) => err,
                    };
                    // 重拨只管头一次：再试时那条 ssh 已经是新拨的
                    options.redial = false;
                    let fault = Fault::of(&err);
                    // 等一下再试可能就好的才试（见 `Fault::brief`）；一次就卡了很久的也不试
                    let again = retry < connect_retries()
                        && started.elapsed() < CONNECT_RETRY_SLOW
                        && fault.brief();
                    if !again {
                        // 错在哪一段，留给诊断和后台重连
                        *slot.lock().unwrap() = fault;
                        return Err(SharedString::from(format!("{err:#}")));
                    }
                    retry += 1;
                    log::info!("Connection to {host} failed, retry {retry}: {err:#}");
                    drop(retry_tx.unbounded_send(Progress::Retry(retry)));
                    executor.timer(CONNECT_RETRY_GAP).await;
                }
            })
            .shared();
        self.conns.insert(id.to_string(), connecting.clone());
        // 连完刷新界面上的连接状态
        let done = connecting.clone();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            match done.await {
                Ok(conn) => log::info!(
                    "Connected to {} in {} ms, {}{}",
                    conn.destination,
                    conn.connect_time.as_millis(),
                    conn.hello.git,
                    if conn.installed {
                        ", uploaded kuaid"
                    } else {
                        ""
                    }
                ),
                Err(err) => log::warn!("Failed to connect to host {id}: {err}"),
            }
            this.update(cx, |this, cx| {
                // 这会儿又在连了的，是新的那次标的，留着
                if !matches!(this.conns.get(&id).map(|c| c.peek()), Some(None)) {
                    this.hushed.remove(&id);
                }
                // 最近的错误里记一条（诊断用）
                if let Some(Err(err)) = this.conns.get(&id).and_then(|c| c.peek()) {
                    let err = err.clone();
                    // 被关闭了不是出错
                    if !this.daemon_unready(&id, cx) {
                        let name = this.machine_name(&id).to_string();
                        crate::diagnose::record_error(&name, &err);
                        this.last_failures.insert(id.clone(), err);
                    }
                    // 连不上（断网、电脑刚醒、启动时还没网）：过一会儿自己再连，连上以后打开着的仓库、
                    // 终端跟着接上。登录被拒绝这类要人来处理的、几次都没连上的不再试
                    if this.worth_retrying(&id) && this.keep_on(&id, cx) {
                        this.schedule_reconnect(&id, cx);
                    }
                }
                // 连上了：记下它是哪台；这台服务器的映射换到新连接上，设了自动映射的映射上；
                // 订阅它的仓库列表和工作区
                if let Some(Ok(conn)) = this.conns.get(&id).and_then(|c| c.peek()) {
                    let conn = conn.clone();
                    this.last_failures.remove(&id);
                    this.tries.remove(&id);
                    this.offer_typed_secret(&id, &conn, cx);
                    this.learn_machine(&id, &conn.hello.machine, cx);
                    // 浏览器里开着的这台主机上的网页：之后的请求经新连接读
                    crate::web_serve::connected(&id, &Channel::Remote(conn.clone()));
                    // 经别的电脑连的这台认出来就是本机或者已有的一台：不单独列，也不订阅
                    if this.ids().duplicate(&id) {
                        this.note_duplicate(&id, cx);
                    } else {
                        if split_relay(&id).is_none() {
                            this.mappings_connected(&id, &conn, cx);
                        }
                        this.machine_connected(&id, conn, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
        connecting
    }

    /// 仓库所在的通道：本机仓库直接给；服务器上的仓库等连接好。
    pub fn channel_for(
        &mut self,
        server: Option<&str>,
        cx: &mut Context<Self>,
    ) -> LocalBoxFuture<'static, Result<Channel, SharedString>> {
        match server {
            None => futures::future::ready(Ok(Channel::Local)).boxed_local(),
            Some(id) => {
                let connecting = self.connect(id, cx);
                async move { connecting.await.map(Channel::Remote) }.boxed_local()
            }
        }
    }

    /// 加一台主机，返回给它起的 id（`server.id` 传什么都不看）。名单不收（比如选的跳板机刚被别处
    /// 移除了）是 None，原因已经在界面上说了。
    pub fn add_server(&mut self, mut server: Server, cx: &mut Context<Self>) -> Option<String> {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let id = format!("s{millis}");
        server.id = id.clone();
        let op = Op::AddServer {
            server: server.stored(),
        };
        if !self.apply(LOCAL, vec![op], cx) {
            return None;
        }
        // 新加的主机没有旧设置里的仓库要并
        self.settings.merged_servers.push(id.clone());
        self.save();
        Some(id)
    }

    /// 改一台主机（按 `server.id` 找）；它名下登记的仓库都留着。停用、它是哪台电脑、这台电脑为它记
    /// 的（上次打开的目录、映射）不在表单里，`server` 里的这几项不看。名单不收是 None（原因已经在
    /// 界面上说了）；收了返回登录参数（见 [`login_of`]）变没变：变了原来的连接已经断开，下次用的
    /// 时候按新参数连。只动了存着的密码、口令的不算：到主机的那条 ssh 在本机的 kuaid 手里，各个
    /// 前端共用，不为它断开。
    pub fn update_server(&mut self, server: Server, cx: &mut Context<Self>) -> Option<bool> {
        let old = self.server(&server.id)?.clone();
        let reconnect = login_of(&old) != login_of(&server);
        let id = server.id.clone();
        let stored = fr_core::store::Server {
            disabled: old.disabled,
            ..server.stored()
        };
        // 地址、跳板机、登录方式变了要收拾的（断开、卸映射、停端口转发）跟着名单的变化做，
        // 见 `servers_changed`
        if !self.apply(LOCAL, vec![Op::SetServer { server: stored }], cx) {
            return None;
        }
        // 上次打开的目录：初始目录没改就留着，改了就从新的初始目录开始
        if old.start_dir != server.start_dir && old.last_dir.is_some() {
            self.settings
                .edit_host_pref(&id, |prefs| prefs.last_dir = None);
            self.save();
        }
        cx.notify();
        Some(reconnect)
    }

    /// 本机 kuaid 的主机名单有变化——这边改的，或者别处改的（命令行、别的前端）：界面读的那份跟着
    /// 换（[`Settings::set_servers`]），再按变了什么收拾这次运行里跟主机有关的东西。`confirmed`：
    /// 名单是存下了的（kuaid 推来、从文件读的），不是这边刚改、还没存成的。
    pub(crate) fn refresh_servers(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        let Some(local) = self.machines.get(LOCAL) else {
            return;
        };
        let old: Vec<Server> = self.settings.every_server().cloned().collect();
        // 认出是同一台、并掉了的：记在它名下的跟着换
        let store = &local.store;
        let moved: Vec<(String, String)> = (self.settings.servers().iter())
            .filter(|one| store.server(&one.id).is_none())
            .map(|one| (one.id.clone(), store.replica.kept_as(&one.id).to_string()))
            .filter(|(from, to)| from != to && store.server(to).is_some())
            .collect();
        for (from, to) in moved {
            self.settings.rename_server(&from, &to);
            self.moved.insert(from, to);
        }
        // 不是 kuaid 推来的（直接读的状态文件）里没有自动列出的：照原来的
        let found = local.heard && self.settings.set_found(&local.store.found);
        if !self.settings.set_servers(&local.store.servers, confirmed) && !found {
            return;
        }
        self.servers_changed(&old, cx);
        self.save();
        cx.notify();
    }

    /// 主机名单从 `old` 变成了现在这份：
    ///
    /// - 移除了的、到它的路变了的（地址、跳板机改了，或者它要经过的哪台变了）：可能换了一台电脑，
    ///   原来那台的连接、读到的东西都不能接着用（经它连的那几台也是），映射着的断开（盘上打开的文件
    ///   不会再读写到新地址那台的同名文件上）；
    /// - 登录方式、私钥文件、转发 ssh-agent 变了的：断开，下次按新的连；
    /// - 停用了的（或者它要经过的哪台停用了）：断开、不再重连，映射停掉；启用了的马上连。
    ///
    /// 这几种情况下开着的端口转发由本机的 kuaid 停掉（它照名单起的，名单一变就知道）。
    fn servers_changed(&mut self, old: &[Server], cx: &mut Context<Self>) {
        let now: Vec<Server> = self.settings.every_server().cloned().collect();
        let stored = |list: &[Server]| -> Vec<fr_core::store::Server> {
            list.iter().map(Server::stored).collect()
        };
        let find = |list: &'_ [Server], id: &str| list.iter().position(|server| server.id == id);
        let relayed = |id: &str| {
            let (id, prefix) = (id.to_string(), format!("{id}>"));
            move |key: &String| *key == id || key.starts_with(&prefix)
        };
        let mut removed = false;
        for id in crate::machines::changed_routes(&stored(old), &stored(&now)) {
            let Some(was) = find(old, &id).map(|at| &old[at]) else {
                continue;
            };
            self.typed_secrets.remove(&id);
            self.forget_target(&id, true, cx);
            let mappings: Vec<String> = was.mappings.iter().map(|m| m.id.clone()).collect();
            self.unmount_mappings(&mappings, cx).detach();
            if find(&now, &id).is_none() {
                removed = true;
                let gone = relayed(&id);
                self.pending.retain(|key, _| !gone(key));
                self.reconnects.retain(|key, _| !gone(key));
            }
        }
        let off = |list: &[Server], id: &str| {
            find(list, id).is_some_and(|at| list[at].disabled)
                || settings::route(list, id).iter().any(|jump| jump.disabled)
        };
        for server in &now {
            let Some(was) = find(old, &server.id).map(|at| &old[at]) else {
                continue;
            };
            let id = &server.id;
            // 路没变（变了的上面已经断开了），登录方式、私钥文件、转发 ssh-agent 变了
            if login_of(was) != login_of(server) {
                self.drop_conns(|key| key == id, cx);
            }
            match (off(old, id), off(&now, id)) {
                (false, true) => {
                    let gone = relayed(id);
                    self.reconnects.retain(|key, _| !gone(key));
                    // 映射里还没写到主机的数据写完以后才断开连接，不然已经报成功的写入会失败
                    let closing = self.unmount_server(id, cx);
                    let id = id.clone();
                    cx.spawn(async move |this, cx| {
                        closing.await;
                        this.update(cx, |this, cx| {
                            // 等的这会儿又启用了的不断
                            if this.server_disabled(&id) {
                                this.drop_conns(gone, cx);
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
                (true, false) if was.disabled && !server.disabled => drop(self.connect(id, cx)),
                _ => {}
            }
        }
        // 现在用的就是移除了的那台上面的工作区：回到本机
        if removed
            && self.settings.current.machine.is_empty()
            && self.settings.current.id.is_empty()
        {
            let next = self.recent_local();
            self.set_current(next, cx);
        }
    }

    /// 键是 `key` 的电脑换了（改了地址、跳板机，或者删掉了）：原来那台握手时报的标识、读到的仓库
    /// 列表和工作区、接好的连接和订阅都是原来那台的，丢掉，等连上新的那台再来。`and_relayed` 为真时
    /// 经它连的那几台（`key>…`）也一样。原来只清标识，界面照旧显示原来那台的仓库，改动也还交给它。
    pub(crate) fn forget_target(&mut self, key: &str, and_relayed: bool, cx: &mut Context<Self>) {
        let relayed = format!("{key}>");
        let gone = |k: &String| k == key || (and_relayed && k.starts_with(&relayed));
        self.machine_ids.retain(|k, _| !gone(k));
        self.machines.retain(|k, _| !gone(k));
        self.links.retain(|k, _| !gone(k));
        self.watches.retain(|k, _| !gone(k));
        // 正在交给原来那台的改动回来了也不算（见 `sent`）
        self.sending.retain(|k, _| !gone(k));
        self.held.retain(|k, _| !gone(k));
        // 等着交给原来那台的放行（丢掉就放行）
        self.waiters.retain(|k, _| !gone(k));
        self.forget_tasks(gone);
        // 浏览器里打开过的那几台上的网页：旧地址作废，不然读到的是新那台上同一路径的仓库
        crate::web_serve::forget_servers(|server| {
            server == key || (and_relayed && server.starts_with(&relayed))
        });
        // 问到的额度也是原来那台的（会话页左栏底部、转交的菜单）
        crate::quota_state::forget(gone, cx);
        self.drop_conns(gone, cx);
    }

    /// 丢掉键满足 `gone` 的连接，并且断开（[`Connection::close`]）：打开着的仓库、终端手里还拿着
    /// 它的话，原来一直连着原来那台，现在看到断开，按新的设置重连。还在连的，连上以后断开。
    fn drop_conns(&mut self, gone: impl Fn(&String) -> bool, cx: &mut Context<Self>) {
        // 还在连、还在重试的也停下（见 `conn_dropped`）
        for (_, dropped) in self.conn_dropped.extract_if(|key, _| gone(key)) {
            dropped.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // 改了设置：上次按旧设置失败的原因不算数了
        self.last_failures.retain(|key, _| !gone(key));
        self.tries.retain(|key, _| !gone(key));
        self.hushed.retain(|key| !gone(key));
        let keys: Vec<String> = self.conns.keys().filter(|key| gone(key)).cloned().collect();
        for key in keys {
            let Some(connecting) = self.conns.remove(&key) else {
                continue;
            };
            let reason = || tr("主机设置已更改，已断开").to_string();
            match connecting.peek() {
                Some(Ok(conn)) => conn.close(reason()),
                Some(Err(_)) => {}
                None => cx
                    .background_executor()
                    .spawn(async move {
                        if let Ok(conn) = connecting.await {
                            conn.close(reason());
                        }
                    })
                    .detach(),
            }
        }
    }

    /// 这台主机停用着（经别的主机连的看那台）。
    pub fn server_disabled(&self, key: &str) -> bool {
        self.disabled_by(key).is_some()
    }

    /// 让这台主机停用着的是哪台：它自己（经别的主机连的是那台），或者要经过的跳板机里停用的头一台。
    /// 「启用」要发给它。
    pub fn disabled_by(&self, key: &str) -> Option<&Server> {
        let direct = split_relay(key).map_or(key, |(via, _)| via);
        match self.server(direct) {
            Some(server) if server.disabled => Some(server),
            _ => self
                .settings
                .route(direct)
                .into_iter()
                .find(|jump| jump.disabled),
        }
    }

    /// 停用、启用一台主机。停用：断开它和经它连的那几台、映射着的目录，不再重连；配置、仓库列表
    /// 留着，主机上的终端和定时任务照常。启用：马上连。收拾跟着名单的变化做，见 `servers_changed`。
    pub fn set_server_disabled(&mut self, id: &str, disabled: bool, cx: &mut Context<Self>) {
        let set = move |this: &mut Self, id: &str, cx: &mut Context<Self>| {
            // 等映射写完的这会儿配置可能被别处改了：照现在的改
            let Some(server) = this.server(id).filter(|server| server.disabled != disabled) else {
                return;
            };
            let stored = fr_core::store::Server {
                disabled,
                ..server.stored()
            };
            this.apply(LOCAL, vec![Op::SetServer { server: stored }], cx);
        };
        match disabled {
            // 停用：映射里还没写到主机的先写完，再改名单（名单一改，本机的 kuaid 马上撤掉连接）
            true => {
                let id = id.to_string();
                self.drain_then(&id.clone(), cx, move |this, cx| set(this, &id, cx));
            }
            false => set(self, id, cx),
        }
    }

    /// 断开这台（和经它连的那几台）再连：打开着的仓库、终端看到断开，跟着接到新连接上。本机的
    /// kuaid 到它的那条 ssh 也断开重拨（这边断开的只是经它的一条连接，那条 ssh 卡住了的话不重拨
    /// 连上的还是它）；这台电脑上别的前端在这台主机上的连接跟着断一下，各自再连。
    pub fn reconnect_server(&mut self, id: &str, cx: &mut Context<Self>) {
        let relayed = format!("{id}>");
        let gone = |key: &String| key == id || key.starts_with(&relayed);
        self.drop_conns(gone, cx);
        let how = How {
            redial: true,
            ..How::default()
        };
        drop(self.dial(id, how, cx));
        cx.notify();
    }

    /// 从名单里去掉主机；主机上的东西不动。本机工作区里它上面的仓库跟着去掉，用过的它上面的工作区
    /// 不再列出，存着的密码、口令由本机的 kuaid 一并删掉；选它当跳板机的主机改为直接连接。它的连接、
    /// 映射这些的收拾见 `servers_changed`。
    pub fn remove_server(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        // 映射里还没写到主机的先写完，再改名单（同 `set_server_disabled`）
        self.drain_then(&id.clone(), cx, move |this, cx| {
            this.apply(LOCAL, vec![Op::RemoveServer { id }], cx);
        });
    }

    /// 记下在这台主机上「打开仓库」时仓库所在的目录，下次从这里开始浏览。
    pub(crate) fn set_browse_dir(&mut self, server: &str, dir: String, cx: &mut Context<Self>) {
        let known = self.server(server);
        if known.is_some_and(|known| known.last_dir.as_deref() != Some(dir.as_str())) {
            self.settings
                .edit_host_pref(server, |prefs| prefs.last_dir = Some(dir));
            self.save();
            cx.notify();
        }
    }

    /// 改设置里的几项（语言、主题……）并存盘。
    pub fn update_settings(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Settings)) {
        edit(&mut self.settings);
        self.settings.normalize();
        // 终端的设置：开着的终端马上跟着变；对话的「自动继续」
        crate::hooks::settings_changed(&self.settings, cx);
        crate::keymap::sync(&self.settings, cx);
        self.sync_look(cx);
        self.save();
        cx.notify();
    }

    /// 改各块的大小（拖分隔条时一直在变），稍后存盘。
    pub fn edit_layout(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Layout)) {
        let before = self.settings.layout;
        edit(&mut self.settings.layout);
        if self.settings.layout != before {
            self.save_soon(cx);
            cx.notify();
        }
    }

    /// 改会话页记的东西（固定的终端和仓库、收起的工作区），稍后存盘。
    pub fn edit_term_hub(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::settings::TermHub),
    ) {
        let before = self.settings.term_hub.clone();
        edit(&mut self.settings.term_hub);
        if self.settings.term_hub != before {
            self.save_soon(cx);
            cx.notify();
        }
    }

    /// 一台主机的窗口记着的东西（没记过是默认的）。
    pub fn host_view(&self, host: &str) -> crate::settings::HostView {
        self.settings
            .host_views
            .get(host)
            .cloned()
            .unwrap_or_default()
    }

    /// 改一台主机的窗口记着的东西，稍后存盘。
    pub fn edit_host_view(
        &mut self,
        host: &str,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::settings::HostView),
    ) {
        let mut view = self.host_view(host);
        let before = view.clone();
        edit(&mut view);
        if view != before {
            self.settings.host_views.insert(host.to_string(), view);
            self.save_soon(cx);
            cx.notify();
        }
    }

    /// 记下主窗口以外开着的窗口，稍后存盘。
    pub fn set_extra_windows(
        &mut self,
        windows: Vec<crate::settings::SavedWindow>,
        cx: &mut Context<Self>,
    ) {
        if self.settings.windows != windows {
            self.settings.windows = windows;
            self.save_soon(cx);
        }
    }

    /// 主窗口换到另一台主机，稍后存盘。
    pub fn set_window_host(&mut self, host: &str, cx: &mut Context<Self>) {
        if self.settings.host != host {
            self.settings.host = host.to_string();
            self.save_soon(cx);
            cx.notify();
        }
    }

    /// 改一个仓库记的东西（隐藏的分支、最近的提交说明）并存盘。
    pub fn edit_memo(
        &mut self,
        repo: &RepoEntry,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut RepoMemo),
    ) {
        self.settings.edit_memo(repo, edit);
        self.save();
        cx.notify();
    }

    pub(crate) fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.save_later = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(800))
                .await;
            this.update(cx, |this, _| this.save()).ok();
        }));
    }

    /// 记下窗口的位置和大小，稍后存盘。
    pub fn set_window_state(&mut self, state: WindowState, cx: &mut Context<Self>) {
        if self.settings.window == Some(state) {
            return;
        }
        self.settings.window = Some(state);
        self.save_soon(cx);
    }

    /// 存设置。存不了时记日志，在界面上说一声（主窗口收着 [`save_failures`] 弹通知）：原来只写
    /// 日志，设置页上改了照样生效，重启以后全没了，用户不知道。同一个原因连着出只说一次；读设置时
    /// 就出了问题、这次不写的，启动时已经说过了，不再说。
    pub fn save(&self) {
        let Err(err) = settings::save(&self.settings) else {
            return;
        };
        let text = format!("{err:#}");
        if settings::read_only() {
            log::error!("Settings are read-only. Changes were not saved");
            return;
        }
        log::error!("Could not save settings: {}", err.root_cause());
        thread_local! {
            static TOLD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
        }
        if TOLD.with(|told| told.replace(Some(text.clone())).as_deref() == Some(text.as_str())) {
            return;
        }
        if let Some(tx) = SAVE_FAILED.get() {
            let _ = tx.unbounded_send(fr_core::tf!("设置未能保存：{err}", err = text));
        }
    }
}

/// 一台主机怎么连：接入方式、地址、跳板机、登录方式、用的私钥文件、转发 ssh-agent。有一样变了，原来的
/// 连接就不能接着用。用密码登录时留着的私钥文件（换回密钥登录时用）不算。
fn login_of(server: &Server) -> impl PartialEq + '_ {
    (
        server.reach.as_ref(),
        server.destination.as_str(),
        server.jump.as_deref(),
        server.auth,
        server.key_file(),
        server.forward_agent,
    )
}
