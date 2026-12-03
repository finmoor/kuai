//! 主机表单：添加主机页（`host_add`）和「管理此主机 → 连接」（`manager`）用的是同一张（原型见
//! `docs/design/host-pages/design-demos/host-pages-v3.html`）。
//!
//! 主机地址、端口、用户名、密码各占一格；把 `用户名@地址:端口`、`ssh 用户名@地址 -p 端口` 整串粘进主机
//! 地址时拆进各格。登录方式选密码或密钥；跳板机、初始目录、转发 ssh-agent、启动时自动连接收在「高级
//! 选项」里。填了的密码、私钥口令存进系统的凭据管理器（见 `secrets`），不进设置文件。
//!
//! - 添加（[`Mode::Add`]）：「连接」把这台存下来去连，连不上可以改了再连、「仍然保存」，取消就移除
//!   （连得上才算添加）。连到哪一步了由 [`HostForm::step`] 给添加主机页画。
//! - 改已有的（[`Mode::Edit`]）：表单是它现在的设置，改了「保存」「放弃修改」才能点；「测试连接」拿
//!   表单里现在填的逐步登录一次，不保存。

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus};
use crate::secrets::Saved;
use crate::settings::{Auth, Server, Target};
use crate::ui;

/// 选了跳板机以后，主机地址那一格的提示
const HOST_VIA_JUMP: &str = "跳板机能访问到的地址，例如内网 IP";

/// 表单那一栏的宽度
pub const FORM_WIDTH: f32 = 470.;

#[derive(Clone, PartialEq, Eq)]
pub enum Mode {
    /// 添加一台新的
    Add,
    /// 改已有的这一台（id）
    Edit(String),
}

pub enum HostFormEvent {
    /// 添加时：不加了（没存，或者存了又移除了）、存下了但先不看
    Close,
}

/// 添加时走到哪一步了。
pub enum Step {
    Form,
    Connecting(SharedString),
    /// 原因；后台正在重连时还有那一轮的进度
    Failed(SharedString, Option<SharedString>),
    /// kuaid、git 的版本
    Ready(SharedString),
}

/// 保存时对存着的密码、口令做什么。
enum SecretJob {
    /// 不用动
    Keep,
    /// 存下这次填的
    Save(String),
    /// 用户点了「清除」：删掉，钥匙圈锁着就弹框要解锁
    Forget,
    /// 已经不作数了（登录方式、地址、私钥文件改了）：删掉，钥匙圈锁着就算了（留着也不会交错）
    Drop,
}

/// 凭据的存、删按主机排队：同一时刻只做一件，后发起的作废先发起还没做的（旧值不覆盖新值，删了不再被
/// 写回）。
static SECRET_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SECRET_TICKETS: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());

/// 给这台主机的凭据变更领一个号；之后领的号比它大，它就作废。
fn secret_ticket(id: &str) -> u64 {
    let mut tickets = SECRET_TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    match tickets.iter_mut().find(|(at, _)| at == id) {
        Some((_, latest)) => {
            *latest += 1;
            *latest
        }
        None => {
            tickets.push((id.to_string(), 1));
            1
        }
    }
}

fn secret_current(id: &str, ticket: u64) -> bool {
    let tickets = SECRET_TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    tickets
        .iter()
        .find(|(at, _)| at == id)
        .is_none_or(|(_, latest)| *latest == ticket)
}

/// 主机移除、取消添加了：存着的凭据在后台删掉，排在已发起的保存之后，没开始的保存作废。
pub(crate) fn drop_secret(id: &str, cx: &App) {
    let (id, ticket) = (id.to_string(), secret_ticket(id));
    cx.background_executor()
        .spawn(async move {
            let _serial = SECRET_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            if secret_current(&id, ticket) {
                crate::secrets::delete(&id);
            }
        })
        .detach();
}

impl SecretJob {
    /// 做完；出错时是给用户看的那句话。可能要等（见 [`crate::secrets::set`]），在后台线程上跑。
    /// `ticket` 是发起时领的号（[`secret_ticket`]），排到时已经作废的不做。
    fn run(self, server: &Server, ticket: u64) -> Result<(), String> {
        let _serial = SECRET_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        if !secret_current(&server.id, ticket) {
            return Ok(());
        }
        match self {
            Self::Keep => Ok(()),
            Self::Save(secret) => crate::secrets::set(server, &secret)
                .map_err(|err| tf!("密码保存失败：{err}。连接时请重新输入。", err)),
            Self::Forget => crate::secrets::forget(&server.id)
                .map_err(|err| tf!("未能清除保存的密码：{err}", err)),
            Self::Drop => {
                crate::secrets::delete(&server.id);
                Ok(())
            }
        }
    }
}

/// 保存改已有的主机：只把表单里改过的字段（和载入时的 `base` 比）套到现在的设置 `now` 上，没动的字段
/// 保留另一个窗口刚改的值。
fn merge_edit(base: &Server, mine: &Server, now: &Server) -> Server {
    let mut merged = now.clone();
    macro_rules! field {
        ($($f:ident),*) => {$(
            if mine.$f != base.$f {
                merged.$f = mine.$f.clone();
            }
        )*};
    }
    field!(
        name,
        destination,
        forward_agent,
        auth,
        identity_file,
        jump,
        start_dir,
        manual_connect
    );
    merged
}

/// 存着的密码、口令还能不能给改过的设置用：密码只对原来的地址（用户、主机、端口）作数，私钥口令
/// 只对原来的私钥文件作数。
fn same_secret_binding(old: &Server, new: &Server) -> bool {
    match new.auth {
        Auth::Password => new.destination == old.destination,
        Auth::Key => new.identity_file == old.identity_file,
    }
}

