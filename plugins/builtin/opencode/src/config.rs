//! 后台服务自己的配置（`service.json`，和 `opencode service set` 改的是同一处）。服务由各个窗口共用，不一定由 Kuai 启动，
//! 要它怎么样只能写在这里：
//!
//! - 代理写进 `env`：服务照启动它的那个环境走，谁先用到谁启动，那里不一定有代理。写在这里的盖过那个环境；
//! - 几套配置（几个账号）各用各的端口：没写的都用同一个默认的，后启动的那个起不来，窗口也跟着打不开。默认的那一套不动，别的各给
//!   一个空着的；已经写了的不动。状态目录是同一个的共用一个服务，不分。
//!
//! 直接改文件，不经命令：代理地址里可能有密码，命令行别的用户看得到，`cmd` 还会改掉里面的特殊字符；那个命令还会马上停掉服务，
//! 不管有没有会话在干活。
//!
//! 写的代理要收得回来：写了什么（只记摘要）、盖掉了什么记在数据目录的 `service-config.json`，清了代理就还原。用户自己在那里写了
//! 代理的不动。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use fr_plugin::proto::{Ctx, ServiceSync, ServiceSynced};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::service;

type Vars = BTreeMap<String, String>;

/// 从这些里给端口：不在它默认的（Windows 上 28894，别的系统 49374）旁边，也不在系统随手分给别的程序的那一段里。
const PORTS: std::ops::Range<u16> = 28900..29000;

/// 在一套配置里写过的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Wrote {
    /// 哪一套（[`Ctx::env`]）
    set: Vars,
    /// 写进去的，值只记摘要
    ours: Vars,
    /// 盖掉的原来的值
    theirs: Vars,
}

impl Wrote {
    /// `env` 里自己写的换成 `want`，空的是去掉。
    fn put(&mut self, env: &mut Vars, want: &Vars) {
        for (name, sum) in std::mem::take(&mut self.ours) {
            let was = self.theirs.remove(&name);
            // 后来用户改过的，是他的了
            if env.get(&name).is_some_and(|value| digest(value) == sum) {
                env.remove(&name);
                env.extend(was.map(|was| (name, was)));
            }
        }
        self.theirs.clear();
        let proxies = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"];
        let own = |name: &String| proxies.iter().any(|one| name.eq_ignore_ascii_case(one));
        if env.keys().any(own) {
            return;
        }
        for (name, value) in want {
            let had = env.keys().find(|had| same(had, name));
            let name = had.unwrap_or(name).clone();
            let was = env.remove(&name);
            // 剩下的只有不经代理的地址：他的接着算
            let value = (was.as_ref()).map_or_else(|| value.clone(), |was| joined(was, value));
            self.ours.insert(name.clone(), digest(&value));
            self.theirs.extend(was.map(|was| (name.clone(), was)));
            env.insert(name, value);
        }
    }
}

fn digest(value: &str) -> String {
    fr_core::mcp::digest_of(value)
}

/// 是同一个变量：Windows 上不分大小写。
fn same(a: &str, b: &str) -> bool {
    match cfg!(windows) {
        true => a.eq_ignore_ascii_case(b),
        false => a == b,
    }
}

/// 逗号隔开的两份合成一份。
fn joined(one: &str, other: &str) -> String {
    let mut all: Vec<&str> = Vec::new();
    for host in one.split(',').chain(other.split(',')).map(str::trim) {
        if !host.is_empty() && !all.contains(&host) {
            all.push(host);
        }
    }
    all.join(",")
}

/// 照 `ask` 写好，报出在运行的服务。
pub fn sync(ask: &ServiceSync) -> Reply<ServiceSynced> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let data = std::env::var_os("KUAI_PLUGIN_DATA").filter(|dir| !dir.is_empty());
    let data = data.ok_or_else(|| {
        RpcError::other("没有存放数据的目录").en("There is no directory to keep data in")
    })?;
    sync_in(&PathBuf::from(data).join("service-config.json"), ask)
}

