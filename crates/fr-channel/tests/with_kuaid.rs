//! 用真的 kuaid 测客户端这一头（[`Connection`]）：线路断了以后在路上的请求报错、不卡住；重新连上，
//! 终端还在，断线前的输出还原得出来；保存时主机上的文件被别人改过就不写；订阅推来的快照和改动
//! 还原成整份；经它通到名单里的主机时，连不上的、停用的、名单里没有的各报各的；仓库的订阅、读、
//! 拉取的操作（`repo.*`、`operation.*`）拿到的是还原好的类型。
//!
//! kuaid 那一头的常驻、升级不断终端在 `crates/kuaid/tests/` 里测；这里测的是客户端怎么对待它。
//! 和 Kuai 连本机 kuaid 一样经转接程序（`kuaid --connect`）说协议；「线路断了」是把转接程序强行
//! 结束，等于 ssh 那条连接没了，常驻进程和里面的终端都还在。
//!
//! 每个测试一个自己的主目录（`FR_KUAID_HOME`），放在 cargo 的 target/tmp 下（Defender 会拦系统
//! 临时目录里没签名的程序）。要先编好 kuaid：`cargo test --workspace` 会编，单独跑这个包前先
//! `cargo build -p kuaid`，或者用环境变量 `KUAID_BIN` 指过去。
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use fr_channel::{
    Channel, Connection, FailedAt, HostOptions, SecretKind, SecretStatus, TermItem, TermStream,
    TestSecret, local_trouble, login_failure,
};
use fr_core::operation::RemoteAsk;
use fr_core::protocol::{
    ApiError, Archived, Bundle, ErrorCode, FsExpect, FsWrite, TermInfo, TermLaunch, TermOpen,
};
use fr_core::repo::{
    BlameAsk, BlobAsk, CommitAsk, CompareAsk, DiffAsk, End, FindAsk, LogAsk, Pending, Snapshot,
    TreeAsk,
};
use fr_core::store::{Op, Server, Store};
use fr_core::tasks::TaskFile;
use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};

const TIMEOUT: Duration = Duration::from_secs(90);

fn kuaid_bin() -> PathBuf {
    if let Some(bin) = std::env::var_os("KUAID_BIN") {
        return PathBuf::from(bin);
    }
    // kuaid.exe 在 target/<档> 下。测试程序原来在 target/<档>/deps 下，rustc 1.100 起在
    // target/<档>/build/<包>/<哈希>/ 下面，所以往上逐级找
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join("kuaid.exe"))
        .find(|bin| bin.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{} 的上级目录里没有 kuaid.exe：先 cargo build -p kuaid",
                exe.display()
            )
        })
}

/// 一个临时的主目录，里面按客户端上传的样子装着 kuaid。丢弃时让常驻进程退出、删掉目录。
struct Home {
    dir: PathBuf,
    exe: PathBuf,
}

impl Home {
    fn new() -> Home {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // CARGO_TARGET_DIR 写成 target/xxx 时这里是正反斜杠混着的，`cut` 按进程的路径找不到，
        // 逐段重拼成反斜杠
        let tmp: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .components()
            .collect();
        let dir = tmp.join(format!(
            "with-kuaid-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        // 目录名照装出来的样子（数字开头）：不是这样的 kuaid 不替人连主机
        let build = dir.join(".kuai").join("1.0.0-test");
        std::fs::create_dir_all(&build).unwrap();
        let exe = build.join("kuaid.exe");
        let conpty = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/conpty/x64");
        for (from, to) in [
            (kuaid_bin(), exe.clone()),
            (conpty.join("conpty.dll"), build.join("conpty.dll")),
            (
                conpty.join("OpenConsole.exe"),
                build.join("OpenConsole.exe"),
            ),
        ] {
            if std::fs::hard_link(&from, &to).is_err() {
                std::fs::copy(&from, &to).unwrap();
            }
        }
        std::fs::create_dir_all(dir.join("files")).unwrap();
        Home { dir, exe }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.env("FR_KUAID_HOME", &self.dir)
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            // 不去列这台电脑真的 WSL 发行版
            .env("FR_TEST_NO_BUILTIN", "wsl-reach")
            .env_remove("SSH_AUTH_SOCK")
            .current_dir(&self.dir);
        cmd
    }

    /// 像 Kuai 那样连上来：经转接程序。
    fn connect(&self) -> Arc<Connection> {
        Arc::new(self.open())
    }

    /// 同 [`Self::connect`]，交出连接本身：要接着通到名单里的主机的。
    fn open(&self) -> Connection {
        let mut cmd = self.command();
        cmd.arg("--connect");
        Connection::spawn_stdio(cmd).unwrap()
    }

    /// 线路断了：强行结束这个主目录里的转接程序（常驻进程不动）。
    fn cut(&self) {
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='kuaid.exe'\" | Where-Object {{ $_.ExecutablePath -and $_.ExecutablePath.StartsWith('{dir}{sep}', 'OrdinalIgnoreCase') -and $_.CommandLine -like '*--connect*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force; $_.ProcessId }}",
            dir = self.dir.display(),
            // 带上分隔符：不然 …-1 也认得出 …-10 里的，别的测试的线路跟着断
            sep = std::path::MAIN_SEPARATOR,
        );
        let out = Command::new("powershell.exe")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &script,
            ])
            .output()
            .unwrap();
        let killed = String::from_utf8_lossy(&out.stdout);
        assert!(
            !killed.trim().is_empty(),
            "{} 里没找到转接程序：{}",
            self.dir.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn files(&self) -> String {
        self.dir.join("files").to_string_lossy().into_owned()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.command().arg("--stop").output();
        // 程序文件要等进程真的退出才删得掉
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// 等一个 future，最多等 `limit`；等不到返回 None（说明卡住了）。
fn wait<T: Send + 'static>(future: BoxFuture<'static, T>, limit: Duration) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(futures::executor::block_on(future));
    });
    rx.recv_timeout(limit).ok()
}

