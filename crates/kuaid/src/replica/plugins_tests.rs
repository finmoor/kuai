//! 几台之间同步插件源、插件：代码各台自己照着提交去取。

use std::path::PathBuf;
use std::process::Command;

use fr_core::form::Values;
use fr_core::i18n::tr;
use fr_core::ledger::{self, PLUGIN, SOURCE, Secret, Step};
use fr_core::plugins::{Plugin, State as Now};
use fr_core::span::Span;
use serde_json::{Value, json};

use super::config_tests::settled;
use super::*;

/// 放插件的 git 仓库。
struct Hub(PathBuf);

impl Hub {
    fn new(dir: &TempDir, name: &str) -> Hub {
        let hub = Hub(dir.0.join(name));
        std::fs::create_dir_all(&hub.0).unwrap();
        hub.git(&["init", "--quiet", "--initial-branch=main"]);
        hub
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "commit.gpgSign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}：{said}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// 在 `at` 目录里放上 `name` 的 `version` 版，提交。
    fn release(&self, at: &str, name: &str, version: &str) -> String {
        let dir = self.0.join(at);
        std::fs::create_dir_all(&dir).unwrap();
        let text = MANIFEST
            .replace("NAME", name)
            .replace("VERSION", version)
            .replace("PROTOCOL", &fr_plugin::PROTOCOL.to_string());
        std::fs::write(dir.join("plugin.toml"), text).unwrap();
        std::fs::write(dir.join("main.js"), format!("// {version}\n")).unwrap();
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "-m", version]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// 插件源里的 `name`。
    fn shelve(&self, name: &str, version: &str) -> String {
        self.release(&format!("plugins/{name}"), name, version)
    }
}

const MANIFEST: &str = r#"
protocol = PROTOCOL
name = "NAME"
version = "VERSION"
run = ["node", "main.js"]

[[command]]
id = "add"
name = "添加"
where = ["session"]

[[setting]]
id = "list"
label = "清单"

[[setting]]
id = "token"
label = "令牌"
kind = "secret"

[[setting]]
id = "dir"
label = "目录"
local = true
"#;

/// 接在 [`MANIFEST`] 后面：带一个托管平台。
const GIT: &str = r#"
[[forge]]
id = "git"
name = "Git"
features = ["requests"]

[[forge.field]]
id = "token"
label = "令牌"
kind = "secret"
"#;

/// 一台主机：官方的插件源在 `hub`。
fn with_hub(dir: &TempDir, name: &str, hub: &Hub) -> Arc<Shared> {
    let shared = machine(dir, name);
    let root = dir.0.join(name).join("kuai");
    let plugins = shared.native.plugins();
    plugins.load(root.clone());
    let url = hub.0.to_string_lossy();
    plugins.library.load_from(&root, &url, &|_| String::new());
    plugins.look_again();
    shared
}

fn found(shared: &Shared, name: &str) -> Option<Plugin> {
    let list = shared.native.plugins().list().plugins;
    list.into_iter().find(|one| one.name == name)
}

/// 装着的是哪一版、什么状态。
fn seen(shared: &Shared, name: &str) -> (String, Now) {
    let one = found(shared, name).unwrap_or_else(|| panic!("没装 {name}"));
    (one.version, one.state)
}

fn on(version: &str) -> (String, Now) {
    (version.to_string(), Now::Enabled)
}

fn enable(shared: &Shared, name: &str) {
    let digest = found(shared, name).unwrap().digest;
    shared.native.plugins().enable(name, &digest).unwrap();
    shared.replica.changed();
}

/// 从插件库装上、启用。
fn install(shared: &Shared, name: &str) {
    shared.native.plugins().add_shelved(name, "").unwrap();
    enable(shared, name);
}

fn update(shared: &Shared, name: &str) {
    let plugins = shared.native.plugins();
    plugins.check_updates(true);
    plugins.update(name).unwrap();
    shared.replica.changed();
}

fn configure(shared: &Shared, name: &str, values: Value) {
    let values: Values = serde_json::from_value(values).unwrap();
    shared.native.plugins().configure(name, &values).unwrap();
    shared.replica.changed();
}

/// 填着的设置，密码也在。
fn settings(shared: &Shared, name: &str) -> Value {
    let plugins = shared.native.plugins();
    let one = found(shared, name).unwrap();
    let whole = plugins.whole(name, "setting", &one.settings, &one.values);
    serde_json::to_value(whole).unwrap()
}

/// 把等着取的都取来、换上。
fn fetched(shared: &Shared) {
    shared.replica.status(shared);
    while homes::work(shared) {
        shared.replica.changed();
        shared.replica.status(shared);
    }
}

/// 交换，`to` 取来换好。
fn follow(from: &Shared, to: &Shared) {
    sync(from, to);
    fetched(to);
}

/// 还没换上的那一条写着的原因。
fn stuck(shared: &Shared, name: &str) -> String {
    let items = shared.replica.status(shared).items;
    let [one] = items.as_slice() else {
        panic!("{items:?}");
    };
    assert_eq!(one.key, key(name));
    one.error.clone()
}

fn key(name: &str) -> String {
    ledger::key(PLUGIN, name)
}

#[test]
fn 电脑上装的_服务器自己取来直接能用() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    let first = hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&pc, "todo");
    sync(&pc, &server);
    // 正在取，没有原因可写
    assert_eq!(stuck(&server, "todo"), "");
    assert!(found(&server, "todo").is_none());
    fetched(&server);
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
    settled(&server);
    let there = found(&server, "todo").unwrap();
    assert!(there.official && there.store);
    assert_eq!(there.digest, found(&pc, "todo").unwrap().digest);
    assert_eq!(commit(&server, "todo"), first);

    // 设置一起过去；路径这类各台填各台的
    configure(&server, "todo", json!({ "dir": "/srv" }));
    configure(
        &pc,
        "todo",
        json!({ "list": "工作", "token": "t1", "dir": "D:/a" }),
    );
    sync(&pc, &server);
    assert_eq!(
        settings(&server, "todo"),
        json!({ "list": "工作", "token": "t1", "dir": "/srv" })
    );
    assert_eq!(settings(&pc, "todo")["dir"], "D:/a");
    // 服务器改了也跟着
    configure(&server, "todo", json!({ "list": "生活", "dir": "/srv" }));
    sync(&pc, &server);
    assert_eq!(
        settings(&pc, "todo"),
        json!({ "list": "生活", "token": "t1", "dir": "D:/a" })
    );

    // 新版：更新以后接着用，服务器跟着。只给电脑用的，服务器上照旧停用
    let only = Span::only([pc.workspaces.machine().to_string()]);
    server.native.plugins().spread("todo", only).unwrap();
    server.replica.changed();
    sync(&pc, &server);
    hub.shelve("todo", "1.1.0");
    update(&pc, "todo");
    assert_eq!(seen(&pc, "todo"), on("1.1.0"));
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo"), ("1.1.0".into(), Now::Disabled));
    assert_eq!(
        settings(&server, "todo"),
        json!({ "list": "生活", "token": "t1", "dir": "/srv" })
    );
    settled(&server);
    settled(&pc);

    // 卸了跟着卸，数据和设置各台自己留着
    let data = dir.0.join("server/kuai/plugin-data/todo");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("list.json"), "[]").unwrap();
    pc.native.plugins().remove("todo", true).unwrap();
    pc.replica.changed();
    sync(&pc, &server);
    assert!(found(&server, "todo").is_none());
    assert!(data.join("list.json").is_file());
    settled(&server);
    // 再装：以电脑上的为准
    install(&pc, "todo");
    configure(&pc, "todo", json!({ "list": "新的" }));
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo"), on("1.1.0"));
    assert_eq!(
        settings(&server, "todo"),
        json!({ "list": "新的", "dir": "/srv" })
    );
    settled(&server);
}

