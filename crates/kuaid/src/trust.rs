//! 替定时任务运行的程序信任目录（`task_trust`，每次运行前）。
//!
//! Claude Code、Codex、Antigravity CLI、pi 第一次在一个目录里运行时问信任不信任它，没人在场就停在那里。
//! 信任就是写进程序自己记信任的地方，和在它的确认框上选「信任」一样（Claude Code 报缺信任时给的
//! 办法也是这个）。各家记在哪、怎么认（见
//! `docs/design/scheduled-tasks/product-facts.md`）：
//!
//! - Claude Code：`~/.claude.json`（设了 `CLAUDE_CONFIG_DIR` 的在那个目录里）的
//!   `projects["<路径>"].hasTrustDialogAccepted`，Windows 上路径用正斜杠。从当前目录往上找：在 git
//!   仓库里找到仓库根为止，不在仓库里一直找到根目录。
//! - Codex：`~/.codex/config.toml`（设了 `CODEX_HOME` 的在那里）里 `[projects.'<路径>']` 的
//!   `trust_level = "trusted"`，Windows 上路径小写、用反斜杠。当前目录、它所在的仓库根信任了就算，
//!   工作树还看主仓库。不在 git 仓库里的目录它不问。
//! - Antigravity CLI：`~/.gemini/antigravity-cli/settings.json` 的 `trustedWorkspaces`（路径的数组）。
//!   上级目录信任了不算（记录里上级、下级可以各有一条）。
//! - pi：`~/.pi/agent/trust.json`（设了 `PI_CODING_AGENT_DIR` 的在那里），`{"<路径>": true}`，路径解开符号链接；
//!   从当前目录往上，最近的一条算数。只在目录里有它要加载的东西（`.pi/`、`.agents/skills`）时才问，不看有没有：
//!   多写一条不碍事。
//!
//! 用三家的真程序试过（`tests/windows.rs` 的 `真程序_替它信任以后不再问`）：新目录、git 工作树
//! 在信任前都问，写进去以后都不问。
//!
//! 认的时候宁可少算：Claude Code 在工作树里不看主仓库，Codex、Antigravity CLI 的路径不按上级算。
//! 多写一条不碍事，少写一条运行就停在确认上。配置文件还没有的看不出来（程序没在这台主机上运行过，第一次
//! 运行先要登录），也不写；Codex、pi 的配置目录在、记信任的文件还没有时新建（没信任过目录时就没有这个
//! 文件）。写之前把原来的存一份到 `~/.kuai/backups/`，先写临时文件再换上去（跟着
//! 符号链接写到真的文件上），写完读回来核对。同一进程里的读改写用一把锁串起来；换上去之前发现文件
//! 被别的程序改过（程序自己正在更新它）就重读重改，几次都不行就报错，不覆盖。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::program::{Program, Trust};
use fr_core::tf;
use fr_core::worktree::same_path;
use serde_json::{Map, Value, json};

use crate::launch_env::Env;

/// [`grant`] 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granted {
    /// 本来就信任
    Already,
    /// 这次写进去的
    Added,
    /// 程序的配置还没有，没写（见模块说明）
    NoConfig,
}

/// 程序信任了 `dir` 没有；看不出来（这个程序不问、配置文件还没有）是 None。
pub fn check(program: Program, command: &str, dir: &Path) -> Result<Option<bool>> {
    let Some(store) = Store::find(program, command)? else {
        return Ok(None);
    };
    let Some(config) = store.read()? else {
        return Ok(None);
    };
    Ok(Some(config.trusted(&native(dir))))
}

/// 同一进程里改信任配置的都排队：调度、`task_trust`、`session.dir`、清理工作树的线程会同时来
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 换上去之前文件被别人改过。
#[derive(Debug)]
struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("配置文件正在更新。请稍后重试。").as_ref())
    }
}

impl std::error::Error for Changed {}

/// 读改写，换上去前发现文件变了就重来（最多 4 次）。文件没有时用 `fresh` 给一份新的（给不了是
/// None，返回 None）；`change` 改配置、返回有没有改动，没有改动不写。
fn modify(
    store: &Store,
    fresh: impl Fn() -> Option<Config>,
    change: impl Fn(&mut Config) -> bool,
) -> Result<Option<bool>> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for _ in 0..4 {
        // 先取文件的标记再读内容：读完以后文件再变，换上去之前对不上
        let stamp = Stamp::of(&store.path);
        let mut config = match store.read()? {
            Some(config) => config,
            None => match fresh() {
                Some(config) => config,
                None => return Ok(None),
            },
        };
        if !change(&mut config) {
            return Ok(Some(false));
        }
        match store.write(&config, stamp) {
            Ok(()) => return Ok(Some(true)),
            Err(err) if err.is::<Changed>() => continue,
            Err(err) => return Err(err),
        }
    }
    Err(Changed.into())
}

