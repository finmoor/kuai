//! 定时任务怎么算完：等到底、取消、转成普通会话、没跑完就被结束、换了新程序接着等、自己叫自己。

use super::commands::dev;
use super::rules::claude;
use super::tasks::{Work, states};
use super::*;

/// 等脚本 `name` 运行了 `times` 次。
fn ran(work: &Work, name: &str, times: usize) {
    work.home.wait(&format!("{name} 第 {times} 次"), || {
        (work.ran(name).len() == times).then_some(())
    });
}

/// 等运行 `id` 的程序在等人回答，回它的终端。
fn asks(work: &Work, id: &str) -> String {
    let term = work.home.wait("开了终端", || {
        work.run(id)["term"].as_str().map(str::to_string)
    });
    work.home.talking(&term, "waiting");
    term
}

fn detach(home: &Home, run: &str) {
    home.api("task.apply", json!({"ops": [{"op": "detach", "run": run}]}));
}

#[test]
fn 等运行结束_步骤做完了还等主体_没成的和等人的都报错() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let job = format!("command {}", work.step("job wait"));
    work.add("慢", &["--before", "worktree", "--job", &job]);
    std::thread::scope(|scope| {
        let waited = scope.spawn(|| home.kuai(&["task", "run", "慢", "--wait"]));
        ran(&work, "job", 1);
        std::thread::sleep(Duration::from_secs(5));
        assert!(!waited.is_finished());
        work.go("job");
        waited.join().unwrap();
    });
    let runs = home.json(&["task", "runs", "慢"]);
    assert_eq!(runs["items"][0]["end"], "ok", "{runs}");

    // 命令没成：哪一次都报，不看和常驻进程谁先看到
    let bad = format!("command {}", work.step("bad now 3"));
    work.add("坏", &["--job", &bad]);
    for _ in 0..3 {
        let err = home.fails(&["task", "run", "坏", "--wait"]);
        assert!(err.contains("退出码 3"), "{err}");
    }

    let command = claude(home);
    let ask = ["--command", &command, "--prompt", "run: make deploy"];
    work.add("问人", &ask);
    let err = home.fails(&["task", "run", "问人", "--wait"]);
    assert!(err.contains("等待确认"), "{err}");
}

#[test]
fn 步骤在做时转成普通会话_工作树留着_不能接着聊() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let command = claude(home);
    let after = format!("command {}", work.step("after wait"));
    let more = [
        "--command",
        &command,
        "--prompt",
        "你好",
        "--before",
        "worktree",
        "--after",
        &after,
    ];
    work.add("改", &more);
    let id = work.start("改");
    ran(&work, "after", 1);
    let err = home.fails(&["api", "task.continue", &json!({ "run": id }).to_string()]);
    assert!(err.contains("请等待运行后的步骤完成"), "{err}");
    let run = work.run(&id);
    let tree = Path::new(run["worktree"].as_str().unwrap()).to_path_buf();
    detach(home, &id);
    home.wait("步骤停了", || {
        (states(&work.run(&id)) == ["ok", "skipped"]).then_some(())
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(tree.join("a.txt").is_file());
    let run = work.run(&id);
    assert_eq!(run["detached"], true, "{run}");
    let term = home.api("session.get", json!({ "id": run["term"] }));
    assert_eq!(term["alive"], true);
}

#[test]
fn 主体还没开出来就取消_不运行() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    dev(
        home,
        "slow",
        "\n[[job]]\nid = \"slow\"\nname = \"慢\"\n",
        r#"
const fs = require("node:fs"), path = require("node:path");
const at = (name) => path.join(__dirname, "..", name);
require("./kuai.js").serve({
  async "job.plan"() {
    fs.writeFileSync(at("plan.log"), "");
    while (!fs.existsSync(at("plan.go"))) await new Promise((done) => setTimeout(done, 50));
    return { argv: [process.execPath, at("step.js"), "job"] };
  },
});
"#,
    );
    let once = format!("command {}", work.step("once"));
    work.add("慢", &["--before", &once, "--job", "slow"]);
    let id = work.start("慢");
    home.wait("在问要运行什么", || {
        home.dir.join("plan.log").exists().then_some(())
    });
    let runs = home.kuai(&["task", "runs"]);
    assert!(
        runs.contains("运行中") && !runs.contains("等待代理"),
        "{runs}"
    );
    home.api("task.cancel", json!({ "run": id }));
    work.go("plan");
    let run = work.done(&id);
    assert_eq!(
        (&run["outcome"], &run["reason"], &run["term"]),
        (&json!("skipped"), &json!("已取消"), &Value::Null),
        "{run}"
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(work.ran("job").is_empty());
    // 开出来以后取消不了：结束会话
    let id = work.start("慢");
    ran(&work, "job", 1);
    let cancel = json!({ "run": id }).to_string();
    home.fails(&["api", "task.cancel", &cancel]);
}

#[test]
fn 没跑完就被结束的_记成中断() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let once = format!("command {}", work.step("once"));
    let long = format!("command {}", work.step("long wait"));
    work.add("长", &["--job", &long, "--after", &once]);
    let id = work.start("长");
    ran(&work, "long", 1);
    let term = work.run(&id)["term"].as_str().unwrap().to_string();
    home.kuai(&["session", "close", &term, "--yes"]);
    let run = work.done(&id);
    assert_eq!(
        (&run["end"], states(&run)),
        (&json!("interrupted"), vec!["skipped"]),
        "{run}"
    );
    assert!(work.ran("once").is_empty());

    // 每次都停在等人上，超出「保留会话」的
    let command = claude(home);
    let ask = [
        "--command",
        &command,
        "--prompt",
        "run: make deploy",
        "--keep",
        "1",
    ];
    work.add("问人", &ask);
    let first = work.start("问人");
    asks(&work, &first);
    let second = work.start("问人");
    asks(&work, &second);
    let run = work.run(&first);
    assert_eq!(
        (&run["end"], &run["reason"]),
        (&json!("interrupted"), &json!("超出保留会话的个数，已结束")),
        "{run}"
    );
    assert!(work.run(&second)["ended"].is_null());
}

