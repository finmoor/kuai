//! 添加手机（见 [`fr_core::pair`]）：登记临时密钥（`pair.start`）、`kuai --pair`（[`run`]）、列出和移除手机
//! 的公钥。
//!
//! 一次配对的进度存在 `~/.kuai/pair/<编号>.json`：电脑经常驻进程问、答，手机连上来时 sshd 拉起的是另一个
//! 进程（`kuai --pair`），两边经这个文件交接。
//!
//! 公钥写在 sshd 读的 `authorized_keys`：用户主目录的 `.ssh/authorized_keys`（测试实例也是真的这一个，
//! sshd 只认它）；Windows 上管理员组的账户是 `C:\ProgramData\ssh\administrators_authorized_keys`，要
//! 提权才能写。

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::pair::{
    self, ANSWER, Answer, Hello, PAIR_MARK, PHONE_MARK, Phase, Phone, Probe, Reply, Start, State,
    TTL, Ticket,
};
use fr_core::tf;
use serde::{Deserialize, Serialize};

/// 存配对进度的目录。
fn dir() -> PathBuf {
    crate::dirs::kuai_root().join("pair")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 一次配对。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    batch: String,
    /// 临时公钥（不叫 `key`：和 [`Phase::Asked`] 里手机的公钥同名，摊平后重复）
    temp_key: String,
    /// 跳板机：手机只许转发到这些地址
    #[serde(default)]
    forward: Vec<String>,
    /// 手机的公钥在这台上只许转发
    #[serde(default)]
    jump_only: bool,
    expires: u64,
    #[serde(flatten)]
    phase: Phase,
}

impl Record {
    fn state(&self) -> State {
        State {
            id: self.id.clone(),
            batch: self.batch.clone(),
            phase: self.phase.clone(),
            expires: self.expires,
        }
    }
}

fn record_path(id: &str) -> Result<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("{}", tr("配对编号无效"));
    }
    Ok(dir().join(format!("{id}.json")))
}

fn load(id: &str) -> Result<Record> {
    let path = record_path(id)?;
    let text =
        std::fs::read_to_string(&path).map_err(|_| anyhow::anyhow!("{}", tr("二维码已失效")))?;
    Ok(serde_json::from_str(&text)?)
}

fn save(record: &Record) -> Result<()> {
    let path = record_path(&record.id)?;
    std::fs::create_dir_all(dir())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(record)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// 新的编号（不是秘密：秘密是临时私钥）。
fn new_id() -> String {
    fr_core::askpass::random_token()[..12].to_string()
}

// ---------- authorized_keys ----------

/// sshd 读的 `authorized_keys`。
fn authorized_keys() -> Result<PathBuf> {
    #[cfg(windows)]
    if admin_account() {
        return Ok(PathBuf::from(
            r"C:\ProgramData\ssh\administrators_authorized_keys",
        ));
    }
    Ok(PathBuf::from(fr_core::dir::home())
        .join(".ssh")
        .join("authorized_keys"))
}

/// Windows：账户在管理员组里（sshd 默认给这组用 `administrators_authorized_keys`）。
#[cfg(windows)]
fn admin_account() -> bool {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("whoami")
        .args(["/groups", "/fo", "csv"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("S-1-5-32-544"))
}

/// 一行的公钥（类型和内容），前面的选项、后面的注释不要。
pub(crate) fn key_of(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let at = words.iter().position(|word| {
        word.starts_with("ssh-") || word.starts_with("ecdsa-") || word.starts_with("sk-")
    })?;
    let blob = words.get(at + 1)?;
    Some(format!("{} {blob}", words[at]))
}

/// 一行的注释（公钥后面的）。
pub(crate) fn comment_of(line: &str) -> String {
    let words: Vec<&str> = line.split_whitespace().collect();
    let Some(at) = words.iter().position(|word| {
        word.starts_with("ssh-") || word.starts_with("ecdsa-") || word.starts_with("sk-")
    }) else {
        return String::new();
    };
    words.get(at + 2..).unwrap_or_default().join(" ")
}

fn read_lines(path: &Path) -> Result<Vec<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_string).collect()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err).with_context(|| tf!("无法读取 {path}", path = path.display())),
    }
}