/// 程序没信任 `dir` 就替它信任。
pub fn grant(program: Program, command: &str, dir: &Path) -> Result<Granted> {
    grant_at(program, command, dir).map(|(granted, _)| granted)
}

/// 同 [`grant`]，再带回写的是哪个配置文件（以后撤销用 [`revoke_file`] 去同一个文件）。
pub fn grant_at(program: Program, command: &str, dir: &Path) -> Result<(Granted, Option<PathBuf>)> {
    match Store::find(program, command)? {
        Some(store) => Ok((grant_in(&store, dir)?, Some(store.path))),
        None => Ok((Granted::NoConfig, None)),
    }
}

fn grant_in(store: &Store, dir: &Path) -> Result<Granted> {
    let dir = native(dir);
    let added = modify(
        store,
        || store.creatable().then(|| store.empty()),
        |config| match config.trusted(&dir) {
            true => false,
            false => {
                config.add(&dir);
                true
            }
        },
    )?;
    match added {
        None => Ok(Granted::NoConfig),
        Some(false) => Ok(Granted::Already),
        // 读回来核对：写进去的和程序认的是一回事
        Some(true) => match store.read()? {
            Some(back) if back.trusted(&dir) => Ok(Granted::Added),
            _ => bail!(tr("信任记录校验失败")),
        },
    }
}

/// 删掉 [`grant`] 替 `dir` 写的那条（工作树删掉了）。没有那条、配置文件没有的不动。
pub fn revoke(program: Program, command: &str, dir: &Path) -> Result<()> {
    match Store::find(program, command)? {
        Some(store) => revoke_in(&store, dir),
        None => Ok(()),
    }
}

/// 去 `file`（[`grant_at`] 记下的）里撤销，不重新推算配置在哪。
pub fn revoke_file(program: Program, file: &Path, dir: &Path) -> Result<()> {
    let Some(kind) = program.trust else {
        return Ok(());
    };
    let store = Store {
        kind,
        path: file.to_path_buf(),
        backup: Some(backup_path(kind)),
    };
    revoke_in(&store, dir)
}

fn revoke_in(store: &Store, dir: &Path) -> Result<()> {
    let dir = native(dir);
    modify(store, || None, |config| config.remove(&dir))?;
    Ok(())
}

/// 系统写法的路径：Windows 上反斜杠、去掉 `\\?\`；去掉结尾的分隔符（根目录除外）。
fn native(dir: &Path) -> String {
    let mut text = fr_core::dir::show(dir);
    if cfg!(windows) {
        text = text.replace('/', "\\");
    }
    let sep = if cfg!(windows) { '\\' } else { '/' };
    while text.ends_with(sep) && !is_root(&text) {
        text.pop();
    }
    text
}

/// `/`、`C:\` 这种根目录。
fn is_root(text: &str) -> bool {
    match cfg!(windows) {
        true => text.len() == 3 && text.ends_with(":\\"),
        false => text == "/",
    }
}

/// 从 `dir` 往上第一个有 `.git` 的目录（含它自己），就是它所在的仓库的根（工作树就是工作树自己）。
fn git_root(dir: &str) -> Option<String> {
    Path::new(dir)
        .ancestors()
        .find(|path| path.join(".git").exists())
        .map(native)
}

/// 工作树所属的主仓库的根：工作树的 `.git` 是个文件，写着 `gitdir: <主仓库>/.git/worktrees/<名字>`。
/// 不是工作树是 None。
fn main_repo(root: &str) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(root).join(".git")).ok()?;
    let gitdir = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
    let gitdir = Path::new(root).join(gitdir.trim());
    let worktrees = gitdir.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    Some(native(worktrees.parent()?.parent()?))
}

/// 一个程序的信任记在哪个文件里。
struct Store {
    kind: Trust,
    path: PathBuf,
    /// 改之前把原来的存到哪
    backup: Option<PathBuf>,
}

