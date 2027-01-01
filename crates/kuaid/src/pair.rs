//! 添加手机（见 [`fr_core::pair`]）：登记临时密钥（`pair.start`）、`kuai --pair`（[`run`]）、列出和移除手机
//! 的公钥。
//!
//! 一次配对的进度存在 `~/.kuai/pair/<编号>.json`：电脑经常驻进程问、答，手机连上来时 sshd 拉起的是另一个
//! 进程（`kuai --pair`），两边经这个文件交接。
//!
//! 公钥写在 sshd 读的 `authorized_keys`：用户主目录的 `.ssh/authorized_keys`（测试实例也是真的这一个，
//! sshd 只认它）；Windows 上管理员组的账户是 `C:\ProgramData\ssh\administrators_authorized_keys`，要
//! 提权才能写。常驻进程没提权（一律普通权限，见 `logon::task`）时交给提权的进程代办（[`KeysEdit`]）：
//! 经提权的转接程序来的（管理员经 ssh 登录）交给它，本机的 Kuai 弹 UAC（[`Origin`]）。手机用临时密钥
//! 登录后运行的 `kuai --pair` 在管理员的 ssh 会话里，本来就提权。

use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::pair::{
    self, ANSWER, Answer, HOST_MARK, Hello, PAIR_MARK, PHONE_MARK, Phase, Phone, Probe, Reply,
    Start, State, TTL, Ticket,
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
    /// 是加入码的，不是添加手机的（见 [`crate::join`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    join: Option<crate::join::Secret>,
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
    // 加入码的里面有核对短码用的那段：只有自己能读
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    crate::sshx::keys::write_new(&tmp, &serde_json::to_vec_pretty(record)?, true)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// 新的编号（不是秘密：秘密是临时私钥）。
fn new_id() -> String {
    fr_core::askpass::random_token()[..12].to_string()
}

// ---------- authorized_keys ----------

/// 发请求的那一头：Windows 上管理员账户的常驻进程没提权时，看谁能替它写公钥（见 [`helper`]）。
#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Origin {
    /// 经提权的进程来的（管理员经 ssh 登录的转接程序，或以管理员身份运行的 Kuai）：交给提权的转接程序
    pub elevated: bool,
    /// 从这台电脑的桌面来的（本机的 Kuai）：弹 UAC
    pub interactive: bool,
}

/// 写 sshd 读的公钥文件要提权的进程代办：Windows 上管理员组的账户，常驻进程没提权。
fn needs_help() -> bool {
    #[cfg(windows)]
    return set_keys().is_none() && admin_account() && !crate::win::elevated();
    #[cfg(not(windows))]
    false
}

/// 各台主机的公钥（[`edit_hosts`]）常驻进程自己写不了，要人同意。
pub fn hosts_need_help() -> bool {
    !crate::dirs::isolated() && needs_help()
}

/// 谁来代办（[`needs_help`] 时）。
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Helper {
    /// 提权的转接程序
    Broker,
    /// 本机的 Kuai 以管理员身份运行 `kuai --keys-task`（弹 UAC）
    Uac,
}

#[cfg(windows)]
fn helper(origin: Origin) -> Option<Helper> {
    if origin.elevated && crate::logon::keys_broker() {
        Some(Helper::Broker)
    } else if origin.interactive {
        Some(Helper::Uac)
    } else {
        None
    }
}

/// 删主机的行只是收回登录的权限，不用人同意：交给 `run`（谁来的请求都行）。办成了的从 `edit` 里去掉，没办成的留着照原来的办。
/// 加的不能这样：没提权的程序会借它绕过 UAC。
#[cfg(any(windows, test))]
fn drop_first(
    edit: &mut KeysEdit,
    run: impl FnOnce(KeysEdit) -> Result<KeysDone>,
) -> Option<KeysDone> {
    if edit.drop_hosts.is_empty() {
        return None;
    }
    let drops = KeysEdit {
        drop_hosts: edit.drop_hosts.clone(),
        ..Default::default()
    };
    match run(drops) {
        Ok(done) => {
            edit.drop_hosts.clear();
            Some(done)
        }
        Err(err) => {
            crate::daemon::log(&format!("Could not remove host keys: {err:#}"));
            None
        }
    }
}

/// 写不了、又没人代办时的说法。
#[cfg(windows)]
fn needs_admin() -> String {
    tr("写入 administrators_authorized_keys 需要管理员权限").to_string()
}

/// 测试实例写到哪：设了 `FR_AUTHORIZED_KEYS` 的是那里。正式的不看它。
fn set_keys() -> Option<PathBuf> {
    let path = std::env::var_os("FR_AUTHORIZED_KEYS").filter(|_| crate::dirs::isolated());
    path.map(PathBuf::from)
}