/// 整份写回。Linux 上先写临时文件再改名（sshd 不会读到写了一半的）；Windows 上照写原文件，留着它的
/// 权限（`administrators_authorized_keys` 只许 SYSTEM 和管理员，不然 sshd 不认）。
fn write_lines(path: &Path, lines: &[String]) -> Result<()> {
    let failed = || {
        #[cfg(windows)]
        if path.starts_with(r"C:\ProgramData") {
            return tr("无法写入 administrators_authorized_keys。请在 Windows 主机上以管理员身份运行常驻进程。").to_string();
        }
        tf!("无法写入 {path}", path = path.display())
    };
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent).with_context(failed)?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let tmp = path.with_extension("kuai-tmp");
        std::fs::write(&tmp, text).with_context(failed)?;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        std::fs::rename(&tmp, path).with_context(failed)
    }
    #[cfg(windows)]
    {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(failed)?;
        }
        std::fs::write(path, text).with_context(failed)
    }
}

/// 加一行（同一把公钥、同样用途的已经有了就换掉）。
fn add_line(line: &str, same: impl Fn(&str) -> bool) -> Result<()> {
    let path = authorized_keys()?;
    let mut lines = read_lines(&path)?;
    lines.retain(|old| !same(old));
    lines.push(line.to_string());
    write_lines(&path, &lines)
}

/// 删掉符合条件的行，返回删了几行。
fn remove_lines(remove: impl Fn(&str) -> bool) -> Result<usize> {
    let path = authorized_keys()?;
    let lines = read_lines(&path)?;
    let kept: Vec<String> = lines.iter().filter(|line| !remove(line)).cloned().collect();
    let removed = lines.len() - kept.len();
    if removed > 0 {
        write_lines(&path, &kept)?;
    }
    Ok(removed)
}

fn is_pair_line(line: &str, id: &str) -> bool {
    comment_of(line) == format!("{PAIR_MARK}{id}")
}

/// 跳板机上的限制：只许转发到这些地址，不能开 shell、不能开反向端口（见计划.md「密钥都限定用途」）。
/// `listen`：sshd 认得 `permitlisten`（OpenSSH 7.8 起；旧的见了不认得的选项整行不认）。
pub(crate) fn forward_options(forward: &[String], listen: bool) -> String {
    let mut options = vec!["restrict".to_string(), "port-forwarding".to_string()];
    options.extend(
        forward
            .iter()
            .map(|address| format!("permitopen=\"{}\"", address.replace('"', ""))),
    );
    if listen {
        options.push("permitlisten=\"127.0.0.1:1\"".to_string());
    }
    options.join(",")
}

/// `kuai --pair <编号>` 的命令（sshd 用临时密钥登录后只能运行它），写进 `command="…"` 之前的样子。
/// 测试实例带上它的主目录（配对的进度在那里）。
fn pair_command(id: &str) -> Result<String> {
    let entry = crate::entry::path();
    let exe = match entry.exists() {
        true => entry,
        false => std::env::current_exe()?,
    };
    let home = crate::dirs::isolated().then(crate::dirs::home_dir);
    #[cfg(unix)]
    {
        use fr_core::git::sh_quote;
        // 经用户的登录 shell 运行：env 在 fish 这类 shell 里也认
        let env = home.map_or(String::new(), |home| {
            format!(
                "env FR_KUAID_HOME={} ",
                sh_quote(&home.display().to_string())
            )
        });
        Ok(format!(
            "{env}{} --pair {id}",
            sh_quote(&exe.display().to_string())
        ))
    }
    #[cfg(windows)]
    {
        // 交给 cmd：外面一对双引号（PowerShell 当默认 shell 时也原样交给 cmd），cd、set 认带空格的路径
        let dir = exe
            .parent()
            .map(Path::display)
            .map(|dir| dir.to_string())
            .unwrap_or_default();
        let name = exe
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let env = home.map_or(String::new(), |home| {
            format!("set FR_KUAID_HOME={}& ", home.display())
        });
        let text = format!("cmd /c \"{env}cd /d {dir}& .\\{name} --pair {id}\"");
        if text.matches('"').count() != 2 {
            bail!("{}", tr("Kuai 的安装路径带双引号，无法添加手机"));
        }
        Ok(text)
    }
}

/// 主机公钥：手机优先用的排前面（ed25519、ECDSA；手机不用 RSA）。
fn host_keys() -> Vec<String> {
    let dir = match cfg!(windows) {
        true => PathBuf::from(r"C:\ProgramData\ssh"),
        false => PathBuf::from("/etc/ssh"),
    };
    ["ssh_host_ed25519_key.pub", "ssh_host_ecdsa_key.pub"]
        .iter()
        .filter_map(|name| std::fs::read_to_string(dir.join(name)).ok())
        .filter_map(|text| key_of(text.trim()))
        .collect()
}

