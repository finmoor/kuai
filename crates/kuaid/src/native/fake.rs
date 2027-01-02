//! 测试用的假 Claude Code（只编进调试版）：把 kuaid 拷成 `claude` 再运行 `claude fake-claude`，终端里
//! 就有一个进程名、界面、登记文件、记录都像 Claude Code 的程序，不联网、不花额度。界面测试、沙盒里
//! 上屏测试用它。
//!
//! 学的是 2.1.353 的样子：输入框上下两条线、底下一行权限模式；交一句话就干 `FAKE_CLAUDE_WORK` 毫秒
//! （默认 1500）再回一句；话里有 `ask` 的先弹确认框，有 `slow` 的干 8 秒，有 `endless` 的一直干到叫停，有
//! `steps` 的列三步、做到第二步，有 `touch <路径>` 的记一次改那个文件，有 `cd <路径>` 的换到那里去（之后记的是那个目录，
//! 记录文件照真的不换地方）；有 `spawn <名字>` 的派一个子任务到后台，它的记录是会话目录下的
//! `subagents/agent-<名字>.jsonl`，写了派它的那句，之后的由测试接着写。还在跑的子任务列在输入框底下：空着的框按 ↓ 进
//! 列表，回车看它，框里的话就是给它的（写进它的
//! 记录），Esc 停下它。写成几行（或用 ` // ` 隔开）`run: <命令>`、`edit: <路径>` 的依次要批准，批了哪些、拒绝了哪些
//! 写在配置目录的 `acts.log`（并不真的做）；`full` 一行是额度用完了。问它额度的，照配置目录的
//! `usage.json` 回。配置目录里有 `garble` 的，输入框里画的比打的少头一个字；有 `snow` 的，还没说过话时框上面
//! 一直下雪（节日的开场动画）。
//! Ctrl+U 清一行，Esc 打断，Shift+Tab 换模式，干活时交的排着。`/export` 开一个菜单，`/model`、`/effort`
//! 开选项面板（按 s 只管这一个会话；答过话以后换模型先再问一句），`/mobile` 开一张只能看的图。`/blur` 换成一屏谁也认不出的界面，按
//! 回车复原。`--session-id <会话号>` 是给它定好的号，`--resume <会话号>` 接着这个目录里的那份记录写（没有的
//! 报错退出）。配置目录里 `settings.json` 写着 `"tui": "fullscreen"` 的是新版的全屏画法：备用屏，框顶是
//! `▔`，画不下的在框里收（见 [`clipped`]）。配置目录照命令行的 `--settings`、`CLAUDE_CONFIG_DIR`（都没有是主目录下的 `.claude`；测试里总
//! 要指到别处）。

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// 替身的外部程序：kuaid 拷成 `tailscale` 这样的名字，运行时照旁边的 `<名字>.<参数>.out`（哪个参数有
/// 就用哪个）、`<名字>.out` 原样输出，参数记进 `<名字>.args`。不是替身的回 false。
///
/// `docker`、`wsl` 的 `exec` 是进到里面（[`inside`]；带 `-it` 的是里面的 [`shell`]），参数记进
/// `<名字>.exec`；`docker start` 以后 `<名字>.inspect.out` 换成 `<名字>.started`。
pub fn stand_in() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let name = (exe.file_stem()).map(|stem| stem.to_string_lossy().to_lowercase());
    if name.as_deref() == Some("claude") && std::env::args().any(|arg| arg == "--input-format") {
        probe();
        return true;
    }
    const KNOWN: [&str; 6] = ["tailscale", "docker", "wsl", "ssh", "keepassxc-cli", "op"];
    if !KNOWN.contains(&name.as_deref().unwrap_or_default()) {
        return false;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match name.as_deref() {
        Some("keepassxc-cli") => std::process::exit(keepassxc(&exe, &args)),
        Some("op") => std::process::exit(onepassword(&exe, &args)),
        _ => {}
    }
    if name.as_deref() == Some("ssh") {
        // `-G`（问配置）：什么都没有
        if !args.iter().any(|arg| arg == "-G") {
            std::process::exit(jump(&exe, &args));
        }
        return true;
    }
    if args.iter().any(|arg| arg == "exec" || arg == "--exec") {
        let _ = std::fs::write(exe.with_extension("exec"), args.join("\n"));
        if args.iter().any(|arg| arg == "-it") {
            shell();
        }
        let code = inside(args.last().map_or("", String::as_str));
        std::process::exit(code.unwrap_or(1));
    }
    let _ = std::fs::write(exe.with_extension("args"), args.join("\n"));
    if args.iter().any(|arg| arg == "start") {
        let started = exe.with_extension("started");
        let _ = std::fs::rename(started, exe.with_extension("inspect.out"));
        return true;
    }
    let own = (args.iter()).find_map(|arg| {
        // 参数里有路径的不是
        let plain = arg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        (plain.then(|| std::fs::read(exe.with_extension(format!("{arg}.out"))))?).ok()
    });
    let said = own.or_else(|| std::fs::read(exe.with_extension("out")).ok());
    let _ = std::io::stdout().write_all(&said.unwrap_or_default());
    true
}

/// `<名字>.entries` 里一行一条 `条目=密码`。
fn entries(exe: &std::path::Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(exe.with_extension("entries")).unwrap_or_default();
    (text.lines().filter_map(|line| line.split_once('=')))
        .map(|(name, secret)| (name.to_string(), secret.to_string()))
        .collect()
}

/// 替身的 `keepassxc-cli`：主密码在 `keepassxc-cli.password` 里。
fn keepassxc(exe: &std::path::Path, args: &[String]) -> i32 {
    let mut typed = String::new();
    let _ = std::io::stdin().read_line(&mut typed);
    let word = std::fs::read_to_string(exe.with_extension("password")).unwrap_or_default();
    let quiet = args.iter().any(|arg| arg == "-q");
    if typed.trim_end() != word {
        if !quiet {
            eprintln!(
                "Enter password to unlock: \nInvalid credentials were provided. (HMAC mismatch)"
            );
        }
        return 1;
    }
    let entries = entries(exe);
    if args.first().is_some_and(|arg| arg == "ls") {
        entries.iter().for_each(|(name, _)| println!("{name}"));
        return 0;
    }
    match entries.iter().find(|(name, _)| Some(name) == args.last()) {
        Some((_, secret)) => println!("{secret}"),
        None => {
            eprintln!("Could not find entry.");
            return 1;
        }
    }
    0
}

/// 替身的 `op`：只认令牌 `ops_ok`；`item list` 照 `op.items` 输出。
fn onepassword(exe: &std::path::Path, args: &[String]) -> i32 {
    let fail = |said: &str| {
        eprintln!("[ERROR] 2026/01/02 03:04:05 {said}");
        1
    };
    if !std::env::var("OP_SERVICE_ACCOUNT_TOKEN").is_ok_and(|token| token == "ops_ok") {
        return fail("account is not signed in");
    }
    if args.first().is_some_and(|arg| arg == "item") {
        print!(
            "{}",
            std::fs::read_to_string(exe.with_extension("items")).unwrap_or_default()
        );
        return 0;
    }
    match entries(exe)
        .iter()
        .find(|(name, _)| Some(name) == args.last())
    {
        Some((_, secret)) => print!("{secret}"),
        None => return fail("item not found"),
    }
    0
}

