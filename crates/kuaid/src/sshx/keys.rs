//! 远程页的「密钥」：这台电脑 `~/.ssh` 里的私钥。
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

/// 在主机上执行的：标准输入来的那一行公钥加进 `authorized_keys`；已有的（类型和内容一样，注释掉的不算）
/// 不重复加，原来最后一行没换行的先补上。已有的那一行带着限制（`command=`、`restrict` 这类写在前面的）时
/// 以 [`LIMITED`] 退出：sshd 用头一个对得上的，再加一行也没用。
const INSTALL: &str = concat!(
    r#"sh -c 'umask 077; set -f; mkdir -p "$HOME/.ssh" || exit 1; "#,
    r#"f="$HOME/.ssh/authorized_keys"; IFS= read -r key; set -- $key; [ -n "$2" ] || exit 1; "#,
    r#"own=$(sed "s/^[[:space:]]*//; /^#/d" "$f" 2>/dev/null | grep -F -- "$1 $2" | head -n 1); "#,
    r#"case "$own" in "") ;; "$1 "*) exit 0 ;; *) exit 3 ;; esac; "#,
    r#"[ -s "$f" ] && [ -n "$(tail -c1 "$f")" ] && echo >> "$f"; printf "%s\n" "$key" >> "$f"'"#,
);

const LIMITED: i32 = 3;

/// 这台电脑放密钥的目录。ssh 认的是用户真正的主目录（测试用的 `FR_KUAID_HOME` 管不到它）。
pub fn dir() -> PathBuf {
    PathBuf::from(fr_core::dir::home()).join(".ssh")
}

/// 和 ssh 在一处的 ssh-keygen。
pub(super) fn keygen() -> PathBuf {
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
    run_keygen_with(args, &[])
}

/// 同 [`run_keygen`]，带着环境变量 `env`。
fn run_keygen_with(args: &[&OsStr], env: &[(String, String)]) -> Result<String> {
    let mut cmd = Command::new(keygen());
    cmd.args(args)
        .envs(env.iter().map(|(key, value)| (key, value)))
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
pub fn is_private(dir: &Path, name: &str) -> bool {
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

/// OpenSSH 新格式的私钥文件里不加密的那一段公钥（同 `.pub` 里的第二段，base64）。旧格式（PEM）的
/// 不带，是 None。
fn embedded_public(private: &Path) -> Option<String> {
    const MAGIC: &[u8] = b"openssh-key-v1\0";
    let text = std::fs::read_to_string(private).ok()?;
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim);
    if lines.next()? != "-----BEGIN OPENSSH PRIVATE KEY-----" {
        return None;
    }
    let body: String = lines
        .take_while(|line| !line.starts_with("-----"))
        .collect();
    let bytes = fr_core::b64::decode(&body)?;
    if !bytes.starts_with(MAGIC) {
        return None;
    }
    // 魔数后面：加密算法、KDF、KDF 参数三段（各是四字节长度加内容），四字节的密钥个数，再是第一把的公钥
    let mut at = MAGIC.len();
    for _ in 0..3 {
        take_field(&bytes, &mut at)?;
    }
    let count = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
    at += 4;
    if count == 0 {
        return None;
    }
    Some(fr_core::b64::encode(take_field(&bytes, &mut at)?))
}

/// 读一段四字节长度加内容，`at` 挪到它后面。
fn take_field<'a>(bytes: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    let len = u32::from_be_bytes(bytes.get(*at..*at + 4)?.try_into().ok()?) as usize;
    let value = bytes.get(*at + 4..(*at + 4).checked_add(len)?)?;
    *at += 4 + len;
    Some(value)
}

/// 公钥的 base64 写成 `.pub` 里那样的一行（`类型 base64`，类型是它开头那一段）。
fn public_line(blob: &str) -> Option<String> {
    let bytes = fr_core::b64::decode(blob)?;
    let kind = take_field(&bytes, &mut 0)?;
    let kind = std::str::from_utf8(kind).ok()?;
    (kind.starts_with("ssh-") || kind.starts_with("ecdsa-") || kind.starts_with("sk-"))
        .then(|| format!("{kind} {blob}"))
}

/// 公钥那一行（`类型 base64 备注`）里的 base64。
fn key_blob(line: &str) -> Option<&str> {
    line.split_whitespace().nth(1)
}

/// 密钥的公钥，和私钥对过的：能从私钥里取的（没设口令）用取出来的；取不出的用 `.pub`，私钥文件里
/// 带着公钥（新格式）就先对一遍，对不上是 Err。设了口令的旧格式（PEM）对不了，照旧用 `.pub`。
/// 没有 `.pub` 又取不出来是 Ok(None)。
pub fn checked_public(private: &Path) -> Result<Option<String>> {
    if let Some(public) = derive_public(private) {
        return Ok(Some(public));
    }
    let Some(side) = read_public(&public_path(private)) else {
        // 没有 .pub：新格式的私钥里带着公钥（ssh-keygen 嫌私钥文件权限太宽时取不出来）
        return Ok(embedded_public(private).and_then(|blob| public_line(&blob)));
    };
    match embedded_public(private) {
        Some(blob) if key_blob(&side) == Some(blob.as_str()) => Ok(Some(side)),
        Some(_) => bail!(tr("公钥文件与私钥不匹配")),
        None => Ok(Some(side)),
    }
}