impl Store {
    /// 预设的命令 `command` 运行的程序把信任记在哪；不问信任的程序是 None。配置位置确定不了
    /// （没读到登录 shell 的环境、目录的写法展开不了）报错：不猜，不写。
    fn find(program: Program, command: &str) -> Result<Option<Store>> {
        let Some(kind) = program.trust else {
            return Ok(None);
        };
        let env = Env::for_command(command);
        env.check()?;
        // 配置目录的环境变量（程序表的 `config_env`）
        let dir = match program.config_env {
            Some(var) => env.dir(var)?,
            None => None,
        };
        let path = match kind {
            Trust::Claude => dir
                .map(|dir| dir.join(".claude.json"))
                .unwrap_or_else(|| env.home().join(".claude.json")),
            Trust::Codex => dir
                .unwrap_or_else(|| env.home().join(".codex"))
                .join("config.toml"),
            Trust::Agy => env
                .home()
                .join(".gemini")
                .join("antigravity-cli")
                .join("settings.json"),
            Trust::Pi => dir
                .unwrap_or_else(|| env.home().join(".pi").join("agent"))
                .join("trust.json"),
        };
        Ok(Some(Store {
            kind,
            path,
            backup: Some(backup_path(kind)),
        }))
    }

    /// 文件没有时能不能新建：只有 Codex、pi，而且配置目录在（见模块说明）。
    fn creatable(&self) -> bool {
        matches!(self.kind, Trust::Codex | Trust::Pi)
            && self.path.parent().is_some_and(Path::is_dir)
    }

    fn empty(&self) -> Config {
        match self.kind {
            Trust::Pi => Config::Pi(Map::new()),
            _ => Config::Toml(toml_edit::DocumentMut::new()),
        }
    }

    /// 读出来；文件没有是 None，读不了、格式不对报错（不写，免得弄坏）。
    fn read(&self) -> Result<Option<Config>> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(err)
                    .with_context(|| tf!("无法读取 {path}", path = self.path.display()));
            }
        };
        let bad = || tf!("{path} 格式错误", path = self.path.display());
        let config = match self.kind {
            Trust::Codex => Config::Toml(text.parse().with_context(bad)?),
            Trust::Claude => Config::Claude(serde_json::from_str(&text).with_context(bad)?),
            Trust::Agy => Config::Agy(serde_json::from_str(&text).with_context(bad)?),
            Trust::Pi => Config::Pi(serde_json::from_str(&text).with_context(bad)?),
        };
        Ok(Some(config))
    }

    /// 写回去；`stamp` 是读之前文件的标记，换上去时对不上说明被别人改过（[`Changed`]）。
    fn write(&self, config: &Config, stamp: Stamp) -> Result<()> {
        let text = match config {
            Config::Toml(doc) => doc.to_string(),
            Config::Claude(value) | Config::Agy(value) => serde_json::to_string_pretty(value)?,
            Config::Pi(map) => serde_json::to_string_pretty(map)?,
        };
        replace_file(&self.path, &text, self.backup.as_deref(), Some(stamp))
    }
}

/// 读出来的配置。
enum Config {
    /// `~/.claude.json`
    Claude(Value),
    /// Codex 的 `config.toml`
    Toml(toml_edit::DocumentMut),
    /// Antigravity CLI 的 `settings.json`
    Agy(Value),
    /// pi 的 `trust.json`
    Pi(Map<String, Value>),
}

impl Config {
    fn trusted(&self, dir: &str) -> bool {
        match self {
            Config::Claude(value) => {
                let projects = value.get("projects").and_then(Value::as_object);
                claude_walk(dir).iter().any(|key| {
                    projects
                        .and_then(|projects| projects.get(key))
                        .and_then(|project| project.get("hasTrustDialogAccepted"))
                        == Some(&Value::Bool(true))
                })
            }
            Config::Toml(doc) => {
                // 当前目录、它所在的仓库根；工作树还看主仓库（实测：在工作树里问信任时，
                // Codex 写的是主仓库的路径）
                let mut wanted = vec![codex_key(dir)];
                if let Some(root) = git_root(dir) {
                    wanted.extend(main_repo(&root).map(|main| codex_key(&main)));
                    wanted.push(codex_key(&root));
                }
                codex_projects(doc).any(|(key, item)| {
                    wanted.contains(&codex_key(key))
                        && item.get("trust_level").and_then(|level| level.as_str())
                            == Some("trusted")
                })
            }
            Config::Agy(value) => value
                .get("trustedWorkspaces")
                .and_then(Value::as_array)
                .is_some_and(|list| list.iter().any(|entry| entry.as_str() == Some(dir))),
            // 最近的一条算数：写着不信任的也是一条
            Config::Pi(map) => (Path::new(&pi_key(dir)).ancestors())
                .find_map(|dir| {
                    let dir = dir.to_string_lossy();
                    let mut entries = map.iter().filter(|(key, _)| same_path(key, &dir));
                    entries.find_map(|(_, value)| value.as_bool())
                })
                .unwrap_or(false),
        }
    }

