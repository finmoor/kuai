//! 一次启动带上哪些 MCP 服务、会话所在的项目，怎么带。[`crate::carry`] 拼命令时来问（[`Hub::carry`]）。
//!
//! 每次启动一个目录 `~/.kuai/launch/<编号>/`：
//!
//! - `ticket`：凭条，`kuai mcp run` 拿着它来要这次启动的服务，别的服务要不到。会话结束就作废。
//! - `made.json`：带了什么（[`Made`]）。常驻进程重启、升级以后照它接着认。
//! - 各家要的文件：`mcp.json`、`kuai.ts`……
//! - `project.md`：项目的说明（[`crate::folders`]）
//!
//! MCP 按目录登记在后台服务里的（OpenCode，`carry.sync`）：同一套配置、同一个目录的几个会话共用一个，凭条是给目录的。
//! 只认自己配置文件的（Antigravity）：文件里写的没有凭条，照终端找到这次启动的（`launch/at/<终端>`）。
//!
//! 项目有两样：别的目录用清单的 `dirs` 那个参数给，没有它程序改那里的文件要一次次问；说明怎么给见 [`Say`]。记的是
//! 启动时的样子，项目后来改了，重启会话后生效。
//!
//! 带不上不挡着启动：照原来的命令起，原因记在 [`Made::refused`]，右侧栏写给人看。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mcp::{self as api, Kind, Seat, SeatState};
use fr_core::memory;
use fr_core::program::{Hooks, Program};
use fr_core::protocol::ErrorCode;
use fr_core::tf;
use fr_plugin::manifest::{CarryMcp, McpFormat};
use fr_plugin::proto::{
    CarryAsk, CarryFile, CarryHow, CarryKind, CarryPlace, CarryPlan, CarryProject, CarryServer,
    CarrySync, Ctx, HostOwned, Inside,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Hub, Ready, gone, hub, own, refuse};
use crate::context;
use crate::folders::Bound;
use crate::native::carry::{Carrier, CarryBy};
use crate::sync::LockExt as _;

/// 启动了这么久（秒）还没有终端认领的不要了
const UNCLAIMED: u64 = 120;
/// 命令改完最长多少字符：再长的 cmd 一行放不下（上限 8191，Kuai 自己后面还要加几样）
pub(super) const LONGEST: usize = 6000;
/// 隔多久看一眼有没有登记没了的、该收拾的
const TICK: Duration = Duration::from_secs(3);
/// 后台服务没在运行：过这么久再说一遍
const AGAIN: [u64; 5] = [2, 4, 8, 15, 30];
/// 项目的说明写在启动目录的哪个文件里
const PROJECT: &str = "project.md";
/// 说明比这长（字节）就只给一句「去读这个文件」：Claude Code 的钩子最多收一万个字符，还要放背景资料
const NOTE_MAX: usize = 6000;

/// 一次启动。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Made {
    pub key: String,
    ticket: String,
    pub program: String,
    pub cwd: String,
    /// 用着它的终端
    pub terms: BTreeSet<String>,
    /// Unix 秒
    at: u64,
    /// 给了哪几个：编号、给程序看的名字
    pub servers: Vec<(String, String)>,
    /// 没带上的：名称、原因
    pub refused: Vec<(String, String)>,
    /// 那时清单里该给它的几个（带没带上都算）：编号、内容的摘要。和现在的不一样就是改过了
    had: BTreeMap<String, String>,
    /// 目录外面写的文件
    files: Vec<String>,
    /// 在运行环境里：给它听着一个套接字（[`super::boxed`]）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    boxed: bool,
    /// 按目录登记的：哪一套配置（环境变量）、登记什么
    shared: Option<BTreeMap<String, String>>,
    wired: Vec<CarryServer>,
    /// 会话开在哪个项目里
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Placed>,
    /// 项目的说明由它自己用工具去读
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    noted: bool,
}

/// 带上的项目。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placed {
    pub id: String,
    pub name: String,
    pub dirs: Vec<String>,
    pub note: String,
    /// 说明没带上：原因
    #[serde(skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// 项目的说明怎么给程序。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Say {
    /// 它的钩子来取（[`context::hooked`]）
    Hook,
    /// 插件的 `carry.apply`
    Apply,
    /// 收一个文件的参数
    Flag(String),
    /// 多带一个目录，里面有它认的规则文件
    Rules(String),
    /// 一个 MCP 工具（[`context::SERVICE`]），它干活以前自己去读
    Tool,
    /// 没有办法
    No,
}

impl Say {
    fn of(program: Program, carrier: &Carrier) -> Say {
        if program.term.hooks == Some(Hooks::Claude) {
            return Say::Hook;
        }
        match carrier.note.clone() {
            Some(note) if note.apply && carrier.by == CarryBy::Plugin => Say::Apply,
            Some(note) if !note.flag.is_empty() => Say::Flag(note.flag),
            Some(note) if !note.rules.is_empty() && !carrier.dirs.is_empty() => {
                Say::Rules(note.rules)
            }
            _ if carrier.by != CarryBy::No => Say::Tool,
            _ => Say::No,
        }
    }
}

/// 一句「去读这个文件」。最省的模型也照做，压缩以后也会重读；改了要重新试。
fn pointer(file: &str) -> String {
    format!(
        "This session works on a project that spans several folders. Before you read or change any \
         file, read {file} in full: it lists the folders and the rule files to read first for each. \
         After the conversation has been summarized, read it again."
    )
}

/// 凭条的内容。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Ticket {
    pub key: String,
    /// 测试实例的主目录（`FR_KUAID_HOME`）：有的程序不把环境变量给 MCP 服务
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home: String,
    /// 在运行环境里：连哪个套接字（[`super::boxed`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sock: String,
}

/// 命令改成什么样。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Carried {
    pub command: String,
    /// 起它以前设的变量
    pub env: Vec<(String, String)>,
    /// 哪次启动，等终端开出来认领（[`attach`]）；按终端来问的已经认了
    pub key: String,
}

