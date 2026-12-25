//! 在主机上启动、安装 kuaid 用的脚本：按版本启动、测试连接、安装，本机 kuaid 拨号才用。
//!
//! 启动脚本的写法、它打的标记（[`START_MARKER`]、[`MISSING_MARKER`]）和经固定入口的那一条在
//! [`fr_core::boot`]，手机自带的 SSH 连主机时也用。

pub(super) use fr_core::boot::{
    MISSING_MARKER, START_MARKER, attach_script, entry_script, windows_attach_script,
    windows_entry_script,
};
use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;
use fr_core::boot::{cmd_home, launch_script, sh_home, windows_launch_script};
use fr_core::profile::{self, Profile};

/// 主机是哪种系统。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
}

impl Os {
    /// 给人看的名字。
    pub fn label(self) -> &'static str {
        match self {
            Os::Linux => "Linux",
            Os::Windows => "Windows",
        }
    }
}

/// 远程执行的启动脚本：这一版的 kuaid 装了就启动它的转接程序，没装就报告系统和架构。
/// 包一层 `sh -c`，用户的登录 shell 是 fish 之类时也能跑。
pub(super) fn bootstrap_script(dir: &str) -> String {
    bootstrap_script_for(profile::current(), dir)
}

fn bootstrap_script_for(profile: &Profile, dir: &str) -> String {
    launch_script(profile, &format!("{dir}/kuaid"))
}

/// 测试连接用的脚本：先打 `git --version`（握手时在标记前的几行里找它），再照 [`bootstrap_script`]
/// 没装 kuaid 时的报法报告系统和架构，后面加两位（1 或 0；`dir` 是 None 时不报）：`dir` 那一版的
/// kuaid 在不在，固定入口（见 [`entry_script`]）在不在。只看，不装、不启动 kuaid。
pub(super) fn probe_script(dir: Option<&str>) -> String {
    probe_script_for(profile::current(), dir)
}

fn probe_script_for(profile: &Profile, dir: Option<&str>) -> String {
    let (pre, home) = sh_home(profile);
    let (check, flag) = match dir {
        Some(dir) => (
            format!(
                r#"K=0; [ -x "{home}/.kuai/{dir}/kuaid" ] && K=1; E=0; [ -x "{home}/.kuai/bin/kuai" ] && E=1; "#
            ),
            " $K $E",
        ),
        None => (String::new(), ""),
    };
    format!(
        r#"sh -c '{pre}git --version 2>/dev/null; {check}echo "{MISSING_MARKER} $(uname -s) $(uname -m){flag}"'"#
    )
}

/// Windows 服务器上测试连接用的脚本，报法和 [`probe_script`] 一样。看 kuaid、入口在不在时先进到那个
/// 目录（主目录带空格时路径不用加引号，同 [`windows_bootstrap_script`]）；`!K!`、`!E!` 要延迟展开。
pub(super) fn windows_probe_script(dir: Option<&str>) -> String {
    windows_probe_script_for(profile::current(), dir)
}

fn windows_probe_script_for(profile: &Profile, dir: Option<&str>) -> String {
    let home = profile::remote_home_cmd(profile);
    match dir {
        Some(dir) => format!(
            r#"cmd /v:on /c "set K=0& set E=0& (2>nul cd /d {home}\.kuai\{dir} && if exist kuaid.exe set K=1)& (2>nul cd /d {home}\.kuai\bin && if exist kuai.exe set E=1)& git --version 2>nul & echo {MISSING_MARKER} Windows %PROCESSOR_ARCHITECTURE% !K! !E!""#
        ),
        None => format!(
            r#"cmd /c "git --version 2>nul & echo {MISSING_MARKER} Windows %PROCESSOR_ARCHITECTURE%""#
        ),
    }
}

/// 服务器报的系统名是哪种系统。Windows 上经 Git 带的 sh 问到的是 `MINGW64_NT-10.0-…` 这类。
pub(super) fn server_os(name: &str) -> Option<Os> {
    let upper = name.to_uppercase();
    if upper == "LINUX" {
        Some(Os::Linux)
    } else if upper == "WINDOWS"
        || ["MINGW", "MSYS", "CYGWIN"]
            .iter()
            .any(|p| upper.starts_with(p))
    {
        Some(Os::Windows)
    } else {
        None
    }
}

