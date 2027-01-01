//! 从「新建对话」开的对话，程序没起来：写明原因、留着第一句话，重新启动、人自己在终端里起来以后再交给它。程序是假的
//! Claude Code（kuaid 的 `native::fake`，不联网）。

use std::sync::atomic::AtomicBool;

use super::*;

/// 启动替身 `command` 的脚本，里面自己写着跳过确认，后面接上给它的参数。回脚本的路径。
pub(super) fn skipping(home: &Home, command: &str) -> String {
    const SKIP: &str = "--dangerously-skip-permissions";
    match cfg!(windows) {
        true => home.write("bin/yolo.cmd", &format!("@{command} {SKIP} %*\r\n")),
        false => {
            let script = home.write(
                "bin/yolo",
                &format!("#!/bin/sh\nexec {command} {SKIP} \"$@\"\n"),
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&script, mode).unwrap();
            }
            script
        }
    }
}

/// 装着假的 Claude Code。
pub(super) struct Starts {
    pub(super) home: Home,
    /// 启动它的命令
    pub(super) command: String,
    pub(super) code: String,
}

impl Starts {
    pub(super) fn new() -> Option<Starts> {
        Home::new().map(Starts::at)
    }

    pub(super) fn at(home: Home) -> Starts {
        let command = rules::claude(&home);
        let code = home.dir.join("code");
        std::fs::create_dir_all(&code).unwrap();
        Starts {
            command,
            code: code.to_string_lossy().into_owned(),
            home,
        }
    }

    /// 加一个运行 `command` 的预设，叫「替身」。
    fn preset(&self, command: &str) {
        // 配置目录另给：信任目录不写进用户自己的
        let config = self.home.dir.join("fake/config");
        let config = config.to_string_lossy();
        let add = ["preset", "add", "--name", "替身", "--program", "claude"];
        let home = ["--home", &*config, "--command", command];
        self.home.kuai(&[&add[..], &home[..]].concat());
    }

    /// 用运行 `command` 的预设开一个对话。
    pub(super) fn open(&self, command: &str, text: &str) -> String {
        self.preset(command);
        let new = ["session", "new", "--chat", "替身", "--cwd", &self.code];
        self.home.kuai(&[&new[..], &["-q", text]].concat())
    }

    /// 等到没起来，回写的原因。
    fn failed(&self, term: &str) -> String {
        let shown = self.home.talking(term, "failed");
        shown["talk"]["error"].as_str().unwrap_or_default().into()
    }

    /// 等到 `term` 里的程序收到了 `text`。
    pub(super) fn heard(&self, term: &str, text: &str) {
        let run = |args: &[&str]| self.home.run(args).1;
        self.home.wait_or(
            text,
            || {
                let said = run(&["session", "capture", term, "-n", "20"]);
                said.contains(&format!("收到：{text}")).then_some(())
            },
            || {
                let shown = run(&["session", "show", term, "--json"]);
                let screen = run(&["session", "capture", term, "--area", "screen"]);
                format!("{shown}\n{screen}")
            },
        );
    }

    /// `term` 里的对话停下来了，程序一共只收到过一句。
    fn heard_once(&self, term: &str) {
        self.home.talking(term, "idle");
        // 刚认出来时记录还没读到
        let read = || self.home.kuai(&["session", "capture", term, "-n", "20"]);
        let said = self.home.wait_or(
            "读到记录",
            || Some(read()).filter(|said| said.contains("收到：")),
            || self.home.kuai(&["session", "show", term, "--json"]),
        );
        assert_eq!(said.matches("收到：").count(), 1, "{said}");
    }
}

#[test]
fn 没装的程序_写明原因_自己在终端里起来的也交第一句话() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let term = starts.open("no-such-claude --x", "第一句");
    let watch = Events::new(home, &term);
    let why = starts.failed(&term);
    assert!(why.contains("no-such-claude"), "{why}");
    watch.info("status", "failed");
    let refused = home.fails(&["session", "send", &term, "第二句"]);
    assert!(refused.contains("重新启动"), "{refused}");

    // 再来一次还是没起来
    home.kuai(&["session", "restart", &term]);
    watch.info("status", "starting");
    watch.info("status", "failed");

    // 终端里正跑着别的：不输入，命令会变成给它的一句话
    let busy = if cfg!(windows) {
        "ping -n 60 127.0.0.1"
    } else {
        "sleep 60"
    };
    home.kuai(&["session", "send", &term, busy, "--enter"]);
    let running = |on: bool| {
        home.wait("程序在跑", || {
            let shown = home.json(&["session", "show", &term]);
            (shown["programs"].as_array().unwrap().is_empty() != on).then_some(())
        })
    };
    running(true);
    let refused = home.fails(&["session", "restart", &term]);
    assert!(refused.contains("正在运行"), "{refused}");
    home.kuai(&["session", "keys", &term, "Ctrl+C"]);
    running(false);

    // 自己在这个终端里换一条命令：对话还是这个，第一句话交给它，之后能接着说
    home.kuai(&["session", "send", &term, &starts.command, "--enter"]);
    starts.heard(&term, "第一句");
    watch.info("status", "idle");
    home.talking(&term, "idle");
    home.kuai(&["session", "send", &term, "第二句"]);
    starts.heard(&term, "第二句");
    let refused = home.fails(&["session", "restart", &term]);
    assert!(refused.contains("正在运行"), "{refused}");
}

