//! 定时任务的步骤、任务种类：任务真的运行，步骤真的执行。

use super::*;

/// 步骤里运行的脚本：`node step.js <名字> [等着] [退出码]`。每次运行在主目录的 `<名字>.log` 里添一行（所在的
/// 目录），「等着」的等到主目录里有 `<名字>.go` 才往下走。
const STEP: &str = r#"
const fs = require("node:fs"), path = require("node:path");
const [name, wait, code] = process.argv.slice(2);
const at = (file) => path.join(__dirname, file);
fs.appendFileSync(at(`${name}.log`), `${process.cwd()}|${process.env.KUAI_TASK ?? ""}\n`);
console.log(`${name} 开始`);
const end = () => { console.error(`${name} 做完`); process.exit(Number(code ?? 0)); };
if (wait !== "wait") end();
else setInterval(() => fs.existsSync(at(`${name}.go`)) && end(), 50);
"#;

/// 一个仓库，有一次提交；`step.js` 在主目录。
pub(super) struct Work {
    pub home: Home,
    code: String,
}

impl Work {
    pub fn new() -> Option<Work> {
        let mut home = Home::new()?;
        home.env.push(("FR_KUAID_TASK_TICK".into(), "300".into()));
        Some(Work::at(home))
    }

    pub fn at(home: Home) -> Work {
        home.write("step.js", STEP);
        home.write("code/a.txt", "a\n");
        let code = home.dir.join("code");
        git(&code, &["init", "-q", "-b", "main"]);
        git(&code, &["add", "-A"]);
        git(&code, &["commit", "-q", "-m", "one"]);
        let code = code.to_string_lossy().into_owned();
        Work { home, code }
    }

    /// 步骤里写的命令。
    pub fn step(&self, rest: &str) -> String {
        format!("node {} {rest}", self.home.dir.join("step.js").display())
    }

    /// 加一个在仓库里运行的任务。
    pub fn add(&self, name: &str, more: &[&str]) {
        let args = ["task", "add", "--name", name, "--repo", &self.code];
        self.home.kuai(&[&args[..], more].concat());
    }

    pub fn run(&self, id: &str) -> Value {
        let runs = self.home.json(&["task", "runs"]);
        let run = (runs["items"].as_array().unwrap().iter()).find(|run| run["id"] == id);
        run.unwrap_or_else(|| panic!("没有 {id}：{runs}")).clone()
    }

    /// 立即运行，不等。
    pub fn start(&self, name: &str) -> String {
        self.home.kuai(&["task", "run", name, "-q"])
    }

    /// 等到运行 `id` 做完，回它的记录。
    pub fn done(&self, id: &str) -> Value {
        let over = || {
            let run = self.run(id);
            let steps = run["steps"].as_array().cloned().unwrap_or_default();
            let left = |step: &Value| matches!(step["state"].as_str(), Some("waiting" | "running"));
            let over = run["outcome"] != "waiting" && !steps.iter().any(left);
            let over = over && (!run["ended"].is_null() || run["term"].is_null());
            over.then_some(run)
        };
        self.home.wait_or("运行做完", over, || self.seen(id))
    }

    /// 等到运行 `id` 里的 AI 答完，回它的记录。
    pub fn answered(&self, id: &str) -> Value {
        let over = || Some(self.run(id)).filter(|run| run["end"] == "ok");
        self.home.wait_or("答完", over, || self.seen(id))
    }

    /// 运行 `id` 停在哪了：记录、Kuai 认成什么、终端里的字。
    pub fn seen(&self, id: &str) -> String {
        let run = self.run(id);
        let mut all = format!("{run:#}");
        if let Some(term) = run["term"].as_str() {
            let ask = json!({ "id": term }).to_string();
            for args in [
                &["api", "talk.inspect", ask.as_str()][..],
                &["session", "capture", term, "--area", "screen"],
            ] {
                let (_, out, err) = self.home.run(args);
                all += &format!("\n--- {}\n{out}{err}", args[..2].join(" "));
            }
        }
        all
    }