/// 当前账户的名字（手机用它登录）。
fn user_name() -> String {
    #[cfg(unix)]
    {
        // SAFETY: getpwuid 返回的指针在下一次调用前有效，这里马上拷出来
        unsafe {
            let pw = libc::getpwuid(libc::geteuid());
            if !pw.is_null() && !(*pw).pw_name.is_null() {
                return std::ffi::CStr::from_ptr((*pw).pw_name)
                    .to_string_lossy()
                    .into_owned();
            }
        }
        std::env::var("USER").unwrap_or_default()
    }
    #[cfg(windows)]
    {
        std::env::var("USERNAME").unwrap_or_default()
    }
}

/// 过期了的配对：删掉临时密钥那一行和进度文件。
fn sweep() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    let now = now();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(record) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Record>(&text).ok())
        else {
            continue;
        };
        // 完了的留一会儿，电脑上看得到结果
        if record.expires + TTL < now {
            let _ = remove_lines(|line| is_pair_line(line, &record.id));
            let _ = std::fs::remove_file(&path);
        } else if record.expires < now && record.phase == Phase::Waiting {
            let _ = remove_lines(|line| is_pair_line(line, &record.id));
            let _ = save(&Record {
                phase: Phase::Expired,
                ..record
            });
        }
    }
}

// ---------- 电脑经常驻进程调的 ----------

/// `pair.*`、`phone.*` 请求。
pub fn request(method: &str, params: serde_json::Value) -> Result<serde_json::Value> {
    use fr_core::protocol::method as m;
    let id = || -> Result<String> {
        Ok(params
            .get("id")
            .and_then(serde_json::Value::as_str)
            .with_context(|| tf!("参数无效：{name}", name = "id"))?
            .to_string())
    };
    Ok(match method {
        m::PAIR_CHECK => serde_json::to_value(check())?,
        m::PAIR_START => serde_json::to_value(start(&serde_json::from_value(params)?)?)?,
        m::PAIR_LIST => serde_json::to_value(list())?,
        m::PAIR_ANSWER => {
            answer(&serde_json::from_value::<Answer>(params)?)?;
            serde_json::json!({})
        }
        m::PAIR_CANCEL => {
            cancel(&id()?)?;
            serde_json::json!({})
        }
        m::PAIR_PROBE => {
            probe(&serde_json::from_value::<Probe>(params)?)?;
            serde_json::json!({})
        }
        m::PHONE_LIST => serde_json::to_value(phones()?)?,
        m::PHONE_REMOVE => {
            let remove = serde_json::from_value::<pair::Remove>(params)?;
            serde_json::json!({ "removed": remove_phone(&remove.key)? })
        }
        _ => bail!("unknown method {method}"),
    })
}

/// `pair.check`：能不能写 `authorized_keys`。不写东西：已有的文件试着以追加方式打开。
pub fn check() -> fr_core::pair::Check {
    let problem = authorized_keys().err().map(|err| format!("{err:#}")).or_else(|| {
        let path = authorized_keys().ok()?;
        let opened = std::fs::OpenOptions::new().append(true).open(&path);
        match opened {
            Ok(_) => None,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !cfg!(windows) => None,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Windows：没装 OpenSSH 服务端就没有 C:\ProgramData\ssh
                let dir = path.parent()?;
                match dir.exists() || !path.starts_with(r"C:\ProgramData") {
                    true => None,
                    false => Some(tr("此主机未运行 SSH 服务").to_string()),
                }
            }
            Err(_) if path.starts_with(r"C:\ProgramData") => Some(
                tr("无法写入 administrators_authorized_keys。请在 Windows 主机上以管理员身份运行常驻进程。")
                    .to_string(),
            ),
            Err(err) => Some(tf!("无法写入 {path}：{err}", path = path.display(), err = err)),
        }
    });
    fr_core::pair::Check {
        problem,
        user: user_name(),
    }
}

/// `pair.start`：登记临时密钥。
pub fn start(start: &Start) -> Result<Ticket> {
    sweep();
    if !pair::phone_key_ok(&start.key) {
        bail!("{}", tr("临时公钥格式无效"));
    }
    let id = new_id();
    let key = key_of(&start.key).unwrap_or_default();
    let command = pair_command(&id)?.replace('"', "\\\"");
    let options = match start.forward.is_empty() {
        true => format!("restrict,command=\"{command}\""),
        false => format!(
            "{},command=\"{command}\"",
            forward_options(&start.forward, true)
        ),
    };
    add_line(&format!("{options} {key} {PAIR_MARK}{id}"), |_| false)?;
    let record = Record {
        id: id.clone(),
        batch: start.batch.clone(),
        temp_key: key,
        forward: start.forward.clone(),
        jump_only: start.jump_only && !start.forward.is_empty(),
        expires: now() + TTL,
        phase: Phase::Waiting,
    };
    if let Err(err) = save(&record) {
        let _ = remove_lines(|line| is_pair_line(line, &id));
        return Err(err);
    }
    crate::daemon::log(&format!("添加手机：登记了临时密钥 {id}"));
    Ok(Ticket {
        id,
        user: user_name(),
        host_keys: host_keys(),
    })
}

