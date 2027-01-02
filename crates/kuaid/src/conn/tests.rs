//! 连接的测试，和别的测试文件共用的客户端（[`Client`]、[`connect`]）。

use super::*;
use crate::term::tests::fake_registry;
use fr_core::events::StateFeed;
use fr_core::protocol::{TermExit, TermOpened};
use fr_core::store::Store;

/// 测试里的一个客户端：往 `to` 写请求，从 `from` 读响应。
pub(super) struct Client {
    pub(super) to: Box<dyn Write + Send>,
    pub(super) from: BufReader<Box<dyn Read + Send>>,
    pub(super) next: u64,
}

pub(super) fn connect(shared: &Arc<Shared>) -> Client {
    let (request_reader, request_writer) = std::io::pipe().unwrap();
    let (response_reader, response_writer) = std::io::pipe().unwrap();
    let shared = shared.clone();
    std::thread::spawn(move || serve(&shared, request_reader, response_writer, || {}));
    Client {
        to: Box::new(request_writer),
        from: BufReader::new(Box::new(response_reader)),
        next: 1,
    }
}

impl Client {
    pub(super) fn send(&mut self, method: &str, params: Value, payload: &[u8]) -> u64 {
        let id = self.next;
        self.next += 1;
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        protocol::write_message(&mut self.to, &request, payload).unwrap();
        id
    }

    pub(super) fn next(&mut self) -> (Response, Vec<u8>) {
        protocol::read_message::<_, Response>(&mut self.from)
            .unwrap()
            .expect("连接关了")
    }

    /// 下一条消息；连接到头了是 None。
    pub(super) fn next_or_end(&mut self) -> Option<(Response, Vec<u8>)> {
        protocol::read_message::<_, Response>(&mut self.from).unwrap()
    }

    /// 下一条消息照原样读（不是 v1 格式的）。
    fn next_raw(&mut self) -> Value {
        use std::io::BufRead as _;
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    pub(super) fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params, &[]);
        let (response, _) = self.next();
        assert_eq!(response.id, id);
        assert_eq!(response.error, None);
        response.result.unwrap()
    }
}

/// 等到 `check` 成立。成立了马上往下走；电脑忙的时候可能要十几秒，时限给得宽。
pub(super) fn wait_until(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !check() {
        assert!(Instant::now() < deadline, "等不到：{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn 两个客户端同时被问_一个没答不挡另一个() {
    let dir = files::tests::TempDir::new();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let newest = || *shared.conns.locked().keys().max().unwrap();
    let mut alice = connect(&shared);
    alice.call("hello", json!({ "api": protocol::API }));
    let a = newest();
    let mut bob = connect(&shared);
    bob.call("hello", json!({ "api": protocol::API }));
    let b = newest();
    // 两个客户端的 git 各要密码（客户端自己的标记是 `c<连接号>`）
    let prompt = |conn: u64| {
        let shared = shared.clone();
        std::thread::spawn(move || shared.prompted(&format!("c{conn}"), "Password: "))
    };
    let for_alice = prompt(a);
    let asked_alice = alice.next().0.ask.expect("要问 alice");
    // alice 还没答，bob 照样被问到
    let for_bob = prompt(b);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send((bob.next().0.ask, bob));
    });
    let (asked_bob, mut bob) = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("alice 没答，bob 就问不到");
    let asked_bob = asked_bob.expect("要问 bob");
    bob.send(
        "answer",
        json!({ "id": asked_bob.id, "answer": "pw-b" }),
        &[],
    );
    assert_eq!(for_bob.join().unwrap(), Ok("pw-b".to_string()));
    alice.send(
        "answer",
        json!({ "id": asked_alice.id, "answer": "pw-a" }),
        &[],
    );
    assert_eq!(for_alice.join().unwrap(), Ok("pw-a".to_string()));
}

/// 仓库目录删掉了：监听以出错结束，客户端过一会儿重新装。原来一直挂在原来那个目录上，之后在
/// 原处恢复的仓库再怎么改也不通知，客户端也不知道。
#[test]
fn 仓库目录没了_监听以出错结束() {
    let dir = files::tests::TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    fr_core::git::run(&repo, &["init", "-q"]).unwrap();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let id = client.send("repo.watch", json!({ "repo": repo.to_string_lossy() }), &[]);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || while tx.send(client.next().0).is_ok() {});
    // 监听什么时候装好不知道：隔一会儿改一次，直到报来
    let mut written = 0;
    let changed = loop {
        written += 1;
        assert!(written < 60, "改了文件一直没报");
        std::fs::write(repo.join("src/a.txt"), written.to_string()).unwrap();
        if let Ok(changed) = rx.recv_timeout(Duration::from_millis(500)) {
            break changed;
        }
    };
    assert_eq!((changed.id, changed.chunk), (id, true));

    // Windows 上刚退出的 git、杀毒可能还开着里面的文件，多试几次
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Err(err) = std::fs::remove_dir_all(&repo) {
        assert!(Instant::now() < deadline, "删不掉仓库目录：{err}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let ended = loop {
        let response = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("仓库目录删掉以后监听没有结束");
        if !response.chunk {
            break response;
        }
    };
    assert_eq!(ended.id, id);
    let error = ended.error.map(|err| err.message).unwrap_or_default();
    assert!(error.contains("repo"), "{error}");
}

#[test]
fn 主机信息一份份来_取消就停() {
    let (registry, _) = fake_registry();
    let shared = Shared::new(registry, None, String::new());
    let mut client = connect(&shared);
    let id = client.send("system.watch", json!({ "brief": true }), &[]);
    let (round, _) = client.next();
    assert_eq!((round.id, round.chunk), (id, true));
    let info: protocol::SystemInfo = serde_json::from_value(round.result.unwrap()).unwrap();
    assert!(info.mem.total > 0 && !info.disks.is_empty());
    assert!(info.cpu.percent.is_some(), "头一份就有占用率");
    assert!(info.os.is_empty() && info.top.is_empty());
    client.send("cancel", json!({ "id": id }), &[]);
    let end = loop {
        let (response, _) = client.next();
        if response.id == id && !response.chunk {
            break response;
        }
    };
    assert_eq!(end.result.unwrap()["supported"], true);
}

#[test]
fn 请求取消了_做完了_名下没答的提问不再等() {
    let (registry, _) = fake_registry();
    let shared = Shared::new(registry, None, String::new());
    let mut client = connect(&shared);
    client.call("hello", json!({ "api": protocol::API }));
    let conn = shared.conns.locked().values().next().unwrap().clone();
    let form = || protocol::AskForm {
        title: "验证码".into(),
        ..Default::default()
    };
    let begun = std::time::Instant::now();
    // 取消了
    let called = Called::new(&conn, 700, &Value::Null);
    let asking = std::thread::spawn(called.wrap(move || {
        let caller = caller::current().unwrap();
        (caller.person.ask(form()), caller.stopped())
    }));
    let (asked, _) = client.next();
    assert_eq!(asked.ask.unwrap().request, 700);
    client.send("cancel", json!({ "id": 700 }), &[]);
    assert_eq!(asking.join().unwrap(), (None, true));
    // 插件没等人答就做完了
    let called = Called::new(&conn, 701, &Value::Null);
    let asking = called.wrap(|| {
        let caller = caller::current().unwrap();
        let asking = std::thread::spawn(move || caller.person.ask(form()));
        assert_eq!(client.next().0.ask.unwrap().request, 701);
        asking
    })();
    assert_eq!(asking.join().unwrap(), None);
    assert!(begun.elapsed() < std::time::Duration::from_secs(60));
}