    fn add(&mut self, dir: &str) {
        match self {
            Config::Claude(value) => {
                let key = claude_key(dir);
                let Some(root) = value.as_object_mut() else {
                    return;
                };
                let projects = root
                    .entry("projects")
                    .or_insert_with(|| Value::Object(Map::new()));
                if !projects.is_object() {
                    *projects = Value::Object(Map::new());
                }
                let projects = projects.as_object_mut().expect("上面刚设成对象");
                // 新的一项照 Claude Code 自己建的样子（它别处要这几个数组、对象）
                let project = projects.entry(key).or_insert_with(|| claude_project(false));
                match project.as_object_mut() {
                    Some(project) => {
                        project.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
                    }
                    None => *project = json!({ "hasTrustDialogAccepted": true }),
                }
            }
            Config::Toml(doc) => {
                let key = codex_key(dir);
                // 原来有这一项（写法不同、`untrusted`）的改它，没有的新加一个 `[projects.'路径']`
                let existing = codex_projects(doc)
                    .find(|(name, _)| codex_key(name) == key)
                    .map(|(name, _)| name.to_string());
                if !doc.contains_key("projects") {
                    let mut table = toml_edit::Table::new();
                    table.set_implicit(true);
                    doc.insert("projects", toml_edit::Item::Table(table));
                }
                let Some(projects) = doc["projects"].as_table_like_mut() else {
                    return;
                };
                let name = existing.unwrap_or(key);
                if projects.get(&name).is_none_or(|item| !item.is_table_like()) {
                    projects.insert(&name, toml_edit::Item::Table(toml_edit::Table::new()));
                }
                if let Some(project) = projects.get_mut(&name).and_then(|i| i.as_table_like_mut()) {
                    project.insert("trust_level", toml_edit::value("trusted"));
                }
            }
            Config::Agy(value) => {
                let Some(root) = value.as_object_mut() else {
                    return;
                };
                let list = root
                    .entry("trustedWorkspaces")
                    .or_insert_with(|| Value::Array(Vec::new()));
                if !list.is_array() {
                    *list = Value::Array(Vec::new());
                }
                if let Some(list) = list.as_array_mut() {
                    list.push(Value::String(dir.to_string()));
                }
            }
            Config::Pi(map) => {
                let key = pi_key(dir);
                map.retain(|other, _| !same_path(other, &key));
                map.insert(key, Value::Bool(true));
            }
        }
    }

    /// 撤销 [`Self::add`] 对 `dir` 自己那一项（上级、仓库根的不动），改了返回 true。那一项里有别的
    /// 数据（程序后来加的字段、原来就有的）时只还原信任这一个字段，整项留着；整项恰是 `add` 新建的
    /// 样子才删掉。
    fn remove(&mut self, dir: &str) -> bool {
        match self {
            Config::Claude(value) => {
                let key = claude_key(dir);
                let Some(projects) = value.get_mut("projects").and_then(Value::as_object_mut)
                else {
                    return false;
                };
                let Some(project) = projects.get_mut(&key) else {
                    return false;
                };
                if *project == claude_project(true) {
                    return projects.shift_remove(&key).is_some();
                }
                match project.as_object_mut() {
                    Some(project)
                        if project.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) =>
                    {
                        project.insert("hasTrustDialogAccepted".into(), Value::Bool(false));
                        true
                    }
                    _ => false,
                }
            }
            Config::Toml(doc) => {
                let key = codex_key(dir);
                let found = codex_projects(doc)
                    .find(|(name, _)| codex_key(name) == key)
                    .map(|(name, _)| name.to_string());
                let (Some(name), Some(projects)) = (
                    found,
                    doc.get_mut("projects").and_then(|p| p.as_table_like_mut()),
                ) else {
                    return false;
                };
                let Some(project) = projects.get_mut(&name).and_then(|i| i.as_table_like_mut())
                else {
                    return false;
                };
                // 只有信任这一项：整项是 `add` 新建的，删掉；还有别的，只去掉信任
                if project.len() <= 1 {
                    return projects.remove(&name).is_some();
                }
                project.remove("trust_level").is_some()
            }
            Config::Agy(value) => {
                let Some(list) = value
                    .get_mut("trustedWorkspaces")
                    .and_then(Value::as_array_mut)
                else {
                    return false;
                };
                let before = list.len();
                list.retain(|entry| entry.as_str() != Some(dir));
                list.len() != before
            }
            Config::Pi(map) => {
                let (key, before) = (pi_key(dir), map.len());
                map.retain(|other, _| !same_path(other, &key));
                map.len() != before
            }
        }
    }
}