/// sshd 读的 `authorized_keys`。
fn authorized_keys() -> Result<PathBuf> {
    if let Some(path) = set_keys() {
        return Ok(path);
    }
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

/// Windows：账户在管理员组里（sshd 默认给这组用 `administrators_authorized_keys`）。没提权的进程里
/// 这一组是「仅用于拒绝」，也列着。只问一次。
#[cfg(windows)]
fn admin_account() -> bool {
    static ADMIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ADMIN.get_or_init(|| {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("whoami")
            .args(["/groups", "/fo", "csv"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("S-1-5-32-544"))
    })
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
    match std::fs::read(path) {
        Ok(bytes) => Ok(decode(&bytes).lines().map(str::to_string).collect()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err).with_context(|| tf!("无法读取 {path}", path = path.display())),
    }
}

/// `authorized_keys` 不一定都是 UTF-8（注释里 GBK 的中文名）：认不出的字节记成这一段里的字，[`encode`]
/// 写回时照原样还原，别的行不会因为加、删一行就改了样。
const BYTES: u32 = 0x10_FF00;

pub fn decode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        let odd = chunk.invalid().iter();
        text.extend(odd.filter_map(|byte| char::from_u32(BYTES + u32::from(*byte))));
    }
    text
}

pub fn encode(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    for c in text.chars() {
        match (u32::from(c).checked_sub(BYTES)).and_then(|byte| u8::try_from(byte).ok()) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    bytes
}

/// 整份写回。Linux 上先写临时文件再改名（sshd 不会读到写了一半的）；Windows 上照写原文件，留着它的
/// 权限（`administrators_authorized_keys` 只许 SYSTEM 和管理员，不然 sshd 不认）。
fn write_lines(path: &Path, lines: &[String]) -> Result<()> {
    let failed = || tf!("无法写入 {path}", path = path.display());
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
        std::fs::write(&tmp, encode(&text)).with_context(failed)?;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        std::fs::rename(&tmp, path).with_context(failed)
    }
    #[cfg(windows)]
    {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(failed)?;
        }
        // 原来是 CRLF 的照旧（照 Windows 上的文档手动建的多半是）
        let crlf = std::fs::read(path).is_ok_and(|old| old.windows(2).any(|pair| pair == b"\r\n"));
        let text = match crlf {
            true => text.replace('\n', "\r\n"),
            false => text,
        };
        std::fs::write(path, encode(&text)).with_context(failed)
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

/// 临时密钥那一行：`kuai --pair <编号>` 之外什么也不能运行；`forward` 不空的（跳板机）只许转发到这些
/// 地址。
fn pair_line(id: &str, key: &str, forward: &[String]) -> Result<String> {
    record_path(id)?;
    if !pair::phone_key_ok(key) {
        bail!("{}", tr("临时公钥格式无效"));
    }
    let address_ok = |address: &String| {
        !address.is_empty()
            && address
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c))
    };
    if !forward.iter().all(address_ok) {
        bail!("{}", tr("地址格式无效"));
    }
    let key = key_of(key).unwrap_or_default();
    let command = pair_command(id)?.replace('"', "\\\"");
    let options = match forward.is_empty() {
        true => format!("restrict,command=\"{command}\""),
        false => format!("{},command=\"{command}\"", forward_options(forward, true)),
    };
    Ok(format!("{options} {key} {PAIR_MARK}{id}"))
}

/// 名单里的一台主机登录这台用的公钥。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostKey {
    /// 机器标识
    pub machine: String,
    pub key: String,
}

/// 主机登录用的公钥：各台自己生成的，都是 ed25519；只有类型和内容，别的不要。
pub fn host_key_ok(key: &str) -> bool {
    key.starts_with("ssh-ed25519 ")
        && pair::phone_key_ok(key)
        && key_of(key).as_deref() == Some(key)
}

/// 主机的公钥那一行。不加限制：它连过来要能装、升级 kuaid，转发端口。
pub fn host_line(machine: &str, key: &str) -> String {
    format!("{key} {HOST_MARK}{machine}")
}

/// 交给提权的进程办的改动（`administrators_authorized_keys`）。它只认这几种、行自己拼：加一行临时
/// 密钥、按编号删临时密钥、按公钥删手机的行、加删主机的行；别的行不碰。顺手删掉用过、作废、过期了的临时密钥。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeysEdit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_pair: Option<PairKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_pairs: Vec<String>,
    /// 手机的公钥（类型和内容）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_phones: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_hosts: Vec<HostKey>,
    /// 标识、公钥都对得上的才删
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_hosts: Vec<HostKey>,
}

/// 一行临时密钥（见 [`pair_line`]）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PairKey {
    pub id: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forward: Vec<String>,
}

/// [`KeysEdit`] 办完：改完以后 Kuai 的那些行（手机、主机、临时密钥），删了几行手机的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeysDone {
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub removed: usize,
}