/// 常驻进程记着的各次启动。
pub struct Launches {
    root: PathBuf,
    made: Mutex<HashMap<String, Made>>,
    /// 按目录登记过、没有会话用着了的：还没告诉后台服务
    closed: Mutex<Vec<Made>>,
    /// 一次只对一家后台服务说
    syncing: Mutex<()>,
}

impl Launches {
    pub fn load(root: &Path) -> Launches {
        let root = root.join("launch");
        let dirs = std::fs::read_dir(&root).into_iter().flatten().flatten();
        let made = dirs
            .filter_map(|dir| {
                let text = std::fs::read(dir.path().join("made.json")).ok()?;
                let made: Made = serde_json::from_slice(&text).ok()?;
                Some((made.key.clone(), made))
            })
            .collect();
        Launches {
            root,
            made: Mutex::new(made),
            closed: Mutex::default(),
            syncing: Mutex::default(),
        }
    }

    fn dir(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }

    #[cfg(test)]
    pub fn has(&self, term: &str) -> bool {
        (self.made.locked().values()).any(|made| made.terms.contains(term))
    }

    /// 终端 `term` 现在用着哪次启动，写给 `kuai mcp run` 看。
    fn point(&self, term: &str, key: &str) {
        let at = self.root.join("at");
        let _ = private_dir(&at);
        let _ = std::fs::write(at.join(term), key);
    }

    fn save(&self, made: &Made) {
        let file = self.dir(&made.key).join("made.json");
        if let Err(err) = crate::private::save(&file, Some(made)) {
            crate::daemon::log(&format!("{err:#}"));
        }
    }

    fn drop_one(&self, made: &Made) {
        for file in &made.files {
            let _ = std::fs::remove_file(file);
        }
        let _ = std::fs::remove_dir_all(self.dir(&made.key));
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// 写一个只有自己能读的文件。
pub(super) fn private_file(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(text.as_bytes())
}

/// 命令行里用正斜杠：各种 shell 都认，不用转义。
fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// `kuai` 在哪。
pub(super) fn entry() -> String {
    slashed(&crate::entry::path())
}

/// 管理页上的一家。没装、也没有插件会带的不列。
pub(super) fn seat(
    program: Program,
    carrier: &Carrier,
    there: bool,
    agreed: &BTreeSet<String>,
) -> Option<Seat> {
    let state = match (there, &carrier.by) {
        (false, CarryBy::No) => return None,
        (true, CarryBy::No) => SeatState::Unsupported,
        (false, _) => SeatState::Absent,
        (true, _) => SeatState::Ready,
    };
    let writes = match &carrier.by {
        CarryBy::Def(def) => def.file.clone(),
        _ => String::new(),
    };
    Some(Seat {
        id: program.id.to_string(),
        name: program.label().to_string(),
        state,
        writes,
        agreed: agreed.contains(program.id),
    })
}

/// 命令拆开：程序是第几个词，后面的参数要不要带（`claude update`、`codex login` 这些不开会话的不带）。
struct Words {
    spans: Vec<(usize, usize, String)>,
    program: usize,
}

impl Words {
    fn of(command: &str) -> Option<Words> {
        let spans = fr_core::task::word_spans(command);
        let (start, _) = fr_core::task::program_span(command)?;
        let program = spans.iter().position(|(from, ..)| *from == start)?;
        const TALKS: [&str; 7] = ["resume", "fork", "exec", "e", "run", "continue", "chat"];
        let first = spans.get(program + 1).map(|(_, _, word)| word.as_str());
        let opens = first.is_none_or(|word| {
            // 带空格的是提示词，带斜杠的是目录
            word.starts_with(['-', '.', '~'])
                || TALKS.contains(&word)
                || word.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '\\'))
        });
        opens.then_some(Words { spans, program })
    }

    fn argv(&self) -> Vec<String> {
        (self.spans[self.program..].iter())
            .map(|(_, _, word)| word.clone())
            .collect()
    }

    /// 去掉参数表里的第几个（`drop`），程序名后面接上 `insert`。
    fn edited(&self, command: &str, insert: &[String], drop: &[usize]) -> String {
        let end = self.spans[self.program].1;
        let head = &command[..end];
        let gone: Vec<bool> = (0..self.spans.len())
            .map(|at| at > self.program && drop.contains(&(at - self.program)))
            .collect();
        let rest = fr_core::task::drop_words(command, &self.spans, &gone);
        let rest = &rest[end..];
        let words: String = (insert.iter())
            .map(|word| format!(" {}", fr_core::task::shell_word(word)))
            .collect();
        format!("{head}{words}{rest}")
    }
}

/// 一个服务照清单写的格式写。
fn formatted(server: &CarryServer, format: McpFormat) -> Value {
    if server.kind == CarryKind::Stdio {
        let mut made = json!({ "command": server.command, "args": server.args });
        if !server.env.is_empty() {
            made["env"] = json!(server.env);
        }
        return made;
    }
    let mut made = Map::new();
    match format {
        McpFormat::Servers => {
            let kind = match server.kind {
                CarryKind::Sse => "sse",
                _ => "http",
            };
            made.insert("type".into(), kind.into());
            made.insert("url".into(), server.url.clone().into());
        }
        McpFormat::HttpUrl => drop(made.insert("httpUrl".into(), server.url.clone().into())),
        McpFormat::ServerUrl => drop(made.insert("serverUrl".into(), server.url.clone().into())),
    }
    if !server.headers.is_empty() {
        made.insert("headers".into(), json!(server.headers));
    }
    Value::Object(made)
}

/// 起会话的哪一种。
fn how(argv: &[String]) -> CarryHow {
    let has = |words: &[&str]| argv.iter().skip(1).any(|arg| words.contains(&arg.as_str()));
    match () {
        _ if has(&["exec", "run", "-p", "--print"]) => CarryHow::Run,
        _ if has(&[
            "resume",
            "--resume",
            "-r",
            "--continue",
            "--session",
            "--conversation",
        ]) =>
        {
            CarryHow::Resume
        }
        _ => CarryHow::Start,
    }
}

