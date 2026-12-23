//! 「管理此主机 → 连接」和「添加主机」（同电脑版 `fr-ssh/src/host_form.rs` 的主机名单那一种）：名单在
//! 连接它的那台主机上（`Store.servers`），表单填的是地址、用户名、登录方式、跳板机这些。私钥文件是那台
//! 主机上的路径，这里不查在不在。密码、口令经 `host.secret.*` 存在那台上，读不回来。

use fr_core::i18n::tr;
use fr_core::protocol::SecretStatus;
use fr_core::ssh::Target;
use fr_core::store::{Op, Server, Store};
use fr_core::tf;
use fr_front::servers::{self, ReachForm};
use serde::{Deserialize, Serialize};

/// 表单里填的。`id` 空的是新加的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnForm {
    pub id: String,
    pub address: String,
    pub port: String,
    pub user: String,
    /// 用密钥登录（不然是密码）
    pub key: bool,
    pub key_file: String,
    pub name: String,
    /// 跳板机的 id；空的是直接连接
    pub jump: String,
    pub start_dir: String,
    pub forward_agent: bool,
    pub auto_connect: bool,
}

/// 「跳板机」下拉的一项：`via` 是连到它要先经过的几台的名字。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JumpChoice {
    pub id: String,
    pub name: String,
    pub destination: String,
    pub via: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnView {
    pub form: ConnForm,
    pub jumps: Vec<JumpChoice>,
    pub disabled: bool,
    /// 让它停用着的那台：它自己，或要经过的跳板机里停用的头一台（同电脑版 `disabled_by`）
    pub blocker: Option<Blocker>,
    /// 名单里有没有它（别处移除了的没有）
    pub exists: bool,
}

/// 停用着、挡住连接的那台。`jump`：是跳板机（不是这台自己）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Blocker {
    pub id: String,
    pub name: String,
    pub jump: bool,
}

/// 让 `id` 停用着的是哪台：它自己，或者要经过的跳板机里停用的头一台。「启用」要发给它。
pub fn blocker(store: &Store, id: &str) -> Option<Blocker> {
    let server = store.servers.iter().find(|server| server.id == id)?;
    if server.disabled {
        return Some(Blocker {
            id: server.id.clone(),
            name: server.name.clone(),
            jump: false,
        });
    }
    (route(store, id).into_iter())
        .find(|jump| jump.disabled)
        .map(|jump| Blocker {
            id: jump.id.clone(),
            name: jump.name.clone(),
            jump: true,
        })
}

/// 这台主机用的私钥文件（密钥登录才有）。
fn key_file(server: &Server) -> Option<&str> {
    (!server.password_auth)
        .then_some(server.identity_file.as_deref())
        .flatten()
}

/// 名单里的 `id` 填成表单。
fn form_of(server: &Server) -> ConnForm {
    let target = Target::parse(&server.destination);
    ConnForm {
        id: server.id.clone(),
        address: target.host,
        port: target.port,
        user: target.user,
        key: !server.password_auth,
        key_file: server.identity_file.clone().unwrap_or_default(),
        name: server.name.clone(),
        jump: server.jump.clone().unwrap_or_default(),
        start_dir: server.start_dir.clone().unwrap_or_default(),
        forward_agent: server.forward_agent,
        auto_connect: !server.manual_connect,
    }
}

/// 连接 `id` 要先经过的几台（从直接连的那台起）。
fn route<'a>(store: &'a Store, id: &str) -> Vec<&'a Server> {
    store.route(id).map(|(_, via)| via).unwrap_or_default()
}

/// `id`（新加的是空的）能不能把 `jump` 当跳板机：得是名单里的另一台、用 SSH 连，而且它不经 `id` 连接（不然
/// 绕圈）。
fn can_jump(store: &Store, id: &str, jump: &str) -> bool {
    jump != id
        && (store.servers.iter()).any(|server| server.id == jump && server.reach.is_none())
        && !route(store, jump).iter().any(|server| server.id == id)
}

/// 跳板机能选的：停用的不能新选（已经选着的照列，免得下拉里找不到）。
fn jump_choices(store: &Store, id: &str, current: &str) -> Vec<JumpChoice> {
    (store.servers.iter())
        .filter(|server| can_jump(store, id, &server.id))
        .filter(|server| !server.disabled || server.id == current)
        .map(|server| JumpChoice {
            id: server.id.clone(),
            name: server.name.clone(),
            destination: server.destination.clone(),
            via: (route(store, &server.id).iter())
                .map(|jump| jump.name.clone())
                .collect(),
        })
        .collect()
}

/// 表单页：`id` 空的是添加。
pub fn conn_view(store: &Store, id: &str) -> ConnView {
    let server = store.servers.iter().find(|server| server.id == id);
    let form = match server {
        Some(server) => form_of(server),
        // 同电脑版：新加的默认用密钥登录
        None => ConnForm {
            key: true,
            auto_connect: true,
            ..ConnForm::default()
        },
    };
    ConnView {
        jumps: jump_choices(store, id, &form.jump),
        disabled: server.is_some_and(|server| server.disabled),
        blocker: blocker(store, id),
        exists: server.is_some(),
        form,
    }
}

/// 「高级选项」收着时那一行上写的改过的几项（同电脑版 host_form 的 summary）；都是默认值是 None。
pub fn advanced_summary(store: &Store, form: &ConnForm) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(choice) = (jump_choices(store, &form.id, &form.jump).into_iter())
        .find(|choice| !form.jump.is_empty() && choice.id == form.jump)
    {
        parts.push(tf!("经 {name}", name = choice.name.as_str()));
    }
    let dir = form.start_dir.trim();
    if !dir.is_empty() {
        parts.push(tf!("初始目录 {dir}", dir));
    }
    if form.forward_agent {
        parts.push(tr("转发 ssh-agent").to_string());
    }
    if !form.auto_connect {
        parts.push(tr("启动时不自动连接").to_string());
    }
    (!parts.is_empty()).then(|| parts.join(tr("，")))
}