#[test]
fn 服务器上装的_电脑上取来直接能用() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&server, "todo");
    configure(&server, "todo", json!({ "list": "工作", "token": "t1" }));
    sync(&pc, &server);
    fetched(&pc);
    assert_eq!(seen(&pc, "todo"), on("1.0.0"));
    follow(&pc, &server);
    assert_eq!(
        settings(&pc, "todo"),
        json!({ "list": "工作", "token": "t1" })
    );
    settled(&pc);
    // 卸了也跟着
    server.native.plugins().remove("todo", false).unwrap();
    server.replica.changed();
    sync(&pc, &server);
    assert!(found(&pc, "todo").is_none());
}

/// `todo` 随 Kuai 提供，官方插件源里也有。
const SHIPPED: &[fr_plugin::serve::Builtin] = &[fr_plugin::serve::Builtin {
    manifest: r#"
protocol = 4
name = "todo"
version = "2.0.0"

[[command]]
id = "add"
name = "添加"
where = ["session"]

[[setting]]
id = "list"
label = "清单"

[[setting]]
id = "token"
label = "令牌"
kind = "secret"

[[setting]]
id = "dir"
label = "目录"
local = true
"#,
    icons: &[],
    agent: || agent_claude::Claude::new(),
    shelf: true,
}];