/// 粘进主机地址的一整串拆成主机、用户名、端口：`用户名@地址`、`地址:端口`、`ssh://…`，和
/// `ssh 用户名@地址 -p 端口` 这样的整条命令（VPS 控制台里常这样给）。只有主机、拆不出别的，或者认不
/// 出来的（带别的选项、后面跟着命令）返回 None，原样留着。
fn split_pasted(text: &str) -> Option<Target> {
    let text = text.trim();
    let mut port = None;
    let mut destination = text;
    if let Some(args) = text.strip_prefix("ssh ") {
        let mut found = None;
        let mut words = args.split_whitespace();
        while let Some(word) = words.next() {
            match word.strip_prefix("-p") {
                Some("") => port = Some(words.next()?),
                Some(digits) if digits.chars().all(|c| c.is_ascii_digit()) => port = Some(digits),
                _ if word.starts_with('-') || found.is_some() => return None,
                _ => found = Some(word),
            }
        }
        destination = found?;
    }
    if destination.is_empty() || !Target::well_formed(destination) {
        return None;
    }
    let mut target = Target::parse(destination);
    if let Some(port) = port {
        target.port = port.to_string();
    }
    let split = !target.user.is_empty() || !target.port.is_empty() || destination != text;
    (split && !target.host.is_empty() && (target.port.is_empty() || target.port_ok()))
        .then_some(target)
}

/// 「跳板机」下拉里的一项。
#[derive(Clone)]
struct JumpChoice {
    id: String,
    name: SharedString,
    destination: SharedString,
    /// 从本机到这台要先经过的跳板机的名字（它自己也经跳板机连接时才有）
    via: Vec<SharedString>,
}

pub struct HostForm {
    app: Entity<AppState>,
    mode: Mode,
    address: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    name: Entity<InputState>,
    key_file: Entity<InputState>,
    passphrase: Entity<InputState>,
    password: Entity<InputState>,
    start_dir: Entity<InputState>,
    auth: Auth,
    /// 密钥登录时私钥文件、口令两格摆出来了（没指定私钥文件时只有一句「使用默认密钥」）
    key_open: bool,
    /// 跳板机：另一台已配置的主机的 id
    jump: Option<String>,
    forward_agent: bool,
    auto_connect: bool,
    advanced: bool,
    /// 改已有的：载入表单时那台的设置。多窗口里另一个窗口改了以后，保存只套本表单改过的字段
    baseline: Option<Server>,
    /// 每次载入加一：后台读到的存着的凭据状态只认最新一次载入的
    load_gen: u64,
    /// `~/.ssh/config` 里的主机别名，后台读
    ssh_hosts: Vec<String>,
    /// 改已有的：它存着的密码或口令是什么情况
    saved: Saved,
    /// 点了「清除」：存着的密码、口令不要了
    forget: bool,
    /// 没填对时的提示
    problem: Option<SharedString>,
    /// 添加时：已经存下、正在连或者连过的那台
    added: Option<String>,
    /// 主机地址那一格上次有几个字：一下子多出几个字的是粘贴进来的（见 [`split_pasted`]）
    address_len: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostFormEvent> for HostForm {}

impl HostForm {
    pub fn new(
        app: Entity<AppState>,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |masked: bool| cx.new(|cx| InputState::new(window, cx).masked(masked));
        let (address, port, user, name) = (input(false), input(false), input(false), input(false));
        let (key_file, start_dir) = (input(false), input(false));
        let (passphrase, password) = (input(true), input(true));
        let mut subscriptions = vec![cx.observe_in(&app, window, |this, _, window, cx| {
            this.refresh(window, cx);
            cx.notify();
        })];
        // 添加页被换走、窗口关了：没连上的那台不留（连得上才算添加）
        subscriptions.push(cx.on_release(|this, cx| {
            if matches!(this.mode, Mode::Add)
                && !matches!(this.step(cx), Step::Ready(_))
                && let Some(id) = this.added.take()
            {
                this.app.update(cx, |app, cx| app.remove_server(&id, cx));
            }
        }));
        for field in [
            &address,
            &port,
            &user,
            &name,
            &key_file,
            &start_dir,
            &passphrase,
            &password,
        ] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, field, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        this.problem = None;
                        if field.entity_id() == this.address.entity_id() {
                            this.address_changed(window, cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            ));
        }
        // 新加的默认用密码登录（VPS 控制台给的多半是密码），启动时自动连接
        let old = match &mode {
            Mode::Edit(id) => app.read(cx).server(id).cloned().unwrap_or_default(),
            Mode::Add => Server {
                auth: Auth::Password,
                ..Server::default()
            },
        };
        let mut this = Self {
            app,
            mode,
            address,
            port,
            user,
            name,
            key_file,
            passphrase,
            password,
            start_dir,
            auth: old.auth,
            key_open: false,
            jump: None,
            forward_agent: false,
            auto_connect: true,
            advanced: false,
            baseline: None,
            load_gen: 0,
            ssh_hosts: Vec::new(),
            saved: Saved::Absent,
            forget: false,
            problem: None,
            added: None,
            address_len: 0,
            _subscriptions: subscriptions,
        };
        this.load(&old, window, cx);
        let reading = cx
            .background_executor()
            .spawn(async { fr_core::ssh::user_config_hosts() });
        cx.spawn(async move |this, cx| {
            let hosts = reading.await;
            this.update(cx, |this, cx| {
                this.ssh_hosts = hosts;
                cx.notify();
            })
            .ok();
        })
        .detach();
        this
    }