#[test]
fn 握手和未知方法() {
    let dir = files::tests::TempDir::new();
    let file = dir.0.join("kuai").join("workspaces.json");
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(file.clone()),
    );
    let mut client = connect(&shared);
    // 1.x 的 Kuai：错误写成一句话（它读不了对象），叫它更新
    client.send("hello", json!({ "protocol": 28 }), &[]);
    let old = client.next_raw();
    let said = old["error"].as_str().unwrap_or_default();
    assert!(said.contains("2.0"), "{old}");
    // 1.x 的转接程序：`info` 带它要的 `protocol`，`bridge` 不回
    client.send("info", json!({}), &[]);
    let info = client.next_raw();
    assert_eq!(info["result"]["build"], "1.0.0-abc");
    assert_eq!(info["result"]["protocol"], 0);
    client.send("bridge", json!({ "auth_sock": null }), &[]);
    // 没说主版本的：回 unsupported
    client.send("hello", json!({}), &[]);
    let error = client.next().0.error.expect("没说主版本的握手应当失败");
    assert_eq!(error.code, ErrorCode::Unsupported);
    let hello: Hello =
        serde_json::from_value(client.call("hello", json!({ "api": 1, "lang": "en" }))).unwrap();
    assert_eq!(hello.api, protocol::API);
    let mut capabilities = vec![
        protocol::CAP_PROXY,
        protocol::CAP_HOSTS,
        protocol::CAP_SKILL,
        protocol::CAP_GIT,
        protocol::CAP_GIT_WRITE,
    ];
    if cfg!(windows) {
        capabilities.push(protocol::CAP_LOGON);
    }
    capabilities.extend([
        protocol::CAP_AWAKE,
        protocol::CAP_TASK_CHECK,
        protocol::CAP_SLEEP,
        protocol::CAP_QUOTA_SET,
        protocol::CAP_GO_ON,
        protocol::CAP_PROJECTS,
        protocol::CAP_PLUGIN_AUTO,
        protocol::CAP_MAIL,
        protocol::CAP_CLOSE,
        protocol::CAP_TRAY,
        protocol::CAP_HANDOFF,
        protocol::CAP_WORKTREE,
        protocol::CAP_PROGRAMS,
        protocol::CAP_HOOKS,
        protocol::CAP_TERM_SLEEP,
        protocol::CAP_TERM_WAKE,
        protocol::CAP_SLEEP_NOW,
        protocol::CAP_TERM_ARGV,
        protocol::CAP_FS_MODE,
        protocol::CAP_REPO_VARS,
        protocol::CAP_PAIR,
        protocol::CAP_SSH_PAIR,
        protocol::CAP_GLANCE,
        protocol::CAP_SYNC,
        protocol::CAP_WEB,
        protocol::CAP_PRESET_PROGRAM,
        protocol::CAP_SESSION_MENTIONS,
        protocol::CAP_PLUGINS,
        protocol::CAP_PLUGIN_SHOTS,
        protocol::CAP_NOTIFY,
        protocol::CAP_SYSTEM,
        protocol::CAP_USES,
        protocol::CAP_SHELLS,
        protocol::CAP_STEPS,
        protocol::CAP_RUNNERS,
        protocol::CAP_FORGES,
        protocol::CAP_SEARCH,
        protocol::CAP_LOOK,
        protocol::CAP_SHARED,
        protocol::CAP_HOST_SYSTEM,
        protocol::CAP_SIDE,
        protocol::CAP_FS_ROTATE,
        protocol::CAP_TASK_ZONE,
        protocol::CAP_MCP,
        protocol::CAP_MCP_LOGIN,
        protocol::CAP_DESKTOP,
        protocol::CAP_SKILL_LIB,
        protocol::CAP_MEMORY,
        protocol::CAP_SOURCES,
    ]);
    assert_eq!(hello.capabilities, capabilities);
    assert_eq!(
        hello.clock.unwrap().offset,
        crate::clock::now().clock.offset
    );
    assert_eq!(hello.build, "1.0.0-abc");
    assert!(!hello.daemon);
    // 这台电脑的标识：和状态文件放在一起的那个，再握手一次还是它
    assert_eq!(hello.machine, fr_core::store::machine_id(&file).unwrap());
    let again: Hello =
        serde_json::from_value(connect(&shared).call("hello", json!({ "api": 1 }))).unwrap();
    assert_eq!(again.machine, hello.machine);
    let id = client.send("没有这个方法", json!({}), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    // 握手时说了英文：错误照英文写
    let error = response.error.unwrap();
    assert_eq!(error.code, ErrorCode::UnknownMethod);
    assert!(
        error.message.starts_with("Unknown method"),
        "{}",
        error.message
    );
    // 中途换成中文：之后的错误照中文写
    client.call("lang.set", json!({ "lang": "zh-CN" }));
    client.send("没有这个方法", json!({}), &[]);
    let error = client.next().0.error.unwrap();
    assert!(error.message.starts_with("未知方法"), "{}", error.message);
    // 不是常驻进程：升级、退出都不行，但连接照常
    client.send("daemon.upgrade", json!({ "exe": "/x" }), &[]);
    assert!(client.next().0.error.is_some());
    client.call("ping", json!({}));
}

