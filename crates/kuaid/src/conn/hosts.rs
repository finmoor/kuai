//! 主机和 ssh：接通、测试、转发主机，ssh 会话，导入书签、主机密码，ssh 的转发、密钥、配对和 sftp。

use fr_core::protocol::ForwardNow;
use fr_core::secrets::SecretRef;
use fr_plugin::proto::ReachCommand;

use super::*;

/// 带 `host` 的 `hello`：接通那台主机（没连着就拨，见 [`crate::dial`]），结果是它的握手结果；之后这条
/// 连接上的消息都原样转给它。途中的提问、进度发到这条连接上。要等，在自己的线程里做。
pub(super) fn connect_host(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, ask: &HelloAsk) {
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let _caller = conn.dialing(id, &abort, ask.quiet);
    let store = shared.workspaces.get();
    // 认出是同一台、并掉了的编号：开着的页面还拿着它，照留下的那条连
    let (first, rest) = match ask.host.trim().split_once('>') {
        Some((first, rest)) => (first, format!(">{rest}")),
        None => (ask.host.trim(), String::new()),
    };
    let first = match store.server(first) {
        Some(_) => first,
        None => store.replica.kept_as(first),
    };
    let ask = &HelloAsk {
        host: format!("{first}{rest}"),
        ..ask.clone()
    };
    let known = store.server(&ask.host).cloned();
    let found = store.found_by(ask.host.trim()).is_some();
    let open = || -> Result<_> {
        let local = Local {
            store: shared.workspaces.get(),
            build: shared.build.clone(),
            exe: own_exe()?,
        };
        let front = Front {
            quiet: ask.quiet,
            start: ask.start,
            bundle: ask.bundle.as_ref(),
            ..conn.front(id, &abort)
        };
        let sink = Arc::new(FrontSink {
            out: conn.out.clone(),
            hangup: conn.hangup.clone(),
            lang: *conn.lang.locked(),
        });
        shared.hosts.open(&front, &local, ask, sink)
    };
    let mut opened = open();
    // 刚添加的是克隆出来的，和别的主机一个标识：给它换一个，等它重启好
    if let (Ok(tunnel), Some(known), false) = (&opened, &known, found) {
        let machine = tunnel.hello["machine"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let parted = crate::twin::part(shared, known, &machine).unwrap_or_else(|err| {
            crate::daemon::log(&format!("Could not renew the ID of a clone: {err:#}"));
            false
        });
        for _ in 0..if parted { 20 } else { 0 } {
            if let Ok(tunnel) = &opened {
                tunnel.close();
            }
            std::thread::sleep(Duration::from_secs(1));
            opened = open();
            let renewed = |tunnel: &Tunnel| tunnel.hello["machine"].as_str() != Some(&machine);
            if abort.fired() || opened.as_ref().is_ok_and(renewed) {
                break;
            }
        }
    }
    conn.running.locked().remove(&id);
    let tunnel = match opened {
        Ok(tunnel) => tunnel,
        Err(err) => return conn.reply(id, Err(crate::let_in::why(shared, &ask.host, err))),
    };
    let hello = tunnel.hello.clone();
    // 它是哪台电脑，连上了才知道：和名单里记的不一样就记下（别的电脑靠它认出同一台）
    let machine = hello.get("machine").and_then(Value::as_str);
    if let (Some(known), Some(machine)) = (known, machine.filter(|machine| !machine.is_empty())) {
        if found {
            if known.machine.as_deref() != Some(machine) {
                shared.sources.seen(shared, &known.id, machine);
            }
        } else {
            // 认下的是另一台：不接上去，不然在这台上做的都落到别的机器上
            let other = known.machine.as_ref().is_some_and(|was| was != machine);
            if other && known.reach.is_none() {
                let message = tr("该地址现在是另一台主机");
                let refused = ApiError::new(ErrorCode::Conflict, message);
                return conn.reply(id, Err(refused.into()));
            }
            let codes = hello.get("codes").cloned().unwrap_or_default();
            let codes: Vec<String> = serde_json::from_value(codes).unwrap_or_default();
            if let Err(err) = crate::replica::seen(shared, &known, machine, &codes) {
                crate::daemon::log(&format!("Could not save host ID: {err:#}"));
            }
        }
    }
    {
        // 先接通再回话：客户端收到结果以后发的头一条就要转过去
        let mut via = conn.via.locked();
        match &*via {
            Via::No => {
                let tunnel = Arc::new(tunnel);
                let acks = Arc::downgrade(&tunnel);
                conn.out.on_written(move |size| {
                    if let Some(tunnel) = acks.upgrade() {
                        tunnel.acked(size);
                    }
                });
                *via = Via::Open(tunnel);
            }
            // 等的时候客户端走了，或者这条连接已经通到一台主机了
            Via::Gone | Via::Open(_) => {
                let again = matches!(&*via, Via::Open(_));
                drop(via);
                tunnel.close();
                if again {
                    conn.reply(id, Err(bad_param("host")));
                }
                return;
            }
        }
    }
    // 这条连接上原来订阅的、接着的终端都放掉：之后只转那台主机的消息
    shared.events.leave(conn.id, None);
    shared.repos.tidy();
    shared.terms.detach(conn.id, None);
    shared.native.unwatch(conn.id, None);
    conn.reply(id, Ok(hello));
}

/// `host.test`：照给的设置登录一次，回主机的情况（见 [`Hosts::test`]）。途中的提问、进度发到这条连接
/// 上，可以取消。要等，在自己的线程里做。
pub(super) fn test_host(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: Value) {
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let _caller = conn.dialing(id, &abort, false);
    let tested = (|| {
        let test: HostTest = serde_json::from_value(params).map_err(bad)?;
        let local = Local {
            store: shared.workspaces.get(),
            build: shared.build.clone(),
            exe: own_exe()?,
        };
        let front = Front {
            bundle: test.bundle.as_ref(),
            ..conn.front(id, &abort)
        };
        let given = test.secret.as_deref().filter(|secret| !secret.is_empty());
        let secret = (given, test.no_saved);
        let tested = shared.hosts.test(&front, &local, &test.server, secret)?;
        Ok(serde_json::to_value(tested)?)
    })();
    conn.running.locked().remove(&id);
    conn.reply(id, tested);
}

/// `host.forward`：把主机上的端口转到这台电脑上（见 [`Hosts::forward`]），一直开到取消、这条连接断开，
/// 或者 ssh 结束。途中的提问、进度、开起来以后监听的端口发到这条连接上。在自己的线程里做。
pub(super) fn forward_host(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: Value) {
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let _caller = conn.dialing(id, &abort, false);
    let ended = (|| {
        let ask: HostForward = serde_json::from_value(params).map_err(bad)?;
        let local = Local {
            store: shared.workspaces.get(),
            build: shared.build.clone(),
            exe: own_exe()?,
        };
        shared
            .hosts
            .forward(&conn.front(id, &abort), &local, &ask)?;
        Ok(json!({}))
    })();
    conn.running.locked().remove(&id);
    conn.reply(id, ended);
}

/// `net.open`：开一条 TCP 连接，字节同转接（见 [`crate::sshx::route`]）。经名单里的一台的：先接通到
/// 它的链路，再请它开；进度报给这次找路。在自己的线程里做。
pub(super) fn net_open(shared: &Arc<Shared>, conn: &Arc<Conn>, id: u64, params: Value) {
    use crate::sshx::route::{self, Progress};
    let opened = (|| -> Result<()> {
        let ask: fr_core::protocol::NetOpen = serde_json::from_value(params).map_err(bad)?;
        if ask.via.is_empty() {
            let stream = route::connect(&ask.host, ask.port, ask.wait)?;
            let pipes = crate::dial::pipes::tcp(stream);
            conn.relays.open_net(id, pipes, ask.window, &conn.out);
            return Ok(());
        }
        let report = {
            let shared = shared.clone();
            let (run, step) = (ask.run, ask.step);
            move |said: Progress| {
                if run != 0 {
                    route::progress(&shared, run, step, said);
                }
            }
        };
        let linked = link_within(shared, &ask.via);
        let (link, hold) = match linked {
            Ok(linked) => linked,
            Err(err) => {
                report(Progress::Hop(Err(ApiError::from_anyhow(&err).message)));
                return Err(err);
            }
        };
        report(Progress::Hop(Ok(())));
        let pipes = link.net((&ask.host, ask.port), ask.wait, ask.window > 0);
        drop(hold);
        let pipes = match pipes {
            Ok(pipes) => pipes,
            Err(err) => {
                report(Progress::Tcp(Err(ApiError::from_anyhow(&err).message)));
                return Err(err);
            }
        };
        let (run, step) = (ask.run, ask.step);
        let pipes = watched(pipes, report, move || {
            if link.is_down() && run != 0 {
                route::lost(run, step);
            }
        });
        conn.relays.open_net(id, pipes, ask.window, &conn.out);
        Ok(())
    })();
    if let Err(err) = opened {
        conn.relays.release(id);
        conn.reply(id, Err(err));
    }
}

/// `host.reach`：名单里不经 ssh 的一台怎么进去，问接入它的插件。在自己的线程里做。
pub(super) fn reach_host(shared: &Shared, conn: &Arc<Conn>, id: u64, params: &Value) {
    let wake = params["wake"] == true;
    let reached = (required(params, "server"))
        .and_then(|server| ask_reach(shared, conn, id, (&server, wake)))
        .and_then(|(_, reached)| Ok(serde_json::to_value(crate::dial::reach::told(&reached))?));
    conn.reply(id, reached);
}

/// 替请求 `id` 问插件：名单里的 `server` 怎么进去。`wake` 是有人等着：没开着的可以开起来，可以问他。
fn ask_reach(
    shared: &Shared,
    conn: &Arc<Conn>,
    id: u64,
    (server, wake): (&str, bool),
) -> Result<(crate::dial::Way, ReachCommand)> {
    let store = shared.workspaces.get();
    let way = crate::dial::Way::of(&store, server)?;
    let reach = (way.nodes().0.reach.as_ref()).ok_or_else(|| bad_param("server"))?;
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let reached = {
        let _caller = conn.dialing(id, &abort, !wake);
        shared.hosts.reach(reach, wake)
    };
    conn.running.locked().remove(&id);
    Ok((way, reached?))
}

/// 替别的 kuaid 连名单里不经 ssh 的一台（`relay.open`，编号已经占着）：起插件给的命令。在自己的线程
/// 里做。
pub(super) fn relay_reach(shared: &Shared, conn: &Arc<Conn>, id: u64, ask: &RelayOpen) {
    let opened = (|| -> Result<()> {
        let (way, reached) = ask_reach(shared, conn, id, (&ask.server, !ask.quiet))?;
        let cmd = crate::dial::reach::command(&reached, &ask.command);
        let pipes = shared.hosts.spawn(cmd)?;
        conn.relays
            .open(id, (pipes, Some(way), false), &conn.out, |_| {});
        Ok(())
    })();
    if let Err(err) = opened {
        conn.relays.release(id);
        conn.reply(id, Err(err));
    }
}

/// 接通到名单里的 `server` 的链路（不许问人），最多等一会儿。
pub(crate) fn link_within(
    shared: &Arc<Shared>,
    server: &str,
) -> Result<(Arc<crate::dial::link::Link>, crate::dial::link::Hold)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (shared, server) = (shared.clone(), server.to_string());
    std::thread::spawn(move || {
        let linked = own_exe().and_then(|exe| {
            let local = Local {
                store: shared.workspaces.get(),
                build: shared.build.clone(),
                exe,
            };
            shared.hosts.quiet_link(&server, &local)
        });
        let _ = tx.send(linked);
    });
    match rx.recv_timeout(crate::sshx::route::LINK_WAIT) {
        Ok(linked) => linked,
        Err(_) => bail!(tf!(
            "超时（{n} 秒）",
            n = crate::sshx::route::LINK_WAIT.as_secs()
        )),
    }
}

