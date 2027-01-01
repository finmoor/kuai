//! 常驻进程本身：`status`、`daemon`、`autostart`、`paths`、`log`、`quota`、`api`、`version`。

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::printable;
use fr_core::program::Program;
use fr_core::protocol::{
    DaemonPath, DaemonStatus, LogAsk, LogLines, Logon, LogonReply, LogonState, method as m,
};
use fr_core::quota::{Account, Quota, QuotaAsk, Reset};
use fr_core::store::Op;
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{
    ApiArgs, AutostartCmd, DaemonCmd, KindArg, LogArgs, OnOffArg, PasswordCmd, QuotaArgs, QuotaCmd,
};
use super::client::{self, Client};
use super::out::{self, Ctx, Table};

/// 换程序、重启后等新的常驻进程最多这么久
const RESTART_WAIT: Duration = Duration::from_secs(15);

pub fn status(ctx: &Ctx) -> Result<()> {
    let Some(mut client) = Client::running()? else {
        if ctx.json {
            out::json(&json!({ "running": false }))?;
        } else if !ctx.quiet {
            errln!("{}", tr("常驻进程未运行"));
        }
        return Err(out::Fail {
            code: out::FAILED,
            message: String::new(),
        }
        .into());
    };
    let status: DaemonStatus = client.call_as(m::DAEMON_STATUS, json!({}))?;
    let sessions = super::session::list_sessions(&mut client)?;
    let count = |kind: KindArg| {
        (sessions.iter())
            .filter(|info| super::session::kind_of(info) == kind)
            .count()
    };
    let (terms, ssh, chat) = (
        count(KindArg::Terminal),
        count(KindArg::Ssh),
        count(KindArg::Chat),
    );
    if ctx.json {
        let mut value = serde_json::to_value(&status)?;
        // 旧版 kuaid 报的代理地址带着密码
        if let Some(proxy) = &status.proxy {
            value["proxy"]["url"] = json!(fr_core::proxy::shown(&proxy.url));
        }
        value["running"] = json!(true);
        value["sessions"] = json!({ "terminal": terms, "ssh": ssh, "chat": chat });
        return out::json(&value);
    }
    if ctx.quiet {
        return Ok(());
    }
    let autostart = match (status.autostart, status.autostart_error.as_str()) {
        (Some(on), _) => out::yes_no(on),
        (None, "") => String::new(),
        (None, error) => tf!("无法设置：{error}", error = error),
    };
    let clock = &status.clock;
    let logon = status.logon.as_ref().map(logon_text);
    let mut fields = vec![
        (
            tr("版本"),
            version_text(&status.info.version, &status.info.build),
        ),
        (tr("进程号"), status.info.pid.to_string()),
        (tr("运行时长"), out::span(status.uptime)),
        // 自己这一条不算
        (
            tr("客户端"),
            status.info.clients.saturating_sub(1).to_string(),
        ),
        (
            tr("会话"),
            tf!(
                "终端 {terms} · SSH {ssh} · 对话 {chat}",
                terms = terms,
                ssh = ssh,
                chat = chat
            ),
        ),
        (tr("定时任务"), tf!("已启用 {n} 个", n = status.tasks)),
        (tr("开机时启动"), autostart),
    ];
    if let Some(logon) = logon {
        fields.push((tr("Windows 密码"), logon));
    }
    fields.extend([
        (
            tr("时区"),
            format!("{} {}", clock.offset_text(), clock.zone)
                .trim()
                .to_string(),
        ),
        (tr("主目录"), client.hello.home.clone()),
    ]);
    out::fields(&fields)
}

fn version_text(version: &str, build: &str) -> String {
    match build.is_empty() || build == version {
        true => version.to_string(),
        false => format!("{version}（{build}）"),
    }
}