#[test]
fn 画面_送字_按键() {
    let (terms, fakes) = fake_registry();
    let shared = Shared::new(terms, None, String::new());
    // 开终端的客户端接着终端、收输出；另一个只管调方法
    let mut opener = connect(&shared);
    let mut client = connect(&shared);
    let open = json!({ "key": "/repo", "cwd": "/repo", "cols": 20, "rows": 4 });
    opener.send("term.open", open, &[]);
    let opened: TermOpened = serde_json::from_value(opener.next().0.result.unwrap()).unwrap();
    let fake = fakes.locked()[0].clone();
    wait_until("开始读输出", || fake.session.locked().is_some());
    let session = fake.session.locked().clone().unwrap();
    let term = opened.term.as_str();

    // 两行滚出了屏幕；屏幕上一行太长折成两行；开了括号粘贴和方向键的应用模式
    session.output(b"one\r\ntwo\r\nthree\r\n\x1b[31mred\x1b[m 01234567890123456789\r\n$ ");
    session.output(b"\x1b[?2004h\x1b[?1h");
    let capture = |client: &mut Client, more: Value| {
        let mut params = json!({ "term": term });
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        client.call("term.capture", params)["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        capture(&mut client, json!({})),
        "three\nred 0123456789012345\n6789\n$"
    );
    assert_eq!(
        capture(&mut client, json!({ "join_wrapped": true })),
        "three\nred 01234567890123456789\n$"
    );
    assert_eq!(
        capture(&mut client, json!({ "area": "history" })),
        "one\ntwo"
    );
    let all = capture(&mut client, json!({ "area": "all", "tail": 2 }));
    assert_eq!(all, "6789\n$");
    let colored = capture(&mut client, json!({ "ansi": true }));
    assert!(
        colored.contains("\x1b[") && colored.contains("red"),
        "{colored:?}"
    );

    // 送字：包上括号粘贴，等一会儿再按回车
    let send = json!({ "term": term, "text": "a\nb", "enter": true });
    client.call("term.send", send);
    assert_eq!(
        std::mem::take(&mut *fake.written.locked()),
        b"\x1b[200~a\rb\x1b[201~\r"
    );
    // 按键：方向键照应用模式发
    let keys = json!({ "term": term, "keys": ["Up", "Ctrl+C", "Enter"] });
    client.call("term.keys", keys);
    assert_eq!(std::mem::take(&mut *fake.written.locked()), b"\x1bOA\x03\r");
    // 有不认识的键名：一个也不按
    let bad = json!({ "term": term, "keys": ["Enter", "Hyper+X"] });
    client.send("term.keys", bad, &[]);
    let error = client.next().0.error.unwrap();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert!(fake.written.locked().is_empty());
    // 没有这个终端
    client.send("term.capture", json!({ "term": "t999" }), &[]);
    assert_eq!(client.next().0.error.unwrap().code, ErrorCode::NotFound);
}

#[test]
fn 发进终端的文件_列出_删除() {
    let dir = files::tests::TempDir::new();
    let drop = dir.0.join("drop");
    std::fs::create_dir_all(&drop).unwrap();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        drop.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    std::fs::write(drop.join("shot.png"), b"png").unwrap();
    std::fs::write(drop.join(".kuai-1-1.part"), b"half").unwrap();
    std::fs::write(dir.0.join("outside.txt"), b"x").unwrap();
    let listed = client.call("drop.list", json!({}));
    let items: Vec<fr_core::protocol::DropFile> =
        serde_json::from_value(listed["items"].clone()).unwrap();
    assert_eq!(items.len(), 1, "没传完的不列");
    assert_eq!((items[0].name.as_str(), items[0].size), ("shot.png", 3));
    client.call("drop.delete", json!({ "name": "shot.png" }));
    assert!(!drop.join("shot.png").exists());
    // 删不了的：没有的、没传完的、目录外面的
    for name in ["shot.png", ".kuai-1-1.part", "../outside.txt"] {
        client.send("drop.delete", json!({ "name": name }), &[]);
        assert_eq!(
            client.next().0.error.unwrap().code,
            ErrorCode::NotFound,
            "{name}"
        );
    }
    assert!(drop.join(".kuai-1-1.part").exists() && dir.0.join("outside.txt").exists());
    // 归档、路径：单元测试不归档，路径里有这几样
    assert_eq!(client.call("archive.list", json!({}))["items"], json!([]));
    let paths = client.call("daemon.paths", json!({}));
    let names: Vec<&str> = (paths["items"].as_array().unwrap().iter())
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    for name in ["program", "root", "state", "tasks", "drop"] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
}

#[test]
fn 导入_electerm_书签_先读再存_密码存在这台主机上() {
    let dir = files::tests::TempDir::new();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.join("drop"),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let text = r#"{
      "bookmarkGroups": [{"id": "g1", "title": "生产", "bookmarkIds": ["b1", "b2"]}],
      "bookmarks": [
        {"id": "b1", "title": "web", "host": "198.51.100.1", "password": "pw"},
        {"id": "b2", "title": "串口", "type": "serial"}
      ]
    }"#;
    let file = json!([{ "path": "bookmarks.json", "data": fr_core::b64::encode(text.as_bytes()) }]);
    let read = |secrets: bool| json!({ "source": "electerm", "files": file, "secrets": secrets });
    // 不要密码时只标出有密码
    let seen = client.call("ssh.import.read", read(false));
    assert_eq!(seen["skipped"].as_u64(), Some(1));
    assert_eq!(seen["items"][0]["name"], "web");
    assert_eq!(seen["items"][0]["has_password"], true);
    assert!(seen["items"][0].get("password").is_none());
    assert!(shared.workspaces.get().hosts.is_empty(), "只是读，不存");

    let batch = client.call("ssh.import.read", read(true));
    assert_eq!(batch["items"][0]["password"], "pw");
    let done = client.call("ssh.import.apply", batch.clone());
    assert_eq!(
        (done["added"].as_u64(), done["groups"].as_u64()),
        (Some(1), Some(1))
    );
    let store = shared.workspaces.get();
    let host = &store.hosts[0];
    assert_eq!(
        (host.name.as_str(), host.destination.as_str()),
        ("web", "198.51.100.1")
    );
    assert_eq!(store.groups[0].name, "生产");
    assert_eq!(host.group.as_deref(), Some(store.groups[0].id.as_str()));
    let saved = crate::sshx::secrets::load(&shared.ssh_secrets(), &store);
    assert_eq!(saved.get(&host.id).map(String::as_str), Some("pw"));
    // 再读一遍：已存在、默认不勾；照样交过去是更新那一台
    let again = client.call("ssh.import.read", read(true));
    assert_eq!(again["items"][0]["existing"], host.id.as_str());
    assert_eq!(again["items"][0]["on"], false);
    let done = client.call("ssh.import.apply", again);
    assert_eq!(
        (done["added"].as_u64(), done["updated"].as_u64()),
        (Some(0), Some(1))
    );
    assert_eq!(shared.workspaces.get().hosts.len(), 1);
    // 不是书签文件；文件来源没给文件
    let bad = json!([{ "path": "x.json", "data": fr_core::b64::encode(b"{}") }]);
    client.send(
        "ssh.import.read",
        json!({ "source": "electerm", "files": bad }),
        &[],
    );
    assert!(client.next().0.error.is_some());
    client.send("ssh.import.read", json!({ "source": "csv" }), &[]);
    assert!(client.next().0.error.is_some());
    // 导出 CSV
    let out = client.call(
        "ssh.export",
        json!({ "format": "csv", "hosts": [host.id], "groups": true }),
    );
    let data = fr_core::b64::decode(out["data"].as_str().unwrap()).unwrap();
    assert!(
        String::from_utf8(data)
            .unwrap()
            .contains("web,198.51.100.1,22,,生产")
    );
}

#[test]
fn 主机的密码_存_问_清除_登录方式改了_主机删了就不留() {
    let dir = files::tests::TempDir::new();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.join("drop"),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let server = |id: &str, destination: &str, password_auth: bool| json!({ "id": id, "name": id, "destination": destination, "password_auth": password_auth });
    let add = |server: Value| json!({ "op": "add_server", "server": server });
    let set = |server: Value| json!({ "ops": [{ "op": "set_server", "server": server }] });
    let listed = json!({ "ops": [
        add(server("s1", "u@one", true)),
        add(server("s2", "u@two", false)),
    ]});
    client.call("state.apply", listed);
    let status = |client: &mut Client, host: &str| {
        client.call("host.secret.status", json!({ "host": host }))["status"].clone()
    };
    let refused = |client: &mut Client, method: &str, params: Value| {
        client.send(method, params, &[]);
        client.next().0.error.expect("应该不行").code
    };
    let kept = |id: &str| {
        let store = shared.workspaces.get();
        shared.hosts.secret(store.server(id).unwrap())
    };
    assert_eq!(status(&mut client, "s1"), "absent");

    // 存：回它现在的情况；取只给拨号用
    let ask = json!({ "host": "s1", "secret": "pw", "kind": "password" });
    assert_eq!(client.call("host.secret.set", ask)["status"], "usable");
    assert_eq!(kept("s1").as_deref(), Some("pw"));
    // 填的时候当它用密码登录，其实已经改成用密钥了：不存
    let wrong = json!({ "host": "s2", "secret": "pw", "kind": "password" });
    assert_eq!(
        refused(&mut client, "host.secret.set", wrong),
        ErrorCode::Conflict
    );
    assert_eq!(status(&mut client, "s2"), "absent");
    // 没说是哪一种：照主机现在的登录方式存
    let ask = json!({ "host": "s2", "secret": "口令" });
    assert_eq!(client.call("host.secret.set", ask)["status"], "usable");
    assert_eq!(kept("s2").as_deref(), Some("口令"));
    // 点「显示」读得出来；引用的不给，里面是取自哪里
    let show = |client: &mut Client, host: &str| {
        client.call("host.secret.show", json!({ "host": host }))["secret"].clone()
    };
    assert_eq!(show(&mut client, "s1"), "pw");
    assert_eq!(show(&mut client, "s2"), "口令");
    // 空的、名单里没有的主机
    let empty = json!({ "host": "s1", "secret": "" });
    assert_eq!(
        refused(&mut client, "host.secret.set", empty),
        ErrorCode::BadRequest
    );
    for method in [
        "host.secret.set",
        "host.secret.delete",
        "host.secret.status",
        "host.secret.show",
    ] {
        let nowhere = json!({ "host": "nope", "secret": "x" });
        assert_eq!(
            refused(&mut client, method, nowhere),
            ErrorCode::NotFound,
            "{method}"
        );
    }

    // 改名字：不动它。改了地址：旧密码不留
    let mut renamed = server("s1", "u@one", true);
    renamed["name"] = json!("改了名");
    client.call("state.apply", set(renamed));
    assert_eq!(status(&mut client, "s1"), "usable");
    client.call("state.apply", set(server("s1", "u@elsewhere", true)));
    assert_eq!(status(&mut client, "s1"), "absent");
    assert_eq!(
        refused(&mut client, "host.secret.show", json!({ "host": "s1" })),
        ErrorCode::NotFound
    );
    assert_eq!(kept("s1"), None);
    // 私钥口令：改地址照用，换了私钥文件不留
    client.call("state.apply", set(server("s2", "u@elsewhere", false)));
    assert_eq!(kept("s2").as_deref(), Some("口令"));
    let mut rekeyed = server("s2", "u@elsewhere", false);
    rekeyed["identity_file"] = json!("~/.ssh/other");
    client.call("state.apply", set(rekeyed));
    assert_eq!(status(&mut client, "s2"), "absent");

    // 清除
    let ask = json!({ "host": "s1", "secret": "pw2" });
    client.call("host.secret.set", ask);
    let cleared = client.call("host.secret.delete", json!({ "host": "s1" }));
    assert_eq!(cleared["status"], "absent");
    // 主机删了：存着的不留，文件也不留
    client.call("host.secret.set", json!({ "host": "s1", "secret": "pw3" }));
    let file = dir.0.join("host-secrets.json");
    assert!(file.exists());
    let remove = json!({ "ops": [{ "op": "remove_server", "id": "s1" }] });
    client.call("state.apply", remove);
    assert!(!file.exists());
}