    /// 脚本 `name` 每次运行所在的目录。
    pub fn ran(&self, name: &str) -> Vec<String> {
        let log = self.home.dir.join(format!("{name}.log"));
        let log = std::fs::read_to_string(log).unwrap_or_default();
        log.lines()
            .map(|line| line.split('|').next().unwrap().to_string())
            .collect()
    }

    pub fn go(&self, name: &str) {
        self.home.write(&format!("{name}.go"), "");
    }
}

/// 各步的状态。
pub(super) fn states(run: &Value) -> Vec<&str> {
    let steps = run["steps"].as_array().unwrap();
    (steps.iter())
        .map(|step| step["state"].as_str().unwrap())
        .collect()
}

#[test]
fn 步骤_运行前后_工作树_命令类的任务() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let (first, job) = (work.step("first"), work.step("job"));
    let steps = [
        "--before",
        &format!("command {first}"),
        "--before",
        "check git status",
        "--before",
        "worktree",
        "--job",
        &format!("command {job}"),
        "--after",
        "command echo changed> b.txt",
        "--after",
        &format!("command limit=5 {}", work.step("last")),
    ];
    work.add("构建", &steps);
    let shown = home.kuai(&["task", "show", "构建"]);
    assert!(shown.contains("2. 运行前检查 · git status"), "{shown}");
    assert!(shown.contains("2. node"), "{shown}");
    // `--wait` 等到运行后的步骤也做完
    home.kuai(&["task", "run", "构建", "--wait", "--timeout", "60s"]);
    let id = home.json(&["task", "runs"])["items"][0]["id"].clone();
    let run = work.done(id.as_str().unwrap());
    assert_eq!(states(&run), ["ok"; 5], "{run}");
    assert_eq!((&run["exit"], &run["end"]), (&json!(0), &json!("ok")));
    // 建工作树以前的在仓库里，之后的都在工作树里
    let tree = run["worktree"].as_str().unwrap();
    assert_eq!(work.ran("first"), [work.code.as_str()]);
    let same = |a: &str, b: &str| {
        a.replace('\\', "/")
            .eq_ignore_ascii_case(&b.replace('\\', "/"))
    };
    assert!(
        same(&work.ran("job")[0], tree),
        "{:?} {tree}",
        work.ran("job")
    );
    assert!(same(&work.ran("last")[0], tree));
    // 步骤改了东西：工作树留着
    let kept = home.wait("数过改动", || {
        let run = work.run(id.as_str().unwrap());
        run["changes"].is_number().then_some(run)
    });
    assert_eq!(kept["changes"], 1, "{kept}");
    assert!(Path::new(tree).join("b.txt").is_file());

    // 每一步的输出、用时；`runs` 里看得到每一步
    let id = id.as_str().unwrap();
    let listed = home.kuai(&["task", "step", id]);
    assert!(
        listed.contains("first 做完") && listed.contains("成功"),
        "{listed}"
    );
    assert_eq!(
        home.kuai(&["task", "step", id, "1"]),
        "first 开始\nfirst 做完"
    );
    let json = home.json(&["task", "step", id, "5"]);
    assert_eq!(json["output"], "last 开始\nlast 做完\n", "{json}");
    assert!(run["steps"][0]["seconds"].is_number(), "{run}");
    assert!(home.fails(&["task", "step", id, "6"]).contains("共 5 步"));
    assert!(home.kuai(&["task", "runs"]).contains("git status 成功"));

    // 改步骤：接在后面、换掉、清空；那两格跟着
    home.kuai(&["task", "set", "构建", "--after", "+command echo more"]);
    home.kuai(&[
        "task",
        "set",
        "构建",
        "--before",
        "-",
        "--check",
        "git diff --quiet",
    ]);
    let task = home.json(&["task", "show", "构建"]);
    assert_eq!(task["after"].as_array().unwrap().len(), 3, "{task}");
    assert_eq!(task["before"].as_array().unwrap().len(), 1, "{task}");
    assert_eq!(task["before"][0]["step"], "kuai/check");
    assert!(task["worktree"].is_null(), "{task}");
    let file = home.write(
        "task.json",
        r#"{ "after": [{ "step": "kuai/command", "values": { "line": "echo x" } }] }"#,
    );
    home.kuai(&["task", "set", "构建", "--from", &file]);
    let task = home.json(&["task", "show", "构建"]);
    assert_eq!(task["after"].as_array().unwrap().len(), 1, "{task}");
    assert_eq!(task["check"], "git diff --quiet", "没写的不变");
}

