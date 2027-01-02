//! 界面的自动化测试：不开窗口跑真的界面（GPUI 的测试平台），按元素 ID 点、按键、打字，再核对界面和
//! 结果（仓库里的提交、kuaid 里的会话）。写法见 docs/界面测试.md「自动化测试」，测试在 `ui_tests` 里。
//!
//! [`Ui::new`] 起一套隔开的环境：设置文件、本机 kuaid 的主目录在 `target/tmp/ui-<进程号>-<序号>/` 下，
//! kuaid 用 `cargo test --workspace` 编出来的那个（经 `FR_KUAID_DIR` 交给客户端，和装好的一样先装进
//! 主目录再启动）。环境变量是整个进程的，同一时间只跑一个界面测试（锁拿到 `cx` 丢弃为止）。测完不还原成没设：
//! 测试函数返回后 GPUI 还会跑一轮排着的任务、退出，那时读写设置、连本机 kuaid 的落到空目录里。
//!
//! 界面上的元素要登记了才找得到：组件库的按钮、输入框、列表项自己登记；自己画的 `div` 加
//! `.test_support()`（只在测试里起作用，平时原样返回）。输入框没有 ID 的，给它 `aria_label` 再按名字找。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::machines::LOCAL;
use fr_ui::settings::Settings;
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Entity, MouseButton, Pixels, Point,
    SharedString, TestAppContext, Window, WindowBounds, WindowOptions, px, size,
};

use crate::workspace::{Role, Workspace};

/// 等界面变化最多等多久：接的是真的 kuaid、真的 git，慢的 CI 机器上也够
pub const WAIT: Duration = Duration::from_secs(30);

static LOCK: Mutex<()> = Mutex::new(());

pub struct Ui {
    pub dir: PathBuf,
    kuaid: PathBuf,
    /// [`Self::isolate_shell`] 改掉的 `HOME` 原来的值，丢弃时放回
    restore: Vec<(&'static str, Option<OsString>)>,
    /// 别的主机（[`Self::inside`]、[`Self::server`]）的主目录：测完让那里的常驻进程退出
    others: Vec<PathBuf>,
}

/// 另一台主机，见 [`Ui::server`]。
pub struct Server {
    dir: PathBuf,
    kuaid: PathBuf,
}

impl Server {
    /// 在它上面跑一条 `kuai` 命令，返回标准输出；失败 panic。
    pub fn kuai(&self, args: &[&str]) -> String {
        run_kuai(&self.kuaid, &self.dir, args)
    }
}

fn run_kuai(kuaid: &Path, home: &Path, args: &[&str]) -> String {
    try_kuai(kuaid, home, args).unwrap_or_else(|err| panic!("kuai {args:?}: {err}"))
}

fn try_kuai(kuaid: &Path, home: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(kuaid)
        .args(args)
        .env("FR_KUAID_HOME", home)
        .output()
        .unwrap();
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
    }
}

/// 现在的 `PATH`，AI 程序找到的是 `dir` 里什么也不做的：连上主机就要问额度、模型，不能每条测试都起一遍
/// 这台电脑上装着的。
fn path_without_programs(dir: &Path) -> OsString {
    std::fs::create_dir_all(dir).unwrap();
    for name in ["claude", "codex", "opencode", "agy"] {
        std::fs::write(dir.join(format!("{name}.cmd")), "@exit /b 9009\r\n").unwrap();
    }
    let now = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&now));
    std::env::join_paths(dirs).unwrap()
}