impl Hub {
    /// 在后台看着：登记没了的再登记，没有会话用着的收拾掉。
    pub fn start(self: &Arc<Self>) {
        let hub = Arc::downgrade(self);
        self.write_files();
        let boxed: Vec<(String, String)> = (self.launches.made.locked().values())
            .filter(|made| made.boxed)
            .map(|made| (made.key.clone(), made.ticket.clone()))
            .collect();
        for (key, ticket) in boxed {
            if let Err(err) = (self.around.boxed)(&self.launches.dir(&key), ticket) {
                crate::daemon::log(&format!("Could not listen for {key}: {err}"));
            }
        }
        let mut offers = self.offered();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(TICK);
                let Some(hub) = hub.upgrade() else { return };
                // 装了、停用了插件：只认自己配置文件的那几家跟着改
                let now = hub.offered();
                if now != offers {
                    offers = now;
                    hub.write_files();
                }
                for program in hub.native.take_carry_lost() {
                    hub.sync(&program);
                }
                hub.tidy_at(fr_core::store::now_ms() / 1000);
            }
        });
    }

    /// 插件现在给哪几个服务、有没有背景资料。
    fn offered(&self) -> (Vec<String>, bool) {
        let offers = self.native.mcp_offers().into_iter();
        let ids = offers.map(|one| format!("{}/{}", one.plugin, one.id));
        (ids.collect(), self.native.has_background())
    }

    /// 终端 `term` 里的程序带着哪几个服务（给程序看的名字）。
    pub fn carried(&self, term: &str) -> Vec<String> {
        let made = self.launches.made.locked();
        let mine = made.values().filter(|made| made.terms.contains(term));
        let names = mine.flat_map(|made| made.servers.iter().map(|(_, name)| name.clone()));
        names.collect()
    }

    /// 给插件看的清单（`host.mcp.list`）：能用的，没有地址和密钥。
    pub fn told(&self) -> Vec<HostOwned> {
        (self.all().into_iter().filter(Ready::usable))
            .map(|one| HostOwned {
                id: one.server.id,
                name: one.server.name,
                about: String::new(),
                plugin: one.offered.map_or(String::new(), |offered| offered.plugin),
                off: one.server.off.into_iter().collect(),
            })
            .collect()
    }

    /// 要在 `cwd` 里起的命令 `command`：带上该带的，改成什么样。不带、带不上的是 None，照原来的起。`bound`：会话开在
    /// 哪个项目里。
    pub fn carry(
        &self,
        command: &str,
        cwd: &str,
        term: Option<&str>,
        bound: Option<Bound>,
    ) -> Option<Carried> {
        let program = Program::of_command(command)?;
        let words = Words::of(command)?;
        let carrier = self.native.carrier(program.id);
        let say = Say::of(program, &carrier);
        let project = bound
            .filter(|_| say != Say::No || !carrier.dirs.is_empty())
            .map(|bound| Placed {
                id: bound.id,
                name: bound.name,
                dirs: bound.dirs,
                note: bound.note,
                why: match say {
                    Say::No => tr("此程序不支持").to_string(),
                    _ => String::new(),
                },
            });
        if carrier.by == CarryBy::No && project.is_none() {
            return None;
        }
        let ctx = Ctx {
            argv: words.argv(),
            ..self.ctx(program.id, command, cwd)
        };
        let syncs = self.native.carry_syncs(program.id);
        let begin = |by_dir: bool| {
            let mut made = self.begin(&ctx, by_dir)?;
            made.project = project.clone();
            made.noted = project.is_some() && say == Say::Tool;
            Some(made)
        };
        let mut made = begin(syncs)?;
        let mut servers = self.wanted(&ctx, &carrier, None, &mut made);
        let nothing = servers.is_empty() && made.refused.is_empty() && project.is_none();
        // 以前登记过的要去掉；别家没有要带的就不用写什么
        if nothing && !syncs {
            self.drop_new(&made, term);
            return None;
        }
        let ask = |made: &Made, mcp: Vec<CarryServer>| CarryAsk {
            how: how(&ctx.argv),
            ctx: ctx.clone(),
            conversation: None,
            dir: self.launches.dir(&made.key).to_string_lossy().into_owned(),
            runner: None,
            mcp,
            project: self.noted(made),
        };
        let mut asked = ask(&made, servers.clone());
        let mut plan = self.planned(&carrier, &asked, &mut made);
        // 按目录登记的是共用后台服务的那些会话的；单独起的、没问成的另记一次，不动它们的
        if syncs && !plan.as_ref().is_ok_and(|plan| plan.shared) && !nothing {
            self.drop_new(&made, None);
            let why = plan.err();
            made = begin(false)?;
            servers = self.wanted(&ctx, &carrier, None, &mut made);
            asked = ask(&made, servers);
            plan = match why {
                Some(why) => Err(why),
                None => self.planned(&carrier, &asked, &mut made),
            };
        }
        let ask = asked;
        let extra = placed(&carrier, &say, &ask, &mut made);
        let edited = |plan: &CarryPlan| {
            let insert = [&plan.insert[..], &extra[..]].concat();
            let edited = words.edited(command, &insert, &plan.drop);
            match edited.len() > LONGEST.max(command.len()) {
                true => Err(tr("命令过长").to_string()),
                false => Ok(edited),
            }
        };
        let plan = plan.and_then(|plan| edited(&plan).map(|edited| (plan, edited)));
        // 登记只有共用的后台服务要；单独起的没有要带的，照原来的起
        if nothing && !plan.as_ref().is_ok_and(|(plan, _)| plan.shared) {
            self.drop_new(&made, term);
            return None;
        }
        let (command, env) = match plan {
            Ok((plan, command)) => {
                self.leave(&mut made, &plan);
                if plan.shared {
                    made.shared = Some(ask.ctx.env.clone());
                    made.wired = ask.mcp;
                }
                (command, plan.env.into_iter().collect())
            }
            Err(why) => {
                crate::daemon::log(&format!(
                    "Could not pass MCP servers to {}: {why}",
                    program.id
                ));
                let names: Vec<String> = ask
                    .mcp
                    .iter()
                    .map(|one| self.title(&made, &one.name))
                    .collect();
                made.refused
                    .extend(names.into_iter().map(|name| (name, why.clone())));
                made.servers.clear();
                // 服务带不上，项目照带
                let alone = edited(&CarryPlan::default());
                let lost = match &alone {
                    Err(long) => Some(long),
                    Ok(_) => matches!(say, Say::Apply | Say::Tool).then_some(&why),
                };
                if let (Some(project), Some(why)) = (&mut made.project, lost) {
                    project.why = why.clone();
                }
                (alone.unwrap_or_else(|_| command.to_string()), Vec::new())
            }
        };
        let key = self.keep(made, term);
        if syncs {
            self.sync(program.id);
        }
        Some(Carried { command, env, key })
    }

    /// 运行环境里的：参数表 `ctx.argv` 改成什么样，另外设的变量、要带进去的目录。里面连不上常驻进程，要经 Kuai 的走
    /// 专用的套接字（[`super::boxed`]）；听不了的（Windows）不带。
    pub fn carry_boxed(&self, ctx: Ctx, key: &str) -> Option<(Vec<String>, Carried, String)> {
        let program = ctx.program.clone();
        let carrier = self.native.carrier(&program);
        if carrier.by == CarryBy::No {
            return None;
        }
        let mut made = self.begin(&ctx, false)?;
        let way = match self.meant(&program, &ctx.cwd, false).is_empty() {
            true => None,
            false => self.box_in(&mut made),
        };
        let servers = self.wanted(&ctx, &carrier, Some(way.as_deref()), &mut made);
        if servers.is_empty() && made.refused.is_empty() {
            self.launches.drop_one(&made);
            return None;
        }
        let dir = self.launches.dir(&made.key).to_string_lossy().into_owned();
        let ask = CarryAsk {
            how: how(&ctx.argv),
            conversation: None,
            dir: dir.clone(),
            runner: Some(Inside {
                key: key.to_string(),
                cwd: ctx.cwd.clone(),
            }),
            mcp: servers,
            // 里面没有别的目录
            project: None,
            ctx,
        };
        let mut argv = ask.ctx.argv.clone();
        let mut env = Vec::new();
        match self.planned(&carrier, &ask, &mut made) {
            Ok(plan) if !argv.is_empty() => {
                self.leave(&mut made, &plan);
                let rest: Vec<String> = (argv.drain(1..).enumerate())
                    .filter(|(at, _)| !plan.drop.contains(&(at + 1)))
                    .map(|(_, word)| word)
                    .collect();
                argv.extend(plan.insert);
                argv.extend(rest);
                env = plan.env.into_iter().collect();
            }
            Ok(_) => {}
            Err(why) => {
                crate::daemon::log(&format!("Could not pass MCP servers to {program}: {why}"))
            }
        }
        let key = self.keep(made, None);
        let carried = Carried {
            command: String::new(),
            env,
            key,
        };
        Some((argv, carried, dir))
    }

    /// 里面的程序怎么经 Kuai：放好 `kuai`、听着套接字，回 `kuai` 在哪。做不到的是 None。
    fn box_in(&self, made: &mut Made) -> Option<String> {
        let dir = self.launches.dir(&made.key);
        let ticket = Ticket {
            key: made.ticket.clone(),
            home: String::new(),
            sock: slashed(&dir.join(super::boxed::SOCK)),
        };
        let done = super::boxed::place(&dir)
            .and_then(|()| {
                let text = serde_json::to_string(&ticket)?;
                private_file(&dir.join("ticket"), &text)
            })
            .and_then(|()| (self.around.boxed)(&dir, made.ticket.clone()));
        match done {
            Ok(()) => {
                made.boxed = true;
                Some(slashed(&dir.join(super::boxed::KUAI)))
            }
            Err(err) if err.kind() == std::io::ErrorKind::Unsupported => None,
            Err(err) => {
                crate::daemon::log(&format!("Could not serve {}: {err}", dir.display()));
                None
            }
        }
    }

    /// 起 `program` 时给插件看的：在哪、哪套配置目录。
    pub(super) fn ctx(&self, program: &str, command: &str, cwd: &str) -> Ctx {
        Ctx {
            home: self.around.home.clone(),
            ..self.native.carry_ctx(program, command, cwd)
        }
    }

    /// 起头：目录、凭条。按目录登记的一直是同一个。
    fn begin(&self, ctx: &Ctx, by_dir: bool) -> Option<Made> {
        let fresh = || format!("t{}", &fr_core::askpass::random_token()[..12]);
        let key = match by_dir {
            false => fresh(),
            true => {
                use sha2::{Digest as _, Sha256};
                let place = json!([ctx.program, ctx.env, ctx.cwd]).to_string();
                let sum = Sha256::digest(place.as_bytes());
                let sum: String = sum[..6].iter().map(|byte| format!("{byte:02x}")).collect();
                format!("d{sum}")
            }
        };
        if let Some(old) = self.launches.made.locked().get(&key) {
            return Some(Made {
                servers: Vec::new(),
                refused: Vec::new(),
                wired: Vec::new(),
                project: None,
                noted: false,
                ..old.clone()
            });
        }
        let made = Made {
            ticket: secret_token()?,
            program: ctx.program.clone(),
            cwd: ctx.cwd.clone(),
            at: fr_core::store::now_ms() / 1000,
            key,
            ..Made::default()
        };
        let dir = self.launches.dir(&made.key);
        let ticket = Ticket {
            key: made.ticket.clone(),
            home: std::env::var("FR_KUAID_HOME").unwrap_or_default(),
            sock: String::new(),
        };
        let text = serde_json::to_string(&ticket).ok()?;
        let wrote = private_dir(&dir).and_then(|()| private_file(&dir.join("ticket"), &text));
        if let Err(err) = wrote {
            crate::daemon::log(&format!("Cannot write {}: {err}", dir.display()));
            return None;
        }
        Some(made)
    }

    /// 项目的说明写成文件，交给插件看的。
    fn noted(&self, made: &Made) -> Option<CarryProject> {
        let project = made.project.as_ref()?;
        let file = self.launches.dir(&made.key).join(PROJECT);
        if let Err(err) = private_file(&file, &project.note) {
            crate::daemon::log(&format!("Cannot write {}: {err}", file.display()));
        }
        Some(CarryProject {
            name: project.name.clone(),
            dirs: project.dirs.clone(),
            note: project.note.clone(),
            file: slashed(&file),
        })
    }

    /// 终端 `term` 里的会话带着哪个项目，说给它听的：太长的只说去读哪个文件。没带的是空的。
    pub fn project_note(&self, term: &str) -> String {
        let made = self.carried_in(term);
        made.map_or_else(String::new, |made| self.said(&made))
    }

    fn said(&self, made: &Made) -> String {
        match &made.project {
            Some(project) if project.note.len() > NOTE_MAX => {
                pointer(&slashed(&self.launches.dir(&made.key).join(PROJECT)))
            }
            Some(project) => project.note.clone(),
            None => String::new(),
        }
    }

    /// 清单里该给 `cwd` 里的 `program` 的几个。`noted`：项目的说明要它自己用工具去读。
    fn meant(&self, program: &str, cwd: &str, noted: bool) -> Vec<Ready> {
        let keys = self.projects.of(cwd).map(|project| project.all);
        let mut all: Vec<Ready> = (self.all().into_iter())
            .filter(Ready::usable)
            .filter(|one| one.server.applies(program, keys.as_deref()))
            .collect();
        let mut own = |id: &str, name: &str| {
            all.push(Ready {
                server: api::Server {
                    id: id.into(),
                    name: name.into(),
                    kind: Kind::Cmd {
                        command: entry(),
                        args: Vec::new(),
                    },
                    ..api::Server::default()
                },
                ..Ready::default()
            });
        };
        // Claude Code 自己会读写记忆的目录（[`crate::memory`]），别家用工具
        if program != "claude" && (self.around.memory)(Some(cwd), program) {
            own(memory::SERVICE, memory::WIRE);
        }
        // 背景资料由它的钩子给（[`crate::context`]）
        if program != "claude" && (noted || self.native.has_background()) {
            own(context::SERVICE, context::WIRE);
        }
        all
    }

    /// 各个的编号、内容的摘要：名称、连哪里、缺不缺密钥，程序自己的配置文件让不让写。
    fn stamps(&self, program: &str, all: &[Ready]) -> BTreeMap<String, String> {
        let agreed = self.kept.locked().get().agreed.contains(program);
        (all.iter())
            .map(|one| {
                let (name, missing) = (one.server.name.as_str(), &one.missing);
                let stamp = json!([super::digest_of_run(&one.server), name, missing, agreed]);
                (one.server.id.clone(), stamp.to_string())
            })
            .collect()
    }

    /// 给程序 `ctx.program` 在 `ctx.cwd` 里带哪些。`inside`：在运行环境里，里面的 `kuai` 在哪（没有的是 None）。
    fn wanted(
        &self,
        ctx: &Ctx,
        carrier: &Carrier,
        inside: Option<Option<&str>>,
        made: &mut Made,
    ) -> Vec<CarryServer> {
        // 只带得了目录的
        if carrier.by == CarryBy::No {
            return Vec::new();
        }
        let all = self.meant(&ctx.program, &ctx.cwd, made.noted);
        made.had = self.stamps(&ctx.program, &all);
        if all.is_empty() {
            return Vec::new();
        }
        let own = own::scan(&self.native, ctx);
        let names = api::wire_names(all.iter().map(|one| &one.server));
        let ticket = self.launches.dir(&made.key).join("ticket");
        let mut servers = Vec::new();
        for (one, name) in all.into_iter().zip(names) {
            // 它自己配了同名的，用它自己的
            if (own.iter()).any(|own| !own.off && api::same_name(own.name(), &name)) {
                continue;
            }
            let title = one.server.name.clone();
            if let Some(var) = one.missing.first() {
                let why = tf!("缺少密钥 {name}", name = var);
                made.refused.push((title, why));
                continue;
            }
            // 由 Kuai 登录着的由它代发；没登录过的给程序，让它自己登录
            let signed = self.signed(&one.server);
            if signed == Some(api::Signed::Expired) {
                made.refused.push((title, tr("登录已过期").into()));
                continue;
            }
            // Windows 上 `npx` 这些是 `.cmd`，有的程序起不了；设了代理的，有的程序不把代理变量传给它（Codex）
            let proxied = crate::proxy::current().is_some();
            let through = [memory::SERVICE, context::SERVICE].contains(&&*one.server.id)
                || signed.is_some()
                || one.server.guarded()
                || one.offered.is_some()
                || one.stay.is_some()
                || (one.server.is_cmd() && (cfg!(windows) || proxied));
            // 旧的 SSE 传输 Kuai 不代发
            let sse = matches!(one.server.kind, Kind::Url { sse: true, .. });
            if sse && (!carrier.sse || through) {
                made.refused.push((title, tr("不支持 SSE 传输").into()));
                continue;
            }
            let kuai = match inside {
                None => Some(entry()),
                Some(kuai) => kuai.map(str::to_string),
            };
            // 里面没有插件的目录
            let absent = inside.is_some() && one.offered.is_some() && one.server.is_cmd();
            if absent || (through && kuai.is_none()) {
                made.refused
                    .push((title, tr("在运行环境中无法使用").into()));
                continue;
            }
            let wired = match through {
                true => CarryServer {
                    name: name.clone(),
                    command: kuai.unwrap_or_default(),
                    args: ["mcp", "run", &one.server.id, "--ticket", &slashed(&ticket)]
                        .map(str::to_string)
                        .to_vec(),
                    ..CarryServer::default()
                },
                false => direct(&one, &name),
            };
            made.servers.push((one.server.id, name));
            servers.push(wired);
        }
        servers
    }

    /// 程序带不了的几个：记下原因，不算带上了。
    fn leave(&self, made: &mut Made, plan: &CarryPlan) {
        for one in &plan.refused {
            let title = self.title(made, &one.option);
            made.refused.push((title, one.said().to_string()));
            made.servers.retain(|(_, wired)| *wired != one.option);
        }
        if let (Some(project), Some(one)) = (&mut made.project, &plan.project) {
            project.why = one.said().to_string();
        }
    }

    /// 问怎么带，照着写文件。
    fn planned(
        &self,
        carrier: &Carrier,
        ask: &CarryAsk,
        made: &mut Made,
    ) -> Result<CarryPlan, String> {
        let plan = match &carrier.by {
            CarryBy::No => CarryPlan::default(),
            CarryBy::Plugin => self.native.carry_apply(&ask.ctx.program, ask)?,
            CarryBy::Def(def) => self.by_def(def, ask)?,
        };
        let failed =
            |file: &str, err: std::io::Error| tf!("无法写入 {path}：{err}", path = file, err = err);
        for file in &plan.files {
            let path = Path::new(&file.path);
            if !may_write(path, &ask.dir, &ask.ctx) {
                return Err(tf!("插件不能写入 {path}", path = file.path));
            }
            let dir = path.parent().unwrap_or(path);
            (std::fs::create_dir_all(dir))
                .and_then(|()| private_file(path, &file.text))
                .map_err(|err| failed(&file.path, err))?;
            if !path.starts_with(&ask.dir) {
                made.files.push(file.path.clone());
            }
        }
        Ok(plan)
    }

    /// 清单里写了一种参数、一个文件的。
    fn by_def(&self, def: &CarryMcp, ask: &CarryAsk) -> Result<CarryPlan, String> {
        // 文件早写好了（[`Hub::write_files`]），这里只是要不要
        if def.flag.is_empty() {
            let agreed = (self.kept.locked().get().agreed).contains(&ask.ctx.program);
            return match agreed {
                true => Ok(CarryPlan::default()),
                false => Err(tr("尚未允许写入其配置文件").into()),
            };
        }
        let given = |arg: &String| {
            (arg.strip_prefix(&def.flag))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
        };
        if ask.ctx.argv.iter().any(given) {
            return Err(tf!("命令已使用 {flag}", flag = def.flag));
        }
        if ask.mcp.is_empty() {
            return Ok(CarryPlan::default());
        }
        let servers: Map<String, Value> = (ask.mcp.iter())
            .map(|one| (one.name.clone(), formatted(one, def.format)))
            .collect();
        let at = match def.at.is_empty() {
            true => "mcpServers",
            false => &def.at,
        };
        let path = slashed(&Path::new(&ask.dir).join("mcp.json"));
        Ok(CarryPlan {
            // 写成一个词：这个参数能带好几个值，分开写会把后面的提示词也吞掉
            insert: vec![format!("{}={path}", def.flag)],
            files: vec![CarryFile {
                path,
                text: json!({ at: servers }).to_string(),
            }],
            ..CarryPlan::default()
        })
    }

    /// 没带上的写成给人看的名称。
    fn title(&self, made: &Made, name: &str) -> String {
        if name == memory::WIRE {
            return tr("项目记忆").to_string();
        }
        if name == context::WIRE {
            return tr("背景资料").to_string();
        }
        let id = (made.servers.iter()).find(|(_, wired)| wired == name);
        let title = id.and_then(|(id, _)| {
            (self.all().into_iter())
                .find(|one| one.server.id == *id)
                .map(|one| one.server.name)
        });
        title.unwrap_or_else(|| name.to_string())
    }

    /// 记下来；`term` 是这次启动的终端，还没开出来的等 [`attach`]。
    fn keep(&self, mut made: Made, term: Option<&str>) -> String {
        let key = made.key.clone();
        if let Some(term) = term {
            made.terms.insert(term.to_string());
            self.launches.point(term, &key);
        }
        {
            let mut all = self.launches.made.locked();
            self.launches.save(&made);
            all.insert(key.clone(), made);
        }
        if let Some(term) = term {
            self.quit(term, &key);
        }
        key
    }

    /// 这次什么也不用带：刚起头的收拾掉（早就在用的留着），终端 `term` 里没有带着的了。
    fn drop_new(&self, made: &Made, term: Option<&str>) {
        if !self.launches.made.locked().contains_key(&made.key) {
            self.launches.drop_one(made);
        }
        if let Some(term) = term {
            self.quit(term, "");
            let _ = std::fs::remove_file(self.launches.root.join("at").join(term));
        }
    }

    /// 终端 `term` 里除了 `now` 都是以前启动的，那个程序已经退出了。
    fn quit(&self, term: &str, now: &str) {
        let lost = {
            let mut all = self.launches.made.locked();
            let mut old = Vec::new();
            for one in all.values_mut().filter(|one| one.key != now) {
                match one.terms.remove(term) {
                    true if one.terms.is_empty() => old.push(one.key.clone()),
                    true => self.launches.save(one),
                    false => {}
                }
            }
            self.over(&mut all, old)
        };
        for program in lost {
            self.sync(&program);
        }
    }

    /// 没有终端用着的几个收拾掉；回要重新对一遍的几家后台服务。
    fn over(&self, all: &mut HashMap<String, Made>, keys: Vec<String>) -> BTreeSet<String> {
        let mut lost = BTreeSet::new();
        for key in keys {
            let Some(made) = all.remove(&key) else {
                continue;
            };
            self.launches.drop_one(&made);
            if made.shared.is_some() {
                lost.insert(made.program.clone());
                self.launches.closed.locked().push(made);
            }
        }
        lost
    }

    fn attach(&self, key: &str, term: &str) {
        let mut all = self.launches.made.locked();
        if let Some(made) = all.get_mut(key) {
            made.terms.insert(term.to_string());
            self.launches.save(made);
            self.launches.point(term, key);
        }
    }

    /// 终端都关了的收拾掉。
    pub(super) fn tidy_at(&self, now: u64) {
        let lost = {
            let mut all = self.launches.made.locked();
            let mut over = Vec::new();
            for made in all.values_mut() {
                let had = made.terms.len();
                made.terms.retain(|term| (self.around.alive)(term));
                let waited = had > 0 || now.saturating_sub(made.at) > UNCLAIMED;
                if made.terms.is_empty() && waited {
                    over.push(made.key.clone());
                } else if made.terms.len() != had {
                    self.launches.save(made);
                }
            }
            self.over(&mut all, over)
        };
        for program in lost {
            self.sync(&program);
        }
        let at = std::fs::read_dir(self.launches.root.join("at"));
        for file in at.into_iter().flatten().flatten() {
            let term = file.file_name().to_string_lossy().into_owned();
            if !(self.around.alive)(&term) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }

    /// 告诉 `program` 的后台服务各个目录现在该有哪些。头一遍在这里说，服务没在运行的过一会儿另起线程再说。
    fn sync(&self, program: &str) {
        if self.sync_once(program) {
            return;
        }
        let program = program.to_string();
        std::thread::spawn(move || {
            for wait in AGAIN {
                std::thread::sleep(Duration::from_secs(wait));
                if hub().is_none_or(|hub| hub.sync_once(&program)) {
                    return;
                }
            }
        });
    }

    /// 说一遍；服务没在运行、没问成的是 false。
    fn sync_once(&self, program: &str) -> bool {
        let _one = self.launches.syncing.locked();
        let made: Vec<Made> = (self.launches.made.locked().values())
            .filter(|made| made.program == program && made.shared.is_some())
            .cloned()
            .collect();
        // 登记过的名字都记着：没有会话用着了也要去掉
        let wired: BTreeSet<String> = (made.iter())
            .flat_map(|made| made.wired.iter().map(|one| one.name.clone()))
            .collect();
        let ours = {
            let mut kept = self.kept.locked();
            if !wired.is_subset(&kept.get().wired) {
                kept.apply(|kept| kept.wired.extend(wired));
            }
            kept.get().wired.iter().cloned().collect::<Vec<_>>()
        };
        if ours.is_empty() {
            return true;
        }
        let mut groups: BTreeMap<BTreeMap<String, String>, Vec<CarryPlace>> = BTreeMap::new();
        // 默认的那套：最后一个会话关了也要说
        groups.entry(BTreeMap::new()).or_default();
        let mut used: BTreeSet<(BTreeMap<String, String>, String)> = BTreeSet::new();
        for one in &made {
            let env = one.shared.clone().unwrap_or_default();
            used.insert((env.clone(), one.cwd.clone()));
            groups.entry(env).or_default().push(CarryPlace {
                cwd: one.cwd.clone(),
                mcp: one.wired.clone(),
            });
        }
        // 没人用了的目录也写上，空着：插件重新启动过，不记得在那里登记过
        let closed: Vec<Made> = {
            let mut closed = self.launches.closed.locked();
            closed
                .extract_if(.., |one| one.program == program)
                .collect()
        };
        for one in closed {
            let place = (one.shared.unwrap_or_default(), one.cwd);
            if used.insert(place.clone()) {
                groups.entry(place.0).or_default().push(CarryPlace {
                    cwd: place.1,
                    mcp: Vec::new(),
                });
            }
        }
        let mut done = true;
        for (env, places) in groups {
            let used = places.iter().any(|one| !one.mcp.is_empty());
            let ask = CarrySync {
                ctx: Ctx {
                    env,
                    ..self.ctx(program, "", "")
                },
                places,
                ours: ours.clone(),
            };
            match self.native.carry_sync(program, &ask) {
                Ok(synced) => {
                    done &= !(synced.away && used);
                    for one in synced.refused {
                        crate::daemon::log(&format!(
                            "{program} did not take MCP server {}: {}",
                            one.option, one.why
                        ));
                    }
                }
                Err(why) => {
                    crate::daemon::log(&format!("Could not register MCP servers: {why}"));
                    done &= !used;
                }
            }
        }
        done
    }

    pub(super) fn carried_in(&self, term: &str) -> Option<Made> {
        let all = self.launches.made.locked();
        all.values().find(|made| made.terms.contains(term)).cloned()
    }

    /// 终端 `term` 里的程序实际带上了哪些、没带上哪些，写进右侧栏的 `list`：程序说得出有几个工具的已经在里面。
    /// 清单后来改过的标出来；没经 Kuai 起的（在终端里敲的 `program`）一个也没带，重新启动就带上。
    pub fn show(
        &self,
        term: &str,
        program: &str,
        cwd: &str,
        list: &mut Vec<fr_core::about::Server>,
    ) {
        use fr_core::about::Server;
        if self.native.carrier(program).by == CarryBy::No {
            return;
        }
        let made = self.carried_in(term);
        let place = made.as_ref().map_or(cwd, |made| made.cwd.as_str());
        let noted = made.as_ref().is_some_and(|made| made.noted);
        let now = self.meant(program, place, noted);
        let fresh = self.stamps(program, &now);
        let made = made.unwrap_or_default();
        let late = |id: &str| made.had.get(id) != fresh.get(id);
        for (id, name) in &made.servers {
            let at = list.iter().position(|one| api::same_name(&one.name, name));
            let at = at.unwrap_or_else(|| {
                list.push(Server {
                    name: name.clone(),
                    ..Server::default()
                });
                list.len() - 1
            });
            (list[at].kuai, list[at].late) = (true, late(id));
        }
        for (name, why) in &made.refused {
            // 补上了密钥、去掉了的：原因已经过时
            let one = now.iter().find(|one| one.server.name == *name);
            let late = one.is_none_or(|one| late(&one.server.id));
            list.push(Server {
                name: name.clone(),
                kuai: true,
                why: match late {
                    true => tr("重启会话后生效").into(),
                    false => why.clone(),
                },
                late,
                ..Server::default()
            });
        }
        for one in now
            .iter()
            .filter(|one| !made.had.contains_key(&one.server.id))
        {
            // 它自己配着同名的，重启了也用它自己的
            let name = api::wire_name(&one.server);
            if !list.iter().any(|own| api::same_name(&own.name, &name)) {
                list.push(Server {
                    name: one.server.name.clone(),
                    kuai: true,
                    why: tr("重启会话后生效").into(),
                    late: true,
                    ..Server::default()
                });
            }
        }
    }

    /// 会话里的 AI 用记忆的工具：凭条说得出是哪家、在哪。
    pub fn remember(&self, ask: &memory::Tool) -> Result<memory::Told> {
        let made = self.launches.made.locked();
        let made = (made.values())
            .find(|made| !made.ticket.is_empty() && made.ticket == ask.ticket)
            .cloned();
        let made = made.ok_or_else(gone)?;
        let (program, cwd) = (&made.program, &made.cwd);
        let note = || match made.noted {
            true => self.said(&made),
            false => String::new(),
        };
        if let Some(told) = context::told(&self.native, program, cwd, ask, note) {
            return Ok(told);
        }
        let here = crate::memory::here().ok_or_else(gone)?;
        Ok(here.tool(program, cwd, &ask.name, &ask.args))
    }

    /// 凭条要的那个服务，变量代好了。`spent`：刚用过、服务器不认的令牌。
    pub fn open(&self, ask: &api::Open, spent: Option<&str>) -> Result<api::Opened> {
        let allowed = (self.launches.made.locked().values()).any(|made| {
            !made.ticket.is_empty()
                && made.ticket == ask.ticket
                && made.servers.iter().any(|(id, _)| *id == ask.id)
        });
        if !allowed {
            return Err(gone());
        }
        let one = (self.all().into_iter())
            .find(|one| one.server.id == ask.id && one.usable())
            .ok_or_else(gone)?;
        self.resolve(&one, spent)
            .map_err(|why| refuse(ErrorCode::Failed, why))
    }
}