#[test]
fn 步骤_失败_没过检查_命令没成() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let (ok, bad) = (work.step("ok"), work.step("bad now 3"));
    let job = format!("command {ok}");
    let failing = format!("command {bad}");
    // 运行前的失败：不启动，后面的不做
    work.add(
        "一",
        &[
            "--before", "worktree", "--before", &failing, "--job", &job, "--after", &job,
        ],
    );
    let id = work.start("一");
    let run = work.done(&id);
    assert_eq!(states(&run), ["ok", "failed", "skipped"], "{run}");
    assert_eq!(
        (&run["outcome"], &run["end"]),
        (&json!("failed"), &json!("step"))
    );
    assert!(
        run["reason"].as_str().unwrap().ends_with("bad 做完"),
        "{run}"
    );
    assert!(run["term"].is_null() && work.ran("ok").is_empty(), "{run}");
    let tree = run["worktree"].as_str().unwrap().to_string();
    home.wait("没有改动的工作树删掉", || {
        (!Path::new(&tree).exists()).then_some(())
    });

    // 检查没过：跳过，不算失败
    work.add(
        "二",
        &[
            "--before",
            &format!("check {bad}"),
            "--before",
            &job,
            "--job",
            &job,
        ],
    );
    let run = work.done(&work.start("二"));
    assert_eq!(states(&run), ["skipped", "skipped"], "{run}");
    assert_eq!(
        (&run["outcome"], &run["reason"]),
        (&json!("skipped"), &json!("检查退出码 3"))
    );

    // 命令退出码不是 0：运行后的不做
    work.add("三", &["--job", &failing, "--after", &job]);
    let run = work.done(&work.start("三"));
    assert_eq!(
        (states(&run), &run["exit"]),
        (vec!["skipped"], &json!(3)),
        "{run}"
    );
    assert_eq!(
        (&run["outcome"], &run["end"]),
        (&json!("started"), &json!("failed"))
    );
    assert!(
        home.kuai(&["task", "runs", "三"])
            .contains("运行失败：退出码 3")
    );
    assert!(
        home.fails(&["task", "run", "三", "--wait"])
            .contains("退出码 3")
    );

    // 自己退出的终端不留在会话列表里，画面在运行记录里
    assert_eq!(home.kuai(&["session", "list", "-q"]), "");
    let screen = home.kuai(&["task", "screen", run["id"].as_str().unwrap()]);
    assert!(screen.contains("bad 做完"), "{screen}");

    // 运行后的失败：后面的不做
    work.add("四", &["--job", &job, "--after", &failing, "--after", &job]);
    let run = work.done(&work.start("四"));
    assert_eq!(states(&run), ["failed", "skipped"], "{run}");
    assert_eq!(
        (&run["outcome"], &run["end"]),
        (&json!("started"), &json!("step"))
    );
    assert_eq!(work.ran("ok").len(), 1);

    // 写错的、没有的存不进去
    let bad = home.fails(&["task", "set", "四", "--after", "publish"]);
    assert!(bad.contains("可用：command"), "{bad}");
    let ask = json!({ "ops": [{ "op": "set", "task": {
        "id": "x", "name": "x", "prompt": "", "repo": work.code, "preset": { "name": "", "command": "" },
        "launch": { "command": "", "prompt": "arg" }, "schedule": { "kind": "manual" },
        "job": { "job": "gone/job" },
    } }] });
    let (_, _, err) = home.run(&["api", "task.apply", &ask.to_string()]);
    assert!(err.contains("gone") || err.contains("无效"), "{err}");
}

