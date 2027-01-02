//! 运行环境：程序包在插件给的命令里运行，会话、对话、任务照样认得出，退出了请插件收拾。

use super::*;

/// 替身的运行环境：`box.js` 替着起里面的程序。请求记进主目录的 `asked.log`，一行一条；镜像写 `gone` 的包不成。主目录
/// 里有 `missing` 时起来就退出，有 `stuck` 时收拾不成。
const BOX: &str = r#"
const { fail, serve } = require("./kuai.js");
const fs = require("node:fs"), path = require("node:path");
const home = HOME;
const note = (what, ask) => fs.appendFileSync(path.join(home, "asked.log"), JSON.stringify({ what, ...ask }) + "\n");
serve({
  "runner.wrap": (ask) => {
    if (ask.values.image === "gone") throw fail("没有镜像 gone");
    note("wrap", ask);
    return { argv: ["node", path.join(__dirname, "box.js"), ask.key, ...ask.argv], env: { BOX: ask.key }, label: ask.values.image };
  },
  "runner.done": (ask) => {
    if (fs.existsSync(path.join(home, "stuck"))) throw fail("还没停下");
    note("done", ask);
  },
});
"#;

const INNER: &str = r#"
const { spawn } = require("node:child_process");
const [key, file, ...args] = process.argv.slice(2);
if (process.env.BOX !== key) process.exit(9);
if (require("node:fs").existsSync(HOME + "/missing")) {
  console.error("box: 下载不到镜像\n\nbox: 换一个再试");
  process.exit(125);
}
require("node:fs").writeFileSync(HOME + "/box.pid", String(process.pid));
const shell = file.endsWith(".cmd");
spawn(shell ? `"${file}"` : file, args, { stdio: "inherit", shell }).on("exit", (code) => process.exit(code ?? 1));
"#;

const MANIFEST: &str = r#"
protocol = 4
name = "box"
version = "1.0.0"
about = "替身的运行环境"
run = ["node", "main.js"]

[[runner]]
id = "box"
name = "盒子"

[[runner.field]]
id = "image"
label = "镜像"
required = true
"#;

fn add_box(home: &Home) {
    let dir = serde_json::to_string(&home.dir.to_string_lossy()).unwrap();
    home.write("box/plugin.toml", MANIFEST);
    home.write("box/main.js", &BOX.replace("HOME", &dir));
    home.write("box/box.js", &INNER.replace("HOME", &dir));
    let sdk = std::fs::read_to_string(repo("plugins/sdk/kuai.js")).unwrap();
    home.write("box/kuai.js", &sdk);
    let source = home.dir.join("box");
    home.kuai(&["plugin", "add", &source.to_string_lossy(), "-q"]);
    home.kuai(&["plugin", "enable", "box", "--yes"]);
}

/// 插件被问过的 `what`（`wrap`、`done`）。
fn asked(home: &Home, what: &str) -> Vec<Value> {
    let log = std::fs::read_to_string(home.dir.join("asked.log")).unwrap_or_default();
    (log.lines())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|one| one["what"] == what)
        .collect()
}

