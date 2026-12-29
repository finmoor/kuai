//! 诊断（原型见 `docs/design/reliability/` 的「诊断」）。
//!
//! - 仓库页连不上主机时，「重试」旁边的「诊断…」打开 [`Diagnose`]：逐步检查本机的 ssh、本机的
//!   kuaid（主机由它去连）、各台跳板机、登录、主机上的 kuaid 和 git、映射用的 WinFsp，哪一步失败就
//!   停在哪，后面写「未检查」。连接走的是平常那条路（`AppState::connect`）：诊断通过时仓库页也就
//!   连上了。错在哪一段看 [`Fault`]（登录阶段的失败带着是哪一台）。
//! - 主机设置里的「测试连接」打开同一个对话框（[`Diagnose::open_form`]）：拿表单里填的（还没保存）
//!   请本机的 kuaid 只登录一次（[`Connection::host_test`]），看系统、主机上的 git、这一版的 kuaid
//!   装了没有；不保存，也不在主机上装、启动 kuaid。
//! - 设置 →「关于」里的「复制诊断信息…」打开 [`Summary`]：各主机现在的连接情况和最近的错误，不重新连。
//! - 复制的文字默认隐藏主机地址、用户名（[`Redact`]）；密码、口令、令牌本来就不在里面。
//! - 最近的错误（连接失败、git 命令失败）只在内存里留 [`MAX_ERRORS`] 条（[`record_error`]），不落盘。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Local};
use fr_channel::{Connection, FailedAt, HostOptions, HostTested, LoginFailure, TestSecret};
use fr_core::i18n::{self, Lang, tr};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus, Fault};
use crate::machines::{LOCAL, split_relay};
use crate::settings::{Auth, Server};
use crate::ui::{self, Faces as _};

// ---------- 最近的错误 ----------

/// 最近的错误最多留几条
pub(crate) const MAX_ERRORS: usize = 20;
/// 一条错误最多留多少字
const MAX_ERROR_CHARS: usize = 300;

struct ErrorEntry {
    at: DateTime<Local>,
    /// 哪台主机、哪个仓库
    source: String,
    text: String,
}

static ERRORS: Mutex<VecDeque<ErrorEntry>> = Mutex::new(VecDeque::new());

/// 记一条错误（连接失败、git 命令失败）：诊断信息里带上最近的 [`MAX_ERRORS`] 条。只在内存里。
/// 地址里的账号密码由调用的一方去掉（git 的输出记活动时已经去掉了；连接的报错里没有）。
pub fn record_error(source: &str, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    // 太长的截断
    let mut short: String = text.chars().take(MAX_ERROR_CHARS).collect();
    if text.chars().count() > MAX_ERROR_CHARS {
        short.push('…');
    }
    let mut errors = ERRORS.lock().unwrap();
    errors.push_back(ErrorEntry {
        at: Local::now(),
        source: source.to_string(),
        text: short,
    });
    while errors.len() > MAX_ERRORS {
        errors.pop_front();
    }
}

/// 最近的错误，一行一条（新的在后）。
fn errors_text(only: Option<&dyn Fn(&str) -> bool>) -> Vec<String> {
    ERRORS
        .lock()
        .unwrap()
        .iter()
        .filter(|entry| only.is_none_or(|only| only(&entry.source)))
        .map(|entry| {
            let text = entry.text.replace(['\r', '\n'], " ");
            format!(
                "  {}  {}  {}",
                entry.at.format("%m-%d %H:%M:%S"),
                entry.source,
                text
            )
        })
        .collect()
}

// ---------- 步骤 ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// 还没轮到、正在检查
    Wait,
    Ok,
    Bad,
    /// 前面失败了，没检查
    Skip,
    /// 不算通过也不算失败（WinFsp 没装：只有映射用得到）
    Note,
}

#[derive(Clone, Debug)]
struct Step {
    name: String,
    state: State,
    text: String,
    /// 灰字补充
    note: String,
    /// ssh 的原话
    raw: String,
    /// 没检查的原因（复制出去时写在括号里）
    why: String,
}

impl Step {
    fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            state: State::Wait,
            text: tr("正在检查…").into(),
            note: String::new(),
            raw: String::new(),
            why: String::new(),
        }
    }

    fn set(&mut self, state: State, text: impl Into<String>, note: impl Into<String>) {
        self.state = state;
        self.text = text.into();
        self.note = note.into();
    }

    fn skip(&mut self, why: &str) {
        let text = match why.is_empty() {
            true => tr("未检查").to_string(),
            false => tf!("未检查：{why}", why),
        };
        self.set(State::Skip, text, "");
        self.why = why.to_string();
    }
}

/// 诊断哪台主机。
#[derive(Clone, Debug)]
struct Target {
    id: String,
    name: String,
    destination: String,
    /// 依次经过的跳板机：名字和地址
    jumps: Vec<(String, String)>,
    /// 经别的电脑的 kuaid 转接（`machines` 里的转接）：那台的名字
    via: Option<String>,
    auth: Auth,
    identity_file: Option<String>,
    /// 复制时另外要藏的地址：转接时沿路各台的（转接的那台、它经过的跳板机、目标在它名单里的地址）
    relay: Vec<String>,
    /// 不经 SSH 的：接入方式的名字、填的几样
    reach: Option<(String, String)>,
    /// 复制时另外要藏的字：不经 SSH 的填的每一样
    filled: Vec<String>,
}

/// 不经 SSH 的主机：接入方式的名字、填的几样（[`Target::reach`]）。
fn reach_of(app: &AppState, server: &Server) -> Option<(String, String)> {
    let reach = server.reach.as_ref()?;
    let machine = app.ssh_machine(LOCAL).unwrap_or_default();
    let name = fr_front::servers::reach_name(&machine, reach);
    Some((name, reach.shown()))
}

/// 不经 SSH 的主机填的每一样；经 SSH 的没有。
fn filled(reach: Option<&fr_core::store::Reach>) -> Vec<String> {
    reach.map(|reach| reach.filled()).unwrap_or_default()
}

impl Target {
    fn of(app: &AppState, id: &str) -> Option<Target> {
        if let Some((via, server)) = split_relay(id) {
            let via_name = app
                .server(via)
                .map_or_else(|| via.to_string(), |s| s.name.clone());
            // 沿路的地址：这边名单里转接的那台和它的跳板机，那台名单里的目标和目标的跳板机
            let mut inner = filled(app.server(via).and_then(|s| s.reach.as_ref()));
            let mut relay: Vec<String> = (app.settings.route(via).into_iter())
                .map(|jump| jump.destination.clone())
                .collect();
            relay.extend(app.server(via).map(|s| s.destination.clone()));
            if let Some(Ok((far, jumps))) = (app.machine(via)).map(|m| m.store.route(server)) {
                relay.extend(jumps.iter().map(|jump| jump.destination.clone()));
                relay.push(far.destination.clone());
                inner.extend(filled(far.reach.as_ref()));
            }
            return Some(Target {
                id: id.to_string(),
                name: {
                    let name = app.machine_name(id).to_string();
                    if name.is_empty() {
                        server.to_string()
                    } else {
                        name
                    }
                },
                destination: String::new(),
                jumps: Vec::new(),
                via: Some(via_name),
                auth: Auth::Key,
                identity_file: None,
                relay,
                reach: None,
                filled: inner,
            });
        }
        let server: &Server = app.server(id)?;
        let jumps = app
            .settings
            .route(id)
            .into_iter()
            .map(|jump| (jump.name.clone(), jump.destination.clone()))
            .collect();
        Some(Target {
            id: id.to_string(),
            name: server.name.clone(),
            destination: server.destination.clone(),
            jumps,
            via: None,
            auth: server.auth,
            identity_file: server.identity_file.clone(),
            relay: Vec::new(),
            reach: reach_of(app, server),
            filled: filled(server.reach.as_ref()),
        })
    }