#[test]
fn 运行后失败的步骤_重试接着原来那次_不重新运行() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    // 留下改动，工作树才留着
    let job = format!("command {} && echo x> new.txt", work.step("job"));
    let tail = format!("command {}", work.step("tail"));
    // 主目录里有 `gate.ok` 才成
    home.write(
        "gate.js",
        "process.exit(require('node:fs').existsSync(__dirname + '/gate.ok') ? 0 : 7)",
    );
    let gate = format!("command node {}", home.dir.join("gate.js").display());
    let steps = [
        "--before", "worktree", "--job", &job, "--after", &gate, "--after", &tail,
    ];
    work.add("发布", &steps);
    let id = work.start("发布");
    let run = work.done(&id);
    assert_eq!(states(&run), ["ok", "failed", "skipped"], "{run}");
    let ask = json!({}).to_string();
    let shown = home.json(&["api", "task.get", &ask]);
    assert_eq!(shown["runs"][0]["redo"], true, "{shown}");

    // 还没好：再失败一次，后面的照样不做
    home.kuai(&["task", "redo", &id]);
    let again = work.done(&id);
    assert_eq!(states(&again), ["ok", "failed", "skipped"], "{again}");
    home.write("gate.ok", "");
    home.kuai(&["task", "redo", &id]);
    let run = home.wait("都做完", || {
        Some(work.run(&id)).filter(|run| states(run) == ["ok", "ok", "ok"])
    });
    assert_eq!(
        (&run["end"], &run["branch"]),
        (&json!("ok"), &again["branch"])
    );
    assert!(run["reason"].is_null(), "{run}");
    assert_eq!((work.ran("job").len(), work.ran("tail").len()), (1, 1));
    let runs = home.json(&["task", "runs"]);
    assert_eq!(runs["items"].as_array().unwrap().len(), 1, "{runs}");
    let err = home.fails(&["task", "redo", &id]);
    assert!(err.contains("没有可重试的步骤"), "{err}");
}

#[test]
fn 用户停下的运行_记成已停止_不重试() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let slow = format!("command {}", work.step("slow wait"));
    let tail = format!("command {}", work.step("tail"));
    let steps = [
        "--job",
        &slow,
        "--after",
        &tail,
        "--retry",
        "2",
        "--retry-every",
        "1s",
    ];
    work.add("清理", &steps);
    let ways: [fn(&Home, &str, &str); 3] = [
        |home, run, _| drop(home.kuai(&["task", "stop", run])),
        |home, _, term| drop(home.kuai(&["session", "close", term, "--yes"])),
        |home, _, term| drop(home.kuai(&["session", "keys", term, "Ctrl+C"])),
    ];
    for (index, stop) in ways.into_iter().enumerate() {
        let id = work.start("清理");
        home.wait("开始了", || {
            (work.ran("slow").len() == index + 1).then_some(())
        });
        let term = work.run(&id)["term"].as_str().unwrap().to_string();
        stop(home, &id, &term);
        let run = work.done(&id);
        assert_eq!(
            (&run["stopped"], &run["end"], states(&run)),
            (&json!(true), &json!("interrupted"), vec!["skipped"]),
            "第 {index} 种：{run}"
        );
        assert!(run["retry"].is_null(), "{run}");
    }
    let runs = home.kuai(&["task", "runs", "清理"]);
    assert_eq!(runs.matches("已停止").count(), 3, "{runs}");
    assert!(work.ran("tail").is_empty());
}