/// 状态卡要的这一头的连接情况（网页的 `link`、握手）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LinkState {
    /// `live`、`connecting`（头一次或点了连接）、`lost`（断了，在重连）
    pub phase: String,
    /// 不再自己重连了（连了几次都不行）
    pub held: bool,
    /// 上次连不上的原因
    pub failure: Option<String>,
    /// 断了以后重连到第几次
    pub attempt: u32,
    pub version: String,
    /// 握手报的 `git --version`
    pub git: String,
    pub windows: bool,
    pub connect_ms: u64,
    /// 名单所在的那台（经它连）的名字；空的是登录的这台
    pub parent: String,
}

/// 状态卡（同电脑版 manager.rs `render_conn_card`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Card {
    /// 标题前的记号：`ok` 绿点、`warn` 黄点、`bad` 红点、`off` 灰点、`spin` 转圈
    pub mark: &'static str,
    pub title: String,
    pub detail: Option<String>,
    pub notice: Option<CardNotice>,
    /// 「连接」（主按钮）
    pub connect: bool,
    /// 「重新连接」
    pub reconnect: bool,
    /// 按钮行里的「诊断…」（提示框里有的不重复）
    pub diagnose: bool,
    /// 「停用」
    pub disable: bool,
    /// 「启用」：发给哪台、按钮上的字
    pub enable: Option<(String, String)>,
}

/// 状态卡里的提示框：连不上的原因，或连上了但 git 用不了。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardNotice {
    pub text: String,
    /// 黄的（git），不然红的
    pub warning: bool,
    /// 「复制命令」复制的
    pub command: Option<String>,
    /// 框里带「诊断…」
    pub diagnose: bool,
}

/// 连接用时（同电脑版 `connect_time`）。
fn connect_time(ms: u64) -> String {
    match ms {
        0..=999 => tf!("连接用时 {ms} 毫秒", ms),
        _ => tf!("连接用时 {s} 秒", s = format!("{:.1}", ms as f64 / 1000.)),
    }
}

/// 正在连时的那句话（同电脑版 `connecting_text`）：经跳板机的写头一台；网页不知道走到第几台。
fn connecting_text(store: &Store, id: &str, link: &LinkState) -> String {
    let jumps = route(store, id);
    if !link.parent.is_empty() {
        return match jumps.first() {
            Some(jump) => tf!("正在连接跳板机 {name}…", name = jump.name.as_str()),
            None => tf!("正在经由 {name} 连接…", name = link.parent.as_str()),
        };
    }
    // 连不上、在后台重试
    if link.phase == "lost" && link.attempt > 0 {
        return tf!(
            "正在重试（{retry}/{total}）…",
            retry = link.attempt,
            total = 5
        );
    }
    match jumps.first() {
        Some(jump) => tf!("正在连接跳板机 {name}…", name = jump.name.as_str()),
        None => tr("正在连接…").to_string(),
    }
}

/// 状态卡：连没连上、原因、能点哪几个按钮（同电脑版 `conn_state`、`render_conn_card`）。
pub fn card(store: &Store, id: &str, link: &LinkState) -> Card {
    if let Some(blocker) = blocker(store, id) {
        let (detail, label) = match blocker.jump {
            true => (
                tf!("跳板机 {name} 已停用", name = blocker.name.as_str()),
                tf!("启用 {name}", name = blocker.name.as_str()),
            ),
            false => (
                tr("主机上的终端和定时任务不受影响。").to_string(),
                tr("启用").to_string(),
            ),
        };
        return Card {
            mark: "off",
            title: tr("已停用").to_string(),
            detail: Some(detail),
            enable: Some((blocker.id, label)),
            ..Card::default()
        };
    }
    let failure = (link.failure.as_deref()).filter(|text| !text.trim().is_empty());
    let base = Card {
        // 插件自动列出的只读
        disable: store.found_by(id).is_none(),
        ..Card::default()
    };
    match link.phase.as_str() {
        "live" => {
            let text = tf!(
                "已连接 · kuaid {version} · {git} · {time}{installed}",
                version = link.version.as_str(),
                git = fr_core::git::label(&link.git),
                time = connect_time(link.connect_ms),
                installed = ""
            );
            let (title, detail) = match text.split_once(" · ") {
                Some((title, detail)) => (title.to_string(), Some(detail.to_string())),
                None => (text.clone(), None),
            };
            // 连上了但 git 用不了：黄点，下面说明怎么装
            let notice = git_warning(&link.git, link.windows).map(|(text, command)| CardNotice {
                text,
                warning: true,
                command: Some(command),
                diagnose: false,
            });
            Card {
                mark: if notice.is_some() { "warn" } else { "ok" },
                title,
                detail,
                notice,
                reconnect: true,
                diagnose: true,
                ..base
            }
        }
        // 断了（订阅断了，没说原因）：灰点「已断开」
        "lost" if failure.is_none() => Card {
            mark: "off",
            title: tr("已断开").to_string(),
            connect: true,
            diagnose: true,
            ..base
        },
        // 试了几次都不行，不再自己重连
        "lost" if link.held => Card {
            mark: "bad",
            title: tr("连接失败").to_string(),
            notice: failure.map(|text| CardNotice {
                text: text.to_string(),
                warning: false,
                command: None,
                diagnose: true,
            }),
            connect: true,
            ..base
        },
        // 正在连（后台重试的也是）：上次失败的原因和「诊断…」留着
        _ => {
            let notice = failure.map(|text| CardNotice {
                text: tf!("上次连接失败：{err}", err = text),
                warning: false,
                command: None,
                diagnose: true,
            });
            Card {
                mark: "spin",
                title: connecting_text(store, id, link),
                diagnose: notice.is_none(),
                notice,
                ..base
            }
        }
    }
}

