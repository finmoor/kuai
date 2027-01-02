//! 后台服务由几个窗口共用的程序（OpenCode）：服务多半不是 Kuai 启动的，照启动它的那个环境走。主机的代理、几套配置各用各的端口，
//! 请做这家的插件写进服务自己的配置（`service.sync`），以后谁启动都照着来。已经在运行的，代理不对、和配置里写的不一样，又没有
//! 会话在干活，照它原来的程序和环境重新启动。
//!
//! 重新启动以后下一轮再看一遍：开着的窗口发现服务没了会自己启动一个，抢在前面时带的是它那个环境。
//!
//! 说过的记在 `services-told.json`：没变就不再说，常驻进程重启也不用为这个起插件。测试实例、开发版
//! （[`crate::dirs::isolated`]）不做，写的是用户平时在用的配置；设了 `FR_KUAID_SERVICE_SYNC`（隔多少毫秒看一次）的除外。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::proxy::{Proxy, names_proxy};
use fr_plugin::proto::SharedService;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::conn::Shared;
use crate::private::Stored;
use crate::term::programs;

const FILE: &str = "services-told.json";
/// 隔多久看一次要不要说
const LOOK: Duration = Duration::from_secs(5);
/// 有会话在干活，过多久再来
const BUSY: Duration = Duration::from_secs(30);
/// 没说成、没装这家程序，过多久再来
const AGAIN: Duration = Duration::from_secs(300);
/// 一次改动最多重新启动几遍
const TRIES: u32 = 3;
/// 重新启动服务最多等多久
const RESTART: Duration = Duration::from_secs(60);

type Vars = BTreeMap<String, String>;
type Env = Vec<(OsString, OsString)>;

/// 说给一家程序的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Said {
    /// 说了什么的摘要：和现在的一样就不用再说；空的是还没说成
    what: String,
    /// 说过的代理的摘要：清了以后照它认服务里哪个是 Kuai 的
    urls: BTreeSet<String>,
}

/// 按程序的编号。没有要设的、写过的也去掉了的没有。
type Told = BTreeMap<String, Said>;

/// 一家程序先歇着，又改了的不歇。
struct Rest {
    until: Instant,
    /// 为哪次改动（[`Said::what`]）
    what: String,
    /// 这次改动重新启动过几遍
    tries: u32,
}

pub fn start(shared: &Arc<Shared>) {
    let asked = std::env::var("FR_KUAID_SERVICE_SYNC").ok();
    if crate::dirs::isolated() && asked.is_none() {
        return;
    }
    let every = (asked.and_then(|ms| ms.parse().ok())).map_or(LOOK, Duration::from_millis);
    let shared = Arc::downgrade(shared);
    std::thread::spawn(move || {
        let mut told: Stored<Told> = Stored::open(crate::dirs::kuai_root().join(FILE));
        let mut rest = HashMap::new();
        loop {
            std::thread::sleep(every);
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let (proxy, presets) = (crate::proxy::current(), shared.presets());
            round(
                &shared.native,
                proxy.as_ref(),
                &presets,
                &mut told,
                &mut rest,
            );
        }
    });
}

