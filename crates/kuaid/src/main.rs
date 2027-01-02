//! kuaid：Kuai 放在服务器上的常驻程序。替客户端在服务器上执行 git、托管终端会话。
//!
//! 不开网络端口、不要 root。`kuai <对象> <动作>` 是命令行（见 `cli`，入口见 `entry`），下面这些
//! 以 `--` 开头的是内部的运行方式：
//!
//! - `kuaid --connect`：客户端每次经 ssh 启动的转接程序。把 ssh 的标准输入输出接到常驻进程的
//!   本机通道上；常驻进程没在跑就先把它拉起来，比自己旧就让它原地换成自己这一版（见 `bridge`）。
//! - `kuaid --daemon`：常驻进程，由转接程序拉起来，听本机通道（Linux 是 `~/.kuai/run/kuaid.sock`，
//!   Windows 是命名管道，见 `pipe`）。命令行的固定入口 `~/.kuai/bin/kuai` 指向它这一版（见 `entry`）。
//!   客户端都断开、终端会话也都结束了，过一阵自己退出（见 `daemon`）。
//! - `kuaid --stdio`：不常驻，只服务标准输入输出这一个客户端，读到头就退出。测试协议用。
//! - `kuaid --stop`：让常驻进程结束（卸载程序用，不问）。
//! - `kuaid --boot`：开机时（Windows 上是登录时）由启动项运行，常驻进程没在跑就拉起来（见 `autostart`）。
//!
//! Linux 和 Windows 都能跑。Linux 上多一种：`kuaid --pty-keep` 是终端持有进程，一个终端一个，
//! 常驻进程意外退出时替它拿着伪终端（见 `term::keep`）。Windows 上多两种：`kuaid --pty-host` 是终端
//! 托管进程，一个终端一个，由常驻进程启动（见 `term::host`）；`kuaid --installed` 在刚装好这一版时清掉旧版本的目录。
//!
//! 仓库的读写在这里做：跑 git、解析、算提交图，给前端的是结构化的数据（见 `repo`）。`git.exec`
//! 执行给的任意 git 参数，原样回传输出，测试工具用。协议见 `fr_core::protocol`。
//!
//! 还保存这台电脑的仓库列表、工作区和主机名单（见 `workspaces`），替前端连名单里的主机（见 `dial`），
//! 替别的电脑连这台的名单里的主机（见 `relay`）；经跳板机时 ssh 把 kuaid 自己当 `ProxyCommand` 启动（`--ssh-hop`）。