    /// 登录上了的说法；不经 SSH 的没有登录这一步。
    fn entered(&self) -> &'static str {
        match self.reach {
            Some(_) => tr("已连接"),
            None => tr("已登录"),
        }
    }

    /// 登录用的是什么（给人看）；不经 SSH 的是接入方式的名字。
    fn auth_text(&self) -> String {
        if let Some((way, _)) = &self.reach {
            return way.clone();
        }
        match (self.auth, &self.identity_file) {
            (Auth::Password, _) => tr("密码").into(),
            (Auth::Key, Some(file)) => tf!("密钥 {file}", file),
            (Auth::Key, None) => tr("SSH 默认密钥（~/.ssh、ssh-agent）").into(),
        }
    }
}

/// 第几步是什么（跳板机有几台，步骤就多几步）。
struct Layout {
    jumps: usize,
}

impl Layout {
    const SSH: usize = 0;
    /// 本机的 kuaid：主机由它去连
    const LOCAL: usize = 1;
    fn jump(&self, index: usize) -> usize {
        2 + index
    }
    fn login(&self) -> usize {
        2 + self.jumps
    }
    fn kuaid(&self) -> usize {
        3 + self.jumps
    }
    fn git(&self) -> usize {
        4 + self.jumps
    }
    fn winfsp(&self) -> usize {
        5 + self.jumps
    }
}

fn initial_steps(target: &Target) -> Vec<Step> {
    let mut steps = vec![Step::new(tr("本机 ssh")), Step::new(tr("本机 kuaid"))];
    for (name, _) in &target.jumps {
        steps.push(Step::new(tf!("跳板机 {name}", name)));
    }
    steps.push(Step::new(match &target.via {
        Some(via) => tf!("{via} → {name}", via, name = &target.name),
        None if target.reach.is_some() => tf!("连接 {name}", name = &target.name),
        None => tf!("登录 {name}", name = &target.name),
    }));
    steps.push(Step::new(tr("主机 kuaid")));
    steps.push(Step::new(tr("主机 git")));
    steps.push(Step::new(match cfg!(windows) {
        true => tr("映射（WinFsp）"),
        false => tr("映射（fuse3）"),
    }));
    steps
}

/// 本机的 ssh：版本（`ssh -V` 写在标准错误里）和路径。
fn ssh_version() -> Result<(String, String), String> {
    let program = fr_core::ssh::program();
    let mut cmd = std::process::Command::new(&program);
    cmd.arg("-V");
    fr_core::ssh::no_window(&mut cmd);
    let out = cmd.output().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => fr_core::ssh::missing().to_string(),
        _ => tf!("无法运行 ssh：{err}", err),
    })?;
    let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let text = match text.is_empty() {
        true => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        false => text,
    };
    let version = text.lines().next().unwrap_or_default().trim().to_string();
    Ok((version, program.to_string_lossy().to_string()))
}

/// 连接报错里去掉末尾的「（ssh：…）」：ssh 的原话另外显示。
fn without_raw(message: &str, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return message.to_string();
    }
    match message.find(raw) {
        Some(at) => {
            let head = &message[..at];
            let cut = head.rfind(['（', '(']).unwrap_or(head.len());
            message[..cut].trim_end().to_string()
        }
        None => message.to_string(),
    }
}

/// 连接失败时按 `fault`（错在哪一段）填各步。
fn fill_failure(
    steps: &mut [Step],
    layout: &Layout,
    target: &Target,
    message: &str,
    fault: &Fault,
) {
    let ok_jump = |steps: &mut [Step], upto: usize| {
        for index in 0..upto.min(layout.jumps) {
            steps[layout.jump(index)].set(State::Ok, tr("已连接"), "");
        }
    };
    let failure = fault.login();
    let raw = failure.map(|f| f.ssh.clone()).unwrap_or_default();
    // 登录阶段的失败只写原因（是哪一台看这一行的名字就知道）；别的写整句
    let text = match failure.map(|f| f.reason.trim()).filter(|r| !r.is_empty()) {
        Some(reason) => reason.to_string(),
        None => without_raw(message, &raw),
    };
    let bad_at = match fault {
        Fault::Login(failure) => match failure.at {
            FailedAt::Jump(index) => {
                ok_jump(steps, index);
                layout.jump(index.min(layout.jumps.saturating_sub(1)))
            }
            FailedAt::Forward(index) => {
                ok_jump(steps, index + 1);
                match index + 1 < layout.jumps {
                    true => layout.jump(index + 1),
                    false => layout.login(),
                }
            }
            FailedAt::Login => {
                ok_jump(steps, layout.jumps);
                layout.login()
            }
        },
        // 等结果的时候和本机 kuaid 的连接断了：没走到主机
        Fault::Local => Layout::LOCAL,
        // 没去连（主机、跳板机停用着，名单里没有这台）：写在登录那一步，跳板机没检查
        Fault::Refused => {
            for index in 0..layout.jumps {
                steps[layout.jump(index)].skip("");
            }
            layout.login()
        }
        // 登录上以后出的错：启动不了 kuaid、握手不成，常驻进程被关闭了……
        Fault::Closed | Fault::After => {
            ok_jump(steps, layout.jumps);
            if target.via.is_none() {
                steps[layout.login()].set(State::Ok, target.entered(), target.auth_text());
            }
            match target.via {
                Some(_) => layout.login(),
                None => layout.kuaid(),
            }
        }
    };
    // 换密钥、改密码只对登录被拒绝有用；连不上、超时时还没走到认证，不提
    let denied = target.reach.is_none() && failure.is_some_and(LoginFailure::denied);
    let note = match (bad_at == layout.login(), denied, target.auth) {
        (true, true, Auth::Password) => {
            format!("{}{}", target.auth_text(), tr("。请在主机设置中重填密码。"))
        }
        (true, true, Auth::Key) => format!(
            "{}{}",
            target.auth_text(),
            tr("。请在主机设置中更换密钥或改用密码。")
        ),
        _ => String::new(),
    };
    steps[bad_at].set(State::Bad, text, note);
    steps[bad_at].raw = raw;
    let why = match (fault, bad_at) {
        (Fault::Local, _) => tr("本机 kuaid 无法使用"),
        (Fault::Refused, _) => tr("未连接"),
        (Fault::Closed, _) => tr("常驻进程已关闭"),
        (_, at) if at == layout.kuaid() => tr("kuaid 未启动"),
        (_, at) if at >= layout.login() && target.reach.is_some() => tr("连接失败"),
        (_, at) if at >= layout.login() => tr("登录失败"),
        _ => tr("跳板机连接失败"),
    };
    for step in steps.iter_mut().take(layout.git() + 1).skip(bad_at + 1) {
        step.skip(why);
    }
}

/// 本机这两步：ssh 的版本和路径，本机 kuaid 的版本。
fn fill_local(
    steps: &mut [Step],
    ssh: &Result<(String, String), String>,
    local: &Result<Arc<Connection>, SharedString>,
) {
    match ssh {
        Ok((version, path)) => steps[Layout::SSH].set(State::Ok, version.clone(), path.clone()),
        Err(err) => steps[Layout::SSH].set(State::Bad, err.clone(), ""),
    }
    match local {
        Ok(conn) => {
            let note = match conn.hello.daemon {
                true => tr("常驻进程"),
                false => "",
            };
            steps[Layout::LOCAL].set(State::Ok, conn.hello.version.clone(), note)
        }
        Err(err) => steps[Layout::LOCAL].set(State::Bad, err.to_string(), ""),
    }
}

