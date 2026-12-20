//! 插件管理：有哪些 agent 实现、谁做哪一组、起进程、握手、心跳、时限。
//!
//! 现在只有编进来的官方几家（[`BUILTIN`]），由 kuaid 用自己这个文件另起进程（`kuaid agent-impl
//! <名字>`），走的是和第三方插件同一套消息。第三方的（`~/.kuai/plugins/`）、由用户选、确认，还没做。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_plugin::manifest::{Group, Manifest, Os};
use fr_plugin::proto::{Initialize, Initialized, Lanes};
use fr_plugin::rpc::{Incoming, Peer, RpcError};
use fr_plugin::serve::Agent;
use fr_plugin::version::Version;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// 编进来的一家：清单，和它怎么服务。
struct Builtin {
    manifest: &'static str,
    serve: fn(),
    /// 进程里起一个（测试用：测试程序不能把自己当插件起）
    #[cfg_attr(not(test), allow(dead_code))]
    agent: fn() -> Arc<dyn Agent>,
}

const BUILTIN: &[Builtin] = &[
    Builtin {
        manifest: agent_claude::MANIFEST,
        serve: agent_claude::serve,
        agent: || agent_claude::Claude::new(),
    },
    Builtin {
        manifest: agent_codex::MANIFEST,
        serve: agent_codex::serve,
        agent: || agent_codex::Codex::new(),
    },
    Builtin {
        manifest: agent_opencode::MANIFEST,
        serve: agent_opencode::serve,
        agent: || agent_opencode::OpenCode::new(),
    },
];

/// 握手最多等多久
const HANDSHAKE: Duration = Duration::from_secs(10);
/// 心跳：隔这么久一次，连着这么多次没回算没了
pub const BEAT: Duration = Duration::from_secs(10);
const MISSED: u64 = 3;
/// 没人用了这么久就结束进程
const IDLE: Duration = Duration::from_secs(600);

/// `kuaid agent-impl <名字>`：当这一家的插件进程，在标准输入输出上服务到读到头。
pub fn serve(name: &str) -> anyhow::Result<()> {
    // 起自己那家程序问（能选什么、额度）的照 kuaid 开终端那样起；设了代理的带上
    crate::proxy::init(
        crate::workspaces::Workspaces::default_file()
            .path()
            .to_path_buf(),
    );
    fr_plugin::run::set_runner(fr_plugin::run::Runner {
        spawn: spawn_program,
        text: crate::launch_env::text_of,
        noise: crate::launch_env::noise,
    });
    for builtin in BUILTIN {
        if Manifest::parse(builtin.manifest).is_ok_and(|manifest| manifest.name == name) {
            (builtin.serve)();
            return Ok(());
        }
    }
    anyhow::bail!("没有这个 agent 实现：{name}")
}

/// 插件进程里起它那家程序（[`fr_plugin::run`]）：照预设的命令（空的是程序自己的名字），在主目录里。
fn spawn_program(
    launch: &fr_plugin::run::Launch,
) -> Result<(Arc<fr_core::exec::Tree>, fr_core::exec::Pipes), String> {
    let ctx = launch.ctx;
    let bin = fr_core::program::Program::by_id(&ctx.program).map_or("", |program| program.bin());
    let command = match ctx.command.trim() {
        "" => bin,
        command => command,
    };
    let cwd = match ctx.cwd.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.cwd.clone(),
    };
    let env: Vec<(&str, String)> = (launch.env.iter())
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    let cwd = std::path::Path::new(&cwd);
    crate::launch_env::spawn(command, launch.args, cwd, launch.drop_env, &env)
        .map_err(|err| format!("{err:#}"))
}

/// 一个请求最多等多久（从交给插件算起）。
pub fn limit(method: &str, params: &Value) -> Duration {
    Duration::from_secs(match method {
        "view" | "links" | "hook.event" => 1,
        "locate" if params["quick"] == true => 1,
        "records.read" if params["mode"] == "open" => 60,
        "locate" | "records.read" | "session.open" => 10,
        // 要起一次程序问
        "caps" | "quota" => 100,
        _ => 60,
    })
}

struct Known {
    manifest: Manifest,
    #[cfg_attr(not(test), allow(dead_code))]
    agent: fn() -> Arc<dyn Agent>,
}

pub struct Plugins {
    known: Vec<Known>,
    running: Mutex<HashMap<String, Arc<Running>>>,
}