mod about;
mod archive;
mod autostart;
mod awake;
mod bridge;
mod carry;
mod chat_files;
mod claude_code;
mod cli;
mod clock;
mod closed;
mod conn;
mod context;
#[cfg(unix)]
mod daemon;
#[cfg(windows)]
#[path = "daemon_win.rs"]
mod daemon;
mod deliver;
mod desktop;
mod dial;
mod dirs;
mod doze;
mod entry;
mod events;
mod facts;
mod files;
mod folders;
mod go_on;
mod homes;
mod hooks;
mod inspect;
mod join;
mod junction;
mod kept;
mod keyring;
mod lacks;
mod launch_env;
mod let_in;
mod logfile;
#[cfg(windows)]
mod logon;
mod mail;
mod mcp;
mod memory;
mod mentions;
mod models;
mod mods;
mod names;
mod native;
mod old_chats;
mod operation;
mod origins;
mod out;
mod pair;
#[cfg(windows)]
mod pipe;
#[cfg(target_os = "linux")]
mod place;
mod plugin_auto;
mod private;
mod programs;
mod projects;
mod proxy;
mod quota;
mod relay;
mod replica;
mod repo;
mod resume;
mod rotate;
mod secrets;
mod services;
mod skill;
mod skills;
mod sources;
mod sshx;
mod sync;
mod system;
mod tasks;
mod term;
#[cfg(windows)]
mod tray;
mod trust;
mod twin;
mod warm;
mod web;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod win_task;
mod workspaces;
mod worktree;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    // 被 git 或 ssh 当作 askpass 启动时：去问主进程，打出回答就退出
    if let Some(code) = fr_core::askpass::run_helper() {
        std::process::exit(code);
    }
    // 经跳板机连主机时（见 `dial`、`relay`），被 ssh 当作 ProxyCommand 启动
    if let Some(code) = fr_core::hop::run_helper() {
        std::process::exit(code);
    }
    // 测试里替身的外部程序（只在调试版里）
    #[cfg(debug_assertions)]
    if native::fake::stand_in() {
        return;
    }
    // 上面两种不去掉：askpass 不起程序；ProxyCommand 起的 ssh 用的就是 ssh 交给它的那几根管子，
    // 说明是对的
    #[cfg(windows)]
    win::forget_sshd_state();
    // 开发版用自己的一套主目录（见 `fr_core::profile`），不碰在用的常驻进程
    fr_core::profile::apply_env_defaults(fr_core::profile::Role::Kuaid);
    // 容器和主机共用主目录的，各用各的一套
    #[cfg(target_os = "linux")]
    place::settle();
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let args: Vec<String> = (raw.iter().skip(1))
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // 任务计划程序起的（见 `win_task`、`logon`）、以管理员身份运行的（`logon`）：任务里设不了环境
    // 变量，提权运行的也带不过去，测试实例的主目录用参数带
    #[cfg(windows)]
    let args: Vec<&str> = match args.as_slice() {
        ["--home", home, rest @ ..]
            if rest.first().is_some_and(|flag| {
                [
                    "--spawn-daemon",
                    "--task-start",
                    logon::HELPER_FLAG,
                    logon::KEYS_FLAG,
                ]
                .contains(flag)
            }) =>
        {
            // SAFETY: 这时还没有开别的线程
            unsafe { std::env::set_var("FR_KUAID_HOME", home) };
            rest.to_vec()
        }
        _ => args,
    };
    let result: anyhow::Result<()> = match args.as_slice() {
        ["--version"] => {
            println!("kuaid {VERSION}");
            Ok(())
        }
        // 正式版还是开发版（发版时核对，见 `.github/workflows/release.yml`）
        ["--profile"] => {
            println!("{}", fr_core::profile::describe());
            Ok(())
        }
        ["--stdio"] => {
            stdio();
            Ok(())
        }
        // SSH 会话里跑的是这个：包着 ssh，把它的标准错误接到日志（见 `sshx::run`）
        [sshx::RUN_FLAG, log, program @ ..] => sshx::run(log, program),
        [sshx::tunnel::TETHER_FLAG, program @ ..] => sshx::tunnel::hold(program),
        // 远程页的主机的第一台由 kuaid 找路：被 ssh 当作 ProxyCommand 启动（见 `sshx::route`）
        [sshx::route::VIA_FLAG, host, to_host, to_port] => {
            std::process::exit(sshx::route::helper(host, to_host, to_port))
        }
        // 名单里的主机经别的主机连（见 `dial::pick`）
        [sshx::route::THROUGH_FLAG, server, to_host, to_port] => {
            std::process::exit(sshx::route::through(server, to_host, to_port))
        }
        ["--connect"] => bridge::connect(false),
        // 人明确说启动的：被关闭了的也拉起来（见 `closed`）
        ["--connect", "--start"] => bridge::connect(true),
        // 只连在跑的常驻进程：别的主机来问主机信息（见 `system::hosts`）
        ["--attach"] => bridge::attach(),
        // 手机扫码后用临时密钥登录，sshd 只许运行这个（见 `pair`）
        ["--pair", id] => pair::run(id),
        ["--daemon"] => daemon::run(None),
        ["--daemon", "--resume", state] => daemon::run(Some(state)),
        ["--stop"] => bridge::stop(),
        // 卸载 Kuai 时（选了同时删掉本机的 kuaid）
        ["--remove-startup"] => remove_startup(),
        ["--boot"] => bridge::boot(),
        // 测试实例的开机时启动：带着它自己的 `~/.kuai` 在哪
        ["--boot", "--home", home] => {
            // SAFETY: 这时还没有开别的线程
            unsafe { std::env::set_var("FR_KUAID_HOME", home) };
            bridge::boot()
        }
        #[cfg(windows)]
        ["--pty-host", launch] => term::host::run(launch),
        // 通知区的图标，由常驻进程启动
        #[cfg(windows)]
        [tray::FLAG] => tray::run(),
        // 终端持有进程，一个终端一个，由常驻进程启动（见 `term::keep`）
        #[cfg(target_os = "linux")]
        [term::keep::FLAG, base, fd] => term::keep::run(base, fd),
        #[cfg(windows)]
        ["--installed"] => {
            daemon::clean_old_versions();
            Ok(())
        }
        // Kuai 替转接程序拉起常驻进程时跑的是这个：由我们用「什么句柄都不继承」的办法起，
        // Kuai 那边就不用操心自己手里的管道被常驻进程带走
        #[cfg(windows)]
        ["--spawn-daemon"] => daemon::spawn(&["--daemon"]),
        #[cfg(windows)]
        ["--spawn-daemon", "--resume", state] => daemon::spawn(&["--daemon", "--resume", state]),
        // 编进来的 agent 实现：常驻进程把自己另起成插件进程，在标准输入输出上说话（见 `native`）
        ["agent-impl", name] => native::serve(name),
        // 测试用的假 Claude Code（只在调试版里，见 `native::fake`）
        #[cfg(debug_assertions)]
        ["fake-claude", ..] => {
            native::fake::run();
            Ok(())
        }
        // 照 Codex 开、换对话的替身
        #[cfg(debug_assertions)]
        args if args.contains(&"fake-threads") => {
            native::fake_codex::run(args);
            Ok(())
        }
        // 照 Codex 的办法读按键的替身
        #[cfg(all(windows, debug_assertions))]
        ["fake-burst"] => {
            native::fake::burst();
            Ok(())
        }
        // AI 程序的钩子（见 `hooks`）：不经命令行的解析，越快越好
        ["hook", rest @ ..] => std::process::exit(cli::hook(rest)),
        // 存着 Windows 密码的任务的动作（见 `logon`）
        #[cfg(windows)]
        ["--task-start", rest @ ..] if rest.len() <= 1 => logon::task_start(rest.first().copied()),
        // 本机的 Kuai、命令行以管理员身份运行的：替没提权的常驻进程注册任务
        #[cfg(windows)]
        [logon::HELPER_FLAG, token] => logon::helper(token),
        // 本机的 Kuai 以管理员身份运行的：替没提权的常驻进程改 administrators_authorized_keys
        #[cfg(windows)]
        [logon::KEYS_FLAG, token] => logon::keys_helper(token),
        // 其余的是命令行
        _ => std::process::exit(cli::run(raw)),
    };
    if let Err(err) = result {
        eprintln!("kuaid: {err:#}");
        std::process::exit(1);
    }
}