/// 办 [`KeysEdit`]（自己写得了 `authorized_keys` 的进程：提权的转接程序、`kuai --keys-task`）。
pub fn apply(edit: &KeysEdit) -> Result<KeysDone> {
    apply_to(&authorized_keys()?, edit)
}

/// 主机的公钥（[`KeysEdit::add_hosts`]、[`KeysEdit::drop_hosts`]）写进去。有提权的转接程序连着时，删的直接交给它
/// （[`drop_first`]）。要提权、又没人代办的是 None；返回 Err 的要客户端
/// 照着运行。这是自己写的，不是人在界面上点的：测试实例写在自己的主目录里（要真的登录就设 `FR_AUTHORIZED_KEYS`）。
#[cfg_attr(test, allow(dead_code))]
#[cfg_attr(not(windows), allow(unused_mut))]
pub fn edit_hosts(
    edit: KeysEdit,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<std::result::Result<KeysDone, fr_core::protocol::Elevate>>> {
    if crate::dirs::isolated() {
        let own = || crate::dirs::home_dir().join(".ssh").join("authorized_keys");
        return Ok(Some(Ok(apply_to(&set_keys().unwrap_or_else(own), &edit)?)));
    }
    if !needs_help() {
        return Ok(Some(Ok(apply(&edit)?)));
    }
    #[cfg(windows)]
    let mut edit = edit;
    #[cfg(windows)]
    {
        let by = helper(origin);
        if by != Some(Helper::Broker) && crate::logon::keys_broker_here() {
            let run = |drops| crate::logon::keys_by_broker(drops, stopped);
            if let Some(done) = drop_first(&mut edit, run)
                && (by.is_none() || edit.add_hosts.is_empty())
            {
                return Ok(Some(Ok(done)));
            }
        }
        if by.is_none() {
            return Ok(None);
        }
    }
    delegate(edit, origin, stopped).map(Some)
}

/// [`apply`]，写的是 `path`。
pub fn apply_to(path: &Path, edit: &KeysEdit) -> Result<KeysDone> {
    let before = read_lines(path)?;
    let sound = |one: &HostKey| fr_core::replica::id_ok(&one.machine) && host_key_ok(&one.key);
    if !edit.add_hosts.iter().all(sound) {
        bail!("{}", tr("主机的机器标识或公钥无效"));
    }
    let added = (edit.add_pair.as_ref())
        .map(|add| pair_line(&add.id, &add.key, &add.forward))
        .transpose()?;
    let (lines, removed) = edited(&before, edit, added, stale_pair_line);
    if lines != before {
        write_lines(path, &lines)?;
    }
    forget_finished();
    Ok(KeysDone {
        lines: lines.into_iter().filter(|line| kuai_line(line)).collect(),
        removed,
    })
}

/// [`apply`] 改出来的样子和删了几行手机的：`added` 是要加的临时密钥那一行，`stale` 认用不着了的
/// 临时密钥。别的行原样留着。
fn edited(
    before: &[String],
    edit: &KeysEdit,
    added: Option<String>,
    stale: impl Fn(&str) -> bool,
) -> (Vec<String>, usize) {
    let drop_phones: Vec<String> = edit
        .drop_phones
        .iter()
        .filter_map(|key| key_of(key))
        .collect();
    let host = |one: &HostKey| host_line(&one.machine, &one.key);
    let drop_hosts: Vec<String> = edit.drop_hosts.iter().map(host).collect();
    let add_hosts: Vec<String> = edit.add_hosts.iter().map(host).collect();
    let adding = edit.add_pair.as_ref().map(|add| add.id.as_str());
    let mut removed = 0;
    let mut lines: Vec<String> = before
        .iter()
        .filter(|line| {
            let phone = comment_of(line).starts_with(PHONE_MARK)
                && key_of(line).is_some_and(|key| drop_phones.contains(&key));
            removed += usize::from(phone);
            !phone
                && !drop_hosts.contains(line)
                && !stale(line)
                && !(edit.drop_pairs.iter().map(String::as_str))
                    .chain(adding)
                    .any(|id| is_pair_line(line, id))
        })
        .cloned()
        .collect();
    lines.extend(added);
    for line in add_hosts {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    (lines, removed)
}

/// Kuai 写的行：手机的公钥、主机的公钥、临时密钥。
fn kuai_line(line: &str) -> bool {
    let comment = comment_of(line);
    [PHONE_MARK, HOST_MARK, PAIR_MARK]
        .iter()
        .any(|mark| comment.starts_with(mark))
}

/// 用不着了的临时密钥：这次配对已经不在等手机（用过、作废、过期）。进度文件不在的不动（可能是测试
/// 实例的，它们共用 sshd 读的这一个文件）。
fn stale_pair_line(line: &str) -> bool {
    let Some(id) = comment_of(line).strip_prefix(PAIR_MARK).map(str::to_string) else {
        return false;
    };
    load(&id).is_ok_and(|record| record.phase != Phase::Waiting || record.expires < now())
}

/// 结束了很久的配对：进度文件删掉（它的临时密钥 [`apply`] 已经删了）。
fn forget_finished() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let finished = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|text| serde_json::from_str::<Record>(&text).ok())
            .is_some_and(|record| record.expires + TTL < now());
        if finished {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 要提权的进程代办 `edit`（[`needs_help`] 时）：交给转接程序的等它办完；弹 UAC 的返回要客户端照着
/// 运行的（之后客户端用 `pair.wait` 等结果）。
#[cfg(windows)]
fn delegate(
    edit: KeysEdit,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<std::result::Result<KeysDone, fr_core::protocol::Elevate>> {
    match helper(origin) {
        Some(Helper::Broker) => Ok(Ok(crate::logon::keys_by_broker(edit, stopped)?)),
        Some(Helper::Uac) => Ok(Err(crate::logon::keys_by_uac(edit)?)),
        None => bail!("{}", needs_admin()),
    }
}

#[cfg(not(windows))]
fn delegate(
    edit: KeysEdit,
    _origin: Origin,
    _stopped: &dyn Fn() -> bool,
) -> Result<std::result::Result<KeysDone, fr_core::protocol::Elevate>> {
    Ok(Ok(apply(&edit)?))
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

/// 主机公钥：手机优先用的排前面（ed25519、ECDSA；手机不用 RSA）。读不了文件的向本机的 sshd 要：
/// Windows 上这几个文件常常只许管理员读，没提权的常驻进程、普通账户都读不了。
pub(crate) fn host_keys() -> Vec<String> {
    let dir = pair::sshd_dir();
    let read: Vec<String> = ["ssh_host_ed25519_key.pub", "ssh_host_ecdsa_key.pub"]
        .iter()
        .filter_map(|name| std::fs::read_to_string(dir.join(name)).ok())
        .filter_map(|text| key_of(text.trim()))
        .collect();
    match read.is_empty() {
        true => scan_host_keys(),
        false => read,
    }
}

/// 向本机的 sshd 要主机公钥（`ssh-keyscan`，谁都能要），端口照 `sshd_config`。
fn scan_host_keys() -> Vec<String> {
    let port = pair::local_sshd_port();
    let name = match cfg!(windows) {
        true => "ssh-keyscan.exe",
        false => "ssh-keyscan",
    };
    let mut cmd = std::process::Command::new(fr_core::ssh::program().with_file_name(name));
    cmd.args([
        "-T",
        "5",
        "-t",
        "ed25519,ecdsa",
        "-p",
        &port.to_string(),
        "127.0.0.1",
    ])
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    fr_core::ssh::no_window(&mut cmd);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    scanned_keys(&String::from_utf8_lossy(&out.stdout))
}

/// `ssh-keyscan` 的输出里的公钥，ed25519 排前面。
fn scanned_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(key_of)
        .filter(|key| key.starts_with("ssh-ed25519 ") || key.starts_with("ecdsa-"))
        .collect();
    keys.sort_by_key(|key| !key.starts_with("ssh-ed25519 "));
    keys.dedup();
    keys
}

/// 当前账户的名字（手机用它登录）。
pub(crate) fn user_name() -> String {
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

/// 过期了的配对：删掉临时密钥那一行和进度文件。要提权才写得了公钥的（[`needs_help`]）只改进度：
/// 那一行留着（只能运行 `kuai --pair`，它认得已过期），下次提权的进程改公钥时删（[`apply`]），
/// 进度文件也由它删。
fn sweep() {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    let now = now();
    let direct = !needs_help();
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
            if direct {
                let _ = remove_lines(|line| is_pair_line(line, &record.id));
                let _ = std::fs::remove_file(&path);
            }
        } else if record.expires < now && record.phase == Phase::Waiting {
            if direct {
                let _ = remove_lines(|line| is_pair_line(line, &record.id));
            }
            let _ = save(&Record {
                phase: Phase::Expired,
                ..record
            });
        }
    }
}

// ---------- 电脑经常驻进程调的 ----------

/// `pair.*`、`phone.*` 请求。`origin`：谁发来的（要提权代办时看）；`stopped`：客户端取消、断开了。
pub fn request(
    method: &str,
    params: serde_json::Value,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<serde_json::Value> {
    use fr_core::protocol::method as m;
    let id = || -> Result<String> {
        Ok(params
            .get("id")
            .and_then(serde_json::Value::as_str)
            .with_context(|| tf!("参数无效：{name}", name = "id"))?
            .to_string())
    };
    Ok(match method {
        m::PAIR_CHECK => serde_json::to_value(check(origin))?,
        m::PAIR_START => {
            serde_json::to_value(start(&serde_json::from_value(params)?, origin, stopped)?)?
        }
        m::PAIR_LIST => serde_json::to_value(list())?,
        m::PAIR_WAIT => serde_json::to_value(wait(
            &serde_json::from_value::<pair::Wait>(params)?,
            stopped,
        )?)?,
        m::PAIR_ANSWER => {
            answer(&serde_json::from_value::<Answer>(params)?)?;
            serde_json::json!({})
        }
        m::PAIR_CANCEL => {
            cancel(&id()?, origin, stopped)?;
            serde_json::json!({})
        }
        m::PAIR_PROBE => serde_json::to_value(probe(&serde_json::from_value::<Probe>(params)?)?)?,
        m::PAIR_ADDRESSES => serde_json::to_value(addresses(&serde_json::from_value(params)?))?,
        m::PHONE_LIST => serde_json::to_value(phones(origin, stopped)?)?,
        m::PHONE_REMOVE => {
            let remove = serde_json::from_value::<pair::Remove>(params)?;
            serde_json::to_value(remove_phone(&remove.key, origin, stopped)?)?
        }
        _ => bail!("unknown method {method}"),
    })
}

/// `pair.addresses`：这台电脑给手机连的地址（各自试连本机的 sshd）、跳板机候选解析出来的地址、填的
/// 地址是不是内网的（网页端用，见 [`pair::Addresses`]）。试连要等到超时（3 秒），各个一起试。
pub fn addresses(ask: &pair::Addresses) -> pair::AddressesReply {
    use pair::{Address, Resolved, Spot};
    let resolved = |address: Address| Resolved {
        private: pair::private_host(&address.host, address.port),
        address,
    };
    std::thread::scope(|scope| {
        let local = ask.local.then(|| {
            scope.spawn(|| {
                let listed = pair::local_addresses();
                std::thread::scope(|inner| {
                    let tries: Vec<_> = (listed.iter())
                        .map(|(address, _)| inner.spawn(|| pair::reachable(&address.with_port())))
                        .collect();
                    (listed.iter().zip(tries))
                        .map(|((address, name), open)| Spot {
                            address: address.clone(),
                            name: name.clone(),
                            open: open.join().unwrap_or(false),
                            private: (address.host.parse::<std::net::IpAddr>())
                                .is_ok_and(pair::private_ip),
                        })
                        .collect::<Vec<_>>()
                })
            })
        });
        let lookups: Vec<_> = (ask.resolve.iter())
            .map(|destination| scope.spawn(move || pair::resolve(destination).map(resolved)))
            .collect();
        let checked = (ask.check.as_deref().and_then(Address::parse)).map(|address| {
            scope.spawn(move || {
                let open = pair::reachable(&address.with_port());
                (resolved(address), open)
            })
        });
        let (checked, open) = match checked.map(|job| job.join()) {
            Some(Ok((checked, open))) => (Some(checked), open),
            _ => (None, false),
        };
        let local = local.and_then(|job| job.join().ok()).unwrap_or_default();
        let listening = (local.iter().find(|spot| spot.open)).map(|spot| &spot.address);
        pair::AddressesReply {
            key: listening.and_then(|address| pair::host_key(&address.with_port())),
            local,
            resolved: (lookups.into_iter())
                .map(|job| job.join().ok().flatten())
                .collect(),
            checked,
            open,
        }
    })
}

/// `pair.check`：能不能写 `authorized_keys`。不写东西：已有的文件试着以追加方式打开；要提权代办的
/// 看有没有人代办。
pub fn check(origin: Origin) -> fr_core::pair::Check {
    let problem = authorized_keys()
        .err()
        .map(|err| format!("{err:#}"))
        .or_else(|| {
            let path = authorized_keys().ok()?;
            #[cfg(windows)]
            if needs_help() {
                return match path.parent().is_some_and(Path::exists) {
                    false => Some(tr("此主机未运行 SSH 服务").to_string()),
                    true => helper(origin).is_none().then(needs_admin),
                };
            }
            let _ = origin;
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
                Err(err) => Some(tf!(
                    "无法写入 {path}：{err}",
                    path = path.display(),
                    err = err
                )),
            }
        });
    fr_core::pair::Check {
        problem,
        user: user_name(),
    }
}

/// `pair.start`：登记临时密钥。要提权代办、弹 UAC 的，回答里带着要客户端运行的（[`Ticket::elevate`]）。
pub fn start(start: &Start, origin: Origin, stopped: &dyn Fn() -> bool) -> Result<Ticket> {
    sweep();
    if !pair::phone_key_ok(&start.key) {
        bail!("{}", tr("临时公钥格式无效"));
    }
    let record = Record {
        id: new_id(),
        batch: start.batch.clone(),
        temp_key: key_of(&start.key).unwrap_or_default(),
        forward: start.forward.clone(),
        jump_only: start.jump_only && !start.forward.is_empty(),
        expires: now() + TTL,
        join: None,
        phase: Phase::Waiting,
    };
    let elevate = register(&record, origin, stopped)?;
    Ok(Ticket {
        id: record.id,
        user: user_name(),
        host_keys: host_keys(),
        elevate,
    })
}

/// 登记 `record` 的临时密钥。要提权代办、弹 UAC 的返回要客户端运行的。
fn register(
    record: &Record,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<fr_core::protocol::Elevate>> {
    let (id, key) = (&record.id, &record.temp_key);
    // 先存进度：代办的进程照它认哪些临时密钥还有用
    save(record)?;
    let added = match needs_help() {
        false => pair_line(id, key, &record.forward)
            .and_then(|line| add_line(&line, |_| false))
            .map(|()| None),
        true => {
            let edit = KeysEdit {
                add_pair: Some(PairKey {
                    id: id.clone(),
                    key: key.clone(),
                    forward: record.forward.clone(),
                }),
                ..KeysEdit::default()
            };
            delegate(edit, origin, stopped).map(Result::err)
        }
    };
    if added.is_err() {
        let _ = std::fs::remove_file(record_path(id)?);
    } else {
        crate::daemon::log(&format!("Pairing: registered temporary key {id}"));
    }
    added
}

/// 登记加入码的临时公钥 `key`。返回编号、什么时候过期（1970 年以来的秒数）、要客户端运行的。
pub fn register_join(
    key: &str,
    secret: crate::join::Secret,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<(String, u64, Option<fr_core::protocol::Elevate>)> {
    sweep();
    let record = Record {
        id: new_id(),
        batch: String::new(),
        temp_key: key_of(key).unwrap_or_default(),
        forward: Vec::new(),
        jump_only: false,
        expires: now() + fr_core::join::TTL,
        join: Some(secret),
        phase: Phase::Waiting,
    };
    let elevate = register(&record, origin, stopped)?;
    Ok((record.id, record.expires, elevate))
}

/// 加入码 `id` 还能不能用，和它存着的。没有这个编号、不是加入码的是 None。
pub fn join_state(id: &str) -> Option<(bool, crate::join::Secret)> {
    let record = load(id).ok()?;
    let waiting = record.phase == Phase::Waiting && record.expires >= now();
    Some((waiting, record.join?))
}

/// 加入码 `id` 用过了（`joined` 记着谁加入的），或者作废了。
pub fn close_join(id: &str, joined: Option<crate::join::Secret>) -> Result<()> {
    let mut record = load(id)?;
    record.phase = match joined {
        Some(_) => Phase::Done,
        None => Phase::Expired,
    };
    record.join = joined.or(record.join);
    save(&record)
}

/// `pair.wait`：等弹 UAC 代办的那件（`cancel` 是不办了）。
pub fn wait(ask: &pair::Wait, stopped: &dyn Fn() -> bool) -> Result<KeysDone> {
    #[cfg(windows)]
    return crate::logon::keys_wait(&ask.token, ask.cancel, stopped);
    #[cfg(not(windows))]
    {
        let _ = (ask, stopped);
        bail!("{}", tr("操作已失效。请重试。"))
    }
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
        .filter(|record| record.join.is_none())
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

/// `pair.cancel`：作废（电脑上关掉对话框、点了作废）。还没用的临时密钥删掉；要提权代办的交给转接
/// 程序删，没有转接程序的留着（只能运行 `kuai --pair`，它认得已作废），下次代办时删。
pub fn cancel(id: &str, origin: Origin, stopped: &dyn Fn() -> bool) -> Result<()> {
    if !needs_help() {
        let _ = remove_lines(|line| is_pair_line(line, id));
    }
    #[cfg(windows)]
    let broker = needs_help() && helper(origin) == Some(Helper::Broker);
    #[cfg(not(windows))]
    let broker = {
        let _ = (origin, stopped);
        false
    };
    if let Ok(mut record) = load(id)
        && matches!(record.phase, Phase::Waiting | Phase::Asked { .. })
    {
        record.phase = Phase::Expired;
        save(&record)?;
    }
    if broker {
        let edit = KeysEdit {
            drop_pairs: vec![id.to_string()],
            ..KeysEdit::default()
        };
        let _ = delegate(edit, origin, stopped);
    }
    Ok(())
}

/// `pair.probe`：跳板机试连主机的 SSH 端口（看得到 `SSH-` 开头的问候才算通）。
pub fn probe(probe: &Probe) -> Result<pair::Probed> {
    use std::net::ToSocketAddrs as _;
    let address = probe
        .address
        .to_socket_addrs()
        .with_context(|| tf!("无法解析 {address}", address = probe.address))?
        .next()
        .with_context(|| tf!("无法解析 {address}", address = probe.address))?;
    match fr_core::ssh_hello::ask(&address, Duration::from_secs(5)) {
        Ok(key) => Ok(pair::Probed { key }),
        // 连上了，说的不是 SSH
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => bail!(
            "{}",
            tf!("{address} 不是 SSH 服务", address = probe.address)
        ),
        Err(err) => Err(err).with_context(|| tf!("无法连接 {address}", address = probe.address)),
    }
}

/// `phone.list`：`authorized_keys` 里手机的公钥。要提权代办、自己又读不了的交给转接程序读。
pub fn phones(origin: Origin, stopped: &dyn Fn() -> bool) -> Result<Vec<Phone>> {
    let path = authorized_keys()?;
    let lines = match read_lines(&path) {
        Ok(lines) => lines,
        #[cfg(windows)]
        Err(_) if needs_help() && helper(origin) == Some(Helper::Broker) => {
            match delegate(KeysEdit::default(), origin, stopped)? {
                Ok(done) => done.lines,
                Err(_) => bail!("{}", needs_admin()),
            }
        }
        Err(err) => {
            let _ = (origin, stopped);
            return Err(err);
        }
    };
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

/// `phone.remove`：删掉这把公钥（带手机注释的行）。要提权代办、弹 UAC 的，回答里带着要客户端运行的。
pub fn remove_phone(
    key: &str,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<pair::Removed> {
    let key = key_of(key).unwrap_or_default();
    let removed = match needs_help() {
        false => remove_lines(|line| {
            comment_of(line).starts_with(PHONE_MARK)
                && key_of(line).as_deref() == Some(key.as_str())
        })?,
        true => {
            let edit = KeysEdit {
                drop_phones: vec![key],
                ..KeysEdit::default()
            };
            match delegate(edit, origin, stopped)? {
                Ok(done) => done.removed,
                Err(elevate) => {
                    return Ok(pair::Removed {
                        removed: 0,
                        elevate: Some(elevate),
                    });
                }
            }
        }
    };
    crate::daemon::log(&format!(
        "Phone pairing: removed {removed} public key lines"
    ));
    Ok(pair::Removed {
        removed,
        elevate: None,
    })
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

/// 手机断开了没有：交完公钥以后手机不再发东西，标准输入读到头就是断开了。
fn phone_gone() -> Arc<AtomicBool> {
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let mut input = std::io::stdin();
        while let Ok(1..) = input.read(&mut buf) {}
        flag.store(true, Ordering::SeqCst);
    });
    gone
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
    if record.join.is_some() {
        return crate::join::serve(id);
    }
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
    let gone = phone_gone();
    // 等电脑上允许
    let until = now() + ANSWER;
    loop {
        std::thread::sleep(Duration::from_millis(400));
        let current = load(id)?;
        match current.phase {
            Phase::Allowed => break,
            Phase::Denied => bail!("{}", tr("已在电脑上拒绝")),
            Phase::Expired => bail!("{}", tr("已在电脑上作废")),
            // 手机上取消了、断网了：作废，电脑上不用再允许
            _ if gone.load(Ordering::SeqCst) => {
                save(&Record {
                    phase: Phase::Expired,
                    ..current
                })?;
                bail!("{}", tr("已取消"));
            }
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
            join: None,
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
    fn 不是_utf_8_的行写回去一个字节不变() {
        let mine = b"ssh-ed25519 AAAAmine \xd5\xc5\xc8\xfd@pc\nssh-rsa AAAAb \xe5\xbc\xa0\n";
        let text = decode(mine);
        assert_eq!(text.lines().count(), 2);
        assert_eq!(key_of(&text).as_deref(), Some("ssh-ed25519 AAAAmine"));
        assert_eq!(encode(&text), mine);
        let plain = "ssh-ed25519 AAAA 张三 🙂\n";
        assert_eq!(decode(plain.as_bytes()), plain);
        assert_eq!(encode(plain), plain.as_bytes());
    }

    #[test]
    fn 代办的改动_只动_kuai_的行() {
        let key = |n: &str| format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI{n:0>40}");
        let user = format!("{} me@desktop", key("1"));
        let phone = format!("{} {PHONE_MARK}Pixel", key("2"));
        let other_phone = format!("{} {PHONE_MARK}iQOO", key("3"));
        let pair = |id: &str| format!("restrict,command=\"x\" {} {PAIR_MARK}{id}", key("4"));
        let before = vec![
            user.clone(),
            phone,
            other_phone.clone(),
            pair("a1"),
            pair("b2"),
            pair("c3"),
            pair("d4"),
            host_line("m1", &key("6")),
            host_line("m2", &key("7")),
        ];
        let of = |machine: &str, n: &str| HostKey {
            machine: machine.into(),
            key: key(n),
        };
        let edit = KeysEdit {
            add_pair: Some(PairKey {
                id: "d4".into(),
                key: key("5"),
                forward: Vec::new(),
            }),
            drop_pairs: vec!["c3".into()],
            drop_phones: vec![format!("{} 带注释也认", key("2"))],
            // 标识对得上、公钥对不上的不删；已经有的不重复加
            add_hosts: vec![of("m2", "7"), of("m3", "8")],
            drop_hosts: vec![of("m1", "6"), of("m2", "9")],
        };
        let (lines, removed) = edited(&before, &edit, Some("NEW d4".into()), |line| {
            is_pair_line(line, "a1")
        });
        assert_eq!(removed, 1);
        // 用户自己的行、别的手机、还在等的临时密钥留着；用过的、要删的、同编号旧的去掉，新的加在后面
        assert_eq!(
            lines,
            vec![
                user,
                other_phone,
                pair("b2"),
                host_line("m2", &key("7")),
                "NEW d4".to_string(),
                host_line("m3", &key("8")),
            ]
        );
        // 什么都不改：原样
        let (same, removed) = edited(&before, &KeysEdit::default(), None, |_| false);
        assert_eq!((same, removed), (before, 0));
    }

    #[test]
    fn 主机的公钥_带选项_换行_别的类型的不写() {
        let good = format!("ssh-ed25519 {}", "A".repeat(68));
        assert!(host_key_ok(&good));
        let bad = [
            String::new(),
            format!("command=\"x\" {good}"),
            format!("{good} me@home"),
            format!("{good}\n{good}"),
            format!("ssh-rsa {}", "A".repeat(68)),
        ];
        assert!(!bad.iter().any(|key| host_key_ok(key)));
        let dir = crate::files::tests::TempDir::new();
        let path = dir.0.join("authorized_keys");
        for (machine, key) in [("m1", &bad[1]), ("m1\nssh-ed25519 AAAA", &good)] {
            let edit = KeysEdit {
                add_hosts: vec![HostKey {
                    machine: machine.into(),
                    key: key.clone(),
                }],
                ..Default::default()
            };
            assert!(apply_to(&path, &edit).is_err() && !path.exists());
        }
    }

    #[test]
    fn 临时密钥行_编号_公钥_地址不对的不写() {
        let key = format!("ssh-ed25519 {}", "A".repeat(68));
        let line = pair_line("a1", &key, &[]).unwrap();
        assert!(line.starts_with("restrict,command=\""), "{line}");
        assert!(line.ends_with(&format!("{key} {PAIR_MARK}a1")), "{line}");
        let jump = pair_line("a1", &key, &["10.0.0.2:22".into(), "[fd00::2]:22".into()]).unwrap();
        assert!(
            jump.starts_with("restrict,port-forwarding,permitopen=\"10.0.0.2:22\""),
            "{jump}"
        );
        assert!(pair_line("../x", &key, &[]).is_err());
        assert!(pair_line("a1", "ssh-rsa AAAA", &[]).is_err());
        for bad in ["10.0.0.2:22\",command=\"x", "a b:22", ""] {
            assert!(pair_line("a1", &key, &[bad.to_string()]).is_err(), "{bad}");
        }
    }

    #[test]
    fn 向_sshd_要的主机公钥_ed25519_在前() {
        let text = "# 127.0.0.1:22 SSH-2.0-OpenSSH_for_Windows_9.5\n\
                    127.0.0.1 ecdsa-sha2-nistp256 AAAAE2Vj\n\
                    # 127.0.0.1:22 SSH-2.0-OpenSSH_for_Windows_9.5\n\
                    127.0.0.1 ssh-ed25519 AAAAC3Nz\n\
                    127.0.0.1 ssh-rsa AAAAB3Nz\n";
        assert_eq!(
            scanned_keys(text),
            ["ssh-ed25519 AAAAC3Nz", "ecdsa-sha2-nistp256 AAAAE2Vj"]
        );
        assert_eq!(
            pair::sshd_port("#Port 22\nPort 2222\nPort 22\n"),
            Some(2222)
        );
        assert_eq!(pair::sshd_port("#Port 22\n"), None);
    }

    #[test]
    fn 删主机的公钥交给连着的转接程序_加的不借它() {
        let host = |machine: &str| HostKey {
            machine: machine.into(),
            key: format!("ssh-ed25519 {machine}"),
        };
        let both = KeysEdit {
            add_hosts: vec![host("a")],
            drop_hosts: vec![host("b")],
            ..KeysEdit::default()
        };
        let mut edit = both.clone();
        let mut given = Vec::new();
        let done = drop_first(&mut edit, |edit| {
            assert!(edit.add_hosts.is_empty() && edit.add_pair.is_none());
            given = edit.drop_hosts;
            Ok(KeysDone::default())
        });
        assert!(done.is_some());
        assert_eq!((given.len(), given[0].machine.as_str()), (1, "b"));
        assert_eq!((edit.add_hosts.len(), edit.drop_hosts.len()), (1, 0));
        // 没办成的还留着，照原来的办
        let mut edit = both;
        assert!(drop_first(&mut edit, |_| bail!("no")).is_none());
        assert_eq!(edit.drop_hosts.len(), 1);
        // 没有要删的不去找它
        edit.drop_hosts.clear();
        assert!(drop_first(&mut edit, |_| unreachable!()).is_none());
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
