//! SSH 页的「密钥」：这台电脑 `~/.ssh` 里的私钥。
//!
//! 类型、指纹、生成都用系统的 ssh-keygen。「安装到主机」照那台主机的设置登录过去（同
//! [`super::command`]，要密码照常问发起的客户端），把公钥加进它的
//! `~/.ssh/authorized_keys`。

use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::Tree;
use fr_core::i18n::tr;
use fr_core::protocol::SshKey;
use fr_core::{ssh, tf};

use super::answers;
use super::sftp::Dial;

/// ssh 不指定私钥时自己会试的那几个名字
const DEFAULT: [&str; 6] = [
    "id_rsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
    "id_dsa",
];
/// `~/.ssh` 里不是密钥的
const OTHER: [&str; 3] = ["config", "environment", "rc"];
/// 私钥文件不会比这个大
const MAX: u64 = 64 << 10;

/// 在主机上执行的：标准输入来的那一行公钥加进 `authorized_keys`；已有的（类型和内容一样）不重复加，
/// 原来最后一行没换行的先补上。
const INSTALL: &str = concat!(
    r#"sh -c 'umask 077; set -f; mkdir -p "$HOME/.ssh" || exit 1; "#,
    r#"f="$HOME/.ssh/authorized_keys"; IFS= read -r key; set -- $key; [ -n "$2" ] || exit 1; "#,
    r#"grep -qF -- "$1 $2" "$f" 2>/dev/null && exit 0; "#,
    r#"[ -s "$f" ] && [ -n "$(tail -c1 "$f")" ] && echo >> "$f"; printf "%s\n" "$key" >> "$f"'"#,
);

/// 这台电脑放密钥的目录。ssh 认的是用户真正的主目录（测试用的 `FR_KUAID_HOME` 管不到它）。
pub fn dir() -> PathBuf {
    PathBuf::from(fr_core::dir::home()).join(".ssh")
}

/// 和 ssh 在一处的 ssh-keygen。
fn keygen() -> PathBuf {
    let name = match cfg!(windows) {
        true => "ssh-keygen.exe",
        false => "ssh-keygen",
    };
    match ssh::program().parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(name),
        _ => PathBuf::from(name),
    }
}

