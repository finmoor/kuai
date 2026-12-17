//! 「管理此主机 → 连接」和「添加主机」（同电脑版 `fr-ssh/src/host_form.rs` 的主机名单那一种）：名单在
//! 连接它的那台主机上（`Store.servers`），表单填的是地址、用户名、登录方式、跳板机这些。私钥文件是那台
//! 主机上的路径，这里不查在不在。密码、口令经 `host.secret.*` 存在那台上，读不回来。

use fr_core::i18n::tr;
use fr_core::protocol::SecretStatus;
use fr_core::ssh::Target;
use fr_core::store::{Op, Server, Store};
use fr_core::tf;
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
    /// 名单里有没有它（别处移除了的没有）
    pub exists: bool,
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

/// `id`（新加的是空的）能不能把 `jump` 当跳板机：得是名单里的另一台，而且它不经 `id` 连接（不然绕圈）。
fn can_jump(store: &Store, id: &str, jump: &str) -> bool {
    jump != id
        && store.servers.iter().any(|server| server.id == jump)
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
        exists: server.is_some(),
        form,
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
    let mut at = millis;
    while store.servers.iter().any(|one| one.id == format!("s{at}")) {
        at += 1;
    }
    server.id = format!("s{at}");
    Ok(Saved {
        id: server.id.clone(),
        ops: vec![Op::AddServer { server }],
        secret: SecretJob::Keep,
        unbound: None,
        reconnect: false,
    })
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

/// 「移除主机…」的确认：标题、正文。
pub fn removal(store: &Store, id: &str) -> Option<(String, String)> {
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
    let repos = store
        .workspaces
        .iter()
        .flat_map(|workspace| workspace.repos.iter())
        .filter(|repo| repo.server.as_deref() == Some(id))
        .count();
    let repos = match repos {
        0 => String::new(),
        n => tf!("将从列表移除 {n} 个仓库。", n),
    };
    Some((
        tf!("移除主机 {name}？", name = server.name.as_str()),
        tf!(
            "{destination}\n{jump}{repos}主机上的内容不受影响。",
            destination = server.destination.as_str(),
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
    }
}

/// 测试的进展：还在测（`stage`：经跳板机时走到第几台）、登录上了（主机的情况）、失败了。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tested {
    Running {
        #[serde(default)]
        stage: Option<usize>,
    },
    Done(fr_core::protocol::HostTested),
    Failed {
        message: String,
        #[serde(default)]
        failure: Option<fr_core::protocol::DialFailure>,
    },
}

/// 登录用的是什么（给人看）。
fn auth_text(server: &Server) -> String {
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
/// `kuaid`：名单所在那台的 kuaid 版本（连接时装的就是它）。
pub fn checks(store: &Store, server: &Server, tested: &Tested, kuaid: &str) -> Vec<Check> {
    // 要经过的跳板机：表单里选的那台，和它自己要经过的
    let jumps: Vec<String> = match server.jump.as_deref() {
        Some(jump) => (route(store, jump).iter())
            .map(|one| one.name.clone())
            .chain(
                (store.servers.iter())
                    .find(|one| one.id == jump)
                    .map(|one| one.name.clone()),
            )
            .collect(),
        None => Vec::new(),
    };
    let n = jumps.len();
    let (login, host_kuaid, git) = (n, n + 1, n + 2);
    let mut steps: Vec<Check> = (jumps.iter())
        .map(|name| tf!("跳板机 {name}", name = name.as_str()))
        .chain([
            tf!("登录 {name}", name = server.name.as_str()),
            tr("主机 kuaid").to_string(),
            tr("主机 git").to_string(),
        ])
        .map(|name| Check {
            name,
            state: "wait",
            text: tr("检查中").to_string(),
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
        Tested::Failed { message, failure } => {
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
                    format!("{}{}", auth_text(server), tr("。请在主机设置中重填密码。"))
                }
                (true, false) => format!(
                    "{}{}",
                    auth_text(server),
                    tr("。请在主机设置中更换密钥或改用密码。")
                ),
                _ => String::new(),
            };
            steps[bad].set("bad", text, note);
            steps[bad].raw = raw;
            let why = match bad >= login {
                true => tr("登录失败"),
                false => tr("跳板机连接失败"),
            };
            for step in steps.iter_mut().skip(bad + 1) {
                step.skip(why);
            }
        }
        Tested::Done(probe) => {
            ok_jumps(&mut steps, n);
            steps[login].set("ok", tr("已登录"), auth_text(server));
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
            }),
        };
        let checks = checks(&store, &server, &failed, "2.20.0");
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
        let checks = super::checks(&store, &server, &done, "2.20.0");
        assert_eq!((checks[3].state, checks[4].state), ("note", "bad"));
        assert!(checks[4].raw.contains("ppa:git-core"));
    }
}
