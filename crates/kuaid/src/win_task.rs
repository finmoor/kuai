//! 经任务计划程序拉起常驻进程：以当前用户、不存密码（S4U），没人登录也能运行。
//!
//! 经 sshd 起的进程都带着 Redirection Guard：系统在映像劫持键里给 `sshd.exe` 配了这项缓解策略，它传给
//! 子进程，开了关不掉。转接程序在 ssh 会话里自己起的常驻进程跟着带，它开的终端、定时任务、读额度的
//! 程序都进不了普通用户建的目录联接和符号链接（nvm 的 node 等）。任务计划程序起的进程不带。
//!
//! 实测（Windows 11；管理员经 ssh 登录，沙盒里从没登录过的用户）：
//! - 由它起的进程不带防护，在会话 0；任务删掉、任务的主进程退出，都不影响它拉起的进程。令牌和
//!   经 ssh 起的一样是高完整性（S4U 不拆分管理员的令牌）。
//! - 管理员在自己的 ssh 会话里能注册。没提权的进程（UAC 拆过的令牌）注册时被拒绝；普通用户默认没有
//!   「作为批处理作业登录」的权限，任务不运行。这两种调用方都照旧自己起。
//! - 没人登录时 DPAPI 用不了，凭据管理器里存着的一条都解不开，而且**一读系统就把它们的文件全删了**
//!   （有别的会话以密码登录着也一样）：git、gh、agy、网络共享的登录都没了。所以存着凭据时不经它拉
//!   （[`credentials_saved`]）。拉起时还没有、之后才存的，读得出，不会删。ssh 会话里直接起的读不到
//!   （ERROR_NO_SUCH_LOGON_SESSION），不会删。
//! - WMI 的 `Win32_Process.Create` 起的照样带着（父进程 WmiPrvSE 也带），不行。
//!
//! 每次现注册一个任务（名字带进程号，几条连接同时起互不相干），运行，等常驻进程起来以后删掉
//! （[`Scheduled`] 丢弃时）。动作是 `kuaid --spawn-daemon`：拉起常驻进程，自己马上退出。

use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};
use fr_core::tf;

/// 起子进程时不给它开控制台（CREATE_NO_WINDOW）
const NO_WINDOW: u32 = 0x0800_0000;

/// 注册了的任务：丢弃时删掉。已经起来的进程不受影响。
pub struct Scheduled {
    name: String,
}

impl Drop for Scheduled {
    fn drop(&mut self) {
        let _ = schtasks(&["/Delete", "/TN", &self.name, "/F"]);
    }
}

/// 当前用户的凭据管理器里存着东西：经任务拉起的常驻进程（和它开的程序）一读就全没了，不能经它拉。
pub fn credentials_saved() -> bool {
    let home = PathBuf::from(fr_core::dir::home());
    [("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local")]
        .into_iter()
        .map(|(name, folder)| {
            std::env::var_os(name)
                .filter(|dir| !dir.is_empty())
                .map_or_else(|| home.join("AppData").join(folder), PathBuf::from)
        })
        .any(|dir| has_files(&dir.join("Microsoft").join("Credentials")))
}

/// 目录里有没有东西；读不了（不是「没有这个目录」）当作有。
fn has_files(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}

/// 注册一个以当前用户运行 `exe args` 的任务（测试实例在前面带上 `--home <主目录>`：任务里设不了
/// 环境变量），马上运行。`dir` 放一会儿任务的 XML。
pub fn run(dir: &Path, exe: &Path, args: &[&str]) -> Result<Scheduled> {
    let sid = crate::pipe::user_sid()?;
    let home = crate::dirs::home_dir().to_string_lossy().into_owned();
    let mut line: Vec<String> = Vec::new();
    if crate::dirs::isolated() {
        line.push("--home".into());
        line.push(home.clone());
    }
    line.extend(args.iter().map(|arg| arg.to_string()));
    let exe = exe.to_string_lossy();
    let exe = exe.strip_prefix(r"\\?\").unwrap_or(&exe);
    let xml = task_xml(&sid, exe, &crate::term::conpty::command_line(&line), &home);
    let file = dir.join(format!("task-{}.xml", std::process::id()));
    std::fs::write(&file, utf16(&xml))
        .with_context(|| tf!("无法写入 {path}", path = file.display()))?;
    let name = format!("Kuai kuaid {}", std::process::id());
    let created = schtasks(&[
        "/Create",
        "/TN",
        &name,
        "/XML",
        &file.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&file);
    created?;
    let task = Scheduled { name };
    schtasks(&["/Run", "/TN", &task.name])?;
    Ok(task)
}

/// 任务的 XML。只能手动运行（没有触发器）；不限运行时长；用电池时照样运行；优先级是正常
/// （默认的 7 是低于正常，常驻进程起的终端、程序都会跟着低）。
fn task_xml(sid: &str, command: &str, arguments: &str, dir: &str) -> String {
    let (sid, command, arguments, dir) =
        (escape(sid), escape(command), escape(arguments), escape(dir));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Kuai kuaid</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>S4U</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// `schtasks /XML` 读的文件：UTF-16 小端，带字节序标记。
fn utf16(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

fn schtasks(args: &[&str]) -> Result<()> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let exe = Path::new(&root).join("System32").join("schtasks.exe");
    let output = Command::new(&exe)
        .args(args)
        .stdin(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
        .with_context(|| tf!("无法启动 {program}", program = exe.display()))?;
    if !output.status.success() {
        let text = crate::launch_env::text_of(&output.stderr);
        let code = output.status.code().unwrap_or(-1);
        bail!("schtasks {} ({code}): {}", args[0], text.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 任务的_xml_以当前用户不存密码运行_转义_优先级正常() {
        let xml = task_xml(
            "S-1-5-21-1-2-3-1001",
            r"C:\Users\A&B\.kuai\2.3.1-x\kuaid.exe",
            r#"--home "C:\Users\A&B" --spawn-daemon"#,
            r"C:\Users\A&B",
        );
        assert!(xml.contains("<UserId>S-1-5-21-1-2-3-1001</UserId>"));
        assert!(xml.contains("<LogonType>S4U</LogonType>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Priority>4</Priority>"));
        assert!(xml.contains(r"<Command>C:\Users\A&amp;B\.kuai\2.3.1-x\kuaid.exe</Command>"));
        assert!(xml.contains(
            r"<Arguments>--home &quot;C:\Users\A&amp;B&quot; --spawn-daemon</Arguments>"
        ));
        assert!(!xml.contains("<Triggers>"));
    }

    #[test]
    fn 存没存着凭据_看目录里有没有文件_没有目录算没有() {
        let dir = crate::files::tests::TempDir::new();
        let creds = dir.0.join("Credentials");
        assert!(!has_files(&creds));
        std::fs::create_dir_all(&creds).unwrap();
        assert!(!has_files(&creds));
        std::fs::write(creds.join("DFBE70A7"), b"x").unwrap();
        assert!(has_files(&creds));
        // 读不了：当作有
        assert!(has_files(&creds.join("DFBE70A7")));
    }

    #[test]
    fn 写成带字节序标记的_utf16() {
        assert_eq!(
            utf16("<a/>"),
            [0xFF, 0xFE, b'<', 0, b'a', 0, b'/', 0, b'>', 0]
        );
    }
}