/// 经别的主机开的 TCP 连接：头一块收到时报连上了，没收到就结束了报原因（标准错误里的），收到过的结束时
/// 调 `ended`。
fn watched(
    pipes: crate::dial::pipes::Pipes,
    report: impl Fn(crate::sshx::route::Progress) + Send + Sync + 'static,
    ended: impl Fn() + Send + Sync + 'static,
) -> crate::dial::pipes::Pipes {
    use crate::dial::pipes::{Ctl, Pipes};
    use crate::sshx::route::Progress;
    use std::sync::atomic::{AtomicBool, Ordering};
    let seen = Arc::new(AtomicBool::new(false));
    let said = Arc::new(Mutex::new(Vec::<u8>::new()));
    let report = Arc::new(report);
    struct Out<R> {
        inner: R,
        seen: Arc<AtomicBool>,
        report: Arc<dyn Fn(Progress) + Send + Sync>,
    }
    impl<R: std::io::Read> std::io::Read for Out<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            if n > 0 && !self.seen.swap(true, Ordering::AcqRel) {
                (self.report)(Progress::Tcp(Ok(())));
            }
            Ok(n)
        }
    }
    struct Err<R> {
        inner: R,
        said: Arc<Mutex<Vec<u8>>>,
    }
    impl<R: std::io::Read> std::io::Read for Err<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.said.locked().extend_from_slice(&buf[..n]);
            Ok(n)
        }
    }
    struct Watch {
        inner: Arc<dyn Ctl>,
        seen: Arc<AtomicBool>,
        said: Arc<Mutex<Vec<u8>>>,
        report: Arc<dyn Fn(Progress) + Send + Sync>,
        ended: Box<dyn Fn() + Send + Sync>,
    }
    impl Ctl for Watch {
        fn kill(&self) {
            self.inner.kill();
        }

        /// 转接在两根管子都读到头了才等（见 [`crate::relay::Relays::open`]）
        fn wait(&self) -> Option<i32> {
            let code = self.inner.wait();
            match self.seen.load(Ordering::Acquire) {
                true => (self.ended)(),
                false => {
                    let text = String::from_utf8_lossy(&self.said.locked())
                        .trim()
                        .to_string();
                    let text = match text.is_empty() {
                        true => tr("连接已断开").to_string(),
                        false => text,
                    };
                    (self.report)(Progress::Tcp(Result::Err(text)));
                }
            }
            code
        }
    }
    let Pipes {
        stdin,
        stdout,
        stderr,
        ctl,
    } = pipes;
    Pipes {
        stdin,
        stdout: Box::new(Out {
            inner: stdout,
            seen: seen.clone(),
            report: report.clone(),
        }),
        stderr: Box::new(Err {
            inner: stderr,
            said: said.clone(),
        }),
        ctl: Arc::new(Watch {
            inner: ctl,
            seen,
            said,
            report,
            ended: Box::new(ended),
        }),
    }
}