/// 从终端流里一直收，直到收到的输出里有 `text`。返回流（接着用）和收到的全部输出。
fn read_until(stream: TermStream, text: &str) -> (TermStream, String) {
    let wanted = text.to_string();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stream = stream;
        let mut got = Vec::new();
        while let Some(item) = futures::executor::block_on(stream.next()) {
            if let Ok(TermItem::Output(bytes)) = item {
                got.extend(bytes);
                if String::from_utf8_lossy(&got).contains(&wanted) {
                    break;
                }
            }
        }
        let _ = tx.send((stream, String::from_utf8_lossy(&got).into_owned()));
    });
    let (stream, got) = rx.recv_timeout(TIMEOUT).expect("终端里等不到要的输出");
    assert!(got.contains(text), "流结束了也没等到：{got}");
    (stream, got)
}

/// 流里的第一项：会话编号和还原的那一段有多少字节。
fn opened(stream: &mut TermStream) -> (String, bool, u64) {
    let item = futures::executor::block_on(stream.next());
    match item {
        Some(Ok(TermItem::Opened {
            term,
            created,
            restore,
        })) => (term, created, restore.iter().sum()),
        other => panic!("第一项不是 Opened：{:?}", other.map(|r| r.is_ok())),
    }
}

/// 终端里开的 shell：不读用户的配置，免得各台电脑不一样；不存输入历史，测试敲的命令不进用户的 PowerShell 历史。
/// 在 `cwd` 里开名字是 `key` 的终端（100×30，用 [`shell`]）。
fn open_term(conn: &Connection, key: &str, cwd: &str, launch: Option<TermLaunch>) -> TermStream {
    conn.term_open(&TermOpen {
        key: key.into(),
        cwd: cwd.into(),
        cols: 100,
        rows: 30,
        shell: shell(),
        launch,
        ..TermOpen::default()
    })
}

