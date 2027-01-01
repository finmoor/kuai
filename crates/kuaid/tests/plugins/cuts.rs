//! 活干到一半主机停了：重启的，定时任务的运行开机后接回原来的会话做完；后台的活没完时不让主机睡眠。程序是假的
//! Claude Code（kuaid 的 `native::fake`）。

use super::rules::claude;
use super::tasks::{Work, states};
use super::*;

/// 开机多久都马上接；`env` 另外加的。
fn work(env: &[(&str, &str)]) -> Option<Work> {
    let mut home = Home::new()?;
    let base = [("FR_KUAID_TASK_TICK", "300"), ("FR_KUAID_TASK_BOOTED", "0")];
    for (name, value) in base.iter().chain(env) {
        home.env.push((name.to_string(), value.to_string()));
    }
    Some(Work::at(home))
}

/// 主目录里的程序还在跑的：常驻进程、终端的托管（持有）进程、假的 Claude Code。
fn living(home: &Home) -> Vec<u32> {
    #[cfg(windows)]
    {
        let script = format!(
            "Get-Process | Where-Object {{ $_.Path -like '{}\\*' }} | ForEach-Object {{ $_.Id }}",
            home.dir.display()
        );
        let out = (Command::new("powershell.exe"))
            .args(["-NoLogo", "-NoProfile", "-Command", &script])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        out.lines()
            .filter_map(|id| id.trim().parse().ok())
            .collect()
    }
    #[cfg(not(windows))]
    {
        let all = std::fs::read_dir("/proc").unwrap().flatten();
        all.filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let exe = std::fs::read_link(entry.path().join("exe")).ok()?;
            exe.starts_with(&home.dir).then_some(pid)
        })
        .collect()
    }
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let _ = match cfg!(windows) {
        true => Command::new("taskkill").args(["/F", "/PID", &pid]).output(),
        false => Command::new("kill").args(["-9", &pid]).output(),
    };
}

/// 主机重启的样子：常驻进程、终端和里面的程序一下子全没了，谁都来不及收拾。
fn reboot(home: &Home) {
    let daemon = home.api("daemon.info", json!({}))["pid"].as_u64().unwrap();
    kill(daemon as u32);
    home.wait("都结束", || {
        let left = living(home);
        left.iter().for_each(|pid| kill(*pid));
        left.is_empty().then_some(())
    });
}

impl Work {
    /// 等到运行 `id` 在干活：提示词交给了 AI，认出了会话号。
    fn busy(&self, id: &str) -> Value {
        let busy = || {
            let run = Some(self.run(id)).filter(|run| run["resume"].is_string())?;
            let info = (self.home).api("session.get", json!({ "id": run["term"] }));
            (info["talk"]["status"] == "running").then_some(run)
        };
        self.home.wait_or("在干活", busy, || self.seen(id))
    }

    /// 运行 `id` 的对话里用户说过的话。
    fn said(&self, id: &str) -> String {
        self.home.kuai(&["task", "export", id])
    }
}