fn describe(dir: &Path, name: String) -> SshKey {
    let path = dir.join(&name);
    let side = public_path(&path);
    let checked = checked_public(&path);
    // 和私钥对得上的 .pub 看它；没有或对不上的让 ssh-keygen 从私钥里取（新格式的不用口令）
    let source = match side.is_file() && checked.is_ok() {
        true => &side,
        false => &path,
    };
    let (kind, fingerprint) = print_of(source).unwrap_or_default();
    SshKey {
        default: DEFAULT.contains(&name.as_str()),
        public: checked.ok().flatten().unwrap_or_default(),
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
    // 口令不放进参数（同一台电脑上别的用户看得到进程的命令行）：让 ssh-keygen 来问，经 askpass
    // 答（见 [`answers::register_keygen`]）。密码转发没开成时设不了口令
    let askpass = fr_core::git::extra_env();
    if !passphrase.is_empty() && askpass.is_empty() {
        bail!(tr("无法设置口令：密码转发不可用"));
    }
    let path = fresh(dir, name)?;
    let mut args: Vec<&OsStr> = vec![OsStr::new("-q")];
    args.extend(kind.iter().map(OsStr::new));
    if passphrase.is_empty() {
        args.extend(["-N", ""].map(OsStr::new));
    }
    args.extend([OsStr::new("-f"), path.as_os_str()]);
    let made = match passphrase.is_empty() {
        true => run_keygen(&args),
        false => {
            let tag = answers::register_keygen(passphrase);
            let mut env = fr_core::askpass::ssh_env(&askpass);
            env.push((fr_core::askpass::TAG_ENV.to_string(), tag.clone()));
            let made = run_keygen_with(&args, &env);
            answers::forget(&tag);
            made
        }
    };
    made?;
    // 没问到口令（askpass 没起作用）时 ssh-keygen 照样生成、不加密：不留
    if !passphrase.is_empty() && derive_public(&path).is_some() {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(public_path(&path));
        bail!(tr("无法设置口令：密钥未生成"));
    }
    Ok(())
}

/// 没人用的名字：`name` 有了就在后面加序号（`id_ed25519-2`）。
fn free_name(dir: &Path, name: &str) -> String {
    let taken = |name: &str| dir.join(name).exists() || public_path(&dir.join(name)).exists();
    let numbered = (2..).map(|n| format!("{name}-{n}"));
    let mut names = std::iter::once(name.to_string()).chain(numbered);
    names.find(|name| !taken(name)).unwrap_or_default()
}

/// 把一把私钥存进 `dir`，重名的在名字后面加序号。`public` 是它的公钥那一行，没给就从私钥里取。
/// 返回实际存下的名字。
pub fn import(dir: &Path, name: &str, private: &[u8], public: &str) -> Result<String> {
    let text = std::str::from_utf8(private)
        .ok()
        .filter(|text| private.len() as u64 <= MAX && looks_private(text))
        .with_context(|| tr("所选文件不是私钥"))?;
    let saved = free_name(dir, name);
    let path = fresh(dir, &saved)?;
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
    Ok(saved)
}

/// 新建一个文件写进去；私钥建的时候就只有自己能读（Windows 上写之前先改权限）。
pub(super) fn write_new(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    let failed = || tf!("无法写入 {path}", path = path.display());
    let mut file = options.open(path).with_context(failed)?;
    #[cfg(windows)]
    if private {
        crate::pipe::own_only(path).with_context(failed)?;
    }
    file.write_all(bytes).with_context(failed)
}

/// 把公钥那一行 `public` 装到主机 `host` 上（Kuai 保存的密钥，公钥在列表里）。
pub fn install_public(dial: &Dial, public: &str, host: &str) -> Result<()> {
    if public.trim().is_empty() {
        bail!(tr("未找到公钥文件"));
    }
    let (cmd, tags) = super::command(dial, (host, INSTALL), false)?;
    let result = push(cmd, &dial.run, public);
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
        match tree.wait().context(tr("无法启动 ssh"))?.code() {
            Some(0) => return Ok(()),
            Some(LIMITED) => bail!(tr("主机上此公钥已设有使用限制，未作更改")),
            _ => {}
        }
        let text = std::fs::read(&log).unwrap_or_default();
        match ssh::failure(&String::from_utf8_lossy(&text)) {
            Some(reason) => bail!("{reason}"),
            // 安装命令要 POSIX 的 sh：Windows 主机（OpenSSH 默认的 shell 是命令提示符）运行不了
            None => bail!(tr(
                "公钥安装失败。Windows 主机请将公钥添加到 authorized_keys（管理员账户：administrators_authorized_keys）。"
            )),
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

    /// 装公钥的脚本真交给 sh 跑：退出码和装完以后文件的内容。
    #[cfg(unix)]
    #[test]
    fn 装公钥_注释掉的不算已有_带限制的说出来() {
        let home = scratch("install");
        let file = home.join(".ssh/authorized_keys");
        let key = "ssh-ed25519 AAAAC3+a/b= me@pc";
        let run = |had: Option<&str>| {
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(&home).unwrap();
            if let Some(had) = had {
                std::fs::create_dir_all(home.join(".ssh")).unwrap();
                std::fs::write(&file, had).unwrap();
            }
            let mut sh = Command::new("sh");
            sh.args(["-c", INSTALL]).env("HOME", &home);
            let mut child = sh.stdin(Stdio::piped()).spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(format!("{key}\n").as_bytes()).unwrap();
            drop(stdin);
            let code = child.wait().unwrap().code().unwrap();
            (code, std::fs::read_to_string(&file).unwrap_or_default())
        };
        let added = |before: &str| (0, format!("{before}{key}\n"));
        assert_eq!(run(None), added(""));
        // 最后一行没换行的先补上
        assert_eq!(run(Some("ssh-rsa BBBB x")), added("ssh-rsa BBBB x\n"));
        // 有了的不重复加（后面的说明不一样也是它）
        for had in [
            "ssh-ed25519 AAAAC3+a/b= old\n",
            "  ssh-ed25519 AAAAC3+a/b=\n",
        ] {
            assert_eq!(run(Some(had)), (0, had.to_string()));
        }
        // 注释掉的不算
        let off = "# ssh-ed25519 AAAAC3+a/b= me@pc\n";
        assert_eq!(run(Some(off)), added(off));
        // 带着限制的：加了也没用，不动
        let limited = "restrict,command=\"date\" ssh-ed25519 AAAAC3+a/b= me@pc\n";
        assert_eq!(run(Some(limited)), (LIMITED, limited.to_string()));
        let _ = std::fs::remove_dir_all(&home);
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
        let saved = import(&dir, "work", PRIVATE.as_bytes(), "ssh-ed25519 AAAA me@pc\n").unwrap();
        assert_eq!(saved, "work");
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
        // 重名的加序号，返回实际存下的名字；不是私钥的、名字不对的不收
        assert_eq!(
            import(&dir, "work", PRIVATE.as_bytes(), "").unwrap(),
            "work-2"
        );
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

    /// 新格式的私钥文件：带着公钥 `public`（私钥那一段随便填，取不出来）。
    fn private_with(public: &[u8]) -> String {
        let field = |bytes: &[u8]| [&(bytes.len() as u32).to_be_bytes()[..], bytes].concat();
        let blob = [
            &b"openssh-key-v1\0"[..],
            &field(b"aes256-ctr"),
            &field(b"bcrypt"),
            &field(b"salt"),
            &1u32.to_be_bytes(),
            &field(public),
            &field(b"encrypted"),
        ]
        .concat();
        let body = fr_core::b64::encode(&blob);
        format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{body}\n-----END OPENSSH PRIVATE KEY-----\n")
    }

    #[test]
    fn 公钥文件和私钥对过才用() {
        let dir = scratch("checked").join(".ssh");
        let blob = b"\x00\x00\x00\x0bssh-ed25519 key-a";
        let line = format!("ssh-ed25519 {} me@pc", fr_core::b64::encode(blob));
        assert_eq!(key_blob(&line), Some(fr_core::b64::encode(blob).as_str()));
        // 对得上：用 .pub
        import(&dir, "good", private_with(blob).as_bytes(), &line).unwrap();
        assert_eq!(
            checked_public(&dir.join("good")).unwrap(),
            Some(line.clone())
        );
        // .pub 放错了（别的密钥的）：不用，安装报错
        let other = format!("ssh-ed25519 {} other", fr_core::b64::encode(b"another key"));
        import(&dir, "bad", private_with(blob).as_bytes(), &other).unwrap();
        assert!(checked_public(&dir.join("bad")).is_err());
        assert_eq!(
            list(&dir)
                .iter()
                .find(|key| key.name == "bad")
                .unwrap()
                .public,
            ""
        );
        // 没有 .pub：用私钥里带着的那段；旧格式（不带公钥）的没有
        std::fs::write(dir.join("bare"), private_with(blob)).unwrap();
        let embedded = format!("ssh-ed25519 {}", fr_core::b64::encode(blob));
        assert_eq!(checked_public(&dir.join("bare")).unwrap(), Some(embedded));
        std::fs::write(dir.join("pem"), PRIVATE).unwrap();
        assert_eq!(checked_public(&dir.join("pem")).unwrap(), None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn 写下的私钥_ssh_认() {
        let dir = scratch("own");
        generate(&dir, "made", "ed25519", "").unwrap();
        let private = std::fs::read(dir.join("made")).unwrap();
        // 文件夹的权限再宽，写下的私钥也只给本人（Windows 的 ssh 不然不用）
        write_new(&dir.join("copy"), &private, true).unwrap();
        assert!(derive_public(&dir.join("copy")).is_some());
        let _ = std::fs::remove_dir_all(&dir);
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