/// 运行 ssh-keygen，返回它的标准输出；失败时错误是它最后报的那一句。
fn run_keygen(args: &[&OsStr]) -> Result<String> {
    let mut cmd = Command::new(keygen());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ssh::no_window(&mut cmd);
    let output = cmd.output().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
        _ => anyhow!(err).context(tr("无法启动 ssh-keygen")),
    })?;
    if !output.status.success() {
        let log = String::from_utf8_lossy(&output.stderr);
        let last = log.lines().map(str::trim).rfind(|line| !line.is_empty());
        bail!("{}", last.unwrap_or(tr("ssh-keygen 运行失败")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `dir` 里的私钥：默认名字的在前，再按名字。
pub fn list(dir: &Path) -> Vec<SshKey> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_private(dir, name))
        .collect();
    names.sort_by_cached_key(|name| (!DEFAULT.contains(&name.as_str()), name.to_lowercase()));
    names.into_iter().map(|name| describe(dir, name)).collect()
}

/// 能当密钥的文件名：不带目录，不是 `~/.ssh` 里别的那些文件。
fn plain(name: &str) -> bool {
    let odd = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    let other = name.ends_with(".pub")
        || name.starts_with("known_hosts")
        || name.starts_with("authorized_keys")
        || OTHER.contains(&name);
    !name.is_empty()
        && name == name.trim()
        && !name.starts_with(['.', '-'])
        && !name.chars().any(odd)
        && !other
}

/// 是不是私钥：看开头那一行。
fn is_private(dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    let sized = |meta: std::fs::Metadata| meta.is_file() && meta.len() <= MAX;
    if !plain(name) || !std::fs::metadata(&path).is_ok_and(sized) {
        return false;
    }
    let mut head = [0u8; 64];
    let read = std::fs::File::open(&path)
        .and_then(|mut file| file.read(&mut head))
        .unwrap_or(0);
    looks_private(&String::from_utf8_lossy(&head[..read]))
}

/// 开头是 `-----BEGIN … PRIVATE KEY-----`。
fn looks_private(text: &str) -> bool {
    let first = text.trim_start_matches('\u{feff}').lines().next();
    first.is_some_and(|line| line.starts_with("-----BEGIN ") && line.contains("PRIVATE KEY"))
}

fn public_path(private: &Path) -> PathBuf {
    let mut name = private.as_os_str().to_os_string();
    name.push(".pub");
    PathBuf::from(name)
}

/// `.pub` 里的那一行。
fn read_public(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines().map(str::trim);
    let line = lines.find(|line| !line.is_empty() && !line.starts_with('#'))?;
    Some(line.to_string())
}

/// 从私钥里取公钥；设了口令的取不出来。
fn derive_public(private: &Path) -> Option<String> {
    let args = ["-y", "-P", "", "-f"].map(OsStr::new);
    let out = run_keygen(&[&args[..], &[private.as_os_str()]].concat()).ok()?;
    let line = out.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// 密钥的公钥：`.pub` 里的，没有就从私钥里取。
fn public_of(private: &Path) -> Option<String> {
    read_public(&public_path(private)).or_else(|| derive_public(private))
}

fn describe(dir: &Path, name: String) -> SshKey {
    let path = dir.join(&name);
    let side = public_path(&path);
    // 有 .pub 的看它；没有的让 ssh-keygen 从私钥里取（新格式的不用口令）
    let source = match side.is_file() {
        true => &side,
        false => &path,
    };
    let (kind, fingerprint) = print_of(source).unwrap_or_default();
    SshKey {
        default: DEFAULT.contains(&name.as_str()),
        public: public_of(&path).unwrap_or_default(),
        name,
        kind,
        fingerprint,
    }
}

/// 类型和指纹。
fn print_of(path: &Path) -> Option<(String, String)> {
    let out = run_keygen(&[OsStr::new("-l"), OsStr::new("-f"), path.as_os_str()]).ok()?;
    parse_print(out.lines().next()?)
}

/// `ssh-keygen -l` 的一行（`256 SHA256:… 备注 (ED25519)`）→ 类型、指纹。RSA、ECDSA 带上位数。
fn parse_print(line: &str) -> Option<(String, String)> {
    let mut words = line.split_whitespace();
    let (bits, print) = (words.next()?, words.next()?);
    let kind = line.trim_end().strip_suffix(')')?.rsplit_once('(')?.1;
    let kind = match kind {
        "RSA" | "ECDSA" | "DSA" => format!("{kind} {bits}"),
        _ => kind.to_string(),
    };
    Some((kind, print.to_string()))
}

/// 新密钥放哪：名字要能当文件名、不和已有的重名；`dir` 没有就建，只有自己能进。
fn fresh(dir: &Path, name: &str) -> Result<PathBuf> {
    if !plain(name) {
        bail!(tr("名称无效"));
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let path = dir.join(name);
    if path.exists() || public_path(&path).exists() {
        bail!(tf!("{name} 已存在", name = name));
    }
    Ok(path)
}

/// 生成一对：`kind` 是 `ed25519` 或 `rsa`（4096 位），`passphrase` 空的是不设口令。
pub fn generate(dir: &Path, name: &str, kind: &str, passphrase: &str) -> Result<()> {
    let kind: &[&str] = match kind {
        "ed25519" => &["-t", "ed25519"],
        "rsa" => &["-t", "rsa", "-b", "4096"],
        other => bail!(tf!("未知密钥类型：{kind}", kind = other)),
    };
    // ssh-keygen 自己的规矩，这里先说清楚
    if (1..5).contains(&passphrase.len()) {
        bail!(tr("口令至少 5 个字符"));
    }
    let path = fresh(dir, name)?;
    let mut args: Vec<&OsStr> = vec![OsStr::new("-q")];
    args.extend(kind.iter().map(OsStr::new));
    args.extend(["-N", passphrase, "-f"].map(OsStr::new));
    args.push(path.as_os_str());
    run_keygen(&args).map(drop)
}

/// 没人用的名字：`name` 有了就在后面加序号（`id_ed25519-2`）。
fn free_name(dir: &Path, name: &str) -> String {
    let taken = |name: &str| dir.join(name).exists() || public_path(&dir.join(name)).exists();
    let numbered = (2..).map(|n| format!("{name}-{n}"));
    let mut names = std::iter::once(name.to_string()).chain(numbered);
    names.find(|name| !taken(name)).unwrap_or_default()
}

/// 把一把私钥存进 `dir`，重名的在名字后面加序号。`public` 是它的公钥那一行，没给就从私钥里取。
pub fn import(dir: &Path, name: &str, private: &[u8], public: &str) -> Result<()> {
    let text = std::str::from_utf8(private)
        .ok()
        .filter(|text| private.len() as u64 <= MAX && looks_private(text))
        .with_context(|| tr("所选文件不是私钥"))?;
    let path = fresh(dir, &free_name(dir, name))?;
    // 换行统一成 \n、末尾补上：不然 ssh 认不出
    let mut text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    if !text.ends_with('\n') {
        text.push('\n');
    }
    write_new(&path, text.as_bytes(), true)?;
    let public = public.lines().next().unwrap_or_default().trim();
    let public = match public.is_empty() {
        false => Some(public.to_string()),
        true => derive_public(&path),
    };
    if let Some(public) = public {
        write_new(&public_path(&path), format!("{public}\n").as_bytes(), false)?;
    }
    Ok(())
}

/// 新建一个文件写进去；私钥建的时候就只有自己能读。
fn write_new(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = private;
    options
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| tf!("无法写入 {path}", path = path.display()))
}

/// 把 `dir` 里密钥 `name` 的公钥装到主机 `host` 上。
pub fn install(dial: &Dial, dir: &Path, name: &str, host: &str) -> Result<()> {
    if !is_private(dir, name) {
        bail!(tr("未找到密钥"));
    }
    let public = public_of(&dir.join(name)).with_context(|| tr("缺少公钥文件"))?;
    let (cmd, tags) = super::command(dial, (host, INSTALL), false)?;
    let result = push(cmd, &dial.run, &public);
    // 没成的当作没登录上：输入过的密码不留，下次再问
    match &result {
        Ok(()) => answers::confirm(&tags),
        Err(_) => answers::reject(&tags),
    }
    tags.iter().for_each(|tag| answers::forget(tag));
    result
}

/// 起 ssh，把公钥从标准输入送过去，等它结束；失败时错误是 ssh 最后报的那一句。
fn push(mut cmd: Command, run: &Path, public: &str) -> Result<()> {
    let log = super::log_path(run)?;
    let result = (|| {
        let file = super::open_log(&log, false)
            .with_context(|| tf!("无法写入 {path}", path = log.display()))?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(file));
        ssh::no_window(&mut cmd);
        let (tree, pipes) = Tree::spawn(&mut cmd).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
            _ => anyhow!(err).context(tr("无法启动 ssh")),
        })?;
        // 写不进去是 ssh 已经退出了，原因在日志里
        if let Some(mut stdin) = pipes.stdin {
            let _ = stdin.write_all(format!("{public}\n").as_bytes());
        }
        if tree.wait().context(tr("无法启动 ssh"))?.success() {
            return Ok(());
        }
        let text = std::fs::read(&log).unwrap_or_default();
        match ssh::failure(&String::from_utf8_lossy(&text)) {
            Some(reason) => bail!("{reason}"),
            None => bail!(tr("主机上的安装命令失败")),
        }
    })();
    let _ = std::fs::remove_file(&log);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE: &str =
        "-----BEGIN OPENSSH PRIVATE KEY-----\r\nAAAA\r\n-----END OPENSSH PRIVATE KEY-----";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fr-ssh-keys-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn 认出类型和指纹() {
        let parsed = |line| parse_print(line).unwrap();
        assert_eq!(
            parsed("256 SHA256:abc/def+1 user@host (ED25519)"),
            ("ED25519".to_string(), "SHA256:abc/def+1".to_string())
        );
        assert_eq!(parsed("4096 SHA256:x no comment (RSA)").0, "RSA 4096");
        assert_eq!(parsed("256 SHA256:x a (b) c (ECDSA)\n").0, "ECDSA 256");
        assert_eq!(parse_print("not a key"), None);
    }

    #[test]
    fn 名字要能当文件名() {
        for name in ["id_ed25519", "deploy-key", "work.2026"] {
            assert!(plain(name), "{name}");
        }
        for name in [
            "",
            " a",
            ".hidden",
            "-f",
            "a/b",
            "a\\b",
            "..",
            "id.pub",
            "config",
            "known_hosts.old",
            "authorized_keys",
        ] {
            assert!(!plain(name), "{name}");
        }
    }

    #[test]
    fn 导入_列出_不覆盖已有的() {
        let dir = scratch("import").join(".ssh");
        import(&dir, "work", PRIVATE.as_bytes(), "ssh-ed25519 AAAA me@pc\n").unwrap();
        // 换行统一、末尾补上
        let saved = std::fs::read_to_string(dir.join("work")).unwrap();
        assert!(!saved.contains('\r') && saved.ends_with("KEY-----\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join("work")), 0o600);
        }
        // 重名的加序号；不是私钥的、名字不对的不收
        import(&dir, "work", PRIVATE.as_bytes(), "").unwrap();
        assert!(dir.join("work-2").is_file());
        assert!(import(&dir, "other", b"ssh-ed25519 AAAA", "").is_err());
        assert!(import(&dir, "../up", PRIVATE.as_bytes(), "").is_err());
        // 别的文件不算密钥；默认名字的排前面
        std::fs::write(dir.join("config"), "Host *\n").unwrap();
        std::fs::write(dir.join("known_hosts"), "x\n").unwrap();
        std::fs::write(dir.join("notes"), "hello\n").unwrap();
        std::fs::write(dir.join("id_rsa"), PRIVATE).unwrap();
        let keys = list(&dir);
        let names: Vec<&str> = keys.iter().map(|key| key.name.as_str()).collect();
        assert_eq!(names, ["id_rsa", "work", "work-2"]);
        assert!(keys[0].default && !keys[1].default);
        assert_eq!(keys[1].public, "ssh-ed25519 AAAA me@pc");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn 生成前先查名字和口令() {
        let dir = scratch("generate");
        assert!(generate(&dir, "a/b", "ed25519", "").is_err());
        assert!(generate(&dir, "key", "ed25519", "abc").is_err());
        assert!(generate(&dir, "key", "dsa", "").is_err());
        assert!(!dir.join("key").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