/// 卸载时收拾 `~/.kuai` 以外的：常驻进程的开机时启动、存着 Windows 密码的任务、写进别家配置里的代理。都试，报第一个错。
fn remove_startup() -> anyhow::Result<()> {
    services::forget();
    let autostart = autostart::set(false);
    #[cfg(windows)]
    let logon = logon::remove();
    #[cfg(not(windows))]
    let logon = Ok(());
    autostart.and(logon)
}

/// 只服务标准输入输出这一个客户端。
fn stdio() {
    #[cfg(unix)]
    let terms = term::Registry::new(term::pty::spawner(None));
    #[cfg(windows)]
    let terms = term::Registry::new(term::hosted::spawner(fr_core::askpass::random_token()));
    let shared = conn::Shared::new(terms, None, build());
    // 以前传上来、已经过期的文件
    files::sweep(&shared.drop_dir);
    if let Ok(exe) = exe()
        && let Some(dir) = exe.parent()
    {
        shared.start_askpass(dir);
    }
    // 挂断：标准输入没法从别的线程叫停，直接收尾退出
    let ending = shared.clone();
    let hangup = move || {
        finish(&ending);
        std::process::exit(0);
    };
    conn::serve(&shared, std::io::stdin().lock(), std::io::stdout(), hangup);
    finish(&shared);
}

/// 不常驻的收尾：客户端走了，终端里的程序也结束（等它们退出再走，不理挂断的等到被强杀）。
fn finish(shared: &conn::Shared) {
    // 要用连着的对话，先于停插件
    shared.archive.stop_all(shared);
    shared
        .native
        .stop_runners(std::time::Duration::from_secs(8));
    shared.hosts.stop_all();
    shared.native.stop_all();
    shared.forwards.stop_all();
    shared.terms.close_all(std::time::Duration::from_secs(3));
    fr_core::exec::wait_kills(std::time::Duration::from_secs(5));
}

/// 这个程序在哪：从固定入口运行时是入口指向的那一版（Linux 上 `current_exe` 已经顺着符号链接
/// 找到了；Windows 上入口是硬链接，见 [`entry::resolve`]）。
pub fn exe() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(windows)]
    if let Some(real) = entry::resolve(&exe) {
        return Ok(real);
    }
    // 运行中文件被原地换掉（新的改名盖上来）后，Linux 把它写成「原路径 (deleted)」：原处那个新的就是它
    #[cfg(target_os = "linux")]
    if let Some(replaced) = (exe.to_str())
        .and_then(|path| path.strip_suffix(" (deleted)"))
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Ok(replaced);
    }
    Ok(exe)
}

/// 自己装在哪个目录里：`~/.kuai/<版本>-<哈希>/kuaid` 的那一段目录名。不是装出来的就是空的。
pub fn build() -> String {
    exe()
        .ok()
        .and_then(|exe| {
            let name = exe.parent()?.file_name()?.to_str()?.to_string();
            name.starts_with(|c: char| c.is_ascii_digit())
                .then_some(name)
        })
        .unwrap_or_default()
}