/// Windows 服务器上的启动脚本，做的事和 [`bootstrap_script`] 一样，写法见
/// [`fr_core::boot::windows_launch_script`]。
pub(super) fn windows_bootstrap_script(dir: &str) -> String {
    windows_bootstrap_script_for(profile::current(), dir)
}

fn windows_bootstrap_script_for(profile: &Profile, dir: &str) -> String {
    windows_launch_script(profile, dir, "kuaid.exe")
}

/// Windows 服务器上的安装脚本：标准输入进来的是一个 tar.gz 包，里面是 `kuaid.exe` 和它带的 ConPTY，
/// 用系统自带的 `tar.exe` 解开（Windows 10 1803 起就有；PowerShell 从标准输入收二进制会卡住，不用它）。
/// `-z` 它不看，PATH 里排在前面的是 Git 带的 GNU tar 时要写明。
/// 先解到这一次独有的临时目录（`<版本>.tmp.<随机数>`）再改名，免得留下半个文件；别的电脑同时在装
/// 同一版时互不删对方的。这一版已经有人装好了（目录里有 `kuaid.exe`）就用它，不删掉重来：它可能
/// 正在运行。清掉旧版本的事交给刚装好的 kuaid 自己做（`kuaid --installed`）：正在用的那一版、
/// 还有程序占着的目录、刚建的临时目录它会留着。
pub(super) fn windows_install_script(dir: &str) -> String {
    windows_install_script_for(profile::current(), dir)
}

fn windows_install_script_for(profile: &Profile, dir: &str) -> String {
    let (pre, _, rel) = cmd_home(profile);
    format!(
        r#"cmd /v:on /c "{pre}cd /d !USERPROFILE! && (if not exist {rel} mkdir {rel}) && cd {rel} && set T={dir}.tmp.!RANDOM!!RANDOM!&& mkdir !T! && tar -xzf - -C !T! && (if exist {dir}\kuaid.exe (rmdir /s /q !T!) else ((if exist {dir} rmdir /s /q {dir}) & ren !T! {dir} || (rmdir /s /q !T! & if not exist {dir}\kuaid.exe exit /b 1))) && {dir}\kuaid.exe --installed""#
    )
}

/// 几个文件打成一个 tar 包（ustar 格式），文件名不超过 100 字节。
pub(super) fn tar_files(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let total: usize = files.iter().map(|(_, data)| 512 + data.len() + 511).sum();
    let mut archive = Vec::with_capacity(total + 1024);
    for (name, data) in files {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let mut field =
            |at: usize, text: &str| header[at..at + text.len()].copy_from_slice(text.as_bytes());
        field(100, "0000755\0");
        field(108, "0000000\0");
        field(116, "0000000\0");
        field(124, &format!("{:011o}\0", data.len()));
        field(136, "00000000000\0");
        // 校验和算的时候这一格当成 8 个空格
        field(148, "        ");
        // 普通文件
        field(156, "0");
        field(257, "ustar\0");
        field(263, "00");
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        archive.extend_from_slice(&header);
        archive.extend_from_slice(data);
        // 内容补齐到 512 的整数倍
        archive.resize(archive.len().div_ceil(512) * 512, 0);
    }
    // 最后是两块全零
    archive.resize(archive.len() + 1024, 0);
    archive
}

/// 压成 gzip：kuaid 压过只有三分之一大，传得快。
pub(super) fn gzip(data: &[u8]) -> Vec<u8> {
    let mut packer = GzEncoder::new(Vec::with_capacity(data.len() / 2), Compression::default());
    // 写进内存，不会出错
    let _ = packer.write_all(data);
    packer.finish().unwrap_or_default()
}

/// 安装脚本收到的程序不完整（上传中途断了）时的退出码。
pub(super) const INSTALL_INCOMPLETE: i32 = 3;

/// 远程执行的安装脚本，kuaid 程序从标准输入进来，一共 `size` 字节；`gzip`＝是压过的（见 [`gzip`]）。
///
/// 收完先核对大小，对不上就删掉、以 [`INSTALL_INCOMPLETE`] 退出：`ssh -T` 没有伪终端，上传中途断开时
/// 远端只是读到标准输入的结尾，cat 照样成功，原来会把半个程序当成装好了发布出去，之后启动脚本只看
/// 文件在不在，连不上也不会重装。临时文件名带上 shell 的进程号，同一版本同时装的两边不共用它。
///
/// 装好以后删掉旧版本，留着在用的：常驻进程的，和共用这个主目录的容器里的（见 `place`）。
pub(super) fn install_script(dir: &str, size: usize, gzip: bool) -> String {
    install_script_for(profile::current(), dir, size, gzip)
}

