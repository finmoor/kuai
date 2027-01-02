//! 会话的程序读哪几份指令、记忆在哪、连着哪些 MCP 服务（[`fr_core::about`]）。
//!
//! 只看文件，不运行程序：问程序（`claude mcp list`）会把每个 MCP 服务都带起来一份。各家放在哪：
//!
//! | | 指令 | MCP |
//! |---|---|---|
//! | Claude Code | `CLAUDE.md`、`CLAUDE.local.md`，配置目录的 `CLAUDE.md` | `.claude.json`、项目的 `.mcp.json` |
//! | Codex | `AGENTS.md`、`AGENTS.override.md`，配置目录的 `AGENTS.md` | `config.toml` 的 `[mcp_servers]` |
//! | OpenCode | `AGENTS.md`，配置目录的 `AGENTS.md` | `opencode.json(c)` 的 `mcp` |
//! | Antigravity CLI | `AGENTS.md`、`GEMINI.md`，`~/.gemini/GEMINI.md` | `~/.gemini/config/mcp_config.json` |
//! | pi | `AGENTS.md`，配置目录的 `AGENTS.md` | `.pi/mcp.json`、配置目录的 `mcp.json` |
//!
//! Claude Code 的 MCP 服务有几个工具照小 mod 说的（[`crate::mods`]）：插件、账号带来的服务不在配置文件里，也
//! 从那里知道。

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use fr_core::about::{About, Memories, Memory, MemoryPlace, Rule, Server};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_plugin::proto::Ctx;
use serde_json::Value;

use crate::dirs::shown;

/// 记忆文件的头在前这么多字节里
const HEAD: u64 = 8 * 1024;

/// 程序怎么起的，从哪个目录起的。
pub struct Seat {
    pub program: String,
    home: PathBuf,
    /// 程序的配置目录
    pub config: PathBuf,
    /// 配置目录是自己设的，不是默认的
    moved: bool,
    pub cwd: PathBuf,
    /// 会话所在的仓库（工作树）的根；不在仓库里就是 `cwd`
    root: PathBuf,
}

/// 程序自己的配置里写的一个 MCP 服务。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Own {
    pub name: String,
    pub path: PathBuf,
    /// 照原样（TOML 的转成 JSON）
    pub value: Value,
    pub off: bool,
    /// 在仓库里
    pub shared: bool,
}

/// 小 mod 说的：各个 MCP 服务有几个工具，记忆的索引在哪。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Told {
    pub tools: Option<Vec<(String, usize)>>,
    pub memory: Option<PathBuf>,
}