/// 干到一半的接着做完，运行前后的步骤各做一次；答完了的、选了跳过的、命令类的不接。
#[test]
fn 主机重启打断的运行_接回原来的会话做完_别的照实记() {
    let Some(work) = work(&[]) else { return };
    let home = &work.home;
    let command = claude(home);
    let (before, after) = (
        format!("command {}", work.step("before")),
        format!("command {}", work.step("after")),
    );
    let ask = |name: &str, prompt: &str, more: &[&str]| {
        let own = ["--command", &command, "--prompt", prompt];
        work.add(name, &[&own[..], more].concat());
        work.start(name)
    };
    let done = ask("做完了", "看一看", &[]);
    work.answered(&done);
    let waits = work.step("等着 wait");
    work.add("命令", &["--job", &format!("command {waits}")]);
    let job = work.start("命令");
    let skips = ask("跳过", "slow 不接着做", &["--missed", "skip"]);
    let steps = ["--before", &before, "--after", &after];
    let cut = ask("补做", "slow 第一步", &steps);
    work.busy(&skips);
    let old = work.busy(&cut);

    reboot(home);
    home.kuai(&["daemon", "start"]);
    let run = work.answered(&cut);
    assert_eq!((&run["cuts"], &run["cut"]), (&json!(1), &Value::Null));
    assert_eq!(run["resume"], old["resume"], "还是原来的会话");
    assert_ne!(run["term"], old["term"]);
    assert!(
        run["last"].as_str().unwrap().contains("继续完成任务"),
        "{run}"
    );
    let said = work.said(&cut);
    assert!(
        said.contains("slow 第一步") && said.contains("意外中断"),
        "{said}"
    );
    // 步骤各做一次，没有从头再运行一遍
    home.wait("运行后的步骤做完", || {
        (states(&work.run(&cut)) == ["ok", "ok"]).then_some(())
    });
    assert_eq!((work.ran("before").len(), work.ran("after").len()), (1, 1));
    assert_eq!(
        home.json(&["task", "runs"])["items"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    let over = work.run(&done);
    assert_eq!((&over["end"], &over["cuts"]), (&json!("ok"), &Value::Null));
    assert!(!over["ended"].is_null());
    for id in [&skips, &job] {
        let run = work.run(id);
        assert_eq!(run["end"], "interrupted", "{run:#}");
        assert!(
            run["reason"].as_str().unwrap().contains("重新启动"),
            "{run}"
        );
        assert!(!run["ended"].is_null() && run["cuts"].is_null());
    }
    let open = home.json(&["session", "list"]);
    assert_eq!(open["items"].as_array().unwrap().len(), 1, "{open:#}");
}

#[test]
fn 接上还没交代完又断了_再接一次_不从头运行() {
    let Some(work) = work(&[]) else { return };
    let home = &work.home;
    work.add(
        "补做",
        &["--command", &claude(home), "--prompt", "slow 第一步"],
    );
    let id = work.start("补做");
    work.busy(&id);
    reboot(home);
    home.wait("接上了、还没交代完", || {
        let run = work.run(&id);
        (run["cuts"] == 1 && run["pending"] == true).then_some(())
    });
    reboot(home);
    let run = work.answered(&id);
    assert_eq!(run["cuts"], 2, "{run:#}");
    let said = work.said(&id);
    assert_eq!(said.matches("slow 第一步").count(), 1, "{said}");
    assert_eq!(
        home.json(&["task", "runs"])["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn 停机期间又到运行时间_由新的一次运行() {
    let Some(mut work) = work(&[("FR_KUAID_CLOCK", "2026-11-27 08:00:00")]) else {
        return;
    };
    let command = claude(&work.home);
    let when = ["--schedule", "daily 09:00"];
    let own = ["--command", &command, "--prompt", "slow 第一步"];
    work.add("补做", &[&own[..], &when].concat());
    let id = work.start("补做");
    work.busy(&id);
    reboot(&work.home);
    let later = ("FR_KUAID_CLOCK".into(), "2026-11-27 10:00:00".into());
    work.home.env.push(later);
    let home = &work.home;
    let again = home.wait("补运行", || {
        let runs = home.json(&["task", "runs"]);
        let found =
            (runs["items"].as_array().unwrap().iter()).find(|run| run["trigger"] == "catch_up")?;
        found["id"].as_str().map(str::to_string)
    });
    work.answered(&again);
    let run = work.run(&id);
    assert_eq!(run["end"], "interrupted", "{run:#}");
    assert!(
        run["reason"].as_str().unwrap().contains("新的一次运行"),
        "{run}"
    );
    assert!(run["cuts"].is_null());
}

#[test]
fn 刚开机先等着_停得下来_不再接() {
    // 一直算刚开机
    let Some(work) = work(&[("FR_KUAID_TASK_BOOTED", "9999999999999")]) else {
        return;
    };
    let home = &work.home;
    work.add(
        "补做",
        &["--command", &claude(home), "--prompt", "slow 第一步"],
    );
    let id = work.start("补做");
    work.busy(&id);
    reboot(home);
    let run = home.wait("等着接着跑", || {
        Some(work.run(&id)).filter(|run| run["cut"] == true)
    });
    assert!(run["term"].is_null() && run["ended"].is_null(), "{run:#}");
    assert!((home.kuai(&["task", "runs"])).contains("已中断，稍后自动继续"));
    // 等着的算还在运行
    let why = home.fails(&["task", "run", "补做", "-q"]);
    assert!(why.contains("上一次仍在运行"), "{why}");
    home.kuai(&["task", "stop", &id]);
    let run = work.run(&id);
    assert_eq!((&run["stopped"], &run["cut"]), (&json!(true), &Value::Null));
    assert!(!run["ended"].is_null(), "{run:#}");
    let open = home.json(&["session", "list"]);
    assert!(open["items"].as_array().unwrap().is_empty(), "{open:#}");
}

/// 派出去的子任务 `name` 的记录里写上它答完了。
fn finish(home: &Home, name: &str) {
    let dirs = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let file = (dirs(home.dir.join("fake/config/projects")))
        .flat_map(|project| dirs(project.path()))
        .map(|session| session.path().join(format!("subagents/agent-{name}.jsonl")))
        .find(|file| file.is_file())
        .unwrap();
    let over = json!({"type": "assistant", "uuid": format!("{name}-1"), "isSidechain": true,
        "agentId": name, "timestamp": "2027-01-01T00:00:00.000Z", "message": {"role": "assistant",
        "stop_reason": "end_turn", "content": [{"type": "text", "text": "好了"}]}});
    let mut file = std::fs::OpenOptions::new().append(true).open(file).unwrap();
    writeln!(file, "{over}").unwrap();
}

/// 自己停下了，派出去的活还没完：一直算在干活（不让主机睡眠），都完了才不算。看算不算，不看挡没挡住：CI 的 Linux 上
/// 没有人在本机登录，系统不让挡。
#[test]
fn 后台的活没完_一直算在干活_不让主机睡眠() {
    let Some(mut home) = Home::new() else { return };
    home.env.push(("FR_KUAID_AWAKE_FAST".into(), "1".into()));
    let starts = starts::Starts::at(home);
    let home = &starts.home;
    let term = starts.open(&starts.command, "spawn helper");
    home.talking(&term, "idle");
    let working = || home.api("daemon.status", json!({}))["awake"]["working"] == 1;
    home.wait("算在干活", || working().then_some(()));
    // 没有活的，停下 3 秒就不算了
    std::thread::sleep(Duration::from_secs(6));
    assert!(working(), "活还没完就不算了");
    finish(home, "helper");
    home.wait("都完了以后不算", || (!working()).then_some(()));
}