/// 等到包过的都收拾了，一共 `count` 次。
fn all_done(home: &Home, count: usize) {
    let keys = |what: &str| -> Vec<String> {
        let mut keys: Vec<_> = (asked(home, what).iter())
            .map(|one| one["key"].as_str().unwrap().to_string())
            .collect();
        keys.sort();
        keys
    };
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let (wrap, done) = (keys("wrap"), keys("done"));
        if done.len() == count && done == wrap {
            return;
        }
        assert!(Instant::now() < deadline, "包过 {wrap:?}，收拾了 {done:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn args(ask: &Value) -> Vec<&str> {
    let argv = ask["argv"].as_array().unwrap();
    argv.iter().map(|one| one.as_str().unwrap()).collect()
}

#[test]
fn 运行环境_会话_预设_休眠_归档后继续() {
    let Some(pi) = Pi::new() else { return };
    let (home, code) = (&pi.home, &pi.code);
    add_box(home);
    git(Path::new(code), &["init", "-q"]);
    assert_eq!(home.kuai(&["session", "runners", "-q"]), "box/box");

    // 包不成的写明为什么，终端不开
    let new = ["session", "new", "--cwd", code, "-q"];
    let new = |more: &[&str]| home.run(&[&new[..], more].concat());
    let fails = |more: &[&str]| {
        let (ok, out, err) = new(more);
        assert!(!ok, "{more:?} 应当失败：{out}");
        err
    };
    let inner = ["--", &pi.command];
    let refused = fails(&[&["--runner", "box"], &inner[..]].concat());
    assert!(refused.contains("镜像"), "{refused}");
    let refused = fails(&[&["--runner", "box image=gone"], &inner[..]].concat());
    assert!(refused.contains("没有镜像 gone"), "{refused}");
    let refused = fails(&["--runner", "box image=one"]);
    assert!(refused.contains("--preset"), "{refused}");
    let refused = fails(&["--runner", "other", "--", "x"]);
    assert!(refused.contains("other"), "{refused}");
    assert_eq!(home.kuai(&["session", "list", "-q"]), "");

    // 终端里：会话号由 kuaid 起，照它认出对话
    let picked = ["--runner", "box", "--with", "image=one"];
    let term = new(&[&picked[..], &inner[..]].concat()).1;
    let shown = home.talking(&term, "idle");
    let conversation = shown["talk"]["session"].as_str().unwrap().to_string();
    assert_eq!(shown["talk"]["agent"], "pi", "{shown}");
    assert_eq!(shown["start"]["runner"]["label"], "one", "{shown}");
    let wrap = &asked(home, "wrap")[0];
    assert_eq!(
        args(wrap)[1..],
        ["--session-id", conversation.as_str()],
        "{wrap}"
    );
    assert_eq!(
        (&wrap["cwd"], &wrap["tty"], &wrap["runner"]),
        (&json!(code), &json!(true), &json!("box"))
    );
    let mounts = wrap["mounts"].as_array().unwrap();
    let config = home.dir.join("pi-home");
    for (kind, path) in [("repo", Path::new(code)), ("config", &config)] {
        let here = |one: &&Value| Path::new(one["path"].as_str().unwrap()) == path;
        let found = mounts.iter().find(here);
        let found = found.unwrap_or_else(|| panic!("没有 {}：{wrap}", path.display()));
        assert_eq!(
            (&found["kind"], &found["mode"]),
            (&json!(kind), &json!("rw"))
        );
    }
    assert!(home.kuai(&["session", "show", &term]).contains("one"));
    pi.send(&term, "在里面说一句");
    pi.said(&term, "收到：在里面说一句");

    // 休眠：程序退出了就收拾；恢复时重新包，还是这个对话
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    all_done(home, 1);
    home.kuai(&["session", "wake", &term]);
    let shown = home.talking(&term, "idle");
    assert_eq!(shown["talk"]["session"], conversation.as_str(), "{shown}");
    let wrap = &asked(home, "wrap")[1];
    let ids = args(wrap).into_iter().filter(|arg| *arg == conversation);
    assert_eq!(ids.count(), 1, "{wrap}");
    pi.said(&term, "收到：在里面说一句");

    // 归档：收拾掉。接着它的照原来的运行环境
    home.archive(&term);
    all_done(home, 2);
    let resume = json!({ "resume": conversation });
    let next = pi.open("继续", resume);
    pi.send(&next, "还在吗");
    pi.said(&next, "收到：还在吗");
    pi.said(&next, "收到：在里面说一句");
    assert_eq!(asked(home, "wrap")[2]["values"], json!({ "image": "one" }));

    // 插件停用了：恢复不了，写明要哪个插件；启用以后可以
    home.talking(&next, "idle");
    home.kuai(&["session", "sleep", &next]);
    all_done(home, 3);
    home.kuai(&["plugin", "disable", "box"]);
    let refused = home.wait("恢复不了", || {
        home.run(&["session", "wake", &next]);
        let shown = home.json(&["session", "show", &next]);
        shown["slept"]["failed"].as_str().map(str::to_string)
    });
    assert!(refused.contains("需要插件「box」"), "{refused}");
    home.kuai(&["plugin", "enable", "box", "--yes"]);
    home.kuai(&["session", "wake", &next]);
    home.talking(&next, "idle");
    home.kuai(&["session", "close", &next, "--yes"]);
    all_done(home, 4);
}

/// 里面连不上常驻进程：要经 Kuai 的走这次启动专用的套接字，那里只答 MCP 那几样。
#[cfg(target_os = "linux")]
#[test]
fn 运行环境_经专用的套接字用_mcp_服务_别的做不了() {
    let Some(mut home) = Home::new() else { return };
    mcp::script(&home, "node");
    bin_first(&mut home);
    let one = starts::Starts::at(home);
    let home = &one.home;
    add_box(home);
    home.add("team-kit");
    let answer = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"inside","inputSchema":{"type":"object"}}]}}"#;
    let server = format!("cat >/dev/null & echo '{answer}'; echo \"$DB_TOKEN\" >&2; wait");
    let add = ["mcp", "add", "--name", "db", "--env", "DB_TOKEN=s3cret"];
    home.kuai(&[&add[..], &["sh", "-c", &server]].concat());

    let claude = mcp::script(home, &one.command);
    let new = ["session", "new", "--cwd", &one.code, "-q"];
    let boxed = ["--runner", "box image=one", "--", &claude];
    let term = home.kuai(&[&new[..], &boxed].concat());
    home.talking(&term, "idle");
    let made = mcp::config(home, &term);
    assert!(!made.to_string().contains("s3cret"), "{made}");
    let servers = made["mcpServers"].as_object().unwrap();
    assert_eq!(
        servers.keys().collect::<Vec<_>>(),
        ["db"],
        "插件目录里的命令在里面起不来：{made}"
    );
    let kuai = servers["db"]["command"].as_str().unwrap();
    let dir = Path::new(kuai).parent().unwrap();
    assert!(dir.join("kuai.sock").exists(), "{made}");

    // 里面什么都没有，只有带进去的目录
    let inside = |args: &[&str], sock: bool| {
        let mut command = Command::new(kuai);
        command.args(args).env_clear().env("KUAI_LANG", "zh-CN");
        command.env("PATH", std::env::var_os("PATH").unwrap());
        command.env("FR_KUAID_HOME", home.dir.join("empty"));
        if sock {
            command.env("KUAI_SOCK", dir.join("kuai.sock"));
        }
        let out = command.stdin(Stdio::null()).output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (text(&out.stdout), text(&out.stderr))
    };
    let run: Vec<&str> = (servers["db"]["args"].as_array().unwrap().iter())
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let (out, err) = inside(&run, false);
    assert!(
        out.contains("inside") && err.contains("s3cret"),
        "{out}\n{err}"
    );
    for other in [
        &["session", "list"][..],
        &["mcp", "list"],
        &["--host", "x", "session", "list"],
    ] {
        let (out, err) = inside(other, true);
        assert!(
            err.contains("运行环境中无法执行此操作"),
            "{other:?}：{out}\n{err}"
        );
    }

    // 重启以后在原处接着听；结束了收掉
    home.kuai(&["daemon", "restart"]);
    let again = || inside(&run, false).0.contains("inside").then_some(());
    home.wait("重启后接着听", again);
    home.kuai(&["session", "close", &term, "--yes"]);
    home.wait("目录收掉", || (!dir.exists()).then_some(()));
}