#[test]
fn 步骤_取消_常驻进程停了_换了_接着做() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let once = format!("command {}", work.step("once"));
    let slow = format!("command {}", work.step("slow wait"));
    let tail = format!("command {}", work.step("tail wait"));
    let job = format!("command {}", work.step("job"));
    let steps = [
        "--before", &once, "--before", &slow, "--job", &job, "--after", &once, "--after", &tail,
    ];
    work.add("一", &steps);
    let running = |name: &str, times: usize| {
        home.wait(&format!("{name} 第 {times} 次"), || {
            (work.ran(name).len() == times).then_some(())
        });
    };
    let id = work.start("一");
    running("slow", 1);
    assert!(home.kuai(&["task", "runs"]).contains("运行中 · node"));
    // 还在做步骤的算「仍在运行」
    let again = home.fails(&["task", "run", "一"]);
    assert!(again.contains("上一次仍在运行"), "{again}");
    // 停了再起：做完的不重做，正在做的那一步从头来
    home.stop();
    assert_eq!(work.ran("slow").len(), 1);
    home.json(&["task", "list"]);
    running("slow", 2);
    // 换成新程序也一样
    let exe = json!({ "exe": home.exe.to_string_lossy() });
    home.run(&["api", "daemon.upgrade", &exe.to_string()]);
    running("slow", 3);
    assert_eq!(work.ran("once").len(), 1);
    work.go("slow");
    // 运行后的步骤
    running("tail", 1);
    assert_eq!((work.ran("once").len(), work.ran("job").len()), (2, 1));
    home.stop();
    home.json(&["task", "list"]);
    running("tail", 2);
    work.go("tail");
    let run = work.done(&id);
    assert_eq!(
        (states(&run), &run["end"]),
        (vec!["ok"; 4], &json!("ok")),
        "{run}"
    );
    assert_eq!((work.ran("once").len(), work.ran("job").len()), (2, 1));
    let ids = home.kuai(&["task", "runs", "-q"]);
    assert_eq!(ids.lines().count(), 1 + 1, "一次运行、一次跳过的：{ids}");

    // 取消：运行前的不再运行，运行后的剩下的不做
    std::fs::remove_file(home.dir.join("slow.go")).unwrap();
    let id = work.start("一");
    running("slow", 4);
    home.api("task.cancel", json!({ "run": id }));
    let run = work.done(&id);
    assert_eq!(
        (&run["outcome"], states(&run)),
        (
            &json!("skipped"),
            vec!["ok", "skipped", "skipped", "skipped"]
        ),
        "{run}"
    );
    assert_eq!(
        (&run["reason"], work.ran("job").len()),
        (&json!("已取消"), 1)
    );
    work.go("slow");
    std::fs::remove_file(home.dir.join("tail.go")).unwrap();
    let id = work.start("一");
    running("tail", 3);
    home.api("task.cancel", json!({ "run": id }));
    let run = work.done(&id);
    assert_eq!(
        (states(&run), &run["end"]),
        (vec!["ok", "ok", "ok", "skipped"], &json!("ok")),
        "{run}"
    );

    // 命令正在运行时停了：记成中断，不再运行一次
    let long = format!("command {}", work.step("long wait"));
    work.add("二", &["--job", &long, "--after", &once]);
    let id = work.start("二");
    running("long", 1);
    home.stop();
    let run = work.done(&id);
    assert_eq!(
        (&run["end"], states(&run)),
        (&json!("interrupted"), vec!["skipped"]),
        "{run}"
    );
    assert_eq!(work.ran("long").len(), 1);
}

#[test]
fn 步骤_ai_答完了才做_等人回答时不做() {
    let Some(pi) = Pi::new() else { return };
    let Pi {
        mut home, command, ..
    } = pi;
    home.env.push(("FR_KUAID_TASK_TICK".into(), "300".into()));
    home.kuai(&["preset", "add", "--name", "work", "--command", &command]);
    let work = Work::at(home);
    let home = &work.home;
    let after = format!("command {}", work.step("after"));
    let more = ["--preset", "work", "--after", &after, "--prompt"];
    work.add("评审", &[&more[..], &["看一下"]].concat());
    work.add("问人", &[&more[..], &["问我"]].concat());
    let id = work.start("评审");
    let run = home.wait("步骤做完", || {
        let run = work.run(&id);
        (states(&run) == ["ok"]).then_some(run)
    });
    // 会话还开着，等闲置结束
    assert!(run["ended"].is_null() && run["end"] == "ok", "{run}");
    assert_eq!(work.ran("after").len(), 1);
    let id = work.start("问人");
    let term = home.wait("开了终端", || {
        work.run(&id)["term"].as_str().map(str::to_string)
    });
    home.talking(&term, "waiting");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        (states(&work.run(&id)), work.ran("after").len()),
        (vec!["waiting"], 1)
    );
    home.kuai(&["session", "keys", &term, "Enter"]);
    home.wait("答了以后做步骤", || {
        (work.ran("after").len() == 2).then_some(())
    });
}