impl Ui {
    /// 隔开的环境，初始化界面库。允许测试的调度器等外面的线程（kuaid 的连接、git 进程）。
    pub fn new(cx: &mut TestAppContext) -> Ui {
        let lock = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // 上一个测试收尾时重连的，连完了再换环境变量：不然连到这个测试的常驻进程上、叫它换程序，正在跑的
        // `kuai` 命令就断了
        for _ in 0..600 {
            if !fr_channel::Connection::local_connecting() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = target_tmp().join(format!(
            "ui-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        let kuaid = place_kuaid(&bin);
        let mut vars: Vec<(&str, OsString)> = vec![
            ("FR_SETTINGS", dir.join("settings.json").into()),
            ("FR_KUAID_HOME", dir.join("kuaid-home").into()),
            // 不看这台电脑的 git 配置，也不往里写
            ("GIT_CONFIG_GLOBAL", dir.join("gitconfig").into()),
            ("FR_KUAID_DIR", bin.into()),
            ("FR_TEST_LINK", "1".into()),
            ("FR_SECRETS_PREFIX", "kuai-ui-test:".into()),
            // 随 Kuai 提供、能停用的插件都让开：同名的要装插件库那一份来测，`wsl-reach` 会列这台电脑真的 WSL
            ("FR_TEST_NO_BUILTIN", "*".into()),
        ];
        if cfg!(windows) {
            vars.push(("FR_AUTOSTART_KEY", r"Software\Kuai-test\ui\Run".into()));
            let key = r"Software\Kuai-test\ui\KuaidRun";
            vars.push(("FR_KUAID_AUTOSTART_KEY", key.into()));
            vars.push(("FR_TOAST_ID", "Finmoor.Kuai.Test.UI".into()));
            vars.push(("FR_TEST_PATH", path_without_programs(&dir.join("absent"))));
        } else {
            let file = dir.join("autostart").join("kuai.desktop");
            vars.push(("FR_AUTOSTART_KEY", file.into()));
        }
        // SAFETY: 界面测试拿着锁一个一个跑；别的测试不读这几个变量
        unsafe {
            for (key, value) in vars {
                std::env::set_var(key, value);
            }
            // 上一个测试设的开关
            std::env::remove_var("FR_TEST_VIEW");
        }
        // 同 `main`：设了 FR_LOG 时日志打到标准错误（跑测试时加 --nocapture 看）
        if std::env::var_os("FR_LOG").is_some() {
            let _ = log::set_logger(&crate::LOGGER)
                .map(|()| log::set_max_level(log::LevelFilter::Info));
        }
        // 锁跟着 `cx` 走，不跟着 `Ui`：测试函数返回后 GPUI 还要跑一轮，那时断开的客户端会重连，下一个测试
        // 已经把环境变量换成它的，就连到它的常驻进程上、还叫它换程序
        cx.on_quit(move || drop(lock));
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            fr_ui::fonts::init(cx);
        });
        Ui {
            dir,
            kuaid,
            restore: Vec::new(),
            others: Vec::new(),
        }
    }

    /// 随 Kuai 提供、能停用的插件也在（`wsl-reach` 除外）。在 [`Self::workspace`] 之前调。
    pub fn shipped(&mut self) {
        // SAFETY: 同 `Ui::new`
        unsafe { std::env::set_var("FR_TEST_NO_BUILTIN", "wsl-reach") };
    }

    /// 测试里在终端打字之前调（在 [`Self::workspace`] 之前，常驻进程带着它启动）：Linux 上 bash 等
    /// 把输入历史记在 `~` 下，`HOME` 换到测试目录。Windows 上 PowerShell 的历史隔不开（PSReadLine
    /// 经系统接口取路径，不看环境变量），打字的测试用命令提示符：界面开的终端照设置的
    /// `terminal_shell`，常驻进程自己开的（`kuai session new`、新建对话）照 `FR_TEST_SHELL`。
    pub fn isolate_shell(&mut self) {
        if cfg!(windows) {
            let cmd = std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
            (self.restore).push(("FR_TEST_SHELL", std::env::var_os("FR_TEST_SHELL")));
            // SAFETY: 同 `Ui::new`
            unsafe { std::env::set_var("FR_TEST_SHELL", cmd) };
            return;
        }
        let home = self.dir.join("shell-home");
        std::fs::create_dir_all(&home).unwrap();
        self.restore.push(("HOME", std::env::var_os("HOME")));
        // SAFETY: 同 `Ui::new`
        unsafe { std::env::set_var("HOME", &home) };
    }

    /// 主目录换成测试的，搜对话时不看这台电脑上真的（在 [`Self::workspace`] 之前，常驻进程带着它启动）。
    pub fn own_home(&mut self) {
        let home = self.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for (key, path) in [
            ("USERPROFILE", home.clone()),
            ("HOME", home.clone()),
            ("XDG_DATA_HOME", home.join("data")),
            // 起测试的程序设了配置目录的，不跟着它
            ("CLAUDE_CONFIG_DIR", home.join(".claude")),
            ("CODEX_HOME", home.join(".codex")),
        ] {
            self.restore.push((key, std::env::var_os(key)));
            // SAFETY: 同 `Ui::new`
            unsafe { std::env::set_var(key, path) };
        }
        self.no_opencode();
    }

    /// 列会话时要问 OpenCode，它没在运行就现起一个后台服务：换了主目录的，放一个起不来的在 `PATH` 前面，免得真起。
    fn no_opencode(&mut self) {
        let bin = self.dir.join("no-opencode");
        std::fs::create_dir_all(&bin).unwrap();
        #[cfg(windows)]
        std::fs::write(bin.join("opencode.cmd"), "@exit /b 1\r\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file = bin.join("opencode");
            std::fs::write(&file, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let was = std::env::var_os("PATH");
        let dirs = std::env::split_paths(was.as_deref().unwrap_or_default());
        let path = std::env::join_paths(std::iter::once(bin).chain(dirs)).unwrap();
        self.restore.push(("PATH", was));
        // SAFETY: 同 `Ui::new`
        unsafe { std::env::set_var("PATH", path) };
    }

    /// 测试目录在 Kuai 自己的仓库里：要「不是仓库的目录」时先调（在 [`Self::workspace`] 之前，常驻进程
    /// 带着它启动），git 找仓库时不往测试目录上面找。
    pub fn outside_repos(&mut self) {
        let key = "GIT_CEILING_DIRECTORIES";
        self.restore.push((key, std::env::var_os(key)));
        let dir = self.dir.to_string_lossy().replace('\\', "/");
        // SAFETY: 同 `Ui::new`
        unsafe { std::env::set_var(key, dir) };
    }

    /// 插件库改读本机的仓库 `store`（在 [`Self::workspace`] 之前，常驻进程带着它启动）。
    pub fn plugin_store(&mut self, store: &Path) {
        let key = "KUAI_PLUGIN_SOURCE";
        self.restore.push((key, std::env::var_os(key)));
        // SAFETY: 同 `Ui::new`
        unsafe { std::env::set_var(key, store) };
    }

    /// 替身的 `docker`（见 kuaid 的 `native::fake::stand_in`）：用它 `exec` 进到的是另一个主目录，那里的
    /// kuaid 由客户端装。在 [`Self::workspace`] 之前调（常驻进程带着环境变量启动）；回替身的路径。
    pub fn inside(&mut self) -> PathBuf {
        let home = self.dir.join("inside");
        std::fs::create_dir_all(&home).unwrap();
        for (key, path) in [("FR_TEST_INSIDE", &home), ("FR_TEST_KUAID", &self.kuaid)] {
            self.restore.push((key, std::env::var_os(key)));
            // SAFETY: 同 `Ui::new`
            unsafe { std::env::set_var(key, path) };
        }
        self.others.push(home);
        self.stand_in("docker")
    }

    /// 设一个环境变量，测完还原。常驻进程要用的在它起来之前设。
    pub fn var(&mut self, key: &'static str, value: &str) {
        self.restore.push((key, std::env::var_os(key)));
        // SAFETY: 同 `Ui::new`
        unsafe { std::env::set_var(key, value) };
    }

    /// 叫 `name` 的替身程序，回它的路径。
    fn stand_in(&self, name: &str) -> PathBuf {
        let exe = (self.dir.join(name)).with_extension(std::env::consts::EXE_EXTENSION);
        if std::fs::hard_link(&self.kuaid, &exe).is_err() {
            std::fs::copy(&self.kuaid, &exe).unwrap();
        }
        // 换了名字的程序头一回起要等杀毒软件看完，忙的时候十几秒
        let _ = std::process::Command::new(&exe).arg("version").output();
        exe
    }

    /// 另一台主机，登录写 `ops@server`：另一个主目录的常驻进程，经替身的 `ssh` 接过去（见 kuaid 的
    /// `native::fake`）。在 [`Self::workspace`] 之前调（常驻进程带着环境变量启动）。
    pub fn server(&mut self) -> Server {
        let dir = self.dir.join("server");
        std::fs::create_dir_all(&dir).unwrap();
        let ssh = self.stand_in("ssh");
        let line = format!("ops@server={}", dir.display());
        std::fs::write(ssh.with_extension("daemons"), line).unwrap();
        for (key, path) in [("FR_TEST_SSH", &ssh), ("FR_TEST_KUAID", &self.kuaid)] {
            self.restore.push((key, std::env::var_os(key)));
            // SAFETY: 同 `Ui::new`
            unsafe { std::env::set_var(key, path) };
        }
        self.others.push(dir.clone());
        let server = Server {
            dir,
            kuaid: self.kuaid.clone(),
        };
        // 常驻进程起来
        server.kuai(&["host", "list"]);
        server
    }

    /// 用测试的 kuaid 跑一条 `kuai` 命令（连的是测试的常驻进程），返回标准输出；失败 panic。
    pub fn kuai(&self, args: &[&str]) -> String {
        run_kuai(&self.kuaid, &self.dir.join("kuaid-home"), args)
    }

    /// 同 [`Ui::kuai`]，失败（比如程序还没起来）时是 `None`：等它成的时候用。
    pub fn try_kuai(&self, args: &[&str]) -> Option<String> {
        try_kuai(&self.kuaid, &self.dir.join("kuaid-home"), args).ok()
    }

    /// 测试用的设置：中文界面（按文案找元素时不随系统变），不检查更新、不自动获取。
    pub fn settings() -> Settings {
        let mut settings = Settings::default();
        settings.language = fr_core::i18n::Language::Chinese;
        settings.welcome_skipped = true;
        settings.auto_fetch_minutes = 0;
        // 多数测的是终端
        settings.session_show = fr_ui::settings::SessionShow::Terminal;
        settings
    }

    /// 开一个窗口：同 `main` 里的那几步（连本机的 kuaid），看本机。不是主窗口，不发系统通知。
    pub fn workspace(
        &self,
        settings: Settings,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Workspace>, Entity<AppState>) {
        cx.update(|cx| {
            fr_ui::keymap::sync(&settings, cx);
            fr_term::terminal::set_prefs(&settings.terminal, cx);
            let app = cx.new(|cx| AppState::new(settings, cx));
            crate::wire(&app, cx);
            fr_ui::presets::init(&app, cx);
            let updater = cx.new(|cx| crate::update::Updater::new(app.clone(), cx));
            let board = cx.new(|cx| fr_term::term_board::TermBoard::new(app.clone(), cx));
            cx.set_global(fr_term::term_board::BoardHandle(board.clone()));
            cx.set_global(crate::windows::Shared {
                app: app.clone(),
                updater: updater.clone(),
                board: board.clone(),
            });
            let state = app.clone();
            // 够宽够高：提交框不收成一行，左右分栏都放得下
            let bounds = Bounds::centered(None, size(px(1400.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            let (handle, workspace) = gpui_kit::open_window(options, cx, |window, cx| {
                let role = Role::Extra {
                    host: LOCAL.to_string(),
                };
                let workspace = cx.new(|cx| Workspace::new(app, updater, board, role, window, cx));
                crate::windows::register(&workspace, window.window_handle(), cx);
                workspace
            })
            .expect("打开窗口失败");
            (handle, workspace, state)
        })
    }

    /// 再开一个窗口，看本机（[`Self::workspace`] 开过以后用；那个窗口关没关都行）。
    pub fn window(&self, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Workspace>) {
        cx.update(|cx| {
            let had: Vec<_> = (crate::windows::all(cx).iter())
                .map(|open| open.handle)
                .collect();
            crate::windows::open(LOCAL.to_string(), None, None, cx);
            let all = crate::windows::all(cx);
            let new = (all.iter()).find(|open| !had.contains(&open.handle));
            let new = new.expect("打开窗口失败");
            (new.handle, new.workspace.upgrade().unwrap())
        })
    }

    /// 另一台主机，停用着：换过去不会去连。返回它的编号。
    pub fn idle_host(&self) -> String {
        let add = ["host", "add", "other", "nobody@127.0.0.1", "-q"];
        let id = self.kuai(&[&add[..], &["--enabled", "no"]].concat());
        assert!(!id.trim().is_empty(), "没加上主机");
        id.trim().to_string()
    }

    /// 等本机的 kuaid 连上。
    pub async fn local_ready(&self, app: &Entity<AppState>, cx: &mut TestAppContext) {
        let app = app.clone();
        let mut said = None;
        wait(cx, "本机的 kuaid 连上", move |cx| {
            match app.read(cx).status(LOCAL) {
                ConnStatus::Ready(_) => return true,
                // 没过时和测试的输出一起打出来
                ConnStatus::Failed(why) if said.as_ref() != Some(&why) => {
                    eprintln!("本机的 kuaid 没连上：{why}");
                    said = Some(why);
                }
                _ => {}
            }
            false
        })
        .await;
    }

    /// 在测试目录下建一个 git 仓库（`main` 分支、测试用的提交人），再跑 `steps` 里的 git 命令。
    pub fn git_repo(&self, name: &str, steps: &[&[&str]]) -> PathBuf {
        let repo = self.dir.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "core.autocrlf", "false"]);
        for step in steps {
            git(&repo, step);
        }
        repo
    }

    /// 测完：关掉窗口，让本机的常驻进程退出（目录在丢弃时删）。
    pub fn finish(self, cx: &mut TestAppContext) {
        cx.update(|cx| {
            for window in cx.windows() {
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .ok();
            }
        });
        cx.run_until_parked();
        drop(self);
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        // 挂了：带出常驻进程那边的样子，CI 上没有别的可看
        if std::thread::panicking() {
            let say = |home: &std::path::Path, ask: &[&str]| {
                let said = std::process::Command::new(&self.kuaid)
                    .args(ask)
                    .env("FR_KUAID_HOME", home)
                    .output();
                if let Ok(said) = said {
                    let text = String::from_utf8_lossy(&said.stdout).into_owned();
                    eprintln!("--- kuai {}\n{text}", ask.join(" "));
                }
            };
            let own = self.dir.join("kuaid-home");
            say(&own, &["session", "list", "--json"]);
            say(&own, &["api", "talk.inspect", "{}"]);
            say(&own, &["log", "-n", "60"]);
            // 有另一台主机的：两边各自看到的同步情况
            if !self.others.is_empty() {
                say(&own, &["api", "sync.status", "{}"]);
            }
            for home in &self.others {
                eprintln!("--- {}", home.display());
                say(home, &["api", "sync.status", "{}"]);
                say(home, &["log", "-n", "60"]);
            }
        }
        // 设置、kuaid 的主目录和程序指到空目录（见模块说明），不还原成没设：没设就是这台电脑真的 Kuai
        let done = target_tmp().join(format!("ui-{}-done", std::process::id()));
        // SAFETY: 同 `Ui::new`
        unsafe {
            std::env::set_var("FR_SETTINGS", done.join("settings.json"));
            std::env::set_var("FR_KUAID_HOME", done.join("kuaid-home"));
            std::env::set_var("FR_KUAID_DIR", done.join("bin"));
            // 倒着放回：同一个变量换过两次的，回到头一次之前的
            for (key, value) in self.restore.drain(..).rev() {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
        for home in std::iter::once(self.dir.join("kuaid-home")).chain(self.others.drain(..)) {
            let _ = std::process::Command::new(&self.kuaid)
                .arg("--stop")
                .env("FR_KUAID_HOME", &home)
                .env("HOME", &home)
                .output();
        }
        // 程序文件要等进程真的退出才删得掉
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// 等 `ready` 成立，最多等 [`WAIT`]；等不到 panic，说明在等什么。看界面上的元素用 `cx.wait_for`。
pub async fn wait(cx: &mut TestAppContext, what: &str, mut ready: impl FnMut(&App) -> bool) {
    wait_some(cx, what, |cx| ready(cx).then_some(())).await
}

/// 同 [`wait`]，等到 `get` 给出值，返回它。
pub async fn wait_some<T>(
    cx: &mut TestAppContext,
    what: &str,
    mut get: impl FnMut(&App) -> Option<T>,
) -> T {
    let mut waited = Duration::ZERO;
    let step = Duration::from_millis(50);
    loop {
        if let Some(value) = cx.update(|cx| get(cx)) {
            return value;
        }
        assert!(waited < WAIT, "等了 {WAIT:?} 还没有：{what}");
        cx.executor().timer(step).await;
        waited += step;
    }
}

/// 同 `cx.wait_for`，等不到时说明在等什么，打出窗口里有哪些元素。
pub async fn until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    what: &str,
    mut ready: impl FnMut(&mut Window, &mut App) -> bool,
) {
    let since = std::time::Instant::now();
    while !in_window(cx, handle, |window, cx| {
        TestWindowExt::render_frame(window, cx);
        ready(window, cx)
    }) {
        assert!(
            since.elapsed() < WAIT,
            "等了 {WAIT:?} 还没有：{what}\n{}",
            in_window(cx, handle, |window, _| dump(window))
        );
        cx.executor().timer(Duration::from_millis(20)).await;
    }
}

/// 登记了、看得见。露出一点就算，动画可能还在走；要点会动的东西用 [`settled`]。
pub fn shown(window: &Window, id: impl Into<ElementId>) -> bool {
    window.try_find(id).is_some_and(|element| element.visible())
}

/// 插件页第 `row` 行用不用的开关（只有一台主机时）；没确认过的没有，先点「启用…」。
pub fn plugin_switch(row: usize) -> SharedString {
    format!("plugin-hosts-{row}").into()
}

pub fn plugin_on(window: &Window, row: usize) -> Option<bool> {
    window.try_find(plugin_switch(row))?.checked()
}

/// 看得见、而且停稳了：连着两帧在同一处。滑进来的通知按真实的时间走，机器慢时两帧之间挪得远，
/// 没停稳就点，按下、抬起时它已经挪开了，点不中。有两个的（上一个对话框还在收起，下一个已经开了）也算
/// 没停稳。给 `cx.wait_for` 用。
pub fn settled(id: &'static str) -> impl FnMut(&mut Window, &mut App) -> bool {
    let mut last = None;
    move |window, _| {
        let now = match &window.find_all(id)[..] {
            [one] if one.visible() => Some(one.bounds()),
            _ => None,
        };
        let still = now.is_some() && now == last;
        last = now;
        still
    }
}

/// 同 [`settled`]，也没有提示盖在上面：靠底边的按钮刚出来时，右下角的提示要过一两帧才让到它上面，这时点的是提示。
pub fn uncovered(id: &'static str) -> impl FnMut(&mut Window, &mut App) -> bool {
    let mut still = settled(id);
    move |window, cx| {
        still(window, cx)
            && window.try_find(id).is_some_and(|button| {
                let notes = window.find_all("notification");
                (notes.iter()).all(|note| !note.bounds().intersects(&button.bounds()))
            })
    }
}

/// 对话框收完了：收起有动画，这时开下一个，两个「确定」同时在就分不清点哪个。给 `cx.wait_for` 用。
pub fn closed(window: &mut Window, _: &mut App) -> bool {
    window.find_all("ok").is_empty()
}

/// 元素看得见、能点（没禁用）。
pub fn ready(window: &Window, id: impl Into<ElementId>) -> bool {
    (window.try_find(id))
        .is_some_and(|element| element.visible() && element.disabled() != Some(true))
}

/// 在窗口里做一件事（点、按键、打字、查元素），返回它的结果。
pub fn in_window<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    f: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    cx.update_window(handle, |_, window, cx| f(window, cx))
        .expect("测试窗口已经关了")
}

/// `scope`（比如列表的 ID）下面的 `id`：等它出现时用（`within` 在范围还没画出来时 panic）。
pub fn find_in(
    window: &Window,
    scope: &'static str,
    id: impl Into<ElementId>,
) -> Option<ElementSnapshot> {
    let scope = ElementId::from(scope);
    (window.find_all(id).into_iter()).find(|element| element.path().contains(&scope))
}

/// 点叠在最上面的那个 `id`：对话框上又开了一个对话框，两个都有「确定」时用。
pub fn click_top(window: &mut Window, id: &'static str, cx: &mut App) {
    TestWindowExt::render_frame(window, cx);
    // 对话框的编号是从下往上排的（`dialog-0`、`dialog-1`）
    let layer = |id: &ElementId| {
        let id = id.to_string();
        (id.strip_prefix("dialog-")).and_then(|at| at.parse::<usize>().ok())
    };
    let all = window.find_all(id).into_iter();
    let top = all.max_by_key(|one| one.path().iter().filter_map(layer).max());
    let at = top.expect("没有这个元素").bounds().center();
    window.pointer_move(at, None, cx);
    window.pointer_down(at, MouseButton::Left, cx);
    window.pointer_up(at, MouseButton::Left, cx);
}

/// 本机的 kuaid 断线，过一会儿客户端自己连回去：紧接着（同一个 [`in_window`] 里）做的碰上的是断着的。
pub fn cut(app: &Entity<AppState>, cx: &App) {
    let conn = app.read(cx).live_conn(LOCAL).expect("本来就没连着");
    conn.close("test".to_string());
}

/// 按无障碍名字（`aria_label`）点一个元素的正中：给没有 ID 的输入框用。
pub fn click_label(window: &mut Window, label: &str, cx: &mut App) {
    TestWindowExt::render_frame(window, cx);
    let target = window.find_by_label(label);
    let at = target.bounds().center();
    window.pointer_move(at, None, cx);
    window.pointer_down(at, MouseButton::Left, cx);
    window.pointer_up(at, MouseButton::Left, cx);
}

/// 名字（`aria_label`）是 `label` 的那个的正中；有几个的是第一个，等它出现时用。
pub fn find_label(window: &Window, label: &str) -> Option<Point<Pixels>> {
    (window.elements().iter())
        .find(|one| one.visible() && one.label().is_some_and(|own| *own == *label))
        .map(|one| one.bounds().center())
}

/// 在 `at` 单击、右键。
pub fn press(window: &mut Window, at: Point<Pixels>, button: MouseButton, cx: &mut App) {
    window.pointer_move(at, None, cx);
    window.pointer_down(at, button, cx);
    window.pointer_up(at, button, cx);
}

/// 窗口里登记了的元素，一行一个（路径、名字、可见），找不到元素时打出来看。
pub fn dump(window: &Window) -> String {
    window
        .elements()
        .iter()
        .map(|element| {
            format!(
                "{:?} label={:?} visible={}",
                element.path(),
                element.label(),
                element.visible()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn git(repo: &Path, args: &[&str]) -> String {
    for nth in 1.. {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        if out.status.success() {
            return String::from_utf8_lossy(&out.stdout).into_owned();
        }
        let err = String::from_utf8_lossy(&out.stderr);
        // Windows 上正好碰上 Kuai 的 git 在换 `.git/config`，那一瞬间读不了：再来
        let busy = err.contains("config': Permission denied") && nth < 10;
        assert!(busy, "git {args:?}: {err}");
        std::thread::sleep(Duration::from_millis(50));
    }
    unreachable!()
}

/// cargo 的 target/tmp（Defender 会拦系统临时目录里没签名的程序）。单元测试没有 `CARGO_TARGET_TMPDIR`，
/// 从测试程序往上找 target 目录（里面有 `CACHEDIR.TAG`）。
fn target_tmp() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let target = exe
        .ancestors()
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .unwrap_or_else(|| panic!("{} 不在 cargo 的 target 目录下", exe.display()));
    target.join("tmp")
}

/// 把 `cargo test --workspace` 编的 kuaid 按客户端找的样子放进 `bin/<编译目标>/`（见
/// `fr_channel` 的 `binaries`），返回放好的程序。
fn place_kuaid(bin: &Path) -> PathBuf {
    let file = if cfg!(windows) { "kuaid.exe" } else { "kuaid" };
    let exe = std::env::current_exe().unwrap();
    let built = exe
        .ancestors()
        .skip(1)
        .map(|dir| dir.join(file))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{} 的上级目录里没有 {file}：先 cargo build -p kuaid",
                exe.display()
            )
        });
    let triple = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        other => panic!("界面测试不支持 {other:?}"),
    };
    let dir = bin.join(triple);
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = vec![(built, dir.join(file))];
    if cfg!(windows) {
        let conpty = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/conpty/x64");
        for name in ["conpty.dll", "OpenConsole.exe"] {
            files.push((conpty.join(name), dir.join(name)));
        }
    }
    for (from, to) in &files {
        if std::fs::hard_link(from, to).is_err() {
            std::fs::copy(from, to).unwrap();
        }
    }
    dir.join(file)
}