/// 项目要加的参数：别的目录，和清单里写了怎么给的说明。给不了的记下原因。
fn placed(carrier: &Carrier, say: &Say, ask: &CarryAsk, made: &mut Made) -> Vec<String> {
    let (Some(project), Some(kept)) = (&ask.project, &mut made.project) else {
        return Vec::new();
    };
    let mut words = Vec::new();
    let mut dirs = match carrier.dirs.is_empty() {
        true => Vec::new(),
        false => project.dirs.clone(),
    };
    match say {
        Say::Flag(flag) => {
            let given = |arg: &String| {
                (arg.strip_prefix(flag))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
            };
            match ask.ctx.argv.iter().any(given) {
                true => kept.why = tf!("命令已使用 {flag}", flag = flag),
                false => words.extend([flag.clone(), project.file.clone()]),
            }
        }
        Say::Rules(name) => {
            let dir = Path::new(&ask.dir).join("project");
            let wrote = private_dir(&dir)
                .and_then(|()| private_file(&dir.join(name), &project.note))
                .map_err(|err| tf!("无法写入 {path}：{err}", path = dir.display(), err = err));
            match wrote {
                Ok(()) => dirs.push(slashed(&dir)),
                Err(why) => kept.why = why,
            }
        }
        _ => {}
    }
    // 写成一个词：有的这个参数能带好几个值，分开写会把后面的提示词也吞掉
    words.extend(dirs.iter().map(|dir| format!("{}={dir}", carrier.dirs)));
    words
}