/// 主机 `name` 更新到 `todo` 随 Kuai 提供的一版。
fn upgrade(dir: &TempDir, name: &str, hub: &Hub, old: Arc<Shared>) -> Arc<Shared> {
    drop(old);
    crate::native::ALSO.set(SHIPPED);
    let new = with_hub(dir, name, hub);
    crate::native::ALSO.set(&[]);
    new.replica.changed();
    new
}

#[test]
fn 插件改成随_kuai_提供_没更新的主机照用装着的_设置接着同步() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&pc, "todo");
    configure(
        &pc,
        "todo",
        json!({ "list": "工作", "token": "t1", "dir": "D:/a" }),
    );
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo"), on("1.0.0"));

    // 一台先更新：那一台上装着的不动，设置照样过去、过来
    let pc = upgrade(&dir, "pc", &hub, pc);
    let one = found(&pc, "todo").unwrap();
    assert_eq!((one.builtin, one.version.as_str()), (true, "2.0.0"));
    let mine = json!({ "list": "工作", "token": "t1", "dir": "D:/a" });
    assert_eq!(settings(&pc, "todo"), mine);
    sync(&pc, &server);
    settled(&pc);
    settled(&server);
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
    let kept = json!({ "list": "生活", "token": "t2", "dir": "D:/a" });
    configure(&pc, "todo", kept.clone());
    sync(&pc, &server);
    let theirs = json!({ "list": "生活", "token": "t2" });
    assert_eq!(settings(&server, "todo"), theirs);
    // 装着的更新了：这台没有要换的
    hub.shelve("todo", "1.1.0");
    update(&server, "todo");
    enable(&server, "todo");
    follow(&server, &pc);
    assert_eq!(seen(&pc, "todo"), on("2.0.0"));
    settled(&pc);
    // 卸了：这台的设置留着，也不再给它装上
    server.native.plugins().remove("todo", false).unwrap();
    server.replica.changed();
    sync(&server, &pc);
    settled(&pc);
    assert_eq!(settings(&pc, "todo"), kept);
    sync(&pc, &server);
    assert!(found(&server, "todo").is_none());
    settled(&server);

    // 都更新了：改了的过去，清掉的跟着清
    let server = upgrade(&dir, "server", &hub, server);
    configure(&server, "todo", json!({ "dir": "/srv" }));
    configure(&pc, "todo", json!({ "list": "新的", "token": "t3" }));
    sync(&pc, &server);
    assert_eq!(
        settings(&server, "todo"),
        json!({ "list": "新的", "token": "t3", "dir": "/srv" })
    );
    settled(&server);
    configure(&pc, "todo", json!({ "list": "", "token": "" }));
    sync(&pc, &server);
    assert_eq!(settings(&server, "todo"), json!({ "dir": "/srv" }));
    settled(&server);
    settled(&pc);
    // 停用各台一起
    pc.native.plugins().disable("todo").unwrap();
    pc.replica.changed();
    sync(&pc, &server);
    assert_eq!(seen(&server, "todo"), ("2.0.0".into(), Now::Disabled));
    settled(&pc);
    settled(&server);
}

#[test]
fn 换成随_kuai_提供的_换到一半退出了_下次接着换_停用着的还是停用() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let pc = with_hub(&dir, "pc", &hub);
    install(&pc, "todo");
    pc.native.plugins().disable("todo").unwrap();
    // 目录挪走了，还没来得及记下
    std::fs::remove_dir_all(dir.0.join("pc/kuai/plugins/todo")).unwrap();
    let pc = upgrade(&dir, "pc", &hub, pc);
    assert_eq!(seen(&pc, "todo"), ("2.0.0".to_string(), Now::Disabled));
    // 没有留下装过的记录：能关联同名的开发目录
    let mine = hub.0.join("plugins/todo");
    let name = pc.native.plugins().add(&mine.to_string_lossy(), true);
    assert_eq!(name.as_deref(), Ok("todo"));
    assert_eq!(seen(&pc, "todo"), on("1.0.0"));
}