/// 替身的 `ssh`：做 `-L`、`-R`（只登录）转发，都没有的是一个假的 shell。`ssh.fails` 里一段一段（空行隔开）是接下来几次登录上以后
/// 就断开时说的话，每次用掉一段。目标照 `ssh.hosts`（一行一个 `名字:端口=地址:端口`）改写，没有的连
/// 不过去。参数记进 `ssh.args`；有 `ssh.password` 的要密码；有 `ssh.deny` 的登录不上；出现 `ssh.drop` 就断开。
/// `ssh.daemons`（一行一个 `用户@名字=主目录`）里的是另一台主机，接到那个主目录的常驻进程；主目录空着的登录上以后
/// 不说话。问是什么系统的
/// （[`crate::sshx::system`]）照 `ssh.os` 答，不记参数。
fn jump(exe: &std::path::Path, args: &[String]) -> i32 {
    use std::net::{TcpListener, TcpStream};
    if args.last().is_some_and(|script| script.contains("sw_vers")) {
        print!(
            "{}",
            std::fs::read_to_string(exe.with_extension("os")).unwrap_or_default()
        );
        return 0;
    }
    let _ = std::fs::write(exe.with_extension("args"), args.join("\n"));
    if exe.with_extension("deny").exists() {
        eprintln!("ops@jump: Permission denied (publickey).");
        return 255;
    }
    if let Ok(password) = std::fs::read_to_string(exe.with_extension("password")) {
        let helper = std::env::var_os("SSH_ASKPASS").unwrap_or_default();
        let mut helper = std::process::Command::new(helper);
        // 它写在标准错误里的，和真的 ssh 一样混进来
        let typed = (helper.arg("ops@jump's password: "))
            .stderr(std::process::Stdio::inherit())
            .output();
        let typed = typed.map(|out| String::from_utf8_lossy(&out.stdout).trim_end().to_string());
        if typed.ok().as_ref() != Some(&password) {
            eprintln!("ops@jump: Permission denied (password).");
            return 255;
        }
    }
    let login = "Authenticated to jump ([127.0.0.1]:22) using \"publickey\".";
    let drop = exe.with_extension("drop");
    let until_dropped = || {
        while std::fs::remove_file(&drop).is_err() {
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("Connection to jump closed by remote host.");
        255
    };
    let fails = exe.with_extension("fails");
    if let Ok(text) = std::fs::read_to_string(&fails) {
        let (first, rest) = text.split_once("\n\n").unwrap_or((&text, ""));
        let _ = match rest.is_empty() {
            true => std::fs::remove_file(&fails),
            false => std::fs::write(&fails, rest),
        };
        eprintln!("{login}\n{first}");
        return 255;
    }
    let daemons = std::fs::read_to_string(exe.with_extension("daemons")).unwrap_or_default();
    let other = (daemons.lines())
        .filter_map(|line| line.split_once('='))
        .find(|(name, _)| args.iter().any(|arg| arg == name));
    let mode = ["--connect", "--attach"].into_iter().find(|mode| {
        let script = args.last();
        script.is_some_and(|script| script.contains(mode))
    });
    if let (Some((_, home)), Some(mode)) = (other, mode) {
        eprintln!("{login}");
        if home.is_empty() {
            return until_dropped();
        }
        println!("KUAID-START");
        let mut kuaid = std::process::Command::new(std::env::var_os("FR_TEST_KUAID").unwrap());
        let done = kuaid.arg(mode).env("FR_KUAID_HOME", home).status();
        return done.ok().and_then(|done| done.code()).unwrap_or(1);
    }
    // 名单里同步来的、没登记的主机：连不上，不开假的 shell 让它等到超时
    if mode.is_some() && !daemons.is_empty() {
        eprintln!("ssh: connect to host unknown port 22: Connection refused");
        return 255;
    }
    if args.iter().any(|arg| arg == "-R") {
        eprintln!("{login}");
        return until_dropped();
    }
    let Some(rule) = args.iter().skip_while(|arg| *arg != "-L").nth(1) else {
        eprintln!("{login}");
        shell();
    };
    let Some((port, target)) =
        (rule.strip_prefix("127.0.0.1:")).and_then(|rule| rule.split_once(':'))
    else {
        return 1;
    };
    let Ok(listener) = TcpListener::bind(format!("127.0.0.1:{port}")) else {
        eprintln!("bind [127.0.0.1]:{port}: Address already in use");
        return 255;
    };
    eprintln!("{login}");
    let (hosts, target) = (exe.with_extension("hosts"), target.to_string());
    std::thread::spawn(move || {
        for near in listener.incoming().flatten() {
            let hosts = std::fs::read_to_string(&hosts).unwrap_or_default();
            let place = (hosts.lines())
                .filter_map(|line| line.split_once('='))
                .find(|(name, _)| *name == target);
            let Some(far) = place.and_then(|(_, place)| TcpStream::connect(place).ok()) else {
                eprintln!("channel 2: open failed: connect failed: Connection refused");
                continue;
            };
            for (from, to) in [(&near, &far), (&far, &near)] {
                let (Ok(mut from), Ok(mut to)) = (from.try_clone(), to.try_clone()) else {
                    continue;
                };
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(std::net::Shutdown::Write);
                });
            }
        }
    });
    until_dropped()
}

/// 假的 shell：敲一行答一行，`exit <码>` 退出。
fn shell() -> ! {
    let mut line = String::new();
    loop {
        print!("inside$ ");
        let _ = std::io::stdout().flush();
        line.clear();
        if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
            std::process::exit(0);
        }
        match line.trim().strip_prefix("exit") {
            Some(code) => std::process::exit(code.trim().parse().unwrap_or(0)),
            None => println!("ran {}", line.trim()),
        }
    }
}

/// 在「里面」运行 `script`：主目录是环境变量 `FR_TEST_INSIDE` 指的那个。Linux 上真的用 sh 运行；
/// Windows 上没有 Linux 的环境，当作已经装好了（`FR_TEST_KUAID` 指的那份），照脚本做的事直接做。
fn inside(script: &str) -> Option<i32> {
    use std::process::Command;
    let home = std::env::var_os("FR_TEST_INSIDE")?;
    let kuaid = std::env::var_os("FR_TEST_KUAID")?;
    let mut cmd = match cfg!(windows) {
        false => {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script])
                .env("HOME", home)
                .env_remove("FR_KUAID_HOME");
            cmd
        }
        true if script.contains("git --version") => {
            println!("git version 2.45.1\nKUAID-MISSING Linux x86_64 1 1");
            return Some(0);
        }
        true => {
            println!("KUAID-START");
            let mut cmd = Command::new(kuaid);
            let attach = script.contains("--attach");
            cmd.arg(if attach { "--attach" } else { "--connect" })
                .env("FR_KUAID_HOME", home);
            cmd
        }
    };
    cmd.env_remove("FR_SETTINGS").env_remove("FR_TEST_PATH");
    cmd.status().ok()?.code()
}

const RULE: &str =
    "────────────────────────────────────────────────────────────────────────────────";
/// 状态行上的权限模式，照 Shift+Tab 轮换的次序。最后一种启动时没允许的轮不到。
const MODES: [(&str, &str); 5] = [
    ("⏵⏵ auto mode on (shift+tab to cycle)", "auto"),
    ("⏸ manual mode on · ? for shortcuts", "default"),
    ("⏵⏵ accept edits on (shift+tab to cycle)", "acceptEdits"),
    ("⏸ plan mode on (shift+tab to cycle)", "plan"),
    (
        "⏵⏵ bypass permissions on (shift+tab to cycle)",
        "bypassPermissions",
    ),
];
const VERSION: &str = "2.1.353";
/// `/model` 面板里的：名字、说明
const MODELS: [(&str, &str); 5] = [
    (
        "Default (recommended)",
        "Opus 5.5 · For complex work and everyday tasks",
    ),
    ("Opus", "Opus 5.5 · For complex work and everyday tasks"),
    ("Fable", "Fable 5.2 · For your toughest challenges"),
    ("Sonnet", "Sonnet 5.5 · Most efficient for simpler tasks"),
    ("Haiku", "Haiku 5.5 · Fastest for quick answers"),
];
/// `/effort` 的各档，和滑条上 `▲` 画在第几格
const EFFORTS: [(&str, usize); 5] = [
    ("low", 0),
    ("medium", 10),
    ("high", 20),
    ("xhigh", 31),
    ("max", 41),
];
const EXPORTS: [(&str, &str); 2] = [
    (
        "Copy to clipboard",
        "Copy the conversation to your system clipboard",
    ),
    (
        "Save to file",
        "Save the conversation to a file in the current directory",
    ),
];

/// 盖在输入框那里的菜单、面板：指着第几项。
#[derive(Clone, Copy)]
enum Overlay {
    Export(usize),
    Model(usize),
    Effort(usize),
    /// 换模型的再确认：要换成哪个、指着第几项
    Switch(usize, usize),
    /// `/mobile`：一张图，对话里答不了，按 Esc 关
    Mobile,
    /// `/btw`：问过的在 [`Fake::asked`] 里
    Aside,
}

/// 不在终端里问的（控制协议）：额度照 `usage.json`，没有的退出。
fn probe() {
    let usage = std::fs::read_to_string(Fake::new().dir.join("usage.json")).ok();
    let Some(usage) = usage.and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
        eprintln!("没有 usage.json");
        std::process::exit(1);
    };
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let Ok(asked) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let answer = match asked["request"]["subtype"].as_str() {
            // 不要它统计「用量花在哪些行为上」：真的要读几个 GB 的会话记录
            Some("get_usage") if asked["request"]["skip_behaviors"] == true => usage.clone(),
            _ => json!({}),
        };
        println!(
            "{}",
            json!({"type": "control_response", "response": {"subtype": "success",
                "request_id": asked["request_id"], "response": answer}})
        );
    }
}