#[test]
fn 两个客户端_一个断开_终端留着给另一个() {
    let (terms, fakes) = fake_registry();
    let shared = Shared::new(terms, None, String::new());
    let mut first = connect(&shared);
    let open = json!({ "key": "/repo", "cwd": "/repo", "cols": 20, "rows": 4 });
    let stream = first.send("term.open", open.clone(), &[]);
    let (response, _) = first.next();
    assert_eq!(response.id, stream);
    let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    assert!(opened.created);
    let fake = fakes.locked()[0].clone();
    // 「开好了」的回复比开始读输出早一步发出来（先接上再读，第一个字也不漏）
    wait_until("开始读输出", || fake.session.locked().is_some());
    let session = fake.session.locked().clone().unwrap();

    // 敲的字到了伪终端；输出回到客户端
    first.send("term.input", json!({ "term": opened.term }), b"echo hi\r");
    wait_until("输入写进伪终端", || {
        *fake.written.locked() == b"echo hi\r"
    });
    session.output(b"hi\r\n");
    let (response, payload) = first.next();
    assert_eq!((response.id, response.chunk), (stream, true));
    assert_eq!(payload, b"hi\r\n");
    first.send(
        "term.resize",
        json!({ "term": opened.term, "cols": 33, "rows": 9 }),
        &[],
    );
    wait_until("改大小", || fake.size.locked().is_some());
    let listed = first.call("session.list", json!({}));
    assert_eq!(listed["items"][0]["attached"], 1);
    assert_eq!(listed["items"][0]["cols"], 33);

    // 第一个客户端断开：会话还在，没人接着
    drop(first);
    wait_until("客户端断开", || shared.clients() == 0);
    assert_eq!(shared.terms.count(), 1);
    assert!(!*fake.killed.locked());
    assert_eq!(shared.idle_for(), Duration::ZERO, "还有终端会话，不算闲着");

    // 第二个客户端用同一个名字开：接上原来的
    let mut second = connect(&shared);
    let stream = second.send("term.open", open, &[]);
    let (response, _) = second.next();
    let again: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    assert_eq!((again.term.clone(), again.created), (opened.term, false));
    // 还原屏幕的那一段
    let (response, payload) = second.next();
    assert!(response.chunk && !payload.is_empty());
    // 取消这个流：只是断开
    second.send("cancel", json!({ "id": stream }), &[]);
    wait_until("断开终端", || shared.terms.list()[0].attached == 0);
    // 再按编号接上，然后结束它
    let stream = second.send(
        "term.attach",
        json!({ "term": again.term, "cols": 20, "rows": 4 }),
        &[],
    );
    assert!(second.next().0.result.is_some());
    second.next();
    let closed = second.call("session.close", json!({ "id": again.term }));
    assert_eq!(closed["closed"], true);
    assert!(*fake.killed.locked());
    session.finish(Some(0));
    let (response, _) = second.next();
    assert_eq!(response.id, stream);
    let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
    assert_eq!(exit.exit, Some(0));
    assert_eq!(shared.terms.count(), 0);
}

/// 一条链路上各个 `scope` 收到的消息：读到别的 `scope` 的先存着。
struct Link {
    client: Client,
    seen: Vec<(Scope, Response, Vec<u8>)>,
}

impl Link {
    /// 往 `scope` 发一个请求，编号自己给（各个虚拟连接各编各的）。
    fn send(&mut self, scope: Scope, id: u64, method: &str, params: Value, payload: &[u8]) {
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        protocol::write_scoped(&mut self.client.to, scope, &request, payload).unwrap();
    }

    fn next(&mut self, scope: Scope) -> (Response, Vec<u8>) {
        if let Some(at) = self.seen.iter().position(|(seen, ..)| *seen == scope) {
            let (_, response, payload) = self.seen.remove(at);
            return (response, payload);
        }
        loop {
            let (got, response, payload) =
                protocol::read_scoped::<_, Response>(&mut self.client.from)
                    .unwrap()
                    .expect("连接关了");
            if got == scope {
                return (response, payload);
            }
            self.seen.push((got, response, payload));
        }
    }

    fn call(&mut self, scope: Scope, id: u64, method: &str, params: Value) -> Value {
        self.send(scope, id, method, params, &[]);
        let (response, _) = self.next(scope);
        assert_eq!(response.id, id);
        assert_eq!(response.error, None);
        response.result.unwrap()
    }

    fn fails(&mut self, scope: Scope, id: u64, method: &str, params: Value) -> ApiError {
        self.send(scope, id, method, params, &[]);
        let (response, _) = self.next(scope);
        assert_eq!(response.id, id);
        response.error.expect("应当失败")
    }
}