/// 两台都装着别的源的同名插件，随 Kuai 提供的让开了：接着跟着更新。
#[test]
fn 和随_kuai_提供的同名_装着别处那份的照样一起更新() {
    let dir = TempDir::new();
    let (hub, acme) = (Hub::new(&dir, "official"), Hub::new(&dir, "acme"));
    acme.shelve("todo", "1.0.0");
    let Some(daemon) = Daemon::new(&dir.0) else {
        return;
    };
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    let plugins = pc.native.plugins();
    plugins.add_source(&source(daemon.url("acme"))).unwrap();
    plugins.add_shelved("todo", &daemon.url("acme")).unwrap();
    enable(&pc, "todo");
    follow(&pc, &server);
    let pc = upgrade(&dir, "pc", &hub, pc);
    let server = upgrade(&dir, "server", &hub, server);
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
    acme.shelve("todo", "1.1.0");
    update(&pc, "todo");
    enable(&pc, "todo");
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo"), on("1.1.0"));
    settled(&server);
}

#[test]
fn 正在用着的不打断_用完再换() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&pc, "todo");
    follow(&pc, &server);
    let opens = server.native.plugins().opens.clone();
    let held = opens.add("todo", "connect", "办公室");
    hub.shelve("todo", "1.1.0");
    update(&pc, "todo");
    enable(&pc, "todo");
    follow(&pc, &server);
    assert_eq!(stuck(&server, "todo"), tr("插件正在使用，稍后更新"));
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
    held.release();
    server.replica.changed();
    fetched(&server);
    assert_eq!(seen(&server, "todo"), on("1.1.0"));

    let held = opens.add("todo", "connect", "办公室");
    pc.native.plugins().remove("todo", false).unwrap();
    pc.replica.changed();
    sync(&pc, &server);
    assert_eq!(stuck(&server, "todo"), tr("插件正在使用，稍后卸载"));
    held.release();
    server.replica.changed();
    settled(&server);
    assert!(found(&server, "todo").is_none());
}

#[test]
fn 从目录装的和开发中的不参与() {
    let dir = TempDir::new();
    let (hub, own) = (Hub::new(&dir, "official"), Hub::new(&dir, "own"));
    hub.shelve("todo", "1.0.0");
    own.release("", "todo", "0.1.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    let plugins = server.native.plugins();
    plugins.add(&own.0.to_string_lossy(), true).unwrap();
    install(&pc, "todo");
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo").0, "0.1.0");
    settled(&server);
    // 自己的去掉了，换上各台都有的那个
    plugins.remove("todo", false).unwrap();
    server.replica.changed();
    fetched(&server);
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
}

#[test]
fn 头一次同步_两台装的版本不一样_用后装的() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&pc, "todo");
    let pause = || std::thread::sleep(Duration::from_millis(5));
    pause();
    hub.shelve("todo", "1.1.0");
    // 别处的提交：内容没变，不用重新装
    hub.shelve("other", "1.0.0");
    install(&server, "todo");
    // 后装的是服务器上的
    sync(&pc, &server);
    follow(&pc, &server);
    fetched(&pc);
    sync(&pc, &server);
    for shared in [&pc, &server] {
        assert_eq!(seen(shared, "todo"), on("1.1.0"));
        settled(shared);
    }
    pause();
    hub.shelve("other", "1.1.0");
    let laptop = with_hub(&dir, "laptop", &hub);
    install(&laptop, "todo");
    sync(&laptop, &server);
    // 同一份内容，只是在另一次提交里：不去取，记下就行
    assert!(!homes::work(&server));
    settled(&server);
    assert_eq!(commit(&server, "todo"), commit(&laptop, "todo"));
    assert_eq!(seen(&server, "todo"), on("1.1.0"));
}