impl Seat {
    pub fn of(ctx: &Ctx) -> Seat {
        let home = match ctx.home.is_empty() {
            true => fr_core::dir::home(),
            false => ctx.home.clone(),
        };
        let home = PathBuf::from(home);
        let set = |var: &str| {
            let dir = ctx.env.get(var).filter(|dir| !dir.trim().is_empty())?;
            Some(match dir.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => PathBuf::from(dir),
            })
        };
        let (own, usual) = match ctx.program.as_str() {
            "claude" => (set("CLAUDE_CONFIG_DIR"), ".claude"),
            "codex" => (set("CODEX_HOME"), ".codex"),
            "pi" => (set("PI_CODING_AGENT_DIR"), ".pi/agent"),
            "agy" => (None, ".gemini"),
            "opencode" => (
                set("XDG_CONFIG_HOME").map(|dir| dir.join("opencode")),
                ".config/opencode",
            ),
            _ => (None, ""),
        };
        let cwd = PathBuf::from(&ctx.cwd);
        Seat {
            program: ctx.program.clone(),
            moved: own.is_some(),
            config: own.unwrap_or_else(|| home.join(usual)),
            home,
            root: (cwd.ancestors().find(|dir| dir.join(".git").exists()))
                .unwrap_or(&cwd)
                .to_path_buf(),
            cwd,
        }
    }

    /// 会话的目录现在在哪个 Git 分支上；不在分支上是空的。
    pub fn branch(&self) -> String {
        let git = self.root.join(".git");
        let dir = match std::fs::read_to_string(&git) {
            // 工作树、子仓库：写着真的在哪
            Ok(text) => match text.trim().strip_prefix("gitdir:") {
                Some(dir) => self.root.join(dir.trim()),
                None => return String::new(),
            },
            Err(_) => git,
        };
        let head = std::fs::read_to_string(dir.join("HEAD")).unwrap_or_default();
        (head.trim().strip_prefix("ref: refs/heads/"))
            .unwrap_or_default()
            .to_string()
    }

    pub fn config_dir(&self) -> PathBuf {
        self.config.clone()
    }

    pub fn about(&self, told: &Told) -> About {
        let memory = self.memory_dir(told).map(|dir| MemoryPlace {
            count: files_in(&dir).filter(|(name, _)| !is_index(name)).count(),
            dir: self.path(&dir),
        });
        About {
            rules: self.rules(),
            memory,
            servers: self.servers(told),
            reconnect: self.program == "claude" && told.tools.is_some(),
        }
    }

    fn path(&self, path: &Path) -> String {
        shown(&path.to_string_lossy())
    }

    /// 写给人看的：仓库里的写相对的，主目录里的写 `~/…`。
    fn brief(&self, path: &Path) -> String {
        if let Ok(rest) = path.strip_prefix(&self.root) {
            return self.path(rest);
        }
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", self.path(rest)),
            Err(_) => self.path(path),
        }
    }

    // ---------- 指令 ----------

    fn rules(&self) -> Vec<Rule> {
        // 每个范围：可能叫什么（照程序认的先后，都没有时建头一个）
        let (project, own, all): (&[&str], Option<(&str, &str)>, &str) = match &*self.program {
            "claude" => (
                &["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md"],
                Some(("own", "CLAUDE.local.md")),
                "CLAUDE.md",
            ),
            "codex" => (
                &["AGENTS.md"],
                Some(("override", "AGENTS.override.md")),
                "AGENTS.md",
            ),
            "opencode" | "pi" => (&["AGENTS.md", "CLAUDE.md"], None, "AGENTS.md"),
            "agy" => (&["AGENTS.md", "GEMINI.md"], None, "GEMINI.md"),
            _ => return Vec::new(),
        };
        // 从会话的目录往上到仓库的根，最近的那一份
        let near = |names: &[&str]| {
            let dirs = || (self.cwd.ancestors()).take_while(|dir| dir.starts_with(&self.root));
            dirs()
                .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
                .find(|path| path.is_file())
                .unwrap_or_else(|| self.root.join(names[0]))
        };
        let rule = |scope: &str, path: PathBuf| Rule {
            scope: scope.to_string(),
            exists: path.is_file(),
            dir: self.path(path.parent().unwrap_or(&path)),
            name: (path.file_name().unwrap_or_default())
                .to_string_lossy()
                .into(),
        };
        let mut rules = vec![rule("project", near(project))];
        if let Some((scope, name)) = own {
            rules.push(rule(scope, near(&[name])));
        }
        rules.push(rule("all", self.config.join(all)));
        rules
    }

    // ---------- 记忆 ----------

    /// Claude Code 的记忆在哪；还没有的是 None。
    fn memory_dir(&self, told: &Told) -> Option<PathBuf> {
        if self.program != "claude" {
            return None;
        }
        if let Some(dir) = told.memory.as_deref().and_then(Path::parent) {
            return Some(dir.to_path_buf());
        }
        // 几个工作树用同一份：照主仓库的目录起名
        let main = main_repo(&self.root).unwrap_or_else(|| self.root.clone());
        let name = fr_core::claude_code::project_dir(&main.to_string_lossy());
        let dir = self.config.join("projects").join(name).join("memory");
        dir.is_dir().then_some(dir)
    }

    pub fn memories(&self, told: &Told) -> Memories {
        let Some(dir) = self.memory_dir(told) else {
            return Memories::default();
        };
        let mut items: Vec<Memory> = files_in(&dir)
            .map(|(name, path)| {
                let mut head = Vec::new();
                if let Ok(file) = std::fs::File::open(&path) {
                    let _ =
                        std::io::Read::read_to_end(&mut std::io::Read::take(file, HEAD), &mut head);
                }
                let updated = (std::fs::metadata(&path)
                    .and_then(|meta| meta.modified())
                    .ok())
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |at| at.as_millis() as u64);
                Memory::read(&name, &String::from_utf8_lossy(&head), updated)
            })
            .collect();
        items.sort_by(|a, b| (a.index, b.updated, &a.file).cmp(&(b.index, a.updated, &b.file)));
        Memories {
            dir: self.path(&dir),
            items,
        }
    }

    /// 删一条，索引里指着它的那几行一起去掉。
    pub fn forget(&self, told: &Told, file: &str) -> Result<()> {
        let refuse = || ApiError::new(ErrorCode::BadRequest, tr("没有这条记忆"));
        let dir = self.memory_dir(told).ok_or_else(refuse)?;
        // 只认目录里列得出的，不许带路径；索引不是一条记忆
        let path = files_in(&dir)
            .find(|(name, _)| name == file && !is_index(name))
            .map(|(_, path)| path)
            .ok_or_else(refuse)?;
        std::fs::remove_file(path)?;
        let index = dir.join("MEMORY.md");
        if let Ok(text) = std::fs::read_to_string(&index) {
            let points = format!("]({file})");
            let kept: String = (text.split_inclusive('\n'))
                .filter(|line| !line.contains(&points))
                .collect();
            if kept != text {
                std::fs::write(&index, kept)?;
            }
        }
        Ok(())
    }

    // ---------- MCP ----------

    /// 程序自己配的：排在前面的先生效，同名的只留头一个。
    pub fn own(&self) -> Vec<Own> {
        let mut list: Vec<Own> = Vec::new();
        // `shared`：项目里的那份；主目录就是会话的目录时，它就是用户自己的
        let mut add = |name: &str, path: &Path, value: &Value, off: bool, shared: bool| {
            if !list.iter().any(|one| one.name == name) {
                list.push(Own {
                    name: name.to_string(),
                    path: path.to_path_buf(),
                    value: value.clone(),
                    off,
                    shared: shared && !path.starts_with(&self.config),
                });
            }
        };
        match &*self.program {
            "claude" => {
                let own = self.claude_file();
                let read = json(&own);
                let project = self.claude_project(&read);
                let listed = |key: &str, name: &str| {
                    (project[key].as_array().into_iter().flatten()).any(|one| one == name)
                };
                // 先后：这个目录自己的、仓库里共用的、所有项目的
                let off = |name: &str| listed("disabledMcpServers", name);
                for (name, one) in fields(&project["mcpServers"]) {
                    add(name, &own, one, off(name), false);
                }
                let shared = self.root.join(".mcp.json");
                for (name, one) in fields(&json(&shared)["mcpServers"]) {
                    let off = off(name) || listed("disabledMcpjsonServers", name);
                    add(name, &shared, one, off, true);
                }
                for (name, one) in fields(&read["mcpServers"]) {
                    add(name, &own, one, off(name), false);
                }
            }
            "codex" => {
                for (path, shared) in [
                    (self.root.join(".codex/config.toml"), true),
                    (self.config.join("config.toml"), false),
                ] {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let Ok(read) = text.parse::<toml_edit::DocumentMut>() else {
                        continue;
                    };
                    let servers = read.get("mcp_servers").and_then(|one| one.as_table_like());
                    for (name, one) in servers.iter().flat_map(|servers| servers.iter()) {
                        let on = one.get("enabled").and_then(|on| on.as_bool());
                        add(name, &path, &plain(one), on == Some(false), shared);
                    }
                }
            }
            "opencode" => {
                for (dir, shared) in [(&self.root, true), (&self.config, false)] {
                    for name in ["opencode.json", "opencode.jsonc"] {
                        let path = dir.join(name);
                        let read = json(&path);
                        // 2.x 在 `mcp.servers` 下，以前的直接在 `mcp` 下
                        let mcp = &read["mcp"];
                        let servers = match mcp["servers"].is_object() {
                            true => &mcp["servers"],
                            false => mcp,
                        };
                        for (name, one) in fields(servers).filter(|(_, one)| one.is_object()) {
                            let off = one["enabled"] == false || one["disabled"] == true;
                            add(name, &path, one, off, shared);
                        }
                    }
                }
            }
            "agy" => {
                let path = self.config.join("config/mcp_config.json");
                for (name, one) in fields(&json(&path)["mcpServers"]) {
                    // Kuai 写进去的不算它自己的
                    if !crate::mcp::ours(one) {
                        add(name, &path, one, one["disabled"] == true, false);
                    }
                }
            }
            "pi" => {
                for (path, shared) in [
                    (self.root.join(".pi/mcp.json"), true),
                    (self.config.join("mcp.json"), false),
                ] {
                    for (name, one) in fields(&json(&path)["mcpServers"]) {
                        let off = one["enabled"] == false || one["disabled"] == true;
                        add(name, &path, one, off, shared);
                    }
                }
            }
            _ => {}
        }
        list
    }

    /// Claude Code 记着各个目录的配置的那个文件。
    fn claude_file(&self) -> PathBuf {
        match self.moved {
            true => self.config.join(".claude.json"),
            false => self.home.join(".claude.json"),
        }
    }

    fn servers(&self, told: &Told) -> Vec<Server> {
        let own = self.own().into_iter();
        let mut list: Vec<Server> = own
            .map(|one| Server {
                from: self.brief(&one.path),
                name: one.name,
                off: one.off,
                ..Server::default()
            })
            .collect();
        // 有工具的是连上了；配置文件里没有的（插件、账号带来的）排在后面
        if let Some(tools) = &told.tools {
            for one in list.iter_mut().filter(|one| !one.off) {
                one.tools = Some(0);
            }
            for (name, count) in tools {
                match list.iter_mut().find(|one| one.name == *name) {
                    Some(one) => one.tools = Some(*count),
                    None => list.push(Server {
                        name: name.clone(),
                        tools: Some(*count),
                        ..Server::default()
                    }),
                }
            }
        }
        list
    }

    /// `.claude.json` 里这个目录的那一节：从会话的目录往上，最近的一节。
    fn claude_project<'a>(&self, read: &'a Value) -> &'a Value {
        let found = self.cwd.ancestors().find_map(|dir| {
            let dir = self.path(dir);
            (fields(&read["projects"]))
                .find(|(path, _)| fr_core::worktree::same_path(path, &dir))
                .map(|(_, one)| one)
        });
        found.unwrap_or(&Value::Null)
    }
}