/// 粘进主机地址的一整串拆成主机、用户名、端口（`用户名@地址:端口`、`ssh 用户名@地址 -p 端口`）；拆不出
/// 别的是 None，原样留着。
pub fn split_pasted(text: &str) -> Option<Target> {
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

/// 表单写成名单里的样子；没填对是 Err（提示）。上次打开的目录、停用、它是哪台电脑不在表单里，按原样留。
pub fn collect(form: &ConnForm) -> Result<Server, String> {
    let host = form.address.trim();
    // 主机地址那一格里写了整个 user@host:端口 的也认；单独填了的用户名、端口优先
    if !host.is_empty() && !Target::well_formed(host) {
        return Err(tr("主机地址格式不正确").to_string());
    }
    let mut target = Target::parse(host);
    if !form.user.trim().is_empty() {
        target.user = form.user.trim().to_string();
    }
    if !form.port.trim().is_empty() {
        target.port = form.port.trim().to_string();
    }
    if target.host.is_empty() {
        return Err(tr("请填写主机").to_string());
    }
    if !target.port.is_empty() && !target.port_ok() {
        return Err(tr("端口须为 1～65535 的整数").to_string());
    }
    let key = form.key_file.trim();
    if form.key && key.to_lowercase().ends_with(".pub") {
        return Err(tr("请选择私钥文件（非 .pub）").to_string());
    }
    let name = match form.name.trim() {
        "" => target.default_name(),
        name => name.to_string(),
    };
    let start_dir = form.start_dir.trim();
    Ok(Server {
        id: form.id.clone(),
        name,
        destination: target.compose(),
        forward_agent: form.forward_agent,
        password_auth: !form.key,
        // 换成密码登录时填过的私钥文件留着，换回来还在
        identity_file: (!key.is_empty()).then(|| key.to_string()),
        jump: (!form.jump.is_empty()).then(|| form.jump.clone()),
        start_dir: (!start_dir.is_empty()).then(|| start_dir.to_string()),
        manual_connect: !form.auto_connect,
        ..Server::default()
    })
}

/// 存着的密码、口令保存后要做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretJob {
    /// 不用动
    Keep,
    /// 存下这次填的
    Save,
    /// 点了「清除」：删掉
    Forget,
    /// 已经不作数了（登录方式、地址、私钥文件改了）：删掉，删不了就算了
    Drop,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Saved {
    pub ops: Vec<Op>,
    pub id: String,
    pub secret: SecretJob,
    /// 存着的密码、口令因为改了地址、私钥文件而清掉（要说一声）：`password` 或 `passphrase`
    pub unbound: Option<&'static str>,
    /// 登录参数变了：连着的断开，要重新连接
    pub reconnect: bool,
}

/// 选的跳板机还在、不绕圈。
fn jump_ok(store: &Store, server: &Server) -> Result<(), String> {
    let Some(jump) = server.jump.as_deref() else {
        return Ok(());
    };
    if !store.servers.iter().any(|one| one.id == jump) {
        return Err(tf!("未找到主机 {id}", id = jump));
    }
    match can_jump(store, &server.id, jump) {
        true => Ok(()),
        false => Err(tf!(
            "主机 {name} 的跳板机设置有循环",
            name = server.name.as_str()
        )),
    }
}

fn login_of(server: &Server) -> (&str, Option<&str>, bool, Option<&str>, bool) {
    (
        &server.destination,
        server.jump.as_deref(),
        server.password_auth,
        key_file(server),
        server.forward_agent,
    )
}

fn same_binding(old: &Server, new: &Server) -> bool {
    match new.password_auth {
        true => new.destination == old.destination,
        false => new.identity_file == old.identity_file,
    }
}

/// 保存改已有的主机：只把表单里改过的字段（和载入时的 `base` 比）套到名单里现在的样子上，没动的字段
/// 保留别处刚改的值。`secret`：这次填的密码、口令；`forget`：点了「清除」；`saved`：存着的情况。
pub fn save(
    store: &Store,
    base: &ConnForm,
    form: &ConnForm,
    secret: &str,
    forget: bool,
    saved: SecretStatus,
) -> Result<Saved, String> {
    let now = (store.servers.iter())
        .find(|server| server.id == form.id)
        .ok_or_else(|| tf!("未找到主机 {id}", id = form.id.as_str()))?;
    let mine = collect(form)?;
    let base = collect(base)?;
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
        password_auth,
        identity_file,
        jump,
        start_dir,
        manual_connect
    );
    jump_ok(store, &merged)?;
    // 密码只对原来的地址作数，口令只对原来的私钥文件作数：改了就不留，不然旧密码会自动交给新地址
    let bound = same_binding(now, &merged);
    let keep = matches!(saved, SecretStatus::Usable | SecretStatus::Unknown)
        && merged.password_auth == now.password_auth
        && bound
        && !forget;
    let job = if !secret.is_empty() {
        SecretJob::Save
    } else if forget {
        SecretJob::Forget
    } else if saved != SecretStatus::Absent && !keep {
        SecretJob::Drop
    } else {
        SecretJob::Keep
    };
    let unbound = (saved == SecretStatus::Usable
        && secret.is_empty()
        && !forget
        && merged.password_auth == now.password_auth
        && !bound)
        .then_some(match merged.password_auth {
            true => "password",
            false => "passphrase",
        });
    Ok(Saved {
        reconnect: login_of(now) != login_of(&merged),
        id: merged.id.clone(),
        ops: vec![Op::SetServer { server: merged }],
        secret: job,
        unbound,
    })
}

