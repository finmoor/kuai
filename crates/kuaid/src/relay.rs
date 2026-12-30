//! 替客户端连这台电脑名单里的主机。
//!
//! 别的电脑的 kuaid 连着这台、要连这台名单里的主机时（比如本机连 A，再连 A 名下的 B），那台电脑不用
//! 配置 B：由这里起 ssh 连过去，ssh 的标准输入输出经客户端这条连接来回转。客户端在上面做的和直接连
//! 一样：装 kuaid、启动转接程序、握手。
//!
//! 怎么连照这台电脑的名单（[`Store::servers`]，跳板机也照它串起来）。要密码、口令时先用这台电脑知道
//! 的（存着的，这次运行里输入过、登录上了的），没有、不对再问发起的那个客户端（提问里带着这条转接的
//! 请求编号）。它答了、登录上了的由这台电脑记着（[`Login`]）：一次连接要起几个 ssh（问、装、启动），
//! 后面的不用再问。
//!
//! 停用着的不给连。连着的时候名单里这台的地址、登录方式、跳板机改了，或者它停用、删了：照旧设置
//! 起的那个 ssh 结束掉（[`Relays::follow`]），客户端那头的连接跟着断，再连照新的。
//!
//! 名单里不经 ssh 的那些（[`fr_core::store::Reach`]）一样转，起的是插件给的命令。

use crate::sync::LockExt as _;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};

use anyhow::Result;
use fr_core::protocol::Response;
use fr_core::store::Store;
use serde_json::json;

use crate::dial::Way;
use crate::dial::pipes::{Ctl, Pipes};
use crate::dial::window::{Taken, Window};
use crate::out::Outbox;
use crate::sshx::login::{self, Asker};

/// 标准错误留最后这么多，看 ssh 是不是说登录被拒绝
const SAID_TAIL: usize = 4096;

/// 起 ssh 的命令：连 `server`（这台电脑名单里的主机的 id），在上面执行 `remote`。`secret_of` 给出
/// 一台主机知道的密码、口令；`asker` 是发起的客户端（见 [`login::command`]）；`askpass_env` 是密码
/// 转发要的环境变量（没开成是空的）。返回命令、它的 askpass 标记（转接结束时撤掉）、照什么连的。
/// 名单里没有这台、它或者它要经过的哪台停用着是 Err。
pub fn command(
    store: &Store,
    secret_of: &dyn Fn(&str) -> Option<String>,
    (server, remote): (&str, &str),
    asker: &Asker,
    askpass_env: &[(String, String)],
) -> Result<(Command, Vec<String>, Way)> {
    let way = Way::of(store, server)?;
    let (target, route) = way.nodes();
    let (mut target, mut route) = (target.clone(), route.to_vec());
    crate::dial::pick::settle(store, route.first_mut().unwrap_or(&mut target));
    let nodes = (&target, route.as_slice());
    let (cmd, tags) = login::command(nodes, secret_of, asker, askpass_env, remote);
    Ok((cmd, tags, way))
}

/// 一条转接的 ssh 登录得怎么样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// 登录上了：主机上的命令有了输出
    Passed,
    /// 没登录上就结束了，ssh 说是被拒绝
    Denied,
}

/// 往 ssh 的标准输入写的东西。
enum Input {
    Bytes(Vec<u8>),
    /// 写完了，关掉标准输入
    Eof,
}

/// 一条转接。
struct Relay {
    input: mpsc::Sender<Input>,
    /// 还没起来的（[`Relays::reserve`]）是 None
    ctl: Option<Arc<dyn Ctl>>,
    /// 照什么连的；TCP 连接（`net.open`）没有
    way: Option<Way>,
    /// 没起来的：先来的输入在这等着
    early: Option<mpsc::Receiver<Input>>,
    /// 没起来就不要了
    killed: bool,
    /// 输出的流量控制（见 [`fr_core::protocol::NetOpen`]）
    window: Option<Arc<Window>>,
}

impl Relay {
    fn kill(&mut self) {
        self.killed = true;
        if let Some(window) = &self.window {
            window.close();
        }
        if let Some(ctl) = &self.ctl {
            ctl.kill();
        }
    }
}

/// 一个客户端开着的转接，按请求的编号记。
#[derive(Default)]
pub struct Relays(Mutex<HashMap<u64, Relay>>);

impl Relays {
    /// 要等一会儿才起得来的先占着编号：这之间来的输入留着，来的取消记着。起不来的要
    /// [`Self::release`]。
    pub fn reserve(&self, id: u64) {
        let (input, early) = mpsc::channel();
        let relay = Relay {
            input,
            ctl: None,
            way: None,
            early: Some(early),
            killed: false,
            window: None,
        };
        self.0.locked().insert(id, relay);
    }