/// 32 字节。
pub(super) fn secret_token() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 没有密钥的照原样给程序。
fn direct(one: &Ready, name: &str) -> CarryServer {
    let vars: BTreeMap<String, String> = (one.server.vars.iter())
        .map(|var| (var.name.clone(), format!("{}{}", var.prefix, var.value)))
        .collect();
    match &one.server.kind {
        Kind::Cmd { command, args } => CarryServer {
            name: name.to_string(),
            command: command.clone(),
            args: args.clone(),
            env: vars,
            ..CarryServer::default()
        },
        Kind::Url { url, sse } => CarryServer {
            name: name.to_string(),
            kind: match sse {
                true => CarryKind::Sse,
                false => CarryKind::Http,
            },
            url: url.clone(),
            headers: vars,
            ..CarryServer::default()
        },
    }
}

/// 插件要写的文件只能在这次启动的目录里，或者配置目录里名字以 `kuai-` 开头的。
fn may_write(path: &Path, dir: &str, ctx: &Ctx) -> bool {
    let climbs = |part: std::path::Component| part == std::path::Component::ParentDir;
    if !path.is_absolute() || path.components().any(climbs) {
        return false;
    }
    let named = (path.file_name()).is_some_and(|name| name.to_string_lossy().starts_with("kuai-"));
    let config = crate::about::Seat::of(ctx).config_dir();
    path.starts_with(dir) || named && path.parent() == Some(&*config)
}