/// 添加：存成一台新的（`id` 照电脑版，`s` 加毫秒数，和已有的重了往后挪）。
pub fn add(store: &Store, form: &ConnForm, millis: u64) -> Result<Saved, String> {
    let mut server = collect(&ConnForm {
        id: String::new(),
        ..form.clone()
    })?;
    jump_ok(store, &server)?;
    server.id = new_id(store, millis);
    Ok(added(server))
}

fn new_id(store: &Store, millis: u64) -> String {
    (millis..)
        .map(|at| format!("s{at}"))
        .find(|id| !store.servers.iter().any(|one| one.id == *id))
        .unwrap_or_default()
}

fn added(server: Server) -> Saved {
    Saved {
        id: server.id.clone(),
        ops: vec![Op::AddServer { server }],
        secret: SecretJob::Keep,
        unbound: None,
        reconnect: false,
    }
}

/// 保存插件接入的一台（[`servers::save_reach`]）：`form.id` 空的是添加，`base` 是打开表单时的样子。
pub fn save_reach(
    store: &Store,
    machine: &str,
    form: &ReachForm,
    base: Option<&ReachForm>,
    millis: u64,
) -> Result<Saved, String> {
    if form.id.is_empty() {
        let id = new_id(store, millis);
        return servers::save_reach(store, machine, form, None, &id).map(added);
    }
    let now = (store.servers.iter())
        .find(|server| server.id == form.id)
        .ok_or_else(|| tf!("未找到主机 {id}", id = form.id.as_str()))?;
    let server = servers::save_reach(store, machine, form, base, &form.id)?;
    Ok(Saved {
        reconnect: now.reach != server.reach,
        ops: vec![Op::SetServer {
            server: server.clone(),
        }],
        ..added(server)
    })
}

/// 自动列出的 `id` 另存一份；不是列出来的是 None。
pub fn keep(store: &Store, id: &str, name: &str, millis: u64) -> Option<Saved> {
    servers::keep_server(store, id, &new_id(store, millis), name).map(added)
}

/// 停用、启用：只改这一项。
pub fn set_disabled(store: &Store, id: &str, disabled: bool) -> Option<Vec<Op>> {
    let server = store.servers.iter().find(|server| server.id == id)?;
    Some(vec![Op::SetServer {
        server: Server {
            disabled,
            ..server.clone()
        },
    }])
}

/// 「移除主机…」的确认：标题、正文。`repos`：这台主机自己的仓库列表有几个（去重后的；不知道是 None，
/// 不写个数），同电脑版 `remove_host`。
pub fn removal(store: &Store, id: &str, repos: Option<usize>) -> Option<(String, String)> {
    let server = store.servers.iter().find(|server| server.id == id)?;
    let users: Vec<&str> = (store.servers.iter())
        .filter(|one| one.jump.as_deref() == Some(id))
        .map(|one| one.name.as_str())
        .collect();
    let jump = match users.is_empty() {
        true => String::new(),
        false => tf!(
            "{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n",
            names = users.join(tr("、"))
        ),
    };
    let repos = match repos {
        Some(n) if n > 0 => tf!("将从列表移除 {n} 个仓库。", n),
        _ => String::new(),
    };
    Some((
        tf!("移除主机 {name}？", name = server.name.as_str()),
        tf!(
            "{destination}\n{jump}{repos}主机上的内容不受影响。",
            destination = server.shown_target(),
            jump,
            repos
        ),
    ))
}

/// 「测试连接」的一步：`state` 是 `wait`、`ok`、`bad`、`skip`、`note`；`raw` 是 ssh 的原话或要运行的命令。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Check {
    pub name: String,
    pub state: &'static str,
    pub text: String,
    pub note: String,
    pub raw: String,
    /// 没检查的原因（复制出去时写在括号里）
    pub why: String,
}

impl Check {
    fn set(&mut self, state: &'static str, text: impl Into<String>, note: impl Into<String>) {
        (self.state, self.text, self.note) = (state, text.into(), note.into());
    }

    fn skip(&mut self, why: &str) {
        let text = match why.is_empty() {
            true => tr("未检查").to_string(),
            false => tf!("未检查：{why}", why),
        };
        self.set("skip", text, "");
        self.why = why.to_string();
    }
}

/// 测试的进展：还在测（`stage`：经跳板机时走到第几台）、登录上了（主机的情况）、真的连上了（诊断已保存的
/// 主机，握手的结果）、失败了（`after`：登录上以后才出的错，没有登录阶段的细节）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tested {
    Running {
        #[serde(default)]
        stage: Option<usize>,
    },
    Done(fr_core::protocol::HostTested),
    Connected {
        version: String,
        #[serde(default)]
        git: String,
        #[serde(default)]
        windows: bool,
        #[serde(default)]
        daemon: bool,
    },
    Failed {
        message: String,
        #[serde(default)]
        failure: Option<fr_core::protocol::DialFailure>,
        #[serde(default)]
        after: bool,
    },
}

/// 登录用的是什么（给人看）；不经 SSH 的是接入方式的名字 `way`。
fn auth_text(server: &Server, way: &str) -> String {
    if server.reach.is_some() {
        return way.to_string();
    }
    match (server.password_auth, server.identity_file.as_deref()) {
        (true, _) => tr("密码").to_string(),
        (false, Some(file)) => tf!("密钥 {file}", file),
        (false, None) => tr("SSH 默认密钥（~/.ssh、ssh-agent）").to_string(),
    }
}

