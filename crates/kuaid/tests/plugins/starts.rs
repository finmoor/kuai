//! 从「新建对话」开的对话，程序没起来：写明原因、留着第一句话，重新启动、人自己在终端里起来以后再交给它。程序是假的
//! Claude Code（kuaid 的 `native::fake`，不联网）。

use super::*;

/// 装着假的 Claude Code。
pub(super) struct Starts {
    pub(super) home: Home,
    /// 启动它的命令
    pub(super) command: String,
    code: String,
}

impl Starts {
    pub(super) fn new() -> Option<Starts> {
        let home = Home::new()?;
        let command = rules::claude(&home);
        let code = home.dir.join("code");
        std::fs::create_dir_all(&code).unwrap();
        Some(Starts {
            command,
            code: code.to_string_lossy().into_owned(),
            home,
        })
    }

    /// 用运行 `command` 的预设开一个对话。
    pub(super) fn open(&self, command: &str, text: &str) -> String {
        // 配置目录另给：信任目录不写进用户自己的
        let config = self.home.dir.join("fake/config");
        let config = config.to_string_lossy();
        let add = ["preset", "add", "--name", "替身", "--program", "claude"];
        let home = ["--home", &*config, "--command", command];
        self.home.kuai(&[&add[..], &home[..]].concat());
        let new = ["session", "new", "--chat", "替身", "--cwd", &self.code];
        self.home.kuai(&[&new[..], &["-q", text]].concat())
    }

    /// 等到没起来，回写的原因。
    fn failed(&self, term: &str) -> String {
        let shown = self.home.talking(term, "failed");
        shown["talk"]["error"].as_str().unwrap_or_default().into()
    }

    /// 等到 `term` 里的程序收到了 `text`。
    fn heard(&self, term: &str, text: &str) {
        self.home.wait(text, || {
            let (_, said, _) = self.home.run(&["session", "capture", term, "-n", "20"]);
            said.contains(&format!("收到：{text}")).then_some(())
        });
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
    // 先跑一个外部命令，再由 shell 自己忙一阵：比「没起来」等得久。Linux 上开的是登录 shell，不读
    // `--rcfile`
    let slow = "printf '> '\nsleep 1\nend=$((SECONDS+13))\nwhile [ $SECONDS -lt $end ]; do :; done\nPS1='$ '\n";
    let rc = match cfg!(windows) {
        true => "slow.rc",
        false => ".bash_profile",
    };
    let rc = home.write(rc, slow);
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
    starts.heard(&term, "第一句");
    home.talking(&term, "idle");
    home.kuai(&["session", "send", &term, "第二句"]);
    starts.heard(&term, "第二句");
    let said = home.kuai(&["session", "capture", &term, "-n", "20"]);
    assert_eq!(said.matches("收到：").count(), 2, "{said}");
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
}