/// 这台主机装不了、取不到的写明原因，别的照装。
#[test]
fn 装不了的写明原因_不反复取() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    let other = if cfg!(windows) { "linux" } else { "windows" };
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&pc, "todo");
    follow(&pc, &server);
    // 下一版只支持别的系统
    let manifest = hub.0.join("plugins/todo/plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let text = (text.replace("1.0.0", "1.1.0"))
        .replace("[[command]]", &format!("[[command]]\nos = [\"{other}\"]"));
    std::fs::write(&manifest, text).unwrap();
    hub.git(&["commit", "--quiet", "--all", "-m", "x"]);
    let commit = hub.git(&["rev-parse", "HEAD"]);
    let tree = hub.git(&["rev-parse", "HEAD:plugins/todo"]);
    // 电脑上也装不了，直接改账
    let step = |to: Value| Step {
        key: key("todo"),
        from: ledger_of(&server, "todo"),
        to: Some(serde_json::from_value(to).unwrap()),
        into: None,
    };
    let code = |commit: &str, tree: &str| {
        json!({
            "source": fr_core::library::OFFICIAL, "path": "plugins/todo", "version": "1.1.0",
            "commit": commit, "tree": tree,
        })
    };
    let put = |step: &Step| {
        let swap = homes::Swap {
            step,
            secrets: &BTreeMap::new(),
            folded: &|_| None,
        };
        match homes::apply(&server, &swap) {
            Err(homes::Held::Failed(why)) => why,
            Err(homes::Held::Busy) => String::new(),
            Err(homes::Held::Moved) => panic!("在用的不是 {:?}", step.from),
            Err(homes::Held::Part(now)) => panic!("换了一半：{now:?}"),
            Ok(now) => panic!("换上了：{now:?}"),
        }
    };
    let blocked = step(code(&commit, &tree));
    assert_eq!(put(&blocked), "");
    assert!(homes::work(&server));
    let why = put(&blocked);
    assert!(why.contains("仅支持") || why.contains("only"), "{why}");
    assert!(!homes::work(&server), "再取也一样");
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
    // 换了一份：重新取。没有这一份的，过一阵再取
    let lost = step(code(&"a".repeat(40), &"b".repeat(40)));
    assert_eq!(put(&lost), "");
    assert!(homes::work(&server));
    assert!(!put(&lost).is_empty());
    assert!(!homes::work(&server));
    homes::retry(&server, &key("todo"));
    assert!(homes::work(&server));
    // 写得不对的不去取
    for (name, value) in [
        ("path", json!("../../x")),
        ("path", json!("plugins/../x")),
        ("commit", json!("--upload-pack=x")),
        ("tree", json!("HEAD")),
        ("source", json!("ext::sh -c x")),
        ("source", json!("https://a:b@example.com/x")),
    ] {
        let mut code = code(&commit, &tree);
        code[name] = value;
        let step = step(code);
        let mut why = put(&step);
        if why.is_empty() {
            assert!(homes::work(&server));
            why = put(&step);
        }
        assert_eq!(why, tr("插件的来源无效"), "{name}");
    }
}

/// 装着的是哪次提交。
fn commit(shared: &Shared, name: &str) -> String {
    let fields = ledger_of(shared, name).unwrap();
    fields["commit"].as_str().unwrap().to_string()
}

/// 这台在用的 `name`。
fn ledger_of(shared: &Shared, name: &str) -> Option<ledger::Fields> {
    let home = homes::read(shared, Class::Plugins, &ledger::Ledger::default()).unwrap();
    let one = home.items.into_iter().find(|item| item.key == key(name));
    one.map(|item| item.fields)
}

/// 本机的 git 服务：`base` 下的仓库都能取。
struct Daemon(std::process::Child, String);