/// 先画出提示符、再慢慢跑启动脚本的 shell（zsh 的即时提示符就是这样）：输入的命令过一阵才运行。
#[test]
fn shell_启动得慢_第一句话只交一遍_重新启动不再输入一遍() {
    let bash = match cfg!(windows) {
        true => r"C:\Program Files\Git\bin\bash.exe",
        false => "/bin/bash",
    };
    if !Path::new(bash).exists() {
        return eprintln!("没有 bash，跳过");
    }
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    // 先跑一个外部命令，再由 shell 自己忙着，直到放行：比「没起来」等得久。Linux 上开的是登录 shell，不读
    // `--rcfile`
    let go = home.dir.join("go").to_string_lossy().replace('\\', "/");
    let slow = format!(
        "printf '> '\nsleep 1\nwhile [ ! -e '{go}' ] && [ $SECONDS -lt 100 ]; do :; done\nPS1='$ '\n"
    );
    let rc = match cfg!(windows) {
        true => "slow.rc",
        false => ".bash_profile",
    };
    let rc = home.write(rc, &slow);
    let command = starts.command.replace('\\', "/");
    let open = json!({
        "agent": "claude", "command": command, "cwd": starts.code, "key": "慢",
        "shell": [bash, "--rcfile", rc.replace('\\', "/"), "-i"], "text": "第一句",
    });
    let term = home.api("chat.open", open)["id"]
        .as_str()
        .unwrap()
        .to_string();
    let watch = Events::new(home, &term);
    watch.info("status", "failed");
    // 上次输入的还没轮到：接着等它，不再输入一遍
    home.kuai(&["session", "restart", &term]);
    watch.info("status", "starting");
    home.write("go", "");
    starts.heard(&term, "第一句");
    home.talking(&term, "idle");
    home.kuai(&["session", "send", &term, "第二句"]);
    starts.heard(&term, "第二句");
    let said = home.kuai(&["session", "capture", &term, "-n", "20"]);
    assert_eq!(said.matches("收到：").count(), 2, "{said}");
}