/// 主机上的 git（`git --version` 的输出，空的是没找到）：没有、太旧时给出这台主机的系统用的安装命令。
fn git_check(check: &mut Check, raw: &str, windows: bool) {
    let (major, minor, _) = fr_core::git::MIN_VERSION;
    let minimum = tf!("最低要求 {v}", v = format!("{major}.{minor}"));
    match fr_core::git::parse_version(raw) {
        Some(version) => match fr_core::git::too_old(Some(version)) {
            Some(old) => {
                let (how, command) = fr_core::git::install_command(windows, true);
                check.set(
                    "bad",
                    tf!("{old}，版本过低", old),
                    format!("{minimum} · {how}"),
                );
                check.raw = command.into();
            }
            None => {
                let (major, minor, patch) = version;
                check.set("ok", format!("{major}.{minor}.{patch}"), minimum)
            }
        },
        None => {
            let (how, command) = fr_core::git::install_command(windows, false);
            check.set("bad", tr("主机上未找到 git"), how);
            check.raw = command.into();
        }
    }
}

/// 连接失败时 ssh 原话前面的那句（报错末尾带着「（ssh：…）」的去掉）。
fn without_raw(message: &str, raw: &str) -> String {
    let raw = raw.trim();
    match (raw.is_empty(), message.find(raw)) {
        (false, Some(at)) => {
            let head = &message[..at];
            let cut = head.rfind(['（', '(']).unwrap_or(head.len());
            message[..cut].trim_end().to_string()
        }
        _ => message.to_string(),
    }
}

/// 「测试连接」各步（同电脑版的诊断：跳板机、登录、主机 kuaid、主机 git）。`server` 是表单写成的；
/// `kuaid`：名单所在那台的 kuaid 版本（连接时装的就是它）；`way`：不经 SSH 的，接入方式的名字。
pub fn checks(
    store: &Store,
    server: &Server,
    tested: &Tested,
    kuaid: &str,
    way: &str,
) -> Vec<Check> {
    let reached = server.reach.is_some();
    // 不经 SSH 的没有登录这一步
    let entered = tr(if reached { "已连接" } else { "已登录" });
    // 要经过的跳板机：表单里选的那台，和它自己要经过的
    let jumps: Vec<String> = (jumps_of(store, server).iter())
        .map(|one| one.name.clone())
        .collect();
    let n = jumps.len();
    let (login, host_kuaid, git) = (n, n + 1, n + 2);
    let mut steps: Vec<Check> = (jumps.iter())
        .map(|name| tf!("跳板机 {name}", name = name.as_str()))
        .chain([
            match reached {
                true => tf!("连接 {name}", name = server.name.as_str()),
                false => tf!("登录 {name}", name = server.name.as_str()),
            },
            tr("主机 kuaid").to_string(),
            tr("主机 git").to_string(),
        ])
        .map(|name| Check {
            name,
            state: "wait",
            text: tr("正在检查…").to_string(),
            ..Check::default()
        })
        .collect();
    let ok_jumps = |steps: &mut Vec<Check>, upto: usize| {
        for step in steps.iter_mut().take(upto.min(n)) {
            step.set("ok", tr("已连接"), "");
        }
    };
    match tested {
        Tested::Running { stage } => ok_jumps(&mut steps, stage.unwrap_or(0)),
        // 登录上以后出的错（启动不了 kuaid、握手不成）：同电脑版 `Fault::After`
        Tested::Failed {
            message,
            failure: None,
            after: true,
        } => {
            ok_jumps(&mut steps, n);
            steps[login].set("ok", entered, auth_text(server, way));
            steps[host_kuaid].set("bad", message.as_str(), "");
            steps[git].skip(tr("kuaid 未启动"));
        }
        Tested::Connected {
            version,
            git: raw,
            windows,
            daemon,
        } => {
            ok_jumps(&mut steps, n);
            steps[login].set("ok", entered, auth_text(server, way));
            let note = if *daemon { tr("常驻进程") } else { "" };
            steps[host_kuaid].set("ok", version.as_str(), note);
            git_check(&mut steps[git], raw, *windows);
        }
        Tested::Failed {
            message, failure, ..
        } => {
            let raw = failure.as_ref().map(|f| f.ssh.clone()).unwrap_or_default();
            let text = match failure.as_ref().map(|f| f.reason.trim()) {
                Some(reason) if !reason.is_empty() => reason.to_string(),
                _ => without_raw(message, &raw),
            };
            use fr_core::protocol::FailedAt;
            let bad = match failure.as_ref().map(|f| f.at) {
                Some(FailedAt::Jump(index)) => {
                    ok_jumps(&mut steps, index);
                    index.min(n.saturating_sub(1))
                }
                Some(FailedAt::Forward(index)) => {
                    ok_jumps(&mut steps, index + 1);
                    (index + 1).min(login)
                }
                _ => {
                    ok_jumps(&mut steps, n);
                    login
                }
            };
            // 换密钥、改密码只对登录被拒绝有用
            let denied = failure.as_ref().is_some_and(|f| f.denied);
            let note = match (bad == login && denied, server.password_auth) {
                (true, true) => {
                    let note = tr("。请在主机设置中重填密码。");
                    format!("{}{note}", auth_text(server, way))
                }
                (true, false) => format!(
                    "{}{}",
                    auth_text(server, way),
                    tr("。请在主机设置中更换密钥或改用密码。")
                ),
                _ => String::new(),
            };
            steps[bad].set("bad", text, note);
            steps[bad].raw = raw;
            let why = match bad >= login {
                true if reached => tr("连接失败"),
                true => tr("登录失败"),
                false => tr("跳板机连接失败"),
            };
            for step in steps.iter_mut().skip(bad + 1) {
                step.skip(why);
            }
        }
        Tested::Done(probe) => {
            ok_jumps(&mut steps, n);
            steps[login].set("ok", entered, auth_text(server, way));
            let system = format!("{} {}", probe.os, probe.arch);
            let check = &mut steps[host_kuaid];
            if !probe.supported {
                let os = probe.os.as_str();
                check.set(
                    "bad",
                    tf!("不支持 {os}，仅支持 Linux 和 Windows 主机", os),
                    "",
                );
                steps[git].skip(tr("主机无法运行 kuaid"));
                return steps;
            }
            if !probe.arch_supported && probe.kuaid != Some(true) {
                let arch = probe.arch.as_str();
                check.set(
                    "bad",
                    tf!("安装包未包含 {arch} 架构的 kuaid", arch),
                    tf!(
                        "{system} · 无法安装；主机上已有可用的 kuaid 时仍可连接",
                        system
                    ),
                );
                steps[git].skip(tr("主机无法运行 kuaid"));
                return steps;
            }
            match probe.kuaid {
                Some(true) => check.set(
                    "ok",
                    tf!("已安装 {version}", version = kuaid),
                    tf!("{system} · 测试连接不启动 kuaid", system),
                ),
                Some(false) => check.set(
                    "note",
                    tr("尚未安装"),
                    tf!("{system} · 保存后首次连接时自动安装", system),
                ),
                None => check.set("note", tr("未检查"), system),
            }
            // 测试连接报的系统名首字母大写（`Windows`）
            git_check(
                &mut steps[git],
                probe.git.as_deref().unwrap_or_default(),
                probe.os == "Windows",
            );
        }
    }
    steps
}

