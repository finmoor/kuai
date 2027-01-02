//! 主机设的代理：常驻进程自己发的请求、起的 MCP 服务和插件都经它；改了、清了，起着的插件跟着换。代理是本机的，只记下
//! 请求、一律回 502，要连的是 `.invalid`：不联网。

use super::pages::Viewing;
use super::*;

/// 设成这台主机的代理，回它收到的请求。
pub(super) fn through(home: &Home) -> Server {
    let proxy = Server::new(|_| (502, Value::Null));
    home.kuai(&["proxy", "set", &proxy.url]);
    proxy
}

/// 等到 `proxy` 收到 `line` 开头的请求；后台可能另有别的。
pub(super) fn until(proxy: &Server, line: &str) {
    while !proxy.next(line).line.starts_with(line) {}
}

/// 装上、启用一个现写的插件。
fn install(home: &Home, name: &str, more: &str, code: &str) {
    put(home, name, more, code);
    home.kuai(&["plugin", "enable", name, "--yes"]);
}

/// 装上一个现写的插件，还没启用。
pub(super) fn put(home: &Home, name: &str, more: &str, code: &str) {
    let head = format!(
        "protocol = 4\nname = \"{name}\"\nversion = \"0.1.0\"\nrun = [\"node\", \"main.js\"]\n"
    );
    home.write(&format!("{name}/plugin.toml"), &(head + more));
    home.write(&format!("{name}/main.js"), code);
    let kit = home.dir.join(name).join("kuai.js");
    std::fs::copy(repo("plugins/sdk/kuai.js"), kit).unwrap();
    home.kuai(&["plugin", "add", &format!("./{name}"), "-q"]);
}

#[test]
fn 连_mcp_服务_登录_搜来源都经代理() {
    let Some(home) = Home::shipped() else { return };
    let proxy = through(&home);
    home.kuai(&["mcp", "add", "--name", "Far", "https://mcp.invalid/mcp"]);
    for ask in ["check", "login"] {
        home.fails(&["mcp", ask, "far"]);
        until(&proxy, "CONNECT mcp.invalid:443");
    }
    home.run(&["mcp", "search", "docs"]);
    until(&proxy, "CONNECT registry.modelcontextprotocol.io:443");
}

/// 命令、页面说自己的环境里是哪个代理；连接开着就占着这个进程。
const TELLER: (&str, &str) = (
    r#"
[[command]]
id = "go"
name = "说"
where = ["app"]

[[page]]
id = "now"
name = "现在"

[[connect]]
id = "line"
name = "线"
views = ["web"]

[[connect.field]]
id = "to"
label = "到哪"
"#,
    r#"
const kuai = require("./kuai.js");
const said = `${process.env.HTTPS_PROXY ?? "直连"} ${process.env.NODE_USE_ENV_PROXY ?? "-"}`;
kuai.serve({
  "command.run": () => ({ message: said }),
  "view.open": () => ({ title: said, blocks: [] }),
  "connect.open": async () => ({ web: (await kuai.webPage((_, res) => res.end("ok"))).web }),
});
"#,
);

#[test]
fn 改了代理_起着的插件换成新的_开着连接的等断开() {
    let Some(home) = Home::new() else { return };
    install(&home, "teller", TELLER.0, TELLER.1);
    let said = || home.kuai(&["plugin", "run", "teller/go", "--app"]);
    let set = |proxy: &str| home.kuai(&["proxy", "set", proxy]);
    assert_eq!(said(), "直连 -");
    set("http://127.0.0.1:1");
    assert_eq!(said(), "http://127.0.0.1:1 1");

    // 开着页面、没有别人用它：页面自己换过去
    let mut page = Viewing::new(&home, &["teller/now"]);
    page.until("http://127.0.0.1:1 1");
    set("http://127.0.0.1:2");
    page.until("http://127.0.0.1:2 1");
    drop(page);

    let to = ["--connect", "teller/line", "--with", "to=x"];
    home.kuai(&[&["ssh", "host", "add", "线"][..], &to].concat());
    let opened = Opened::new(&home, &["ssh", "connect", "线"]);
    assert_eq!(opened.next()["state"], "up");
    home.kuai(&["proxy", "clear"]);
    assert_eq!(said(), "http://127.0.0.1:2 1", "连着的不断");
    drop(opened);
    home.wait("断开以后换", || (said() == "直连 -").then_some(()));
}

#[test]
fn 改了代理_一直跑着的插件没人用也换() {
    let Some(home) = Home::new() else { return };
    let code = r#"
const kuai = require("./kuai.js");
const file = require("node:path").join(kuai.dataDir(), "said");
require("node:fs").writeFileSync(file, process.env.HTTPS_PROXY ?? "直连");
kuai.serve({});
"#;
    install(&home, "stayer", "resident = true\n", code);
    let file = home.dir.join(".kuai/plugin-data/stayer/said");
    let says = |proxy: &str| {
        let read = || std::fs::read_to_string(&file).ok();
        home.wait_or(
            proxy,
            || (read()? == proxy).then_some(()),
            || format!("{:?}", read()),
        );
    };
    says("直连");
    home.kuai(&["proxy", "set", "http://127.0.0.1:1"]);
    says("http://127.0.0.1:1");
    home.kuai(&["proxy", "clear"]);
    says("直连");
}