/// `ssh.open`：有同名的会话就接上，没有就起 ssh 连过去（见 [`crate::sshx`]）。
pub(super) fn open_ssh(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    id: u64,
    params: &SshOpen,
) -> Result<()> {
    if !params.key.starts_with(protocol::SSH_KEY) {
        return Err(bad_param("key"));
    }
    let size = Size::new(params.cols, params.rows);
    let store = shared.workspaces.get();
    if let Some(host) = store
        .host(&params.host)
        .filter(|host| host.connect.is_some())
    {
        let created = (shared.terms).open_ssh(&params, size, conn.caller(id), &conn.out, || {
            let dial = shared.ssh_dial(Some(conn), params.secrets.clone())?;
            let plan = crate::sshx::plugged::terminal(&dial, host)?;
            match caller::current().is_some_and(|caller| caller.stopped()) {
                true => Err(ApiError::new(ErrorCode::Cancelled, tr("已取消")).into()),
                false => Ok(plan),
            }
        })?;
        opened(shared, created, None);
        return Ok(());
    }
    let created = shared
        .terms
        .open_ssh(&params, size, conn.caller(id), &conn.out, || {
            let helper = own_exe()?;
            let store = shared.workspaces.get();
            // 请求里带的优先（这次连接期间输入的），没带的用这台电脑存的
            let mut secrets = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
            secrets.extend(params.secrets.clone());
            crate::sshx::plan(
                &store,
                &params.host,
                params.dir.as_deref(),
                &secrets,
                conn.id,
                &term_env(shared, conn),
                (&helper, &shared.ssh_run_dir()),
            )
        })?;
    let ask = (conn.clone(), params.host.clone(), params.secrets.clone());
    opened(shared, created, Some(ask));
    Ok(())
}