#[test]
fn 任务种类_http_check() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let server = Server::new(|asked| match asked.line.as_str() {
        "GET /bad" => (500, json!({ "error": "db" })),
        _ => (200, json!({ "state": "ready" })),
    });
    home.add("http-check");
    let job = |rest: &str| format!("http-check/http url={}{rest}", server.url);
    work.add("首页", &["--job", &job("/ok has=ready")]);
    let (id, bad) = (work.start("首页"), job("/bad"));
    let run = work.done(&id);
    let last = run["last"].as_str().unwrap();
    assert!(run["end"] == "ok" && last.starts_with("200 · "), "{run}");
    assert_eq!(server.next("检查").line, "GET /ok");

    home.kuai(&["task", "set", "首页", "--job", &bad]);
    let err = home.fails(&["task", "run", "首页", "--wait"]);
    assert!(err.contains("状态码为 500，应为 200"), "{err}");
    let runs = home.json(&["task", "runs", "首页"]);
    let run = &runs["items"][0];
    assert_eq!((&run["end"], &run["exit"]), (&json!("failed"), &json!(1)));
    let screen = home.kuai(&["task", "screen", run["id"].as_str().unwrap()]);
    assert!(screen.contains(r#"{"error":"db"}"#), "{screen}");

    // 写错的：存的时候说，运行时说
    let err = home.fails(&["task", "set", "首页", "--job", "http-check/http has=x"]);
    assert!(err.contains("网址"), "{err}");
    home.kuai(&["task", "set", "首页", "--job", "http url=example.com"]);
    let err = home.fails(&["task", "run", "首页"]);
    assert!(err.contains("网址应以 http://"), "{err}");
    // 停用了：任务还在，写明缺哪个插件
    home.kuai(&["plugin", "disable", "http-check"]);
    let err = home.fails(&["task", "run", "首页"]);
    assert!(err.contains("http-check"), "{err}");
}

#[test]
fn 步骤_git_publish() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let server = super::forge::github(Default::default());
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    // 地址是托管平台的，推送到本机的一个裸仓库
    let bare = home.dir.join("bare.git");
    let (code, bare_url) = (Path::new(&work.code), bare.to_string_lossy().into_owned());
    git(&home.dir, &["init", "-q", "--bare", "bare.git"]);
    let web = format!("{}/team/app.git", server.url);
    git(code, &["remote", "add", "origin", &web]);
    let instead = format!("url.{bare_url}.pushInsteadOf");
    for (key, value) in [
        (instead.as_str(), web.as_str()),
        ("user.name", "dev-a"),
        ("user.email", "dev-a@example.com"),
    ] {
        git(code, &["config", key, value]);
    }
    git(code, &["push", "-q", "origin", "main"]);
    home.add("git-publish");

    // 没指定平台：推送完就算成，写明没创建；改动交出去了，工作树删掉
    let steps = [
        "--before",
        "worktree",
        "--job",
        "command echo new> b.txt",
        "--after",
        "publish draft=true",
    ];
    work.add("更新依赖", &steps);
    let run = work.done(&work.start("更新依赖"));
    let branch = run["branch"].as_str().unwrap();
    let step = &run["steps"][1];
    let said = step["message"].as_str().unwrap();
    assert!(
        step["state"] == "ok" && said.starts_with(&format!("已推送 {branch}，未创建合并请求")),
        "{run}"
    );
    assert_eq!(
        git(&bare, &["log", "-1", "--format=%s", branch]),
        "更新依赖"
    );
    assert_eq!(git(&bare, &["show", &format!("{branch}:b.txt")]), "new");
    let tree = run["worktree"].as_str().unwrap().to_string();
    let id = run["id"].as_str().unwrap();
    let since = std::time::Instant::now();
    home.wait("推送了的工作树删掉", || {
        assert!(
            since.elapsed() < Duration::from_secs(20),
            "{} {:?}",
            work.run(id),
            std::fs::read_dir(&tree).map(|dir| dir.flatten().collect::<Vec<_>>())
        );
        (!Path::new(&tree).exists()).then_some(())
    });
    let output = home.kuai(&["task", "step", id, "2"]);
    assert!(output.contains("$ git push"), "{output}");

    // 指定了：创建合并请求，标题是任务名称和日期，地址写在这一步上
    home.add("github");
    home.kuai(&["forge", "set", &host, "--forge", "github", "token=ghp_x"]);
    let run = work.done(&work.start("更新依赖"));
    let step = &run["steps"][1];
    assert_eq!(
        (&step["message"], &step["url"]),
        (&json!("已创建拉取请求 #13"), &json!("https://x.example/13")),
        "{run}"
    );
    let asked = home.wait("创建合并请求", || {
        let asked = server.next("创建合并请求");
        asked.line.ends_with("/pulls").then_some(asked)
    });
    let title = asked.body["title"].as_str().unwrap();
    assert!(title.starts_with("更新依赖 · 20"), "{title}");
    assert_eq!(
        (
            &asked.body["head"],
            &asked.body["base"],
            &asked.body["draft"]
        ),
        (&run["branch"], &json!("main"), &json!(true))
    );
    // 已经有了的：不算失败，指到那一个
    let publish = "publish target=main title=\"- 依赖\"";
    home.kuai(&["task", "set", "更新依赖", "--after", publish]);
    let run = work.done(&work.start("更新依赖"));
    let step = &run["steps"][1];
    assert_eq!(
        (&step["message"], &step["url"]),
        (
            &json!("已推送到拉取请求 #12"),
            &json!("https://x.example/12")
        ),
        "{run}"
    );
    let title = home.wait("再创建一次", || {
        let asked = server.next("再创建一次");
        (asked.line.ends_with("/pulls")).then(|| asked.body["title"].to_string())
    });
    assert!(title.starts_with("\"- 依赖"), "{title}");

    // 没有改动的跳过，这次运行照样算成
    let idle = [
        "--before",
        "worktree",
        "--job",
        "command echo hi",
        "--after",
        "publish",
    ];
    work.add("没改", &idle);
    let run = work.done(&work.start("没改"));
    assert_eq!(states(&run), ["ok", "skipped"], "{run}");
    assert_eq!(
        (&run["end"], &run["steps"][1]["message"]),
        (&json!("ok"), &json!("没有改动"))
    );
    // 没新建工作树、就在主分支上：不提交
    work.add("主分支", &idle[2..]);
    let run = work.done(&work.start("主分支"));
    assert_eq!(states(&run), ["failed"], "{run}");
    let why = run["steps"][0]["message"].as_str().unwrap();
    assert!(why.contains("不能直接提交到 main"), "{run}");
}