fn shell() -> Vec<String> {
    [
        "powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-Command",
        "Set-PSReadLineOption -HistorySaveStyle SaveNothing",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn 线路断了_在路上的请求报错不卡住_之后的请求马上失败() {
    let home = Home::new();
    let conn = home.connect();
    let channel = Channel::Remote(conn.clone());
    let repo = home.files();
    assert!(
        wait(
            channel.git(&repo, vec!["init".into(), "-q".into()]),
            TIMEOUT
        )
        .is_some()
    );
    // 一个自己不会回的请求，等断线来结束它。`cut` 要起 PowerShell 查进程，CI 上慢的时候要二十多秒：
    // 请求睡得比它短就先跑完了，测到的不是断线
    let napping = channel.git(
        &repo,
        ["-c", "alias.nap=!sleep 600", "nap"]
            .map(String::from)
            .to_vec(),
    );
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(futures::executor::block_on(napping).map(|_| ()));
    });
    std::thread::sleep(Duration::from_millis(500));
    home.cut();
    // 从 `cut` 回来算起（它自己用了多久不算）：转接程序已经没了，在路上的请求很快报错
    let result = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("线路断了，请求还卡着");
    assert!(result.is_err(), "线路断了，请求却报成功");
    assert!(!conn.is_alive());
    // 之后的请求发的时候就失败
    let started = Instant::now();
    let ping = wait(conn.ping(), Duration::from_secs(5)).expect("断了以后的请求卡着");
    assert!(ping.is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn 线路断了再连上_终端还在_断线前的输出还原得出来() {
    let home = Home::new();
    let conn = home.connect();
    let mut stream = open_term(&conn, "reconnect", &home.files(), None);
    let (term, created, _) = opened(&mut stream);
    assert!(created);
    // 等 shell 起来，打一句话
    let (stream, _) = read_until(stream, "PS ");
    conn.term_input(&term, b"echo ('before-' + 'cut')\r".to_vec());
    let (stream, _) = read_until(stream, "before-cut");

    home.cut();
    // 线路断了：终端流结束（报错或者没了），不卡着
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stream = stream;
        loop {
            match futures::executor::block_on(stream.next()) {
                None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("线路断了，终端流还卡着");

    // 重新连上：终端还在，接上以后还原的那一段里有断线前的输出，接着能用
    let again = home.connect();
    let list = wait(again.term_list(), TIMEOUT).unwrap().unwrap();
    assert!(list.iter().any(|t| t.term == term), "终端没了");
    let mut stream = again.term_attach(&term, 100, 30);
    let (same, created, restore) = opened(&mut stream);
    assert_eq!(same, term);
    assert!(!created);
    assert!(restore > 0);
    let (stream, got) = read_until(stream, "before-cut");
    assert!(got.len() as u64 <= restore + 4096, "还原以后才出现");
    again.term_input(&term, b"echo ('after-' + 'reconnect')\r".to_vec());
    let (_stream, _) = read_until(stream, "after-reconnect");
    assert!(wait(again.term_close(&term), TIMEOUT).unwrap().is_ok());
}

#[test]
fn 手机看着时改的大小_切走或断开后改回电脑的() {
    let home = Home::new();
    let desk = home.connect();
    let mut stream = open_term(&desk, "hold", &home.files(), None);
    let (term, _, _) = opened(&mut stream);
    let (_desk_stream, _) = read_until(stream, "PS ");
    let size = || {
        let list = wait(desk.term_list(), TIMEOUT).unwrap().unwrap();
        let info = list.iter().find(|info| info.term == term).unwrap();
        (info.cols, info.rows)
    };
    let back_to_desk = || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while size() != (100, 30) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(size(), (100, 30));
    };

    // 手机先改大小再只看地接上；切走（流丢掉）以后过一会儿改回电脑的
    let phone = home.connect();
    phone.term_hold(&term, 40, 20);
    let mut view = phone.term_view(&term);
    opened(&mut view);
    assert_eq!(size(), (40, 20));
    drop(view);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(size(), (40, 20), "刚切走（可能是重接）");
    back_to_desk();

    // 连接断了（流还拿着）：一样改回去
    phone.term_hold(&term, 40, 20);
    let mut view = phone.term_view(&term);
    opened(&mut view);
    assert_eq!(size(), (40, 20));
    drop(phone);
    back_to_desk();
    drop(view);
    assert!(wait(desk.term_close(&term), TIMEOUT).unwrap().is_ok());
}

#[test]
fn 新开的会话带着要输入的命令_第一句话原样给到程序() {
    let home = Home::new();
    let conn = home.connect();
    // 用 git 当程序（原生程序，经 PowerShell 的原生传参）：屏幕上输入的那一行里只有变量名，
    // 输出里出现了原文（引号没被拆开）才说明给到了。PowerShell 里只有运行完就退出的程序作为参数传
    let prompt = "first words & \"quoted\" $notvar";
    let launch = TermLaunch {
        launch: fr_core::task::Launch {
            command: "git rev-parse --sq-quote".into(),
            prompt: fr_core::task::PromptVia::Arg,
            prompt_flag: String::new(),
            exits: true,
        },
        prompt: prompt.into(),
        repo_vars: false,
    };
    let mut stream = open_term(&conn, "launch", &home.files(), Some(launch));
    let (term, created, _) = opened(&mut stream);
    assert!(created);
    let (_stream, got) = read_until(stream, prompt);
    assert!(
        got.contains("KUAI_TASK_PROMPT"),
        "没看到输入的那一行：{got}"
    );
    assert!(wait(conn.term_close(&term), TIMEOUT).unwrap().is_ok());
}

#[test]
fn 保存时主机上的文件被别人改过_不写_按新的样子再存才写() {
    let home = Home::new();
    let channel = Channel::Remote(home.connect());
    let repo = home.files();
    let path = Path::new(&repo).join("a.txt");
    std::fs::write(&path, "打开时的内容\n").unwrap();
    let stat = wait(channel.fs_stat(&repo, "a.txt"), TIMEOUT)
        .unwrap()
        .unwrap();
    let opened_as = FsExpect::from(stat);

    // 编辑的这会儿，别的程序改了它（长度也变了，不靠修改时间的精度）
    std::fs::write(&path, "别人改过的内容，长一点\n").unwrap();
    let params = |expect| FsWrite {
        repo: repo.clone(),
        path: "a.txt".into(),
        create: false,
        expect: Some(expect),
    };
    let written = wait(
        channel.fs_write(params(opened_as), "我的修改\n".as_bytes().to_vec()),
        TIMEOUT,
    )
    .unwrap()
    .unwrap();
    assert!(written.conflict, "别人改过了还写");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "别人改过的内容，长一点\n"
    );

    // 冲突时回来的是磁盘上现在的样子：按它再存就写进去了
    let written = wait(
        channel.fs_write(
            params(FsExpect::from(written.stat)),
            "我的修改\n".as_bytes().to_vec(),
        ),
        TIMEOUT,
    )
    .unwrap()
    .unwrap();
    assert!(!written.conflict);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "我的修改\n");
}

/// 提交走的是「边执行边回输出、说明从标准输入给」这一路（`git_progress_with_input`）：经 kuaid 时
/// 说明作为请求带的字节发过去。提交成了、说明没丢，钩子的输出当进度回来。
#[test]
fn 流式执行时标准输入照样送到_提交的说明和钩子的输出都对() {
    use fr_channel::StreamItem;

    let home = Home::new();
    let channel = Channel::Remote(home.connect());
    let repo = home.files();
    let git = |args: &[&str]| {
        let out = wait(
            channel.git(&repo, args.iter().map(|arg| arg.to_string()).collect()),
            TIMEOUT,
        )
        .expect("git 卡住了")
        .unwrap();
        assert!(out.success(), "git {args:?}：{}", out.stderr);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@example.com"]);
    std::fs::write(Path::new(&repo).join("a.txt"), "1\n").unwrap();
    git(&["add", "a.txt"]);
    // 钩子说一句话（git 把提交钩子的标准输出并进标准错误）
    let hook = Path::new(&repo)
        .join(".git")
        .join("hooks")
        .join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho hook-says-hello\n").unwrap();

    let message = "第一行\n\n正文，带中文";
    let stream = channel.git_progress_with_input(
        &repo,
        ["commit", "-F", "-"].map(String::from).to_vec(),
        Some(message.as_bytes().to_vec()),
    );
    let items = wait(Box::pin(stream.collect::<Vec<_>>()), TIMEOUT).expect("提交卡住了");
    let mut said = Vec::new();
    let mut done = None;
    for item in items {
        match item.expect("流里出了错") {
            StreamItem::Progress(chunk) => said.extend(chunk),
            StreamItem::Chunk(_) => {}
            StreamItem::Done(out) => done = Some(out),
        }
    }
    let done = done.expect("流结束了没有结果");
    assert!(done.success(), "提交没成：{}", done.stderr);
    assert!(
        String::from_utf8_lossy(&said).contains("hook-says-hello"),
        "钩子的输出没当进度回来：{}",
        String::from_utf8_lossy(&said)
    );
    assert_eq!(git(&["log", "-1", "--format=%B"]).trim(), message);
}

/// 从订阅流里一直收，直到收到的那份满足 `want`。返回流（接着用）和那一份。
fn next_until<S, T>(stream: S, want: impl Fn(&T) -> bool + Send + 'static) -> (S, T)
where
    S: futures::Stream<Item = anyhow::Result<T>> + Unpin + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stream = stream;
        while let Some(item) = futures::executor::block_on(stream.next()) {
            match item {
                Ok(item) if want(&item) => {
                    let _ = tx.send(Ok((stream, item)));
                    return;
                }
                Ok(_) => {}
                Err(err) => {
                    let _ = tx.send(Err(format!("{err:#}")));
                    return;
                }
            }
        }
    });
    match rx.recv_timeout(TIMEOUT).expect("订阅流里等不到要的那一份") {
        Ok(got) => got,
        Err(err) => panic!("订阅流报错：{err}"),
    }
}