/// 假的 Codex：先照样本画「信任这个目录吗」，按了回车换成输入框。收到的每一块记进 `heard.log`，一行一块。
const TRUSTS: &str = r#"
const fs = require("node:fs"), path = require("node:path");
const at = (name) => path.join(__dirname, name);
const screen = (name) => JSON.parse(fs.readFileSync(at(name), "utf8")).screen.lines.map((line) => line.text);
let [asking, said] = [true, ""];
const draw = () => {
  const rows = screen(asking ? "trust.json" : "idle.json");
  const input = asking ? -1 : rows.findIndex((row) => row.startsWith("›"));
  if (input >= 0) rows[input] = `› ${said}`;
  while (rows.length && !rows[rows.length - 1].trim()) rows.pop();
  const cursor = input < 0 ? "\x1b[?25l" : `\x1b[${input + 1};${3 + 2 * said.length}H\x1b[?25h`;
  process.stdout.write(`\x1b[?2004h\x1b[2J\x1b[H${rows.map((row) => row.trimEnd()).join("\r\n")}${cursor}`);
};
process.stdin.setRawMode(true);
process.stdin.on("data", (data) => {
  const text = data.toString("utf8");
  fs.appendFileSync(at("heard.log"), JSON.stringify(text) + "\n");
  if (asking) asking = !text.includes("\r");
  else if (text === "\r") said = "";
  else said += text.replace(/\x1b\[20[01]~/g, "");
  draw();
});
draw();
"#;

/// Codex 起来先问信不信任目录：第一句话不能粘进去，跟着的回车会替人选「信任」。人答完了再交。
#[test]
fn 停在信任目录的询问上_第一句话等人答完再交() {
    let Some(home) = Home::new() else { return };
    let node = (Command::new("node").args(["-p", "process.execPath"]))
        .output()
        .unwrap();
    let node = PathBuf::from(String::from_utf8(node.stdout).unwrap().trim());
    // 照进程的名字认：node 改名叫 codex
    let script = home.write("fake/trusts.js", TRUSTS);
    let exe = (home.dir.join("fake")).join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    link(&node, &exe);
    for (sample, name) in [("trust", "trust"), ("idle-status", "idle")] {
        let from = repo("plugins/builtin/codex/samples/0.179.0").join(format!("{sample}.json"));
        std::fs::copy(from, home.dir.join(format!("fake/{name}.json"))).unwrap();
    }
    let heard = || std::fs::read_to_string(home.dir.join("fake/heard.log")).unwrap_or_default();

    let command = format!("{} {script}", exe.display());
    let open = json!({
        "key": "信任", "cwd": home.dir, "cols": 120, "rows": 30,
        "launch": {
            "launch": { "command": command, "prompt": "paste" },
            "prompt": "改掉错别字",
        },
    });
    let mut opened = (home.command().args(["api", "term.open", &open.to_string()]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let screen = |term: &str| {
        let (_, text, _) = home.run(&["session", "capture", term, "--area", "screen"]);
        text
    };
    let term = home.wait("画出询问", || {
        let listed = home.json(&["session", "list"]);
        let term = listed["items"][0]["term"].as_str()?.to_string();
        screen(&term).contains("Trust this folder").then_some(term)
    });
    // 起来满 5 秒、屏幕静了 3 秒就会交：多等一阵
    std::thread::sleep(Duration::from_secs(14));
    assert_eq!(heard(), "");

    home.kuai(&["session", "keys", &term, "Enter"]);
    home.wait_or(
        "交第一句话",
        || (heard().lines().count() >= 3).then_some(()),
        || format!("{}\n{}", heard(), screen(&term)),
    );
    std::thread::sleep(Duration::from_secs(4));
    let paste = r#""\u001b[200~改掉错别字\u001b[201~""#;
    let got = heard();
    assert_eq!(
        got.lines().collect::<Vec<_>>(),
        [r#""\r""#, paste, r#""\r""#]
    );
    let _ = opened.kill();
    let _ = opened.wait();
}

/// npm 给 Git Bash 的包装脚本用 `exec` 起程序，中间那个进程随即退出，从 shell 往下找不到它。
#[cfg(windows)]
#[test]
fn git_bash_里经_npm_的包装脚本起来的_照样认得出() {
    let bash = r"C:\Program Files\Git\bin\bash.exe";
    if !Path::new(bash).exists() {
        return eprintln!("没有 Git Bash，跳过");
    }
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let command = starts.command.replace('\\', "/");
    let npm = home.write("npm/claude", &format!("#!/bin/sh\nexec {command} \"$@\"\n"));
    let open = json!({
        "agent": "claude", "command": format!("'{}'", npm.replace('\\', "/")), "cwd": starts.code,
        "key": "npm", "shell": [bash, "--login", "-i"], "text": "第一句",
    });
    let term = home.api("chat.open", open)["id"]
        .as_str()
        .unwrap()
        .to_string();
    starts.heard(&term, "第一句");
    home.talking(&term, "idle");
    assert_eq!(
        home.json(&["session", "show", &term])["programs"],
        json!(["claude"])
    );
    home.kuai(&["session", "send", &term, "第二句"]);
    starts.heard(&term, "第二句");
}

/// OpenCode 答启动计划时就在它的服务里建好会话：要建在新开的工作树里，不是仓库里。
#[test]
fn 新开工作树的对话_启动计划照工作树的目录问_问不成的删掉工作树() {
    let Some(mut home) = Home::new() else { return };
    let refuse = Arc::new(AtomicBool::new(false));
    let refused = refuse.clone();
    let server = Server::new(move |asked| match asked.line.as_str() {
        "POST /api/session" if refused.load(Ordering::SeqCst) => {
            (500, json!({ "message": "坏了" }))
        }
        _ => (200, json!({ "version": "2.4.0", "data": {} })),
    });
    let state = home.dir.join("xdg-state");
    let service = json!({ "url": server.url, "password": "x" });
    home.write("xdg-state/opencode/service.json", &service.to_string());
    let state = state.to_string_lossy().into_owned();
    home.env.push(("XDG_STATE_HOME".into(), state));

    let code = home.dir.join("code");
    std::fs::create_dir_all(&code).unwrap();
    git(&code, &["init", "-q", "-b", "main"]);
    git(&code, &["commit", "-q", "--allow-empty", "-m", "头一个"]);
    let trees = || {
        let list = git(&code, &["worktree", "list", "--porcelain"]);
        let paths = list
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "));
        paths
            .map(|path| path.replace('\\', "/"))
            .collect::<Vec<_>>()
    };
    let open = |branch: &str| {
        json!({
            "agent": "opencode", "command": "no-such-opencode", "cwd": code, "key": branch,
            "text": "第一句", "worktree": { "branch": branch },
        })
    };
    let asked_in = || loop {
        let asked = server.next("建会话");
        if asked.line == "POST /api/session" {
            let directory = asked.body["location"]["directory"].as_str().unwrap();
            break directory.replace('\\', "/");
        }
    };
    home.api("chat.open", open("one"));
    let made = trees();
    assert_eq!(made.len(), 2, "{made:?}");
    assert!(asked_in().eq_ignore_ascii_case(&made[1]), "{made:?}");

    // 问不成的：刚建的工作树、分支都删掉
    refuse.store(true, Ordering::SeqCst);
    let ask = open("two").to_string();
    let said = home.fails(&["api", "chat.open", &ask]);
    assert!(said.contains("坏了"), "{said}");
    assert!(asked_in().contains("two"));
    assert_eq!(trees(), made);
    assert_eq!(git(&code, &["branch", "--list", "two"]), "");
}

/// 对话在 OpenCode 共用的后台服务里：选了以 `--standalone` 启动的也不加，加了就连不上对话，一直停在「正在启动」。
#[test]
fn 选了以_standalone_启动_opencode_的对话不加_终端里的照旧() {
    let Some(mut home) = Home::new() else { return };
    let server = Server::new(|_| (200, json!({ "version": "2.4.0", "data": {} })));
    let state = home.dir.join("xdg-state").to_string_lossy().into_owned();
    let service = json!({ "url": server.url, "password": "x" });
    home.write("xdg-state/opencode/service.json", &service.to_string());
    home.env.push(("XDG_STATE_HOME".into(), state));
    let file = home.dir.join("argv");
    let tell = r#"const at = require("node:path").join(__dirname, "../../../argv");
require("node:fs").appendFileSync(at, `${process.argv.slice(2).join(" ")}\n`);"#;
    let command = fake_program(&mut home, "opencode", tell);
    home.kuai(&["proxy", "set", &server.url]);
    home.kuai(&["proxy", "opencode", "yes"]);
    let started = |at: usize| {
        home.wait("启动了", || {
            let all = std::fs::read_to_string(&file).ok()?;
            all.lines().nth(at).map(str::to_string)
        })
    };
    let cwd = home.dir.to_string_lossy();
    let open = json!({
        "agent": "opencode", "command": command, "cwd": cwd, "key": "对话", "text": "第一句",
    });
    home.api("chat.open", open);
    let chat = started(0);
    assert!(
        chat.contains("--session ses") && !chat.contains("--standalone"),
        "{chat}"
    );
    home.kuai(&["session", "new", "-q", "--cwd", &cwd, "--", &command]);
    assert!(started(1).contains("--standalone"));
}

#[test]
fn 等代理时取消_第一句话留着_重新启动后接着等() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let closed = listener();
    let proxy = closed.local_addr().unwrap().to_string();
    drop(closed);
    home.kuai(&["proxy", "set", &format!("http://{proxy}")]);

    let term = starts.open(&starts.command, "第一句");
    let watch = Events::new(home, &term);
    let waits = |on: bool| {
        watch.until("等代理", |event| {
            let info = match event["ev"].as_str() {
                Some("snapshot") => &event["info"],
                _ => event,
            };
            info["status"] == "starting" && (info["wait"]["proxy"] == proxy) == on
        });
    };
    waits(true);
    home.api("session.cancel_launch", json!({ "id": term }));
    let why = starts.failed(&term);
    assert!(why.contains("代理"), "{why}");
    watch.info("status", "failed");
    // 还是从这个预设开的：能重新启动
    let shown = home.json(&["session", "show", &term]);
    assert_eq!(shown["start"]["name"], "替身", "{shown}");

    home.kuai(&["session", "restart", &term]);
    waits(true);
    let ready = TcpListener::bind(&proxy).unwrap();
    starts.heard(&term, "第一句");
    drop(ready);
}

/// 恢复到一半换程序：先作罢，新程序接着来。原来会一直停在换程序前。
#[test]
fn 恢复时在等代理_写着在等能取消_更新后接着恢复_输入的字还在() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let term = starts.open(&starts.command, "第一句");
    starts.heard(&term, "第一句");
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    let closed = listener();
    let proxy = closed.local_addr().unwrap().to_string();
    drop(closed);
    home.kuai(&["proxy", "set", &format!("http://{proxy}")]);
    let waits = |typed: &str| {
        home.wait("恢复时等代理", || {
            let shown = home.json(&["session", "show", &term]);
            let on = shown["wait"]["proxy"] == proxy && shown["slept"]["waking"] == true;
            (on && shown["slept"]["typed"].as_str().unwrap_or_default() == typed).then_some(())
        });
    };

    home.api("term.wake", json!({ "id": term }));
    waits("");
    home.api("session.cancel_launch", json!({ "id": term }));
    home.wait("取消了", || {
        let shown = home.json(&["session", "show", &term]);
        (shown["slept"]["failed"] == "已取消").then_some(())
    });

    let said = json!({ "term": term, "text": "第二句", "enter": true });
    home.api("term.send", said);
    waits("第二句");
    home.kuai(&["daemon", "restart", "--yes"]);
    waits("第二句");
    let ready = TcpListener::bind(&proxy).unwrap();
    starts.heard(&term, "第二句");
    drop(ready);
}

/// `session new --preset`：预设运行的是 AI 程序的可以带第一句话，别的不行。
#[test]
fn 以预设新建终端_能带首条消息() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let add = ["preset", "add", "--name"];
    home.kuai(&[&add[..], &["替身", "--command", &starts.command]].concat());
    home.kuai(&[&add[..], &["列目录", "--command", "git status"]].concat());
    let new = ["session", "new", "-q", "--cwd", &starts.code, "--preset"];
    let term = home.kuai(&[&new[..], &["替身", "第一行\n第二行"]].concat());
    starts.heard(&term, "第一行\n第二行");
    let refused = home.fails(&[&new[..], &["列目录", "看一下"]].concat());
    assert!(refused.contains("运行的不是 AI 程序"), "{refused}");
}

/// 开场的画面上一直有动画（节日的雪花）：首条消息、任务的提示词、休眠时输入的话照样马上交，对话里也发得出去。原来等
/// 整个画面静下来，等满一分半才交。
#[test]
fn 开场一直有动画_话也马上交() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    std::fs::write(home.dir.join("fake/config/snow"), "").unwrap();
    let soon = |what: &str, from: Instant| {
        let took = from.elapsed();
        assert!(took < Duration::from_secs(40), "{what}：{took:?}");
    };

    // 对话
    let from = Instant::now();
    let chat = starts.open(&starts.command, "第一句");
    starts.heard(&chat, "第一句");
    soon("新建对话的首条消息", from);
    home.talking(&chat, "idle");

    // 开成终端的，消息要粘贴
    let from = Instant::now();
    let new = ["session", "new", "-q", "--cwd", &starts.code, "--preset"];
    let term = home.kuai(&[&new[..], &["替身", "第一行\n第二行"]].concat());
    starts.heard(&term, "第一行\n第二行");
    soon("新建终端的首条消息", from);
    home.talking(&term, "idle");

    // 休眠时输入的
    home.kuai(&["session", "sleep", &term]);
    let from = Instant::now();
    let said = json!({ "term": term, "text": "第二句", "enter": true });
    home.api("term.send", said);
    starts.heard(&term, "第二句");
    soon("休眠时输入的话", from);

    // 定时任务
    let from = Instant::now();
    let add = ["task", "add", "--name", "下雪", "--repo", &starts.code];
    let more = ["--preset", "替身", "--prompt", "做事\n再做一件"];
    home.kuai(&[&add[..], &more].concat());
    let run = home.kuai(&["task", "run", "下雪", "-q"]);
    let term = home.wait("任务开了终端", || {
        let runs = home.json(&["task", "runs"]);
        let run = (runs["items"].as_array()?.iter()).find(|one| one["id"] == run.as_str())?;
        run["term"].as_str().map(String::from)
    });
    starts.heard(&term, "做事\n再做一件");
    soon("任务的提示词", from);

    // 开着没说过话的：对话里发得出去
    let term = home.kuai(&[&new[..], &["替身"]].concat());
    home.talking(&term, "idle");
    let from = Instant::now();
    home.api("chat.send", json!({ "id": term, "text": "对话里说的" }));
    starts.heard(&term, "对话里说的");
    soon("对话里发的", from);
}