/// 新开的 SSH 会话：盯着它连上。`ask` 是谁开的、连哪台、带来的密码：连上了照它再去认系统
/// （[`crate::sshx::system`]）。
fn opened(
    shared: &Arc<Shared>,
    created: Option<Arc<crate::term::Session>>,
    ask: Option<(Arc<Conn>, String, BTreeMap<String, String>)>,
) {
    if let Some(session) = created {
        let shared = shared.clone();
        crate::sshx::watch(session, move |session| {
            if let Some((conn, host, secrets)) = ask {
                ask_system(&shared, &conn, &host, secrets);
            }
            ssh_connected(&shared, session)
        });
    }
}

/// 连上了 `host`：还不知道它是什么系统的，去问一次。
fn ask_system(shared: &Arc<Shared>, conn: &Conn, host: &str, secrets: BTreeMap<String, String>) {
    let store = shared.workspaces.get();
    let wanted =
        (store.host(host)).is_some_and(|host| crate::sshx::system::wanted(&shared.ssh_asked, host));
    if wanted && let Ok(dial) = shared.ssh_dial(Some(conn), secrets) {
        crate::sshx::system::ask(shared.clone(), dial, host.to_string());
    }
}

/// 连上了主机 `host`：记下时刻（「最近」、「上次连接」）。
pub(crate) fn touch(shared: &Shared, host: &str) -> Option<fr_core::store::Store> {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let store = shared.workspaces.get();
    if let Some(listed) = store.found_by(host) {
        shared.sources.touched(shared, &listed.id, host, at);
        return Some(store);
    }
    let touch = fr_core::store::Op::TouchHost {
        id: host.to_string(),
        at,
    };
    (shared.workspaces.apply(&[touch]))
        .map_err(|err| crate::daemon::log(&format!("{err:#}")))
        .ok()
}