/// 话里写的要批准的一件事：工具叫什么、参数，确认框的标题、说明、框里的字。
#[derive(Clone)]
struct Act {
    tool: &'static str,
    input: Value,
    title: &'static str,
    about: String,
    body: String,
}

/// 话里写的几件事，见文件开头；`None` 是额度用完。
fn acts(text: &str) -> std::collections::VecDeque<Option<Act>> {
    (text.lines().flat_map(|line| line.split(" // ")))
        .filter_map(|line| {
            let line = line.trim();
            if line == "full" {
                return Some(None);
            }
            let (kind, value) = line.split_once(": ")?;
            Some(Some(match kind {
                "run" => Act {
                    tool: "Bash",
                    input: json!({"command": value, "description": "Fake step"}),
                    title: "Bash command",
                    about: "Fake step".into(),
                    body: value.to_string(),
                },
                "edit" => Act {
                    tool: "Edit",
                    input: json!({"file_path": value, "old_string": "a", "new_string": "b"}),
                    title: "Edit file",
                    about: value.to_string(),
                    body: "1 -a\n1 +b".into(),
                },
                _ => return None,
            }))
        })
        .collect()
}

struct Fake {
    dir: PathBuf,
    /// 启动时的目录，记录文件照它放；现在在哪
    cwd: String,
    at: String,
    session: String,
    /// 屏幕上的对话（一行一项）
    log: Vec<String>,
    draft: Vec<String>,
    /// 附过的图，第几张就是记号里的几
    pictures: Vec<PathBuf>,
    /// 粘贴的分几次读到：收全以前先攒着
    held: Vec<u8>,
    queued: Vec<String>,
    /// 在干的那一句、什么时候做完
    working: Option<(String, Instant, Instant)>,
    /// 弹着确认框：等回答的那一句
    asking: Option<String>,
    /// 在等批准的是哪一件；没有的是 `echo fake`
    act: Option<Act>,
    todo: std::collections::VecDeque<Option<Act>>,
    overlay: Option<Overlay>,
    /// `/btw` 问过的几条，最后一条什么时候答完
    asked: Vec<String>,
    answers: Instant,
    /// 画着认不出的界面（`/blur`）
    blurred: bool,
    model: usize,
    effort: usize,
    /// 答过话：对话有了缓存，换模型要再问
    replied: bool,
    mode: usize,
    /// 能不能轮到「完全访问」。话里写着要批准的，在哪种模式下都问
    full: bool,
    /// 全屏的画法
    alt: bool,
    /// 记录里上一行的编号
    last: Option<String>,
    lines: u64,
    work: Duration,
    /// 上次画的：窗口多大、写了什么
    drawn: Option<(u16, u16, String)>,
    /// 命令行上 `--` 后面带的第一句话：画出界面以后开始干
    first: Option<String>,
    /// 雪下到第几下了
    flakes: usize,
    /// 派出去、还在跑的子任务
    mates: Vec<String>,
    /// 正看着的子任务；没有是主对话
    shown: Option<String>,
    /// 底下的列表里指着第几行（头一行是主对话）
    pointed: Option<usize>,
}

fn uuid(seed: u64) -> String {
    let pid = std::process::id() as u64;
    format!("fa4e0000-0000-4000-8000-{:04x}{:08x}", pid & 0xffff, seed)
}