#[test]
fn 运行环境_预设选的_收拾不成的再来_常驻进程没了重启后补上() {
    let Some(pi) = Pi::new() else { return };
    let (home, code) = (&pi.home, &pi.code);
    add_box(home);
    // 拆不开的命令不让选
    let add = ["preset", "add", "--runner", "box image=one", "--name"];
    let refused = home.fails(&[&add[..], &["坏的", "--command", "pi | tee log"]].concat());
    assert!(refused.contains("命令含「|」"), "{refused}");
    home.kuai(&[&add[..], &["work", "--command", &pi.command]].concat());
    assert!(home.kuai(&["preset", "show", "work"]).contains("盒子"));

    let chat = ["session", "new", "--chat", "work", "--cwd", code, "-q"];
    let term = home.kuai(&chat);
    home.talking(&term, "idle");
    pi.send(&term, "第一句");
    pi.said(&term, "收到：第一句");
    // 这一次不用
    let plain = home.kuai(&[&chat[..], &["--runner", "-"]].concat());
    home.talking(&plain, "idle");
    assert_eq!(asked(home, "wrap").len(), 1);

    // 收拾不成：过一会儿再来
    home.write("stuck", "");
    home.kuai(&["session", "close", &term, "--yes"]);
    home.wait("没收拾成", || {
        home.log().contains("还没停下").then_some(())
    });
    std::fs::remove_file(home.dir.join("stuck")).unwrap();
    all_done(home, 1);

    // 常驻进程被结束：终端留得住的接回来，还是那个对话；里面的也没了的，重启以后补上
    let term = home.kuai(&chat);
    home.talking(&term, "idle");
    pi.send(&term, "第二句");
    pi.said(&term, "收到：第二句");
    let kill = || end(&home.json(&["status"])["pid"].to_string());
    assert!(kill());
    if cfg!(unix) {
        home.talking(&term, "idle");
        pi.said(&term, "收到：第二句");
        assert_eq!(asked(home, "done").len(), 1);
        assert!(kill());
    }
    end(&std::fs::read_to_string(home.dir.join("box.pid")).unwrap());
    home.wait("重启后补上", || {
        home.run(&["session", "list"]);
        (asked(home, "done").len() == 2).then_some(())
    });
    all_done(home, 2);
}