#[test]
fn 订阅推来的快照和改动_还原成和主机上一样的整份() {
    let home = Home::new();
    let conn = home.connect();
    let other = home.connect();
    let (state, sessions) = (conn.state_watch(), conn.term_watch());
    let (archives, tasks) = (conn.archive_watch(), conn.task_watch());

    // 主机状态：另一条连接改了，这边收到改动，照做以后和改完的一样
    let (state, _) = next_until(state, |_: &Store| true);
    let ops = vec![
        Op::AddWorkspace {
            id: "w1".into(),
            name: "demo".into(),
        },
        Op::AddRepo { path: home.files() },
    ];
    let applied = wait(other.state_apply(ops), TIMEOUT).unwrap().unwrap();
    let version = applied.version;
    let (_state, now) = next_until(state, move |store: &Store| store.version == version);
    assert_eq!(now, applied);

    // 会话列表：开了出现；存成归档以后从列表里没了，归档多一条
    let (sessions, _) = next_until(sessions, |_: &Vec<TermInfo>| true);
    let (archives, before) = next_until(archives, |_: &Vec<Archived>| true);
    assert!(before.is_empty());
    let mut stream = open_term(&conn, "watched", &home.files(), None);
    let (term, _, _) = opened(&mut stream);
    let (_stream, _) = read_until(stream, "PS ");
    let id = term.clone();
    let listed = move |list: &Vec<TermInfo>| list.iter().any(|t| t.term == id);
    let (sessions, _) = next_until(sessions, listed);
    let saved = wait(conn.term_archive(&term, "demo"), TIMEOUT)
        .unwrap()
        .unwrap();
    let id = term.clone();
    next_until(sessions, move |list: &Vec<TermInfo>| {
        list.iter().all(|t| t.term != id)
    });
    let (_archives, list) = next_until(archives, |list: &Vec<Archived>| !list.is_empty());
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].id.as_str(), list[0].name.as_str()),
        (saved.id.as_str(), "demo")
    );

    // 定时任务：快照里带着主机的钟；root 照握手
    let (_tasks, file) = next_until(tasks, |_: &TaskFile| true);
    assert!(file.clock.is_some());
    assert_eq!(file.root, conn.hello.root);
}