pub(super) fn stamp() -> String {
    let ms = fr_core::store::now_ms();
    let at = fr_core::schedule::Wall::from_minutes((ms / 60_000) as i64);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        at.year,
        at.month,
        at.day,
        at.hour,
        at.minute,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// 目录 `cwd` 的记录放在配置目录 `dir` 的哪里。
fn records_dir(dir: &std::path::Path, cwd: &str) -> PathBuf {
    let name: String = (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    dir.join("projects").join(name)
}

impl Fake {
    fn new() -> Fake {
        let home = fr_core::dir::home();
        let here = std::env::current_dir().ok();
        // 和真的一样：命令行 `--settings` 里的先于环境变量
        let args: Vec<String> = std::env::args().collect();
        let set = (fr_core::task::settings_env(&args, here.as_deref()).into_iter())
            .find(|(name, _)| name == "CLAUDE_CONFIG_DIR")
            .map(|(_, value)| value)
            .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
            .filter(|dir| !dir.is_empty());
        let dir = match set {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(home).join(".claude"),
        };
        let cwd = here
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        let work = std::env::var("FAKE_CLAUDE_WORK")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .unwrap_or(1500);
        // 启动参数和真的一样：模型、思考深度、权限模式，`--` 后面是第一句话
        let value = |flag: &str| {
            (args.iter().position(|arg| arg == flag))
                .and_then(|at| args.get(at + 1))
                .map(|value| value.to_lowercase())
        };
        let model = value("--model").and_then(|want| {
            (MODELS.iter()).position(|(name, _)| {
                name.split(' ').next().unwrap_or_default().to_lowercase() == want
            })
        });
        let effort =
            value("--effort").and_then(|want| EFFORTS.iter().position(|(name, _)| *name == want));
        // 和真的一样：写了跳过确认的不看 `--permission-mode`
        let has = |flag: &str| args.iter().any(|arg| arg == flag);
        let skip = has("--dangerously-skip-permissions");
        let mode = match skip {
            true => Some(MODES.len() - 1),
            false => value("--permission-mode")
                .and_then(|want| MODES.iter().position(|(_, id)| id.to_lowercase() == want)),
        };
        let full = skip || has("--allow-dangerously-skip-permissions");
        let first = (args.iter().position(|arg| arg == "--"))
            .and_then(|at| args.get(at + 1))
            .filter(|text| !text.trim().is_empty())
            .cloned();
        // 恢复：接着那份记录写；这个目录里没有的和真的一样报错退出
        let resume =
            (args.iter().position(|arg| arg == "--resume")).and_then(|at| args.get(at + 1));
        let last = resume.map(|id| {
            let file = records_dir(&dir, &cwd).join(format!("{id}.jsonl"));
            let text = std::fs::read_to_string(file).unwrap_or_else(|_| {
                eprintln!("No conversation found with session ID: {id}");
                std::process::exit(1);
            });
            (text.lines().rev())
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .find_map(|line| line["uuid"].as_str().map(str::to_string))
        });
        // 开的时候定好会话号的（在容器里运行时，外面靠它找记录）
        let given =
            (args.iter().position(|arg| arg == "--session-id")).and_then(|at| args.get(at + 1));
        let settings = std::fs::read_to_string(dir.join("settings.json")).ok();
        let settings = settings.and_then(|text| serde_json::from_str::<Value>(&text).ok());
        // 一起来就停在一个要人答的框上
        let overlay = (dir.join("boxed").exists()).then_some(Overlay::Model(0));
        Fake {
            dir,
            at: cwd.clone(),
            cwd,
            session: resume.or(given).cloned().unwrap_or_else(|| uuid(0)),
            log: Vec::new(),
            draft: Vec::new(),
            pictures: Vec::new(),
            held: Vec::new(),
            queued: Vec::new(),
            working: None,
            asking: None,
            act: None,
            todo: Default::default(),
            overlay,
            asked: Vec::new(),
            answers: Instant::now(),
            blurred: false,
            model: model.unwrap_or(2),
            effort: effort.unwrap_or(2),
            replied: last.is_some(),
            mode: mode.unwrap_or(0),
            full,
            alt: settings.is_some_and(|set| set["tui"] == "fullscreen"),
            last: last.flatten(),
            lines: 0,
            work: Duration::from_millis(work),
            drawn: None,
            first,
            flakes: 0,
            mates: Vec::new(),
            shown: None,
            pointed: None,
        }
    }

    /// 子任务 `name` 的记录文件。
    fn mate_file(&self, name: &str) -> PathBuf {
        let dir = records_dir(&self.dir, &self.cwd).join(&self.session);
        (dir.join("subagents")).join(format!("agent-{name}.jsonl"))
    }

    /// 往子任务 `name` 的记录里写一句用户的话。
    fn tell_mate(&mut self, name: &str, text: &str) {
        self.lines += 1;
        // 接在最后一行后面：不写的话前面的都算另一条分支
        let written = std::fs::read_to_string(self.mate_file(name)).unwrap_or_default();
        let last = (written.lines().last())
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
            .map(|line| line["uuid"].clone());
        let line = json!({"type": "user", "uuid": format!("{name}-{}", uuid(self.lines)),
            "parentUuid": last, "isSidechain": true, "agentId": name, "timestamp": stamp(), "cwd": self.cwd,
            "origin": {"kind": "human"}, "message": {"role": "user", "content": text}});
        let file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.mate_file(name));
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{line}");
        }
    }

    /// 做完了的子任务不再列；正看着它的回到主对话。
    fn count_mates(&mut self) {
        let over = |name: &String| {
            let text = std::fs::read_to_string(self.mate_file(name)).unwrap_or_default();
            let last = text.lines().last().unwrap_or_default();
            last.contains("\"stop_reason\":\"end_turn\"") || last.contains("[Request interrupted")
        };
        let gone: Vec<String> = self
            .mates
            .iter()
            .filter(|name| over(name))
            .cloned()
            .collect();
        self.mates.retain(|name| !gone.contains(name));
        if self.shown.as_ref().is_some_and(|name| gone.contains(name)) {
            self.shown = None;
        }
        self.pointed = self
            .pointed
            .filter(|at| *at <= self.mates.len() && !self.mates.is_empty());
    }

    /// 开场的雪还在下：说过话就停了。
    fn snows(&self) -> bool {
        self.log.is_empty() && self.dir.join("snow").exists()
    }

    /// 登记这个进程现在的会话号、在不在干活。
    fn register(&self) {
        let status = match (&self.asking, &self.working) {
            (Some(_), _) => "waiting",
            (None, Some(_)) => "busy",
            _ => "idle",
        };
        let dir = self.dir.join("sessions");
        let _ = std::fs::create_dir_all(&dir);
        let text = json!({"pid": std::process::id(), "sessionId": self.session, "cwd": self.cwd,
            "status": status, "version": VERSION});
        let _ = std::fs::write(
            dir.join(format!("{}.json", std::process::id())),
            text.to_string(),
        );
    }

    /// 往记录里加一行，接在上一行后面。
    fn record(&mut self, mut value: Value) {
        self.lines += 1;
        let id = uuid(self.lines);
        value["uuid"] = id.clone().into();
        value["parentUuid"] = self.last.clone().map_or(Value::Null, Value::from);
        value["sessionId"] = self.session.clone().into();
        value["cwd"] = self.at.clone().into();
        value["version"] = VERSION.into();
        value["timestamp"] = stamp().into();
        self.last = Some(id);
        let dir = records_dir(&self.dir, &self.cwd);
        let _ = std::fs::create_dir_all(&dir);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{}.jsonl", self.session)));
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{value}");
        }
    }

    /// 开始干一句话：话里有 `ask` 的先问。附的图的路径不看：测试放在哪个目录都一样。
    fn start(&mut self, text: String) {
        self.log.push(format!("❯ {}", text.replace('\n', "\n  ")));
        self.log.push(String::new());
        let (content, ids) = self.content(&text);
        self.record(json!({"type": "user", "permissionMode": MODES[self.mode].1,
            "imagePasteIds": ids, "message": {"role": "user", "content": content}}));
        self.todo = acts(&text);
        if !self.todo.is_empty() {
            self.next(text);
            return;
        }
        let mut words = (text.split_whitespace()).filter(|word| !word.contains(['/', '\\']));
        if words.any(|word| word.contains("ask")) {
            self.record(json!({"type": "assistant", "message": {"role": "assistant",
                "model": "claude-fake", "content": [
                    {"type": "text", "text": "先跑一下。"},
                    {"type": "tool_use", "id": format!("toolu_{}", self.lines), "name": "Bash",
                     "input": {"command": "echo fake", "description": "Print fake"}}]}}));
            self.log.push("● 先跑一下。".into());
            self.log.push(String::new());
            self.asking = Some(text);
            return;
        }
        let mut words = text.split_whitespace();
        if let Some(dir) = words.find(|word| *word == "cd").and_then(|_| words.next()) {
            self.at = dir.to_string();
        }
        let touched = (text.split("touch ").nth(1))
            .and_then(|rest| rest.split_whitespace().next())
            .map(str::to_string);
        if let Some(path) = touched {
            let id = format!("toolu_{}", self.lines);
            self.record(json!({"type": "assistant", "message": {"role": "assistant",
                "model": "claude-fake", "content": [
                    {"type": "tool_use", "id": id, "name": "Edit",
                     "input": {"file_path": path, "old_string": "a", "new_string": "b"}}]}}));
            self.record(
                json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": "ok"}]}}),
            );
        }
        if text.contains("steps") {
            let steps = [
                ("改接口", "completed"),
                ("补测试", "in_progress"),
                ("写说明", "pending"),
            ];
            let todos = steps.map(|(text, state)| json!({"content": text, "status": state}));
            self.record(json!({"type": "assistant", "message": {"role": "assistant",
                "model": "claude-fake", "content": [
                    {"type": "tool_use", "id": format!("toolu_{}", self.lines),
                     "name": "TodoWrite", "input": {"todos": todos}}]}}));
        }
        let spawned = (text.split_once("spawn "))
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .map(str::to_string);
        if let Some(name) = spawned {
            self.spawn(&name);
        }
        let long = match &text {
            // 等人停：机器再忙也不会先答完
            text if text.contains("endless") => Duration::from_secs(600),
            text if text.contains("slow") => Duration::from_secs(8),
            _ => self.work,
        };
        self.working = Some((text, Instant::now(), Instant::now() + long));
    }

    /// 派一个起了名字的子任务到后台。
    fn spawn(&mut self, name: &str) {
        let id = format!("toolu_{}", self.lines);
        self.record(json!({"type": "assistant", "message": {"role": "assistant",
            "model": "claude-fake", "content": [
                {"type": "tool_use", "id": id, "name": "Agent", "input": {
                    "name": name, "description": "Fake errand", "prompt": "Go"}}]}}));
        self.record(json!({"type": "user",
            "toolUseResult": {"status": "teammate_spawned", "agent_id": name, "name": name},
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": "Spawned successfully."}]}}));
        self.mates.push(name.to_string());
        let dir = (records_dir(&self.dir, &self.cwd).join(&self.session)).join("subagents");
        let _ = std::fs::create_dir_all(&dir);
        let first = json!({"type": "user", "uuid": format!("{name}-0"), "isSidechain": true,
            "agentId": name, "timestamp": stamp(), "cwd": self.cwd,
            "message": {"role": "user", "content": "Go"}});
        let _ = std::fs::write(
            dir.join(format!("agent-{name}.jsonl")),
            format!("{first}\n"),
        );
        let meta =
            json!({"agentType": "general-purpose", "name": name, "description": "Fake errand"});
        let _ = std::fs::write(
            dir.join(format!("agent-{name}.meta.json")),
            meta.to_string(),
        );
    }

    /// 交给模型的：话，附了图的后面跟着图；是哪几张。
    fn content(&self, text: &str) -> (Value, Vec<usize>) {
        let ids: Vec<usize> = (1..=self.pictures.len())
            .filter(|nth| text.contains(&format!("[Image #{nth}]")))
            .collect();
        if ids.is_empty() {
            return (text.into(), ids);
        }
        let images = ids.iter().map(|nth| {
            let bytes = std::fs::read(&self.pictures[nth - 1]).unwrap_or_default();
            json!({"type": "image", "source": {"type": "base64",
                "media_type": "image/png", "data": fr_core::b64::encode(&bytes)}})
        });
        let parts = std::iter::once(json!({ "type": "text", "text": text })).chain(images);
        (parts.collect(), ids)
    }

    /// 单独贴进来的一个图片路径换成附件的记号，和真的一样；别的照原样。配置目录里有 `blind` 时一律照原样。
    fn pasted(&mut self, text: &str) -> String {
        let path = PathBuf::from(text.trim());
        let picture = path.extension().is_some_and(|kind| kind == "png") && path.is_file();
        if !picture || self.dir.join("blind").exists() {
            return text.to_string();
        }
        self.pictures.push(path);
        let apart = match self.draft.last() {
            Some(line) if !line.is_empty() && !line.ends_with(' ') => " ",
            _ => "",
        };
        format!("{apart}[Image #{}]", self.pictures.len())
    }

    /// 话里写的下一件事；没有了就答完。
    fn next(&mut self, text: String) {
        let Some(act) = self.todo.pop_front() else {
            self.working = Some((text, Instant::now(), Instant::now() + self.work));
            return;
        };
        let Some(act) = act else {
            let said = "You've hit your session limit · resets 5pm (UTC)";
            self.record(json!({"type": "assistant", "isApiErrorMessage": true,
                "message": {"role": "assistant", "model": "<synthetic>",
                    "content": [{"type": "text", "text": said}]}}));
            self.log.push(format!("  ⎿  {said}"));
            self.log.push(String::new());
            self.todo.clear();
            return;
        };
        self.record(json!({"type": "assistant", "message": {"role": "assistant",
            "model": "claude-fake", "content": [{"type": "tool_use",
                "id": format!("toolu_{}", self.lines), "name": act.tool, "input": act.input}]}}));
        self.asking = Some(text);
        self.act = Some(act);
    }

    /// 在 `acts.log` 里记一行。
    fn wrote(&self, line: &str) {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("acts.log"));
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{line}");
        }
    }

    /// 批了、拒绝了话里写的那件事。
    fn acted(&mut self, text: String, act: Act, allowed: bool) {
        let what = match act.tool {
            "Edit" => act.about.clone(),
            _ => act.body.clone(),
        };
        let mark = if allowed { '+' } else { '-' };
        self.wrote(&format!("{mark} {what}"));
        let id = format!("toolu_{}", self.lines - 1);
        let said = match allowed {
            true => "ok",
            false => "The user doesn't want to proceed with this tool use.",
        };
        self.record(
            json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": said, "is_error": !allowed}]}}),
        );
        if allowed {
            self.next(text);
            return;
        }
        // 和真的一样：拒绝了就停下，等人说怎么办
        self.todo.clear();
        self.record(
            json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "text", "text": "[Request interrupted by user for tool use]"}]}}),
        );
        self.log.push("  ⎿  Denied".into());
        self.log.push(String::new());
    }

    /// 这一轮做完：回一句，写一轮结束，接着做排着的。
    fn finish(&mut self, interrupted: bool) {
        let Some((text, since, _)) = self.working.take() else {
            return;
        };
        if interrupted {
            self.record(
                json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "[Request interrupted by user]"}]}}),
            );
            self.log
                .push("∷ Interrupted · What should Claude do instead?".into());
        } else {
            let reply = format!("收到：{text}");
            let model = format!("claude-fake-{}", self.model_id());
            self.record(json!({"type": "assistant", "message": {"role": "assistant",
                "model": model, "content": [{"type": "text", "text": reply}]}}));
            self.replied = true;
            self.record(json!({"type": "system", "subtype": "turn_duration",
                "durationMs": since.elapsed().as_millis() as u64}));
            self.log.push(format!("● {}", reply.replace('\n', "\n  ")));
            self.log.push(String::new());
            self.log
                .push(format!("✻ Worked for {}s", since.elapsed().as_secs()));
        }
        self.log.push(String::new());
        if !self.queued.is_empty() {
            let next = self.queued.remove(0);
            self.start(next);
        }
    }

    fn model_id(&self) -> String {
        (MODELS[self.model].0.split(' ').next().unwrap_or_default()).to_lowercase()
    }

    /// 菜单、面板开着时的一个键（`up`、`down`、`left`、`right`、`enter`、`esc` 或一个字）。
    fn overlay_key(&mut self, overlay: Overlay, key: &str) {
        let step = |at: usize, len: usize, back: &str, on: &str| match key {
            key if key == back => at.saturating_sub(1),
            key if key == on => (at + 1).min(len - 1),
            _ => at,
        };
        let said = |text: String| format!("  ⎿  {text}");
        self.overlay = match (overlay, key) {
            (Overlay::Export(_), "esc") => {
                self.log.push(said("Export cancelled".into()));
                None
            }
            (Overlay::Export(at), "enter") => {
                self.log.push(said(format!("Exported: {}", EXPORTS[at].0)));
                None
            }
            (Overlay::Mobile | Overlay::Aside, "esc") => None,
            (Overlay::Aside, "f") if Instant::now() >= self.answers => {
                let asked = self.asked.last().cloned().unwrap_or_default();
                self.wrote(&format!("fork: {asked}"));
                None
            }
            (Overlay::Aside, _) => Some(Overlay::Aside),
            (Overlay::Mobile, _) => Some(Overlay::Mobile),
            (Overlay::Export(at), _) => Some(Overlay::Export(step(at, 2, "up", "down"))),
            (Overlay::Model(_), "esc") => {
                let name = MODELS[self.model].0;
                self.log.push(said(format!("Kept model as {name}")));
                None
            }
            // 答过话以后换成别的模型：先再问一句
            (Overlay::Model(at), "s" | "enter") if self.replied && at != self.model => {
                Some(Overlay::Switch(at, 0))
            }
            (Overlay::Model(at), "s" | "enter") => {
                self.model = at;
                let name = MODELS[at].0;
                self.log.push(said(match key {
                    "s" => format!("Set model to {name} for this session only"),
                    _ => format!("Set model to {name}"),
                }));
                None
            }
            (Overlay::Model(at), _) => Some(Overlay::Model(step(at, MODELS.len(), "up", "down"))),
            (Overlay::Switch(model, 0), "enter") => {
                self.model = model;
                let name = MODELS[model].0;
                self.log
                    .push(said(format!("Set model to {name} for this session only")));
                None
            }
            // 「No, go back」：回到选模型的面板
            (Overlay::Switch(model, _), "enter") => Some(Overlay::Model(model)),
            (Overlay::Switch(..), "esc") => {
                let name = MODELS[self.model].0;
                self.log.push(said(format!("Kept model as {name}")));
                None
            }
            (Overlay::Switch(model, at), _) => {
                Some(Overlay::Switch(model, step(at, 2, "up", "down")))
            }
            (Overlay::Effort(_), "esc") => {
                self.log.push(said("Cancelled".into()));
                None
            }
            // 最高那一档不能存成默认：只有回车，也是只管这一个会话
            (Overlay::Effort(at), "s") if at == EFFORTS.len() - 1 => Some(Overlay::Effort(at)),
            (Overlay::Effort(at), "s" | "enter") => {
                self.effort = at;
                let name = EFFORTS[at].0;
                self.log
                    .push(said(match key == "s" || at == EFFORTS.len() - 1 {
                        true => format!("Set effort level to {name} (this session only)"),
                        false => format!("Set effort level to {name}"),
                    }));
                None
            }
            (Overlay::Effort(at), _) => {
                Some(Overlay::Effort(step(at, EFFORTS.len(), "left", "right")))
            }
        };
        if self.overlay.is_none() {
            self.log.push(String::new());
        }
    }

    fn typed(&mut self, bytes: &[u8]) -> bool {
        self.held.extend_from_slice(bytes);
        let last = |mark: &[u8]| (self.held.windows(mark.len())).rposition(|at| at == mark);
        if last(b"\x1b[200~") > last(b"\x1b[201~") {
            return true;
        }
        let text = String::from_utf8_lossy(&std::mem::take(&mut self.held)).into_owned();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("\x1b[Z") {
                let count = MODES.len() - usize::from(!self.full);
                self.mode = (self.mode + 1) % count;
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix("\x1b[200~") {
                let (pasted, tail) = after.split_once("\x1b[201~").unwrap_or((after, ""));
                let pasted = pasted.replace("\r\n", "\n").replace('\r', "\n");
                let pasted = self.pasted(&pasted);
                let mut lines = pasted.split('\n').map(str::to_string);
                if self.asking.is_none() {
                    match self.draft.last_mut() {
                        Some(last) => last.push_str(&lines.next().unwrap_or_default()),
                        None => self.draft.push(lines.next().unwrap_or_default()),
                    }
                    self.draft.extend(lines);
                }
                rest = tail;
                continue;
            }
            // 别的转义序列（方向键、焦点）：整段跳过
            if let Some(after) = rest
                .strip_prefix("\x1b[")
                .or_else(|| rest.strip_prefix("\x1bO"))
            {
                let end = after
                    .find(|c: char| c.is_ascii_alphabetic() || c == '~')
                    .map_or(after.len(), |at| at + 1);
                let arrow = match after[..end].chars().last() {
                    Some('A') => "up",
                    Some('B') => "down",
                    Some('C') => "right",
                    Some('D') => "left",
                    _ => "",
                };
                if let (Some(overlay), false) = (self.overlay, arrow.is_empty()) {
                    self.overlay_key(overlay, arrow);
                } else if self.asking.is_none()
                    && !self.mates.is_empty()
                    && self.draft.iter().all(|line| line.is_empty())
                {
                    self.pointed = match (arrow, self.pointed) {
                        ("down", None) => Some(0),
                        ("down", Some(at)) => Some((at + 1).min(self.mates.len())),
                        ("up", Some(at)) => at.checked_sub(1),
                        (_, at) => at,
                    };
                }
                rest = &after[end..];
                continue;
            }
            let Some(key) = rest.chars().next() else {
                break;
            };
            rest = &rest[key.len_utf8()..];
            if let (Some(overlay), false) = (self.overlay, matches!(key, '\x03' | '\x04')) {
                let name = match key {
                    '\r' => "enter".to_string(),
                    '\x1b' => "esc".to_string(),
                    other => other.to_string(),
                };
                self.overlay_key(overlay, &name);
                continue;
            }
            match (key, self.asking.is_some()) {
                // Ctrl+C、Ctrl+D：退出
                ('\x03' | '\x04', _) => return false,
                ('1' | '2', true) => {
                    let text = self.asking.take().unwrap_or_default();
                    if let Some(act) = self.act.take() {
                        self.acted(text, act, key == '1');
                        continue;
                    }
                    match key {
                        '1' => {
                            self.working = Some((text, Instant::now(), Instant::now() + self.work))
                        }
                        _ => self.log.push("  ⎿  Denied".into()),
                    }
                }
                ('\x1b', true) => {
                    self.asking = None;
                    self.act = None;
                    self.log.push("  ⎿  Cancelled".into());
                }
                (_, true) => {}
                ('\x15', _) => match self.draft.last_mut() {
                    Some(last) if !last.is_empty() => last.clear(),
                    Some(_) => drop(self.draft.pop()),
                    None => {}
                },
                ('\x7f' | '\x08', _) => match self.draft.last_mut() {
                    Some(last) if !last.is_empty() => drop(last.pop()),
                    Some(_) => drop(self.draft.pop()),
                    None => {}
                },
                ('\r', _) => {
                    // 真的也去掉末尾的空白
                    let said = self.draft.join("\n").trim_end().to_string();
                    self.draft.clear();
                    if let (true, Some(at)) = (said.is_empty(), self.pointed) {
                        self.shown = at.checked_sub(1).map(|at| self.mates[at].clone());
                        continue;
                    }
                    if let (false, Some(name)) = (said.is_empty(), self.shown.clone()) {
                        self.tell_mate(&name, &said);
                        continue;
                    }
                    self.blurred = said.trim() == "/blur";
                    if self.blurred {
                        continue;
                    }
                    // 干活时也开得了；只有 `/btw` 的重新打开上一条
                    if let Some(rest) = said.trim().strip_prefix("/btw") {
                        if !rest.trim().is_empty() {
                            self.asked.push(rest.trim().to_string());
                            self.answers = Instant::now() + Duration::from_millis(600);
                        }
                        self.overlay = (!self.asked.is_empty()).then_some(Overlay::Aside);
                        continue;
                    }
                    let open = match said.trim() {
                        "/export" => Some(Overlay::Export(0)),
                        "/mobile" => Some(Overlay::Mobile),
                        "/model" => Some(Overlay::Model(self.model)),
                        "/effort" => Some(Overlay::Effort(self.effort)),
                        _ => None,
                    };
                    if open.is_some() && self.working.is_none() {
                        self.log.push(format!("❯ {}", said.trim()));
                        self.overlay = open;
                        continue;
                    }
                    match (said.trim().is_empty(), self.working.is_some()) {
                        (true, _) => {}
                        (false, true) => self.queued.push(said),
                        (false, false) => self.start(said),
                    }
                }
                ('\x1b', _) if self.pointed.is_some() => self.pointed = None,
                ('\x1b', _) if self.shown.is_some() => {
                    let name = self.shown.clone().unwrap_or_default();
                    self.tell_mate(&name, "[Request interrupted by user]");
                    let meta = self.mate_file(&name).with_extension("meta.json");
                    let over = json!({"agentType": "general-purpose", "name": name,
                        "description": "Fake errand", "finished": true});
                    let _ = std::fs::write(meta, over.to_string());
                }
                ('\x1b', _) if self.working.is_some() => self.finish(true),
                // Ctrl+X Ctrl+S：排着的马上交，手上的转到后台
                ('\x13', _) if self.working.is_some() && !self.queued.is_empty() => {
                    self.working = None;
                    let next = std::mem::take(&mut self.queued);
                    for said in &next[..next.len() - 1] {
                        let (content, ids) = self.content(said);
                        self.record(json!({"type": "user", "imagePasteIds": ids,
                            "message": {"role": "user", "content": content}}));
                    }
                    self.start(next.last().cloned().unwrap_or_default());
                }
                (other, _) if !other.is_control() => match self.draft.last_mut() {
                    Some(last) => last.push(other),
                    None => self.draft.push(other.to_string()),
                },
                _ => {}
            }
        }
        true
    }

    fn draw(&mut self) {
        let (cols, rows) = crate::cli::tty::size().unwrap_or((100, 30));
        let rule: String = RULE
            .chars()
            .cycle()
            .take(cols.max(20) as usize - 1)
            .collect();
        let mut lines: Vec<String> = vec![
            format!(" ▐▛███▜▌   Claude Code v{VERSION}"),
            "▝▜█████▛▘  Fake 1.0 · Test".into(),
            format!("  ▘▘ ▝▝    {}", self.cwd),
            String::new(),
        ];
        if self.snows() {
            let flake = |row: usize, col: usize| (col * 7 + row * 3) % 23 == self.flakes % 23;
            lines.extend((0..4).map(|row| -> String {
                let row = |col| if flake(row, col) { '*' } else { ' ' };
                (0..cols.min(60) as usize).map(row).collect()
            }));
        }
        lines.extend(
            self.log
                .iter()
                .flat_map(|line| line.split('\n').map(str::to_string)),
        );
        let frame = lines.len();
        if self.blurred {
            lines.push("A brand new interface".into());
            lines.push("[ ] nobody has seen this before".into());
        } else if let Some(overlay) = self.overlay {
            let listed = |rows: &[(&str, &str)], at: usize, numbered: bool, tick: Option<usize>| {
                let width = (rows.iter().map(|(name, _)| name.chars().count() + 2))
                    .max()
                    .unwrap_or(0);
                (rows.iter().enumerate())
                    .map(|(index, (name, about))| {
                        let name = match tick == Some(index) {
                            true => format!("{name} ✔"),
                            false => name.to_string(),
                        };
                        let number = match numbered {
                            true => format!("{}. ", index + 1),
                            false => String::new(),
                        };
                        let pointer = match index == at {
                            true => "❯ ",
                            false => "  ",
                        };
                        format!("  {pointer}{number}{name:<width$}  {about}")
                            .trim_end()
                            .to_string()
                    })
                    .collect::<Vec<String>>()
            };
            lines.push(rule.clone());
            match overlay {
                Overlay::Export(at) => {
                    lines.extend(["  Export conversation".to_string(), String::new()]);
                    lines.extend(listed(&EXPORTS, at, false, None));
                    lines.push(String::new());
                    lines.push("  ↑/↓ to navigate · enter to select · esc to cancel".into());
                }
                Overlay::Mobile => lines.extend(
                    [
                        "  Get the Claude app on your phone",
                        "",
                        "  Scan the QR code, or visit claude.ai/mobile",
                        "  esc to close",
                        "",
                        "    █▀▀▀▀▀█ ▄███ █▀▀▀▀▀█",
                        "    █ ███ █ ▀▄ ▀ █ ███ █",
                        "    ▀▀▀▀▀▀▀ █ █  ▀▀▀▀▀▀▀",
                    ]
                    .map(String::from),
                ),
                Overlay::Aside => {
                    lines.pop();
                    lines.push("▔".repeat(cols as usize));
                    lines.extend(self.asked.iter().map(|one| format!("  /btw {one}")));
                    lines.push(String::new());
                    if Instant::now() < self.answers {
                        lines.extend(["    · Answering…", "", "  esc to close"].map(String::from));
                    } else {
                        let asked = self.asked.last().cloned().unwrap_or_default();
                        lines.push(format!("    旁边答：{asked}"));
                        lines.extend(["", "    - 甲", "    - 乙", ""].map(String::from));
                        lines.push("  c to copy · f to fork · esc to close".into());
                    }
                }
                Overlay::Model(at) => {
                    lines.extend([
                        "  Select model".to_string(),
                        "  Your pick is the default for new sessions. For other models, use --model."
                            .to_string(),
                        String::new(),
                    ]);
                    lines.extend(listed(&MODELS, at, true, Some(self.model)));
                    lines.extend([
                        String::new(),
                        "  ● High effort ←/→ to adjust".to_string(),
                        String::new(),
                        "  ↑/↓ to navigate · s to use this session only · enter to save · esc to cancel"
                            .to_string(),
                    ]);
                }
                Overlay::Effort(at) => {
                    let pad = " ".repeat(29);
                    let line: String = (0..42)
                        .map(|col| match col == EFFORTS[at].1 {
                            true => '▲',
                            false => '─',
                        })
                        .collect();
                    let top = at == EFFORTS.len() - 1;
                    lines.extend([
                        "  Effort".to_string(),
                        String::new(),
                        format!("{pad}Faster                             Smarter"),
                        format!("{pad}{line}      Ultracode  off"),
                        format!("{pad}low     medium     high     xhigh      max      tab to toggle"),
                        String::new(),
                        match top {
                            true => "     May use excessive tokens. Use sparingly for the hardest tasks.".to_string(),
                            false => String::new(),
                        },
                    ]);
                    if top {
                        lines.push(String::new());
                    }
                    lines.push(match top {
                        true => "  ←/→ to adjust · enter to use this session only · esc to cancel".to_string(),
                        false => "  ←/→ to adjust · s to use this session only · enter to save · esc to cancel"
                            .to_string(),
                    });
                }
                Overlay::Switch(model, at) => {
                    let name = MODELS[model].0;
                    let yes = format!("Yes, switch to {name}");
                    lines.extend([
                        "  Switch model?".to_string(),
                        "  Your next response will be slower and use more tokens".to_string(),
                        String::new(),
                        format!("  This conversation is cached for the current model. Switching to {name} means the full history gets re-read."),
                        String::new(),
                    ]);
                    lines.extend(listed(
                        &[(yes.as_str(), ""), ("No, go back", "")],
                        at,
                        true,
                        None,
                    ));
                    lines.push(String::new());
                    lines.push("  enter to confirm · esc to cancel".into());
                }
            }
        } else if let Some(act) = &self.act {
            let dashed = "╌".repeat(rule.chars().count());
            lines.extend([
                rule.clone(),
                format!(" {}", act.title),
                format!(" {}", act.about),
                String::new(),
                dashed.clone(),
            ]);
            lines.extend(match act.tool {
                "Bash" => guttered(&act.body, cols as usize),
                _ => act.body.lines().map(|line| format!(" {line}")).collect(),
            });
            lines.extend([dashed, String::new()]);
            lines.extend(
                [
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. No",
                    "",
                    " tab to amend · esc to cancel",
                ]
                .map(str::to_string),
            );
        } else if self.asking.is_some() {
            lines.extend(
                [
                    rule.as_str(),
                    " Bash command",
                    "",
                    "   echo fake",
                    "   Print fake",
                    "",
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. No",
                    "",
                    " Esc to cancel · Tab to amend",
                ]
                .map(str::to_string),
            );
        } else {
            if self.shown.is_some() {
                lines.push("✻ Working… (3s · ↓ 10 tokens)".into());
                lines.push(String::new());
            } else if let Some((_, since, _)) = &self.working {
                let secs = since.elapsed().as_secs();
                if let Some(last) = self.queued.last() {
                    lines.push(format!("❯ {last}"));
                    lines.push("  ⎿  Queued · ctrl+x ctrl+s to send now".into());
                    lines.push(String::new());
                }
                lines.push(format!("✻ Working… ({secs}s · ↓ 10 tokens)"));
                lines.push(String::new());
            }
            lines.push(match &self.shown {
                Some(name) => {
                    let room = rule
                        .chars()
                        .count()
                        .saturating_sub(name.chars().count() + 4);
                    let line: String = rule.chars().take(room).collect();
                    format!("{line} @{name} ─")
                }
                None => rule.clone(),
            });
            // 贴进来的太长：折成一行摘要，和真的一样
            let long = self
                .draft
                .iter()
                .map(|line| line.chars().count())
                .sum::<usize>()
                > 800;
            let summary = match self.draft.len() {
                0 | 1 => "[Pasted text #1]".to_string(),
                count => format!("[Pasted text #1 +{} lines]", count - 1),
            };
            let mut draft = match long {
                true => vec![summary],
                false => self.draft.clone(),
            };
            if self.dir.join("garble").exists() {
                for line in &mut draft {
                    *line = line.chars().skip(1).collect();
                }
            }
            match draft.split_first() {
                None if !self.queued.is_empty() => lines.push("❯ ".into()),
                None => lines.push("❯ ".into()),
                Some((first, more)) => {
                    lines.push(format!("❯ {first}"));
                    lines.extend(more.iter().map(|line| format!("  {line}")));
                }
            }
            lines.push(rule);
            let tail = match self.working.is_some() {
                true => " · esc to interrupt",
                false => "",
            };
            let left = format!("  {}{tail}", MODES[self.mode].0);
            let right = format!("● {} · /effort", EFFORTS[self.effort].0);
            let gap =
                (cols as usize).saturating_sub(left.chars().count() + right.chars().count() + 2);
            lines.push(format!("{left}{}{right}", " ".repeat(gap.max(2))));
            let all = std::iter::once(None).chain(self.mates.iter().map(Some));
            for (at, mate) in all.enumerate().filter(|_| !self.mates.is_empty()) {
                let pointer = if self.pointed == Some(at) { '❯' } else { ' ' };
                let mark = if mate == self.shown.as_ref() {
                    '●'
                } else {
                    '◯'
                };
                lines.push(match mate {
                    None => format!("{pointer} {mark} main"),
                    Some(name) => {
                        format!("{pointer} {mark} {name}  Fake errand          3s · ↓ 15 tokens")
                    }
                });
            }
        }
        // 长的自己折行：让终端折的，刚好写满一行时后面那个「清到行尾」会擦掉最后一个字
        let fold = |lines: &[String]| -> Vec<String> {
            (lines.iter())
                .flat_map(|line| folded(line, cols as usize))
                .collect()
        };
        let boxed = self.overlay.is_some() || self.asking.is_some();
        let lines = match self.alt && boxed && !self.blurred {
            true => {
                let mut out = fold(&lines[..frame]);
                out.push("▔".repeat(cols.max(20) as usize - 1));
                let room = (rows as usize).saturating_sub(4);
                let inside = fold(&lines[frame + 1..]);
                let panel = self.overlay.is_some();
                out.extend(clipped(inside, panel, room, cols as usize));
                out
            }
            false => fold(&lines),
        };
        // 只画得下的最后几行。和真的一样在原地改：不先清屏（清了再画的那一下，读屏的会看到半张画面），
        // 画面没变就不写
        let keep = lines.len().saturating_sub(rows.max(4) as usize - 1);
        let mut out = String::from("\x1b[?25l\x1b[H");
        out.push_str(&lines[keep..].join("\x1b[K\r\n"));
        out.push_str("\x1b[K\x1b[J");
        if self.drawn.as_ref() == Some(&(cols, rows, out.clone())) {
            return;
        }
        // 窗口大小变了：终端把原来的字重排过，整屏重画
        if (self.drawn.as_ref())
            .is_some_and(|(was_cols, was_rows, _)| (*was_cols, *was_rows) != (cols, rows))
        {
            out.insert_str(0, "\x1b[2J");
        }
        self.drawn = Some((cols, rows, out.clone()));
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
    }
}