/// 开成终端的首条消息附着图：各端把路径接在话后面，一行一个。和话一起贴的程序不认，要一张张单独贴。
#[test]
fn 新建终端的首条消息附的图_程序收到的是图() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let picture = |name: &str| {
        let path = home.dir.join(name);
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
        path.to_string_lossy().into_owned()
    };
    starts.preset(&starts.command);
    let paths = [picture("a b.png"), picture("c.png")].join("\n");
    let new = ["session", "new", "-q", "--cwd", &starts.code, "--preset"];
    let open = |text: &str| home.kuai(&[&new[..], &["替身", text]].concat());
    let term = open(&format!("看这两张\n第二行\n\n{paths}"));
    starts.heard(&term, "看这两张\n第二行 [Image #1] [Image #2]");
    starts.heard_once(&term);
    // 只有图；程序不认的留成路径
    let term = open(&paths);
    starts.heard(&term, "[Image #1] [Image #2]");
    std::fs::write(home.dir.join("fake/config/blind"), "").unwrap();
    let term = open(&format!("看图\n\n{paths}"));
    starts.heard(&term, &format!("看图 {}", paths.replace('\n', " ")));
}

/// 恢复以后程序停在要人答的框上（要登录、问信不信任目录、恢复前问要不要压缩）：马上换上去给人看，休眠时输入的话等人
/// 答完再交。原来等满一分半才换上去，话也丢了；认不出是框的，跟着的回车替人选了默认那一项。
#[test]
fn 恢复时停在要人答的框上_马上给人看_输入的话等人答完再交() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let term = starts.open(&starts.command, "第一句");
    starts.heard(&term, "第一句");
    home.talking(&term, "idle");
    let screen = || home.kuai(&["session", "capture", &term, "--area", "screen"]);
    let woken = |what: &str| {
        let from = Instant::now();
        home.wait(what, || {
            let shown = home.json(&["session", "show", &term]);
            (shown["slept"].is_null()).then_some(())
        });
        from.elapsed()
    };

    home.kuai(&["session", "sleep", &term]);
    let boxed = home.dir.join("fake/config/boxed");
    std::fs::write(&boxed, "").unwrap();
    let said = json!({ "term": term, "text": "第二句", "enter": true });
    home.api("term.send", said);
    let took = woken("停在框上就换上去");
    assert!(took < Duration::from_secs(30), "{took:?}");
    std::fs::remove_file(&boxed).unwrap();
    // 不替人选
    std::thread::sleep(Duration::from_secs(6));
    let shown = screen();
    assert!(shown.contains("Select model"), "{shown}");
    assert!(!shown.contains("第二句"), "{shown}");
    home.kuai(&["session", "keys", &term, "Esc"]);
    starts.heard(&term, "第二句");
    home.talking(&term, "idle");

    // 答完自己接着打了别的：前面那句不再插进来
    home.kuai(&["session", "sleep", &term]);
    std::fs::write(&boxed, "").unwrap();
    let said = json!({ "term": term, "text": "第三句", "enter": true });
    home.api("term.send", said);
    woken("又停在框上");
    std::fs::remove_file(&boxed).unwrap();
    home.kuai(&["session", "keys", &term, "Esc"]);
    std::thread::sleep(Duration::from_millis(1200));
    home.kuai(&[
        "session",
        "send",
        &term,
        "--no-paste",
        "--enter",
        "自己打的",
    ]);
    starts.heard(&term, "自己打的");
    std::thread::sleep(Duration::from_secs(12));
    let said = home.kuai(&["session", "capture", &term, "-n", "20"]);
    assert!(!said.contains("第三句"), "{said}");
}