#[test]
fn 改了代理_随_kuai_提供的插件跟着换() {
    let Some(home) = Home::shipped() else { return };
    let set = ["forge", "set", "git.invalid", "--forge", "gitlab"];
    home.kuai(&[&set[..], &["token=glpat-x"]].concat());
    let first = through(&home);
    home.fails(&["forge", "test", "git.invalid"]);
    until(&first, "CONNECT git.invalid:443");
    let second = through(&home);
    home.fails(&["forge", "test", "git.invalid"]);
    until(&second, "CONNECT git.invalid:443");
    home.kuai(&["proxy", "clear"]);
    home.fails(&["forge", "test", "git.invalid"]);
    std::thread::sleep(Duration::from_millis(300));
    let more = |proxy: &Server| {
        proxy
            .seen
            .try_iter()
            .any(|one| one.line.contains("git.invalid"))
    };
    assert!(!more(&first) && !more(&second), "清了还经代理");
}

/// 发话分几步（看屏幕、打字、回车、看收下没有），中间不换插件。
#[test]
fn 改代理时正在发的话照样送到_对话不断() {
    let Some(starts) = starts::Starts::new() else {
        return;
    };
    let home = &starts.home;
    let term = starts.open(&starts.command, "第一句");
    starts.heard(&term, "第一句");
    let proxies = [Server::new(|_| (502, Value::Null)), through(home)];
    let urls = proxies.each_ref().map(|one| one.url.clone());
    for turn in 0..6 {
        home.talking(&term, "idle");
        let text = format!("第 {turn} 次");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100 * turn));
                home.kuai(&["proxy", "set", &urls[turn as usize % 2]]);
            });
            home.kuai(&["session", "send", &term, &text]);
        });
        starts.heard(&term, &text);
    }
    assert!(home.log().contains("because the proxy changed"));
}

/// OpenCode 后台服务的替身：`serve` 是服务，`restart` 照配置另起一个。环境里的那两个变量写进登记的文件，给测试看。
const SERVICE: &str = r#"
const fs = require("node:fs"), path = require("node:path"), http = require("node:http");
const read = (name) => {
  try { return JSON.parse(fs.readFileSync(path.join(__dirname, name), "utf8")); } catch { return {}; }
};
const state = path.join(__dirname, ".local/state/opencode/service.json");
if (process.argv[2] === "restart") {
  process.kill(read(".local/state/opencode/service.json").pid);
  fs.rmSync(state);
  const env = { ...process.env, ...read(".config/opencode/service.json").env };
  const how = { env, detached: true, stdio: "ignore" };
  require("node:child_process").spawn(process.execPath, [__filename, "serve"], how).unref();
  setInterval(() => fs.existsSync(state) && process.exit(0), 20);
} else {
  const server = http.createServer(({ url }, res) => {
    const data = url.startsWith("/api/session/active") ? read("active.json") : [];
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify(url === "/api/info" ? { version: "1" } : { data }));
  });
  server.listen(0, "127.0.0.1", () => {
    const { pid, env } = process, { port } = server.address();
    const told = { id: `${pid}`, pid, password: "p", url: `http://127.0.0.1:${port}` };
    fs.mkdirSync(path.dirname(state), { recursive: true });
    fs.writeFileSync(state, JSON.stringify({ ...told, proxy: env.HTTPS_PROXY, kept: env.KEPT }));
  });
}
"#;

/// 在运行的替身服务；丢弃时结束它。
struct Service<'a>(&'a Home);

impl Service<'_> {
    fn told(&self) -> Option<Value> {
        let file = self.0.dir.join(".local/state/opencode/service.json");
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
    }
}

impl Drop for Service<'_> {
    fn drop(&mut self) {
        if let Some(told) = self.told() {
            let end = format!("process.kill({})", told["pid"]);
            let _ = Command::new("node").args(["-e", &end]).status();
        }
    }
}

#[test]
fn 共用的后台服务_代理写进它的配置_照原来的环境重新启动_干活时不动() {
    let Some(mut home) = Home::shipped() else {
        return;
    };
    home.env
        .push(("FR_KUAID_SERVICE_SYNC".into(), "200".into()));
    let script = home.write("service.js", SERVICE);
    let name = ["opencode", "opencode.cmd"][usize::from(cfg!(windows))];
    let program = home.write(name, "").replace('\\', "/");
    let config = |dir: &str| {
        let text = std::fs::read_to_string(home.dir.join(dir).join("opencode/service.json"));
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    };
    let mut serve = Command::new("node");
    serve.args([&script, "serve"]).env("KEPT", "1");
    for name in PROXY_VARS {
        serve.env_remove(name).env_remove(name.to_ascii_lowercase());
    }
    let mut serve = (serve.env("HOME", &home.dir).stdin(Stdio::null()))
        .spawn()
        .unwrap();
    let service = Service(&home);
    let first = home.wait("服务起来", || service.told());

    let add = |name: &str, command: &str| {
        home.kuai(&["preset", "add", "--name", name, "--command", command]);
    };
    add("one", &program);
    let proxy = "http://127.0.0.1:1";
    home.kuai(&["proxy", "set", proxy]);
    let now = home.wait("带着代理重新启动", || {
        service.told().filter(|now| now["proxy"] == proxy)
    });
    assert_eq!((&now["kept"], &first["kept"]), (&json!("1"), &json!("1")));
    assert_eq!(config(".config")["env"]["HTTPS_PROXY"], proxy);
    let _ = serve.wait();

    // 另一个账号：不和头一个抢端口
    let other = home.dir.join("two").to_string_lossy().replace('\\', "/");
    let dirs = format!("XDG_CONFIG_HOME={other} XDG_STATE_HOME={other}/state");
    add("two", &format!("{dirs} {program}"));
    home.wait("另一套有自己的端口", || {
        config("two")["port"].as_u64()
    });
    assert!(config(".config")["port"].is_null());

    home.write("active.json", r#"{"ses_1":{"type":"running"}}"#);
    home.kuai(&["proxy", "clear"]);
    home.wait("配置里去掉了", || {
        config(".config")["env"].is_null().then_some(())
    });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(service.told().unwrap()["pid"], now["pid"]);
}