#[test]
fn 运行环境_对话没起来_写明原因_重新启动时重新包一次() {
    let Some(pi) = Pi::new() else { return };
    let (home, code) = (&pi.home, &pi.code);
    add_box(home);
    home.write("missing", "");
    home.kuai(&["preset", "add", "--name", "work", "--command", &pi.command]);
    let chat = ["session", "new", "--chat", "work", "--cwd", code, "-q"];
    let term = home.kuai(&[&chat[..], &["--runner", "box image=one", "第一句"]].concat());
    let failed = || {
        let shown = home.talking(&term, "failed");
        shown["talk"]["error"].as_str().unwrap().to_string()
    };
    let why = failed();
    assert!(why.starts_with("box: 下载不到镜像"), "{why}");
    assert!(why.ends_with("box: 换一个再试"), "{why}");

    // 每次另包一个，上一个收拾掉
    home.kuai(&["session", "restart", &term]);
    home.wait("又包了一次", || {
        (asked(home, "wrap").len() == 2).then_some(())
    });
    failed();
    std::fs::remove_file(home.dir.join("missing")).unwrap();
    home.kuai(&["session", "restart", &term]);
    home.talking(&term, "idle");
    pi.said(&term, "收到：第一句");
    assert_eq!(asked(home, "wrap").len(), 3);
    home.kuai(&["session", "close", &term, "--yes"]);
    all_done(home, 3);
}