#[test]
fn 权限模式_没选的用完全访问_预设写着的照预设_选了别的换掉() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let config = home.dir.join("fake/config");
    let config = config.to_string_lossy();
    // 预设的命令后面写着 `own`，新建时选了 `pick`：报的是哪种、启动的命令里那几个参数
    let open = |name: &str, own: &str, pick: &[&str]| -> (String, String) {
        let command = format!("{} {own}", starts.command);
        let add = ["preset", "add", "--name", name, "--program", "claude"];
        let more = ["--home", &*config, "--command", command.trim()];
        home.kuai(&[&add[..], &more[..]].concat());
        let new = ["session", "new", "--chat", name, "--cwd", &starts.code];
        let term = home.kuai(&[&new[..], pick, &["-q", "你好"]].concat());
        home.talking(&term, "idle");
        let shown = home.json(&["session", "show", &term]);
        let line = shown["start"]["command"].as_str().unwrap().to_string();
        let words: Vec<&str> = line.split_whitespace().collect();
        let from = words
            .iter()
            .position(|word| *word == "fake-claude")
            .unwrap()
            + 3;
        (term, words[from..].join(" "))
    };
    const SKIP: &str = "--dangerously-skip-permissions";

    let (term, args) = open("没写的", "", &[]);
    Events::new(home, &term).info("mode", "full");
    assert_eq!(args, SKIP);

    let (term, args) = open("写着只读", "--permission-mode plan", &[]);
    Events::new(home, &term).info("mode", "plan");
    assert_eq!(args, "--permission-mode plan");

    // 两条都写着时 Claude Code 只认跳过确认的那条：选了别的就不能再留着
    let (term, args) = open("写着跳过", SKIP, &["--mode", "edits"]);
    Events::new(home, &term).info("mode", "edits");
    assert_eq!(args, "--permission-mode acceptEdits");
}

/// 加上预设「脚本」：命令是启动替身的脚本，里面自己写着跳过确认。
fn scripted(starts: &Starts) {
    let home = &starts.home;
    let script = skipping(home, &starts.command);
    let config = home.dir.join("fake/config");
    // 命令里看不出是替身：能选什么照样问它
    std::fs::write(config.join("usage.json"), "{}").unwrap();
    let add = ["preset", "add", "--name", "脚本", "--program", "claude"];
    let more = ["--home", &*config.to_string_lossy(), "--command", &script];
    home.kuai(&[&add[..], &more[..]].concat());
}

/// 选的权限模式不算数的（见 [`scripted`]）：换得过去的换好再发，换不过去的不发、写明原因。
#[test]
fn 脚本里写着跳过确认_选的权限模式没生效就不发第一句话() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    scripted(&starts);
    let open = |mode: &str, text: &str| -> String {
        let new = ["session", "new", "--chat", "脚本", "--mode", mode];
        home.kuai(&[&new[..], &["--cwd", &starts.code, "-q", text]].concat())
    };

    let term = open("edits", "改一下");
    starts.heard(&term, "改一下");
    Events::new(home, &term).info("mode", "edits");

    // 以「完全访问」启动的，「规划」里也不问：换过去也没用
    let term = open("plan", "想一想");
    let shown = home.talking(&term, "unsent");
    let why = shown["talk"]["error"].as_str().unwrap();
    assert!(
        why.contains("以「完全访问」启动，所选的「规划」未生效"),
        "{why}"
    );
    Events::new(home, &term).info("mode", "full");
    let seen = home.kuai(&["session", "capture", &term, "--area", "screen"]);
    assert!(!seen.contains("想一想"), "{seen}");
    // 换了新程序还记得说过了；看过原因再点「重新发送」的照发
    home.kuai(&["daemon", "restart", "--yes"]);
    home.talking(&term, "unsent");
    home.kuai(&["session", "restart", &term]);
    starts.heard(&term, "想一想");
    starts.heard_once(&term);
}