/// 一台连不上的主机：这台电脑上没人在听的端口。
fn dead_host(id: &str, port: u16) -> Server {
    Server {
        id: id.into(),
        name: id.into(),
        destination: format!("ssh://nobody@127.0.0.1:{port}"),
        ..Server::default()
    }
}

fn add_hosts(conn: &Connection, servers: Vec<Server>) {
    let ops = servers
        .into_iter()
        .map(|server| Op::AddServer { server })
        .collect();
    wait(conn.state_apply(ops), TIMEOUT).unwrap().unwrap();
}

#[test]
fn 通到名单里的主机_没有的_停用的_连不上的各报各的_别的连接照常() {
    let home = Home::new();
    let conn = home.connect();
    add_hosts(
        &conn,
        vec![
            dead_host("s1", 1),
            Server {
                disabled: true,
                ..dead_host("s2", 1)
            },
            Server {
                jump: Some("s1".into()),
                ..dead_host("s3", 2)
            },
        ],
    );
    let onward = |host: &str, options: HostOptions| {
        wait(home.open().onward(host, options), TIMEOUT)
            .expect("连主机卡住了")
            .err()
            .unwrap_or_else(|| panic!("{host} 不该连得上"))
    };

    // 名单里没有、停用的：不去连，不是登录阶段的失败，也不是本机这一段出的毛病
    let err = onward("没有", HostOptions::default());
    assert_eq!(
        ApiError::code_of(&err),
        Some(ErrorCode::NotFound),
        "{err:#}"
    );
    assert!(login_failure(&err).is_none() && !local_trouble(&err));
    let err = onward("s2", HostOptions::default());
    assert_eq!(
        ApiError::code_of(&err),
        Some(ErrorCode::Conflict),
        "{err:#}"
    );
    assert!(login_failure(&err).is_none());

    // 连不上：登录阶段的失败，说得出在哪一步、ssh 的原话；不用人来处理（过一会儿可以再试）
    let quiet = HostOptions {
        quiet: true,
        ..HostOptions::default()
    };
    let err = onward("s1", quiet.clone());
    let failure = login_failure(&err).unwrap_or_else(|| panic!("不是登录阶段的失败：{err:#}"));
    assert_eq!(failure.at, FailedAt::Login, "{err:#}");
    assert!(!failure.denied() && !failure.needs_user(), "{err:#}");
    assert!(failure.ssh.contains("refused"), "{}", failure.ssh);
    assert!(err.to_string().contains(&failure.ssh), "{err:#}");

    // 经连不上的跳板机：停在跳板机那一步
    let via = HostOptions {
        jumps: vec![("s1".into(), "s1".into())],
        ..quiet
    };
    let err = onward("s3", via);
    let failure = login_failure(&err).unwrap_or_else(|| panic!("不是登录阶段的失败：{err:#}"));
    assert_eq!(failure.at, FailedAt::Jump(0), "{err:#}");
    assert!(!failure.needs_user(), "{err:#}");

    // 原来那条连接照常；名单没被动过
    wait(conn.ping(), TIMEOUT).unwrap().unwrap();
    let store = wait(conn.state_get(), TIMEOUT).unwrap().unwrap();
    assert_eq!(store.servers.len(), 3);
    assert!(store.servers.iter().all(|server| server.machine.is_none()));
}