/// 全屏的画法里框最多占 `room` 行，占不下的和真的一样收：确认框从顶上滚掉，写上面还有几行，再矮连后面的选项
/// 也收起来；面板（`panel`）先收选项，写还有几项，再从底下裁掉。
fn clipped(lines: Vec<String>, panel: bool, room: usize, cols: usize) -> Vec<String> {
    let Some(over) = lines.len().checked_sub(room).filter(|over| *over > 0) else {
        return lines;
    };
    let option = |line: &String| {
        let text = line.trim_start().trim_start_matches("❯ ");
        (text.split_once(". "))
            .is_some_and(|(number, _)| number.chars().all(|c| c.is_ascii_digit()))
    };
    // 选项是最后连着的那几行
    let end = lines.iter().rposition(option).map_or(0, |at| at + 1);
    let count = lines[..end]
        .iter()
        .rev()
        .take_while(|line| option(line))
        .count();
    let (head, rest) = lines.split_at(end - count);
    let (options, tail) = rest.split_at(count);
    let mut out;
    if !panel {
        let keep = room.saturating_sub(5).clamp(1, count);
        let left = head.len().min(room.saturating_sub(keep + 2));
        let gone = head.len() - left;
        out = head[gone..].to_vec();
        out.extend_from_slice(&options[..keep]);
        if keep > 1 && keep < count {
            *out.last_mut().unwrap() = format!("   ↓ {keep}. …");
        }
        let plural = if gone == 1 { "" } else { "s" };
        out.push(format!(" ↑ {gone} more line{plural}"));
        out.extend(tail.last().cloned());
        return out;
    }
    out = head.to_vec();
    if count > 0 {
        let marked = count > 2;
        let keep = count - (over + usize::from(marked)).min(count - 1);
        let at = options.iter().position(|line| line.contains('❯'));
        let from = at.unwrap_or(0).saturating_sub(keep - 1);
        if marked && from > 0 {
            out.push(format!("    ↑ {from} more"));
        }
        out.extend_from_slice(&options[from..from + keep]);
        if marked && from + keep < count {
            out.push(format!("    ↓ {} more", count - from - keep));
        }
    }
    out.extend_from_slice(tail);
    if out.len() > room {
        out.truncate(room);
        if let Some(last) = out.last_mut() {
            let pad = (cols.saturating_sub(3)).saturating_sub(last.chars().count());
            last.push_str(&format!("{}↓", " ".repeat(pad)));
        }
    }
    out
}