#[test]
fn 等人回答时换了新程序_时限接着算_改了规则重新判() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let command = claude(home);
    let ask = [
        "--command",
        &command,
        "--prompt",
        "run: make deploy",
        "--answer-within",
        "1h",
    ];
    work.add("发布", &ask);
    let id = work.start("发布");
    let before = home.wait("定了时限", || {
        Some(work.run(&id)["deadline"].clone()).filter(Value::is_string)
    });
    let term = asks(&work, &id);
    std::thread::sleep(Duration::from_secs(2));
    let exe = json!({ "exe": home.exe.to_string_lossy() });
    home.run(&["api", "daemon.upgrade", &exe.to_string()]);
    home.talking(&term, "waiting");
    // 接上了、看清了还是那一件
    for _ in 0..8 {
        std::thread::sleep(Duration::from_secs(1));
        let run = work.run(&id);
        assert_eq!(run["deadline"], before, "{run}");
        assert_eq!(run["asked"], "运行 make deploy");
    }
    // 停在那里等人的，加上允许它的规则就接着做
    home.kuai(&["task", "set", "发布", "--answer", "command make * = allow"]);
    let run = home.wait("答完", || {
        Some(work.run(&id)).filter(|run| run["end"] == "ok")
    });
    assert_eq!(run["answered"][0]["do"], "allow", "{run}");
    assert!(run["deadline"].is_null());
}

#[test]
fn 文件有改动_任务自己改的不再叫它运行() {
    let Some(work) = Work::new() else { return };
    let home = &work.home;
    let code = home.dir.join("code");
    let path = format!("path={}", code.to_string_lossy());
    let job = format!("command echo x>> log.txt && {}", work.step("job"));
    let on = ["--on", "file", "--with", &path, "--job", &job];
    work.add("构建", &on);
    home.wait("盯上了", || {
        let shown = home.kuai(&["task", "triggers"]);
        shown.contains("file").then_some(())
    });
    std::thread::sleep(Duration::from_secs(2));
    std::fs::write(code.join("b.txt"), "1").unwrap();
    ran(&work, "job", 1);
    // 它写的 log.txt 报过来了：不运行，留一条写明原因
    let runs = home.wait("跳过了", || {
        let runs = home.json(&["task", "runs", "构建"])["items"].clone();
        (runs.as_array()?.len() == 2).then_some(runs)
    });
    assert_eq!(
        (&runs[0]["outcome"], &runs[0]["reason"], &runs[0]["cause"]),
        (
            &json!("skipped"),
            &json!("改动发生在上一次运行期间"),
            &json!("log.txt")
        ),
        "{runs}"
    );
    assert_eq!(runs[1]["cause"], "b.txt");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(work.ran("job").len(), 1);
    // 人再改的照旧
    std::fs::write(code.join("c.txt"), "1").unwrap();
    ran(&work, "job", 2);
}