#[test]
fn 一条链路上两个虚拟连接_各管各的_关一个不影响另一个() {
    const ROOT: Scope = protocol::ROOT;
    let dir = files::tests::TempDir::new();
    let (terms, fakes) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("kuai").join("workspaces.json")),
    );
    let mut link = Link {
        client: connect(&shared),
        seen: Vec::new(),
    };
    link.call(ROOT, 1, "hello", json!({ "api": 1 }));
    // 开不了的：0 号、没说主版本
    link.fails(ROOT, 2, "scope.open", json!({ "scope": 0, "api": 1 }));
    let error = link.fails(ROOT, 2, "scope.open", json!({ "scope": 3 }));
    assert_eq!(error.code, ErrorCode::Unsupported);
    assert_eq!(shared.clients(), 1, "还没开虚拟连接：链路自己算一个客户端");
    let open = json!({ "scope": 1, "api": 1, "lang": "en" });
    let hello: Hello = serde_json::from_value(link.call(ROOT, 3, "scope.open", open)).unwrap();
    assert_eq!(hello.api, protocol::API);
    let open = json!({ "scope": 2, "api": 1, "lang": "zh-CN" });
    link.call(ROOT, 4, "scope.open", open.clone());
    // 重了的号
    link.fails(ROOT, 5, "scope.open", open);
    assert_eq!(shared.clients(), 2, "链路自己不算客户端");

    // 两个都用 7 号开终端：各回各的
    let term = |key: &str| json!({ "key": key, "cwd": "/repo", "cols": 20, "rows": 4 });
    let a: TermOpened = serde_json::from_value(link.call(1, 7, "term.open", term("/a"))).unwrap();
    let b: TermOpened = serde_json::from_value(link.call(2, 7, "term.open", term("/b"))).unwrap();
    assert!(a.created && b.created);
    assert_ne!(a.term, b.term);
    let (fake_a, fake_b) = {
        let fakes = fakes.locked();
        (fakes[0].clone(), fakes[1].clone())
    };
    wait_until("两个终端都开始读输出", || {
        fake_a.session.locked().is_some() && fake_b.session.locked().is_some()
    });
    let session_a = fake_a.session.locked().clone().unwrap();
    let session_b = fake_b.session.locked().clone().unwrap();
    session_a.output(b"from-a");
    session_b.output(b"from-b");
    let (response, payload) = link.next(2);
    assert_eq!((response.id, response.chunk), (7, true));
    assert_eq!(payload, b"from-b");
    let (response, payload) = link.next(1);
    assert_eq!((response.id, response.chunk), (7, true));
    assert_eq!(payload, b"from-a");
    link.send(2, 0, "term.input", json!({ "term": b.term }), b"ls\r");
    wait_until("输入写进 b", || *fake_b.written.locked() == b"ls\r");
    assert!(fake_a.written.locked().is_empty());

    // 各订阅各的；链路自己的连接改了，两个都收到
    link.send(
        1,
        8,
        "events.subscribe",
        json!({ "topics": ["state"] }),
        &[],
    );
    link.send(
        2,
        9,
        "events.subscribe",
        json!({ "topics": ["state"] }),
        &[],
    );
    assert_eq!(link.next(1).0.id, 8);
    assert_eq!(link.next(2).0.id, 9);
    let add = json!({ "ops": [{ "op": "add_workspace", "id": "w1", "name": "交付" }] });
    // 头一版是启动时定下的主机编号
    assert_eq!(link.call(ROOT, 6, "state.apply", add)["version"], 2);
    let (pushed, _) = link.next(1);
    assert_eq!((pushed.id, pushed.chunk), (8, true));
    let (pushed, _) = link.next(2);
    assert_eq!((pushed.id, pushed.chunk), (9, true));

    // 各说各的语言
    let error = link.fails(1, 10, "没有这个方法", json!({}));
    assert!(error.message.starts_with("Unknown method"), "{error}");
    let error = link.fails(2, 10, "没有这个方法", json!({}));
    assert!(!error.message.starts_with("Unknown method"), "{error}");

    // 关掉 1 号：它的订阅没了、从终端上断开，终端留着；2 号照常
    link.call(ROOT, 11, "scope.close", json!({ "scope": 1 }));
    assert_eq!(shared.clients(), 1);
    assert_eq!(shared.terms.count(), 2);
    let attached = |term: &str| {
        let list = shared.terms.list();
        list.iter().find(|info| info.term == term).unwrap().attached
    };
    assert_eq!((attached(&a.term), attached(&b.term)), (0, 1));
    let rename = json!({ "ops": [{ "op": "rename_workspace", "id": "w1", "name": "WMS" }] });
    assert_eq!(link.call(ROOT, 12, "state.apply", rename)["version"], 3);
    assert_eq!(link.next(2).0.id, 9);
    session_a.output(b"nobody");
    session_b.output(b"still-b");
    assert_eq!(link.next(2).1, b"still-b");
    // 关了的号上再发：要回话的回「已关闭」，输入丢掉
    link.send(1, 0, "term.input", json!({ "term": a.term }), b"x");
    let error = link.fails(1, 13, "ping", json!({}));
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(fake_a.written.locked().is_empty());
    assert!(link.seen.is_empty(), "{:?}", link.seen);
    // 再关一次：照常回
    link.call(ROOT, 14, "scope.close", json!({ "scope": 1 }));
    // 关了的号可以再开（发起的一端自己保证不重用还开着的）
    link.call(ROOT, 15, "scope.open", json!({ "scope": 1, "api": 1 }));
    assert_eq!(shared.clients(), 2);

    // 链路断了：上面的虚拟连接一起断开，终端还在
    drop(link);
    wait_until("链路断开", || shared.conns.locked().is_empty());
    assert_eq!(shared.terms.count(), 2);
    assert_eq!(attached(&b.term), 0);
}

#[test]
fn 传文件_分块传上来_断开时没传完的删掉() {
    let dir = files::tests::TempDir::new();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    // 第一块给名字，拿到编号
    let id = client.send(
        "fs.upload",
        json!({ "name": "说明 1.txt" }),
        "你好，".as_bytes(),
    );
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    let first = response.result.unwrap();
    assert_eq!(first["received"], 9);
    assert!(first.get("path").is_none());
    let upload = first["upload"].as_str().unwrap().to_string();
    let done = json!({ "upload": upload, "done": true });
    let id = client.send("fs.upload", done, "世界".as_bytes());
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    let last = response.result.unwrap();
    assert_eq!(last["received"], 15);
    let path = PathBuf::from(last["path"].as_str().unwrap());
    assert_eq!(path, dir.0.join("说明_1.txt"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "你好，世界");
    // 编号不对：回错误，连接照常
    client.send("fs.upload", json!({ "upload": "u99" }), b"x");
    assert!(client.next().0.error.is_some());
    // 传到一半客户端断开：没传完的不留
    client.send("fs.upload", json!({ "name": "half.bin" }), b"123");
    assert!(client.next().0.result.is_some());
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2);
    drop(client);
    wait_until("没传完的删掉", || {
        std::fs::read_dir(&dir.0).unwrap().count() == 1
    });
    assert!(path.exists());
}