/// `line` 按显示宽度折成几行，每行最多 `cols - 1` 格，折下来的和真的一样缩进两格。
fn folded(line: &str, cols: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar as _;
    let mut rows = vec![String::new()];
    let mut used = 0;
    for ch in line.chars() {
        let wide = ch.width().unwrap_or(0);
        if used + wide >= cols.max(20) {
            rows.push("  ".into());
            used = 2;
        }
        used += wide;
        rows.last_mut().unwrap().push(ch);
    }
    rows
}

/// 框里的命令照 2.1.357 的样子折：折在空格上，空格留在下一行开头；一个词一行放不下的从中间断开。写了几行的
/// 每行前面画 `│`。
fn guttered(body: &str, cols: usize) -> Vec<String> {
    use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};
    let room = cols.max(20) - 4;
    let mut rows: Vec<String> = Vec::new();
    for line in body.lines() {
        rows.push(String::new());
        let mut rest = line;
        while !rest.is_empty() {
            // 一个词连同它前面的空格
            let word = rest.len() - rest.trim_start_matches(' ').len();
            let end = rest[word..].find(' ').map_or(rest.len(), |at| word + at);
            let (next, more) = rest.split_at(end);
            rest = more;
            let row = rows.last_mut().unwrap();
            if row.width() + next.width() <= room {
                row.push_str(next);
            } else if next.width() <= room {
                rows.push(next.to_string());
            } else {
                for ch in next.chars() {
                    if rows.last().unwrap().width() + ch.width().unwrap_or(0) > room {
                        rows.push(String::new());
                    }
                    rows.last_mut().unwrap().push(ch);
                }
            }
        }
    }
    match rows.as_slice() {
        [one] => vec![format!(" {one}")],
        _ => rows.iter().map(|row| format!(" │ {row}")).collect(),
    }
}