/// 各家该说的说一遍。
fn round(
    native: &crate::native::Native,
    proxy: Option<&Proxy>,
    presets: &[Preset],
    told: &mut Stored<Told>,
    rests: &mut HashMap<&'static str, Rest>,
) {
    let env = proxy.map_or_else(Vars::new, wanted);
    for program in Program::all() {
        let said = told.get().get(program.id).cloned();
        let commands = (presets.iter())
            .filter(|preset| preset.program() == Some(program))
            .map(Preset::run);
        let commands: BTreeSet<String> = commands.chain([program.bin().to_string()]).collect();
        // 没设代理，用着的也只有一套配置：没有要设的，以前写过的去掉
        let plain = proxy.is_none() && commands.len() == 1;
        if plain && said.is_none() {
            continue;
        }
        let what = digest(&json!([env, commands]).to_string());
        let same = said.as_ref().is_some_and(|said| said.what == what);
        let rest = rests.get(program.id).filter(|rest| rest.what == what);
        let resting = rest.is_some_and(|rest| Instant::now() < rest.until);
        if same || resting || !native.syncs_service(program.id) {
            continue;
        }
        let tries = rest.map_or(0, |rest| rest.tries);
        let mut pause = |wait: Duration, tries: u32| {
            let (until, what) = (Instant::now() + wait, what.clone());
            rests.insert(program.id, Rest { until, what, tries });
        };
        pause(AGAIN, 0);
        if !plain && !native.has_program(program, presets) {
            continue;
        }
        // 先记下：说到一半断了，下次接着说，清的时候也知道写过
        let mut said = said.unwrap_or_default();
        let url = proxy.map(|proxy| digest(&proxy.url));
        said.what.clear();
        said.urls.extend(url.clone());
        told.apply(|told| drop(told.insert(program.id.into(), said.clone())));
        let services = match native.service_sync(program, &commands, &env) {
            Ok(synced) => synced.services,
            Err(why) => {
                let name = program.name;
                crate::daemon::log(&format!("Could not set up the {name} service: {why}"));
                continue;
            }
        };
        let wait = (services.iter())
            .filter_map(|one| settle(one, &env, &said.urls))
            .max();
        if let Some(wait) = wait.filter(|_| tries < TRIES) {
            pause(wait, tries + u32::from(wait < BUSY));
            continue;
        }
        rests.remove(program.id);
        told.apply(|told| match plain {
            true => drop(told.remove(program.id)),
            false => {
                let urls = url.into_iter().collect();
                told.insert(program.id.into(), Said { what, urls });
            }
        });
    }
}

/// 卸载 Kuai 时：写进各家配置里的去掉。常驻进程已经停了，插件在这个进程里做。
pub fn forget() {
    if crate::dirs::isolated() {
        return;
    }
    let root = crate::dirs::kuai_root();
    let told: Told = crate::private::load(&root.join(FILE));
    let urls: BTreeSet<String> = told.into_values().flat_map(|said| said.urls).collect();
    if urls.is_empty() {
        return;
    }
    for service in crate::native::forget_services(&root) {
        settle(&service, &Vars::new(), &urls);
    }
}

/// 要带的变量；`NO_PROXY` 接在这个进程的后面。
fn wanted(proxy: &Proxy) -> Vars {
    let own = std::env::vars().filter(|(name, _)| name.eq_ignore_ascii_case("NO_PROXY"));
    let mut env = own.collect();
    fr_core::proxy::apply(&mut env, proxy, cfg!(windows));
    env.into_iter().collect()
}

fn digest(text: &str) -> String {
    fr_core::mcp::digest_of(text)
}

/// 服务的代理不对、和配置里写的不一样的重新启动，过多久再看一遍。已经对了的、看不到它的环境的、没重启成的不再看。
fn settle(one: &SharedService, want: &Vars, ours: &BTreeSet<String>) -> Option<Duration> {
    let now = programs::process_vars(one.pid)?;
    let env = fixed(&now, want, ours).or_else(|| one.stale.then_some(now))?;
    if one.busy {
        return Some(BUSY);
    }
    match rerun(one, env) {
        Ok(()) => {
            crate::daemon::log("Restarted a shared service to apply its new settings");
            Some(LOOK)
        }
        Err(why) => {
            crate::daemon::log(&format!("Could not restart a shared service: {why}"));
            None
        }
    }
}

/// 服务的环境 `now` 重新启动时该是什么样；代理已经对了的是 None。要带 `want` 的，它已经写在配置里，环境照旧；清了的去掉
/// `ours`，别的是用户自己的。
fn fixed(now: &Env, want: &Vars, ours: &BTreeSet<String>) -> Option<Env> {
    if !want.is_empty() {
        let has = |name: &str, value: &str| now.iter().any(|(k, v)| same(k, name) && v == value);
        let mut proxies = want.iter().filter(|(name, _)| names_proxy(name));
        return (!proxies.all(|(name, value)| has(name, value))).then(|| now.clone());
    }
    let named = |name: &OsStr| name.to_str().is_some_and(names_proxy);
    let ours = |value: &OsStr| (value.to_str()).is_some_and(|value| ours.contains(&digest(value)));
    let mut env: Env = (now.iter())
        .filter(|(name, value)| !(named(name) && ours(value)))
        .cloned()
        .collect();
    if env.len() == now.len() {
        return None;
    }
    // 被盖掉的原来的
    for (name, value) in std::env::vars_os().filter(|(name, _)| named(name)) {
        if !env
            .iter()
            .any(|(had, _)| same(had, &name.to_string_lossy()))
        {
            env.push((name, value));
        }
    }
    Some(env)
}