#[test]
fn 步骤_git_publish_提交说明带着_ai_的回复() {
    let Some(pi) = Pi::new() else { return };
    let Pi {
        mut home, command, ..
    } = pi;
    home.env.push(("FR_KUAID_TASK_TICK".into(), "300".into()));
    home.kuai(&["preset", "add", "--name", "work", "--command", &command]);
    let work = Work::at(home);
    let home = &work.home;
    let code = Path::new(&work.code);
    git(&home.dir, &["init", "-q", "--bare", "bare.git"]);
    let bare = home.dir.join("bare.git");
    git(code, &["remote", "add", "origin", &bare.to_string_lossy()]);
    git(code, &["config", "user.name", "dev-a"]);
    git(code, &["config", "user.email", "dev-a@example.com"]);
    git(code, &["push", "-q", "origin", "main"]);
    home.add("git-publish");
    let set = r"message=chore: {task}\n\n{reply}";
    home.kuai(&["plugin", "config", "git-publish", set]);
    let steps = [
        "--preset",
        "work",
        "--before",
        "worktree",
        "--before",
        "command echo new> b.txt",
        "--after",
        "publish",
        "--prompt",
        "看一下",
    ];
    work.add("评审", &steps);
    let id = work.start("评审");
    let run = home.wait("步骤做完", || {
        let run = work.run(&id);
        (states(&run) == ["ok", "ok", "ok"]).then_some(run)
    });
    let branch = run["branch"].as_str().unwrap();
    let message = git(&bare, &["log", "-1", "--format=%B", branch]);
    assert_eq!(message, "chore: 评审\n\n收到：看一下");
    // 会话还开着，工作树留着，等它结束
    assert!(Path::new(run["worktree"].as_str().unwrap()).exists());
}