/// 状态卡上主机 git 的提醒（太旧、没装时）：说明和要运行的命令；没问题是 None。`raw` 是握手报的。
pub fn git_warning(raw: &str, windows: bool) -> Option<(String, String)> {
    let (major, minor, _) = fr_core::git::MIN_VERSION;
    let minimum = format!("{major}.{minor}");
    match fr_core::git::parse_version(raw) {
        Some(version) => fr_core::git::too_old(Some(version)).map(|old| {
            let (how, command) = fr_core::git::install_command(windows, true);
            (
                tf!(
                    "主机 Git {old}（最低 {minimum}），无法打开仓库。请升级 Git 后重新连接。{how}",
                    old,
                    minimum,
                    how
                ),
                command.to_string(),
            )
        }),
        None => {
            let (how, command) = fr_core::git::install_command(windows, false);
            Some((
                tf!(
                    "主机上未找到 Git，无法打开仓库。请安装 Git 后重新连接。{how}",
                    how
                ),
                command.to_string(),
            ))
        }
    }
}

/// 连 `server` 依次要经过的跳板机（表单里选的那台和它自己要经过的）。
fn jumps_of<'a>(store: &'a Store, server: &Server) -> Vec<&'a Server> {
    match server.jump.as_deref() {
        Some(jump) => (route(store, jump).into_iter())
            .chain(store.servers.iter().find(|one| one.id == jump))
            .collect(),
        None => Vec::new(),
    }
}

fn state_text(state: &str) -> &'static str {
    match state {
        "ok" => tr("通过"),
        "bad" => tr("失败"),
        "skip" => tr("未检查"),
        "note" => tr("提示"),
        _ => tr("检查中"),
    }
}

/// 复制出去的诊断信息（同电脑版 diagnose.rs 的 `report`）：`head` 是开头（版本、诊断时间，网页拼好的），
/// `errors` 是最近的错误（一行一条），`hide` 时隐去主机地址和用户名；`home` 是名单所在那台的主目录。
#[allow(clippy::too_many_arguments)]
pub fn report(
    store: &Store,
    server: &Server,
    tested: &Tested,
    kuaid: &str,
    way: &str,
    head: &str,
    errors: &[String],
    hide: bool,
    home: &str,
) -> String {
    let jumps = jumps_of(store, server);
    let mut place = match (way, hide) {
        ("", _) => server.destination.clone(),
        (way, true) => way.to_string(),
        (way, false) => format!("{way} {}", server.shown_target()),
    };
    if !jumps.is_empty() {
        let list: Vec<&str> = jumps.iter().map(|jump| jump.destination.as_str()).collect();
        place = tf!("{place}，经 {jumps}", place, jumps = list.join(" → "));
    }
    let mut text = format!("{head}\n");
    text.push_str(&tf!(
        "主机 {name}（{place}）",
        name = server.name.as_str(),
        place
    ));
    text.push('\n');
    for step in checks(store, server, tested, kuaid, way) {
        let state = state_text(step.state);
        text.push_str(&match (step.state, step.why.is_empty()) {
            ("skip", true) => format!("  [{state}] {}\n", step.name),
            ("skip", false) => format!("  [{state}] {}（{}）\n", step.name, step.why),
            _ => format!("  [{state}] {}：{}\n", step.name, step.text),
        });
        if !step.note.is_empty() {
            text.push_str(&format!("        {}\n", step.note));
        }
        for line in step.raw.lines().filter(|line| !line.trim().is_empty()) {
            let from = if way.is_empty() { "ssh：" } else { "" };
            text.push_str(&format!("        {from}{}\n", line.trim()));
        }
    }
    text.push('\n');
    text.push_str(&tf!("最近的错误（最多 {n} 条）", n = 20));
    text.push('\n');
    match errors.is_empty() {
        true => text.push_str(&format!("  {}\n", tr("无"))),
        false => {
            for line in errors {
                text.push_str(&format!("  {}\n", line.replace(['\r', '\n'], " ")));
            }
        }
    }
    if !hide {
        return text;
    }
    let mut redact = Redact::default();
    redact.home(home);
    redact.host(
        &server.destination,
        &format!("<{}>", tf!("主机 {n}", n = 1)),
    );
    for (ix, jump) in jumps.iter().enumerate() {
        let label = format!("<{}>", tf!("跳板机 {n}", n = ix + 1));
        redact.host(&jump.destination, &label);
    }
    redact.apply(&text)
}