/// pi 记信任用的路径：解开符号链接的。目录已经删了的照原样。
fn pi_key(dir: &str) -> String {
    let real = std::fs::canonicalize(dir);
    real.map_or(dir.to_string(), |real| native(&real))
}

/// Claude Code 自己建的一项的样子（它别处要这几个数组、对象）。
fn claude_project(trusted: bool) -> Value {
    json!({
        "allowedTools": [],
        "mcpContextUris": [],
        "mcpServers": {},
        "enabledMcpjsonServers": [],
        "disabledMcpjsonServers": [],
        "hasTrustDialogAccepted": trusted,
        "hasClaudeMdExternalIncludesApproved": false,
        "hasClaudeMdExternalIncludesWarningShown": false
    })
}

/// Claude Code 记信任用的路径：Windows 上用正斜杠（`C:/Users/x/repo`）。
fn claude_key(dir: &str) -> String {
    match cfg!(windows) {
        true => dir.replace('\\', "/"),
        false => dir.to_string(),
    }
}

/// Claude Code 认信任时看的几个目录：从 `dir` 往上，在 git 仓库里到仓库根为止，不在仓库里到根目录。
fn claude_walk(dir: &str) -> Vec<String> {
    let root = git_root(dir);
    let mut keys = Vec::new();
    for path in Path::new(dir).ancestors() {
        let path = native(path);
        keys.push(claude_key(&path));
        if root.as_deref() == Some(path.as_str()) {
            break;
        }
    }
    keys
}

/// Codex 记信任用的路径：Windows 上小写、反斜杠（它自己新写的就是这样，比的时候也不分大小写）。
fn codex_key(dir: &str) -> String {
    match cfg!(windows) {
        true => native(Path::new(&dir.to_lowercase())),
        false => native(Path::new(dir)),
    }
}

/// `config.toml` 里 `[projects.…]` 的各项。
fn codex_projects(
    doc: &toml_edit::DocumentMut,
) -> Box<dyn Iterator<Item = (&str, &toml_edit::Item)> + '_> {
    match doc.get("projects").and_then(|item| item.as_table_like()) {
        Some(projects) => Box::new(projects.iter()),
        None => Box::new(std::iter::empty()),
    }
}

/// 文件的标记（大小和修改时间）：读之前取一次，换上去之前再取，不一样就是被别人改过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp(Option<(u64, SystemTime)>);

impl Stamp {
    /// 跟着符号链接看真的文件；没有文件也是一种标记。
    fn of(path: &Path) -> Stamp {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        Stamp(
            std::fs::metadata(real)
                .ok()
                .and_then(|meta| Some((meta.len(), meta.modified().ok()?))),
        )
    }
}

/// 临时文件名里的序号：同一进程里的几个线程不共用一个临时文件
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 换上新的内容：跟着符号链接找到真的文件，原来的存一份到 `backup`（存不了不拦着改），先独占创建
/// 临时文件（Unix 上一开始就是 0600，写完再照原文件的权限）、写好，再改名换上去。`expect` 是读之前
/// 文件的标记，换上去前对不上返回 [`Changed`]。Windows 上程序正读着时改名会失败，隔一会儿再试。
fn replace_file(
    path: &Path,
    text: &str,
    backup: Option<&Path>,
    expect: Option<Stamp>,
) -> Result<()> {
    use std::io::Write as _;
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(backup) = backup
        && real.is_file()
    {
        if let Some(dir) = backup.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::copy(&real, backup);
    }
    let name = real
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = real.with_file_name(format!(
        "{name}.kuai-{}-{}.tmp",
        std::process::id(),
        TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let written = options.open(&temp).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    if let Err(err) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(err).with_context(|| tf!("无法写入 {path}", path = temp.display()));
    }
    // 权限照原来的（`~/.claude.json` 只许自己读写）；设不了就不换，免得放宽了权限
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(&real)
        && let Err(err) = std::fs::set_permissions(&temp, meta.permissions())
    {
        let _ = std::fs::remove_file(&temp);
        return Err(err).with_context(|| tf!("无法写入 {path}", path = temp.display()));
    }
    if expect.is_some_and(|stamp| stamp != Stamp::of(&real)) {
        let _ = std::fs::remove_file(&temp);
        return Err(Changed.into());
    }
    let mut last = None;
    for attempt in 0..20 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        match std::fs::rename(&temp, &real) {
            Ok(()) => return Ok(()),
            Err(err) => last = Some(err),
        }
    }
    let _ = std::fs::remove_file(&temp);
    Err(last.expect("至少试过一次")).with_context(|| tf!("无法写入 {path}", path = real.display()))
}