    /// 占着的没起来：不要了。
    pub fn release(&self, id: u64) {
        let mut relays = self.0.locked();
        if relays.get(&id).is_some_and(|relay| relay.ctl.is_none()) {
            relays.remove(&id);
        }
    }

    /// 接上 `net.open` 开的 TCP 连接。`window` 不是 0 的带流量控制。
    pub fn open_net(self: &Arc<Self>, id: u64, pipes: Pipes, window: u64, out: &Outbox) {
        let window = (window > 0).then_some(window);
        self.start(id, (pipes, None, false), window, out, |_| {});
    }

    /// 接上起好的 ssh（`pipes`，照 `way` 连的），它的输出作为请求 `id` 的流发给客户端：标准输出
    /// `chunk: true`，标准错误 `chunk: true, err: true`，结束时最后一条 `result` 是 `{code}`；`keyed`
    /// （用知道的私钥口令只试了公钥认证）又被拒绝了的，带上 `keyed: true`。登录得怎么样告诉
    /// `on_login`（至多一次，「登录上了」先于那块输出发出去）；它在最后一条之前丢掉。
    pub fn open(
        self: &Arc<Self>,
        id: u64,
        opened: (Pipes, Option<Way>, bool),
        out: &Outbox,
        on_login: impl Fn(Login) + Send + 'static,
    ) {
        self.start(id, opened, None, out, on_login);
    }

    fn start(
        self: &Arc<Self>,
        id: u64,
        (pipes, way, keyed): (Pipes, Option<Way>, bool),
        window: Option<u64>,
        out: &Outbox,
        on_login: impl Fn(Login) + Send + 'static,
    ) {
        let Pipes {
            mut stdin,
            stdout,
            stderr,
            ctl,
        } = pipes;
        let flow = window.map(|size| Arc::new(Window::new(size)));
        let inputs = {
            let mut relays = self.0.locked();
            let reserved = relays.remove(&id);
            let killed = reserved.as_ref().is_some_and(|relay| relay.killed);
            let (input, inputs) = match reserved.map(|relay| (relay.input, relay.early)) {
                Some((input, Some(early))) => (input, early),
                _ => mpsc::channel(),
            };
            let mut relay = Relay {
                input,
                ctl: Some(ctl.clone()),
                way,
                early: None,
                killed: false,
                window: flow.clone(),
            };
            if killed {
                relay.kill();
            }
            relays.insert(id, relay);
            inputs
        };

        // 写标准输入放在自己的线程里：ssh 收得慢时不能卡住读这个客户端的下一个请求
        // （其中可能就有 ssh 在等的密码回答）
        let mut taken = window.map(|size| (Taken::new(size), out.clone()));
        std::thread::spawn(move || {
            while let Ok(Input::Bytes(bytes)) = inputs.recv() {
                if stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
                if let Some((taken, out)) = &mut taken
                    && let Some(count) = taken.add(bytes.len())
                {
                    let ack = Response {
                        id,
                        chunk: true,
                        result: Some(json!({ "ack": count })),
                        ..Default::default()
                    };
                    out.push(&ack, &[]);
                }
            }
            // 收到 Eof、或者转接结束了：丢掉 stdin 就是关掉 ssh 的标准输入
        });
        let said = Arc::new(Mutex::new(Vec::new()));
        let (err_out, tail) = (out.clone(), said.clone());
        let errors = std::thread::spawn(move || {
            pump(stderr, id, true, &err_out, |bytes| {
                let mut tail = tail.locked();
                tail.extend_from_slice(bytes);
                let over = tail.len().saturating_sub(SAID_TAIL);
                tail.drain(..over);
            })
        });
        let relays = self.clone();
        let out = out.clone();
        std::thread::spawn(move || {
            let mut passed = false;
            pump(stdout, id, false, &out, |bytes| {
                if !std::mem::replace(&mut passed, true) {
                    on_login(Login::Passed);
                }
                if let Some(flow) = &flow {
                    flow.take(bytes.len());
                }
            });
            let _ = errors.join();
            // 输出都读完了才等：ssh 这时已经结束或者正在结束
            let code = ctl.wait();
            let said = String::from_utf8_lossy(&said.locked()).into_owned();
            let denied = !passed && fr_core::ssh::refuses(&said);
            if denied {
                on_login(Login::Denied);
            }
            drop(on_login);
            relays.0.locked().remove(&id);
            let result = match denied && keyed {
                true => json!({ "code": code, "keyed": true }),
                false => json!({ "code": code }),
            };
            let done = Response {
                id,
                result: Some(result),
                ..Default::default()
            };
            out.push(&done, &[]);
        });
    }