pub fn daemon(ctx: &Ctx, cmd: DaemonCmd) -> Result<()> {
    match cmd {
        DaemonCmd::Start => {
            // 经 `--host` 的：连上就是启动了，被关闭了的不报错
            if client::target().is_none() && Client::running()?.is_some() {
                say(ctx, tr("常驻进程已在运行"));
                return Ok(());
            }
            Client::start()?;
            say(ctx, tr("常驻进程已启动"));
            Ok(())
        }
        DaemonCmd::Stop => {
            let Some(mut client) = Client::running()? else {
                say(ctx, tr("常驻进程未运行"));
                return Ok(());
            };
            let sessions = super::session::list_sessions(&mut client)?;
            let live = sessions.iter().filter(|info| info.alive).count();
            let impact = match live {
                0 => Vec::new(),
                n => vec![tf!("将结束 {n} 个会话。", n = n)],
            };
            out::confirm(ctx, &impact, tr("关闭常驻进程？"))?;
            // 留着关：之后别的命令、Kuai 重连都不再拉起它，`daemon start` 才起
            client.call(m::DAEMON_SHUTDOWN, json!({ "stay": true }))?;
            // 等它真的退出：连接被关掉
            while client.next().is_ok() {}
            say(ctx, tr("常驻进程已关闭"));
            Ok(())
        }
        DaemonCmd::Restart => {
            let running = match client::target() {
                None => Client::running()?,
                Some(_) => Some(Client::start()?),
            };
            let Some(mut client) = running else {
                Client::start()?;
                say(ctx, tr("常驻进程已启动"));
                return Ok(());
            };
            let build = client.hello.build.clone();
            replace(&mut client, m::DAEMON_MOVE, json!({}))?;
            wait_for(&build)?;
            say(ctx, tr("常驻进程已重启"));
            Ok(())
        }
        DaemonCmd::Upgrade { from } => upgrade(ctx, from),
        DaemonCmd::Password(cmd) => password(ctx, cmd),
    }
}

/// 「Windows 密码」一项的说法。
fn logon_text(logon: &Logon) -> String {
    match (logon.state, logon.boot) {
        (LogonState::None, _) => tr("未设置").to_string(),
        (LogonState::Invalid, _) => tr("已失效，请重新设置").to_string(),
        (LogonState::Saved, true) => tr("已保存，开机时启动").to_string(),
        (LogonState::Saved, false) => tr("已保存").to_string(),
    }
}

/// `daemon password`：Windows 主机保存的登录密码（见 `logon`）。
fn password(ctx: &Ctx, cmd: PasswordCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let status: DaemonStatus = client.call_as(m::DAEMON_STATUS, json!({}))?;
    let Some(logon) = status.logon.clone() else {
        bail!("{}", tr("仅 Windows 主机可用"));
    };
    let status = match cmd {
        PasswordCmd::Status => status,
        PasswordCmd::Set { stdin } => {
            let prompt = tf!("{account} 的 Windows 密码：", account = logon.account);
            let password = super::data::read_secret(stdin, &prompt)?;
            if password.is_empty() {
                return Err(out::usage(tr("请输入密码")));
            }
            let reply: LogonReply =
                client.call_as(m::DAEMON_LOGON, json!({ "password": password }))?;
            match reply.elevate {
                None => reply.status.unwrap_or_default(),
                Some(elevate) => elevated(&mut client, &elevate)?,
            }
        }
        PasswordCmd::Clear => {
            out::confirm(ctx, &[], tr("清除保存的 Windows 密码？"))?;
            let reply: LogonReply = client.call_as(m::DAEMON_LOGON, json!({ "clear": true }))?;
            reply.status.unwrap_or_default()
        }
    };
    let logon = status.logon.unwrap_or_default();
    if ctx.json {
        return out::json(&logon);
    }
    if !ctx.quiet {
        out::fields(&[
            (tr("Windows 密码"), logon_text(&logon)),
            (tr("账户"), logon.account.clone()),
        ])?;
    }
    Ok(())
}

/// 本机的常驻进程没提权：以管理员身份办（弹 UAC），等结果。
#[cfg(windows)]
fn elevated(client: &mut Client, elevate: &fr_core::protocol::Elevate) -> Result<DaemonStatus> {
    if !crate::logon::run_elevated(elevate)? {
        let _ = client.call(
            m::DAEMON_LOGON_WAIT,
            json!({ "token": elevate.token, "cancel": true }),
        );
        return Err(out::cancelled());
    }
    client.call_as(m::DAEMON_LOGON_WAIT, json!({ "token": elevate.token }))
}