/// 连上了：填 kuaid、git 两步。
fn fill_connected(
    steps: &mut [Step],
    layout: &Layout,
    target: &Target,
    conn: &Connection,
    terms: Option<usize>,
) {
    for index in 0..layout.jumps {
        steps[layout.jump(index)].set(State::Ok, tr("已连接"), "");
    }
    let login_note = match target.via {
        Some(_) => String::new(),
        None => target.auth_text(),
    };
    steps[layout.login()].set(State::Ok, target.entered(), login_note);
    let hello = &conn.hello;
    let mut note = Vec::new();
    if hello.daemon {
        note.push(tr("常驻进程").to_string());
    }
    if let Some(terms) = terms {
        note.push(tf!("{n} 个终端", n = terms));
    }
    if conn.installed {
        note.push(tr("本次连接时安装").to_string());
    }
    steps[layout.kuaid()].set(State::Ok, hello.version.clone(), note.join(" · "));
    fill_git(&mut steps[layout.git()], &hello.git, hello.os == "windows");
}

pub use fr_core::git::{install_command as git_command, label as git_label};

/// 主机上的 git：`raw` 是 `git --version` 的输出，空的是没找到 git。没有、太旧时下面给出这台主机的
/// 系统用的安装命令（[`git_command`]），不只说「版本过低」。
fn fill_git(step: &mut Step, raw: &str, windows: bool) {
    let (min_major, min_minor, _) = fr_core::git::MIN_VERSION;
    let minimum = tf!("最低要求 {v}", v = format!("{min_major}.{min_minor}"));
    match fr_core::git::parse_version(raw) {
        Some(version) => match fr_core::git::too_old(Some(version)) {
            Some(old) => {
                let (how, command) = git_command(windows, true);
                step.set(
                    State::Bad,
                    tf!("{old}，版本过低", old),
                    format!("{minimum} · {how}"),
                );
                step.raw = command.into();
            }
            None => {
                let (major, minor, patch) = version;
                step.set(State::Ok, format!("{major}.{minor}.{patch}"), minimum)
            }
        },
        None => {
            let (how, command) = git_command(windows, false);
            step.set(State::Bad, tr("主机上未找到 git"), how);
            step.raw = command.into();
        }
    }
}

/// 表单里的「测试连接」登录上了：系统、这一版的 kuaid 装了没有、主机上的 git。没装 kuaid 不算失败：
/// 保存后第一次连接时自动装。
fn fill_probe(steps: &mut [Step], layout: &Layout, target: &Target, probe: &HostTested) {
    for index in 0..layout.jumps {
        steps[layout.jump(index)].set(State::Ok, tr("已连接"), "");
    }
    steps[layout.login()].set(State::Ok, target.entered(), target.auth_text());
    let system = format!("{} {}", probe.os, probe.arch);
    let kuaid = &mut steps[layout.kuaid()];
    if !probe.supported {
        kuaid.set(
            State::Bad,
            tf!("不支持 {os}，仅支持 Linux 和 Windows 主机", os = &probe.os),
            "",
        );
        steps[layout.git()].skip(tr("主机无法运行 kuaid"));
        return;
    }
    // 系统对、安装包里没有这种 CPU 架构的 kuaid（ARM 的主机）：装不了；主机上已有能用的照样连得上
    if !probe.arch_supported && probe.kuaid != Some(true) {
        kuaid.set(
            State::Bad,
            tf!("安装包未包含 {arch} 架构的 kuaid", arch = &probe.arch),
            tf!(
                "{system} · 无法安装；主机上已有可用的 kuaid 时仍可连接",
                system
            ),
        );
        steps[layout.git()].skip(tr("主机无法运行 kuaid"));
        return;
    }
    match probe.kuaid {
        Some(true) => kuaid.set(
            State::Ok,
            tf!("已安装 {version}", version = env!("CARGO_PKG_VERSION")),
            tf!("{system} · 测试连接不启动 kuaid", system),
        ),
        Some(false) => kuaid.set(
            State::Note,
            tr("尚未安装"),
            tf!("{system} · 保存后首次连接时自动安装", system),
        ),
        None => kuaid.set(State::Note, tr("未检查"), system),
    }
    // 测试连接报的系统名首字母大写（`Windows`），和握手的 `windows` 不一样
    fill_git(
        &mut steps[layout.git()],
        probe.git.as_deref().unwrap_or_default(),
        probe.os == "Windows",
    );
}

fn fill_winfsp(step: &mut Step, installed: bool) {
    match installed {
        true => step.set(State::Ok, tr("本机已安装"), tr("仅映射需要")),
        false => step.set(State::Note, tr("本机未安装"), tr("仅映射需要")),
    }
}

// ---------- 复制的文字 ----------

/// 复制前把主机地址、用户名换掉：主机写成「主机 1」，用户目录写成 `C:\Users\<用户>`，IPv4 地址写成
/// `<地址>`。
struct Redact {
    /// 要换的字和换成什么，长的在前
    pairs: Vec<Pair>,
}

struct Pair {
    from: String,
    to: String,
    /// 前后挨着字母、数字的不换：短的字（`web`）不能把别的词拆了
    word: bool,
}

impl Redact {
    fn new() -> Self {
        let mut redact = Redact { pairs: Vec::new() };
        let (var, sep) = match cfg!(windows) {
            true => ("USERPROFILE", '\\'),
            false => ("HOME", '/'),
        };
        if let Some(home) = std::env::var_os(var) {
            let home = home.to_string_lossy().trim_end_matches(sep).to_string();
            if let Some((base, _)) = home.rsplit_once(sep) {
                let hidden = format!("{base}{sep}<{}>", tr("用户"));
                if cfg!(windows) {
                    redact.add(&home.replace('\\', "/"), &hidden.replace('\\', "/"));
                }
                redact.add(&home, &hidden);
            }
        }
        redact
    }

    fn add(&mut self, from: &str, to: &str) {
        self.push(from, to, false);
    }

    fn push(&mut self, from: &str, to: &str, word: bool) {
        if from.trim().is_empty() || self.pairs.iter().any(|pair| pair.from == from) {
            return;
        }
        self.pairs.push(Pair {
            from: from.to_string(),
            to: to.to_string(),
            word,
        });
        self.pairs
            .sort_by_key(|pair| std::cmp::Reverse(pair.from.len()));
    }

    /// 插件接入的主机填的几样：写成地址的照地址拆开藏，别的整个词藏。
    fn filled(&mut self, values: &[String], label: &str) {
        for value in values {
            if value.contains('@') {
                self.host(value, label);
            }
            self.push(value, label, true);
        }
    }

    /// 一台主机的地址：整个地址、`用户@`、主机名都换成 `label`（用户名换成 `<用户>`）。
    fn host(&mut self, destination: &str, label: &str) {
        let user_label = format!("<{}>", tr("用户"));
        self.add(destination, label);
        let bare = destination
            .trim_start_matches("ssh://")
            .trim_end_matches('/')
            .to_string();
        let (user, host) = match bare.rsplit_once('@') {
            Some((user, host)) => (Some(user.to_string()), host.to_string()),
            None => (None, bare.clone()),
        };
        // 去掉端口：`host:22`、`[::1]:22`
        let host = match host.strip_prefix('[') {
            Some(rest) => rest.split(']').next().unwrap_or(rest).to_string(),
            None => host.rsplit_once(':').map_or(host.clone(), |(h, port)| {
                match port.chars().all(|c| c.is_ascii_digit()) {
                    true => h.to_string(),
                    false => host.clone(),
                }
            }),
        };
        self.add(&bare, label);
        if host.len() >= 2 {
            self.add(&host, label);
        }
        if let Some(user) = user {
            self.add(&format!("{user}@"), &format!("{user_label}@"));
        }
    }

    fn apply(&self, text: &str) -> String {
        let mut out = text.to_string();
        for pair in &self.pairs {
            out = match pair.word {
                true => replace_words(&out, &pair.from, &pair.to),
                false => out.replace(&pair.from, &pair.to),
            };
        }
        hide_accounts(&hide_ipv6(&hide_ipv4(&out)))
    }
}