/// SSH 会话连上了目标主机：记下时刻；主机设了连接后运行的快捷命令，等提示符出来替用户输入。
pub(super) fn ssh_connected(shared: &Shared, session: &Arc<crate::term::Session>) {
    let Some(host) = session.ssh.as_ref().map(|link| link.host().to_string()) else {
        return;
    };
    let Some(store) = touch(shared, &host) else {
        return;
    };
    let command = store
        .host(&host)
        .and_then(|host| host.run.as_deref())
        .and_then(|id| store.snippets.iter().find(|snippet| snippet.id == id))
        .map(|snippet| snippet.command.trim().to_string())
        .filter(|command| !command.is_empty());
    let Some(command) = command else {
        return;
    };
    // 屏幕上有了字、又停了一会儿：提示符出来了。等不到（10 秒）也照样输入。等的时候用户自己敲了键
    // 就不替他输入（同新建会话的预设，见 `Session::wait_launch`）：命令会拼进他打了一半的那一行
    let keys = session.keystrokes();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && session.is_alive() {
        let settled = session
            .glance()
            .quiet
            .is_some_and(|quiet| quiet >= Duration::from_millis(400));
        if settled || session.keystrokes() != keys {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if session.keystrokes() != keys {
        crate::daemon::log(&format!(
            "{host}: skipping post-connect commands because the user started typing"
        ));
        return;
    }
    session.input(format!("{command}\r").into_bytes());
}

/// `ssh.import.*`、`ssh.export`（见 [`crate::sshx::import`]）。
pub(super) fn ssh_import_request(shared: &Arc<Shared>, request: Request) -> Result<Value> {
    use crate::sshx::import;
    use fr_core::protocol::{SshExportAsk, SshImportRead};
    match request.method.as_str() {
        m::SSH_IMPORT_SCAN => Ok(serde_json::to_value(import::scan())?),
        m::SSH_IMPORT_READ => {
            let ask: SshImportRead = serde_json::from_value(request.params).map_err(bad)?;
            let batch = import::read(&ask, &shared.workspaces.get())?;
            Ok(serde_json::to_value(batch)?)
        }
        m::SSH_IMPORT_APPLY => {
            let batch = serde_json::from_value(request.params).map_err(bad)?;
            Ok(serde_json::to_value(import_apply(shared, batch)?)?)
        }
        _ => {
            let ask: SshExportAsk = serde_json::from_value(request.params).map_err(bad)?;
            let store = shared.workspaces.get();
            let passwords = match ask.passwords {
                true => crate::sshx::secrets::load(&shared.ssh_secrets(), &store),
                false => Default::default(),
            };
            let dir = shared.ssh_keys();
            let private = |id: &str| crate::sshx::vault::read(&dir, id);
            Ok(serde_json::to_value(import::export::export(
                &ask, &store, &passwords, private,
            )?)?)
        }
    }
}

/// `ssh.import.apply`：私钥存成密钥（同一把按指纹认），勾选的存进主机表（算的时候正好被别处改了
/// 就照新的重算），密码存进这台主机的密码文件。
fn import_apply(
    shared: &Arc<Shared>,
    mut batch: fr_core::ssh_import::Batch,
) -> Result<fr_core::protocol::SshImported> {
    use fr_core::ssh_import;
    use std::collections::BTreeMap;
    let hold = batch.hold.clone();
    crate::sshx::import::restore(&mut batch)?;
    let mut done = fr_core::protocol::SshImported::default();
    let (dir, mut working) = (shared.ssh_keys(), shared.workspaces.get());
    let (mut key_ops, mut made_keys) = (Vec::new(), Vec::new());
    let mut keys = BTreeMap::new();
    let wanted = (batch.items.iter().filter_map(|item| item.key.as_ref()))
        .chain(batch.groups.iter().filter_map(|group| group.key.as_ref()));
    for key in wanted {
        let Some(private) = key
            .private
            .as_deref()
            .filter(|_| !keys.contains_key(&key.fingerprint))
        else {
            continue;
        };
        match crate::sshx::vault::add(&dir, &working, &key.name, private.as_bytes(), &key.public) {
            Ok((added, made)) => {
                if !added.is_empty() {
                    done.keys += 1;
                    working.keys.push(made.clone());
                    made_keys.push(made.clone());
                    key_ops.extend(added);
                }
                keys.insert(made.fingerprint.clone(), made.id.clone());
                keys.insert(key.fingerprint.clone(), made.id);
            }
            Err(err) => {
                done.unkeyed.push(key.name.clone());
                done.key_error = Some(format!("{err:#}"));
            }
        }
    }
    let mut left = 5;
    let (plan, after) = loop {
        let mut working = shared.workspaces.get();
        let (rev, mut batch) = (working.version, batch.clone());
        ssh_import::settle(&mut batch.items, &working);
        working.keys.extend(made_keys.iter().cloned());
        let plan = ssh_import::plan(&working, &batch, &keys, |_| false);
        let ops: Vec<_> = (key_ops.iter().chain(&plan.ops)).cloned().collect();
        match shared.workspaces.apply_at(&ops, Some(rev)) {
            Ok(after) => break (plan, after),
            Err(err) if left > 0 && ApiError::code_of(&err) == Some(ErrorCode::Conflict) => {
                left -= 1
            }
            Err(err) => return Err(err),
        }
    };
    if let Some(hold) = &hold {
        crate::sshx::import::release(hold);
    }
    (done.added, done.updated, done.groups) = (plan.added, plan.updated, plan.groups);
    (done.forwards, done.snippets) = (plan.forwards, plan.snippets);
    // 密码一台一台存：存不了的接着存别的，一起报出来（主机已经加上了，之后可以补存）
    for (host, secret) in &plan.secrets {
        let saved =
            crate::sshx::secrets::set(&shared.ssh_secrets(), &after, &host.id, Some(secret));
        if let Err(err) = saved {
            done.unsaved.push(host.name.clone());
            done.unsaved_error = Some(format!("{err:#}"));
        }
    }
    Ok(done)
}

/// `host.secret.*`：名单里的主机存着的密码、口令。只能存、删、问有没有，取只给拨号用。结果都是它
/// 现在的情况。
pub(super) fn host_secret(shared: &Shared, request: &Request) -> Result<Value> {
    let id = required(&request.params, "host")?;
    let store = shared.workspaces.get();
    let server = (store.server(&id)).ok_or_else(|| gone(&tf!("未找到主机 {id}", id = id)))?;
    match request.method.as_str() {
        m::HOST_SECRET_SET => {
            let set: HostSecretSet = serde_json::from_value(request.params.clone()).map_err(bad)?;
            if set.secret.is_empty() {
                bail!(bad_param("secret"));
            }
            // 填的时候是密码还是口令：主机的登录方式在别处改过了就不存，不把密码存成口令
            let kind = match server.password_auth {
                true => SecretKind::Password,
                false => SecretKind::Passphrase,
            };
            if set.kind.is_some_and(|given| given != kind) {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    tr("主机的登录方式已更改。请重新填写。")
                ));
            }
            // 填的时候是给哪个地址、私钥文件的：输入以后别处改过就不存（旧地址的密码不交给新地址）
            let now = crate::secrets::binding_of(server);
            if set.binding.as_ref().is_some_and(|given| *given != now) {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    tr("主机的地址或登录方式已更改。请重新填写。")
                ));
            }
            shared.native.vouch_text(&set.secret)?;
            match set.keep_usable {
                true => drop(shared.secrets.set_unless_usable(server, &set.secret)?),
                false => shared.secrets.set(server, &set.secret)?,
            }
            // 存了新的：这次运行里输入过的那个不再排在它前面
            shared.hosts.forget(&id);
            shared.replica.unlocked(&id);
        }
        m::HOST_SECRET_DELETE => {
            shared.secrets.delete(&id)?;
            shared.hosts.forget(&id);
        }
        m::HOST_SECRET_SHOW => {
            let secret =
                (shared.secrets.get(server)).filter(|text| SecretRef::read(text).is_none());
            let secret = secret.ok_or_else(|| gone(tr("未保存密码")))?;
            return Ok(json!({ "secret": secret }));
        }
        _ => {}
    }
    let status = shared.secrets.status(server);
    let from = (shared.secrets.get(server)).and_then(|text| SecretRef::read(&text));
    Ok(serde_json::to_value(HostSecret { status, from })?)
}