/// 改之前把原来的存到哪：`~/.kuai/backups/` 下，每个程序只留最近的一份。
fn backup_path(kind: Trust) -> PathBuf {
    let name = match kind {
        Trust::Claude => "claude.json",
        Trust::Codex => "codex-config.toml",
        Trust::Agy => "antigravity-settings.json",
        Trust::Pi => "pi-trust.json",
    };
    crate::dirs::kuai_root().join("backups").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的一套路径：Windows 上是 `C:\…`，别的是 `/…`。
    fn path(parts: &[&str]) -> String {
        match cfg!(windows) {
            true => format!("C:\\{}", parts.join("\\")),
            false => format!("/{}", parts.join("/")),
        }
    }

    #[test]
    fn claude_往上找_找到仓库根为止() {
        let temp = std::env::temp_dir().join(format!("kuaid-trust-{}", std::process::id()));
        let repo = temp.join("repo");
        let deep = repo.join("src").join("a");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let walk = claude_walk(&native(&deep));
        assert_eq!(walk.len(), 3, "{walk:?}");
        assert_eq!(walk[2], claude_key(&native(&repo)));
        // 不在仓库里：一直到根目录
        let outside = temp.join("plain");
        std::fs::create_dir_all(&outside).unwrap();
        let walk = claude_walk(&native(&outside));
        assert_eq!(walk.len(), Path::new(&native(&outside)).ancestors().count());
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn claude_的信任不跟着_settings_里的配置目录() {
        // `--settings` 设的 CLAUDE_CONFIG_DIR 只换会话登记、记录的目录，信任仍在原来的 .claude.json
        let dir = path(&["kuai-settings-only"]);
        let settings = json!({"env": {"CLAUDE_CONFIG_DIR": dir}}).to_string();
        let store = Store::find(Program::CLAUDE, &format!("claude --settings '{settings}'"))
            .unwrap()
            .unwrap();
        assert!(!store.path.starts_with(&dir), "{}", store.path.display());
        let store = Store::find(Program::CLAUDE, &format!("CLAUDE_CONFIG_DIR={dir} claude"))
            .unwrap()
            .unwrap();
        assert_eq!(store.path, Path::new(&dir).join(".claude.json"));
    }

    #[test]
    fn claude_记成_projects_里的一项_原来的不动() {
        let dir = path(&["work", "app"]);
        let mut config = Config::Claude(json!({
            "numStartups": 3,
            "projects": { claude_key(&path(&["work", "other"])): { "hasTrustDialogAccepted": true, "lastCost": 1 } }
        }));
        assert!(!config.trusted(&dir));
        config.add(&dir);
        assert!(config.trusted(&dir));
        let Config::Claude(value) = &config else {
            unreachable!()
        };
        let project = &value["projects"][claude_key(&dir)];
        assert_eq!(project["hasTrustDialogAccepted"], json!(true));
        assert_eq!(project["allowedTools"], json!([]));
        // 键的先后不变：原来的在前，新加的在后
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["numStartups", "projects"]);
        assert!(config.remove(&dir));
        assert!(!config.trusted(&dir));
        assert!(config.trusted(&path(&["work", "other"])));
        assert!(!config.remove(&dir));
    }

    #[test]
    fn codex_加一个表_注释和别的设置照旧() {
        let dir = path(&["Work", "App"]);
        let text =
            "# 我的设置\nmodel = \"gpt-6.2-sol\"\n\n[projects.'/old']\ntrust_level = \"trusted\"\n";
        let mut config = Config::Toml(text.parse().unwrap());
        assert!(!config.trusted(&dir));
        config.add(&dir);
        assert!(config.trusted(&dir));
        let Config::Toml(doc) = &config else {
            unreachable!()
        };
        let out = doc.to_string();
        assert!(out.starts_with(text), "{out}");
        assert!(out.contains("trust_level = \"trusted\""));
        // Windows 上新写的是小写；大小写不同也认
        if cfg!(windows) {
            assert!(out.contains(r"'c:\work\app'"), "{out}");
            assert!(config.trusted(&path(&["work", "APP"])));
        }
        // 读回来一样
        let back = Config::Toml(out.parse().unwrap());
        assert!(back.trusted(&dir));
        assert!(config.remove(&dir));
        assert!(!config.trusted(&dir));
        let Config::Toml(doc) = &config else {
            unreachable!()
        };
        assert!(doc.to_string().starts_with(text));
    }

    #[test]
    fn codex_工作树看主仓库信任了没有() {
        let temp = std::env::temp_dir().join(format!("kuaid-trust-wt-{}", std::process::id()));
        let main = temp.join("app");
        let worktree = temp.join("app.worktrees").join("wt");
        std::fs::create_dir_all(main.join(".git").join("worktrees").join("wt")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        // git 写的是正斜杠的绝对路径
        let gitdir = main.join(".git").join("worktrees").join("wt");
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.to_string_lossy().replace('\\', "/")),
        )
        .unwrap();
        assert_eq!(main_repo(&native(&worktree)), Some(native(&main)));
        assert_eq!(main_repo(&native(&main)), None);
        let mut config = Config::Toml(toml_edit::DocumentMut::new());
        config.add(&native(&main));
        assert!(config.trusted(&native(&worktree)));
        // Claude Code 不看主仓库
        let mut claude = Config::Claude(json!({}));
        claude.add(&native(&main));
        assert!(!claude.trusted(&native(&worktree)));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn codex_原来标着不信任的改成信任() {
        let dir = path(&["w"]);
        let text = format!(
            "[projects.{}]\ntrust_level = \"untrusted\"\n",
            toml_edit::Key::new(codex_key(&dir)).display_repr()
        );
        let mut config = Config::Toml(text.parse().unwrap());
        assert!(!config.trusted(&dir));
        config.add(&dir);
        assert!(config.trusted(&dir));
        let Config::Toml(doc) = &config else {
            unreachable!()
        };
        assert_eq!(doc.to_string().matches("[projects.").count(), 1);
    }

    #[test]
    fn antigravity_只认这一个目录() {
        let dir = path(&["work", "app"]);
        let mut config =
            Config::Agy(json!({ "model": "x", "trustedWorkspaces": [path(&["work"])] }));
        // 上级目录信任了不算
        assert!(!config.trusted(&dir));
        config.add(&dir);
        assert!(config.trusted(&dir));
        assert!(config.remove(&dir));
        assert!(!config.trusted(&dir));
        let Config::Agy(value) = &config else {
            unreachable!()
        };
        assert_eq!(value["trustedWorkspaces"], json!([path(&["work"])]));
    }

    #[test]
    fn pi_最近的一条算数_没有文件的新建() {
        let (work, app) = (path(&["work"]), path(&["work", "app"]));
        let mut config = Config::Pi(Map::from_iter([(work, Value::Bool(true))]));
        assert!(config.trusted(&app), "上级信任了就算");
        let Config::Pi(map) = &mut config else {
            unreachable!()
        };
        map.insert(app.clone(), Value::Bool(false));
        assert!(!config.trusted(&app));
        config.add(&app);
        assert!(config.trusted(&app));
        assert!(config.remove(&app) && !config.remove(&app));

        let (temp, _) = temp_store("pi", "{}");
        let store = Store {
            kind: Trust::Pi,
            path: temp.join("trust.json"),
            backup: None,
        };
        assert_eq!(grant_in(&store, &temp).unwrap(), Granted::Added);
        assert_eq!(grant_in(&store, &temp).unwrap(), Granted::Already);
        let text = std::fs::read_to_string(&store.path).unwrap();
        let read: Map<String, Value> = serde_json::from_str(&text).unwrap();
        assert_eq!(read[&native(&std::fs::canonicalize(&temp).unwrap())], true);
        revoke_in(&store, &temp).unwrap();
        assert_eq!(std::fs::read_to_string(&store.path).unwrap().trim(), "{}");
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn 换文件_原来的存一份_读回来是新的() {
        let temp = std::env::temp_dir().join(format!("kuaid-trust-file-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let file = temp.join("settings.json");
        let saved = temp.join("backups").join("agy.json");
        std::fs::write(&file, "{}").unwrap();
        replace_file(&file, "{\n  \"a\": 1\n}", Some(&saved), None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\n  \"a\": 1\n}");
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "{}");
        // 临时文件不留（剩下的是文件和放备份的目录）
        let left: Vec<_> = std::fs::read_dir(&temp).unwrap().flatten().collect();
        assert_eq!(left.len(), 2);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn 路径统一成系统的写法() {
        if cfg!(windows) {
            assert_eq!(native(Path::new("C:/Users/x/")), r"C:\Users\x");
            assert_eq!(native(Path::new(r"\\?\C:\Users\x")), r"C:\Users\x");
            assert_eq!(native(Path::new("C:/")), r"C:\");
            assert_eq!(claude_key(r"C:\Users\x"), "C:/Users/x");
            assert_eq!(codex_key("C:/Users/X"), r"c:\users\x");
        } else {
            assert_eq!(native(Path::new("/home/x/")), "/home/x");
            assert_eq!(native(Path::new("/")), "/");
        }
    }

    #[test]
    fn 撤销只还原信任字段_整项有别的数据就留着() {
        let dir = path(&["work", "app"]);
        // 原来就有这一项、信任是 false、还有别的数据：授权改成 true，撤销只改回 false
        let mut config = Config::Claude(json!({
            "projects": { claude_key(&dir): { "hasTrustDialogAccepted": false, "lastCost": 1 } }
        }));
        config.add(&dir);
        assert!(config.trusted(&dir));
        assert!(config.remove(&dir));
        assert!(!config.trusted(&dir));
        let Config::Claude(value) = &config else {
            unreachable!()
        };
        assert_eq!(value["projects"][claude_key(&dir)]["lastCost"], json!(1));
        // Codex：项里还有别的设置，只去掉 trust_level
        let key = toml_edit::Key::new(codex_key(&dir))
            .display_repr()
            .to_string();
        let text = format!(
            "[projects.{key}]
trust_level = \"trusted\"
note = \"x\"
"
        );
        let mut config = Config::Toml(text.parse().unwrap());
        assert!(config.remove(&dir));
        let Config::Toml(doc) = &config else {
            unreachable!()
        };
        assert!(doc.to_string().contains("note = \"x\""));
        assert!(!doc.to_string().contains("trust_level"));
    }

    fn temp_store(name: &str, text: &str) -> (PathBuf, Store) {
        let temp = std::env::temp_dir().join(format!("kuaid-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let path = temp.join(".claude.json");
        std::fs::write(&path, text).unwrap();
        let store = Store {
            kind: Trust::Claude,
            path,
            backup: None,
        };
        (temp, store)
    }

    #[test]
    fn 几个线程同时授权_都落进文件_文件始终是完整的() {
        let (temp, store) = temp_store("threads", "{\"numStartups\": 1}");
        let store = std::sync::Arc::new(store);
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let store = store.clone();
                std::thread::spawn(move || {
                    let dir = PathBuf::from(path(&["work", &format!("app{n}")]));
                    assert_eq!(grant_in(&store, &dir).unwrap(), Granted::Added);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let text = std::fs::read_to_string(&store.path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["numStartups"], json!(1));
        for n in 0..8 {
            let key = claude_key(&path(&["work", &format!("app{n}")]));
            assert_eq!(
                value["projects"][key]["hasTrustDialogAccepted"],
                json!(true)
            );
        }
        // 临时文件不留
        let left: Vec<_> = std::fs::read_dir(&temp).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn 换上去之前文件被别人改了_不覆盖() {
        let (temp, store) = temp_store("stamp", "{}");
        let stamp = Stamp::of(&store.path);
        std::fs::write(&store.path, "{\"other\": 1234567}").unwrap();
        let err = replace_file(&store.path, "{\"a\":1}", None, Some(stamp)).unwrap_err();
        assert!(err.is::<Changed>());
        assert_eq!(
            std::fs::read_to_string(&store.path).unwrap(),
            "{\"other\": 1234567}"
        );
        let left: Vec<_> = std::fs::read_dir(&temp).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "临时文件要删掉");
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[cfg(unix)]
    #[test]
    fn 临时文件一开始就是_0600() {
        use std::os::unix::fs::PermissionsExt as _;
        let (temp, store) = temp_store("mode", "{}");
        std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o600)).unwrap();
        replace_file(&store.path, "{\"a\":1}", None, None).unwrap();
        let mode = std::fs::metadata(&store.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&temp);
    }
}