/// 把 `text` 里的 `from` 换成 `to`：前后挨着英文字母、数字、下划线的不换。
fn replace_words(text: &str, from: &str, to: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let (starts, ends) = (from.starts_with(word), from.ends_with(word));
    let mut out = String::new();
    let mut last = 0;
    for (at, _) in text.match_indices(from) {
        let end = at + from.len();
        let joined = starts && text[..at].ends_with(word) || ends && text[end..].starts_with(word);
        if !joined {
            out.push_str(&text[last..at]);
            out.push_str(to);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// 文字里的 IPv6 地址换成 `<地址>`：前后不挨着字母、数字，只有十六进制数和冒号（可以夹 IPv4 的点），
/// 带 `::` 或者有 7 个冒号的。时刻（`12:34:56`）、Rust 的路径（`a::b`）不算。
fn hide_ipv6(text: &str) -> String {
    let label = format!("<{}>", tr("地址"));
    let chars: Vec<char> = text.chars().collect();
    let part = |c: char| c.is_ascii_hexdigit() || c == ':' || c == '.';
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let starts = part(chars[i]) && (i == 0 || !(word(chars[i - 1]) || chars[i - 1] == ':'));
        if starts {
            let end = (i..chars.len())
                .find(|&at| !part(chars[at]))
                .unwrap_or(chars.len());
            let run: String = chars[i..end].iter().collect();
            let run = run.trim_end_matches('.');
            let end = i + run.chars().count();
            let colons = run.matches(':').count();
            let bounded = chars.get(end).is_none_or(|&c| !word(c));
            let hex = run.chars().any(|c| c.is_ascii_hexdigit());
            if bounded && hex && (run.contains("::") || colons == 7) {
                out.push_str(&label);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 文字里 `账号@主机` 的账号换成 `<用户>`（ssh 的原话里常带着登录用的账号）。
fn hide_accounts(text: &str) -> String {
    let label = format!("<{}>", tr("用户"));
    let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if name(chars[i]) && (i == 0 || !name(chars[i - 1])) {
            let end = (i..chars.len())
                .find(|&at| !name(chars[at]))
                .unwrap_or(chars.len());
            // 后面跟着 @ 和主机名（或者已经换掉的 `<…>`）
            let host = chars
                .get(end + 1)
                .is_some_and(|&c| c.is_alphanumeric() || c == '<' || c == '[');
            if chars.get(end) == Some(&'@') && host {
                out.push_str(&label);
                i = end;
                continue;
            }
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 文字里的 IPv4 地址换成 `<地址>`。
fn hide_ipv4(text: &str) -> String {
    let label = format!("<{}>", tr("地址"));
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let starts = chars[i].is_ascii_digit() && (i == 0 || !is_addr_char(chars[i - 1]));
        if starts && let Some(len) = ipv4_len(&chars[i..]) {
            out.push_str(&label);
            i += len;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn is_addr_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.'
}

/// 从开头起是不是一个 IPv4 地址（四段 0～255 的数），是的话有多长。
fn ipv4_len(chars: &[char]) -> Option<usize> {
    let mut at = 0;
    for part in 0..4 {
        let start = at;
        while at < chars.len() && chars[at].is_ascii_digit() && at - start < 3 {
            at += 1;
        }
        if at == start {
            return None;
        }
        let number: String = chars[start..at].iter().collect();
        if number.parse::<u32>().ok()? > 255 {
            return None;
        }
        if part < 3 {
            if chars.get(at) != Some(&'.') {
                return None;
            }
            at += 1;
        }
    }
    // 后面紧跟着字母数字的不算（主机名里的数），点后面还有字母数字的也不算（版本号 1.2.3.4.5）；
    // 句末的点不影响
    let more = |c: Option<&char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    match chars.get(at) {
        Some('.') if more(chars.get(at + 1)) => None,
        c if more(c) => None,
        _ => Some(at),
    }
}

/// 复制出去的开头：Kuai 版本、系统、时间。
fn header(at: DateTime<Local>) -> String {
    format!(
        "Kuai {} ({})\n{}\n",
        env!("CARGO_PKG_VERSION"),
        os_text(),
        tf!(
            "诊断时间 {time}",
            time = at.format("%Y-%m-%d %H:%M:%S %:z").to_string()
        )
    )
}

/// 系统：Windows 11 25H2（26200）x86_64。
fn os_text() -> String {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_LOCAL_MACHINE;
        let key = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        if let Ok(key) = key {
            let build: String = key.get_value("CurrentBuild").unwrap_or_default();
            let display: String = key.get_value("DisplayVersion").unwrap_or_default();
            // 注册表里的产品名在 Windows 11 上还写着 10，按版本号认
            let name = match build.parse::<u32>().unwrap_or(0) >= 22000 {
                true => "Windows 11",
                false => "Windows 10",
            };
            return format!("{name} {display} ({build}) {}", std::env::consts::ARCH);
        }
    }
    // Linux：发行版的名字（Ubuntu 24.04.5 LTS）
    #[cfg(not(windows))]
    if let Ok(text) = std::fs::read_to_string("/etc/os-release")
        && let Some(name) = text
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
    {
        let name = name.trim().trim_matches('"');
        return format!("{name} {}", std::env::consts::ARCH);
    }
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

fn state_text(state: State) -> &'static str {
    match state {
        State::Wait => tr("检查中"),
        State::Ok => tr("通过"),
        State::Bad => tr("失败"),
        State::Skip => tr("未检查"),
        State::Note => tr("提示"),
    }
}

/// 一台主机的诊断结果写成文字；`hide`：不经 SSH 的只写接入方式。
fn steps_text(target: &Target, steps: &[Step], hide: bool) -> String {
    let mut place = match &target.reach {
        None => target.destination.clone(),
        Some((way, _)) if hide => way.clone(),
        Some((way, shown)) => format!("{way} {shown}"),
    };
    if let Some(via) = &target.via {
        place = tf!("经 {via}", via);
    }
    if !target.jumps.is_empty() {
        let jumps: Vec<&str> = target.jumps.iter().map(|(_, d)| d.as_str()).collect();
        place = tf!("{place}，经 {jumps}", place, jumps = jumps.join(" → "));
    }
    let mut out = tf!("主机 {name}（{place}）", name = &target.name, place);
    out.push('\n');
    for step in steps {
        let state = state_text(step.state);
        let line = match step.state {
            State::Skip if step.why.is_empty() => format!("  [{state}] {}\n", step.name),
            State::Skip => format!("  [{state}] {} ({})\n", step.name, step.why),
            _ => format!("  [{state}] {}: {}\n", step.name, step.text),
        };
        out.push_str(&line);
        if !step.note.is_empty() {
            out.push_str(&format!("        {}\n", step.note));
        }
        for line in step.raw.lines().filter(|line| !line.trim().is_empty()) {
            let from = if target.reach.is_none() { "ssh: " } else { "" };
            out.push_str(&format!("        {from}{}\n", line.trim()));
        }
    }
    out
}

/// 最近的错误那一段；`only` 给了只列来源（主机、仓库的名字）对得上的。
fn errors_section(only: Option<&dyn Fn(&str) -> bool>) -> String {
    let errors = errors_text(only);
    let mut out = tf!("最近的错误（最多 {n} 条）", n = MAX_ERRORS);
    out.push('\n');
    match errors.is_empty() {
        true => out.push_str(&format!("  {}\n", tr("无"))),
        false => {
            for line in errors {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    out
}

// ---------- 诊断对话框 ----------

/// 怎么连。
enum Source {
    /// 已保存的主机：走平常那条路（`AppState::connect`），诊断通过时也就连上了
    Saved,
    /// 主机设置里的「测试连接」：拿表单里填的只登录一次（[`Connection::host_test`]）
    Form(Box<FormTest>),
}

/// 表单里的「测试连接」要的。
#[derive(Clone)]
struct FormTest {
    /// 表单里填的这一台（还没保存）
    server: fr_core::store::Server,
    /// 它的密码、口令用哪个
    secret: TestSecret,
    /// 依次经过的跳板机的 id 和名字：它们要密码时弹窗里写明是哪一台
    jumps: Vec<(String, String)>,
}

/// 本机这两步查完，接着做什么。
enum Next {
    /// 不往下连了：原因（本机没有可用的 ssh，本机的 kuaid 用不了）
    Blocked(&'static str),
    Connect(crate::app_state::Connecting),
    /// 请本机的 kuaid（这条连接）照表单里填的试
    Test(Box<FormTest>, Arc<Connection>),
}

/// 连出来的结果。
enum Outcome {
    /// 没连：原因
    Blocked(&'static str),
    Connected(Arc<Connection>, Option<usize>),
    Probed(HostTested),
    /// 报错和错在哪一段（已保存的主机从 `AppState` 读）
    Failed(String, Fault),
}

/// 诊断一台主机的对话框。
pub struct Diagnose {
    app: Entity<AppState>,
    target: Target,
    source: Source,
    steps: Vec<Step>,
    /// 导出用英文。复用每步的检查结果，不再发起连接或查询。
    report_steps: Vec<Step>,
    running: bool,
    at: DateTime<Local>,
    /// 复制时隐藏主机地址和用户名
    hide: bool,
    /// 展开看要复制的内容
    preview: bool,
    task: Option<Task<()>>,
    /// 连上了告诉打开它的页面（仓库页借这个连接重新读取，不用再点「重试」）
    on_connected: Option<Connected>,
    /// 列不列映射（WinFsp、fuse3）那一步：只有映射用得到，本机没装、哪台主机都没设过映射时不列，
    /// 免得第一次用的人以为缺了东西。检查照常做，见 [`Self::shown_steps`]
    show_mapping: bool,
}

/// 诊断连上了主机时调用的，见 [`Diagnose::open`]。
pub type Connected = std::rc::Rc<dyn Fn(&mut App)>;

impl Diagnose {
    /// 打开诊断 `id` 这台主机的对话框，马上开始检查。连上了（全部通过）时调用 `on_connected`。
    pub fn open(
        app: Entity<AppState>,
        id: &str,
        on_connected: Option<Connected>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(target) = Target::of(app.read(cx), id) else {
            return;
        };
        let title = tf!("诊断 {name}", name = &target.name);
        Self::show(app, target, Source::Saved, on_connected, title, window, cx);
    }

    /// 主机设置里的「测试连接」：`server` 是表单里填的（还没保存），`route` 是依次经过的跳板机
    /// （照它们存着的设置登录），`secret` 是这台的密码、口令用哪个。请本机的 kuaid 只登录一次，
    /// 不保存，也不在主机上装、启动 kuaid。
    pub fn open_form(
        app: Entity<AppState>,
        server: &Server,
        route: &[Server],
        secret: TestSecret,
        window: &mut Window,
        cx: &mut App,
    ) {
        let target = Target {
            id: server.id.clone(),
            name: server.name.clone(),
            destination: server.destination.clone(),
            jumps: (route.iter())
                .map(|jump| (jump.name.clone(), jump.destination.clone()))
                .collect(),
            via: None,
            auth: server.auth,
            identity_file: server.identity_file.clone(),
            relay: Vec::new(),
            reach: reach_of(app.read(cx), server),
            filled: filled(server.reach.as_ref()),
        };
        let test = FormTest {
            // 测试用不着转发 ssh-agent
            server: fr_core::store::Server {
                forward_agent: false,
                ..server.stored()
            },
            secret,
            jumps: (route.iter())
                .map(|jump| (jump.id.clone(), jump.name.clone()))
                .collect(),
        };
        let title = tf!("测试连接 {name}", name = &target.name);
        let source = Source::Form(Box::new(test));
        Self::show(app, target, source, None, title, window, cx);
    }

    fn show(
        app: Entity<AppState>,
        target: Target,
        source: Source,
        on_connected: Option<Connected>,
        title: String,
        window: &mut Window,
        cx: &mut App,
    ) {
        let title: SharedString = title.into();
        let view = cx.new(|cx| {
            let mut this = Diagnose {
                app,
                steps: Vec::new(),
                report_steps: Vec::new(),
                target,
                source,
                running: false,
                at: Local::now(),
                hide: true,
                preview: false,
                task: None,
                on_connected,
                show_mapping: false,
            };
            this.run(cx);
            this
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title.clone()).w(px(680.)).child(view.clone())
        });
    }

    /// 列出来的几步（[`Self::show_mapping`] 为假时去掉映射那一步；不经 SSH 的用不着本机的 ssh）。
    fn shown_steps(&self, steps: &[Step]) -> Vec<Step> {
        let mapping = self.layout().winfsp();
        (steps.iter().enumerate())
            .filter(|(ix, _)| self.show_mapping || *ix != mapping)
            .filter(|(ix, _)| self.target.reach.is_none() || *ix != Layout::SSH)
            .map(|(_, step)| step.clone())
            .collect()
    }

    fn layout(&self) -> Layout {
        Layout {
            jumps: self.target.jumps.len(),
        }
    }

    /// 仅格式化已取得的数据。切换语言的作用域不能跨异步操作。
    fn format_steps(&mut self, render: impl Fn(&mut Vec<Step>, &Target)) {
        render(&mut self.steps, &self.target);
        let _english = i18n::scoped(Some(Lang::En));
        render(&mut self.report_steps, &self.target);
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let winfsp = self.layout().winfsp();
        let installed = fr_mount::installed();
        self.format_steps(|steps, target| {
            *steps = initial_steps(target);
            fill_winfsp(&mut steps[winfsp], installed);
        });
        self.show_mapping = installed
            || (self.app.read(cx).settings.every_server())
                .any(|server| !server.mappings.is_empty());
        self.running = true;
        self.at = Local::now();
        let id = self.target.id.clone();
        let ssh = cx.background_executor().spawn(async { ssh_version() });
        // 本机的 kuaid：主机由它去连、去试。表单里的「测试连接」要等这边刚改的名单（跳板机照名单
        // 登录）交到它那里
        let (local, synced) =
            (self.app).update(cx, |app, cx| (app.connect_local(cx), app.local_synced()));
        self.task = Some(cx.spawn(async move |this, cx| {
            let (ssh, local) = (ssh.await, local.await);
            let next = this.update(cx, |this, cx| {
                this.format_steps(|steps, _| fill_local(steps, &ssh, &local));
                cx.notify();
                // 本机的 ssh、kuaid 有一样不行：不用再连（经别的电脑转接的也要先连那台）
                let ssh_ok = ssh.is_ok() || this.target.reach.is_some();
                match (ssh_ok, &local, &this.source) {
                    (false, ..) => Next::Blocked(i18n::tr_key("本机无可用的 ssh")),
                    (true, Err(_), _) => Next::Blocked(i18n::tr_key("本机 kuaid 无法使用")),
                    (true, Ok(_), Source::Saved) => {
                        Next::Connect(this.app.update(cx, |app, cx| app.connect(&id, cx)))
                    }
                    (true, Ok(local), Source::Form(test)) => {
                        Next::Test(test.clone(), local.clone())
                    }
                }
            });
            let Ok(next) = next else {
                return;
            };
            let outcome = match next {
                Next::Blocked(why) => Outcome::Blocked(why),
                Next::Connect(connecting) => match connecting.await {
                    Ok(conn) => {
                        // 连上了：问 kuaid 现在有几个终端
                        let terms = conn.term_list().await.ok().map(|list| list.len());
                        Outcome::Connected(conn, terms)
                    }
                    // 错在哪一段下面从 `AppState` 读
                    Err(message) => Outcome::Failed(message.to_string(), Fault::After),
                },
                Next::Test(test, local) => {
                    synced.await;
                    let options = HostOptions {
                        name: Some(test.server.name.clone()),
                        jumps: test.jumps,
                        ..HostOptions::default()
                    };
                    match local.host_test(&test.server, &test.secret, &options).await {
                        Ok(tested) => Outcome::Probed(tested),
                        Err(err) => Outcome::Failed(format!("{err:#}"), Fault::of(&err)),
                    }
                }
            };
            this.update(cx, |this, cx| {
                let layout = this.layout();
                match &outcome {
                    Outcome::Blocked(why) => {
                        let after = Layout::LOCAL + 1;
                        this.format_steps(|steps, _| {
                            for step in steps.iter_mut().take(layout.git() + 1).skip(after) {
                                step.skip(tr(why));
                            }
                        });
                    }
                    Outcome::Connected(conn, terms) => {
                        this.format_steps(|steps, target| {
                            fill_connected(steps, &layout, target, conn, *terms)
                        });
                        if let Some(on_connected) = this.on_connected.clone() {
                            on_connected(cx);
                        }
                    }
                    Outcome::Probed(probe) => {
                        this.format_steps(|steps, target| fill_probe(steps, &layout, target, probe))
                    }
                    Outcome::Failed(message, fault) => {
                        let fault = match this.source {
                            Source::Saved => this.app.read(cx).last_fault(&this.target.id),
                            Source::Form(_) => fault.clone(),
                        };
                        this.format_steps(|steps, target| {
                            fill_failure(steps, &layout, target, message, &fault)
                        });
                    }
                }
                this.running = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 复制出去的文字。
    fn report(&self) -> String {
        let _english = i18n::scoped(Some(Lang::En));
        // 藏地址时只附这台的（别的主机的报错里有它们的地址，表里没有）
        let mine = [Some(self.target.name.as_str()), self.target.via.as_deref()];
        let related = |source: &str| mine.contains(&Some(source));
        let text = format!(
            "{}\n{}\n{}",
            header(self.at),
            steps_text(
                &self.target,
                &self.shown_steps(&self.report_steps),
                self.hide
            ),
            errors_section(self.hide.then_some(&related as &dyn Fn(&str) -> bool))
        );
        match self.hide {
            true => self.redact().apply(&text),
            false => text,
        }
    }

    fn redact(&self) -> Redact {
        let mut redact = Redact::new();
        redact.host(
            &self.target.destination,
            &format!("<{}>", tf!("主机 {n}", n = 1)),
        );
        for (ix, (_, destination)) in self.target.jumps.iter().enumerate() {
            let label = format!("<{}>", tf!("跳板机 {n}", n = ix + 1));
            redact.host(destination, &label);
        }
        for (ix, destination) in self.target.relay.iter().enumerate() {
            let label = format!("<{}>", tf!("转接主机 {n}", n = ix + 1));
            redact.host(destination, &label);
        }
        let label = format!("<{}>", tf!("主机 {n}", n = 1));
        redact.filled(&self.target.filled, &label);
        redact
    }
}

impl Render for Diagnose {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut intro = match &self.target.via {
            Some(via) => tf!("经 {via}", via),
            None => match &self.target.reach {
                Some((way, shown)) => format!("{way} · {shown}"),
                None => self.target.destination.clone(),
            },
        };
        if !self.target.jumps.is_empty() {
            let names: Vec<&str> = self.target.jumps.iter().map(|(n, _)| n.as_str()).collect();
            intro = tf!(
                "{intro} · 经跳板机 {names}",
                intro,
                names = names.join(" → ")
            );
        }
        let intro = match self.source {
            Source::Saved => intro,
            Source::Form(_) => tf!(
                "{intro}。按表单设置测试，不保存设置，不安装或启动 kuaid。",
                intro
            ),
        };
        // 看要复制的内容时，它换掉检查结果（两样都放的话对话框比窗口还高）
        let body = match self.preview {
            true => report_box(self.report(), cx),
            false => div()
                .id("diagnose-steps")
                .max_h(px(440.))
                .overflow_y_scroll()
                .child(steps_box(&self.shown_steps(&self.steps), cx))
                .into_any_element(),
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(intro),
            )
            .child(body)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("diagnose-hide")
                            .label(tr("复制时隐藏主机地址和用户名"))
                            .checked(self.hide)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.hide = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("密码、口令和令牌不会复制。")),
                    ),
            )
            .child(
                h_flex().child(
                    Button::new("diagnose-preview")
                        .xsmall()
                        .ghost()
                        .icon(ui::icon(if self.preview {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        }))
                        .label(if self.preview {
                            tr("返回检查结果")
                        } else {
                            tr("预览复制内容")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview = !this.preview;
                            cx.notify();
                        })),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("diagnose-again")
                            .secondary()
                            .small()
                            .icon(ui::icon(IconName::RefreshCw))
                            .label(tr("重新诊断"))
                            .disabled(self.running)
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("diagnose-close")
                            .secondary()
                            .small()
                            .label(tr("关闭"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("diagnose-copy")
                            .small()
                            .primary()
                            .icon(ui::icon(IconName::Copy))
                            .label(tr("复制诊断信息"))
                            .disabled(self.running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let text = this.report();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                window.close_dialog(cx);
                            })),
                    ),
            )
    }
}

/// 各步一行：图标、名字、结果（下面灰字补充、ssh 的原话）。
fn steps_box(steps: &[Step], cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, success, danger, fg, secondary) = (
        theme.muted_foreground,
        theme.foreground,
        theme.danger,
        theme.foreground,
        theme.secondary,
    );
    v_flex()
        .rounded(px(12.))
        .py(px(4.))
        .card_face(cx)
        .children(steps.iter().map(|step| {
            let icon: AnyElement = match step.state {
                State::Wait => crate::marks::sticks(14.).into_any_element(),
                State::Ok => ui::icon(IconName::CircleCheck)
                    .text_color(success)
                    .into_any_element(),
                State::Bad => ui::icon(IconName::CircleX)
                    .text_color(danger)
                    .into_any_element(),
                State::Skip => ui::icon(IconName::CircleMinus)
                    .text_color(muted)
                    .into_any_element(),
                State::Note => ui::icon(IconName::Info)
                    .text_color(muted)
                    .into_any_element(),
            };
            let dim = matches!(step.state, State::Skip | State::Wait);
            h_flex()
                .items_start()
                .gap_3()
                .px_3()
                .py(px(9.))
                .child(div().pt(px(2.)).flex_none().child(icon))
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if dim { muted } else { fg })
                        .child(step.name.clone()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .whitespace_normal()
                                .text_color(match step.state {
                                    State::Bad => danger,
                                    State::Skip | State::Wait => muted,
                                    _ => fg,
                                })
                                .child(step.text.clone()),
                        )
                        .when(!step.note.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(step.note.clone()),
                            )
                        })
                        .when(!step.raw.is_empty(), |col| {
                            col.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(4.))
                                    .bg(secondary)
                                    .text_xs()
                                    .font_family(crate::fonts::mono())
                                    .whitespace_normal()
                                    .child(step.raw.clone()),
                            )
                        }),
                )
        }))
}

/// 要复制的内容：等宽字，太长的滚动。
fn report_box(text: String, cx: &App) -> AnyElement {
    div()
        .id("diagnose-report")
        .max_h(px(440.))
        .overflow_y_scroll()
        .p_2()
        .rounded(px(10.))
        .sheet_face(cx)
        .text_xs()
        .font_family(crate::fonts::mono())
        .whitespace_normal()
        .children(
            text.lines()
                .map(|line| div().child(line.to_string()))
                .collect::<Vec<_>>(),
        )
        .into_any_element()
}

// ---------- 设置 → 关于：复制诊断信息 ----------

/// 「复制诊断信息…」：各主机现在的连接情况、最近的错误。不重新连。
pub struct Summary {
    app: Entity<AppState>,
    at: DateTime<Local>,
    hide: bool,
}

impl Summary {
    pub fn open(app: Entity<AppState>, window: &mut Window, cx: &mut App) {
        let view = cx.new(|_| Summary {
            app,
            at: Local::now(),
            hide: true,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(tr("复制诊断信息"))
                .w(px(680.))
                .child(view.clone())
        });
    }

    fn report(&self, cx: &App) -> String {
        let _english = i18n::scoped(Some(Lang::En));
        let app = self.app.read(cx);
        let mut redact = Redact::new();
        let mut hosts = String::new();
        for (ix, server) in app.settings.every_server().enumerate() {
            let state = match app.status(&server.id) {
                ConnStatus::Idle => tr("未连接").to_string(),
                ConnStatus::Connecting => tr("正在连接").to_string(),
                ConnStatus::Ready(conn) => tf!(
                    "已连接 · kuaid {version} · {git}",
                    version = &conn.hello.version,
                    git = git_label(&conn.hello.git)
                ),
                ConnStatus::Failed(err) => tf!("连接失败：{err}", err = err.to_string()),
            };
            let place = match reach_of(app, server) {
                Some((way, _)) if self.hide => way,
                _ => server.stored().shown_target(),
            };
            hosts.push_str(&format!("  {} ({place}): {state}\n", server.name));
            let label = format!("<{}>", tf!("主机 {n}", n = ix + 1));
            redact.host(&server.destination, &label);
            redact.filled(&filled(server.reach.as_ref()), &label);
        }
        if hosts.is_empty() {
            hosts = format!("  {}\n", tr("无"));
        }
        let text = format!(
            "{}\n{}\n{}{}\n{}",
            header(self.at),
            tr("各主机最新连接结果"),
            hosts,
            String::new(),
            errors_section(None)
        );
        match self.hide {
            true => redact.apply(&text),
            false => text,
        }
    }
}

impl Render for Summary {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let text = self.report(cx);
        v_flex()
            .gap_3()
            .child(report_box(text, cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("summary-hide")
                            .label(tr("复制时隐藏主机地址和用户名"))
                            .checked(self.hide)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.hide = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("密码、口令和令牌不会复制。")),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1())
                    .child(
                        Button::new("summary-close")
                            .secondary()
                            .small()
                            .label(tr("关闭"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("summary-copy")
                            .small()
                            .primary()
                            .icon(ui::icon(IconName::Copy))
                            .label(tr("复制诊断信息"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let text = this.report(cx);
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                window.close_dialog(cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Fault, Layout, Redact, State, Target, fill_failure, fill_probe, git_label, hide_ipv4,
        initial_steps, steps_text, without_raw,
    };
    use crate::settings::Auth;
    use fr_channel::HostTested;

    fn target(jumps: usize) -> Target {
        Target {
            id: "s1".into(),
            name: "dev".into(),
            destination: "dev@host".into(),
            jumps: (0..jumps)
                .map(|n| (format!("j{n}"), format!("ops@j{n}")))
                .collect(),
            via: None,
            auth: Auth::Key,
            identity_file: None,
            relay: Vec::new(),
            reach: None,
            filled: Vec::new(),
        }
    }

    fn probe(os: &str, kuaid: Option<bool>, git: Option<&str>) -> HostTested {
        HostTested {
            os: os.into(),
            arch: "x86_64".into(),
            supported: os == "Linux" || os == "Windows",
            arch_supported: true,
            kuaid,
            git: git.map(String::from),
        }
    }

    /// 步骤依次是本机 ssh、本机 kuaid、各台跳板机、登录、主机 kuaid、主机 git、映射。
    #[test]
    fn english_report_keeps_raw_output_and_redacts_the_host() {
        use fr_core::i18n::{Lang, lang, scoped, tr};
        let _ui = scoped(Some(Lang::Ja));
        let target = target(0);
        let text = {
            let _english = scoped(Some(Lang::En));
            let mut steps = initial_steps(&target);
            steps[Layout::SSH].raw = "远端程序原文".into();
            let mut redact = Redact::new();
            redact.host(&target.destination, "<host 1>");
            let report = steps_text(&target, &steps, true);
            redact.apply(&report)
        };
        assert_eq!(lang(), Lang::Ja);
        assert!(text.contains("Local ssh"), "{text}");
        assert!(!text.contains(tr("本机 ssh")), "{text}");
        assert!(text.contains("ssh: 远端程序原文"), "{text}");
        assert!(!text.contains(&target.destination), "{text}");
    }

    #[test]
    fn 本机_kuaid_排在本机_ssh_后面_跳板机在它后面() {
        let target = target(2);
        let layout = Layout { jumps: 2 };
        let steps = initial_steps(&target);
        assert_eq!(steps.len(), layout.winfsp() + 1);
        let at = [
            Layout::SSH,
            Layout::LOCAL,
            layout.jump(0),
            layout.jump(1),
            layout.login(),
            layout.kuaid(),
            layout.git(),
            layout.winfsp(),
        ];
        assert_eq!(at, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(steps[Layout::LOCAL].name, "本机 kuaid");
        assert_eq!(steps[layout.jump(1)].name, "跳板机 j1");
        assert_eq!(steps[layout.kuaid()].name, "主机 kuaid");
    }

    /// 没连成的各种情况写在哪一步：没走到的不写「已连接」「已登录」。
    #[test]
    fn 连接失败按错在哪一段填各步() {
        let target = target(1);
        let layout = Layout { jumps: 1 };
        let states = |fault: &Fault, message: &str| {
            let mut steps = initial_steps(&target);
            fill_failure(&mut steps, &layout, &target, message, fault);
            steps
        };
        let state_of = |steps: &[super::Step]| -> Vec<State> {
            (Layout::LOCAL..=layout.git())
                .map(|at| steps[at].state)
                .collect()
        };
        use State::{Bad, Skip, Wait};
        // 没去连（跳板机停用着）：写在登录那一步，跳板机没检查
        let steps = states(&Fault::Refused, "跳板机 j0 已停用");
        assert_eq!(state_of(&steps), [Wait, Skip, Bad, Skip, Skip]);
        assert_eq!(steps[layout.login()].text, "跳板机 j0 已停用");
        assert_eq!(steps[layout.jump(0)].why, "");
        assert_eq!(steps[layout.kuaid()].why, "未连接");
        // 等结果的时候和本机 kuaid 的连接断了：写在本机 kuaid 那一步
        let steps = states(&Fault::Local, "连接已断开");
        assert_eq!(state_of(&steps), [Bad, Skip, Skip, Skip, Skip]);
        assert_eq!(steps[layout.git()].why, "本机 kuaid 无法使用");
        // 登录上以后出的错：写在主机 kuaid 那一步
        let steps = states(&Fault::After, "kuaid 启动失败");
        assert_eq!(state_of(&steps), [Wait, State::Ok, State::Ok, Bad, Skip]);
        assert_eq!(steps[layout.git()].why, "kuaid 未启动");
    }

    /// 不经 SSH 的：没有「登录」这一步，原话前面不写 ssh，藏地址时只写接入方式。
    #[test]
    fn 插件接入的写接入方式() {
        let target = Target {
            destination: String::new(),
            reach: Some(("容器".into(), "web".into())),
            ..target(0)
        };
        let layout = Layout { jumps: 0 };
        let mut steps = initial_steps(&target);
        assert_eq!(steps[layout.login()].name, "连接 dev");
        fill_probe(&mut steps, &layout, &target, &probe("Linux", None, None));
        assert_eq!(steps[layout.login()].text, "已连接");
        assert_eq!(steps[layout.login()].note, "容器");
        assert!(steps_text(&target, &steps, true).starts_with("主机 dev（容器）\n"));

        steps[layout.login()].raw = "exit 1".into();
        let text = steps_text(&target, &steps, false);
        assert!(text.starts_with("主机 dev（容器 web）\n"), "{text}");
        assert!(text.contains("        exit 1\n"), "{text}");
    }

    /// 测试连接登录上了：kuaid 没装不算失败（保存后连接时装），git 照版本判断。
    #[test]
    fn 测试连接登录上了_kuaid_没装不算失败() {
        let target = target(1);
        let layout = Layout { jumps: 1 };
        let mut steps = initial_steps(&target);
        fill_probe(
            &mut steps,
            &layout,
            &target,
            &probe("Linux", Some(false), Some("git version 2.43.0")),
        );
        assert_eq!(steps[layout.jump(0)].state, State::Ok);
        assert_eq!(steps[layout.login()].state, State::Ok);
        assert_eq!(steps[layout.kuaid()].state, State::Note);
        assert!(steps[layout.kuaid()].note.starts_with("Linux x86_64"));
        assert_eq!(steps[layout.git()].state, State::Ok);
        assert_eq!(steps[layout.git()].text, "2.43.0");

        let mut steps = initial_steps(&target);
        fill_probe(
            &mut steps,
            &layout,
            &target,
            &probe("Linux", Some(true), Some("git version 2.25.1")),
        );
        assert_eq!(steps[layout.kuaid()].state, State::Ok);
        assert_eq!(steps[layout.git()].state, State::Bad);

        let mut steps = initial_steps(&target);
        fill_probe(&mut steps, &layout, &target, &probe("Linux", None, None));
        assert_eq!(steps[layout.kuaid()].state, State::Note);
        assert_eq!(steps[layout.git()].state, State::Bad);
        assert!(steps[layout.git()].raw.starts_with("sudo apt"));
    }

    /// 没有 git、git 太旧时给这台主机的系统用的命令：Windows 用 winget。
    #[test]
    fn 主机的_git_命令按系统给() {
        let target = target(0);
        let layout = Layout { jumps: 0 };
        let git_step = |os: &str, git: Option<&str>| {
            let mut steps = initial_steps(&target);
            fill_probe(&mut steps, &layout, &target, &probe(os, Some(true), git));
            steps.swap_remove(layout.git())
        };
        let missing = git_step("Windows", None);
        assert_eq!(missing.state, State::Bad);
        assert_eq!(
            missing.raw,
            "winget install --id Git.Git -e --source winget"
        );
        let old = git_step("Windows", Some("git version 2.25.1.windows.1"));
        assert_eq!(old.raw, "winget upgrade --id Git.Git -e --source winget");
        assert!(
            git_step("Linux", Some("git version 2.25.1"))
                .raw
                .contains("ppa:git-core")
        );

        assert_eq!(git_label(""), "未找到 git");
        assert_eq!(
            git_label("git version 2.53.0.windows.2"),
            "git 2.53.0.windows.2"
        );
    }

    /// ARM 的主机：系统对，这一版没带它的 kuaid。kuaid 那一步失败，不说「首次连接时自动安装」。
    #[test]
    fn 测试连接遇到不支持的_cpu_架构_kuaid_那一步失败() {
        let target = target(0);
        let layout = Layout { jumps: 0 };
        let mut steps = initial_steps(&target);
        let arm = HostTested {
            arch: "aarch64".into(),
            arch_supported: false,
            ..probe("Linux", Some(false), Some("git version 2.43.0"))
        };
        fill_probe(&mut steps, &layout, &target, &arm);
        assert_eq!(steps[layout.login()].state, State::Ok);
        assert_eq!(steps[layout.kuaid()].state, State::Bad);
        assert!(steps[layout.kuaid()].text.contains("aarch64"));
        assert!(!steps[layout.kuaid()].note.contains("自动安装"));
        assert_ne!(steps[layout.git()].state, State::Ok);
    }

    #[test]
    fn 测试连接遇到不支持的系统_kuaid_那一步失败_git_不查() {
        let target = target(0);
        let layout = Layout { jumps: 0 };
        let mut steps = initial_steps(&target);
        fill_probe(
            &mut steps,
            &layout,
            &target,
            &probe("Darwin", None, Some("git version 2.43.0")),
        );
        assert_eq!(steps[layout.login()].state, State::Ok);
        assert_eq!(steps[layout.kuaid()].state, State::Bad);
        assert!(steps[layout.kuaid()].text.contains("Darwin"));
        assert_eq!(steps[layout.git()].state, State::Skip);
    }

    #[test]
    fn 隐藏地址和用户名() {
        let mut redact = Redact { pairs: Vec::new() };
        redact.host("dev@10.0.3.17", "<主机 1>");
        redact.host("ops@bastion.example.com:2222", "<跳板机 1>");
        let text = "dev@10.0.3.17: Permission denied (publickey).\n\
                    经 ops@bastion.example.com:2222 · bastion.example.com 拒绝\n\
                    Connection to 203.0.113.8 port 22 timed out · git 2.43.0 · 1.2.3.4.5";
        let out = redact.apply(text);
        assert_eq!(
            out,
            "<主机 1>: Permission denied (publickey).\n\
             经 <跳板机 1> · <跳板机 1> 拒绝\n\
             Connection to <地址> port 22 timed out · git 2.43.0 · 1.2.3.4.5"
        );
        assert_eq!(hide_ipv4("at 10.0.0.1."), "at <地址>.");
        assert_eq!(hide_ipv4("v300.1.1.1"), "v300.1.1.1");
        assert_eq!(hide_ipv4("999.1.1.1"), "999.1.1.1");
    }

    /// 插件接入的主机填的每一样都藏：短的只换整个的词。
    #[test]
    fn 插件接入的填的几样都藏() {
        let mut redact = Redact { pairs: Vec::new() };
        let values = ["web", "deploy@box.internal:2200", "i-0abc", "2222"].map(String::from);
        redact.filled(&values, "<主机 1>");
        let out = redact.apply(
            "连接失败：容器 web 未运行（website、web_1 照旧）· deploy@box.internal:2200 · box.internal \
             拒绝 · 实例i-0abc，端口 2222，编号 12222",
        );
        assert_eq!(
            out,
            "连接失败：容器 <主机 1> 未运行（website、web_1 照旧）· <主机 1> · <主机 1> \
             拒绝 · 实例<主机 1>，端口 <主机 1>，编号 12222"
        );
    }

    /// 表里没有的（转接时目标的地址只在那台的名单里）：IPv6 和账号照样藏，时刻、路径不误伤。
    #[test]
    fn 表里没有的_ipv6_和账号也藏() {
        let redact = Redact { pairs: Vec::new() };
        let text = "root@[2001:db8::7]:22 拒绝 · fe80::1 · 2001:0db8:85a3:0000:0000:8a2e:0370:7334\n\
                    12-11 15:30:13 · fr_core::store · deploy@build.example.com: Permission denied";
        assert_eq!(
            redact.apply(text),
            "<用户>@[<地址>]:22 拒绝 · <地址> · <地址>\n\
             12-11 15:30:13 · fr_core::store · <用户>@build.example.com: Permission denied"
        );
        // 转接的目标：沿路的地址在表里
        let mut redact = Redact { pairs: Vec::new() };
        redact.host("ops@far.example.com", "<转接主机 1>");
        assert_eq!(
            redact.apply("ssh: connect to far.example.com: refused"),
            "ssh: connect to <转接主机 1>: refused"
        );
    }

    #[test]
    fn 报错去掉末尾的_ssh_原话() {
        let raw = "dev@h: Permission denied (publickey).";
        let message = format!("连接 dev@h：登录被拒绝（ssh：{raw}）");
        assert_eq!(without_raw(&message, raw), "连接 dev@h：登录被拒绝");
        assert_eq!(without_raw("连接失败", ""), "连接失败");
    }
}