    /// 客户端发来的字节写进 ssh 的标准输入；`eof` 为真时写完关掉它。转接已经结束就丢掉。
    pub fn input(&self, relay: u64, bytes: Vec<u8>, eof: bool) {
        let relays = self.0.locked();
        let Some(relay) = relays.get(&relay) else {
            return;
        };
        if !bytes.is_empty() {
            let _ = relay.input.send(Input::Bytes(bytes));
        }
        if eof {
            let _ = relay.input.send(Input::Eof);
        }
    }

    /// 客户端又收下了转接 `relay` 的 `count` 字节输出（带流量控制的才说）。
    pub fn ack(&self, relay: u64, count: u64) {
        let window = (self.0.locked().get(&relay)).and_then(|relay| relay.window.clone());
        if let Some(window) = window {
            window.give(count);
        }
    }

    /// 结束一条转接（客户端取消了）；不是转接的编号就什么也不做。
    pub fn kill(&self, id: u64) {
        // 不会卡住读下一个请求：Windows 上要启动 taskkill，kill 放在别的线程里做
        if let Some(relay) = self.0.locked().get_mut(&id) {
            relay.kill();
        }
    }

    /// 名单变了（现在是 `store`）：照旧设置连着的转接结束掉。
    pub fn follow(&self, store: &Store) {
        for relay in self.0.locked().values_mut() {
            if relay.way.as_ref().is_some_and(|way| !way.holds(store)) {
                relay.kill();
            }
        }
    }

    /// 结束所有转接（客户端断开了）。
    pub fn kill_all(&self) {
        self.0.locked().values_mut().for_each(Relay::kill);
    }
}