impl Default for Plugins {
    fn default() -> Plugins {
        let known = (BUILTIN.iter())
            .filter_map(|builtin| match Manifest::parse(builtin.manifest) {
                Ok(manifest) => Some(Known {
                    manifest,
                    agent: builtin.agent,
                }),
                Err(err) => {
                    crate::daemon::log(&format!("编进来的 agent 实现的清单读不了：{err}"));
                    None
                }
            })
            .collect();
        Plugins {
            known,
            running: Mutex::new(HashMap::new()),
        }
    }
}

impl Plugins {
    /// 程序 `program` 的 `group` 这一组，在这个版本上由谁做。没有人做是 None。
    pub fn pick(
        &self,
        program: &str,
        group: Group,
        version: Option<&Version>,
    ) -> Option<&Manifest> {
        (self.known.iter())
            .map(|known| &known.manifest)
            .filter(|manifest| {
                (manifest.agent.as_ref()).is_some_and(|agent| agent.program == program)
            })
            .find(|manifest| manifest.group(group, version, Os::here()).is_some())
    }

    /// 这家程序有没有人做（不看版本）：要不要去认它的进程。
    pub fn knows(&self, program: &str) -> bool {
        self.known.iter().any(|known| {
            (known.manifest.agent.as_ref()).is_some_and(|agent| agent.program == program)
        })
    }

    /// 起着的那个插件；没起、没了就起一个。
    pub fn get(&self, name: &str) -> Result<Arc<Running>, RpcError> {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = running.get(name).filter(|found| found.alive()) {
            found.touch();
            return Ok(found.clone());
        }
        let known = (self.known.iter().find(|known| known.manifest.name == name))
            .ok_or_else(|| RpcError::other(format!("没有这个 agent 实现：{name}")))?;
        let started = Running::start(known)?;
        running.insert(name.to_string(), started.clone());
        Ok(started)
    }

    /// 心跳，顺带结束没人用的。隔 [`BEAT`] 调用一次；`used` 是有会话在用的插件。
    pub fn beat(&self, used: &HashSet<String>) {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        running.retain(|name, plugin| {
            if !plugin.alive() {
                return false;
            }
            if used.contains(name) {
                plugin.touch();
            } else if plugin.idle() >= IDLE {
                plugin.stop();
                return false;
            }
            plugin.ping();
            plugin.alive()
        });
    }

    pub fn stop_all(&self) {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        for (_, plugin) in running.drain() {
            plugin.stop();
        }
    }
}

/// 一条道：同时最多放进去几个请求，多的排队。
struct Lane {
    free: Mutex<u32>,
    freed: Condvar,
}

impl Lane {
    fn new(size: u32) -> Lane {
        Lane {
            free: Mutex::new(size.max(1)),
            freed: Condvar::new(),
        }
    }

    fn enter(&self) {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
    }

    fn leave(&self) {
        *self.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.freed.notify_one();
    }
}

/// 一个起着的插件。
pub struct Running {
    /// `名字@版本`
    pub label: String,
    peer: Arc<Peer>,
    child: Mutex<Option<std::process::Child>>,
    watch: Lane,
    dead: AtomicBool,
    pings: AtomicU64,
    pongs: Arc<AtomicU64>,
    used: Mutex<Instant>,
    /// 插件说记录变了的会话（`records.dirty`）
    dirty: Arc<Mutex<HashSet<String>>>,
}

impl Running {
    fn start(known: &Known) -> Result<Arc<Running>, RpcError> {
        let name = known.manifest.name.clone();
        let pongs = Arc::new(AtomicU64::new(0));
        let dirty: Arc<Mutex<HashSet<String>>> = Arc::default();
        let (peer, child) = spawn(known, &name, pongs.clone(), dirty.clone())?;
        let init = Initialize {
            protocol: fr_plugin::PROTOCOL,
            kuaid: crate::VERSION.to_string(),
            os: Os::here().id().to_string(),
        };
        let stop = |child: Option<std::process::Child>| {
            peer.close();
            if let Some(mut child) = child {
                let _ = child.kill();
                let _ = child.wait();
            }
        };
        let answer = (peer.call("initialize", json!(init), HANDSHAKE))
            .and_then(|value| fr_plugin::rpc::params::<Initialized>(value));
        let lanes = match answer {
            Ok(answer) if answer.protocol == fr_plugin::PROTOCOL => answer.lanes,
            Ok(answer) => {
                stop(child);
                return Err(RpcError::other(format!(
                    "{name} 的协议版本对不上：它是 {}，这里是 {}",
                    answer.protocol,
                    fr_plugin::PROTOCOL
                )));
            }
            Err(err) => {
                stop(child);
                return Err(RpcError::other(format!("{name} 没有起来：{}", err.message)));
            }
        };
        let Lanes { watch, .. } = lanes;
        crate::daemon::log(&format!("agent 实现 {} 起来了", known.manifest.label()));
        Ok(Arc::new(Running {
            label: known.manifest.label(),
            peer,
            child: Mutex::new(child),
            watch: Lane::new(watch),
            dead: AtomicBool::new(false),
            pings: AtomicU64::new(0),
            pongs,
            used: Mutex::new(Instant::now()),
            dirty,
        }))
    }