/// 马上结束进程 `pid`，回它还在不在。
fn end(pid: &str) -> bool {
    let mut cmd = match cfg!(windows) {
        true => Command::new("taskkill"),
        false => Command::new("kill"),
    };
    cmd.args(if cfg!(windows) {
        ["/F", "/PID"].as_slice()
    } else {
        &["-9"]
    });
    let ended = cmd.arg(pid).output().unwrap().status.success();
    // 信号发出去了还没退干净的，连上去会被断开
    let there = || {
        let asked = Command::new("kill").args(["-0", pid]).output();
        cfg!(unix) && asked.is_ok_and(|told| told.status.success())
    };
    for _ in 0..50 {
        if !there() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ended
}

#[test]
fn 运行环境_定时任务() {
    let Some(pi) = Pi::new() else { return };
    let (home, code) = (&pi.home, &pi.code);
    add_box(home);
    let preset = ["preset", "add", "--name", "work", "--command", &pi.command];
    home.kuai(&[&preset[..], &["--runner", "box image=one"]].concat());
    let add = |name: &str, more: &[&str]| {
        let args = ["task", "add", "--name", name, "--repo", code];
        home.run(&[&args[..], more].concat())
    };
    // 照预设的
    let ai = ["--preset", "work", "--prompt", "跑一下测试"];
    assert!(add("照预设", &ai).0);
    let shown = home.kuai(&["task", "show", "照预设"]);
    assert!(shown.contains("盒子 · 镜像 one"), "{shown}");
    home.kuai(&["task", "run", "照预设"]);
    let term = home.wait("开终端", || {
        let runs = home.json(&["task", "runs"]);
        runs["items"][0]["term"].as_str().map(str::to_string)
    });
    home.talking(&term, "idle");
    pi.said(&term, "收到：跑一下测试");
    let runs = home.json(&["task", "runs"]);
    assert_eq!(runs["items"][0]["runner"]["label"], "one", "{runs}");
    home.kuai(&["session", "close", &term, "--yes"]);
    all_done(home, 1);

    // 命令类的：整条命令交给里面的 shell
    home.write("job.js", "console.log('做了'); process.exit(3);");
    let line = format!("command node {}", home.dir.join("job.js").display());
    let job = ["--job", &line, "--runner", "box image=two"];
    if cfg!(windows) {
        // 里面的是 Linux 的 `sh`
        return;
    }
    let (ok, _, err) = add("跑命令", &job);
    assert!(ok, "{err}");
    home.run(&["task", "run", "跑命令", "--wait", "--timeout", "60s"]);
    let runs = home.json(&["task", "runs"]);
    let run = &runs["items"][0];
    assert_eq!(
        (&run["exit"], &run["runner"]["label"]),
        (&json!(3), &json!("two")),
        "{run}"
    );
    let wrap = &asked(home, "wrap")[1];
    assert_eq!(args(wrap)[..2], ["sh", "-c"], "{wrap}");
    all_done(home, 2);
}

/// 替身的 `docker`：里面的程序就在这台电脑上运行，环境变量只有 `--env` 带进去的，主目录里的 `up-<容器名>` 是还在
/// 跑的容器。每次的参数在 `docker.log` 里一行一条；有 `docker.down` 时照它写的报错。
#[cfg(target_os = "linux")]
const FAKE_DOCKER: &str = r#"
const fs = require("node:fs"), path = require("node:path"), { spawn } = require("node:child_process");
const at = (name) => path.join(__dirname, "../../..", name);
const args = process.argv.slice(2);
fs.appendFileSync(at("docker.log"), JSON.stringify(args) + "\n");
const fails = (text, code = 1) => { console.error(text); process.exit(code); };
if (fs.existsSync(at("docker.down"))) fails(fs.readFileSync(at("docker.down"), "utf8"));
const last = args.at(-1);
const over = () => {
  if (!fs.existsSync(at(`up-${last}`))) fails(`Error response from daemon: No such container: ${last}`);
  fs.unlinkSync(at(`up-${last}`));
};
const run = () => {
  const from = args.findIndex((arg) => arg.startsWith("--entrypoint="));
  const [, entry] = args[from].split("="), rest = args.slice(from + 2);
  const [file, ...argv] = entry ? [entry, ...rest] : rest;
  const env = { PATH: process.env.PATH };
  for (const one of args.slice(0, from).filter((arg) => arg.startsWith("--env="))) {
    const [name, ...value] = one.slice(6).split("=");
    env[name] = value.length ? value.join("=") : process.env[name];
  }
  const name = args.find((arg) => arg.startsWith("--name="))?.slice(7);
  if (name) fs.writeFileSync(at(`up-${name}`), String(process.pid));
  spawn(file, argv, { stdio: "inherit", env })
    .on("error", (err) => fails(err.message, 127))
    .on("exit", (code) => { if (name) fs.rmSync(at(`up-${name}`), { force: true }); process.exit(code ?? 1); });
};
const all = {
  info: () => console.log(JSON.stringify({ SecurityOptions: ["name=seccomp,profile=builtin"] })),
  image: () => {
    if (args[1] === "ls") return console.log("tools:1\t120MB\nredis:8\t80MB");
    if (last !== "tools:1") fails(`Error response from daemon: No such image: ${last}`);
    console.log("sha256:1");
  },
  network: () => console.log("bridge\tbridge\nhost\thost"),
  stop: over,
  rm: over,
  run,
};
all[args[0]]();
"#;

#[cfg(target_os = "linux")]
#[test]
fn 运行环境_docker_runner() {
    let Some(mut pi) = Pi::new() else { return };
    fake_program(&mut pi.home, "docker", FAKE_DOCKER);
    let (home, code) = (&pi.home, &pi.code);
    git(Path::new(code), &["init", "-q"]);
    home.add("docker-runner");
    let options = ["plugin", "options", "docker-runner", "runner/docker"];
    let images = home.json(&[&options[..], &["image", "too"]].concat());
    assert_eq!(
        images["options"],
        json!([{ "value": "tools:1", "detail": "120MB" }])
    );
    let networks = home.json(&[&options[..], &["network"]].concat());
    assert_eq!(networks["options"][1]["value"], "host");

    let new = |image: &str, more: &[&str], command: &str| {
        let image = format!("image={image}");
        let args = ["session", "new", "--cwd", code, "-q", "--runner", "docker"];
        home.run(&[&args[..], &["--with", &image], more, &["--", command]].concat())
    };
    let refused = |image: &str, more: &[&str], command: &str, why: &str| {
        let (ok, _, err) = new(image, more, command);
        assert!(!ok && err.contains(why), "{err}");
    };
    // 起不来的都说得清
    let down = [
        (
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock.",
            "Docker 未运行",
        ),
        (
            "permission denied while trying to connect to the Docker daemon socket",
            "没有使用 Docker 的权限",
        ),
    ];
    for (said, why) in down {
        home.write("docker.down", said);
        refused("tools:1", &[], &pi.command, why);
    }
    std::fs::remove_file(home.dir.join("docker.down")).unwrap();
    refused("tools:1", &[], "nothere", "镜像 tools:1 中没有 nothere");
    let gone = ["--with", "mounts=/not/here:ro"];
    refused("tools:1", &gone, &pi.command, "/not/here 不存在");
    assert_eq!(home.kuai(&["session", "list", "-q"]), "");

    // 会话在里面：配置目录、仓库挂进去了，环境变量的值不在命令行里
    let up = || -> Vec<String> {
        (std::fs::read_dir(&home.dir).unwrap().flatten())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("up-"))
            .collect()
    };
    let more = ["--with", "memory=2g", "--with", "network=host"];
    let term = new("tools:1", &more, &pi.command).1;
    home.talking(&term, "idle");
    pi.send(&term, "在容器里");
    pi.said(&term, "收到：在容器里");
    assert_eq!(up().len(), 1);
    let log = std::fs::read_to_string(home.dir.join("docker.log")).unwrap();
    let run = (log.lines())
        .rfind(|line| line.contains("--name="))
        .unwrap();
    let run: Vec<String> = serde_json::from_str(run).unwrap();
    let config = home.dir.join("pi-home").to_string_lossy().into_owned();
    for one in [
        "--rm",
        "--tty",
        "--memory=2g",
        "--network=host",
        "--env=PI_CODING_AGENT_DIR",
        &format!("--workdir={code}"),
        &format!("type=bind,src={code},dst={code}"),
        &format!("type=bind,src={config},dst={config}"),
    ] {
        assert!(run.iter().any(|arg| arg == one), "没有 {one}：{run:?}");
    }

    // 关掉终端：docker 命令没了，容器还在，由插件停掉
    home.kuai(&["session", "close", &term, "--yes"]);
    home.wait("容器停了", || up().is_empty().then_some(()));

    // 常驻进程和 docker 命令都被结束：重启以后停掉
    let term = new("tools:1", &[], &pi.command).1;
    home.talking(&term, "idle");
    let docker = std::fs::read_to_string(home.dir.join(&up()[0])).unwrap();
    assert!(end(&home.json(&["status"])["pid"].to_string()));
    assert!(end(&docker));
    assert_eq!(up().len(), 1);
    home.wait("重启后停掉", || {
        home.run(&["session", "list"]);
        up().is_empty().then_some(())
    });
}