/// 远程页的端口转发（见 [`crate::sshx::forward`]）。
pub(super) fn ssh_forward_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
) -> Result<Value> {
    use fr_core::store::Op;
    let id = request.id;
    let ask: fr_core::protocol::ForwardAsk = serde_json::from_value(request.params).map_err(bad)?;
    let store = shared.workspaces.get();
    let own = ask.id.is_empty() && request.method == m::SSH_FORWARD_OPEN;
    let forward = match own {
        // 临时的一条：只到那台自己
        true => Some(fr_core::store::Forward {
            host: ask.host.clone(),
            target: format!("127.0.0.1:{}", ask.port),
            ..Default::default()
        }),
        false => (store.forwards.iter())
            .find(|forward| forward.id == ask.id)
            .cloned(),
    };
    let mut forward = forward.ok_or_else(|| gone(tr("未找到端口转发")))?;
    match request.method.as_str() {
        m::SSH_FORWARD_START | m::SSH_FORWARD_STOP => {
            // 监听在打开它的电脑上的：那边的 Kuai 开着两段才算转发，这台开不了
            if forward.client && request.method == m::SSH_FORWARD_START {
                return Err(ApiError::new(
                    ErrorCode::BadRequest,
                    tr("此转发监听在打开它的电脑上，只能在该电脑的 Kuai 中开始"),
                )
                .into());
            }
            forward.on = request.method == m::SSH_FORWARD_START;
            let store = shared.workspaces.apply(&[Op::PutForward { forward }])?;
            // 上次没连上的不留着：重新起，要密码时问这个客户端
            shared.forwards.forget(&ask.id);
            shared.sync_forwards(Some((conn, ask.secrets)));
            Ok(serde_json::to_value(store)?)
        }
        "ssh.forward.open" => {
            let dial = shared.ssh_dial(Some(conn), ask.secrets)?;
            // 取消（`cancel`、客户端断开）时结束它
            let abort = Arc::new(Abort::default());
            (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
            let mut tell = |now: ForwardNow| {
                let now = Response {
                    id,
                    chunk: true,
                    result: Some(json!(now)),
                    ..Default::default()
                };
                conn.send(&now, &[]);
            };
            let ended = crate::sshx::forward::open(&dial, &forward, &abort, &mut tell);
            conn.running.locked().remove(&id);
            ended.map(|()| json!({}))
        }
        other => Err(unknown(other)),
    }
}

/// `system.watch`（见 [`crate::system`]）：在自己的线程里一份份回，取消、客户端断开了才算完。
pub(super) fn system_watch(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    let id = request.id;
    let ask: SystemAsk = match serde_json::from_value(request.params) {
        Ok(ask) => ask,
        Err(err) => return conn.reply(id, Err(bad(err))),
    };
    let flag = Arc::new(AtomicBool::new(false));
    (conn.running.locked()).insert(id, Stop::Flag(flag.clone()));
    let (shared, conn) = (shared.clone(), conn.clone());
    spawn(move || {
        let stopped = || flag.load(Ordering::Relaxed);
        let push = |info: Value| push_latest(&conn, id, info);
        let addrs = || shared.facts.get().addrs;
        let supported = match ask.hosts {
            Some(hosts) => {
                crate::system::hosts::watch(&shared, hosts, &stopped, &mut |all| push(json!(all)));
                true
            }
            None => crate::system::watch(ask.brief, &stopped, &mut |mut info| {
                if !ask.brief {
                    info.addrs = addrs();
                }
                push(json!(info));
            }),
        };
        conn.running.locked().remove(&id);
        conn.reply(id, Ok(json!({ "supported": supported })));
    });
}

/// 一直量着的流里的一份；收得慢的只要最新一份。
fn push_latest(conn: &Conn, id: u64, part: Value) {
    let round = Response {
        id,
        chunk: true,
        result: Some(part),
        ..Default::default()
    };
    conn.out.push_latest(id, &round, &[]);
}

/// `system.uses`（见 [`crate::system::uses`]）：同 [`system_watch`]。
pub(super) fn system_uses(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    let id = request.id;
    let ask: fr_core::system::UsesAsk = match serde_json::from_value(request.params) {
        Ok(ask) => ask,
        Err(err) => return conn.reply(id, Err(bad(err))),
    };
    let flag = Arc::new(AtomicBool::new(false));
    (conn.running.locked()).insert(id, Stop::Flag(flag.clone()));
    let (shared, conn) = (shared.clone(), conn.clone());
    spawn(move || {
        let supported = crate::system::uses::watch(
            ask,
            &|| shared.terms.shells(),
            &|| flag.load(Ordering::Relaxed),
            &mut |uses| push_latest(&conn, id, json!(uses)),
        );
        conn.running.locked().remove(&id);
        conn.reply(id, Ok(json!({ "supported": supported })));
    });
}

/// 主机的负载（见 [`crate::sshx::load`]）：每一轮回一份，ssh 结束了才算完。
pub(super) fn ssh_load_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
) -> Result<Value> {
    let id = request.id;
    let ask: fr_core::protocol::SshLoadAsk = serde_json::from_value(request.params).map_err(bad)?;
    let dial = shared.ssh_dial(Some(conn), ask.secrets)?;
    // 取消（`cancel`、客户端断开）时结束它
    let abort = Arc::new(Abort::default());
    (conn.running.locked()).insert(id, Stop::Abort(abort.clone()));
    let mut known = false;
    let mut each = |load: SystemInfo| {
        // 顺便记下是什么系统：升级过的跟着变
        if !std::mem::replace(&mut known, true) {
            crate::sshx::system::learn(shared, &ask.host, &load.os);
        }
        let round = Response {
            id,
            chunk: true,
            result: serde_json::to_value(load).ok(),
            ..Default::default()
        };
        conn.out.push_latest(id, &round, &[]);
    };
    let ended = crate::sshx::load::watch(&dial, (&ask.host, ask.top), &abort, &mut each);
    conn.running.locked().remove(&id);
    ended.map(|supported| json!({ "supported": supported }))
}