/// 动别的目录里的文件以前（[`crate::folders`]），`program` 该看那里的哪个文件：它自己认的在前，别家的也算，没人告诉它就
/// 不会读。
pub(crate) fn rule_names(program: &str) -> &'static [&'static str] {
    match program {
        "claude" => &["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md"],
        "codex" => &[
            "AGENTS.override.md",
            "AGENTS.md",
            "CLAUDE.md",
            ".claude/CLAUDE.md",
        ],
        "agy" => &["AGENTS.md", "GEMINI.md", "CLAUDE.md", ".claude/CLAUDE.md"],
        _ => &["AGENTS.md", "CLAUDE.md", ".claude/CLAUDE.md"],
    }
}

/// 工作树的主仓库；不是工作树的是 None。
pub(crate) fn main_repo(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(".git")).ok()?;
    let dir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let dir = match dir.is_absolute() {
        true => dir,
        // 写的是相对路径的：去掉里面的 `..`，同一个目录只有一种写法
        false => (root.join(dir).components()).fold(PathBuf::new(), |mut made, part| {
            match part {
                std::path::Component::ParentDir => drop(made.pop()),
                part => made.push(part),
            }
            made
        }),
    };
    // `<主仓库>/.git/worktrees/<名字>`
    let git = dir
        .parent()
        .filter(|dir| dir.ends_with("worktrees"))?
        .parent()?;
    git.parent().map(Path::to_path_buf)
}