    /// 发一个观察道的请求，等回答。排队的时间不算进时限。
    pub fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<T, RpcError> {
        if !self.alive() {
            return Err(RpcError::new(RpcError::CLOSED, "agent 实现已退出"));
        }
        let params = fr_plugin::rpc::result(params)?;
        let limit = limit(method, &params);
        self.watch.enter();
        let answer = self.peer.call(method, params, limit);
        self.watch.leave();
        fr_plugin::rpc::params(answer?)
    }

    pub fn notify(&self, method: &str, params: impl Serialize) {
        if let Ok(params) = serde_json::to_value(params) {
            self.peer.notify(method, params);
        }
    }

    pub fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && !self.peer.is_closed()
    }

    /// 插件说过这个会话的记录变了没有（问过就清掉）。
    pub fn take_dirty(&self, session: &str) -> bool {
        (self.dirty.lock().unwrap_or_else(|e| e.into_inner())).remove(session)
    }

    fn touch(&self) {
        *self.used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    fn idle(&self) -> Duration {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    /// 发一次心跳；连着 [`MISSED`] 次没回的当它没了。
    fn ping(&self) {
        let sent = self.pings.load(Ordering::SeqCst);
        if sent.saturating_sub(self.pongs.load(Ordering::SeqCst)) >= MISSED {
            crate::daemon::log(&format!("agent 实现 {} 没有回心跳，结束它", self.label));
            self.stop();
            return;
        }
        let n = self.pings.fetch_add(1, Ordering::SeqCst) + 1;
        self.peer.notify("ping", json!({ "n": n }));
    }

    fn stop(&self) {
        self.dead.store(true, Ordering::SeqCst);
        self.peer.close();
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            // 关了它的标准输入它自己会退；等不到就结束它
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 插件发来的：心跳的回话、日志、记录变了；它问 kuaid 的（`host.*`）这一半还没有。
fn incoming(
    peer: &Peer,
    name: &str,
    pongs: &AtomicU64,
    dirty: &Mutex<HashSet<String>>,
    incoming: Incoming,
) {
    match incoming {
        Incoming::Notify { method, params } => match method.as_str() {
            "pong" => {
                if let Some(n) = params["n"].as_u64() {
                    pongs.fetch_max(n, Ordering::SeqCst);
                }
            }
            "host.log" => {
                let text = params["text"].as_str().unwrap_or_default();
                crate::daemon::log(&format!("[{name}] {text}"));
            }
            "records.dirty" => {
                if let Some(session) = params["at"]["session"].as_str() {
                    (dirty.lock().unwrap_or_else(|e| e.into_inner())).insert(session.to_string());
                }
            }
            _ => {}
        },
        Incoming::Request { id, method, .. } => peer.respond(
            id,
            Err(RpcError::new(
                RpcError::METHOD_NOT_FOUND,
                format!("没有这个方法：{method}"),
            )),
        ),
    }
}

/// 把读的那一头接上：一个线程读到头为止。
fn read_from(
    peer: Arc<Peer>,
    name: String,
    input: impl BufRead + Send + 'static,
    pongs: Arc<AtomicU64>,
    dirty: Arc<Mutex<HashSet<String>>>,
) {
    let spawned = std::thread::Builder::new()
        .name(format!("plugin-{name}"))
        .spawn(move || {
            let reader = peer.clone();
            reader.read(input, |message| {
                incoming(&peer, &name, &pongs, &dirty, message)
            });
        });
    if let Err(err) = spawned {
        crate::daemon::log(&format!("起不了读插件的线程：{err}"));
    }
}

/// 起插件进程：`kuaid agent-impl <名字>`，标准输入输出接成管子，标准错误输出进日志。
#[cfg(not(test))]
fn spawn(
    _known: &Known,
    name: &str,
    pongs: Arc<AtomicU64>,
    dirty: Arc<Mutex<HashSet<String>>>,
) -> Result<(Arc<Peer>, Option<std::process::Child>), RpcError> {
    use std::process::{Command, Stdio};
    let exe = crate::exe().map_err(|err| RpcError::other(format!("找不到 kuaid 自己：{err}")))?;
    let mut command = Command::new(exe);
    command
        .args(["agent-impl", name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：常驻进程没有控制台，不加就给它新开一个
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|err| RpcError::other(format!("起不了 {name}：{err}")))?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        return Err(RpcError::other(format!("起不了 {name}")));
    };
    let peer = Peer::new(stdin);
    read_from(
        peer.clone(),
        name.to_string(),
        BufReader::new(stdout),
        pongs,
        dirty,
    );
    let label = name.to_string();
    let _ = std::thread::Builder::new()
        .name(format!("plugin-{name}-err"))
        .spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                crate::daemon::log(&format!("[{label}] {line}"));
            }
        });
    Ok((peer, Some(child)))
}

