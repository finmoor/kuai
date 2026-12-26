//! 运行主机上的程序（`gh`、`curl`、`wsl`）一次，读完它的输出。kuaid 不等这个请求了、到时间了，连它起的一起结束。
//! 跑 git 用 [`fr_core::exec::unattended`]。

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use fr_core::exec::Tree;

use crate::rpc::RpcError;
use crate::serve::cancelled;

/// 多久看一眼还等不等
const WATCH: Duration = Duration::from_millis(50);

/// 怎么运行。
pub struct How<'a> {
    /// 写进标准输入的。密码、令牌走这里，命令行别的程序看得到
    pub input: Vec<u8>,
    /// 加在现在的环境变量上；写了 `PATH` 的，程序也照它找
    pub env: &'a [(&'a str, &'a str)],
    pub dir: Option<&'a Path>,
    pub limit: Duration,
    /// 输出（标准输出、标准错误合起来）最多多少字节
    pub most: usize,
}

impl Default for How<'_> {
    fn default() -> Self {
        How {
            input: Vec::new(),
            env: &[],
            dir: None,
            limit: Duration::from_secs(20),
            most: 64 << 20,
        }
    }
}

/// 运行完了。
pub struct Ran {
    /// 退出码；被别的程序结束的是 -1
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// 没运行完。`?` 直接变成给人看的错。
#[derive(Debug)]
pub struct Failed {
    name: String,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// 没有这个命令
    Missing,
    /// 没有这个目录
    Nowhere(PathBuf),
    /// 参数传不过去（Windows 上给 `.cmd` 的，里面有换行）
    Argument,
    /// 到时间了
    Late,
    /// kuaid 不等了
    Cancelled,
    /// 输出的内容过多
    TooMuch,
    Other(String),
}

impl From<Failed> for RpcError {
    fn from(Failed { name, why }: Failed) -> RpcError {
        match why {
            Why::Missing => RpcError::new(RpcError::MISSING, format!("未找到命令 {name}"))
                .en(format!("Command not found: {name}")),
            Why::Nowhere(dir) => {
                let dir = dir.display();
                RpcError::new(RpcError::MISSING, format!("目录不存在：{dir}"))
                    .en(format!("No such directory: {dir}"))
            }
            Why::Argument => {
                RpcError::new(RpcError::INVALID_PARAMS, format!("参数无法传给 {name}"))
                    .en(format!("Cannot pass this argument to {name}"))
            }
            Why::Late => RpcError::new(RpcError::TIMEOUT, format!("{name} 没有响应"))
                .en(format!("No response from {name}")),
            Why::Cancelled => RpcError::cancelled(),
            Why::TooMuch => RpcError::other(format!("{name} 输出的内容过多"))
                .en(format!("{name} printed too much")),
            Why::Other(said) => RpcError::other(format!("无法运行 {name}：{said}"))
                .en(format!("Cannot run {name}: {said}")),
        }
    }
}

/// 命令 `name` 在哪，照 `path`（`PATH` 的写法）找；带目录的不找，看它在不在。不看当前目录和写成相对路径的：
/// 不然仓库里放一个 `git.exe`，就会被当成 git 运行。
pub fn find(name: &str, path: &OsStr) -> Option<PathBuf> {
    let known = |ext: &OsStr| (TAILS.iter()).any(|tail| ext.eq_ignore_ascii_case(&tail[1..]));
    let tails: &[&str] = match cfg!(windows) && !Path::new(name).extension().is_some_and(known) {
        true => &TAILS,
        false => &[""],
    };
    let dirs: Vec<PathBuf> = match name.contains(['/', '\\']) {
        true => vec![PathBuf::new()],
        false => std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .collect(),
    };
    (dirs.iter())
        .flat_map(|dir| {
            tails
                .iter()
                .map(move |tail| dir.join(format!("{name}{tail}")))
        })
        .find(|file| runs(file))
}

/// Windows 上没写扩展名的试这几个
const TAILS: [&str; 4] = [".exe", ".com", ".cmd", ".bat"];

fn runs(file: &Path) -> bool {
    let Ok(meta) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

/// 运行 `name`（名字或完整路径）。退出码不是 0 也算运行完了，自己看 [`Ran::code`]。
pub fn run(name: &str, args: &[&str], how: How) -> Result<Ran, Failed> {
    let failed = |why| Failed {
        name: match Path::new(name).file_name() {
            Some(file) => file.to_string_lossy().into_owned(),
            None => name.to_string(),
        },
        why,
    };
    let given = (how.env.iter()).find(|(key, _)| *key == "PATH");
    let path = match given {
        Some((_, path)) => path.into(),
        None => std::env::var_os("PATH").unwrap_or_default(),
    };
    let file = find(name, &path).ok_or_else(|| failed(Why::Missing))?;
    let mut command = Command::new(file);
    command
        .args(args)
        .envs(how.env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = how.dir {
        if !dir.is_dir() {
            return Err(failed(Why::Nowhere(dir.into())));
        }
        command.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：不弹出控制台窗口
        command.creation_flags(0x0800_0000);
    }
    if cancelled() {
        return Err(failed(Why::Cancelled));
    }
    let until = Instant::now() + how.limit;
    let (tree, pipes) = Tree::spawn(&mut command).map_err(|err| {
        failed(match err.kind() {
            std::io::ErrorKind::InvalidInput => Why::Argument,
            _ => Why::Other(err.to_string()),
        })
    })?;
    if let Some(mut stdin) = pipes.stdin {
        let input = how.input;
        // 它没读完就退出了的写不进去：成没成看退出码
        std::thread::spawn(move || stdin.write_all(&input));
    }
    let (done, ended) = mpsc::channel();
    let size = Arc::new(AtomicUsize::new(0));
    if let Some(pipe) = pipes.stdout {
        read(pipe, true, how.most, size.clone(), done.clone());
    }
    if let Some(pipe) = pipes.stderr {
        read(pipe, false, how.most, size.clone(), done.clone());
    }
    drop(done);
    let give_up = || match () {
        _ if size.load(Ordering::Relaxed) > how.most => Some(Why::TooMuch),
        _ if cancelled() => Some(Why::Cancelled),
        _ if Instant::now() >= until => Some(Why::Late),
        _ => None,
    };
    // 它起的程序还开着输出的，也算没完
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    loop {
        let got = ended.recv_timeout(WATCH);
        if let Some(why) = give_up() {
            tree.end(Duration::ZERO);
            return Err(failed(why));
        }
        match got {
            Ok((true, some)) => stdout = some,
            Ok((false, some)) => stderr = some,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    // 关了输出还没退出的
    let (done, ended) = mpsc::channel();
    let waiting = tree.clone();
    std::thread::spawn(move || done.send(waiting.wait()));
    let status = loop {
        if let Ok(status) = ended.recv_timeout(WATCH) {
            break status.map_err(|err| failed(Why::Other(err.to_string())))?;
        }
        if let Some(why) = give_up() {
            tree.killer().kill();
            return Err(failed(why));
        }
    };
    Ok(Ran {
        code: status.code().unwrap_or(-1),
        stdout,
        stderr,
    })
}

/// 另起一个线程读完一个管子。两个管子合起来到了 `most` 就不再读。
fn read(
    mut pipe: impl Read + Send + 'static,
    out: bool,
    most: usize,
    size: Arc<AtomicUsize>,
    done: mpsc::Sender<(bool, Vec<u8>)>,
) {
    std::thread::spawn(move || {
        let (mut all, mut some) = (Vec::new(), vec![0u8; 64 << 10]);
        loop {
            match pipe.read(&mut some) {
                Ok(n) if n > 0 => {
                    if size.fetch_add(n, Ordering::Relaxed) + n > most {
                        break;
                    }
                    all.extend_from_slice(&some[..n]);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        let _ = done.send((out, all));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 建一个装着替身命令 `name` 的目录：Windows 上是 `.cmd`。
    fn stand_in(name: &str, windows: &str, unix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuai-program-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, text) = match cfg!(windows) {
            true => (dir.join(format!("{name}.cmd")), windows.to_string()),
            false => (dir.join(name), format!("#!/bin/sh\n{unix}\n")),
        };
        std::fs::write(&file, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    /// 只在 `dir` 里找命令。
    fn at(dir: &Path) -> String {
        dir.to_str().unwrap().to_string()
    }

    #[test]
    fn 退出码_两样输出_标准输入_参数() {
        let dir = stand_in(
            "echoes",
            "@echo off\r\nset /p line=\r\necho got %line% %~1\r\necho bad 1>&2\r\nexit /b 3\r\n",
            "read line; echo \"got $line $1\"; echo bad >&2; exit 3",
        );
        let path = at(&dir);
        let env = [("PATH", path.as_str())];
        let how = || How {
            input: b"hi\n".to_vec(),
            env: &env,
            ..How::default()
        };
        let ran = run("echoes", &["a b"], how()).unwrap();
        assert_eq!(ran.code, 3);
        assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "got hi a b");
        assert_eq!(String::from_utf8_lossy(&ran.stderr).trim(), "bad");
        let nowhere = dir.join("none");
        let elsewhere = How {
            dir: Some(&nowhere),
            ..how()
        };
        let err = run("echoes", &[], elsewhere).err().unwrap();
        assert_eq!(err.why, Why::Nowhere(nowhere.clone()));
        let err = RpcError::from(run("no-such-program", &[], how()).err().unwrap());
        assert_eq!(err.code, RpcError::MISSING);
        assert_eq!(err.message, "未找到命令 no-such-program");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn 到时间了_输出太多_连它起的一起结束() {
        let dir = stand_in(
            "slow",
            "@echo off\r\n%SystemRoot%\\System32\\ping.exe -n 30 127.0.0.1 >nul\r\n",
            "/bin/sleep 30",
        );
        let path = at(&dir);
        let env = [("PATH", path.as_str())];
        let how = How {
            env: &env,
            limit: Duration::from_millis(300),
            ..How::default()
        };
        let started = Instant::now();
        let err = run("slow", &[], how).err().unwrap();
        assert_eq!(err.why, Why::Late);
        assert_eq!(RpcError::from(err).message, "slow 没有响应");
        assert!(started.elapsed() < Duration::from_secs(10));
        std::fs::remove_dir_all(dir).unwrap();

        let dir = stand_in("wordy", "@echo 1234567890\r\n", "echo 1234567890");
        let path = at(&dir);
        let env = [("PATH", path.as_str())];
        let how = |most| How {
            env: &env,
            most,
            ..How::default()
        };
        assert_eq!(run("wordy", &[], how(5)).err().unwrap().why, Why::TooMuch);
        assert_eq!(run("wordy", &[], how(50)).unwrap().code, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn 找程序不看当前目录() {
        let dir = stand_in("mine", "@echo x\r\n", "echo x");
        assert!(find("mine", dir.as_os_str()).is_some());
        assert!(find("mine", OsStr::new("")).is_none());
        assert!(find("mine", OsStr::new(".")).is_none());
        // 目录不算
        let parent = dir.parent().unwrap();
        assert!(
            find(
                dir.file_name().unwrap().to_str().unwrap(),
                parent.as_os_str()
            )
            .is_none()
        );
        // 写了完整路径的
        let full = dir.join("mine");
        assert!(find(full.to_str().unwrap(), OsStr::new("")).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