fn is_index(name: &str) -> bool {
    name.eq_ignore_ascii_case("MEMORY.md")
}

/// 目录里的 Markdown 文件。
fn files_in(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files.filter_map(|file| {
        let name = file.file_name().into_string().ok()?;
        let fits = name.to_ascii_lowercase().ends_with(".md") && !name.starts_with('.');
        (fits && file.path().is_file()).then(|| (name, file.path()))
    })
}

/// TOML 的一项 → JSON。
fn plain(item: &toml_edit::Item) -> Value {
    fn value(one: &toml_edit::Value) -> Value {
        use toml_edit::Value as T;
        match one {
            T::String(text) => text.value().as_str().into(),
            T::Integer(number) => (*number.value()).into(),
            T::Float(number) => (*number.value()).into(),
            T::Boolean(on) => (*on.value()).into(),
            T::Datetime(at) => at.value().to_string().into(),
            T::Array(list) => list.iter().map(value).collect(),
            T::InlineTable(table) => (table.iter())
                .map(|(name, one)| (name.to_string(), value(one)))
                .collect(),
        }
    }
    match item {
        toml_edit::Item::Value(one) => value(one),
        toml_edit::Item::Table(table) => (table.iter())
            .map(|(name, one)| (name.to_string(), plain(one)))
            .collect(),
        _ => Value::Null,
    }
}

fn fields(value: &Value) -> impl Iterator<Item = (&str, &Value)> {
    (value.as_object().into_iter().flatten()).map(|(name, one)| (name.as_str(), one))
}

/// 读一份 JSON（能带注释、多余的逗号）；没有、读不懂的是空的。
fn json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let text = text.trim_start_matches('\u{feff}');
    (serde_json::from_str(text))
        .or_else(|_| serde_json::from_str(&bare(text)))
        .unwrap_or(Value::Null)
}

/// 去掉注释和多余的逗号。
fn bare(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                out.push(c);
                out.extend(chars.next());
            }
            '"' => {
                quoted = !quoted;
                out.push(c);
            }
            '/' if !quoted && chars.peek() == Some(&'/') => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '/' if !quoted && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            '}' | ']' if !quoted => {
                let kept = out.trim_end().trim_end_matches(',').len();
                out.truncate(kept);
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
#[path = "about_tests.rs"]
mod tests;