impl Daemon {
    /// 没有 `git daemon` 的是 None（有的 Linux 上另外装）。
    fn new(base: &std::path::Path) -> Option<Daemon> {
        let out = Command::new("git").arg("--exec-path").output().unwrap();
        let program = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
            .join("git-daemon")
            .with_extension(std::env::consts::EXE_EXTENSION);
        if !program.is_file() {
            eprintln!("跳过：没有 git daemon");
            return None;
        }
        let port = crate::files::tests::spare_port();
        let child = Command::new(program)
            .args(["--listen=127.0.0.1", "--export-all"])
            .arg(format!("--port={port}"))
            .arg(format!("--base-path={}", base.display()))
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let daemon = Daemon(child, format!("git://127.0.0.1:{port}"));
        let since = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(since.elapsed().as_secs() < 30, "git daemon 没起来");
            std::thread::sleep(Duration::from_millis(50));
        }
        Some(daemon)
    }

    fn url(&self, name: &str) -> String {
        format!("{}/{name}", self.1)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn source(url: String) -> fr_core::source::Add {
    fr_core::source::Add {
        url,
        ..Default::default()
    }
}

fn sources(shared: &Shared) -> Vec<String> {
    let sources = shared.native.plugins().library.added().unwrap();
    sources.into_iter().map(|one| one.url).collect()
}

#[test]
fn 第三方的源跟着加_单独从地址装的照地址取() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (acme, tool) = (Hub::new(&dir, "acme"), Hub::new(&dir, "tool"));
    // 和官方同名的：账上写明是哪个源的
    acme.shelve("todo", "2.0.0");
    let first = tool.release("", "my-tool", "0.1.0");
    let Some(daemon) = Daemon::new(&dir.0) else {
        return;
    };
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    let plugins = pc.native.plugins();
    plugins.add_source(&source(daemon.url("acme"))).unwrap();
    plugins.add_shelved("todo", &daemon.url("acme")).unwrap();
    enable(&pc, "todo");
    plugins.add(&daemon.url("tool"), false).unwrap();
    enable(&pc, "my-tool");
    follow(&pc, &server);
    assert_eq!(sources(&server), [daemon.url("acme")]);
    assert_eq!(seen(&server, "todo"), on("2.0.0"));
    assert_eq!(seen(&server, "my-tool"), on("0.1.0"));
    assert_eq!(commit(&server, "my-tool"), first);
    assert!(!found(&server, "my-tool").unwrap().store);
    settled(&server);
    // 加过的源再加一遍，不多出一个
    assert_eq!(sources(&server), [daemon.url("acme")]);

    // 新版照样；仓库改写过历史、那次提交没了的，默认分支上还是那一份就行
    tool.release("", "my-tool", "0.2.0");
    plugins.update("my-tool").unwrap();
    enable(&pc, "my-tool");
    tool.git(&["commit", "--quiet", "--amend", "-m", "改写"]);
    tool.git(&["reflog", "expire", "--expire=now", "--all"]);
    tool.git(&["gc", "--quiet", "--prune=now"]);
    follow(&pc, &server);
    let why = stuck(&server, "my-tool");
    assert!(why.contains(tr("插件的来源中已没有该版本")), "{why}");
    // 换不上的一直在：不反复写盘
    let file = dir.0.join("server").join("sync.json");
    std::fs::remove_file(&file).unwrap();
    for _ in 0..3 {
        refresh(&server);
    }
    assert!(!file.exists());
    // 从插件源装的记着目录的编号，认得出是同一份
    acme.shelve("todo", "2.1.0");
    plugins.check_updates(true);
    plugins.update("todo").unwrap();
    enable(&pc, "todo");
    acme.git(&["commit", "--quiet", "--amend", "-m", "改写"]);
    acme.git(&["reflog", "expire", "--expire=now", "--all"]);
    acme.git(&["gc", "--quiet", "--prune=now"]);
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo"), on("2.1.0"));

    // 源移除了：装着的留着
    plugins.remove_source(&daemon.url("acme")).unwrap();
    pc.replica.changed();
    sync(&pc, &server);
    assert!(sources(&server).is_empty());
    assert_eq!(seen(&server, "todo"), on("2.1.0"));
    // 换成官方的那个：按来源分开存的密码不混用
    configure(&pc, "todo", json!({ "token": "acme" }));
    sync(&pc, &server);
    assert_eq!(settings(&server, "todo"), json!({ "token": "acme" }));
    plugins.remove("todo", false).unwrap();
    plugins.add_shelved("todo", "").unwrap();
    enable(&pc, "todo");
    follow(&pc, &server);
    assert_eq!(seen(&server, "todo"), on("1.0.0"));
    assert_eq!(settings(&server, "todo"), json!({}));
}

/// 换成另一个源的同名插件：按来源分开存的令牌它读不到，不当成用户清掉了，各台都补上。
#[test]
fn 插件换了来源_托管平台的令牌还在() {
    let dir = TempDir::new();
    let (hub, acme) = (Hub::new(&dir, "official"), Hub::new(&dir, "acme"));
    for (hub, version) in [(&hub, "1.0.0"), (&acme, "2.0.0")] {
        hub.shelve("todo", version);
        let manifest = hub.0.join("plugins/todo/plugin.toml");
        let text = std::fs::read_to_string(&manifest).unwrap() + GIT;
        std::fs::write(&manifest, text).unwrap();
        hub.git(&["commit", "--quiet", "--all", "-m", "托管平台"]);
    }
    let Some(daemon) = Daemon::new(&dir.0) else {
        return;
    };
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    install(&pc, "todo");
    let host = "git.example.com";
    let ask = fr_core::forge::SetAsk {
        host: host.into(),
        forge: "todo/git".into(),
        values: Values::from([("token".to_string(), json!("t1"))]),
    };
    pc.native.plugins().forge_set(&ask).unwrap();
    pc.replica.changed();
    follow(&pc, &server);
    let token = |shared: &Shared| {
        let plugins = shared.native.plugins();
        assert_eq!(plugins.forges.picked()[host], "todo/git");
        let hidden = plugins.hidden(&plugins.chest(), "todo", &format!("forge/{host}"));
        Some(hidden?.remove("token")?.value)
    };
    assert_eq!(token(&server).as_deref(), Some("t1"));

    let plugins = pc.native.plugins();
    plugins.add_source(&source(daemon.url("acme"))).unwrap();
    plugins.remove("todo", false).unwrap();
    plugins.add_shelved("todo", &daemon.url("acme")).unwrap();
    enable(&pc, "todo");
    assert_eq!(token(&pc), None);
    follow(&pc, &server);
    follow(&pc, &server);
    for shared in [&pc, &server] {
        assert_eq!(seen(shared, "todo"), on("2.0.0"));
        assert_eq!(token(shared).as_deref(), Some("t1"));
        settled(shared);
    }
}