/// 假程序能选的模型、思考深度、权限模式（真程序的要启动它问，测试里不问）。
pub fn caps() -> fr_core::agent::Caps {
    use fr_core::agent::{Caps, Mode, Model};
    Caps {
        models: (MODELS.iter().enumerate())
            .map(|(index, (name, about))| Model {
                id: (name.split(' ').next().unwrap_or_default()).to_lowercase(),
                name: name.to_string(),
                detail: about.to_string(),
                efforts: EFFORTS.iter().map(|(name, _)| name.to_string()).collect(),
                default: index == 0,
                ..Model::default()
            })
            .collect(),
        modes: ["supervised", "edits", "auto", "full", "plan"]
            .iter()
            .map(|id| Mode {
                id: id.to_string(),
                default: *id == "supervised",
            })
            .collect(),
        ..Caps::default()
    }
}

/// `claude fake-claude`：在这个终端里装成 Claude Code，到输入关了、按 Ctrl+C 为止。
pub fn run() {
    let Ok(_raw) = crate::cli::tty::raw() else {
        eprintln!("fake-claude 要在终端里运行");
        std::process::exit(2);
    };
    let (keys, typed) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match crate::cli::tty::read_keys(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if keys.send(buf[..read].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut fake = Fake::new();
    if fake.alt {
        print!("\x1b[?1049h");
    }
    print!("\x1b[?2004h");
    fake.register();
    fake.draw();
    if let Some(text) = fake.first.take() {
        fake.start(text);
    }
    loop {
        let tick = Duration::from_millis(if fake.snows() { 80 } else { 200 });
        match typed.recv_timeout(tick) {
            Ok(bytes) => {
                if !fake.typed(&bytes) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if (fake.working.as_ref()).is_some_and(|(_, _, until)| Instant::now() >= *until) {
            fake.finish(false);
        }
        fake.flakes = (fake.flakes + 1) * usize::from(fake.snows());
        fake.count_mates();
        fake.register();
        fake.draw();
    }
    let _ = std::fs::remove_file(
        (fake.dir.join("sessions")).join(format!("{}.json", std::process::id())),
    );
    if fake.alt {
        print!("\x1b[?1049l");
    }
    print!("\x1b[?2004l\x1b[?25h\r\n");
}

/// `codex fake-burst`：在这个终端里照 Codex 0.179 在 Windows 上的办法读按键。它收不到粘贴的标记，照按键来得快不快
/// 认粘贴，认作粘贴的，120 毫秒里的回车是换行；短的、没有空格的中文认不出来，回车就发送，Ctrl+回车什么都不做。
/// Alt+回车总是换行，Ctrl+U 清空，空的框里按 `?` 是看快捷键、不算字。发出去的（两头的空白去掉）一行行写
/// `发出 <JSON>`，框里的写在最后一行（`框 <JSON>`）；`exit` 退出。
#[cfg(windows)]
pub fn burst() {
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, GetConsoleMode, GetStdHandle,
        INPUT_RECORD, KEY_EVENT, LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, RIGHT_ALT_PRESSED,
        RIGHT_CTRL_PRESSED, ReadConsoleInputW, STD_INPUT_HANDLE, SetConsoleMode,
    };
    const FAST: Duration = Duration::from_millis(8);
    const WINDOW: Duration = Duration::from_millis(120);
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut mode = 0;
    unsafe { GetConsoleMode(input, &mut mode) };
    let raw = mode & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
    unsafe { SetConsoleMode(input, raw) };
    print!("\x1b[?2004h");
    let mut units: Vec<u16> = Vec::new();
    let mut draft = String::new();
    // 连着快快来的几个字、最后一个什么时候来的；认作粘贴到什么时候
    let (mut run, mut last) = (String::new(), None::<Instant>);
    let mut until = None::<Instant>;
    loop {
        print!("\r\x1b[2K框 {}", json!(draft));
        let _ = std::io::stdout().flush();
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        let mut read = 0;
        if unsafe { ReadConsoleInputW(input, &mut record, 1, &mut read) } == 0 {
            return;
        }
        let key = unsafe { record.Event.KeyEvent };
        if u32::from(record.EventType) != KEY_EVENT || key.bKeyDown == 0 {
            continue;
        }
        let now = Instant::now();
        let held = |bits: u32| key.dwControlKeyState & bits != 0;
        let ctrl = held(LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED);
        let alt = held(LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED);
        let unit = unsafe { key.uChar.UnicodeChar };
        if key.wVirtualKeyCode == 0x0d {
            let pasting = until.is_some_and(|until| now <= until);
            if alt || pasting {
                draft.push('\n');
                until = until.map(|_| now + WINDOW);
            } else if !ctrl {
                if draft == "exit" {
                    return;
                }
                print!("\r\x1b[2K发出 {}\r\n", json!(draft.trim()));
                draft.clear();
            }
            continue;
        }
        if ctrl && unit == 0x15 {
            draft.clear();
        }
        if unit < 0x20 || ctrl || alt {
            continue;
        }
        units.push(unit);
        let Ok(text) = String::from_utf16(&units) else {
            continue;
        };
        units.clear();
        if draft.is_empty() && text == "?" {
            continue;
        }
        if last.is_none_or(|last| now.duration_since(last) > FAST) {
            run.clear();
        }
        last = Some(now);
        run.push_str(&text);
        draft.push_str(&text);
        let many = run.chars().count();
        let looks = run.is_ascii() || run.contains(char::is_whitespace) || many >= 16;
        if many >= 3 && looks || until.is_some_and(|until| now <= until) {
            until = Some(now + WINDOW);
        }
    }
}