/// 远程页的「密钥」（见 [`crate::sshx::keys`]）：装到主机以外的都返回新的一份。
pub(super) fn ssh_key_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: &[u8],
) -> Result<Value> {
    use crate::sshx::{keys, vault};
    let ask: fr_core::protocol::SshKeyAsk = serde_json::from_value(request.params).map_err(bad)?;
    let home = keys::dir();
    let dir = shared.ssh_keys();
    // 新的一把：加进列表，回给前端
    let added = |name: &str, private: &[u8], public: &str| -> Result<Value> {
        let store = shared.workspaces.get();
        let (ops, key) = vault::add(&dir, &store, name, private, public)?;
        if !ops.is_empty() {
            shared.workspaces.apply(&ops)?;
        }
        Ok(json!({ "key": key }))
    };
    match request.method.as_str() {
        m::SSH_KEY_LIST => Ok(json!({ "items": keys::list(&home) })),
        m::SSH_KEY_READ => {
            if !keys::is_private(&home, &ask.name) {
                bail!(gone(tr("未找到密钥")));
            }
            let path = home.join(&ask.name);
            let private = std::fs::read_to_string(&path)?;
            let public = keys::checked_public(&path)
                .ok()
                .flatten()
                .unwrap_or_default();
            Ok(json!({ "private": private, "public": public }))
        }
        m::SSH_KEY_SCAN => {
            let store = shared.workspaces.get();
            let mut machines = vec![fr_core::protocol::ScannedMachine {
                server: String::new(),
                keys: keys::list(&home),
            }];
            let local = crate::dial::Local {
                store: store.clone(),
                build: shared.build.clone(),
                exe: own_exe()?,
            };
            // 名单里的各台一起问：连不上的不等它、不列
            let asked: Vec<_> = std::thread::scope(|scope| {
                let asking: Vec<_> = (store.servers.iter())
                    .filter(|server| !server.disabled)
                    .map(|server| {
                        let local = &local;
                        scope.spawn(move || {
                            let (link, _hold) = shared.hosts.quiet_link(&server.id, local).ok()?;
                            let mut reply = link.call(m::SSH_KEY_LIST, json!({})).ok()?;
                            let keys = serde_json::from_value(reply["items"].take()).ok()?;
                            Some(fr_core::protocol::ScannedMachine {
                                server: server.id.clone(),
                                keys,
                            })
                        })
                    })
                    .collect();
                asking
                    .into_iter()
                    .filter_map(|ask| ask.join().ok().flatten())
                    .collect()
            });
            machines.extend(asked);
            Ok(serde_json::to_value(fr_core::protocol::KeyScan {
                machines,
            })?)
        }
        m::SSH_KEY_ADOPT => {
            let (private, public) = match ask.server.is_empty() {
                true => {
                    if !keys::is_private(&home, &ask.name) {
                        bail!(gone(tr("未找到密钥")));
                    }
                    let path = home.join(&ask.name);
                    let public = keys::checked_public(&path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    (std::fs::read(&path)?, public)
                }
                false => {
                    let local = crate::dial::Local {
                        store: shared.workspaces.get(),
                        build: shared.build.clone(),
                        exe: own_exe()?,
                    };
                    let (link, _hold) = shared.hosts.quiet_link(&ask.server, &local)?;
                    let reply = link.call(m::SSH_KEY_READ, json!({ "name": ask.name }))?;
                    let text = |field: &str| reply[field].as_str().unwrap_or_default().to_string();
                    (text("private").into_bytes(), text("public"))
                }
            };
            added(&ask.name, &private, &public)
        }
        m::SSH_KEY_CREATE => {
            let scratch = vault::Scratch::new(&dir)?;
            let temp = scratch.path();
            keys::generate(temp, "key", &ask.kind, &ask.passphrase)?;
            let private = std::fs::read(temp.join("key"))?;
            let public = std::fs::read_to_string(temp.join("key.pub")).unwrap_or_default();
            added(&ask.name, &private, &public)
        }
        m::SSH_KEY_IMPORT => added(&ask.name, payload, &ask.public),
        m::SSH_KEY_DELETE => {
            shared.workspaces.apply(&[fr_core::store::Op::RemoveKey {
                id: ask.key.clone(),
            }])?;
            vault::remove(&dir, &ask.key);
            Ok(json!({}))
        }
        m::SSH_KEY_INSTALL => {
            let store = shared.workspaces.get();
            let key = store.key(&ask.key).cloned();
            let key = key.ok_or_else(|| gone(tr("未找到密钥")))?;
            let dial = shared.ssh_dial(Some(conn), ask.secrets)?;
            keys::install_public(&dial, &key.public, &ask.host)?;
            // 主机自己没选密钥的（沿用分组、照 ssh 自己的、用密码登录）：此后用这把。插件列出来的改不了
            let store = shared.workspaces.get();
            let own = store.found_by(&ask.host).is_none();
            let host = store.host(&ask.host).cloned();
            let used = match host {
                Some(host) if own && host.key.is_none() => {
                    let host = fr_core::store::Host {
                        key: Some(key.id.clone()),
                        password_auth: false,
                        ..host
                    };
                    shared
                        .workspaces
                        .apply(&[fr_core::store::Op::PutHost { host }])?;
                    true
                }
                _ => false,
            };
            Ok(json!({ "used": used }))
        }
        other => Err(unknown(other)),
    }
}

/// 远程页的主机当手机的跳板机（见 [`crate::sshx::phone`]）。
pub(super) fn ssh_pair_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
) -> Result<Value> {
    let ask: fr_core::pair::SshJump = serde_json::from_value(request.params).map_err(bad)?;
    let dial = shared.ssh_dial(Some(conn), BTreeMap::new())?;
    crate::sshx::phone::request(&dial, &request.method, ask)
}