/// `pair.list`：这台上的配对（过期很久的已经清掉）。
pub fn list() -> Vec<State> {
    sweep();
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return Vec::new();
    };
    let mut states: Vec<State> = entries
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter_map(|text| serde_json::from_str::<Record>(&text).ok())
        .map(|record| record.state())
        .collect();
    states.sort_by(|a, b| a.id.cmp(&b.id));
    states
}

/// `pair.answer`：电脑上允许、拒绝。
pub fn answer(answer: &Answer) -> Result<()> {
    let mut record = load(&answer.id)?;
    if !matches!(record.phase, Phase::Asked { .. }) {
        bail!("{}", tr("手机尚未提交公钥，或已处理"));
    }
    record.phase = match answer.allow {
        true => Phase::Allowed,
        false => Phase::Denied,
    };
    save(&record)
}

/// `pair.cancel`：作废（电脑上关掉对话框、点了作废）。还没用的临时密钥删掉。
pub fn cancel(id: &str) -> Result<()> {
    let _ = remove_lines(|line| is_pair_line(line, id));
    if let Ok(mut record) = load(id)
        && matches!(record.phase, Phase::Waiting | Phase::Asked { .. })
    {
        record.phase = Phase::Expired;
        save(&record)?;
    }
    Ok(())
}