/// 测试里：在进程里起，用两根管子接上，走的还是那一套收发。
#[cfg(test)]
fn spawn(
    known: &Known,
    name: &str,
    pongs: Arc<AtomicU64>,
    dirty: Arc<Mutex<HashSet<String>>>,
) -> Result<(Arc<Peer>, Option<std::process::Child>), RpcError> {
    let pipe = || std::io::pipe().map_err(|err| RpcError::other(err.to_string()));
    let (to_plugin_read, to_plugin_write) = pipe()?;
    let (from_plugin_read, from_plugin_write) = pipe()?;
    let agent = (known.agent)();
    std::thread::spawn(move || {
        fr_plugin::serve::serve_on(agent, BufReader::new(to_plugin_read), from_plugin_write);
    });
    let peer = Peer::new(to_plugin_write);
    read_from(
        peer.clone(),
        name.to_string(),
        BufReader::new(from_plugin_read),
        pongs,
        dirty,
    );
    Ok((peer, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::{Screen, View, ViewAsk};

    #[test]
    fn 编进来的那一家_起得来_问得通_心跳有回() {
        let plugins = Plugins::default();
        let version = Version::parse("2.1.353");
        let manifest = plugins
            .pick("claude", Group::Screen, version.as_ref())
            .unwrap();
        assert_eq!(manifest.name, "claude-official");
        // 太旧的版本没人做；认不出版本当最新
        let old = Version::parse("1.0.0");
        assert!(
            plugins
                .pick("claude", Group::Session, old.as_ref())
                .is_none()
        );
        assert!(plugins.pick("claude", Group::Session, None).is_some());
        let codex = plugins.pick("codex", Group::Session, None).unwrap();
        assert_eq!(codex.name, "codex-official");
        assert!(plugins.pick("opencode", Group::Session, None).is_some());
        assert!(plugins.pick("gemini", Group::Session, None).is_none());
        assert!(plugins.knows("claude") && plugins.knows("codex") && !plugins.knows("gemini"));

        let running = plugins.get("claude-official").unwrap();
        let ask = ViewAsk {
            at: Default::default(),
            screen: Screen::default(),
        };
        let view: View = running.call("view", &ask).unwrap();
        assert_eq!(view.screen, fr_plugin::proto::ScreenKind::Unknown);
        // 没有的方法照协议报错，不当成插件坏了
        let err = running.call::<Value>("nope", json!({})).unwrap_err();
        assert!(err.is(RpcError::METHOD_NOT_FOUND));
        assert!(running.alive());

        let used: HashSet<String> = ["claude-official".to_string()].into();
        plugins.beat(&used);
        let deadline = Instant::now() + Duration::from_secs(5);
        while running.pongs.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(running.pongs.load(Ordering::SeqCst), 1);
        // 再要一次是同一个；结束以后再要是新起的
        assert!(Arc::ptr_eq(
            &running,
            &plugins.get("claude-official").unwrap()
        ));
        plugins.stop_all();
        assert!(!running.alive());
        assert!(plugins.get("claude-official").unwrap().alive());
        assert!(plugins.get("nobody").is_err());
    }
}