#[test]
fn 测试连接不成说得出在哪一步_名单不动_密码存得上删得掉() {
    let home = Home::new();
    let conn = home.connect();

    // 还没存进名单的设置：连不上的照样说在哪一步；名单里没多出来，这条连接照常
    let options = HostOptions {
        quiet: true,
        bundle: Some(Bundle {
            build: "1.0.0-test".into(),
            kits: Vec::new(),
        }),
        ..HostOptions::default()
    };
    let draft = dead_host("draft", 1);
    let given = TestSecret::Given("pw".into());
    let err = wait(conn.host_test(&draft, &given, &options), TIMEOUT)
        .expect("测试连接卡住了")
        .unwrap_err();
    let failure = login_failure(&err).unwrap_or_else(|| panic!("不是登录阶段的失败：{err:#}"));
    assert_eq!(failure.at, FailedAt::Login, "{err:#}");
    assert!(failure.ssh.contains("refused"), "{}", failure.ssh);
    let store = wait(conn.state_get(), TIMEOUT).unwrap().unwrap();
    assert!(store.servers.is_empty());

    // 密码：存在这台电脑上，只问得出存没存、用不用得上
    add_hosts(
        &conn,
        vec![Server {
            password_auth: true,
            ..dead_host("s1", 1)
        }],
    );
    let status = || {
        wait(conn.host_secret_status("s1"), TIMEOUT)
            .unwrap()
            .unwrap()
    };
    assert_eq!(status(), SecretStatus::Absent);
    // 填的时候当它是私钥口令、主机其实用密码登录：不存
    let err = wait(
        conn.host_secret_set("s1", "pw", Some(SecretKind::Passphrase)),
        TIMEOUT,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(
        ApiError::code_of(&err),
        Some(ErrorCode::Conflict),
        "{err:#}"
    );
    assert_eq!(status(), SecretStatus::Absent);
    let set = wait(
        conn.host_secret_set("s1", "pw", Some(SecretKind::Password)),
        TIMEOUT,
    );
    assert_eq!(set.unwrap().unwrap(), SecretStatus::Usable);
    assert_eq!(status(), SecretStatus::Usable);
    let deleted = wait(conn.host_secret_delete("s1"), TIMEOUT);
    assert_eq!(deleted.unwrap().unwrap(), SecretStatus::Absent);
    // 名单里没有的主机
    let err = wait(conn.host_secret_status("没有"), TIMEOUT)
        .unwrap()
        .unwrap_err();
    assert_eq!(
        ApiError::code_of(&err),
        Some(ErrorCode::NotFound),
        "{err:#}"
    );
}

/// 等一个仓库请求的回音，要成功。
fn done<T: Send + 'static>(future: BoxFuture<'static, anyhow::Result<T>>) -> T {
    wait(future, TIMEOUT).expect("等不到回音").unwrap()
}

/// 在 `dir` 里提交一次：`a.txt` 写成 `text`，说明也是 `text`。
fn commit(dir: &Path, text: &str) {
    std::fs::write(dir.join("a.txt"), format!("{text}\n")).unwrap();
    fr_core::git::run(dir, &["add", "-A"]).unwrap();
    let id = ["-c", "user.name=t", "-c", "user.email=t@e"];
    let args = [&id[..], &["commit", "-q", "-m", text]].concat();
    fr_core::git::run(dir, &args).unwrap();
}

/// 一个仓库：`main` 上两个提交（`one`、`two`）。
fn sample_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    fr_core::git::run(dir, &["init", "-q", "-b", "main"]).unwrap();
    commit(dir, "one");
    commit(dir, "two");
}

#[test]
fn 仓库订阅_先来整份_改了推新的_只要头部的不带文件() {
    let home = Home::new();
    let channel = Channel::Remote(home.connect());
    let dir = home.dir.join("files").join("repo");
    sample_repo(&dir);
    let repo = dir.to_string_lossy().into_owned();

    let (full, first) = next_until(channel.repo_watch(&repo, false), |_: &Snapshot| true);
    assert_eq!(first.status.branch.as_deref(), Some("main"));
    assert_eq!(first.refs.branches.len(), 1);
    assert!(first.status.entries.is_empty());
    assert_eq!(
        first.head.last.map(|last| last.subject).as_deref(),
        Some("two")
    );

    // 改了文件：推来新的整份，计数跟着变
    std::fs::write(dir.join("new.txt"), "x").unwrap();
    let (full, now) = next_until(full, |s: &Snapshot| !s.status.entries.is_empty());
    assert_eq!(now.status.entries[0].path, "new.txt");
    assert_eq!(now.head.counts.untracked, 1);

    // 监听不到的（.git/config）：叫它马上重读，回话时新的已经推过来了
    fr_core::git::run(&dir, &["remote", "add", "up", "https://example.com/x.git"]).unwrap();
    done(channel.repo_refresh(&repo));
    let (_full, now) = next_until(full, |s: &Snapshot| !s.remotes.is_empty());
    assert_eq!(now.remotes[0].0, "up");
    assert_eq!(
        now.remotes[0].1.url.as_deref(),
        Some("https://example.com/x.git")
    );

    // 只要头部：没有文件、引用，计数照样有
    let (_summary, head) = next_until(channel.repo_watch(&repo, true), |_: &Snapshot| true);
    assert!(head.status.entries.is_empty() && head.refs.branches.is_empty());
    assert_eq!(head.head.changes, 1);

    // 不是仓库：流以错误结束
    let gone = home.dir.join("nope").to_string_lossy().into_owned();
    let mut stream = channel.repo_watch(&gone, false);
    let items = wait(
        async move {
            let mut items = Vec::new();
            while let Some(item) = stream.next().await {
                items.push(item.map(|_| ()));
            }
            items
        }
        .boxed(),
        TIMEOUT,
    )
    .expect("不是仓库，流没结束");
    assert!(matches!(items.as_slice(), [Err(_)]), "{items:?}");
}