/// `pair.probe`：跳板机试连主机的 SSH 端口（看得到 `SSH-` 开头的问候才算通）。
pub fn probe(probe: &Probe) -> Result<()> {
    use std::net::ToSocketAddrs as _;
    let address = probe
        .address
        .to_socket_addrs()
        .with_context(|| tf!("无法解析 {address}", address = probe.address))?
        .next()
        .with_context(|| tf!("无法解析 {address}", address = probe.address))?;
    let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .with_context(|| tf!("无法连接 {address}", address = probe.address))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut banner = [0u8; 8];
    let mut got = 0;
    while got < 4 {
        match std::io::Read::read(&mut stream, &mut banner[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    if !banner.starts_with(b"SSH-") {
        bail!(
            "{}",
            tf!("{address} 不是 SSH 服务", address = probe.address)
        );
    }
    Ok(())
}

/// `phone.list`：`authorized_keys` 里手机的公钥。
pub fn phones() -> Result<Vec<Phone>> {
    let lines = read_lines(&authorized_keys()?)?;
    Ok(lines
        .iter()
        .filter_map(|line| {
            let comment = comment_of(line);
            let name = comment.strip_prefix(PHONE_MARK)?;
            Some(Phone {
                name: name.to_string(),
                key: key_of(line)?,
                jump: line.contains("permitopen="),
            })
        })
        .collect())
}

/// `phone.remove`：删掉这把公钥（带手机注释的行）。
pub fn remove_phone(key: &str) -> Result<usize> {
    let key = key_of(key).unwrap_or_default();
    let removed = remove_lines(|line| {
        comment_of(line).starts_with(PHONE_MARK) && key_of(line).as_deref() == Some(key.as_str())
    })?;
    crate::daemon::log(&format!("添加手机：移除了 {removed} 行手机公钥"));
    Ok(removed)
}

// ---------- 手机连上来（sshd 拉起） ----------

/// 手机的公钥写进 `authorized_keys`：同一把公钥原来的那行换掉；只当跳板机（`jump`）的只许转发到
/// 这些地址，这台上原来已经能直接用的不降成只许转发。
fn add_phone(key: &str, name: &str, jump: Option<&[String]>) -> Result<()> {
    let mine = |line: &str| {
        comment_of(line).starts_with(PHONE_MARK) && key_of(line).as_deref() == Some(key)
    };
    let line = match jump {
        None => format!("{key} {PHONE_MARK}{name}"),
        Some(forward) => {
            let path = authorized_keys()?;
            let full = read_lines(&path)?
                .iter()
                .any(|line| mine(line) && !line.contains("permitopen="));
            if full {
                return Ok(());
            }
            let deny = if cfg!(windows) {
                "exit 1"
            } else {
                "/bin/false"
            };
            format!(
                "{},command=\"{deny}\" {key} {PHONE_MARK}{name}",
                forward_options(forward, true)
            )
        }
    };
    add_line(&line, mine)
}

fn reply(reply: &Reply) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", serde_json::to_string(reply).unwrap_or_default());
    let _ = out.flush();
}

/// `kuai --pair <编号>`：sshd 用临时密钥登录后只能运行这个。收下手机的公钥，等电脑上允许后登记。
pub fn run(id: &str) -> Result<()> {
    match pair_once(id) {
        Ok(()) => Ok(()),
        Err(err) => {
            reply(&Reply::Error {
                reason: format!("{err:#}"),
            });
            Ok(())
        }
    }
}

fn pair_once(id: &str) -> Result<()> {
    let mut record = load(id)?;
    if record.phase != Phase::Waiting {
        bail!("{}", tr("二维码已使用"));
    }
    if record.expires < now() {
        bail!("{}", tr("二维码已失效"));
    }
    // 临时密钥只能用一次
    remove_lines(|line| is_pair_line(line, id))?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let hello: Hello = serde_json::from_str(line.trim()).context(tr("手机发来的内容格式错误"))?;
    if !pair::phone_key_ok(&hello.key) {
        bail!("{}", tr("手机公钥格式无效"));
    }
    let key = key_of(&hello.key).unwrap_or_default();
    let name = pair::clean_name(&hello.name);
    let code = pair::confirm_code(&record.batch, &key);
    record.phase = Phase::Asked {
        name: name.clone(),
        key: key.clone(),
        code: code.clone(),
    };
    save(&record)?;
    reply(&Reply::Code { code });
    // 等电脑上允许
    let until = now() + ANSWER;
    loop {
        std::thread::sleep(Duration::from_millis(400));
        let current = load(id)?;
        match current.phase {
            Phase::Allowed => break,
            Phase::Denied => bail!("{}", tr("已在电脑上拒绝")),
            Phase::Expired => bail!("{}", tr("已在电脑上作废")),
            _ if now() > until => {
                save(&Record {
                    phase: Phase::Expired,
                    ..current
                })?;
                bail!("{}", tr("电脑上 2 分钟内未允许"));
            }
            _ => {}
        }
    }
    let added = add_phone(&key, &name, record.jump_only.then_some(&record.forward[..]));
    match added {
        Ok(()) => {
            save(&Record {
                phase: Phase::Done,
                ..record
            })?;
            reply(&Reply::Done);
            Ok(())
        }
        Err(err) => {
            let reason = format!("{err:#}");
            save(&Record {
                phase: Phase::Failed {
                    reason: reason.clone(),
                },
                ..record
            })?;
            bail!("{reason}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 手机交上公钥以后进度文件读得回来() {
        let record = Record {
            id: "a1".into(),
            batch: "b1".into(),
            temp_key: "ssh-ed25519 AAAAtemp".into(),
            forward: vec!["10.0.0.2:22".into()],
            jump_only: true,
            expires: 1,
            phase: Phase::Asked {
                name: "Pixel".into(),
                key: "ecdsa-sha2-nistp256 AAAAphone".into(),
                code: "0042".into(),
            },
        };
        let text = serde_json::to_string(&record).unwrap();
        let back: Record = serde_json::from_str(&text).unwrap();
        assert_eq!(back.phase, record.phase);
        assert_eq!(back.temp_key, record.temp_key);
    }

    #[test]
    fn 读一行里的公钥和注释() {
        let line = "restrict,command=\"/x --pair a1\" ssh-ed25519 AAAAC3Nz kuai-pair:a1";
        assert_eq!(key_of(line).as_deref(), Some("ssh-ed25519 AAAAC3Nz"));
        assert_eq!(comment_of(line), "kuai-pair:a1");
        assert!(is_pair_line(line, "a1"));
        assert!(!is_pair_line(line, "a2"));
        let phone = "ecdsa-sha2-nistp256 AAAAE2 kuai-phone:Pixel 9";
        assert_eq!(comment_of(phone), "kuai-phone:Pixel 9");
    }

    #[test]
    fn 跳板机上的限制() {
        let options = forward_options(&["10.0.0.2:22".into(), "10.0.0.3:22".into()], true);
        assert_eq!(
            options,
            "restrict,port-forwarding,permitopen=\"10.0.0.2:22\",permitopen=\"10.0.0.3:22\",permitlisten=\"127.0.0.1:1\""
        );
        assert_eq!(
            forward_options(&["10.0.0.2:22".into()], false),
            "restrict,port-forwarding,permitopen=\"10.0.0.2:22\""
        );
    }

    #[test]
    fn 编号只有字母数字() {
        let id = new_id();
        assert_eq!(id.len(), 12);
        assert!(record_path(&id).is_ok());
        assert!(record_path("../x").is_err());
        assert_ne!(new_id(), new_id());
    }
}