#[test]
fn 仓库里的文件_列_读_写_改名_删除_往里传() {
    let repo = files::tests::TempDir::new();
    std::fs::create_dir_all(repo.0.join(".git")).unwrap();
    let root = repo.0.to_str().unwrap().to_string();
    let (terms, _) = fake_registry();
    let shared = Shared::new(terms, None, String::new());
    let mut client = connect(&shared);
    let at = |path: &str| json!({ "repo": root, "path": path });

    // 新建，再按打开时的样子保存；拿旧的样子保存就是冲突
    let create = json!({ "repo": root, "path": "src/a.txt", "create": true });
    let id = client.send("fs.write", create, b"one");
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    let opened = response.result.unwrap()["stat"].clone();
    assert_eq!(opened["size"], 3);
    let save = json!({ "repo": root, "path": "src/a.txt", "expect": opened });
    client.send("fs.write", save.clone(), b"two!");
    assert!(client.next().0.result.unwrap().get("conflict").is_none());
    client.send("fs.write", save, b"three");
    assert_eq!(client.next().0.result.unwrap()["conflict"], true);

    // 仓库目录里面的仓库：给相对路径，node_modules 里的不报
    assert_eq!(client.call("repo.subrepos", at(""))["repos"], json!([]));
    std::fs::create_dir_all(repo.0.join("packages/plugin-a/.git")).unwrap();
    std::fs::create_dir_all(repo.0.join("node_modules/dep/.git")).unwrap();
    let found = client.call("repo.subrepos", at(""));
    assert_eq!(found["repos"], json!(["packages/plugin-a"]));
    assert!(found.get("truncated").is_none());
    std::fs::remove_dir_all(repo.0.join("packages")).unwrap();
    std::fs::remove_dir_all(repo.0.join("node_modules")).unwrap();

    // 列目录没有 .git；读带着文件现在的情况，可以只读一段
    let listed = client.call("fs.list", at(""));
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["name"], "src");
    assert_eq!(listed["items"][0]["dir"], true);
    let id = client.send(
        "fs.read",
        json!({ "repo": root, "path": "src/a.txt", "offset": 1, "len": 2 }),
        &[],
    );
    let (response, payload) = client.next();
    assert_eq!(response.id, id);
    assert_eq!(response.result.unwrap()["size"], 4);
    assert_eq!(payload, b"wo");
    // 出仓库的路径、不存在的文件：回错误
    client.send("fs.read", at("../x"), &[]);
    assert!(client.next().0.error.is_some());
    assert_eq!(client.call("fs.stat", at("nope"))["exists"], false);

    // 往仓库里传：传完才出现正式的名字；已经有了、又没说要换，就不传
    let first = json!({ "repo": root, "path": "up/大 文件.bin" });
    client.send("fs.upload", first.clone(), b"12");
    let upload = client.next().0.result.unwrap()["upload"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(!repo.0.join("up/大 文件.bin").exists());
    client.send(
        "fs.upload",
        json!({ "upload": upload, "done": true }),
        b"34",
    );
    let last = client.next().0.result.unwrap();
    assert_eq!(
        PathBuf::from(last["path"].as_str().unwrap()),
        repo.0.join("up/大 文件.bin")
    );
    assert_eq!(
        std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
        b"1234"
    );
    assert_eq!(std::fs::read_dir(repo.0.join("up")).unwrap().count(), 1);
    client.send("fs.upload", first, b"x");
    assert!(client.next().0.error.unwrap().message.contains("已存在"));
    let replace =
        json!({ "repo": root, "path": "up/大 文件.bin", "overwrite": true, "done": true });
    client.send("fs.upload", replace, b"new");
    assert!(client.next().0.result.is_some());
    assert_eq!(
        std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
        b"new"
    );
    // 换的时候带着上传前看到的样子：这期间被改了就不换，传上来的丢掉
    let seen = client.call("fs.stat", at("up/大 文件.bin"));
    let over = |expect: &Value| json!({ "repo": root, "path": "up/大 文件.bin", "overwrite": true, "done": true, "expect": { "mtime": expect["mtime"], "size": expect["size"] } });
    std::fs::write(repo.0.join("up/大 文件.bin"), b"changed meanwhile").unwrap();
    client.send("fs.upload", over(&seen), b"mine");
    let refused = client.next().0.error.unwrap().message;
    assert!(refused.contains("已被修改"), "{refused}");
    assert_eq!(
        std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
        b"changed meanwhile"
    );
    assert_eq!(std::fs::read_dir(repo.0.join("up")).unwrap().count(), 1);
    let now = client.call("fs.stat", at("up/大 文件.bin"));
    client.send("fs.upload", over(&now), b"mine");
    assert!(client.next().0.result.is_some());
    assert_eq!(
        std::fs::read(repo.0.join("up/大 文件.bin")).unwrap(),
        b"mine"
    );

    // 映射到本机用的：按偏移写、截断、改时间、盘的大小、.git 也列、盖掉已有的、只删空目录
    let at_offset = |path: &str, offset: u64, create: bool| json!({ "repo": root, "path": path, "offset": offset, "create": create });
    client.send("fs.pwrite", at_offset("m/a.bin", 0, true), b"hello");
    assert!(client.next().0.error.is_some(), "目录不在不会顺手建");
    client.call("fs.mkdir", at("m"));
    client.send("fs.pwrite", at_offset("m/a.bin", 0, true), b"hello");
    assert_eq!(client.next().0.result.unwrap()["size"], 5);
    client.send("fs.pwrite", at_offset("m/a.bin", 3, false), b"LO!");
    assert_eq!(client.next().0.result.unwrap()["size"], 6);
    assert_eq!(std::fs::read(repo.0.join("m/a.bin")).unwrap(), b"helLO!");
    let resized = client.call(
        "fs.resize",
        json!({ "repo": root, "path": "m/a.bin", "size": 2 }),
    );
    assert_eq!(resized["size"], 2);
    client.send(
        "fs.resize",
        json!({ "repo": root, "path": "m/a.bin", "size": 0, "new": true }),
        &[],
    );
    assert!(client.next().0.error.unwrap().message.contains("已存在"));
    let touched = client.call(
        "fs.touch",
        json!({ "repo": root, "path": "m/a.bin", "mtime": 1_700_000_000_000u64 }),
    );
    assert_eq!(touched["mtime"], 1_700_000_000_000u64);
    assert!(client.call("fs.space", at(""))["total"].as_u64().unwrap() > 0);
    let all = client.call("fs.list", json!({ "repo": root, "path": "", "all": true }));
    let names: Vec<&str> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&".git") && names.contains(&"m"));
    std::fs::write(repo.0.join("m/b.bin"), b"b").unwrap();
    let onto = json!({ "repo": root, "path": "m/a.bin", "to": "m/b.bin" });
    client.send("fs.rename", onto.clone(), &[]);
    assert!(client.next().0.error.is_some());
    let mut over = onto;
    over["replace"] = json!(true);
    client.call("fs.rename", over);
    assert_eq!(std::fs::read(repo.0.join("m/b.bin")).unwrap(), b"he");
    let shallow = |path: &str| json!({ "repo": root, "path": path, "shallow": true });
    client.send("fs.remove", shallow("m"), &[]);
    assert!(client.next().0.error.is_some(), "目录里有东西不删");
    client.call("fs.remove", shallow("m/b.bin"));
    client.call("fs.remove", shallow("m"));
    assert!(!repo.0.join("m").exists());

    // 追加（同一个文件的写入按收到的先后做，连着发的几段不乱）、改权限、按种类删
    client.call("fs.mkdir", at("n"));
    client.send("fs.pwrite", at_offset("n/log", 0, true), b"");
    assert!(client.next().0.result.is_some());
    let pieces: Vec<String> = (0..50).map(|n| format!("{n:02};")).collect();
    let append = json!({ "repo": root, "path": "n/log", "offset": 0, "append": true });
    for piece in &pieces {
        client.send("fs.pwrite", append.clone(), piece.as_bytes());
    }
    for _ in &pieces {
        assert!(client.next().0.result.is_some());
    }
    assert_eq!(
        std::fs::read_to_string(repo.0.join("n/log")).unwrap(),
        pieces.concat()
    );
    #[cfg(unix)]
    {
        let mode = json!({ "repo": root, "path": "n/log", "mode": 0o750 });
        assert_eq!(client.call("fs.chmod", mode)["mode"], 0o750);
        // 新建时带权限位：建的时候就是这个（映射里程序要的 0600 文件、0700 目录）
        use std::os::unix::fs::PermissionsExt as _;
        let private = json!({ "repo": root, "path": "n/private", "mode": 0o700 });
        client.call("fs.mkdir", private);
        let secret =
            json!({ "repo": root, "path": "n/secret", "size": 0, "new": true, "mode": 0o600 });
        client.call("fs.resize", secret);
        let mode_of = |path: &str| {
            std::fs::metadata(repo.0.join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode_of("n/private"), 0o700);
        assert_eq!(mode_of("n/secret"), 0o600);
        client.call("fs.remove", at("n/private"));
        client.call("fs.remove", at("n/secret"));
    }
    let kind = |path: &str, kind: &str| json!({ "repo": root, "path": path, "kind": kind });
    client.send("fs.remove", kind("n/log", "dir"), &[]);
    assert!(client.next().0.error.is_some(), "说是目录的不删文件");
    client.call("fs.remove", kind("n/log", "file"));
    client.send("fs.remove", kind("n", "file"), &[]);
    assert!(client.next().0.error.is_some(), "说是文件的不删目录");
    client.call("fs.remove", kind("n", "dir"));
    assert!(!repo.0.join("n").exists());

    // 建目录、改名、删除
    client.call("fs.mkdir", at("docs/图"));
    client.call(
        "fs.rename",
        json!({ "repo": root, "path": "src/a.txt", "to": "docs/b.txt" }),
    );
    assert_eq!(std::fs::read(repo.0.join("docs/b.txt")).unwrap(), b"two!");
    client.call("fs.remove", at("docs"));
    assert!(!repo.0.join("docs").exists());
    client.send("fs.remove", at(""), &[]);
    assert!(client.next().0.error.is_some());
}