#[cfg(not(windows))]
fn elevated(_client: &mut Client, _elevate: &fr_core::protocol::Elevate) -> Result<DaemonStatus> {
    bail!("{}", tr("仅 Windows 主机可用"))
}

/// 一句话的结果：`-q`、`--json` 时不说。
fn say(ctx: &Ctx, text: &str) {
    if !ctx.quiet && !ctx.json {
        outln!("{text}");
    }
}

/// 让常驻进程换程序（`daemon.upgrade`、`daemon.move`）：办成了它不回答，连接直接断；回答了就是
/// 没办成。
fn replace(client: &mut Client, method: &str, params: Value) -> Result<()> {
    match client.call(method, params) {
        Ok(_) => bail!("{}", tr("常驻进程未切换到新程序")),
        Err(err) if fr_core::protocol::ApiError::code_of(&err).is_some() => Err(err),
        // 连接断了：在换了
        Err(_) => Ok(()),
    }
}

/// 等换好的常驻进程：连得上、装在 `build` 这个目录里。
fn wait_for(build: &str) -> Result<Client> {
    let deadline = Instant::now() + RESTART_WAIT;
    loop {
        if let Ok(Some(client)) = Client::running()
            && (build.is_empty() || client.hello.build == build)
        {
            return Ok(client);
        }
        if Instant::now() >= deadline {
            bail!("{}", tr("常驻进程启动超时。请运行 kuai log 查看日志。"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `daemon upgrade`：把常驻进程换成这个程序（或 `--from` 给的），会话留着。程序先装到
/// `~/.kuai/<版本>-<哈希>/`：常驻进程靠所在的目录认版本。
fn upgrade(ctx: &Ctx, from: Option<PathBuf>) -> Result<()> {
    // 换的是这台电脑上的程序文件；别的主机上的由本机的常驻进程在连接时换成和它一样的版本
    if client::target().is_some() {
        return Err(out::usage(tr(
            "其他主机的常驻进程在连接时自动更新，无需 daemon upgrade",
        )));
    }
    let source = match from {
        Some(path) => std::fs::canonicalize(&path)
            .with_context(|| tf!("无法读取 {path}", path = path.display()))?,
        None => crate::exe().context(tr("无法确定 kuaid 路径"))?,
    };
    let exe = install(&source)?;
    let build = exe
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match Client::running()? {
        Some(client) if client.hello.build == build => {
            say(ctx, &tf!("常驻进程已是 {build}", build = build));
            return Ok(());
        }
        Some(mut client) => {
            let params = json!({ "exe": exe.to_string_lossy() });
            replace(&mut client, m::DAEMON_UPGRADE, params)?;
        }
        // 没在跑：用新程序拉起来
        None => {
            let mut boot = std::process::Command::new(&exe);
            fr_core::ssh::no_window(&mut boot);
            let status = boot
                .arg("--boot")
                .status()
                .with_context(|| tf!("无法启动 {program}", program = exe.display()))?;
            if !status.success() {
                bail!("{}", tr("常驻进程启动失败。请运行 kuai log 查看日志。"));
            }
        }
    }
    let client = wait_for(&build)?;
    say(
        ctx,
        &tf!("常驻进程已更新到 {version}", version = client.hello.version),
    );
    Ok(())
}

/// 装到 `~/.kuai/<版本>-<哈希>/`（已经在那种目录里的不动），返回装好的程序。
fn install(source: &Path) -> Result<PathBuf> {
    let root = crate::dirs::kuai_root();
    let in_place = source.parent().is_some_and(|dir| {
        dir.parent() == Some(root.as_path())
            && dir.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with(|c: char| c.is_ascii_digit())
            })
    });
    if in_place {
        return Ok(source.to_path_buf());
    }
    let version = match crate::exe().ok().as_deref() == Some(source) {
        true => crate::VERSION.to_string(),
        false => {
            let mut ask = std::process::Command::new(source);
            fr_core::ssh::no_window(&mut ask);
            let output = ask
                .arg("--version")
                .output()
                .with_context(|| tf!("无法运行 {program}", program = source.display()))?;
            let text = String::from_utf8_lossy(&output.stdout);
            let version = text.trim().strip_prefix("kuaid ").map(str::to_string);
            version.with_context(|| tf!("{path} 不是 kuaid 程序", path = source.display()))?
        }
    };
    // Windows 版带的 ConPTY 一起装
    let mut files = vec![source.to_path_buf()];
    if cfg!(windows)
        && let Some(dir) = source.parent()
    {
        let extras = ["conpty.dll", "OpenConsole.exe"].map(|name| dir.join(name));
        if extras.iter().all(|path| path.is_file()) {
            files.extend(extras);
        }
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for file in &files {
        let bytes =
            std::fs::read(file).with_context(|| tf!("无法读取 {path}", path = file.display()))?;
        for b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    let dir = root.join(format!("{version}-{:012x}", hash & 0xffff_ffff_ffff));
    std::fs::create_dir_all(&dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    // 带的文件先放：程序一放好就可能被启动
    for file in files.iter().rev() {
        let target = dir.join(file.file_name().unwrap_or_default());
        if !target.is_file() {
            std::fs::copy(file, &target)
                .with_context(|| tf!("无法写入 {path}", path = target.display()))?;
        }
    }
    Ok(dir.join(source.file_name().unwrap_or_default()))
}

pub fn autostart(ctx: &Ctx, cmd: AutostartCmd) -> Result<()> {
    let wanted = match cmd {
        AutostartCmd::Status => None,
        AutostartCmd::Enable => Some(true),
        AutostartCmd::Disable => Some(false),
    };
    // 常驻进程在跑就让它设（写进去的是它那一版的路径），不然在这里设
    let on = match Client::running()? {
        Some(mut client) => {
            let status: DaemonStatus = match wanted {
                Some(on) => client.call_as(m::AUTOSTART_SET, json!({ "enabled": on }))?,
                None => client.call_as(m::DAEMON_STATUS, json!({}))?,
            };
            match status.autostart {
                Some(on) => on,
                None => bail!(
                    "{}",
                    tf!("无法设置开机时启动：{err}", err = status.autostart_error)
                ),
            }
        }
        None => {
            if let Some(on) = wanted {
                crate::autostart::set(on)?;
            }
            crate::autostart::enabled()?
        }
    };
    if ctx.json {
        return out::json(&json!({ "enabled": on }));
    }
    if !ctx.quiet {
        let text = match on {
            true => tr("开机时启动：已开启"),
            false => tr("开机时启动：已关闭"),
        };
        outln!("{text}");
    }
    Ok(())
}

pub fn paths(ctx: &Ctx) -> Result<()> {
    let items: Vec<DaemonPath> = match Client::running()? {
        Some(mut client) => {
            let listed = client.call(m::DAEMON_PATHS, json!({}))?;
            serde_json::from_value(listed["items"].clone())
                .context(tr("常驻进程返回的结果格式错误"))?
        }
        None => crate::inspect::local_paths(),
    };
    if ctx.json {
        return out::json(&json!({ "items": items }));
    }
    let mut table = Table::new(&[tr("名称"), tr("路径"), tr("大小")]);
    for item in &items {
        let size = item
            .size
            .map(out::bytes)
            .unwrap_or_else(|| tr("不存在").into());
        table.row(vec![path_label(&item.name).into(), item.path.clone(), size]);
    }
    table.print()
}

fn path_label(name: &str) -> &str {
    match name {
        "program" => tr("程序"),
        "entry" => tr("固定入口"),
        "channel" => tr("本机通道"),
        "root" => tr("程序目录"),
        "log" => tr("日志"),
        "state" => tr("主机状态"),
        "tasks" => tr("定时任务"),
        "skills" => tr("kuai 技能的安装记录"),
        "task_screens" => tr("任务运行结束时的终端画面"),
        "host_secrets" => tr("主机密码"),
        "ssh_secrets" => tr("SSH 密码"),
        "ssh_logs" => tr("SSH 日志"),
        "drop" => tr("发送到终端的文件"),
        "archive" => tr("归档"),
        other => other,
    }
}

/// `log`：在这里读常驻进程的日志文件（常驻进程停了也能看）；别的主机上的经接口读。
pub fn log(ctx: &Ctx, args: LogArgs) -> Result<()> {
    let since = args.since.as_deref().map(out::parse_since).transpose()?;
    let ask = LogAsk {
        tail: args.tail,
        since,
        follow: false,
    };
    let print = |lines: Vec<String>| -> bool {
        let mut out = out::stdout();
        for line in lines {
            let written = match ctx.json {
                true => serde_json::to_string(&log_json(&line))
                    .is_ok_and(|text| writeln!(out, "{}", out::json_text(text)).is_ok()),
                // 插件、程序报的原样记在里面
                false => writeln!(out, "{}", printable::text(&log_text(&line))).is_ok(),
            };
            if !written {
                return false;
            }
        }
        out.flush().is_ok()
    };
    if client::target().is_some() {
        let ask = LogAsk {
            follow: args.follow,
            ..ask
        };
        // 不跟着的回一次；跟着的一块一块来，写不出去了（读的一方关了）就取消
        return Client::connect(true)?.stream(m::DAEMON_LOG, json!(ask), |chunk| {
            let lines: LogLines = serde_json::from_value(chunk.result.unwrap_or_default())
                .context(tr("常驻进程返回的结果格式错误"))?;
            Ok(print(lines.lines))
        });
    }
    let path = crate::daemon::Paths::new()?.log();
    let (lines, offset, last) = crate::inspect::read(&path, &ask)?;
    if !print(lines) || !args.follow {
        return Ok(());
    }
    let stop = std::sync::atomic::AtomicBool::new(false);
    crate::inspect::follow(&path, offset, since, last, &stop, print);
    Ok(())
}

/// 行首的 `[秒]` 换成本地时间。
fn log_text(line: &str) -> String {
    match split_stamp(line) {
        Some((secs, rest)) => format!("{} {rest}", out::local(secs)),
        None => line.to_string(),
    }
}

fn log_json(line: &str) -> Value {
    match split_stamp(line) {
        Some((secs, rest)) => json!({ "time": out::rfc3339(secs), "text": rest }),
        None => json!({ "text": line }),
    }
}

fn split_stamp(line: &str) -> Option<(u64, &str)> {
    let (stamp, rest) = line.strip_prefix('[')?.split_once("] ")?;
    Some((stamp.parse().ok()?, rest))
}

/// 用掉 `target`（预设的名称，或者程序）的一张重置卡。
fn quota_reset(ctx: &Ctx, target: &str) -> Result<()> {
    let mut client = Client::connect(true)?;
    let store = client.store()?;
    let machine = client.hello.machine.clone();
    let sources = fr_core::quota::sources(&machine, &fr_core::preset::resolved(&machine, &store));
    let ask = QuotaAsk {
        sources,
        refresh: false,
    };
    let quota: Quota = client.call_as(m::QUOTA_GET, json!(ask))?;
    let named =
        |account: &&Account| account.name == target || account.also.iter().any(|n| n == target);
    let mut found: Vec<&Account> = quota.accounts.iter().filter(named).collect();
    if found.is_empty() {
        found = (quota.accounts.iter())
            .filter(|account| account.program.id == target)
            .collect();
    }
    let account = match found[..] {
        [] => return Err(out::failed(tf!("没有 {name} 的额度", name = target))),
        [account] => account,
        _ => {
            let names: Vec<&str> = found.iter().map(|account| account.name.as_str()).collect();
            let head = tf!("{name} 有多个订阅，请指定预设", name = target);
            let rest = tf!("。可选：{values}", values = names.join(tr("、")));
            return Err(out::usage(head + &rest));
        }
    };
    let (Some(question), Some(ask)) = (account.reset_ask(), account.reset()) else {
        return Err(out::failed(match account.more.resets_hint() {
            Some(hint) => hint,
            None => tr("没有可用的重置卡").to_string(),
        }));
    };
    out::confirm(ctx, &[question], tr("使用重置卡？"))?;
    let reset: Reset = client.call_as(m::QUOTA_RESET, json!(ask))?;
    if ctx.json {
        out::json(&reset)?;
    }
    match reset.done {
        true if ctx.json || ctx.quiet => Ok(()),
        true => {
            outln!(
                "{}",
                tf!("{name} 的额度已重置", name = account.name.as_str())
            );
            Ok(())
        }
        false => Err(out::failed(reset.note)),
    }
}

/// `kuai quota status|enable|disable`（和桌面端「AI 程序」页的是同一项）。
fn quota_setting(ctx: &Ctx, set: Option<(bool, u32)>) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_QUOTA_SET)?;
    let store = match set {
        None => client.store()?,
        Some((on, every)) => client.apply(vec![Op::SetQuota { on, every }])?,
    };
    let (on, every) = (!store.quota_off, store.quota_minutes());
    if ctx.json {
        return out::json(&json!({ "on": on, "every": every }));
    }
    if ctx.quiet {
        return Ok(());
    }
    let line = match on {
        true => tf!(
            "定时查询用量：已开启 · {every}",
            every = fr_core::store::every_text(every)
        ),
        false => tr("定时查询用量：已关闭").to_string(),
    };
    outln!("{line}");
    Ok(())
}

/// `kuai quota auto-continue`（「AI 程序」页的「额度重置后自动继续」）。
fn quota_go_on(ctx: &Ctx, set: Option<OnOffArg>) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_GO_ON)?;
    let store = match set {
        None => client.store()?,
        Some(set) => client.apply(vec![Op::SetGoOn {
            on: set == OnOffArg::On,
        }])?,
    };
    let on = !store.go_on_off;
    if ctx.json {
        return out::json(&json!({ "on": on }));
    }
    if !ctx.quiet {
        outln!(
            "{}",
            match on {
                true => tr("额度重置后自动继续：已开启"),
                false => tr("额度重置后自动继续：已关闭"),
            }
        );
    }
    Ok(())
}

pub fn quota(ctx: &Ctx, args: QuotaArgs) -> Result<()> {
    match &args.cmd {
        Some(QuotaCmd::Reset { target }) => return quota_reset(ctx, target),
        Some(QuotaCmd::Status) => return quota_setting(ctx, None),
        Some(QuotaCmd::Enable { every }) => {
            return quota_setting(ctx, Some((true, every.unwrap_or(0))));
        }
        Some(QuotaCmd::Disable) => return quota_setting(ctx, Some((false, 0))),
        Some(QuotaCmd::AutoContinue { set }) => return quota_go_on(ctx, *set),
        None => {}
    }
    let mut client = Client::connect(true)?;
    let store = client.store()?;
    let machine = client.hello.machine.as_str();
    let mut sources = fr_core::quota::sources(machine, &fr_core::preset::resolved(machine, &store));
    let named = args.provider.is_some();
    if let Some(wanted) = args.provider {
        // 主机上装的插件也能查：连上了才知道有哪几家
        let known: Vec<&str> = (Program::all())
            .filter(|program| program.metered(machine))
            .map(|program| program.id)
            .collect();
        if !known.contains(&wanted.as_str()) {
            let head = tf!(
                "{arg} 的值无效：{value}",
                arg = "--provider",
                value = wanted
            );
            let rest = tf!("。可选：{values}", values = known.join(tr("、")));
            return Err(out::usage(head + &rest));
        }
        sources.retain(|source| source.program.id == wanted);
    }
    let ask = QuotaAsk {
        sources,
        // 定时查询关着：人要看就现查
        refresh: args.refresh || store.quota_off,
    };
    let quota: Quota = client.call_as(m::QUOTA_GET, json!(ask))?;
    // 要了刷新、有的没读成：退出码不为 0（显示的是之前读到的）
    let failed = |quota: &Quota| -> Result<()> {
        match args.refresh
            && quota
                .accounts
                .iter()
                .any(|account| !account.error.is_empty())
        {
            true => Err(out::failed(tr("部分订阅额度更新失败"))),
            false => Ok(()),
        }
    };
    if ctx.json {
        let mut value = serde_json::to_value(&quota)?;
        if let Some(accounts) = value["accounts"].as_array_mut() {
            for account in accounts {
                out::times(account, &["read", "resets_until"], &[]);
                for window in account["windows"].as_array_mut().into_iter().flatten() {
                    out::times(window, &["resets"], &[]);
                }
            }
        }
        out::times(&mut value, &["now"], &[]);
        out::json(&value)?;
        return failed(&quota);
    }
    // 额度没有编号可写
    if ctx.quiet {
        return failed(&quota);
    }
    if quota.accounts.is_empty() {
        // 指名要的那家：说没读成是为什么
        let missed: &[_] = if named { &quota.missed } else { &[] };
        for account in missed {
            errln!(
                "{}",
                tf!(
                    "{name}：{error}",
                    name = account.name.as_str(),
                    error = account.error.as_str()
                )
            );
        }
        if missed.is_empty() {
            errln!("{}", tr("暂无提供额度数据的订阅"));
        }
        return Ok(());
    }
    let mut table = Table::new(&[tr("订阅"), tr("档"), tr("已用"), tr("重置时间")]);
    for account in &quota.accounts {
        let name = match account.plan.is_empty() {
            true => account.name.clone(),
            false => format!("{}（{}）", account.name, account.plan),
        };
        if account.windows.is_empty() {
            table.row(vec![
                name.clone(),
                String::new(),
                account.error.clone(),
                String::new(),
            ]);
        }
        for window in &account.windows {
            let span = match window.scope.is_empty() {
                true => window.span.clone(),
                false => format!("{} {}", window.span, window.scope),
            };
            let resets = window.resets.map(out::local).unwrap_or_default();
            table.row(vec![
                name.clone(),
                span,
                format!("{}%", window.used),
                resets,
            ]);
        }
    }
    table.print()?;
    // 各档以外的：额外用量、重置卡
    for account in &quota.accounts {
        let cards = account
            .more
            .resets_left
            .map(|n| match account.more.resets_until {
                Some(at) if n > 0 => tf!("{n} 张 · {at} 到期", n, at = out::local(at)),
                _ => tf!("{n} 张", n),
            });
        for (label, value) in [
            (tr("额外用量"), account.more.extra()),
            (tr("重置卡"), cards),
        ] {
            if let Some(value) = value {
                outln!(
                    "{}",
                    tf!(
                        "{name} · {label}：{value}",
                        name = account.name.as_str(),
                        label,
                        value
                    )
                );
            }
        }
    }
    // 有旧读数、这次没读成的：表里是之前的，写明什么时候读的、为什么没更新
    for account in &quota.accounts {
        if !account.windows.is_empty() && !account.error.is_empty() {
            errln!(
                "{}",
                tf!(
                    "{name}：未能更新（{error}），显示的是 {at} 读到的",
                    name = account.name.as_str(),
                    error = account.error.as_str(),
                    at = out::local(account.read)
                )
            );
        }
    }
    failed(&quota)
}

/// `programs`：此主机上 AI 程序的版本、新版、登录状态（同「管理此主机 → AI 程序」）。
pub fn programs(ctx: &Ctx, args: super::args::ProgramsArgs) -> Result<()> {
    use fr_core::programs::{Login, Programs, ProgramsAsk};
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_PROGRAMS)?;
    let ask = ProgramsAsk {
        refresh: args.refresh,
    };
    let status: Programs = client.call_as(m::PROGRAMS_STATUS, json!(ask))?;
    if ctx.json {
        return out::json(&serde_json::to_value(&status)?);
    }
    let mut table = Table::new(&[tr("程序"), tr("版本"), tr("最新"), tr("登录"), tr("账号")]);
    let signed = |login: Login| match login {
        Login::Unknown => String::new(),
        Login::Yes => tr("已登录").to_string(),
        Login::No => tr("未登录").to_string(),
    };
    let who = |account: &str, plan: &str| {
        let parts: Vec<&str> = [account, plan]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        parts.join(" · ")
    };
    for state in &status.items {
        let version = match state.version.is_empty() {
            true => tr("未安装").to_string(),
            false => state.version.clone(),
        };
        let latest = match state.outdated() {
            true => state.latest.clone(),
            false => String::new(),
        };
        let login = match state.version.is_empty() {
            true => String::new(),
            false => signed(state.login),
        };
        table.row(vec![
            state.program.name.to_string(),
            version,
            latest,
            login,
            who(&state.account, &state.plan),
        ]);
        // 预设用的别的配置目录：各一行，「版本」那一列写用它的预设
        for home in &state.homes {
            table.row(vec![
                format!("  {}", home.dir),
                home.presets.join(tr("、")),
                String::new(),
                signed(home.login),
                who(&home.account, &home.plan),
            ]);
        }
    }
    table.print()
}

/// `api`：直接调一个方法。流式的每块一行 JSON。
pub fn api(ctx: &Ctx, args: ApiArgs) -> Result<()> {
    // 终端里的 AI 也能运行命令行：密码不从这里给出去
    if [m::HOST_SECRET_SHOW, m::SSH_SECRET_SHOW].contains(&args.method.as_str()) {
        return Err(out::usage(tr("保存的密码仅可在 Kuai 的界面中查看")));
    }
    let params: Value = match args.params.as_deref() {
        None => json!({}),
        Some("-") => serde_json::from_str(&out::stdin_text()?)
            .map_err(|err| out::usage(tf!("JSON 无效：{err}", err = err)))?,
        Some(text) => serde_json::from_str(text)
            .map_err(|err| out::usage(tf!("JSON 无效：{err}", err = err)))?,
    };
    let payload = match &args.input {
        Some(path) => {
            std::fs::read(path).with_context(|| tf!("无法读取 {path}", path = path.display()))?
        }
        None => Vec::new(),
    };
    // 先问再做：做完了才说不能写，结果就没处放了
    if let Some(path) = &args.output {
        out::overwrite(ctx, path)?;
    }
    let mut client = Client::connect(true)?;
    let id = client.send(&args.method, params, &payload)?;
    let mut saved = Vec::new();
    let mut streamed = false;
    let mut result = Value::Null;
    client.follow(id, &mut |chunk| {
        saved.extend_from_slice(&chunk.bytes);
        if chunk.last && !streamed {
            result = chunk.result.unwrap_or(Value::Null);
        } else {
            streamed = true;
            if let Some(result) = chunk.result {
                out::json_line(&result)?;
            }
        }
        Ok(true)
    })?;
    if !streamed {
        out::json(&result)?;
    }
    if let Some(path) = &args.output {
        std::fs::write(path, &saved)
            .with_context(|| tf!("无法写入 {path}", path = path.display()))?;
    } else if !saved.is_empty() {
        errln!(
            "{}",
            tf!(
                "响应数据：{n} 字节。请使用 --output 保存。",
                n = saved.len()
            )
        );
    }
    Ok(())
}

pub fn version(ctx: &Ctx) -> Result<()> {
    let daemon = Client::running()?.map(|client| client.hello);
    if ctx.json {
        let daemon = daemon.map(
            |hello| json!({ "version": hello.version, "build": hello.build, "api": hello.api }),
        );
        return out::json(&json!({
            "version": crate::VERSION,
            "build": crate::build(),
            "api": fr_core::protocol::API,
            "daemon": daemon,
        }));
    }
    outln!("kuai {}", version_text(crate::VERSION, &crate::build()));
    match daemon {
        Some(hello) => outln!(
            "{}",
            tf!(
                "常驻进程：{version}",
                version = version_text(&hello.version, &hello.build)
            )
        ),
        None => outln!("{}", tr("常驻进程：未运行")),
    }
    Ok(())
}