    /// 表单填成 `old` 的样子（打开时、「放弃修改」、保存以后）。
    fn load(&mut self, old: &Server, window: &mut Window, cx: &mut Context<Self>) {
        let editing = matches!(self.mode, Mode::Edit(_));
        self.baseline = editing.then(|| old.clone());
        let target = Target::parse(&old.destination);
        // 钥匙圈在 Linux 上可能要等 D-Bus：后台读，读回来以前按「不知道」处理（保存时留着原值）
        self.saved = match editing {
            true => Saved::Unknown,
            false => Saved::Absent,
        };
        self.load_gen += 1;
        if editing {
            let generation = self.load_gen;
            let (server, shown) = (old.clone(), old.clone());
            let reading = cx
                .background_executor()
                .spawn(async move { crate::secrets::saved_for(&server) });
            cx.spawn_in(window, async move |this, cx| {
                let saved = reading.await;
                this.update_in(cx, |this, window, cx| {
                    if this.load_gen == generation {
                        this.saved = saved;
                        this.set_secret_hints(&shown, window, cx);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        self.auth = old.auth;
        self.jump = old
            .jump
            .clone()
            .filter(|jump| self.app.read(cx).settings.can_jump(&old.id, jump));
        self.forward_agent = old.forward_agent;
        self.auto_connect = !old.manual_connect;
        let key = old.identity_file.clone().unwrap_or_default();
        let start_dir = old.start_dir.clone().unwrap_or_default();
        self.key_open = !key.is_empty();
        // 改一台这几项不是默认值的主机时展开着，免得看不到它设了什么
        self.advanced = editing
            && (self.jump.is_some()
                || !start_dir.is_empty()
                || old.forward_agent
                || old.manual_connect);
        self.forget = false;
        self.problem = None;
        self.address_len = target.host.chars().count();
        // 留空时 ssh 用本机的用户名（~/.ssh/config 里给了的除外）：写出来是谁，免得拿本机的用户名去
        // 登录 VPS 还不知道
        let local_user = fr_core::ssh::local_user();
        let user_hint: SharedString = match local_user.is_empty() {
            true => tr("留空则使用 ssh 默认值").into(),
            false => tf!("留空使用本机用户名 {user}", user = local_user).into(),
        };
        let address_hint = match self.jump.is_some() {
            true => tr(HOST_VIA_JUMP),
            false => tr("主机名、IP 或 ~/.ssh/config 中的别名"),
        };
        let mut set = |input: &Entity<InputState>, value: &str, hint: SharedString| {
            input.update(cx, |state, cx| {
                state.set_placeholder(hint, window, cx);
                state.set_value(value.to_string(), window, cx);
            });
        };
        set(&self.address, &target.host, address_hint.into());
        set(&self.port, &target.port, "22".into());
        set(&self.user, &target.user, user_hint);
        set(&self.name, &old.name, tr("留空使用主机地址").into());
        set(
            &self.key_file,
            &key,
            tr("留空则使用默认密钥和 ssh-agent").into(),
        );
        set(&self.start_dir, &start_dir, tr("留空则为主目录").into());
        drop(set);
        self.set_secret_hints(old, window, cx);
        for field in [&self.passphrase, &self.password] {
            field.update(cx, |state, cx| state.set_value(String::new(), window, cx));
        }
        cx.notify();
    }

    /// 密码、口令两格的提示：存着可用的写「留空保留原值」。
    fn set_secret_hints(&self, old: &Server, window: &mut Window, cx: &mut Context<Self>) {
        let had_secret = self.saved == Saved::Usable;
        let hint = |auth: Auth| -> SharedString {
            match had_secret && auth == old.auth {
                true => tr("留空保留原值"),
                false => tr("留空则在连接时输入"),
            }
            .into()
        };
        for (field, auth) in [
            (&self.passphrase, Auth::Key),
            (&self.password, Auth::Password),
        ] {
            field.update(cx, |state, cx| {
                state.set_placeholder(hint(auth), window, cx)
            });
        }
    }

    /// 设置在别处（另一个窗口）变了：表单没动过就重新载入，动过的保留，保存时只套改过的字段。
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Mode::Edit(id) = &self.mode else {
            return;
        };
        let Some(now) = self.app.read(cx).server(id).cloned() else {
            return;
        };
        let Some(base) = &self.baseline else {
            return;
        };
        if *base != now && !self.differs(base, cx) {
            self.load(&now, window, cx);
        }
    }

    /// 改的是哪台（添加时是已经存下的那台，还没存是空的）。
    fn id(&self) -> String {
        match &self.mode {
            Mode::Edit(id) => id.clone(),
            Mode::Add => self.added.clone().unwrap_or_default(),
        }
    }

    /// 添加时已经存下的那台。
    pub fn added(&self) -> Option<&String> {
        self.added.as_ref()
    }

    pub fn focus_address(&self, window: &mut Window, cx: &mut App) {
        self.address.focus_handle(cx).focus(window, cx);
    }

    /// 主机地址变了：一下子多出几个字的是粘贴进来的，整串的 `用户名@地址:端口` 拆进各格。一个字
    /// 一个字敲的不拆（敲到一半就拆，后面的字会落到错的格里），保存时照样认。
    fn address_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.address.read(cx).value().to_string();
        let count = now.chars().count();
        let pasted = count >= self.address_len + 2;
        self.address_len = count;
        if !pasted {
            return;
        }
        let Some(target) = split_pasted(&now) else {
            return;
        };
        self.address_len = target.host.chars().count();
        let mut set = |input: &Entity<InputState>, value: String| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        };
        set(&self.address, target.host);
        if !target.user.is_empty() {
            set(&self.user, target.user);
        }
        if !target.port.is_empty() {
            set(&self.port, target.port);
        }
    }

    /// 把表单里填的读成一台主机，连同这次填的密码或口令；没填对就是该提示的那句话。`check_files`：
    /// 私钥文件在不在也查（只在要用它的时候查，画界面时不查）。
    fn collect(&self, check_files: bool, cx: &App) -> Result<(Server, String), SharedString> {
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let (host, user, port) = (read(&self.address), read(&self.user), read(&self.port));
        // 主机地址那一格里写了整个 user@host:端口 的也认；单独填了的用户名、端口优先。解释不了的
        // 部分不悄悄丢掉，让用户改
        if !host.trim().is_empty() && !Target::well_formed(&host) {
            return Err(tr("主机地址格式不正确").into());
        }
        let mut target = Target::parse(&host);
        if !user.trim().is_empty() {
            target.user = user.trim().to_string();
        }
        if !port.trim().is_empty() {
            target.port = port.trim().to_string();
        }
        if target.host.is_empty() {
            return Err(tr("请填写主机").into());
        }
        if !target.port.is_empty() && !target.port_ok() {
            return Err(tr("端口须为 1～65535 的整数").into());
        }
        let key = read(&self.key_file).trim().to_string();
        if check_files && self.auth == Auth::Key && !key.is_empty() {
            if key.to_lowercase().ends_with(".pub") {
                return Err(tr("请选择无 .pub 后缀的私钥文件").into());
            }
            // ~ 开头的由 ssh 自己展开，这里不查
            if !key.starts_with('~') && !std::path::Path::new(&key).is_file() {
                return Err(tr("未找到私钥文件").into());
            }
        }
        // 密码原样用，不去掉两头的空格
        let secret = match self.auth {
            Auth::Key => read(&self.passphrase),
            Auth::Password => read(&self.password),
        };
        let name = match read(&self.name).trim() {
            // 不是默认端口的带上端口：同一个地址上的几台分得开
            "" if !target.port.is_empty() && target.port != "22" => {
                format!("{}:{}", target.host, target.port)
            }
            "" => target.host.clone(),
            name => name.to_string(),
        };
        let start_dir = read(&self.start_dir).trim().to_string();
        let server = Server {
            id: self.id(),
            name,
            destination: target.compose(),
            forward_agent: self.forward_agent,
            auth: self.auth,
            // 换成密码登录时填过的私钥文件留着，换回来还在
            identity_file: (!key.is_empty()).then_some(key),
            jump: self.jump.clone(),
            start_dir: (!start_dir.is_empty()).then_some(start_dir),
            manual_connect: !self.auto_connect,
            // 上次打开的目录、映射、停用、它是哪台电脑不在这张表单里，`update_server` 留着原来的
            ..Server::default()
        };
        Ok((server, secret))
    }

    /// 同 [`Self::collect`]，没填对时把提示写到表单上。
    fn collect_or_show(&mut self, cx: &mut Context<Self>) -> Option<(Server, String)> {
        match self.collect(true, cx) {
            Ok(read) => {
                self.problem = None;
                Some(read)
            }
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                None
            }
        }
    }

    /// 改已有的：表单和存着的设置不一样了。
    pub fn dirty(&self, cx: &App) -> bool {
        let Mode::Edit(id) = &self.mode else {
            return false;
        };
        let Some(old) = self.app.read(cx).server(id) else {
            return false;
        };
        self.differs(old, cx)
    }

    /// 表单和 `old` 不一样（密码、口令填了或点了清除也算）。
    fn differs(&self, old: &Server, cx: &App) -> bool {
        if self.forget {
            return true;
        }
        match self.collect(false, cx) {
            Err(_) => true,
            Ok((new, secret)) => {
                !secret.is_empty()
                    || new.name != old.name
                    || new.destination != old.destination
                    || new.forward_agent != old.forward_agent
                    || new.auth != old.auth
                    || new.identity_file != old.identity_file
                    || new.jump != old.jump
                    || new.start_dir != old.start_dir
                    || new.manual_connect != old.manual_connect
            }
        }
    }

    /// 回车：添加时是「连接」，改已有的是「保存」。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Add => self.connect(cx),
            Mode::Edit(_) if self.dirty(cx) => self.save(window, cx),
            Mode::Edit(_) => {}
        }
    }