fn same(name: &OsStr, other: &str) -> bool {
    match cfg!(windows) {
        true => name.eq_ignore_ascii_case(other),
        false => name == other,
    }
}

/// 用它自己的程序、环境 `env` 重新启动。
fn rerun(one: &SharedService, env: Env) -> Result<(), String> {
    let exe = image(one.pid).ok_or("its program was not found")?;
    let mut command = std::process::Command::new(exe);
    command
        .args(&one.restart)
        .env_clear()
        .envs(env)
        .current_dir(fr_core::dir::home())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    fr_core::ssh::no_window(&mut command);
    let mut child = command.spawn().map_err(|err| err.to_string())?;
    let since = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(status.to_string()),
            Ok(None) if since.elapsed() < RESTART => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                return Err("timed out".into());
            }
        }
    }
}

/// 进程的程序文件。
fn image(pid: u32) -> Option<PathBuf> {
    #[cfg(windows)]
    let file = crate::term::process_image(pid).map(PathBuf::from);
    #[cfg(not(windows))]
    let file = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
    // Linux 上更新过的，原来那个文件没了：同一个地方是新的
    let started = || {
        Some(PathBuf::from(
            programs::process_args(pid).into_iter().next()?,
        ))
    };
    file.filter(|file| file.is_file())
        .or_else(|| started().filter(|file| file.is_absolute() && file.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(list: &[(&str, &str)]) -> Env {
        (list.iter().map(|(name, value)| (name.into(), value.into()))).collect()
    }

    #[test]
    fn 服务的代理不对才重新启动_清了只去掉_kuai_的() {
        let (old, new) = ("http://127.0.0.1:1", "http://127.0.0.1:2");
        let ours = BTreeSet::from([digest(old), digest(new)]);
        let want = wanted(&Proxy::parse(new).unwrap());
        let full: Vec<(&str, &str)> = want.iter().map(|(k, v)| (&**k, &**v)).collect();
        assert_eq!(fixed(&env(&full), &want, &ours), None);
        // 不经代理的地址不一样不算
        let mut other = full.clone();
        other.retain(|(name, _)| !name.eq_ignore_ascii_case("NO_PROXY"));
        assert_eq!(fixed(&env(&other), &want, &ours), None);
        for now in [
            vec![("PATH", "/bin")],
            vec![("HTTPS_PROXY", old), ("KEY", "1")],
        ] {
            assert_eq!(fixed(&env(&now), &want, &ours), Some(env(&now)), "环境照旧");
        }

        let none = Vars::new();
        let own = [("HTTPS_PROXY", "http://corp:8080"), ("KEY", "1")];
        assert_eq!(fixed(&env(&own), &none, &ours), None, "用户自己的");
        let now = [
            ("HTTPS_PROXY", "http://corp:8080"),
            ("HTTP_PROXY", new),
            ("KEY", "1"),
        ];
        let after = fixed(&env(&now), &none, &ours).unwrap();
        assert!(after.starts_with(&env(&own)) && !format!("{after:?}").contains(new));
    }

    #[test]
    fn 照进程的程序和环境再运行一次() {
        let (shell, args): (&str, &[&str]) = match cfg!(windows) {
            true => ("cmd", &["/c", "ping -n 30 127.0.0.1 >nul"]),
            false => ("sh", &["-c", "sleep 30; :"]),
        };
        let mut running = std::process::Command::new(shell);
        running.args(args).env("KUAI_TEST_KEPT", "a b");
        fr_core::ssh::no_window(&mut running);
        let mut running = running.spawn().unwrap();
        let file = std::env::temp_dir().join(format!("kuai-rerun-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let script = match cfg!(windows) {
            true => format!("echo %KUAI_TEST_KEPT%> {}", file.display()),
            false => format!("echo \"$KUAI_TEST_KEPT\" > {}", file.display()),
        };
        let one = SharedService {
            pid: running.id(),
            busy: false,
            stale: false,
            restart: vec![args[0].into(), script],
        };
        let since = Instant::now();
        let now = loop {
            match programs::process_vars(one.pid) {
                Some(now) if now.iter().any(|(name, _)| name == "KUAI_TEST_KEPT") => break now,
                _ => assert!(since.elapsed() < Duration::from_secs(10)),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let done = rerun(&one, now);
        let _ = running.kill();
        let _ = running.wait();
        done.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), "a b");
        let _ = std::fs::remove_file(&file);
    }
}