fn sync_in(book: &Path, ask: &ServiceSync) -> Reply<ServiceSynced> {
    let failed = |path: &Path, err: String| {
        let path = path.display();
        RpcError::other(format!("无法更新 {path}：{err}"))
            .en(format!("Failed to update {path}: {err}"))
    };
    let read = read(book).map_err(|err| failed(book, err))?;
    let mut wrote: BTreeMap<String, Wrote> = serde_json::from_value(read).unwrap_or_default();
    let keep = |wrote: &BTreeMap<String, Wrote>| {
        write(book, &json!(wrote)).map_err(|err| failed(book, err.to_string()))
    };

    // 以前写过的，和现在用着的（true）；只是以前写过的要去掉
    let home = fr_core::dir::home();
    let mut sets: BTreeMap<String, (Ctx, bool)> = (wrote.iter())
        .map(|(file, one)| {
            let (home, env) = (home.clone(), one.set.clone());
            let ctx = Ctx {
                home,
                env,
                ..Ctx::default()
            };
            (file.clone(), (ctx, false))
        })
        .collect();
    let config_of = |ctx: &Ctx| service::config_file(ctx).to_string_lossy().into_owned();
    for ctx in &ask.places {
        sets.insert(config_of(ctx), (ctx.clone(), true));
    }
    let usual = Ctx {
        home,
        ..Ctx::default()
    };
    // 见过的服务，照它登记在哪认
    let mut met = BTreeSet::from([service::state_file(&usual)]);
    let usual = config_of(&usual);
    let mut ports: BTreeSet<u64> = (sets.keys())
        .filter_map(|file| self::read(Path::new(file)).ok()?["port"].as_u64())
        .collect();

    let none = Vars::new();
    let (mut synced, mut wrong) = (ServiceSynced::default(), None);
    for (file, (ctx, used)) in sets {
        let path = Path::new(&file);
        let want = if used { &ask.env } else { &none };
        let own = file == usual || met.insert(service::state_file(&ctx));
        let mut one = wrote.get(&file).cloned().unwrap_or_default();
        let had = !one.ours.is_empty();
        let changed = change(path, |config| {
            let env = config.get("env").cloned().unwrap_or_else(|| json!({}));
            let before: Vars = serde_json::from_value(env).map_err(|err| err.to_string())?;
            let mut env = before.clone();
            one.put(&mut env, want);
            match env.is_empty() {
                _ if env == before => {}
                true => drop(config.remove("env")),
                false => drop(config.insert("env".into(), json!(env))),
            }
            if used
                && own
                && file != usual
                && !config.contains_key("port")
                && let Some(port) = spare(&ports)
            {
                ports.insert(port.into());
                config.insert("port".into(), json!(port));
            }
            // 先记下再写：写到一半断了，对不上的下次也不当成自己的
            if !one.ours.is_empty() {
                let set = ctx.env.clone();
                wrote.insert(file.clone(), Wrote { set, ..one.clone() });
                keep(&wrote).map_err(|err| err.to_string())?;
            }
            Ok(())
        });
        if let Err(err) = changed {
            wrong.get_or_insert(failed(path, err));
            continue;
        }
        if one.ours.is_empty() && wrote.remove(&file).is_some() {
            keep(&wrote)?;
        }
        // 用户自己写了代理的，环境里不是 Kuai 的，不交给 kuaid 比
        let ours = had || !one.ours.is_empty();
        let running = own.then(|| service::running(&ctx)).flatten();
        (synced.services).extend(running.filter(|running| ours || running.stale));
    }
    match wrong {
        Some(err) => Err(err),
        None => Ok(synced),
    }
}

/// 没有程序在用、别的几套也没写着的端口。
fn spare(taken: &BTreeSet<u64>) -> Option<u16> {
    let free = |port: &u16| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok();
    (PORTS.filter(|port| !taken.contains(&u64::from(*port)))).find(free)
}