/// 订阅 `state` 推来的下一条，照做以后的整份。
fn pushed_state(client: &mut Client, watch: u64, feed: &mut StateFeed) -> Store {
    let (response, _) = client.next();
    assert_eq!((response.id, response.chunk), (watch, true));
    let event = serde_json::from_value(response.result.unwrap()).unwrap();
    feed.apply(event).unwrap().clone()
}

#[test]
fn 仓库和工作区_一边改了_订阅的都收到改动_存进文件() {
    let dir = files::tests::TempDir::new();
    let file = dir.0.join("kuai").join("workspaces.json");
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.clone(),
        Workspaces::new(file.clone()),
    );
    let mut first = connect(&shared);
    let mut second = connect(&shared);
    // 订阅：先收到快照（还没有文件，是空的）
    let watch = second.send("events.subscribe", json!({ "topics": ["state"] }), &[]);
    let mut feed = StateFeed::new(cfg!(windows));
    let mut pushed = |client: &mut Client| pushed_state(client, watch, &mut feed);
    assert_eq!(pushed(&mut second).version, 0);
    assert!(!file.exists(), "只是读，不写文件");

    // 第一个客户端改：回改完的整份；订阅的那个也收到。这台电脑上的仓库按这台的写法存
    // （Windows 上是反斜杠），这里给这台上的写法
    let repo = if cfg!(windows) {
        r"C:\data\wms"
    } else {
        "/data/wms"
    };
    let ops = json!({ "ops": [
        { "op": "add_workspace", "id": "w1", "name": "交付" },
        { "op": "add_to_workspace", "id": "w1", "repo": { "path": repo } },
    ]});
    let applied = first.call("state.apply", ops);
    assert_eq!(applied["version"], 1);
    assert_eq!(applied["repos"], json!([repo]));
    // 订阅的收到改动，照做以后和改完的一样
    let store = pushed(&mut second);
    assert_eq!(store.workspaces[0].name, "交付");
    assert_eq!(serde_json::to_value(&store).unwrap(), applied);
    // 存进了文件，别的进程读得到
    assert_eq!(fr_core::store::load(&file).version, 1);
    assert_eq!(first.call("state.get", json!({}))["version"], 1);

    // 做不了的改动：回错误，什么都不变，也不推
    let bad = json!({ "ops": [{ "op": "rename_workspace", "id": "没有", "name": "x" }] });
    let id = first.send("state.apply", bad, &[]);
    let (response, _) = first.next();
    assert_eq!(response.id, id);
    assert!(response.error.is_some());
    // 不订阅了：再改也不推给它
    second.send("cancel", json!({ "id": watch }), &[]);
    second.call("ping", json!({}));
    let rename = json!({ "ops": [{ "op": "rename_workspace", "id": "w1", "name": "WMS" }] });
    assert_eq!(first.call("state.apply", rename)["version"], 2);
    second.call("ping", json!({}));
}

#[test]
fn 预设_存在这台电脑上_订阅的都收到() {
    let dir = files::tests::TempDir::new();
    let file = dir.0.join("kuai").join("workspaces.json");
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.clone(),
        Workspaces::new(file.clone()),
    );
    let mut first = connect(&shared);
    let mut second = connect(&shared);
    let watch = second.send("events.subscribe", json!({ "topics": ["state"] }), &[]);
    let mut feed = StateFeed::new(cfg!(windows));
    let mut pushed = |client: &mut Client| pushed_state(client, watch, &mut feed);
    pushed(&mut second);
    // 只给自己加的：内置的补在前面（存的只有 id 和「显示」）
    let dev = json!({ "id": "custom-1", "name": "开发服务器", "command": "npm run dev" });
    let set = json!({ "ops": [
        { "op": "set_presets", "presets": [dev], "default": "custom-1" },
    ]});
    let builtins = fr_core::preset::builtins("").len();
    let applied = first.call("state.apply", set.clone());
    assert_eq!(applied["presets"].as_array().unwrap().len(), builtins + 1);
    assert_eq!(applied["presets"][builtins]["command"], "npm run dev");
    assert_eq!(applied["presets"][0]["id"], "claude");
    assert_eq!(applied["presets"][0]["command"], "");
    assert_eq!(applied["preset_default"], "custom-1");
    let store = pushed(&mut second);
    assert_eq!(store.presets.as_ref().unwrap()[builtins].id, "custom-1");
    let listed = fr_core::preset::resolved("", &store);
    assert_eq!(listed[0].command, "claude");
    // 再存一遍：没有变化，版本号不动
    assert_eq!(first.call("state.apply", set)["version"], 1);
    // 整份换掉：带着指定的程序、配置目录；存进了文件
    let second_account = json!({
        "id": "custom-2", "name": "Claude Work", "command": "claude-work",
        "program": "claude", "home": "~/.claude-work",
    });
    let set = json!({ "ops": [
        { "op": "set_presets", "presets": [dev, second_account], "default": "" },
    ]});
    assert_eq!(first.call("state.apply", set)["version"], 2);
    let store = pushed(&mut second);
    let listed = fr_core::preset::resolved("", &store);
    assert_eq!(listed[builtins + 1].id, "custom-2");
    assert_eq!(
        listed[builtins + 1].run(),
        "KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR=~/.claude-work claude-work"
    );
    let saved = fr_core::store::load(&file);
    assert_eq!(saved.presets.map(|list| list.len()), Some(builtins + 2));
    assert_eq!(saved.preset_default, "");
    // 恢复成内置的：不存列表
    let reset = json!({ "ops": [{ "op": "set_presets" }] });
    assert_eq!(first.call("state.apply", reset)["presets"], json!(null));
}

#[test]
fn 从归档继续的终端_名字照归档时起的() {
    let dir = files::tests::TempDir::new();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.join("drop"),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    // 开终端的连接接着终端、收它的输出：每个终端一个，调方法用另一个
    let mut openers = Vec::new();
    let mut open = |more: Value| {
        let mut params = json!({ "key": "/repo", "cwd": "/repo", "cols": 20, "rows": 4 });
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let mut opener = connect(&shared);
        opener.send("term.open", params, &[]);
        let opened: TermOpened = serde_json::from_value(opener.next().0.result.unwrap()).unwrap();
        openers.push(opener);
        opened.term
    };
    let name_of = |id: &str| {
        (shared.terms.sessions().into_iter())
            .find(|info| info.term == id)
            .map(|info| info.name)
    };
    let term = open(json!({}));
    client.call("session.set", json!({ "id": term, "name": "后端" }));
    let saved = client.call("session.archive", json!({ "id": term }));
    assert_eq!(saved["name"], "后端");
    assert_eq!(name_of(&term), None, "归档了就结束");

    let again = open(json!({ "archive": saved["id"] }));
    assert_ne!(again, term);
    assert_eq!(name_of(&again).as_deref(), Some("后端"));
    // 没起名字的归档：继续的也不起
    let plain = open(json!({ "key": "/repo\u{1f}2" }));
    let saved = client.call("session.archive", json!({ "id": plain }));
    let again = open(json!({ "key": "/repo\u{1f}2", "archive": saved["id"] }));
    assert_eq!(name_of(&again).as_deref(), Some(""));
}