/// 没写第一句话的，头一次在对话里发话时核对；休眠前换过的，恢复后换回去，换不回去的不替人按回车。
#[test]
fn 脚本里写着跳过确认_头一次发话核对_恢复后换回休眠前的() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    scripted(&starts);
    let open = |mode: &str, more: &[&str]| -> String {
        let new = ["session", "new", "--chat", "脚本", "--mode", mode];
        home.kuai(&[&new[..], &["--cwd", &starts.code, "-q"], more].concat())
    };
    let term = open("plan", &[]);
    home.talking(&term, "idle");
    let why = home.fails(&["session", "send", &term, "想一想"]);
    assert!(why.contains("所选的「规划」未生效"), "{why}");
    home.kuai(&["session", "send", &term, "想一想"]);
    starts.heard(&term, "想一想");
    starts.heard_once(&term);

    let term = open("edits", &["改一下"]);
    starts.heard(&term, "改一下");
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    let say = |text: &str| {
        home.api(
            "term.send",
            json!({ "term": term, "text": text, "enter": true }),
        )
    };
    say("第二句");
    starts.heard(&term, "第二句");
    Events::new(home, &term).info("mode", "edits");

    // 刚恢复好、还没核对就自己在终端里换过的，照换过的发，不替人换回去
    home.kuai(&["session", "sleep", &term]);
    home.kuai(&["session", "wake", &term]);
    let shown = || home.json(&["session", "show", &term]);
    home.wait("恢复好", || shown()["slept"].is_null().then_some(()));
    let screen = || home.kuai(&["session", "capture", &term, "--area", "screen"]);
    let turn = || {
        let was = screen();
        home.kuai(&["session", "keys", &term, "Shift+Tab"]);
        // 它也正在换的话，可能转了一圈回到原样
        let until = Instant::now() + Duration::from_secs(2);
        while screen() == was && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let auto = || screen().contains("auto mode on");
    turn();
    // 正好碰上它在换的，换到停得住为止
    while !auto() || (std::thread::sleep(Duration::from_secs(1)), !auto()).1 {
        turn();
    }
    home.talking(&term, "idle");
    std::thread::sleep(Duration::from_secs(2));
    home.kuai(&["session", "send", &term, "照旧"]);
    starts.heard(&term, "照旧");
    Events::new(home, &term).info("mode", "auto");
    assert!(auto(), "{}", screen());

    home.talking(&term, "idle");
    home.api("chat.set", json!({ "id": term, "mode": "plan" }));
    Events::new(home, &term).info("mode", "plan");
    home.kuai(&["session", "sleep", &term]);
    say("第三句");
    home.wait_or(
        "字放进了输入框",
        || screen().contains("❯ 第三句").then_some(()),
        screen,
    );
    std::thread::sleep(Duration::from_secs(3));
    Events::new(home, &term).info("mode", "full");
    let said = home.kuai(&["session", "capture", &term, "-n", "20"]);
    assert!(!said.contains("第三句"), "{said}");
}

/// 第一句话比一条命令、一个环境变量放得下的还长：不放进去，程序起来以后再交给它。
#[test]
fn 第一句话很长_开得了_整句都交给程序() {
    let bash = match cfg!(windows) {
        true => r"C:\Program Files\Git\bin\bash.exe",
        false => "/bin/bash",
    };
    if !Path::new(bash).exists() {
        return eprintln!("没有 bash，跳过");
    }
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let text = format!("第一句{}", "长".repeat(45_000));
    let open = json!({
        "agent": "claude", "command": starts.command.replace('\\', "/"), "cwd": starts.code,
        "key": "长", "shell": [bash, "-i"], "text": text,
    });
    let (ok, out, err) = home.typed(&["api", "chat.open", "-"], &open.to_string());
    assert!(ok, "{err}");
    let made: Value = serde_json::from_str(&out).unwrap();
    let term = made["id"].as_str().unwrap();
    starts.heard(term, &text);
}

/// 占的格子和字数对不上的几种字：叠在别的字上的（变体选择符、连接符、分开写的声调和浊点、泰文印地文的元音），宽的表情。
const MARKED: &str = "看 ⚠️ ❤️ 1️⃣ ✅ 👨‍👩‍👧 cafe\u{301} か\u{3099} ที่นี่ हिन्दी 再说";

#[test]
fn 带附加字符的话_新建时和对话里都发得出去() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    // 有引号、有几行的由常驻进程拿着，停在输入框上再交
    let first = format!("\"第一句\" {MARKED}\n第二行 ⚠️");
    let term = starts.open(&starts.command, &first);
    starts.heard(&term, "\"第一句\"");
    home.talking(&term, "idle");
    home.kuai(&["session", "send", &term, MARKED]);
    starts.heard(&term, MARKED);
}

#[test]
fn 附的图真的附给程序_程序不认的留成路径() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let config = home.dir.join("fake/config");
    let picture = |nth: u8| [b"\x89PNG\r\n\x1a\n", &[nth; 9][..]].concat();
    let images = |all: &[u8]| -> Vec<Value> {
        (all.iter())
            .map(|&nth| {
                let data = fr_core::b64::encode(&picture(nth));
                json!({ "name": format!("图 {nth}.png"), "mime": "image/png", "data": data })
            })
            .collect()
    };
    // 每句：程序收到的（图在 `content` 里，路径留在字里），对话里的字和图
    let mut term = String::new();
    let mut said = 0;
    let mut check = |term: &str, text: &str, all: &[u8], given: usize| {
        said += 1;
        home.talking(term, "idle");
        let users = home.wait_or(
            "对话里有这句",
            || {
                let ask = json!({ "id": term, "before": 1000, "limit": 100 });
                let page = home.api("chat.history", ask);
                let users: Vec<Value> = (page["items"].as_array().unwrap().iter())
                    .filter(|item| item["kind"] == "user")
                    .cloned()
                    .collect();
                (users.len() == said).then_some(users)
            },
            || home.kuai(&["session", "capture", term, "--area", "screen"]),
        );
        let last = users.last().unwrap();
        assert_eq!(last["text"], *text, "{last}");
        let shown = last["images"].as_array().cloned().unwrap_or_default();
        let to = home.dir.join("back.png");
        let got: Vec<Vec<u8>> = (shown.iter())
            .map(|image| {
                let ask = json!({ "id": term, "image": image["id"] }).to_string();
                home.kuai(&["api", "chat.image", &ask, "--output", &to.to_string_lossy()]);
                let bytes = std::fs::read(&to).unwrap();
                std::fs::remove_file(&to).unwrap();
                bytes
            })
            .collect();
        assert_eq!(got, all.iter().map(|&nth| picture(nth)).collect::<Vec<_>>());
        let records = std::fs::read_dir(config.join("projects")).unwrap();
        let record = records.flatten().find_map(|dir| {
            let files = std::fs::read_dir(dir.path()).ok()?;
            files.flatten().next().map(|file| file.path())
        });
        let record = std::fs::read_to_string(record.unwrap()).unwrap();
        let heard = (record.lines().rev())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|line| line["type"] == "user")
            .unwrap();
        let parts = heard["message"]["content"].as_array().map_or(0, Vec::len);
        assert_eq!(parts.saturating_sub(1), given, "{heard}");
    };
    // 首条消息就带着图
    let ask = json!({ "agent": "claude", "command": starts.command, "key": "图", "cwd": starts.code,
        "text": "首条\n第二行", "images": images(&[1, 2]) });
    term.push_str(home.api("chat.open", ask)["id"].as_str().unwrap());
    check(&term, "首条\n第二行", &[1, 2], 2);
    let send = |text: &str, all: &[u8]| {
        let ask = json!({ "id": term, "text": text, "images": images(all) });
        home.api("chat.send", ask);
    };
    send("看这张", &[3]);
    check(&term, "看这张", &[3], 1);
    send("", &[4, 5]);
    check(&term, "", &[4, 5], 2);
    // 自己写的记号还是字；整句就是一个图片路径的，程序自己换成附件
    send("[Image #9] 是什么", &[6]);
    check(&term, "[Image #9] 是什么", &[6], 1);
    let mine = home.dir.join("mine.png");
    std::fs::write(&mine, picture(7)).unwrap();
    send(&mine.to_string_lossy(), &[]);
    check(&term, "", &[7], 1);
    // 程序不认的：路径留成字，对话里照样是图
    std::fs::write(config.join("blind"), "").unwrap();
    send("看这两张", &[8, 9]);
    check(&term, "看这两张", &[8, 9], 0);
    send("", &[10, 11]);
    check(&term, "", &[10, 11], 0);
}