/// 复制前把主机地址、用户名换掉（照电脑版 diagnose.rs 的 `Redact`）：主机写成「主机 1」，主目录写成
/// `…/<用户>`，IPv4、IPv6 地址写成 `<地址>`，`账号@` 写成 `<用户>@`。
#[derive(Default)]
struct Redact {
    /// 要换的字和换成什么，长的在前
    pairs: Vec<(String, String)>,
}

impl Redact {
    fn add(&mut self, from: &str, to: &str) {
        if from.trim().is_empty() || self.pairs.iter().any(|(f, _)| f == from) {
            return;
        }
        self.pairs.push((from.to_string(), to.to_string()));
        self.pairs
            .sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    }

    /// 主目录（`C:\Users\名字`、`/home/名字`）的最后一段换成 `<用户>`。
    fn home(&mut self, home: &str) {
        let sep = if home.contains('\\') { '\\' } else { '/' };
        let home = home.trim_end_matches(sep);
        if let Some((base, _)) = home.rsplit_once(sep) {
            let hidden = format!("{base}{sep}<{}>", tr("用户"));
            if sep == '\\' {
                self.add(&home.replace('\\', "/"), &hidden.replace('\\', "/"));
            }
            self.add(home, &hidden);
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
        for (from, to) in &self.pairs {
            out = out.replace(from, to);
        }
        hide_accounts(&hide_ipv6(&hide_ipv4(&out)))
    }
}

/// 文字里的 IPv6 地址换成 `<地址>`（带 `::` 或有 7 个冒号的；时刻、`a::b` 这样的不算）。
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

/// 文字里 `账号@主机` 的账号换成 `<用户>`。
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
        let starts = chars[i].is_ascii_digit()
            && (i == 0 || !(chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '.'));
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
    let more = |c: Option<&char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    match chars.get(at) {
        Some('.') if more(chars.get(at + 1)) => None,
        c if more(c) => None,
        _ => Some(at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let server = |id: &str, jump: Option<&str>| Server {
            id: id.into(),
            name: id.to_uppercase(),
            destination: format!("u@{id}.lan"),
            jump: jump.map(str::to_string),
            password_auth: true,
            ..Server::default()
        };
        Store {
            servers: vec![server("a", None), server("b", Some("a"))],
            ..Store::default()
        }
    }

    #[test]
    fn 跳板机不能绕圈() {
        let store = store();
        let ids = |id: &str| -> Vec<String> {
            jump_choices(&store, id, "")
                .into_iter()
                .map(|choice| choice.id)
                .collect()
        };
        assert_eq!(ids("a"), Vec::<String>::new(), "b 经 a 连，a 不能经 b");
        assert_eq!(ids("b"), vec!["a"]);
        assert_eq!(ids(""), vec!["a", "b"]);
        assert_eq!(jump_choices(&store, "", "")[1].via, vec!["A"]);
    }

    #[test]
    fn 保存只套改过的字段_改地址清掉密码() {
        let store = store();
        let base = conn_view(&store, "b").form;
        let mut mine = base.clone();
        mine.address = "b2.lan".into();
        // 别处在这期间改了名字：不被旧表单盖回去
        let mut now = store.clone();
        now.servers[1].name = "别处改的".into();
        let saved = save(&now, &base, &mine, "", false, SecretStatus::Usable).unwrap();
        let Op::SetServer { server } = &saved.ops[0] else {
            panic!()
        };
        assert_eq!(server.destination, "u@b2.lan");
        assert_eq!(server.name, "别处改的");
        assert_eq!(saved.secret, SecretJob::Drop);
        assert_eq!(saved.unbound, Some("password"));
        assert!(saved.reconnect);
        // 只改名字：密码留着、不用重连
        let mut named = base.clone();
        named.name = "新名字".into();
        let saved = save(&store, &base, &named, "", false, SecretStatus::Usable).unwrap();
        assert_eq!((saved.secret, saved.reconnect), (SecretJob::Keep, false));
    }

    #[test]
    fn 表单校验和粘贴拆分() {
        let form = |address: &str, port: &str| ConnForm {
            address: address.into(),
            port: port.into(),
            ..ConnForm::default()
        };
        assert_eq!(collect(&form("", "")).unwrap_err(), "请填写主机");
        assert_eq!(
            collect(&form("h", "70000")).unwrap_err(),
            "端口须为 1～65535 的整数"
        );
        let server = collect(&form("root@h.lan", "2222")).unwrap();
        assert_eq!(server.destination, "ssh://root@h.lan:2222");
        let pasted = split_pasted("ssh root@1.2.3.4 -p 2200").unwrap();
        assert_eq!(
            (pasted.user.as_str(), pasted.port.as_str()),
            ("root", "2200")
        );
        assert!(split_pasted("h.lan").is_none());
        let added = add(&store(), &form("c.lan", ""), 7).unwrap();
        assert_eq!(added.id, "s7");
    }

    #[test]
    fn 状态卡_停用的跳板机_断开() {
        let mut off = store();
        off.servers[0].disabled = true;
        let live = LinkState {
            phase: "live".into(),
            ..LinkState::default()
        };
        let card = super::card(&off, "b", &live);
        assert_eq!(card.title, "已停用");
        assert_eq!(card.detail.as_deref(), Some("跳板机 A 已停用"));
        assert_eq!(card.enable, Some(("a".into(), "启用 A".into())));
        let held = LinkState {
            phase: "lost".into(),
            held: true,
            failure: Some("x".into()),
            ..LinkState::default()
        };
        let card = super::card(&store(), "b", &held);
        assert_eq!(
            (card.mark, card.connect, card.diagnose),
            ("bad", true, false)
        );
        assert!(card.notice.is_some_and(|notice| notice.diagnose));
        let lost = LinkState {
            phase: "lost".into(),
            ..LinkState::default()
        };
        assert_eq!(super::card(&store(), "b", &lost).title, "已断开");
        // 后台重试：不给「连接」，上次的原因留着
        let retry = LinkState {
            phase: "lost".into(),
            attempt: 2,
            failure: Some("x".into()),
            ..LinkState::default()
        };
        let card = super::card(&store(), "a", &retry);
        assert_eq!((card.mark, card.connect), ("spin", false));
        assert_eq!(card.title, "正在重试（2/5）…");
    }

    #[test]
    fn 复制诊断信息隐去地址() {
        let store = store();
        let server = store.servers[1].clone();
        let tested = Tested::Failed {
            message: "连不上 10.0.0.8".into(),
            failure: None,
            after: false,
        };
        let text = report(
            &store,
            &server,
            &tested,
            "2.21.0",
            "",
            "Kuai\n",
            &[],
            true,
            "/home/u",
        );
        assert!(
            text.contains("<主机 1>") && text.contains("<跳板机 1>"),
            "{text}"
        );
        assert!(
            !text.contains("b.lan") && !text.contains("10.0.0.8"),
            "{text}"
        );
        let plain = report(
            &store,
            &server,
            &tested,
            "2.21.0",
            "",
            "Kuai\n",
            &[],
            false,
            "",
        );
        assert!(plain.contains("u@b.lan"));
    }

    #[test]
    fn 不经_ssh_的_诊断写连接_不写登录() {
        let server = Server {
            id: "s1".into(),
            name: "网站".into(),
            reach: Some(fr_core::store::Reach {
                plugin: "docker-reach".into(),
                id: "docker".into(),
                values: [("container".to_string(), "web".into())].into(),
            }),
            ..Server::default()
        };
        let store = Store {
            servers: vec![server.clone()],
            ..Store::default()
        };
        let failed = Tested::Failed {
            message: "容器 web 未运行".into(),
            failure: None,
            after: false,
        };
        let steps = checks(&store, &server, &failed, "2.24.0", "Docker 容器");
        assert_eq!(
            (steps[0].name.as_str(), steps[0].state),
            ("连接 网站", "bad")
        );
        assert_eq!(steps[1].why, "连接失败");
        let done = Tested::Done(fr_core::protocol::HostTested {
            os: "Linux".into(),
            arch: "x86_64".into(),
            supported: true,
            arch_supported: true,
            ..Default::default()
        });
        let steps = checks(&store, &server, &done, "2.24.0", "Docker 容器");
        let first = (steps[0].text.as_str(), steps[0].note.as_str());
        assert_eq!(first, ("已连接", "Docker 容器"));
        // 复制出去的：平常写填的几样，隐去地址时只写接入方式
        let copied = |hide: bool| {
            let way = "Docker 容器";
            report(&store, &server, &failed, "2.24.0", way, "", &[], hide, "")
        };
        assert!(copied(false).contains("主机 网站（Docker 容器 web）"));
        assert!(copied(true).contains("主机 网站（Docker 容器）"));
    }

    #[test]
    fn 自动列出的主机只读_不能当跳板机() {
        let listed = Server {
            id: "docker-reach.containers.web".into(),
            name: "web".into(),
            reach: Some(fr_core::store::Reach::default()),
            ..Server::default()
        };
        let mut store = store();
        store.servers.push(Server {
            id: "r".into(),
            ..listed.clone()
        });
        store.found = vec![fr_core::store::Found {
            id: "docker-reach/containers".into(),
            servers: vec![listed.clone()],
            ..Default::default()
        }];
        let live = LinkState {
            phase: "live".into(),
            ..LinkState::default()
        };
        assert!(!card(&store, &listed.id, &live).disable);
        assert!(card(&store, "r", &live).disable);
        assert!(!can_jump(&store, "", "r") && can_jump(&store, "", "a"));
        // 另存一份：新的编号，照旧接入
        let saved = keep(&store, &listed.id, "网站", 7).unwrap();
        assert_eq!((saved.id.as_str(), saved.reconnect), ("s7", false));
        assert!(matches!(&saved.ops[..], [Op::AddServer { server }] if server.reach.is_some()));
        assert!(keep(&store, "r", "网站", 7).is_none());
    }

    #[test]
    fn 测试连接各步() {
        let store = store();
        let mut server = collect(&ConnForm {
            address: "c.lan".into(),
            jump: "b".into(),
            ..ConnForm::default()
        })
        .unwrap();
        server.name = "C".into();
        let names = |checks: &[Check]| -> Vec<(String, &'static str)> {
            checks.iter().map(|c| (c.name.clone(), c.state)).collect()
        };
        // 经 b 连，b 又经 a：两台跳板机
        let failed = Tested::Failed {
            message: "x".into(),
            failure: Some(fr_core::protocol::DialFailure {
                at: fr_core::protocol::FailedAt::Login,
                ssh: String::new(),
                reason: "登录被拒绝".into(),
                denied: true,
                unfetched: false,
            }),
            after: false,
        };
        let checks = checks(&store, &server, &failed, "2.20.0", "");
        assert_eq!(
            names(&checks),
            [
                ("跳板机 A".to_string(), "ok"),
                ("跳板机 B".to_string(), "ok"),
                ("登录 C".to_string(), "bad"),
                ("主机 kuaid".to_string(), "skip"),
                ("主机 git".to_string(), "skip"),
            ]
        );
        assert!(checks[2].note.contains("请在主机设置中重填密码"));
        let done = Tested::Done(fr_core::protocol::HostTested {
            os: "Linux".into(),
            arch: "x86_64".into(),
            supported: true,
            arch_supported: true,
            kuaid: Some(false),
            git: Some("git version 2.25.1".into()),
        });
        let checks = super::checks(&store, &server, &done, "2.20.0", "");
        assert_eq!((checks[3].state, checks[4].state), ("note", "bad"));
        assert!(checks[4].raw.contains("ppa:git-core"));
    }
}