#[test]
fn 仓库的读_历史分页_比较_找提交_详情_改动_追溯_文件内容_头部() {
    let home = Home::new();
    let channel = Channel::Remote(home.connect());
    let dir = home.dir.join("files").join("repo");
    sample_repo(&dir);
    std::fs::write(dir.join("a.txt"), "three\n").unwrap();
    let repo = dir.to_string_lossy().into_owned();

    // 一页一行：两页取完，游标接得上
    let ask = LogAsk {
        repo: repo.clone(),
        limit: Some(1),
        ..Default::default()
    };
    let first = done(channel.repo_log(&ask));
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].subject, "two");
    let next = LogAsk {
        cursor: first.next_cursor.clone(),
        ..ask
    };
    let second = done(channel.repo_log(&next));
    assert_eq!(second.items[0].subject, "one");
    assert_eq!(second.snapshot, first.snapshot);
    assert_eq!((second.next_cursor, second.total), (None, Some(2)));
    let (two, one) = (first.items[0].id.clone(), second.items[0].id.clone());
    assert_eq!(first.items[0].parents, vec![one.clone()]);

    // 两边各多出的提交：对比领先一个
    let ask = CompareAsk {
        repo: repo.clone(),
        base: one.clone(),
        other: two.clone(),
        limit: None,
    };
    let compared = done(channel.repo_compare(&ask));
    assert_eq!((compared.ahead, compared.behind), (1, 0));
    assert_eq!(compared.ahead_commits[0].subject, "two");
    assert!(compared.behind_commits.is_empty());

    let find = FindAsk {
        repo: repo.clone(),
        text: "ONE".into(),
        ..Default::default()
    };
    assert_eq!(done(channel.repo_find(&find)).row, Some(1));
    let all = FindAsk {
        text: "O".into(),
        all: true,
        ..find.clone()
    };
    assert_eq!(done(channel.repo_find(&all)).rows, [0, 1]);

    let ask = CommitAsk {
        repo: repo.clone(),
        ids: vec![two.clone()],
        ..Default::default()
    };
    let details = done(channel.repo_commits(&ask));
    assert_eq!(details[0].message.trim(), "two");

    // 提交的改动：比第一父
    let ask = DiffAsk::new(repo.clone(), End::Commit(two.clone()));
    let (diff, patch) = done(channel.repo_diff(&ask));
    assert_eq!(diff.files.len(), 1);
    let file = &diff.files[0];
    assert_eq!(
        (file.path.as_str(), file.added, file.removed),
        ("a.txt", 1, 1)
    );
    let text = String::from_utf8_lossy(&patch[file.start as usize..][..file.len as usize]);
    assert!(text.contains("-one") && text.contains("+two"), "{text}");
    let files = done(channel.repo_diff_files(&ask));
    assert_eq!(files[0].added, Some(1));

    // 工作区的改动：比暂存区
    let ask = DiffAsk {
        to: End::Worktree,
        ..ask
    };
    let (diff, patch) = done(channel.repo_diff(&ask));
    assert_eq!(diff.files[0].path, "a.txt");
    assert!(String::from_utf8_lossy(&patch).contains("+three"));

    // 追溯工作区的：那一行还没提交
    let ask = BlameAsk {
        repo: repo.clone(),
        path: "a.txt".into(),
        rev: None,
    };
    let (blame, lines) = done(channel.repo_blame(&ask));
    assert_eq!(String::from_utf8_lossy(&lines).trim(), "three");
    let commit = &blame.commits[blame.lines[0][0] as usize];
    assert!(commit.id.chars().all(|c| c == '0'), "{commit:?}");

    let ask = TreeAsk {
        repo: repo.clone(),
        rev: one.clone(),
    };
    assert_eq!(done(channel.repo_tree(&ask)), vec!["a.txt"]);
    let ask = BlobAsk {
        repo: repo.clone(),
        path: "a.txt".into(),
        rev: Some(one),
        ..Default::default()
    };
    let (blob, content) = done(channel.repo_blob(&ask));
    assert_eq!((blob.size, content.as_slice()), (4, &b"one\n"[..]));

    // 头部：几个一起问，读不了的那一项带错误；没有上游的待推待拉都是空的
    let gone = home.dir.join("nope").to_string_lossy().into_owned();
    let items = done(channel.repo_status(vec![repo.clone(), gone]));
    assert_eq!(
        items[0].head.as_ref().unwrap().branch.as_deref(),
        Some("main")
    );
    assert!(items[1].head.is_none() && items[1].error.is_some());
    assert_eq!(done(channel.repo_pending(&repo)), Pending::default());

    // 认仓库根、文件清单、影响预览、作者、找回：类型对得上
    let sub = dir.join("deeper");
    std::fs::create_dir_all(&sub).unwrap();
    let root = done(channel.repo_locate(&sub.to_string_lossy()))
        .root
        .unwrap();
    assert_eq!(
        std::fs::canonicalize(root).unwrap(),
        std::fs::canonicalize(&dir).unwrap()
    );
    let tracked = done(channel.repo_files(&repo, fr_core::repo::FilesKind::Tracked));
    assert_eq!(tracked, vec!["a.txt"]);
    let ask = fr_core::repo::ImpactAsk {
        repo: repo.clone(),
        range: vec![two.clone()],
        pushed: true,
        limit: Some(1),
        ..Default::default()
    };
    let impact = done(channel.repo_impact(&ask));
    assert_eq!((impact.total, impact.pushed), (2, Some(0)));
    assert_eq!(impact.commits.len(), 1);
    assert_eq!(impact.commits[0].commit.id, two);
    fr_core::git::run(&dir, &["config", "user.name", "t"]).unwrap();
    fr_core::git::run(&dir, &["config", "user.email", "t@e"]).unwrap();
    let ident = done(channel.repo_ident(&repo)).unwrap();
    assert_eq!((ident.name.as_str(), ident.email.as_str()), ("t", "t@e"));
    let log = done(channel.repo_reflog(&repo, 10));
    assert!(log.iter().any(|entry| entry.id == two), "{log:?}");
    assert_eq!(
        done(channel.repo_unreachable(&repo, vec![two.clone()])),
        Vec::<String>::new()
    );
    assert_eq!(
        done(channel.repo_hooks(&repo, &["pre-commit"])),
        Vec::<String>::new()
    );
    assert_eq!(done(channel.repo_op_message(&repo)), None);
    let staged = done(channel.repo_staged(&repo));
    assert_eq!(staged.head, Some(two));
}