#[test]
fn 第一句话没交成_写明原因留着_换新程序后还在_重新发送() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let config = home.dir.join("fake/config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("garble"), "").unwrap();
    // 写不进命令、要替人输入的：Windows 上带引号的就是，别处只有很长的
    let text = match cfg!(windows) {
        true => "\"第一句\"".to_string(),
        false => "第一句".repeat(2_300),
    };
    let term = starts.open(&starts.command, &text);
    let watch = Events::new(home, &term);
    let shown = home.talking(&term, "unsent");
    let why = shown["talk"]["error"].as_str().unwrap().to_string();
    assert!(why.contains("未能确认内容已输入"), "{why}");
    watch.info("status", "unsent");
    // 后来的订阅看得到留着的话和原因
    let held = || {
        let unsent =
            |event: &Value| event["ev"] == "snapshot" && event["info"]["status"] == "unsent";
        let info = Events::new(home, &term).until("没交成", unsent)["info"].take();
        assert_eq!(info["queued"][0]["text"], *text, "{info}");
        assert_eq!(info["error"], *why, "{info}");
    };
    held();
    // 留着没交的话，不休眠
    home.fails(&["session", "sleep", &term]);

    home.kuai(&["daemon", "restart", "--yes"]);
    home.talking(&term, "unsent");
    held();

    std::fs::remove_file(config.join("garble")).unwrap();
    home.kuai(&["session", "restart", &term]);
    starts.heard(&term, &text);
    starts.heard_once(&term);
    let refused = home.fails(&["session", "restart", &term]);
    assert!(refused.contains("正在运行"), "{refused}");
}

/// 首条消息由 kuaid 拿着，命令行只等：输出这一轮的回复，转交的前面加了一段也认得出。
#[test]
fn 命令行新开对话等回复_转交的也认得出首条消息() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    starts.preset(&starts.command);
    let wait = ["--wait", "--timeout", "60s"];
    let new = ["session", "new", "--chat", "替身", "--cwd", &starts.code];
    let said = home.kuai(&[&new[..], &["第一句\n分两行"], &wait].concat());
    assert!(said.contains("收到：第一句"), "{said}");
    let term = home.json(&["session", "list"])["items"][0]["term"].clone();
    let from = ["--from", term.as_str().unwrap(), "接着做"];
    let said = home.kuai(&[&new[..], &from, &wait].concat());
    assert!(said.contains("接着做"), "{said}");
    assert!(!said.contains("收到：第一句"), "{said}");
}

#[test]
fn 休眠的对话_照样发话等回复_读记录_权限模式不变() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let term = starts.open(
        &format!("{} --dangerously-skip-permissions", starts.command),
        "第一句",
    );
    starts.heard(&term, "第一句");
    home.talking(&term, "idle");
    home.api("chat.set", json!({ "id": term, "mode": "plan" }));
    Events::new(home, &term).info("mode", "plan");

    home.kuai(&["session", "sleep", &term]);
    let chats = home.json(&["session", "list", "--kind", "chat"]);
    assert_eq!(chats["items"][0]["term"], *term, "{chats}");
    // 休眠着：读程序存的记录
    let said = home.kuai(&["session", "capture", &term]);
    assert!(said.contains("收到：第一句"), "{said}");

    let wait = ["--wait", "--timeout", "60s"];
    let said = home.kuai(&[&["session", "send", &term, "第二句\n分两行"], &wait[..]].concat());
    assert!(said.contains("收到：第二句"), "{said}");
    assert!(!said.contains("第一句"), "{said}");
    Events::new(home, &term).info("mode", "plan");
    let shown = home.json(&["session", "show", &term]);
    assert!(shown["slept"].is_null(), "{shown}");

    // 不等的：恢复好了再交给它
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    home.kuai(&["session", "send", &term, "第三句\n也是两行"]);
    starts.heard(&term, "第三句");

    // 归档后继续也是「规划」，命令里写着的跳过确认不算数
    let talk = home.talking(&term, "idle")["talk"]["session"].clone();
    let archive = home.archive(&term);
    let command = format!(
        "{} --dangerously-skip-permissions --resume {}",
        starts.command,
        talk.as_str().unwrap()
    );
    let next = home.go_on(&archive, &command, &starts.code);
    Events::new(home, &next).info("mode", "plan");
}