#[test]
fn 源的登录跟着过去_换了的也用新的() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    let (url, asked) = crate::native::source::tests::server();
    let give = |login: &str| {
        let secret = Secret {
            value: login.into(),
            binding: String::new(),
        };
        let to = json!({ "url": url, "hid.login": secret.digest() });
        let step = Step {
            key: ledger::key(SOURCE, &fr_core::library::key(&url)),
            from: homes::read(&pc, Class::Plugins, &ledger::Ledger::default())
                .unwrap()
                .items
                .pop()
                .map(|item| item.fields),
            to: Some(serde_json::from_value(to).unwrap()),
            into: None,
        };
        let secrets = BTreeMap::from([(secret.digest(), secret)]);
        let swap = homes::Swap {
            step: &step,
            secrets: &secrets,
            folded: &|_| None,
        };
        let done = homes::apply(&pc, &swap);
        assert!(done.is_ok_and(|now| now == step.to));
        pc.replica.changed();
        sync(&pc, &server);
        assert_eq!(sources(&server), [url.clone()]);
        // 读它的时候带着
        while asked.try_recv().is_ok() {}
        let listing = server.native.plugins().shelf(&fr_core::library::ListAsk {
            refresh: true,
            ..Default::default()
        });
        assert_eq!(listing.sources.len(), 2);
        let sent = asked.recv_timeout(Duration::from_secs(30)).unwrap();
        fr_core::b64::decode(sent.strip_prefix("Basic ").unwrap()).unwrap()
    };
    assert_eq!(give("me:one"), b"me:one");
    assert_eq!(give("me:two"), b"me:two");
}

/// 名单里有哪几台，这台在前。
fn meets(shared: &Shared, others: &[(&Shared, &str)]) {
    let all = [(shared, "这台")].into_iter().chain(others.iter().copied());
    let all: Vec<(String, String)> = all
        .map(|(one, name)| (one.workspaces.machine().to_string(), name.to_string()))
        .collect();
    shared.native.plugins().meet(shared.workspaces.machine());
    let places = &shared.native.plugins().places;
    places.set_roster(Box::new(move || all.clone()));
}

/// 表单上各格：编号、哪台的、填的。
fn cells(shared: &Shared, name: &str) -> Vec<(String, String, String)> {
    let one = found(shared, name).unwrap();
    (fr_core::form::cells(&one.settings, &one.values, &one.set).into_iter())
        .map(|cell| (cell.id, cell.host, cell.text))
        .collect()
}

