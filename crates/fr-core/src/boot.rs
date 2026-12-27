//! 登录主机后启动 kuaid 转接程序（`kuaid --connect`）的脚本和它打的标记，拨号的两方共用：电脑上
//! 本机的 kuaid 连主机（`kuaid` 的 `dial`），手机自带的 SSH 连主机（`fr-channel` 的
//! `Connection::connect_external`）。
//!
//! 脚本找到程序时先打一行 [`START_MARKER`]、接到它的转接程序上；找不到就打一行 [`MISSING_MARKER`]
//! 报告系统和架构，由拨号的一方装上再来（手机不装，请用户用电脑连一次）。主机是 Linux 还是 Windows
//! 事先不知道，两种写法各一套。

use crate::profile::{self, Profile};

/// 启动脚本找到 kuaid 时先打这一行；前面的输出（比如 `.bashrc` 打印的东西）都跳过
pub const START_MARKER: &str = "KUAID-START";
/// 没装 kuaid 时打这一行，后面跟系统和 CPU 架构（Linux 上是 `uname -s` 和 `uname -m`）
pub const MISSING_MARKER: &str = "KUAID-MISSING";

/// sh 的写法：`.kuai` 放在哪个目录下，返回（前缀，那个目录的写法）。前缀先设 `FR_PROFILE`：主机上
/// 启动的 kuaid 和这边用同一套（开发版的程序被当成正式版用、反过来都一样），它再去连下一台时也照
/// 这一套装、找。正式版是 `$HOME`；开发版再设 `FR_KUAID_HOME`（主机上另起的主目录，见 [`profile`]），
/// 启动的 kuaid 也认它，不碰主机上在用的常驻进程。
pub fn sh_home(profile: &Profile) -> (String, &'static str) {
    match profile {
        Profile::Release => ("export FR_PROFILE=release; ".to_string(), "$HOME"),
        Profile::Dev(name) => (
            format!(
                r#"export FR_PROFILE="{name}"; export FR_KUAID_HOME="{}"; "#,
                profile::remote_home_sh(profile)
            ),
            "$FR_KUAID_HOME",
        ),
    }
}

/// 同 [`sh_home`]，按 Windows 上 `cmd /v:on` 的写法，返回（前缀，那个目录的写法，从用户主目录算起
/// `.kuai` 的相对路径）。
pub fn cmd_home(profile: &Profile) -> (String, String, String) {
    match profile {
        Profile::Release => (
            "set FR_PROFILE=release& ".into(),
            "!USERPROFILE!".into(),
            ".kuai".into(),
        ),
        Profile::Dev(name) => (
            format!(
                "set FR_PROFILE={name}& set FR_KUAID_HOME={}& ",
                profile::remote_home_cmd(profile)
            ),
            "!FR_KUAID_HOME!".into(),
            format!(r".kuai-dev\{name}\.kuai"),
        ),
    }
}

/// 不挑版本，经主机上的固定入口 `~/.kuai/bin/kuai` 启动转接程序（入口 2.1 起常驻进程启动时建，
/// 始终是它在跑的那一版；常驻进程没在跑时由转接程序拉起）。没有入口报告系统和架构。
pub fn entry_script() -> String {
    entry_script_for(profile::current())
}

pub fn entry_script_for(profile: &Profile) -> String {
    launch_script(profile, "bin/kuai")
}

/// 同 [`entry_script`]，只连在跑的常驻进程（`kuaid --attach`）：没在跑的不拉起，也不换版本。
pub fn attach_script() -> String {
    sh_script(profile::current(), "bin/kuai", "--attach")
}

/// Windows 主机上的 [`attach_script`]。
pub fn windows_attach_script() -> String {
    cmd_script(profile::current(), ("bin", "kuai.exe"), "--attach")
}

/// 启动转接程序的脚本（`--connect` 的那几条）改成明确要启动的：常驻进程被关闭了（见
/// [`crate::protocol::ApiError::closed`]）也拉起来。
pub fn starting(script: &str) -> String {
    script.replacen(" --connect", " --connect --start", 1)
}

/// `program`（`~/.kuai` 下的路径）在就启动它的转接程序，不在就报告系统和架构，后面跟着 `gzip`＝主机上
/// 有它，装的时候能传压过的。包一层 `sh -c`，用户的登录 shell 是 fish 之类时也能跑。
pub fn launch_script(profile: &Profile, program: &str) -> String {
    sh_script(profile, program, "--connect")
}

fn sh_script(profile: &Profile, program: &str, flag: &str) -> String {
    let (pre, home) = sh_home(profile);
    format!(
        r#"sh -c '{pre}A="{home}/.kuai/{program}"; if [ -x "$A" ]; then echo {START_MARKER}; exec "$A" {flag}; fi; echo "{MISSING_MARKER} $(uname -s) $(uname -m) $(command -v gzip >/dev/null && echo gzip)"'"#
    )
}

/// Windows 主机上的 [`entry_script`]：入口是 `%USERPROFILE%\.kuai\bin\kuai.exe`。
pub fn windows_entry_script() -> String {
    windows_entry_script_for(profile::current())
}

pub fn windows_entry_script_for(profile: &Profile) -> String {
    windows_launch_script(profile, "bin", "kuai.exe")
}

/// `%USERPROFILE%\.kuai\<dir>\<program>` 在就启动它的转接程序，不在就报告系统和架构。
///
/// 包一层 `cmd /c`：sshd 的默认 shell 是命令提示符、Windows PowerShell 还是 PowerShell 7，这一行
/// 都能原样交给 cmd（里面没有 `$`、反引号和双引号），而且经 cmd 启动的程序直接拿到 ssh 的标准输入
/// 输出，字节原样过。先进到目录再按名字启动：主目录带空格时路径不用加引号。
/// `if` 外面那层括号不能省：`if 条件 (…) & 后面的` 在条件不成立时连「后面的」也不执行。
///
/// 主目录用延迟展开（`/v:on` 加 `!USERPROFILE!`）：`%USERPROFILE%` 是先展开再解析的，用户名里合法的
/// `&`、括号会被 cmd 当成语法；延迟展开在解析之后，里面是什么都只是路径。
///
/// 启动时写 `.\<program>`：光写名字，设了 `NoDefaultCurrentDirectoryInExePath` 的系统上 cmd 不在
/// 当前目录里找，会落到 PATH 里别的那一个（固定入口所在的目录就在 PATH 里）。
pub fn windows_launch_script(profile: &Profile, dir: &str, program: &str) -> String {
    cmd_script(profile, (dir, program), "--connect")
}

fn cmd_script(profile: &Profile, (dir, program): (&str, &str), flag: &str) -> String {
    let (pre, home, _) = cmd_home(profile);
    format!(
        r#"cmd /v:on /c "{pre}2>nul cd /d {home}\.kuai\{dir} || (echo {MISSING_MARKER} Windows %PROCESSOR_ARCHITECTURE%& exit /b 0) & (if not exist {program} (echo {MISSING_MARKER} Windows %PROCESSOR_ARCHITECTURE%& exit /b 0)) & echo {START_MARKER}& .\{program} {flag}""#
    )
}