    // ---- 添加 ----

    /// 走到哪一步了。
    pub fn step(&self, cx: &App) -> Step {
        let Some(id) = &self.added else {
            return Step::Form;
        };
        let app = self.app.read(cx);
        match app.status(id) {
            // 没连上以后后台会一轮轮重连：失败的原因一直留着（不然只在两轮之间闪一下），旁边写正在重试
            ConnStatus::Idle | ConnStatus::Connecting => match app.last_failure(id) {
                Some(err) => Step::Failed(err, Some(app.connecting_text(id))),
                None => Step::Connecting(app.connecting_text(id)),
            },
            ConnStatus::Ready(conn) => Step::Ready(
                tf!(
                    "kuaid {version} · git {git}",
                    version = conn.hello.version,
                    git = conn.hello.git.trim_start_matches("git version ")
                )
                .into(),
            ),
            ConnStatus::Failed(err) => Step::Failed(err, None),
        }
    }

    /// 「连接」：第一次把这台存下来去连；连不上以后改了再点，是照新填的更新了再连。
    fn connect(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step(cx), Step::Connecting(_) | Step::Ready(_)) {
            return;
        }
        let Some((mut server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        let again = self.added.is_some();
        let id = match self.added.clone() {
            Some(id) => {
                server.id = id.clone();
                self.app.update(cx, |app, cx| {
                    app.update_server(server.clone(), true, cx);
                });
                id
            }
            None => {
                let id = self
                    .app
                    .update(cx, |app, cx| app.add_server(server.clone(), cx));
                server.id = id.clone();
                self.added = Some(id.clone());
                id
            }
        };
        // 密码、口令先存进系统的凭据管理器（可能要等用户解锁钥匙圈，在后台做），存完再连：连接时读它。
        // 上一次填的这次清空了：存着的那份不要了
        let job = match (secret.is_empty(), again) {
            (false, _) => SecretJob::Save(secret),
            (true, true) => SecretJob::Drop,
            (true, false) => SecretJob::Keep,
        };
        let app = self.app.clone();
        let ticket = secret_ticket(&id);
        let saving = cx
            .background_executor()
            .spawn(async move { job.run(&server, ticket) });
        cx.spawn(async move |this, cx| {
            let failed = saving.await.err();
            this.update(cx, |this, cx| {
                if let Some(text) = failed {
                    this.problem = Some(text.into());
                }
                app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 「取消」：已经存下的移除（连得上才算添加）。
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.added.take() {
            // 删凭据在 remove_server 里排队做（保存还在后台时排在它后面）
            self.app.update(cx, |app, cx| app.remove_server(&id, cx));
        }
        cx.emit(HostFormEvent::Close);
    }

    /// 关掉添加主机页（标签上的 ×、Ctrl+W）：连上了的留着，没连上的同「取消」。
    pub fn close(&mut self, cx: &mut Context<Self>) {
        match self.step(cx) {
            Step::Ready(_) => cx.emit(HostFormEvent::Close),
            _ => self.cancel(cx),
        }
    }

    // ---- 改已有的 ----

    /// 「保存」。
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Mode::Edit(id) = self.mode.clone() else {
            return;
        };
        let Some(old) = self.app.read(cx).server(&id).cloned() else {
            return;
        };
        let Some((server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        // 另一个窗口改过的字段不被这张旧表单盖回去
        let server = match &self.baseline {
            Some(base) => merge_edit(base, &server, &old),
            None => server,
        };
        let auth = server.auth;
        // 存着的密码、口令：填了新的就换；没填、登录方式没变、也没点清除，就留着（钥匙圈锁着读不出来
        // 的也留着）。密码只对原来的地址作数，口令只对原来的私钥文件作数：改了就不留，不然旧密码会
        // 自动交给新地址；存着的对不上现在这种登录的（见 secrets::binding）也删掉
        let had_secret = self.saved == Saved::Usable;
        let bound = same_secret_binding(&old, &server);
        let keep = matches!(self.saved, Saved::Usable | Saved::Unknown)
            && auth == old.auth
            && bound
            && !self.forget;
        let secret_changed = !secret.is_empty() || (had_secret && !keep);
        let unbound = had_secret && secret.is_empty() && auth == old.auth && !bound;
        let job = if !secret.is_empty() {
            SecretJob::Save(secret)
        } else if self.forget {
            SecretJob::Forget
        } else if self.saved != Saved::Absent && !keep {
            SecretJob::Drop
        } else {
            SecretJob::Keep
        };
        let forgot = self.forget;
        let stored = server.clone();
        let reconnect = self
            .app
            .update(cx, |app, cx| app.update_server(server, secret_changed, cx));
        // 存、删可能要等（Linux 上钥匙圈锁着、还没有时弹系统的框等用户），放到后台做，不卡界面；做完
        // 再连，连接时要读存着的
        let ticket = secret_ticket(&id);
        let done = cx
            .background_executor()
            .spawn(async move { job.run(&stored, ticket) });
        let app = self.app.clone();
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            this.update_in(cx, |this, window, cx| {
                match done {
                    Err(text) => {
                        window.push_notification(Notification::error(text).autohide(false), cx)
                    }
                    Ok(()) if unbound && !forgot => {
                        let text = match auth {
                            Auth::Password => tr("地址已修改，保存的密码已清除。"),
                            Auth::Key => tr("私钥文件已修改，保存的口令已清除。"),
                        };
                        window.push_notification(Notification::info(text), cx);
                    }
                    Ok(()) => {}
                }
                if reconnect {
                    // 马上开始连接，结果写在右边
                    app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                    window.push_notification(
                        Notification::info(tr("重新打开仓库后，新设置生效。")),
                        cx,
                    );
                }
                // 表单回到存好的样子（存着的密码、口令重新看一遍）
                if let Some(now) = app.read(cx).server(&id).cloned() {
                    this.load(&now, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 「放弃修改」：回到存着的设置。
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Mode::Edit(id) = &self.mode
            && let Some(old) = self.app.read(cx).server(id).cloned()
        {
            self.load(&old, window, cx);
        }
    }

    /// 「测试连接」：拿表单里现在填的打开诊断对话框，逐步登录一次，不保存。密码、口令用这次填的；
    /// 没填、存着的又还作数就用存着的；都没有就照常弹窗问。跳板机照它们自己存着的设置登录。
    fn test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Mode::Edit(id) = self.mode.clone() else {
            return;
        };
        let Some(old) = self.app.read(cx).server(&id).cloned() else {
            return;
        };
        let Some((server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        let bound = same_secret_binding(&old, &server);
        let keep = self.saved == Saved::Usable && server.auth == old.auth && bound && !self.forget;
        let mut options = crate::app_state::connect_options(&server);
        options.forward_agent = false;
        options.secret = match secret.is_empty() {
            false => Some(secret),
            true => options.secret.filter(|_| keep),
        };
        // 依次经过的跳板机：连接选项，和对话框里显示的名字、地址
        let jumps: Vec<(String, String)> = {
            let settings = &self.app.read(cx).settings;
            let last = server.jump.as_deref().and_then(|id| settings.server(id));
            let before = last.map(|jump| settings.route(&jump.id));
            let route: Vec<&Server> = before.into_iter().flatten().chain(last).collect();
            options.jumps = route
                .iter()
                .map(|jump| crate::app_state::jump_options(jump))
                .collect();
            route
                .iter()
                .map(|jump| (jump.name.clone(), jump.destination.clone()))
                .collect()
        };
        crate::diagnose::Diagnose::open_form(self.app.clone(), &server, jumps, options, window, cx);
    }

    // ---- 画 ----

    /// 选一个私钥文件，填进那一格。
    fn pick_key_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择私钥文件").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path = path.to_string_lossy().into_owned();
            this.update_in(cx, |this, window, cx| {
                this.key_file
                    .update(cx, |state, cx| state.set_value(path, window, cx));
            })
            .ok();
        })
        .detach();
    }

    /// 选一台当跳板机（None 是直接连接）：记下来，主机地址那一格的提示跟着换。
    fn pick_jump(&mut self, to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match to.is_some() {
            true => tr(HOST_VIA_JUMP),
            false => tr("主机名、IP 或 ~/.ssh/config 中的别名"),
        };
        self.address
            .update(cx, |state, cx| state.set_placeholder(hint, window, cx));
        self.jump = to;
        cx.notify();
    }

    /// 点「清除」：存着的密码、口令不要了（保存时删）。
    fn forget_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget = true;
        let input = match self.auth {
            Auth::Key => self.passphrase.clone(),
            Auth::Password => self.password.clone(),
        };
        input.update(cx, |state, cx| {
            state.set_placeholder(tr("留空则在连接时输入"), window, cx)
        });
        cx.notify();
    }

    /// 一格：上面是名字（右边可以带个小按钮），下面是填的地方。
    fn field(
        label: &'static str,
        aside: Option<AnyElement>,
        body: impl IntoElement,
        cx: &App,
    ) -> Div {
        v_flex()
            .gap(px(5.))
            .child(
                h_flex()
                    .h(px(20.))
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                    .children(aside),
            )
            .child(body)
    }

    fn segment(&self, label: &'static str, auth: Auth, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let on = self.auth == auth;
        div()
            .id(label)
            .px(px(14.))
            .h(px(26.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .text_sm()
            .cursor_pointer()
            .when(on, |seg| seg.bg(theme.background).shadow_sm())
            .when(!on, |seg| seg.text_color(theme.muted_foreground))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.auth = auth;
                cx.notify();
            }))
    }

    /// 密码、口令那一格；存着的可以点「清除」。
    fn secret_field(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        old_auth: Option<Auth>,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = self.saved == Saved::Usable && old_auth == Some(self.auth) && !self.forget;
        let clear = shown.then(|| {
            Button::new("forget-secret")
                .ghost()
                .xsmall()
                .label(tr("清除"))
                .on_click(cx.listener(|this, _, window, cx| this.forget_secret(window, cx)))
                .into_any_element()
        });
        Self::field(label, clear, Input::new(input).mask_toggle(), cx)
    }

    /// 能选作跳板机的：别的已配置的主机，而且不经这台连接（不然绕圈）。
    fn jump_choices(&self, cx: &App) -> Vec<JumpChoice> {
        let settings = &self.app.read(cx).settings;
        let id = self.id();
        settings
            .servers
            .iter()
            .filter(|server| settings.can_jump(&id, &server.id))
            // 停用的主机不能新选作跳板机（已经选着的照列，免得下拉里找不到）
            .filter(|server| !server.disabled || self.jump.as_deref() == Some(server.id.as_str()))
            .map(|server| JumpChoice {
                id: server.id.clone(),
                name: server.name.clone().into(),
                destination: server.destination.clone().into(),
                via: settings
                    .route(&server.id)
                    .iter()
                    .map(|jump| jump.name.clone().into())
                    .collect(),
            })
            .collect()
    }

    /// 「高级选项」里面：跳板机（选了就画出要经过的几台）、初始目录、转发 ssh-agent、启动时自动连接。
    fn render_advanced(&self, choices: &[JumpChoice], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, accent, chip_bg) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.secondary,
        );
        let chosen = self
            .jump
            .as_deref()
            .and_then(|id| choices.iter().find(|choice| choice.id == id))
            .cloned();
        let shown = match &chosen {
            Some(choice) => h_flex()
                .gap_2()
                .min_w_0()
                .child(div().flex_none().child(choice.name.clone()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(crate::fonts::mono())
                        .text_xs()
                        .text_color(muted)
                        .child(choice.destination.clone()),
                ),
            None => h_flex().child(tr("直接连接")),
        };
        let this = cx.entity().downgrade();
        let (menu_choices, jump_now) = (choices.to_vec(), self.jump.clone());
        let jump_field = Self::field(
            tr("跳板机"),
            None,
            Button::new("jump")
                .outline()
                .w_full()
                .child(shown)
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, cx| {
                    let muted = cx.theme().muted_foreground;
                    let pick = |to: Option<String>| {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            let to = to.clone();
                            this.update(cx, |this, cx| this.pick_jump(to, window, cx))
                                .ok();
                        }
                    };
                    let mut menu = menu.min_w(px(440.)).item(
                        PopupMenuItem::new(tr("直接连接"))
                            .checked(jump_now.is_none())
                            .on_click(pick(None)),
                    );
                    if menu_choices.is_empty() {
                        return menu.separator().label(tr("暂无可选主机"));
                    }
                    menu = menu.separator().label(tr("已配置主机"));
                    for choice in &menu_choices {
                        let (name, destination) = (choice.name.clone(), choice.destination.clone());
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                h_flex().gap_3().child(name.clone()).child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_xs()
                                        .text_color(muted)
                                        .child(destination.clone()),
                                )
                            })
                            .checked(jump_now.as_deref() == Some(&choice.id))
                            .on_click(pick(Some(choice.id.clone()))),
                        );
                    }
                    menu
                }),
            cx,
        );
        // 选了跳板机：把从本机到目标要经过的几台画出来
        let route_line = chosen.as_ref().map(|choice| {
            let typed = Target::parse(self.address.read(cx).value().as_ref()).host;
            let target: SharedString = match typed.is_empty() {
                true => tr("目标主机").into(),
                false => typed.into(),
            };
            let mut stops: Vec<(SharedString, bool)> = vec![(tr("本机").into(), false)];
            stops.extend(choice.via.iter().cloned().map(|name| (name, false)));
            stops.push((choice.name.clone(), false));
            stops.push((target, true));
            let mut line = h_flex()
                .flex_wrap()
                .gap(px(6.))
                .child(div().text_xs().text_color(muted).child(tr("连接路径")));
            for (index, (name, last)) in stops.into_iter().enumerate() {
                if index > 0 {
                    line = line.child(ui::icon_small(IconName::ArrowRight).text_color(muted));
                }
                line = line.child(
                    div()
                        .px(px(8.))
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .rounded(px(11.))
                        .text_xs()
                        .max_w(px(200.))
                        .truncate()
                        .map(|chip| match last {
                            true => chip.bg(accent.opacity(0.16)).text_color(accent),
                            false => chip.bg(chip_bg),
                        })
                        .child(name),
                );
            }
            v_flex().gap(px(6.)).child(line).child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("跳板机上不安装 kuaid。")),
            )
        });
        v_flex()
            .gap(px(12.))
            .p(px(14.))
            .rounded(px(9.))
            .border_1()
            .border_color(border)
            .child(v_flex().gap_2().child(jump_field).children(route_line))
            .child(Self::field(
                tr("初始目录"),
                None,
                Input::new(&self.start_dir),
                cx,
            ))
            .child(
                Checkbox::new("forward-agent")
                    .label(tr("转发本机 ssh-agent（仅限受信任的主机）"))
                    .checked(self.forward_agent)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.forward_agent = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("auto-connect")
                    .label(tr("启动时自动连接"))
                    .checked(self.auto_connect)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.auto_connect = *checked;
                        cx.notify();
                    })),
            )
    }

    /// 下面一排按钮。添加：连接（没连上以后是重新连接）、取消，没连上时还有「仍然保存」；连上了
    /// 不要这一排（去处在右边）。改已有的：保存、放弃修改（改了才能点）、测试连接。
    fn render_buttons(&self, cx: &mut Context<Self>) -> Option<Div> {
        let row = h_flex().gap(px(8.)).pt(px(4.));
        if matches!(self.mode, Mode::Edit(_)) {
            let dirty = self.dirty(cx);
            return Some(
                row.child(
                    Button::new("host-save")
                        .primary()
                        .label(tr("保存"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                )
                .child(
                    Button::new("host-revert")
                        .label(tr("放弃修改"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
                )
                .child(div().flex_1())
                .child(
                    Button::new("host-test")
                        .ghost()
                        .label(tr("测试连接"))
                        .on_click(cx.listener(|this, _, window, cx| this.test(window, cx))),
                ),
            );
        }
        let step = self.step(cx);
        let (busy, failed) = (
            matches!(step, Step::Connecting(_)),
            matches!(step, Step::Failed(..)),
        );
        if matches!(step, Step::Ready(_)) {
            return None;
        }
        Some(
            row.child(
                Button::new("add-connect")
                    .primary()
                    .label(match failed {
                        true => tr("重新连接"),
                        false => tr("连接"),
                    })
                    .loading(busy)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
            .child(
                Button::new("add-cancel")
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .child(div().flex_1())
            .when(failed, |row| {
                row.child(
                    Button::new("add-keep")
                        .ghost()
                        .label(tr("仍然保存"))
                        .tooltip(tr("保存此主机，稍后连接"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(HostFormEvent::Close))),
                )
            }),
        )
    }
}

impl Render for HostForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, primary, secondary, danger) = (
            theme.muted_foreground,
            theme.primary,
            theme.secondary,
            theme.danger,
        );
        // 改已有的：它原来的登录方式（存着的密码、口令是给它的）
        let old_auth = match &self.mode {
            Mode::Edit(id) => self.app.read(cx).server(id).map(|server| server.auth),
            Mode::Add => None,
        };
        // ~/.ssh/config 里有配好的主机：可以直接选一个；没有就写一句 VPS 控制台里哪一项填在这里
        let hosts = self.ssh_hosts.clone();
        let address_aside = match hosts.is_empty() {
            true => div()
                .text_xs()
                .text_color(muted)
                .child(tr("VPS 控制台中的公网 IP"))
                .into_any_element(),
            false => {
                let address = self.address.clone();
                Button::new("ssh-config-hosts")
                    .ghost()
                    .xsmall()
                    .icon(ui::icon_small(IconName::ChevronDown))
                    .label(tr("选择 ~/.ssh/config 中的主机"))
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.max_h(px(360.)).scrollable(true);
                        for name in &hosts {
                            let (name, address) = (name.clone(), address.clone());
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, window, cx| {
                                    let name = name.clone();
                                    address
                                        .update(cx, |state, cx| state.set_value(name, window, cx));
                                },
                            ));
                        }
                        menu
                    })
                    .into_any_element()
            }
        };
        let auth = h_flex()
            .p(px(2.))
            .rounded(px(7.))
            .bg(secondary)
            .child(self.segment(tr("密码"), Auth::Password, cx))
            .child(self.segment(tr("密钥"), Auth::Key, cx));
        let key_empty = self.key_file.read(cx).value().trim().is_empty();
        let secret: AnyElement = match self.auth {
            Auth::Password => self
                .secret_field(tr("密码"), &self.password, old_auth, cx)
                .into_any_element(),
            // 没指定私钥文件：一句话，点了才摆出私钥文件、口令两格
            Auth::Key if !self.key_open && key_empty => h_flex()
                .gap(px(6.))
                .text_xs()
                .text_color(muted)
                .child(tr("使用默认密钥和 ssh-agent。"))
                .child(
                    div()
                        .id("key-open")
                        .text_color(primary)
                        .cursor_pointer()
                        .child(tr("指定私钥文件…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.key_open = true;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            Auth::Key => v_flex()
                .gap(px(14.))
                .child(Self::field(
                    tr("私钥文件"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.key_file)))
                        .child(Button::new("browse").label(tr("浏览…")).on_click(
                            cx.listener(|this, _, window, cx| this.pick_key_file(window, cx)),
                        )),
                    cx,
                ))
                .child(self.secret_field(tr("私钥口令"), &self.passphrase, old_auth, cx))
                .into_any_element(),
        };
        // 填密码、口令的格子摆着时，下面写一句存在哪里
        let stored = (self.auth == Auth::Password || self.key_open || !key_empty).then(|| {
            div()
                .mt(px(-6.))
                .text_xs()
                .text_color(muted)
                .child(match cfg!(windows) {
                    true => tr("密码和私钥口令存入 Windows 凭据管理器。"),
                    false => tr("密码和私钥口令存入系统钥匙圈。"),
                })
        });
        // 高级选项：收着时在那一行上写出改过的几项
        let choices = self.jump_choices(cx);
        let summary: Option<SharedString> = {
            let mut parts: Vec<String> = Vec::new();
            if let Some(choice) = self
                .jump
                .as_deref()
                .and_then(|id| choices.iter().find(|choice| choice.id == id))
            {
                parts.push(tf!("经 {name}", name = choice.name));
            }
            let dir = self.start_dir.read(cx).value().trim().to_string();
            if !dir.is_empty() {
                parts.push(tf!("初始目录 {dir}", dir));
            }
            if self.forward_agent {
                parts.push(tr("转发 ssh-agent").to_string());
            }
            if !self.auto_connect {
                parts.push(tr("启动时不自动连接").to_string());
            }
            (!parts.is_empty()).then(|| parts.join(tr("，")).into())
        };
        let advanced_toggle = h_flex()
            .gap_2()
            // 按钮自己有内边距：往左挪一点，字和上面各格的标题对齐
            .ml(px(-8.))
            .child(
                Button::new("advanced")
                    .ghost()
                    .small()
                    .icon(ui::icon(match self.advanced {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    }))
                    .label(tr("高级选项"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .when(!self.advanced, |row| {
                row.children(summary.map(|summary| {
                    ui::clipped("advanced-summary", summary)
                        .flex_1()
                        .text_xs()
                        .text_color(primary)
                }))
            });
        let advanced = self.advanced.then(|| self.render_advanced(&choices, cx));
        let buttons = self.render_buttons(cx);
        v_flex()
            .w(px(FORM_WIDTH))
            .flex_none()
            .gap(px(14.))
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(div().flex_1().min_w_0().child(Self::field(
                        tr("主机地址"),
                        Some(address_aside),
                        Input::new(&self.address),
                        cx,
                    )))
                    .child(div().w(px(96.)).flex_none().child(Self::field(
                        tr("端口"),
                        None,
                        Input::new(&self.port),
                        cx,
                    ))),
            )
            .child(Self::field(tr("用户名"), None, Input::new(&self.user), cx))
            .child(Self::field(tr("登录方式"), None, h_flex().child(auth), cx))
            .child(secret)
            .children(stored)
            .child(Self::field(tr("名称"), None, Input::new(&self.name), cx))
            .child(advanced_toggle)
            .children(advanced)
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .children(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::{merge_edit, split_pasted};
    use crate::settings::Server;

    #[test]
    fn 保存只套表单改过的字段() {
        let base = Server {
            id: "a".into(),
            name: "旧名".into(),
            destination: "old.test".into(),
            ..Server::default()
        };
        // 另一个窗口把地址改成了 new.test
        let now = Server {
            destination: "new.test".into(),
            ..base.clone()
        };
        // 本表单只改了名字
        let mine = Server {
            name: "新名".into(),
            ..base.clone()
        };
        let merged = merge_edit(&base, &mine, &now);
        assert_eq!(merged.name, "新名");
        assert_eq!(merged.destination, "new.test");
        // 本表单也改了地址：以表单为准
        let mine = Server {
            destination: "mine.test".into(),
            ..base.clone()
        };
        assert_eq!(merge_edit(&base, &mine, &now).destination, "mine.test");
    }

    fn split(text: &str) -> Option<(String, String, String)> {
        split_pasted(text).map(|target| (target.host, target.user, target.port))
    }

    fn parts(host: &str, user: &str, port: &str) -> Option<(String, String, String)> {
        Some((host.to_string(), user.to_string(), port.to_string()))
    }

    #[test]
    fn 粘进来的整串拆成主机_用户名_端口() {
        assert_eq!(split("dev@192.0.2.10"), parts("192.0.2.10", "dev", ""));
        assert_eq!(
            split("dev@192.0.2.10:2222"),
            parts("192.0.2.10", "dev", "2222")
        );
        assert_eq!(split("192.0.2.10:2222"), parts("192.0.2.10", "", "2222"));
        assert_eq!(
            split("ssh://dev@example.test:2222"),
            parts("example.test", "dev", "2222")
        );
        assert_eq!(
            split("ssh root@192.0.2.10 -p 2222"),
            parts("192.0.2.10", "root", "2222")
        );
        assert_eq!(
            split("ssh -p2222 root@192.0.2.10"),
            parts("192.0.2.10", "root", "2222")
        );
        assert_eq!(
            split(" ssh root@192.0.2.10 "),
            parts("192.0.2.10", "root", "")
        );
        assert_eq!(
            split("[2001:db8::1]:2222"),
            parts("2001:db8::1", "", "2222")
        );
    }

    #[test]
    fn 只有主机_认不出来的原样留着() {
        assert_eq!(split("192.0.2.10"), None);
        assert_eq!(split("example.test"), None);
        assert_eq!(split("2001:db8::1"), None);
        // 带别的选项、后面跟着命令的不拆
        assert_eq!(split("ssh -i key root@192.0.2.10"), None);
        assert_eq!(split("ssh root@192.0.2.10 uptime"), None);
        assert_eq!(split("ssh -p"), None);
        assert_eq!(split("dev@"), None);
        assert_eq!(split("dev@host:99999"), None);
    }
}