#[test]
fn 路径各台各填各的_在哪台上都填得了_没装着的等装上() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    meets(&pc, &[(&server, "study")]);
    meets(&server, &[(&pc, "desk")]);
    let far = server.workspaces.machine().to_string();
    let theirs = format!("dir@{far}");
    install(&pc, "todo");
    let text = |one: &str| one.to_string();
    let empty = (text(&theirs), text("study"), text(""));
    assert_eq!(
        cells(&pc, "todo"),
        [
            (text("list"), text(""), text("")),
            (text("token"), text(""), text("")),
            (text("dir"), text("这台"), text("")),
            empty.clone(),
        ]
    );

    // 那台还没装上就填好了
    configure(&pc, "todo", json!({ "dir": "C:/a", &theirs: "/srv/a" }));
    sync(&pc, &server);
    assert!(found(&server, "todo").is_none());
    fetched(&server);
    assert_eq!(settings(&server, "todo")["dir"], "/srv/a");
    let seen = cells(&server, "todo");
    assert_eq!(seen[2], (text("dir"), text("这台"), text("/srv/a")));
    assert_eq!((seen[3].1.as_str(), seen[3].2.as_str()), ("desk", "C:/a"));

    // 那台自己改的，这台看得到；别的格子不受影响
    configure(&server, "todo", json!({ "list": "x", "dir": "/srv/b" }));
    sync(&pc, &server);
    assert_eq!(cells(&pc, "todo")[3].2, "/srv/b");
    let own = settings(&pc, "todo");
    assert_eq!((&own["dir"], &own["list"]), (&json!("C:/a"), &json!("x")));

    // 在这台上清掉
    configure(
        &pc,
        "todo",
        json!({ "list": "x", "dir": "C:/a", &theirs: "" }),
    );
    sync(&pc, &server);
    assert_eq!(settings(&server, "todo").get("dir"), None);
    assert_eq!(cells(&pc, "todo")[3], empty);

    // 只用在这台的不分行
    let me = pc.workspaces.machine().to_string();
    (pc.native.plugins())
        .spread("todo", Span::only([me]))
        .unwrap();
    assert_eq!(cells(&pc, "todo").len(), 3);
}

#[test]
fn 接替了那台的_填过的跟着过来() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, old, new) = (
        with_hub(&dir, "pc", &hub),
        with_hub(&dir, "old", &hub),
        with_hub(&dir, "new", &hub),
    );
    let (gone, heir) = (old.workspaces.machine(), new.workspaces.machine());
    install(&pc, "todo");
    configure(
        &pc,
        "todo",
        json!({ format!("dir@{gone}"): "/srv/a", format!("dir@{heir}-b"): "/x" }),
    );
    follow(&pc, &new);
    let removed = [(gone.to_string(), heir.to_string())].into();
    for one in [&pc, &new] {
        one.native.plugins().hand_on(&removed);
        one.replica.changed();
    }
    assert_eq!(settings(&new, "todo")["dir"], "/srv/a");
    sync(&pc, &new);
    meets(&pc, &[(&new, "study")]);
    assert_eq!(cells(&pc, "todo")[3].2, "/srv/a");
}

#[test]
fn 新版才有的格子_那台还是旧版_先存着不混进共用的() {
    let dir = TempDir::new();
    let hub = Hub::new(&dir, "official");
    hub.shelve("todo", "1.0.0");
    let (pc, server) = (with_hub(&dir, "pc", &hub), with_hub(&dir, "server", &hub));
    meets(&pc, &[(&server, "study")]);
    meets(&server, &[(&pc, "desk")]);
    let far = server.workspaces.machine().to_string();
    install(&pc, "todo");
    follow(&pc, &server);

    hub.shelve("todo", "2.0.0");
    let manifest = hub.0.join("plugins/todo/plugin.toml");
    let more = "\n[[setting]]\nid = \"cache\"\nlabel = \"缓存\"\nlocal = true\n";
    let text = std::fs::read_to_string(&manifest).unwrap() + more;
    std::fs::write(&manifest, text).unwrap();
    hub.git(&["commit", "--quiet", "--all", "-m", "cache"]);
    update(&pc, "todo");
    let values = json!({
        "list": "x", format!("dir@{far}"): "/srv/a", format!("cache@{far}"): "/srv/c",
    });
    configure(&pc, "todo", values);
    sync(&pc, &server);
    assert_eq!(seen(&server, "todo").0, "1.0.0");
    let waiting = || ["dir", "cache"].map(|cell| settings(&server, "todo").get(cell).cloned());
    assert_eq!(waiting(), [Some(json!("/srv/a")), None]);
    let shared = ledger_of(&server, "todo").unwrap();
    assert!(
        !serde_json::to_string(&shared).unwrap().contains("/srv/c"),
        "{shared:?}"
    );
    // 旧版那台接着记账：填好的不丢
    sync(&pc, &server);
    let cache = || {
        cells(&pc, "todo")
            .into_iter()
            .find(|cell| cell.0 == format!("cache@{far}"))
    };
    assert_eq!(cache().unwrap().2, "/srv/c");

    fetched(&server);
    sync(&pc, &server);
    assert_eq!(seen(&server, "todo").0, "2.0.0");
    assert_eq!(waiting(), [Some(json!("/srv/a")), Some(json!("/srv/c"))]);
    assert_eq!(cache().unwrap().2, "/srv/c");
}