/// 改配置 `file`。没变的不写，改空了的不留。
fn change(
    file: &Path,
    put: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    let before = match read(file)? {
        Value::Object(config) => config,
        Value::Null => Map::new(),
        _ => return Err("not an object".into()),
    };
    let mut config = before.clone();
    put(&mut config)?;
    if config == before {
        return Ok(());
    }
    let done = match config.is_empty() {
        true => std::fs::remove_file(file),
        false => write(file, &Value::Object(config)),
    };
    done.map_err(|err| err.to_string())
}

/// 没有这个文件的是 null。
fn read(file: &Path) -> Result<Value, String> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| err.to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(err) => Err(err.to_string()),
    }
}

/// 整个换掉，和它自己写的一样：两格缩进、只有自己能读。
fn write(file: &Path, value: &Value) -> std::io::Result<()> {
    // 链接来的写到它指着的那个文件里
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(&temp)?;
    out.write_all(format!("{}\n", serde_json::to_string_pretty(value)?).as_bytes())?;
    drop(out);
    // Windows 上别的程序正读着时换不掉
    let mut left = 20;
    loop {
        match std::fs::rename(&temp, &file) {
            Err(_) if left > 0 => left -= 1,
            done => return done,
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;

    fn vars(list: &[(&str, &str)]) -> Vars {
        let pairs = list.iter();
        pairs.map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    const URL: &str = "http://u:secret@127.0.0.1:7890";

    fn want(url: &str) -> Vars {
        vars(&[("HTTPS_PROXY", url), ("NO_PROXY", "localhost,127.0.0.1")])
    }

    /// 一套单独的目录，和记着写过什么的文件。
    fn place(name: &str) -> (Ctx, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("opencode-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut ctx = Ctx::default();
        for (name, sub) in [("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state")] {
            let at = dir.join(sub).to_string_lossy().into_owned();
            ctx.env.insert(name.into(), at);
        }
        (ctx, dir.join("book.json"))
    }

    fn ask(places: &[&Ctx], env: Vars) -> ServiceSync {
        let places = places.iter().map(|one| (*one).clone()).collect();
        ServiceSync { places, env }
    }

    #[test]
    fn 写进配置_别的不动_清了照原样还原() {
        let (ctx, book) = place("put");
        let file = service::config_file(&ctx);
        let before =
            json!({ "port": 4096, "password": "p", "env": { "FOO": "1", "NO_PROXY": "corp.lan" } });
        write(&file, &before).unwrap();
        for url in [URL, "http://127.0.0.1:8080"] {
            sync_in(&book, &ask(&[&ctx], want(url))).unwrap();
            let now = read(&file).unwrap();
            assert_eq!(
                (&now["port"], &now["password"]),
                (&json!(4096), &json!("p"))
            );
            let env = json!({ "FOO": "1", "HTTPS_PROXY": url, "NO_PROXY": "corp.lan,localhost,127.0.0.1" });
            assert_eq!(now["env"], env);
        }
        let kept = std::fs::read_to_string(&book).unwrap();
        assert!(!kept.contains("secret") && !kept.contains("8080"), "{kept}");
        // 后来用户改过的那一样是他的了
        let mut edited = read(&file).unwrap();
        edited["env"]["NO_PROXY"] = json!("mine");
        write(&file, &edited).unwrap();
        sync_in(&book, &ServiceSync::default()).unwrap();
        let mut after = before;
        after["env"]["NO_PROXY"] = json!("mine");
        assert_eq!(read(&file).unwrap(), after);
        assert_eq!(read(&book).unwrap(), json!({}));
    }

    #[test]
    fn 用户自己写了代理的不动_不再用着的那套跟着去掉() {
        let (own, book) = place("own");
        let file = service::config_file(&own);
        let before = json!({ "port": 4096, "env": { "https_proxy": "http://corp:1" } });
        write(&file, &before).unwrap();
        let (new, _) = place("new");
        let synced = sync_in(&book, &ask(&[&own, &new], want(URL))).unwrap();
        assert!(synced.services.is_empty());
        assert_eq!(read(&file).unwrap(), before);
        let made = service::config_file(&new);
        assert_eq!(read(&made).unwrap()["env"], json!(want(URL)));
        sync_in(&book, &ask(&[&own], want(URL))).unwrap();
        assert!(read(&made).unwrap()["env"].is_null() && read(&book).unwrap() == json!({}));
        // 读不懂的不碰，说得出是哪个文件
        std::fs::write(&file, "{ \"env\": 1 }").unwrap();
        let err = sync_in(&book, &ask(&[&own], want(URL))).unwrap_err();
        assert!(err.to_string().contains("service.json"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ \"env\": 1 }");
    }

    /// 都用默认的那一个时，后启动的起不来。
    #[test]
    fn 几套配置各用各的端口_写过的_别的程序用着的不碰() {
        let (one, book) = place("port-1");
        let (two, _) = place("port-2");
        let (own, _) = place("port-own");
        write(&service::config_file(&own), &json!({ "port": 28901 })).unwrap();
        let busy = std::net::TcpListener::bind(("127.0.0.1", 28902));
        let port = |ctx: &Ctx| read(&service::config_file(ctx)).unwrap()["port"].as_u64();
        let all = [&one, &two, &own];
        sync_in(&book, &ask(&all, Vars::new())).unwrap();
        let ports = all.map(|ctx| port(ctx).unwrap());
        assert_eq!(ports[2], 28901);
        assert!(ports[0] != ports[1] && !ports[..2].contains(&28901));
        assert!(busy.is_err() || !ports[..2].contains(&28902));
        // 和头一个共用一个服务的不分
        let (mut with, _) = place("port-with");
        let state = one.env["XDG_STATE_HOME"].clone();
        with.env.insert("XDG_STATE_HOME".into(), state);
        write(&service::config_file(&with), &json!({ "remote": false })).unwrap();
        sync_in(&book, &ask(&[&one, &with], Vars::new())).unwrap();
        assert_eq!((port(&one), port(&with)), (Some(ports[0]), None));
        // 定下来就不再变，代理清了也留着
        sync_in(&book, &ask(&all, want(URL))).unwrap();
        sync_in(&book, &ServiceSync::default()).unwrap();
        assert_eq!(all.map(|ctx| port(ctx).unwrap()), ports);
    }

    #[test]
    fn 改空了的不留文件() {
        let (ctx, _) = place("empty");
        let file = service::config_file(&ctx);
        let put = |value: Value| {
            change(&file, |config| {
                *config = serde_json::from_value(value).unwrap();
                Ok(())
            })
        };
        put(json!({ "env": {} })).unwrap();
        assert!(file.exists());
        put(json!({})).unwrap();
        assert!(!file.exists());
        put(json!({})).unwrap();
    }

    #[test]
    fn 在运行的服务报出来_有会话在干活的_和配置不一样的写明() {
        let (ctx, book) = place("run");
        let fake = Fake::new();
        let config = service::config_file(&ctx);
        write(&config, &json!({ "port": fake.port })).unwrap();
        let told = json!({ "id": "a", "pid": 42, "password": "p", "url": format!("http://127.0.0.1:{}", fake.port) });
        write(&service::state_file(&ctx), &told).unwrap();
        let look = |env: Vars| sync_in(&book, &ask(&[&ctx], env)).unwrap().services;
        assert!(look(want(URL)).is_empty(), "旧版问不出，不动它");
        fake.data("/api/session/active", json!({}));
        fake.data("/api/experimental/job", json!([]));
        let found = look(want(URL));
        assert_eq!(
            (found[0].pid, found[0].busy, found[0].stale),
            (42, false, false)
        );
        assert_eq!(found[0].restart, ["service", "restart"]);
        fake.data(
            "/api/session/active",
            json!({ "ses_1": { "type": "running" } }),
        );
        assert!(look(want(URL))[0].busy);
        fake.data("/api/session/active", json!({}));
        fake.data("/api/experimental/job", json!([{ "id": "job_1" }]));
        assert!(look(Vars::new())[0].busy);
        // 去掉过了，和它没有关系了
        assert!(look(Vars::new()).is_empty());
        write(&config, &json!({ "port": 1 })).unwrap();
        assert!(look(Vars::new())[0].stale);
    }
}