fn install_script_for(profile: &Profile, dir: &str, size: usize, gzip: bool) -> String {
    let (pre, home) = sh_home(profile);
    let unpack = match gzip {
        true => {
            r#"gzip -dc < "$T" > "$T.x" || { rm -f "$T" "$T.x"; exit 1; }; mv -f "$T.x" "$T"; "#
        }
        false => "",
    };
    format!(
        r#"sh -c 'set -e; {pre}R="{home}/.kuai"; V="{dir}"; T="$R/$V/kuaid.tmp.$$"; mkdir -p "$R/$V"; cat > "$T" || {{ rm -f "$T"; exit 1; }}; if [ "$(wc -c < "$T" | tr -d " ")" != "{size}" ]; then rm -f "$T"; exit {INSTALL_INCOMPLETE}; fi; {unpack}chmod 755 "$T"; mv -f "$T" "$R/$V/kuaid"; cd "$R"; for x in *; do case "$x" in "$V") ;; [0-9]*) K=; for f in run/current in/*/.kuai/run/current; do if [ "$(cat "$f" 2>/dev/null)" = "$x" ]; then K=1; fi; done; if [ -z "$K" ]; then rm -rf -- "$x"; fi ;; esac; done; rm -rf -- "$HOME/.fork-remote"'"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::boot::{entry_script_for, windows_entry_script_for};

    /// 正式版的写法；开发版的见 [`开发版在主机上另起主目录_不碰正式版的`]
    const R: &Profile = &Profile::Release;
    #[cfg(unix)]
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    #[test]
    fn 启动脚本接到常驻进程上_安装脚本不删正在用的那一版() {
        let boot = bootstrap_script_for(R, "1.5.0-abc");
        assert!(boot.contains(r#"exec "$A" --connect"#));
        assert!(boot.contains("/.kuai/1.5.0-abc/kuaid"));
        // 经固定入口的那一条：不挑版本
        let entry = entry_script_for(R);
        assert!(entry.contains(r#"A="$HOME/.kuai/bin/kuai""#), "{entry}");
        assert!(entry.contains(r#"exec "$A" --connect"#), "{entry}");
        let install = install_script_for(R, "1.5.0-abc", 1234, true);
        assert!(install.contains(r#"!= "1234""#), "{install}");
        // 整个脚本包在单引号里，里面不能再有单引号
        for script in [&boot, &entry, &install] {
            assert_eq!(script.matches('\'').count(), 2, "{script}");
        }
    }

    /// 启动脚本真交给 sh 跑：程序不在就报告系统和架构，在就打标记、接到它的转接程序上；测试连接的
    /// 脚本报出这一版、固定入口各在不在。
    #[cfg(unix)]
    #[test]
    fn 启动脚本找得到就启动_找不到报告系统_测试连接的脚本报在不在() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = std::env::temp_dir().join(format!("fr-boot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let run = |script: String| {
            let out = Command::new("sh")
                .arg("-c")
                .arg(script)
                .env("HOME", &home)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let install = |program: &str| {
            let path = home.join(".kuai").join(program);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "#!/bin/sh\necho \"ran $0 $1\"\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let dir = "9.9.9-test";
        let flags = |out: String| {
            let line = out.lines().find(|line| line.starts_with(MISSING_MARKER));
            let words: Vec<String> = (line.unwrap_or_default().split_whitespace().skip(3))
                .map(str::to_string)
                .collect();
            words.join(" ")
        };
        for script in [bootstrap_script_for(R, dir), entry_script_for(R)] {
            let out = run(script);
            assert!(
                out.starts_with(MISSING_MARKER) && !out.contains(START_MARKER),
                "{out}"
            );
            assert!(out.trim_end().ends_with(" gzip"), "{out}");
        }
        assert_eq!(flags(run(probe_script_for(R, Some(dir)))), "0 0");

        // 只有入口：这一版的那条照旧找不到，入口那条接得上
        install("bin/kuai");
        assert!(run(bootstrap_script_for(R, dir)).starts_with(MISSING_MARKER));
        let out = run(entry_script_for(R));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], START_MARKER, "{out}");
        assert!(lines[1].ends_with("/.kuai/bin/kuai --connect"), "{out}");
        assert_eq!(flags(run(probe_script_for(R, Some(dir)))), "0 1");

        install(&format!("{dir}/kuaid"));
        let out = run(bootstrap_script_for(R, dir));
        assert!(
            out.starts_with(START_MARKER) && out.contains("/kuaid --connect"),
            "{out}"
        );
        assert_eq!(flags(run(probe_script_for(R, Some(dir)))), "1 1");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 安装脚本真交给 sh 跑：上传中途断了（只收到一半）就删掉临时文件、以 INSTALL_INCOMPLETE 退出，
    /// 不留下半个程序；收全了装好、可以执行。压过的一样，收全了解不开的也不留下。
    #[cfg(unix)]
    #[test]
    fn 安装脚本收不全就不装_收全了装好() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        let home = std::env::temp_dir().join(format!("fr-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let data = b"#!/bin/sh\necho kuaid\n".repeat(4096);
        let run = |sent: &[u8], size: usize, gzip: bool| {
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(install_script_for(R, "9.9.9-test", size, gzip))
                .env("HOME", &home)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(sent).unwrap();
            child.wait().unwrap().code()
        };
        let dir = home.join(".kuai/9.9.9-test");
        let left = || std::fs::read_dir(&dir).unwrap().count();
        for (sent, packed) in [(data.clone(), false), (gzip(&data), true)] {
            let half = run(&sent[..sent.len() / 2], sent.len(), packed);
            assert_eq!(half, Some(INSTALL_INCOMPLETE));
            assert_eq!(left(), 0, "临时文件没删掉");
            assert_eq!(run(&sent, sent.len(), packed), Some(0));
            assert_eq!(std::fs::read(dir.join("kuaid")).unwrap(), data);
            assert_eq!(left(), 1);
            let mode = std::fs::metadata(dir.join("kuaid"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
            std::fs::remove_file(dir.join("kuaid")).unwrap();
        }
        assert_eq!(run(&data, data.len(), true), Some(1));
        assert_eq!(left(), 0);

        // 再装一次：常驻进程在用的、共用主目录的容器在用的旧版本留着，没人用的删掉
        let root = home.join(".kuai");
        let put = |at: &str, text: &str| {
            let at = root.join(at);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
        for old in ["1.0.0-host", "1.1.0-box", "1.2.0-none", "tasks"] {
            put(&format!("{old}/kuaid"), "");
        }
        put("run/current", "1.0.0-host");
        put("in/box/.kuai/run/current", "1.1.0-box");
        assert_eq!(run(&data, data.len(), false), Some(0));
        let mut kept: Vec<_> = (std::fs::read_dir(&root).unwrap().flatten())
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                "1.0.0-host",
                "1.1.0-box",
                "9.9.9-test",
                "in",
                "run",
                "tasks"
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 测试连接的脚本只看_kuaid_在不在_不装也不启动() {
        for dir in [Some("1.20.0-abc"), None] {
            let (sh, cmd) = (probe_script_for(R, dir), windows_probe_script_for(R, dir));
            for script in [&sh, &cmd] {
                assert!(script.contains(MISSING_MARKER), "{script}");
                assert!(script.contains("git --version"), "{script}");
                assert!(!script.contains(START_MARKER), "{script}");
                assert!(!script.contains("--connect"), "{script}");
                assert!(
                    !script.contains("tar ") && !script.contains("mkdir"),
                    "{script}"
                );
                assert_eq!(script.contains("1.20.0-abc"), dir.is_some(), "{script}");
            }
            assert_eq!(sh.matches('\'').count(), 2, "{sh}");
            // 交给 cmd 的那一条：外面一对双引号，里面没有会被 PowerShell 改掉的字符
            assert_eq!(cmd.matches('"').count(), 2, "{cmd}");
            assert!(!cmd.contains('$') && !cmd.contains('`'), "{cmd}");
            assert!(!cmd.contains("%USERPROFILE%"), "{cmd}");
        }
    }

    /// 照 Windows 的 sshd（默认 shell 是 cmd）那样跑测试连接的脚本：`cmd /c <脚本>`。主目录里带空格、
    /// `&` 和括号，kuaid、固定入口在不在都报得对，`git --version` 在标记之前。
    #[cfg(windows)]
    #[test]
    fn windows_上测试连接的脚本报出_kuaid_在不在和_git() {
        use std::os::windows::process::CommandExt as _;
        let home = std::env::temp_dir().join(format!("kuai probe & (test) {}", std::process::id()));
        let dir = "1.20.0-abc";
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let run = || {
            let out = std::process::Command::new("cmd")
                .raw_arg("/c")
                .raw_arg(windows_probe_script_for(R, Some(dir)))
                .env("USERPROFILE", &home)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let marker = |out: &str| {
            out.lines()
                .find(|line| line.starts_with(MISSING_MARKER))
                .map(|line| line.trim_end().to_string())
        };
        let out = run();
        let arch = std::env::var("PROCESSOR_ARCHITECTURE").unwrap();
        assert_eq!(
            marker(&out),
            Some(format!("{MISSING_MARKER} Windows {arch} 0 0")),
            "{out}"
        );
        // 有 git 时它那一行在标记之前（CI 和开发机上都装着 git）
        let git = out
            .lines()
            .position(|line| line.starts_with("git version "));
        let at = out
            .lines()
            .position(|line| line.starts_with(MISSING_MARKER));
        assert!(git.is_some() && git < at, "{out}");

        let installed = home.join(".kuai").join(dir);
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("kuaid.exe"), b"").unwrap();
        let out = run();
        assert_eq!(
            marker(&out),
            Some(format!("{MISSING_MARKER} Windows {arch} 1 0")),
            "{out}"
        );
        let entry = home.join(".kuai").join("bin");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("kuai.exe"), b"").unwrap();
        let out = run();
        assert_eq!(
            marker(&out),
            Some(format!("{MISSING_MARKER} Windows {arch} 1 1")),
            "{out}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 照 Windows 的 sshd 那样跑两条启动脚本：程序不在就报告系统和架构，在就打标记、启动它。拿这个
    /// 测试程序自己当 kuaid：它不认识 `--connect`，报一句错、以 101 退出。主目录放在测试程序旁边，
    /// 不放系统的临时目录（Defender 拦从临时目录里启动的没签名的程序）。
    ///
    /// 启动的只能是那个目录里的：PATH 只留系统目录（这台电脑装着的 Kuai 不在里面，脚本写错了也
    /// 启动不到它），并设上 `NoDefaultCurrentDirectoryInExePath`，光写名字的脚本在这里过不了。
    #[cfg(windows)]
    #[test]
    fn windows_上启动脚本找得到就启动_找不到报告系统() {
        use std::os::windows::process::CommandExt as _;
        let program = std::env::current_exe().unwrap();
        let home =
            (program.parent().unwrap()).join(format!("kuai boot & (test) {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let system =
            std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        // 脚本打的那几行，和最后的退出码
        let run = |script: String| {
            let out = std::process::Command::new(system.join("cmd.exe"))
                .raw_arg("/c")
                .raw_arg(script)
                .env("USERPROFILE", &home)
                .env("PATH", &system)
                .env("NoDefaultCurrentDirectoryInExePath", "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            // 启动了的：它说不认识的是 `connect`
            let passed = String::from_utf8_lossy(&out.stderr).contains("'connect'");
            (said, out.status.code(), passed)
        };
        let install = |to: std::path::PathBuf| {
            if std::fs::hard_link(&program, &to).is_err() {
                std::fs::copy(&program, &to).unwrap();
            }
        };
        let arch = std::env::var("PROCESSOR_ARCHITECTURE").unwrap();
        let missing = (format!("{MISSING_MARKER} Windows {arch}"), Some(0), false);
        let started = (START_MARKER.to_string(), Some(101), true);
        let dir = "1.20.0-abc";
        // 目录都没有、有目录没有程序：都报告
        for script in [
            windows_bootstrap_script_for(R, dir),
            windows_entry_script_for(R),
        ] {
            assert_eq!(run(script), missing);
        }
        let (version, entry) = (home.join(".kuai").join(dir), home.join(".kuai").join("bin"));
        for at in [&version, &entry] {
            std::fs::create_dir_all(at).unwrap();
        }
        for script in [
            windows_bootstrap_script_for(R, dir),
            windows_entry_script_for(R),
        ] {
            assert_eq!(run(script), missing);
        }
        // 只有入口：这一版的那条照旧报告，入口那条启动它
        install(entry.join("kuai.exe"));
        assert_eq!(run(windows_bootstrap_script_for(R, dir)), missing);
        assert_eq!(run(windows_entry_script_for(R)), started);
        install(version.join("kuaid.exe"));
        assert_eq!(run(windows_bootstrap_script_for(R, dir)), started);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn windows_的脚本交给_cmd_里面没有会被_powershell_改掉的字符() {
        let boot = windows_bootstrap_script_for(R, "1.11.0-abc");
        // 主目录延迟展开：用户名里的 & 和括号不会被 cmd 当成语法
        assert!(boot.starts_with("cmd /v:on /c "), "{boot}");
        assert!(boot.contains(r"!USERPROFILE!\.kuai\1.11.0-abc"), "{boot}");
        assert!(!boot.contains("%USERPROFILE%"), "{boot}");
        assert!(
            boot.ends_with(r#"echo KUAID-START& .\kuaid.exe --connect""#),
            "{boot}"
        );
        // 经固定入口的那一条：不挑版本
        let entry = windows_entry_script_for(R);
        assert!(entry.contains(r"!USERPROFILE!\.kuai\bin "), "{entry}");
        assert!(
            entry.ends_with(r#"echo KUAID-START& .\kuai.exe --connect""#),
            "{entry}"
        );
        let install = windows_install_script_for(R, "1.11.0-abc");
        assert!(
            install
                .contains("set T=1.11.0-abc.tmp.!RANDOM!!RANDOM!&& mkdir !T! && tar -xzf - -C !T!"),
            "{install}"
        );
        assert!(
            install.ends_with(r#"1.11.0-abc\kuaid.exe --installed""#),
            "{install}"
        );
        for script in [&boot, &entry, &install] {
            // 整个脚本包在一对双引号里，PowerShell 原样交给 cmd
            assert!(script.starts_with("cmd /v:on /c \""), "{script}");
            assert_eq!(script.matches('"').count(), 2, "{script}");
            assert!(!script.contains(['$', '`', '\'']), "{script}");
        }
    }

    /// 开发版：主机上的 kuaid 装在 `~/.kuai-dev/<名字>/.kuai` 下，启动、安装、测试连接都看那里，并经
    /// `FR_KUAID_HOME` 告诉启动的 kuaid（见 `fr_core::profile`）；正式版的目录和常驻进程不碰。
    #[test]
    fn 开发版在主机上另起主目录_不碰正式版的() {
        let dev = &Profile::Dev("wt".into());
        let boot = bootstrap_script_for(dev, "1.5.0-abc");
        assert!(
            boot.contains(
                r#"export FR_KUAID_HOME="$HOME/.kuai-dev/wt"; A="$FR_KUAID_HOME/.kuai/1.5.0-abc/kuaid""#
            ),
            "{boot}"
        );
        let install = install_script_for(dev, "1.5.0-abc", 1, true);
        assert!(install.contains(r#"R="$FR_KUAID_HOME/.kuai""#), "{install}");
        let probe = probe_script_for(dev, Some("1.5.0-abc"));
        assert!(
            probe.contains(r#"[ -x "$FR_KUAID_HOME/.kuai/1.5.0-abc/kuaid" ]"#),
            "{probe}"
        );
        for script in [&boot, &install, &probe, &entry_script_for(dev)] {
            assert_eq!(script.matches('\'').count(), 2, "{script}");
            assert!(!script.contains("$HOME/.kuai/"), "{script}");
        }
        let wboot = windows_bootstrap_script_for(dev, "1.5.0-abc");
        assert!(
            wboot.contains(
                r"set FR_KUAID_HOME=!USERPROFILE!\.kuai-dev\wt& 2>nul cd /d !FR_KUAID_HOME!\.kuai\1.5.0-abc "
            ),
            "{wboot}"
        );
        let winstall = windows_install_script_for(dev, "1.5.0-abc");
        assert!(
            winstall.starts_with(
                r#"cmd /v:on /c "set FR_PROFILE=wt& set FR_KUAID_HOME=!USERPROFILE!\.kuai-dev\wt& cd /d !USERPROFILE! && (if not exist .kuai-dev\wt\.kuai mkdir .kuai-dev\wt\.kuai) && cd .kuai-dev\wt\.kuai && "#
            ),
            "{winstall}"
        );
        let wprobe = windows_probe_script_for(dev, Some("1.5.0-abc"));
        assert!(
            wprobe.contains(r"cd /d !USERPROFILE!\.kuai-dev\wt\.kuai\1.5.0-abc "),
            "{wprobe}"
        );
        for script in [&wboot, &winstall, &wprobe, &windows_entry_script_for(dev)] {
            assert!(script.starts_with("cmd /v:on /c \""), "{script}");
            assert_eq!(script.matches('"').count(), 2, "{script}");
            assert!(!script.contains(['$', '`', '\'']), "{script}");
        }
    }

    /// 主机上启动的 kuaid 和这边用同一套（`FR_PROFILE`）：正式版、开发版的启动、安装脚本都带。
    #[test]
    fn 远端启动带上这边的运行档位() {
        let dev = &Profile::Dev("wt".into());
        for (profile, sh, cmd) in [
            (R, "export FR_PROFILE=release; ", "set FR_PROFILE=release& "),
            (dev, r#"export FR_PROFILE="wt"; "#, "set FR_PROFILE=wt& "),
        ] {
            for script in [
                bootstrap_script_for(profile, "1.5.0-abc"),
                entry_script_for(profile),
                install_script_for(profile, "1.5.0-abc", 1, true),
                probe_script_for(profile, Some("1.5.0-abc")),
            ] {
                assert!(script.contains(sh), "{script}");
            }
            // Windows 测试连接的脚本只看在不在、不启动，不用带
            for script in [
                windows_bootstrap_script_for(profile, "1.5.0-abc"),
                windows_entry_script_for(profile),
                windows_install_script_for(profile, "1.5.0-abc"),
            ] {
                assert!(script.contains(cmd), "{script}");
            }
        }
    }

    /// 两台电脑同时往一台 Windows 主机装同一版：各解到自己的临时目录；已经有人装好了的不删掉重来。
    #[cfg(windows)]
    #[test]
    fn windows_上同一版同时装_不删别人刚装好的() {
        use std::os::windows::process::CommandExt as _;
        let home = std::env::temp_dir().join(format!("kuai install (t) {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let system =
            std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        // 装进去的「kuaid.exe」是系统自带的 where.exe：`--installed` 它不认，退出码不管
        let program = std::fs::read(system.join("where.exe")).unwrap();
        let install = |files: &[(&str, Vec<u8>)]| {
            let mut child = Command::new(system.join("cmd.exe"))
                .raw_arg("/c")
                .raw_arg(windows_install_script_for(R, "1.30.0-abc"))
                .env("USERPROFILE", &home)
                .env("PATH", &system)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&gzip(&tar_files(files)))
                .unwrap();
            child.wait().unwrap();
        };
        let root = home.join(".kuai");
        let leftovers = || {
            (std::fs::read_dir(&root).unwrap().flatten())
                .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
                .count()
        };
        install(&[("kuaid.exe", program.clone())]);
        let version = root.join("1.30.0-abc");
        assert!(version.join("kuaid.exe").is_file());
        assert_eq!(leftovers(), 0);
        // 另一台后装完：用已经装好的那一份，不换掉它
        std::fs::write(version.join("mine.txt"), "x").unwrap();
        install(&[("kuaid.exe", program), ("other.txt", b"y".to_vec())]);
        assert!(version.join("mine.txt").is_file());
        assert!(!version.join("other.txt").exists());
        assert_eq!(leftovers(), 0);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 开发版的脚本真交给 sh 跑：正式版目录里的程序不认，开发版目录里的启动，并带着 `FR_KUAID_HOME`；
    /// 安装也装到开发版的目录里。
    #[cfg(unix)]
    #[test]
    fn 开发版的脚本只找开发版目录_启动时带上主目录() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        let dev = &Profile::Dev("wt".into());
        let home = std::env::temp_dir().join(format!("fr-boot-dev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let run = |script: String| {
            let out = Command::new("sh")
                .arg("-c")
                .arg(script)
                .env("HOME", &home)
                .env_remove("FR_KUAID_HOME")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let place = |path: std::path::PathBuf| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "#!/bin/sh\necho \"ran $1 home=$FR_KUAID_HOME\"\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let dir = "9.9.9-test";
        // 只有正式版目录里有：开发版不认
        place(home.join(".kuai").join(dir).join("kuaid"));
        assert!(run(bootstrap_script_for(dev, dir)).starts_with(MISSING_MARKER));
        let dev_root = home.join(".kuai-dev").join("wt");
        place(dev_root.join(".kuai").join(dir).join("kuaid"));
        let out = run(bootstrap_script_for(dev, dir));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], START_MARKER, "{out}");
        assert_eq!(
            lines[1],
            format!("ran --connect home={}", dev_root.display()),
            "{out}"
        );
        // 安装：收全了放在开发版的目录里
        let other = "9.9.8-test";
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(install_script_for(dev, other, 3, false))
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"abc").unwrap();
        assert!(child.wait().unwrap().success());
        assert!(dev_root.join(".kuai").join(other).join("kuaid").is_file());
        assert!(!home.join(".kuai").join(other).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 同上，Windows 上交给 cmd 跑。
    #[cfg(windows)]
    #[test]
    fn windows_上开发版的脚本只找开发版目录() {
        use std::os::windows::process::CommandExt as _;
        let dev = &Profile::Dev("wt".into());
        let program = std::env::current_exe().unwrap();
        let home = (program.parent().unwrap())
            .join(format!("kuai boot dev & (test) {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let system =
            std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let run = |script: String| {
            let out = std::process::Command::new(system.join("cmd.exe"))
                .raw_arg("/c")
                .raw_arg(script)
                .env("USERPROFILE", &home)
                .env("PATH", &system)
                .env("NoDefaultCurrentDirectoryInExePath", "1")
                .env_remove("FR_KUAID_HOME")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            let passed = String::from_utf8_lossy(&out.stderr).contains("'connect'");
            (said, out.status.code(), passed)
        };
        let place = |dir: std::path::PathBuf| {
            std::fs::create_dir_all(&dir).unwrap();
            let to = dir.join("kuaid.exe");
            if std::fs::hard_link(&program, &to).is_err() {
                std::fs::copy(&program, &to).unwrap();
            }
        };
        let arch = std::env::var("PROCESSOR_ARCHITECTURE").unwrap();
        let missing = (format!("{MISSING_MARKER} Windows {arch}"), Some(0), false);
        let started = (START_MARKER.to_string(), Some(101), true);
        let dir = "1.20.0-abc";
        place(home.join(".kuai").join(dir));
        assert_eq!(run(windows_bootstrap_script_for(dev, dir)), missing);
        place(home.join(".kuai-dev").join("wt").join(".kuai").join(dir));
        assert_eq!(run(windows_bootstrap_script_for(dev, dir)), started);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 认得出服务器是哪种系统() {
        assert_eq!(server_os("Linux"), Some(Os::Linux));
        assert_eq!(server_os("Windows"), Some(Os::Windows));
        assert_eq!(server_os("MINGW64_NT-10.0-26300"), Some(Os::Windows));
        assert_eq!(server_os("Darwin"), None);
    }

    #[test]
    fn tar_包系统的_tar_解得开() {
        let data: Vec<u8> = (0..70_001u32).map(|i| (i % 251) as u8).collect();
        let dll: Vec<u8> = (0..1_000u32).map(|i| (i % 7) as u8).collect();
        let archive = tar_files(&[("kuaid.exe", data.clone()), ("conpty.dll", dll.clone())]);
        assert_eq!(archive.len() % 512, 0);
        assert_eq!(&archive[..9], b"kuaid.exe");
        assert_eq!(&archive[124..136], b"00000210561\0");
        assert_eq!(&archive[512..512 + data.len()], &data[..]);
        // 第二个文件的头从第一个文件补齐后的下一块开始
        let second = 512 + data.len().div_ceil(512) * 512;
        assert_eq!(&archive[second..second + 10], b"conpty.dll");
        // 校验和对得上：按 tar 的算法重算一遍
        for at in [0, second] {
            let mut header = archive[at..at + 512].to_vec();
            let stored = std::str::from_utf8(&header[148..154]).unwrap().to_string();
            header[148..156].copy_from_slice(b"        ");
            let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
            assert_eq!(stored, format!("{sum:06o}"));
        }
        // 有 tar 的话真的解一遍（Windows 10 1803 起自带），照装的时候那样压过
        let packed = gzip(&archive);
        assert!(packed.len() < archive.len() / 10, "{}", packed.len());
        let dir = std::env::temp_dir().join(format!("fr-tar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let spawned = Command::new("tar")
            .args(["-xzf", "-"])
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .spawn();
        if let Ok(mut child) = spawned {
            child.stdin.take().unwrap().write_all(&packed).unwrap();
            assert!(child.wait().unwrap().success());
            assert_eq!(std::fs::read(dir.join("kuaid.exe")).unwrap(), data);
            assert_eq!(std::fs::read(dir.join("conpty.dll")).unwrap(), dll);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