/// 把一根管子里读到的原样发给客户端，读到头为止；每读到一块先给 `seen` 看。客户端收得慢时
/// [`Outbox::send`] 会等，ssh 跟着慢下来。
fn pump(mut from: impl Read, id: u64, err: bool, out: &Outbox, mut seen: impl FnMut(&[u8])) {
    let mut buf = vec![0u8; fr_core::exec::CHUNK_SIZE];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                seen(&buf[..n]);
                let header = Response {
                    id,
                    chunk: true,
                    err,
                    bytes: n as u64,
                    ..Default::default()
                };
                out.send(&header, &buf[..n]);
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dial::Tags;
    use crate::sshx::answers;
    use fr_core::hop;
    use fr_core::store::Server;
    use std::path::Path;

    fn store() -> Store {
        let server = |id: &str, jump: Option<&str>| Server {
            id: id.into(),
            name: id.into(),
            destination: format!("ssh://root@{id}:2222"),
            jump: jump.map(str::to_string),
            ..Server::default()
        };
        let mut store = Store {
            servers: vec![server("s91", Some("s49")), server("s49", None)],
            ..Store::default()
        };
        store.servers[0].password_auth = true;
        store.servers[1].identity_file = Some(r"C:\keys\id_49".into());
        store
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn env_of(cmd: &Command, name: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()))
    }

    fn asker<'a>(env: &'a [(String, String)], helper: &'a Path, quiet: bool) -> Asker<'a> {
        Asker {
            conn: 7,
            request: 31,
            env,
            helper,
            quiet,
        }
    }

    #[test]
    fn 照这台的名单连_开不了密码转发时只用密钥() {
        let env = vec![(fr_core::askpass::TAG_ENV.to_string(), "c7".to_string())];
        let helper = Path::new(r"C:\Users\me\.kuai\1.14.0-abc\kuaid.exe");
        let none = |_: &str| None;
        let run = |server: &str, quiet: bool| {
            command(
                &store(),
                &none,
                (server, "true"),
                &asker(&env, helper, quiet),
                &[],
            )
        };
        let (cmd, tags, way) = run("s91", false).unwrap();
        assert!(tags.is_empty());
        // 照什么连的：跳板机在前，目标主机在后
        assert_eq!(way.nodes().0.id, "s91");
        assert_eq!(way.nodes().1.len(), 1);
        assert!(way.holds(&store()));
        let list = args(&cmd);
        // 目标主机用密码登录，命令在最后
        assert!(list.contains(&"PreferredAuthentications=keyboard-interactive,password".into()));
        assert_eq!(
            list[list.len() - 3..],
            ["--", "ssh://root@s91:2222", "true"]
        );
        // 经跳板机：不设超时，转接交给 kuaid 自己
        assert!(!list.iter().any(|arg| arg.starts_with("ConnectTimeout")));
        let proxy = list
            .iter()
            .find(|arg| arg.starts_with("ProxyCommand="))
            .unwrap();
        assert!(proxy.contains("kuaid.exe\" --ssh-hop 0 %h %p"), "{proxy}");
        // 问不了人：不许 ssh 问，标记用客户端的
        assert!(list.contains(&"BatchMode=yes".into()));
        assert_eq!(
            env_of(&cmd, fr_core::askpass::TAG_ENV).as_deref(),
            Some("c7")
        );
        let hops = env_of(&cmd, hop::HOPS_ENV).unwrap();
        assert!(
            hops.contains("ssh://root@s49:2222") && hops.contains("id_49"),
            "{hops}"
        );
        assert!(hops.contains("\"tag\":\"c7\""), "{hops}");

        // 直接连的：10 秒连不上就放弃
        let direct = args(&run("s49", false).unwrap().0);
        assert!(direct.contains(&"ConnectTimeout=10".into()));
        assert!(direct.contains(&"IdentitiesOnly=yes".into()));
        assert!(run("没有", false).is_err());
    }

    #[test]
    fn 存着的密码自动回答_没存的问发起的客户端_带着转接的请求编号() {
        use crate::sshx::answers::{Asked, Reply};
        let env = vec![(fr_core::askpass::TAG_ENV.to_string(), "c7".to_string())];
        let helper = Path::new("kuaid");
        let askpass = vec![("SSH_ASKPASS".to_string(), "kuaid".to_string())];
        // 目标主机 s91 的密码存着，跳板机 s49 的没存
        let saved = |id: &str| (id == "s91").then(|| "pw91".to_string());
        let run = |quiet: bool| {
            command(
                &store(),
                &saved,
                ("s91", "true"),
                &asker(&env, helper, quiet),
                &askpass,
            )
            .unwrap()
        };
        let (cmd, tags, _) = run(false);
        // 各台各有标记：跳板机在前，目标主机在后
        assert_eq!(tags.len(), 2);
        assert_eq!(
            env_of(&cmd, fr_core::askpass::TAG_ENV).as_deref(),
            Some(tags[1].as_str())
        );
        let hops = env_of(&cmd, hop::HOPS_ENV).unwrap();
        assert!(hops.contains(&tags[0]), "{hops}");
        assert!(!args(&cmd).contains(&"BatchMode=yes".into()));
        let ask = "root@s91's password: ";
        assert_eq!(
            answers::reply(&tags[1], ask),
            Some(Reply::Saved("pw91".into()))
        );
        // 存着的不对、ssh 再问：问发起的客户端，带着转接的请求编号、是哪台、上次的不对
        assert_eq!(
            answers::reply(&tags[1], ask),
            Some(Reply::Ask(Asked::new(7, 31, "s91", true)))
        );
        assert_eq!(
            answers::reply(&tags[0], ask),
            Some(Reply::Ask(Asked::new(7, 31, "s49", false)))
        );
        drop(Tags(tags.clone()));
        assert_eq!(answers::reply(&tags[0], ask), None);

        // 客户端在后台重连（quiet）：存着的照答，没存的那台不许 ssh 问
        let (cmd, tags, _) = run(true);
        assert_eq!(tags.len(), 1);
        assert!(!args(&cmd).contains(&"BatchMode=yes".into()));
        let hops = env_of(&cmd, hop::HOPS_ENV).unwrap();
        assert!(hops.contains("BatchMode=yes"), "{hops}");
        assert_eq!(
            answers::reply(&tags[0], ask),
            Some(Reply::Saved("pw91".into()))
        );
        assert_eq!(answers::reply(&tags[0], ask), Some(Reply::Refuse));
        drop(Tags(tags));
    }

    #[test]
    fn 转接的输出原样回来_标准输入写进去_结束时回退出码() {
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        let relays = Arc::new(Relays::default());
        // 拿 git 当被连的那一头：hash-object 读完标准输入才输出
        let mut cmd = Command::new("git");
        cmd.args(["hash-object", "--stdin"]);
        let pipes = crate::dial::pipes::spawn(cmd).unwrap();
        let way = Way::of(&store(), "s49").unwrap();
        relays.open(5, (pipes, Some(way), false), &out, |_| {});
        relays.input(5, b"hel".to_vec(), false);
        relays.input(5, b"lo\n".to_vec(), true);
        let mut reader = std::io::BufReader::new(reader);
        let mut stdout = Vec::new();
        loop {
            let (response, payload) = fr_core::protocol::read_message::<_, Response>(&mut reader)
                .unwrap()
                .unwrap();
            assert_eq!(response.id, 5);
            if response.chunk {
                if !response.err {
                    stdout.extend_from_slice(&payload);
                }
                continue;
            }
            assert_eq!(response.result.unwrap()["code"], 0);
            break;
        }
        // `echo hello | git hash-object --stdin` 的结果
        assert_eq!(
            String::from_utf8_lossy(&stdout).trim(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
        // 结束了的转接不再记着
        assert!(relays.0.locked().is_empty());
        out.close();
    }

    #[test]
    fn 占着编号时来的输入留着_取消记着_收下了才接着发() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let at = listener.local_addr().unwrap();
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        let mut reader = std::io::BufReader::new(reader);
        let mut next = move || {
            fr_core::protocol::read_message::<_, Response>(&mut reader)
                .unwrap()
                .unwrap()
        };
        let relays = Arc::new(Relays::default());
        relays.reserve(3);
        relays.input(3, b"early".to_vec(), true);
        let near = TcpStream::connect(at).unwrap();
        let (mut far, _) = listener.accept().unwrap();
        // 一个窗口 100 字节
        relays.open_net(3, crate::dial::pipes::tcp(near), 100, &out);
        // 收下的攒够四分之一才说：5 字节不说
        let mut got = String::new();
        far.read_to_string(&mut got).unwrap();
        assert_eq!(got, "early");
        // 头一块不管多大都发；没说收下，后面的不发
        far.write_all(&[1; 200]).unwrap();
        let mut seen = 0;
        while seen < 200 {
            let (response, payload) = next();
            assert!(response.chunk && response.result.is_none());
            seen += payload.len();
            relays.ack(3, payload.len() as u64);
        }
        far.write_all(&[2; 150]).unwrap();
        let (_, first) = next();
        far.write_all(&[3; 50]).unwrap();
        drop(far);
        std::thread::sleep(std::time::Duration::from_millis(100));
        relays.ack(3, first.len() as u64);
        let mut rest = first.len();
        let done = loop {
            let (response, payload) = next();
            if !response.chunk {
                break response;
            }
            rest += payload.len();
            relays.ack(3, payload.len() as u64);
        };
        assert_eq!(
            (rest, done.result.unwrap()["code"].clone()),
            (200, json!(0))
        );
        assert!(relays.0.locked().is_empty());

        // 起来以前取消了的：一起来就断开
        relays.reserve(4);
        relays.kill(4);
        let near = TcpStream::connect(at).unwrap();
        let (mut far, _) = listener.accept().unwrap();
        relays.open_net(4, crate::dial::pipes::tcp(near), 100, &out);
        assert!(matches!(far.read(&mut [0; 8]), Ok(0) | Err(_)));
        // 没起来就不要了的
        relays.reserve(5);
        relays.release(5);
        assert!(!relays.0.locked().contains_key(&5));
        out.close();
    }

    #[test]
    fn 用知道的口令只试公钥被拒绝_结束时告诉客户端() {
        let refused = |keyed: bool| {
            let (reader, writer) = std::io::pipe().unwrap();
            let out = Outbox::new(writer);
            let relays = Arc::new(Relays::default());
            let said = "u@h: Permission denied (publickey,keyboard-interactive).";
            #[cfg(windows)]
            let cmd = {
                use std::os::windows::process::CommandExt as _;
                let mut cmd = Command::new("cmd");
                cmd.raw_arg(format!("/c echo {said} 1>&2 & exit 255"));
                cmd
            };
            #[cfg(not(windows))]
            let cmd = {
                let mut cmd = Command::new("sh");
                cmd.args(["-c", &format!("echo '{said}' >&2; exit 255")]);
                cmd
            };
            let pipes = crate::dial::pipes::spawn(cmd).unwrap();
            let way = Way::of(&store(), "s49").unwrap();
            let seen = Arc::new(Mutex::new(None));
            let noted = seen.clone();
            relays.open(9, (pipes, Some(way), keyed), &out, move |result| {
                *noted.locked() = Some(result);
            });
            let mut reader = std::io::BufReader::new(reader);
            let result = loop {
                let (response, _) = fr_core::protocol::read_message::<_, Response>(&mut reader)
                    .unwrap()
                    .unwrap();
                if !response.chunk {
                    break response.result.unwrap();
                }
            };
            out.close();
            assert_eq!(*seen.locked(), Some(Login::Denied));
            result
        };
        assert_eq!(refused(true)["keyed"], true);
        assert_eq!(refused(false).get("keyed"), None);
    }
}