/// 写：回操作的流，最后一份是做完的样子；写前核对对不上什么都不做。
#[test]
fn 写回操作的流_做完以最后的样子结束_核对不上不做() {
    use fr_core::write::{Expect, FingerprintAsk, Head, Stage, Unstage, Write, WriteAsk};
    let home = Home::new();
    let channel = Channel::Remote(home.connect());
    let dir = home.dir.join("files").join("repo");
    sample_repo(&dir);
    let repo = dir.to_string_lossy().into_owned();
    std::fs::write(dir.join("new.txt"), "x").unwrap();
    let write = |ask: WriteAsk| {
        let stream = channel.repo_write(&ask);
        let all = wait(stream.collect::<Vec<_>>().boxed(), TIMEOUT).expect("等不到写完");
        all.into_iter().last().expect("流是空的").unwrap()
    };

    let stage = Write::Stage(Stage {
        paths: Some(vec!["new.txt".into()]),
        tracked_only: false,
    });
    let op = write(WriteAsk::new(&repo, stage));
    assert!(op.done);
    assert_eq!(op.items[0].outcome.as_deref(), Some("done"), "{op:?}");
    assert_eq!(op.items[0].steps[0].command, "git add -A -- new.txt");
    assert_eq!(done(channel.repo_staged(&repo)).items.len(), 1);

    let expect = Expect {
        head: Some(Head {
            branch: Some("refs/heads/other".into()),
            id: None,
        }),
        ..Default::default()
    };
    let unstage = WriteAsk::new(&repo, Write::Unstage(Unstage::default())).expect(expect);
    let op = write(unstage);
    assert_eq!(op.items[0].outcome.as_deref(), Some("changed"));
    assert_eq!(done(channel.repo_staged(&repo)).items.len(), 1);

    let ask = FingerprintAsk {
        repo: repo.clone(),
        tracked: vec!["a.txt".into()],
        untracked: Vec::new(),
    };
    let first = done(channel.repo_fingerprint(&ask));
    assert_eq!(first, done(channel.repo_fingerprint(&ask)));
    std::fs::write(dir.join("a.txt"), "changed").unwrap();
    assert_ne!(first, done(channel.repo_fingerprint(&ask)));
}

#[test]
fn 拉取回操作编号_等到做完_做完的还取得到() {
    let home = Home::new();
    let channel = Channel::Remote(home.connect());
    let files = home.dir.join("files");
    let git = |dir: &Path, args: &[&str]| {
        fr_core::git::run(dir, args).unwrap();
    };
    let origin = files.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let seed = files.join("seed");
    sample_repo(&seed);
    git(
        &seed,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&seed, &["push", "-q", "-u", "origin", "main"]);
    git(&files, &["clone", "-q", origin.to_str().unwrap(), "behind"]);
    commit(&seed, "three");
    git(&seed, &["push", "-q", "origin", "main"]);

    let behind = files.join("behind");
    let ask = RemoteAsk {
        repos: vec![behind.to_string_lossy().into_owned()],
        prune: false,
    };
    let started = done(channel.repo_pull(&ask));
    assert_eq!(started.kind, "repo.pull");
    let stream = channel.operation_wait(&started.id);
    let seen = wait(stream.collect::<Vec<_>>().boxed(), TIMEOUT).expect("操作一直没做完");
    let last = seen.into_iter().last().expect("一份都没来").unwrap();
    assert!(last.done, "{last:?}");
    assert_eq!(last.items[0].outcome.as_deref(), Some("fast_forwarded"));
    let pulled = std::fs::read_to_string(behind.join("a.txt")).unwrap();
    assert_eq!(pulled.trim_end(), "three");
    assert_eq!(done(channel.operation_get(&started.id)), last);
}