/// 远程页的「文件」：主机上的经 SFTP（插件连的问插件），这台电脑自己的直接读写。
pub(super) fn sftp_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: &[u8],
) -> Result<(Value, Vec<u8>)> {
    let done = sftp_do(shared, conn, request, payload);
    for host in conn.sftp.fresh() {
        touch(shared, &host);
    }
    done
}

fn sftp_do(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: &[u8],
) -> Result<(Value, Vec<u8>)> {
    use crate::sshx::sftp;
    use fr_core::protocol::{SftpAsk, SftpCopy, SftpHandle};
    let id = request.id;
    let done = |result: Value| Ok((result, Vec::new()));
    let pool = &conn.sftp;
    // 打开着的文件：不用再连
    if matches!(
        request.method.as_str(),
        "sftp.read" | "sftp.write" | "sftp.close"
    ) {
        let ask: SftpHandle = serde_json::from_value(request.params).map_err(bad)?;
        return match request.method.as_str() {
            "sftp.read" => Ok((json!({}), sftp::read(pool, ask.handle)?)),
            "sftp.write" => sftp::write(pool, ask.handle, payload).and_then(|()| done(json!({}))),
            _ => sftp::close(pool, ask.handle, ask.from.as_ref()).and_then(|()| done(json!({}))),
        };
    }
    // 这台电脑存着的密码，加上客户端带来的（这次连接期间输入的）
    let dial = |carried| shared.ssh_dial(Some(conn), conn.sftp.remember(carried));
    if request.method == "sftp.copy" {
        let mut ask: SftpCopy = serde_json::from_value(request.params).map_err(bad)?;
        let dial = dial(std::mem::take(&mut ask.secrets))?;
        let job = pool.begin(id);
        let mut progress = |step| {
            let update = Response {
                id,
                chunk: true,
                result: Some(json!(step)),
                ..Default::default()
            };
            // 只留最新的一条：对方收得慢时不越积越多
            conn.out.push_latest(id, &update, &[]);
        };
        let (files, bytes) = sftp::copy(pool, &dial, &ask, &job, &mut progress)?;
        return done(json!({ "files": files, "bytes": bytes }));
    }
    let mut ask: SftpAsk = serde_json::from_value(request.params).map_err(bad)?;
    let dial = dial(std::mem::take(&mut ask.secrets))?;
    let place = &ask.place;
    let result = match request.method.as_str() {
        "sftp.list" => serde_json::to_value(sftp::list(pool, &dial, place)?)?,
        "sftp.stat" => json!({ "entry": sftp::stat(pool, &dial, place)? }),
        "sftp.mkdir" => sftp::mkdir(pool, &dial, place).map(|()| json!({}))?,
        "sftp.remove" => sftp::remove(pool, &dial, place).map(|()| json!({}))?,
        "sftp.rename" => {
            let to = ask.to.as_deref().ok_or_else(|| bad_param("to"))?;
            sftp::rename(pool, &dial, place, to, ask.replace).map(|()| json!({}))?
        }
        "sftp.chmod" => {
            let mode = ask.mode.ok_or_else(|| bad_param("mode"))?;
            sftp::chmod(pool, &dial, place, mode).map(|()| json!({}))?
        }
        "sftp.open" => {
            let (handle, entry) = sftp::open(pool, &dial, place, ask.write)?;
            json!({ "handle": handle, "entry": entry })
        }
        other => return Err(unknown(other)),
    };
    done(result)
}