#[test]
fn 看过的会话_换个客户端也知道() {
    let (terms, _) = fake_registry();
    let shared = Shared::new(terms, None, String::new());
    let (mut opener, mut other) = (connect(&shared), connect(&shared));
    let open = json!({ "key": "/repo", "cwd": "/repo", "cols": 20, "rows": 4 });
    opener.send("term.open", open, &[]);
    let opened: TermOpened = serde_json::from_value(opener.next().0.result.unwrap()).unwrap();
    let mut seen = |more: Option<Value>| {
        if let Some(params) = more {
            other.call("session.seen", params);
        }
        let list = other.call("session.list", json!({}));
        list["items"][0]["seen_ms"].as_u64()
    };
    assert_eq!(seen(None), None);
    // 没有的会话跳过
    assert_eq!(seen(Some(json!({ "ids": ["t99"] }))), None);
    let ago = seen(Some(json!({ "ids": [opened.term, "t99"] })));
    assert!(ago.is_some_and(|ago| ago < 5000), "{ago:?}");
    let id = other.send("session.seen", json!({ "ids": "t1" }), &[]);
    let (response, _) = other.next();
    assert_eq!((response.id, response.error.is_some()), (id, true));
}

#[test]
fn 开不了终端时回错误() {
    let shared = Shared::new(Registry::unsupported(), None, String::new());
    let mut client = connect(&shared);
    let id = client.send(
        "term.open",
        json!({ "key": "k", "cwd": "/nowhere", "cols": 80, "rows": 24 }),
        &[],
    );
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    assert!(response.error.unwrap().message.contains("/nowhere"));
    let id = client.send("term.attach", json!({ "term": "t9" }), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    assert!(response.error.is_some());
}

#[test]
fn git_的输出照常回来() {
    let (terms, _) = fake_registry();
    let shared = Shared::new(terms, None, String::new());
    let mut client = connect(&shared);
    let id = client.send(
        "git.exec",
        json!({ "repo": ".", "args": ["--version"] }),
        &[],
    );
    let (response, payload) = client.next();
    assert_eq!(response.id, id);
    let result: GitResult = serde_json::from_value(response.result.unwrap()).unwrap();
    assert_eq!(result.code, Some(0));
    assert!(String::from_utf8_lossy(&payload).starts_with("git version"));
}

/// 客户端取消 git 时不丢下请求，等这边回话（旧版客户端靠它知道 git 真的退出了）：杀掉以后照常回
/// 一个结果，退出码是空的。
#[test]
fn 取消的_git_退出以后照常回话() {
    let (terms, _) = fake_registry();
    let shared = Shared::new(terms, None, String::new());
    let mut client = connect(&shared);
    let args = json!(["-c", "alias.slow=!sleep 60", "slow"]);
    let id = client.send("git.exec", json!({ "repo": ".", "args": args }), &[]);
    let started = Instant::now();
    wait_until("git 开始跑", || {
        shared
            .conns
            .locked()
            .values()
            .any(|conn| conn.running.locked().contains_key(&id))
    });
    client.send("cancel", json!({ "id": id }), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    let result: GitResult = serde_json::from_value(response.result.unwrap()).unwrap();
    assert_ne!(result.code, Some(0));
    assert!(started.elapsed() < Duration::from_secs(30));
}

/// SSH 会话：主机存在这台电脑上；`ssh.open` 起的会话旧客户端看不到；日志里登录上了就
/// 告诉接着的客户端、记下上次连接；ssh 出错结束时带着原因；主机删了，存着的密码不留。
#[test]
fn ssh_会话_连到哪一步_怎么断的() {
    use fr_core::protocol::SshBrief;
    let dir = files::tests::TempDir::new();
    let (terms, fakes) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        String::new(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    client.call("hello", json!({ "api": 1 }));
    let host = json!({
        "id": "web", "name": "web", "destination": "deploy@203.0.113.10",
    });
    let put = json!({ "ops": [{ "op": "put_host", "host": host }] });
    assert_eq!(client.call("state.apply", put)["hosts"][0]["id"], "web");
    let saved = client.call("ssh.secret.set", json!({ "host": "web", "secret": "pw" }));
    assert_eq!(saved["items"], json!(["web"]));
    let shown = client.call("ssh.secret.show", json!({ "host": "web" }));
    assert_eq!(shown, json!({ "secret": "pw" }));
    client.send("ssh.secret.show", json!({ "host": "gone" }), &[]);
    let refused = client.next().0.error.expect("应该不行");
    assert_eq!(refused.code, ErrorCode::NotFound);

    // 没有这台主机：开不了
    let open =
        |host: &str| json!({ "host": host, "key": format!("ssh/{host}/1"), "cols": 20, "rows": 4 });
    let bad = client.send("ssh.open", open("gone"), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, bad);
    assert!(response.error.is_some());
    assert_eq!(shared.terms.count(), 0);

    let stream = client.send("ssh.open", open("web"), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, stream);
    let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    assert!(opened.created);
    let brief = |response: Response| -> SshBrief {
        serde_json::from_value(response.result.unwrap()["ssh"].take()).unwrap()
    };
    let first = brief(client.next().0);
    assert_eq!(
        (first.host.as_str(), first.hops, first.connected),
        ("web", 1, false)
    );
    let fake = fakes.locked()[0].clone();
    wait_until("开始读输出", || fake.session.locked().is_some());
    let session = fake.session.locked().clone().unwrap();

    // 终端列表里有它，标着是 SSH 会话
    let listed = client.call("session.list", json!({}));
    assert_eq!(listed["items"][0]["ssh"]["host"], "web");
    assert_eq!(listed["items"][0]["key"], "ssh/web/1");
    assert_eq!(listed["items"][0]["kind"], "ssh");

    // 日志里写了登录成功：告诉接着的客户端，记下上次连接
    let log = std::fs::read_dir(dir.0.join("run"))
        .unwrap()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.extension().is_some_and(|ext| ext == "log"))
        .expect("没有日志文件");
    let ok = "Authenticated to 203.0.113.10 ([203.0.113.10]:22) using \"publickey\".\n";
    std::fs::write(&log, ok).unwrap();
    let connected = brief(client.next().0);
    assert!(connected.connected);
    assert_eq!(connected.stage, 1);
    wait_until("记下上次连接", || {
        shared.workspaces.get().recent.contains_key("web")
    });

    // ssh 自己出错结束：先是怎么断的，再是退出码
    let lost = format!("{ok}Timeout, server 203.0.113.10 not responding.\n");
    std::fs::write(&log, lost).unwrap();
    session.finish(Some(255));
    let last = brief(client.next().0);
    assert_eq!(
        last.reason.as_deref(),
        Some("Timeout, server 203.0.113.10 not responding.")
    );
    let (response, _) = client.next();
    assert_eq!(response.id, stream);
    let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
    assert_eq!((exit.exit, exit.reason), (Some(255), last.reason));
    assert!(!log.exists(), "日志不留");

    // 主机删了：存着的密码不留
    let remove = json!({ "ops": [{ "op": "remove_host", "id": "web" }] });
    client.call("state.apply", remove);
    assert_eq!(
        client.call("ssh.secret.list", json!({}))["items"],
        json!([])
    );
}

#[test]
fn 换程序前不再替人往终端里写_没换成接着写() {
    let shared = Shared::new(Registry::unsupported(), None, String::new());
    shared.drain_writes().unwrap();
    let wrote = Arc::new(AtomicBool::new(false));
    let writing = std::thread::spawn({
        let (shared, wrote) = (shared.clone(), wrote.clone());
        move || {
            let write = || (wrote.store(true, Ordering::SeqCst), None);
            shared.terms.starts().act("t1", write);
        }
    });
    std::thread::sleep(Duration::from_millis(100));
    assert!(!wrote.load(Ordering::SeqCst));
    shared.terms.release_opens();
    writing.join().unwrap();
    assert!(wrote.load(Ordering::SeqCst));
}