/// 终端 `term` 认领 `key` 这次启动（直接运行、放进运行环境的：起的时候还没有终端）。
pub fn attach(key: &str, term: &str) {
    if let Some(hub) = hub().filter(|_| !key.is_empty()) {
        hub.attach(key, term);
    }
}

/// 凭条在哪：给了的照给的，没给的照终端找（只认自己配置文件的程序）。
pub(super) fn ticket(given: Option<&Path>) -> Option<Ticket> {
    let file = match given {
        Some(file) => file.to_path_buf(),
        None => {
            let term = std::env::var("KUAI_TERM").ok()?;
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
            if term.is_empty() || !term.chars().all(plain) {
                return None;
            }
            let root = crate::dirs::kuai_root().join("launch");
            let key = std::fs::read_to_string(root.join("at").join(term)).ok()?;
            root.join(key.trim()).join("ticket")
        }
    };
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Kuai 写进配置文件的一条（[`super::owned`]）：没有凭条，照终端找。
pub(super) fn pinned(id: &str) -> Value {
    json!({ "command": entry(), "args": ["mcp", "run", id] })
}

/// 写进配置文件时叫什么：不看范围，`kuai mcp run` 照这次启动给不给。
pub(super) fn pinned_name(one: &Ready) -> String {
    api::wire_name(&one.server)
}