/// 归档、外部对话的「继续」：命令是各端给的，也和「新建对话」一样报正在启动，没起来能重新启动。
#[test]
fn 继续归档的对话_列表里先报正在启动_没起来能重新启动() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let old = starts.open(&starts.command, "第一句");
    starts.heard(&old, "第一句");
    let talk = home.talking(&old, "idle")["talk"]["session"].clone();
    let archive = home.archive(&old);

    // 程序还没装上
    let exe = PathBuf::from(starts.command.split(" fake-claude ").next().unwrap());
    let later = home.dir.join("later").join(exe.file_name().unwrap());
    let own = starts
        .command
        .replace(&*exe.to_string_lossy(), &later.to_string_lossy());
    let command = format!("{own} --resume {}", talk.as_str().unwrap());
    let open = json!({
        "key": "继续", "cwd": starts.code, "cols": 120, "rows": 30, "archive": archive,
        "launch": { "launch": { "command": command, "prompt": "paste" }, "prompt": "" },
        "start": { "name": "替身", "command": command, "chat": true },
    });
    let mut opened = (home.command().args(["api", "term.open", &open.to_string()]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // 头一次出现在列表里就是对话
    let first = home.wait_or(
        "出现在列表里",
        || {
            let listed = home.json(&["session", "list"]);
            let one = &listed["items"][0];
            (one["term"].is_string() && one["term"] != *old).then(|| one.clone())
        },
        || home.run(&["session", "list", "--json"]).1,
    );
    assert_eq!(first["talk"]["agent"], "claude", "{first}");
    let term = first["term"].as_str().unwrap();
    let why = starts.failed(term);
    assert!(!why.is_empty());
    assert_eq!(home.kuai(&["archive", "list", "-q"]).trim(), archive);

    std::fs::create_dir_all(later.parent().unwrap()).unwrap();
    std::fs::copy(&exe, &later).unwrap();
    home.kuai(&["session", "restart", term]);
    home.talking(term, "idle");
    // 忙的时候先看到输入框，过一会才知道连着哪个对话
    home.wait_or(
        "接上原来的对话",
        || {
            let shown = home.json(&["session", "show", term]);
            (shown["talk"]["session"] == talk).then_some(())
        },
        || home.run(&["session", "show", term, "--json"]).1,
    );
    home.kuai(&["session", "send", term, "第二句"]);
    starts.heard(term, "第二句");
    let said = home.kuai(&["session", "capture", term, "-n", "20"]);
    assert!(said.contains("收到：第一句"), "{said}");
    home.wait("接上了，删掉归档", || {
        let left = home.kuai(&["archive", "list", "-q"]);
        left.trim().is_empty().then_some(())
    });
    let _ = opened.kill();
    let _ = opened.wait();
}

/// 还没输入命令的、输入了还没起来的、停在输入框上正要交的、交了的，换程序时都有。
#[test]
fn 正在启动时换成新程序_接着起_第一句话只交一遍() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let terms: Vec<(String, String)> = (0..7)
        .map(|n| {
            let text = format!("第{n}句");
            let open = json!({
                "agent": "claude", "command": starts.command, "cwd": starts.code,
                "key": text, "text": text,
            });
            let opened = home.api("chat.open", open);
            std::thread::sleep(Duration::from_millis(700));
            (opened["id"].as_str().unwrap().to_string(), text)
        })
        .collect();
    home.kuai(&["daemon", "restart", "--yes"]);
    // 列表里一直是对话
    let listed = home.json(&["session", "list"]);
    for one in listed["items"].as_array().unwrap() {
        assert_eq!(one["talk"]["agent"], "claude", "{one}");
    }
    for (term, text) in &terms {
        starts.heard(term, text);
    }
    // 交了两遍的，后一句也答完
    std::thread::sleep(Duration::from_secs(4));
    for (term, _) in &terms {
        starts.heard_once(term);
    }
    let (term, _) = terms.last().unwrap();
    home.kuai(&["session", "send", term, "第二句"]);
    starts.heard(term, "第二句");
}

/// 换程序前、换的时候、换好以后都有正在发的。
#[test]
fn 发话碰上换程序_报发成了的收到一遍_没报的没有() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let terms: Vec<String> = (0..8)
        .map(|n| {
            let open = json!({
                "agent": "claude", "command": starts.command, "cwd": starts.code,
                "key": format!("k{n}"), "text": "第一句",
            });
            let opened = home.api("chat.open", open);
            opened["id"].as_str().unwrap().to_string()
        })
        .collect();
    for term in &terms {
        starts.heard(term, "第一句");
        home.talking(term, "idle");
    }
    let sent: Vec<bool> = std::thread::scope(|scope| {
        let sends: Vec<_> = (terms.iter().enumerate())
            .map(|(n, term)| {
                scope.spawn(move || {
                    std::thread::sleep(Duration::from_millis(120 * n as u64));
                    home.run(&["session", "send", term, "第二句"]).0
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(100));
        home.kuai(&["daemon", "restart", "--yes"]);
        sends.into_iter().map(|one| one.join().unwrap()).collect()
    });
    assert!(sent.contains(&true));
    // 再发一句：前面多交了的，这一句答完以前也答完了
    for (term, sent) in terms.iter().zip(&sent) {
        home.talking(term, "idle");
        home.kuai(&["session", "send", term, "第三句"]);
        starts.heard(term, "第三句");
        let said = home.kuai(&["session", "capture", term, "-n", "50"]);
        let heard = said.matches("收到：第二句").count();
        assert_eq!(heard, usize::from(*sent), "{term} {sent}：{said}");
    }
}

#[test]
fn 没起来以后换成新程序_原因_第一句话还在() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let term = starts.open("no-such-claude --x", "第一句");
    let why = starts.failed(&term);
    home.kuai(&["daemon", "restart", "--yes"]);
    let shown = home.json(&["session", "show", &term]);
    assert_eq!(shown["talk"]["status"], "failed", "{shown}");
    assert_eq!(shown["talk"]["error"], *why, "{shown}");
    let watch = Events::new(home, &term);
    home.kuai(&["session", "restart", &term]);
    watch.info("status", "starting");
    watch.info("status", "failed");

    home.kuai(&["session", "send", &term, &starts.command, "--enter"]);
    starts.heard(&term, "第一句");
    starts.heard_once(&term);
}
