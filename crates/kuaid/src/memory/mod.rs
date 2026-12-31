//! 项目记忆（[`fr_core::memory`]，`memory.*`）：一个项目一份，由 Kuai 启动的各家 AI 程序共用。
//!
//! - 一条一个文件，在 `~/.kuai/memory/<编号>/notes/`；归档没有、置顶没有在 `state.json`；开没开、导入过什么在
//!   `~/.kuai/memory.json`（[`Kept`]）。**只有这里写正本**，一次只改一处（[`Memory::work`]）。
//! - Claude Code 用它自己的文件工具写，拦不住：给它单独一份，对齐见 [`claude`]。别家经 `kuai mcp run`
//!   （[`serve`]）用五个工具，凭条决定是哪个项目、谁写的。
//! - 会话里的 AI 能新增、修改、归档；开关、删除只能人来。
//! - 整理见 [`tidy`]，几台主机间同步见 [`sync`]。

mod claude;
mod plugin;
pub mod serve;
mod sync;
pub mod talks;
mod tidy;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Result;
use fr_core::i18n::{self, tr};
use fr_core::memory::{self as api, *};
use fr_core::project::{self, Project};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mcp::Projects;
use crate::private::{self, Stored};
use crate::sync::LockExt as _;

/// 隔多久看一次 Claude Code 那份
const TICK: Duration = Duration::from_secs(5);
/// 写了以后静了这么久才收
const QUIET: Duration = Duration::from_secs(5);

/// 存盘的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    projects: Vec<One>,
    setup: Setup,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct One {
    /// 目录名
    id: String,
    key: String,
    /// 以前的键：没有远端时开的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    was: Vec<String>,
    name: String,
    /// 在这台主机上的主仓库；别处同步来的空着
    dir: String,
    on: bool,
    /// 开过
    opened: bool,
    /// Claude Code 自己目录里的文件，导入过的、选了不导的
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    took: BTreeMap<String, Took>,
    /// 各个会话整理到第几轮、那时它最近一次写是什么时候（Unix 毫秒）
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    marks: BTreeMap<String, (usize, u64)>,
    tidied: u64,
    /// 上次整理改了几处，人还没看过
    news: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    trouble: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Took {
    /// 当时的内容
    hash: String,
    /// 导成了哪一条；选了不导的空着
    name: String,
    rev: String,
}

/// 各条的状态。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    archived: BTreeSet<String>,
    pinned: BTreeSet<String>,
    /// 两边都改了、另存的
    clash: BTreeSet<String>,
}

/// 要问别处的。
pub struct Around {
    pub machine: String,
    /// 仓库清单里的目录
    pub repos: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    /// Claude Code 的各套配置目录
    pub claude: Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>,
    /// 变了：同步给别的主机、各家的配置文件跟着改
    pub changed: Box<dyn Fn() + Send + Sync>,
    pub talks: Box<dyn tidy::Talks>,
    /// 要先同意写入配置文件才用得上记忆的程序
    pub pending: Box<dyn Fn() -> Vec<fr_core::mcp::Seat> + Send + Sync>,
}

pub struct Memory {
    root: PathBuf,
    kept: Mutex<Stored<Kept>>,
    /// 改正本时拿着
    work: Mutex<()>,
    projects: Projects,
    around: Around,
    tidying: tidy::Tidying,
    /// 变过几次
    version: AtomicU64,
}

static HERE: OnceLock<Arc<Memory>> = OnceLock::new();

/// 常驻进程里只有一份；命令行、单元测试里没有。
pub fn here() -> Option<&'static Arc<Memory>> {
    HERE.get()
}

pub fn start(memory: Arc<Memory>) {
    let watch = Arc::downgrade(&memory);
    tidy::start(&memory);
    let _ = HERE.set(memory);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(TICK);
            let Some(memory) = watch.upgrade() else {
                return;
            };
            memory.watch();
        }
    });
}

/// `memory.*`（不含 [`method::TOOL`]）。`by`：会话里的哪家 AI 在问，人来问的是 None。
pub fn answer(method: &str, params: Value, by: Option<&str>) -> Result<Value> {
    let memory = here().ok_or_else(|| refuse(ErrorCode::Unsupported, tr("不支持的方法")))?;
    if method == api::method::TIDY {
        memory.launch(read(params)?, false, false)?;
        return Ok(serde_json::to_value(memory.shelf())?);
    }
    memory.request(method, params, by)
}

/// [`method::TOOL`]。
pub fn told(params: Value) -> Result<Value> {
    let hub = crate::mcp::hub().ok_or_else(gone)?;
    Ok(serde_json::to_value(hub.remember(&read(params)?)?)?)
}

pub(crate) fn refuse(code: ErrorCode, message: impl Into<String>) -> anyhow::Error {
    ApiError::new(code, message.into()).into()
}

fn gone() -> anyhow::Error {
    refuse(ErrorCode::NotFound, tr("没有这条记忆"))
}

fn now() -> u64 {
    fr_core::store::now_ms() / 1000
}

fn read<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
    serde_json::from_value(params)
        .map_err(|err| refuse(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)))
}

/// 目录里的各条：文件名（不带 `.md`）、正文、改动的时候。链接、太大的不看。
fn files(dir: &Path) -> Vec<(String, String, u64)> {
    let mut made: Vec<(String, String, u64)> = (std::fs::read_dir(dir).into_iter().flatten())
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".md")?.to_string();
            let meta = entry.path().symlink_metadata().ok()?;
            if !meta.is_file() || meta.len() > 256 << 10 || stem.eq_ignore_ascii_case("memory") {
                return None;
            }
            let bytes = std::fs::read(entry.path()).ok()?;
            let at = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((
                stem,
                String::from_utf8_lossy(&bytes).into_owned(),
                at.as_secs(),
            ))
        })
        .collect();
    made.sort();
    made
}

/// 先写旁边再换过去：断电时不留半个。
fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let near = path.with_extension("tmp");
    std::fs::write(&near, text)?;
    std::fs::rename(&near, path)?;
    Ok(())
}

/// 截到 `most` 个字。
fn short(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.chars().count() > most {
        true => text.chars().take(most - 1).collect::<String>() + "…",
        false => text,
    }
}

/// 别处写的（Claude Code 的文件）补齐成能存的一条：没有说明的取正文头一行，太长的说明截短、全文留在正文里。
fn mended(mut note: Note, at: u64) -> Note {
    if note.name.is_empty() {
        let sum = fr_core::mcp::digest_of(&format!("{}{}", note.title, note.text));
        note.name = format!("note-{}", &sum[..8]);
    }
    if note.about.trim().is_empty() {
        let first = note.text.lines().find(|line| !line.trim().is_empty());
        note.about = first
            .unwrap_or(&note.name)
            .trim_start_matches('#')
            .trim()
            .to_string();
    }
    if note.about.chars().count() > ABOUT_MOST {
        note.text = format!("{}\n\n{}", note.about, note.text);
        note.about = short(&note.about, ABOUT_MOST);
    }
    if note.text.trim().is_empty() {
        note.text = note.about.clone();
    }
    while note.text.len() > TEXT_MOST {
        let mut cut = TEXT_MOST;
        while !note.text.is_char_boundary(cut) {
            cut -= 1;
        }
        note.text.truncate(cut);
    }
    if note.by.is_empty() {
        note.by = "claude".into();
    }
    if note.at == 0 {
        note.at = at;
    }
    note
}

/// 一个项目现在的样子。
struct Whole {
    notes: Vec<Note>,
    state: State,
}

impl Whole {
    fn live(&self) -> Vec<Note> {
        (self.notes.iter())
            .filter(|note| !self.state.archived.contains(&note.name))
            .cloned()
            .collect()
    }

    fn get(&self, name: &str) -> Option<&Note> {
        self.notes.iter().find(|note| note.name == name)
    }

    /// 索引的正文、放进去的几条的名称、没放进去几条。
    fn index(&self) -> (String, BTreeSet<String>, usize) {
        let live = self.live();
        let (picked, rest) = pick(&live, &self.state.pinned);
        let text = index(&live, &picked, rest.len(), i18n::lang());
        let names = picked.iter().map(|at| live[*at].name.clone()).collect();
        (text, names, rest.len())
    }

    /// 没有人用的名字：`name`、`name-2`……
    fn free(&self, name: &str) -> String {
        let name = &name[..name.len().min(60)];
        (1..)
            .map(|nth| match nth {
                1 => name.to_string(),
                nth => format!("{name}-{nth}"),
            })
            .find(|name| self.get(name).is_none())
            .unwrap_or_default()
    }
}

impl Memory {
    /// `root`：kuaid 的主目录。
    pub fn load(root: &Path, around: Around) -> Memory {
        Memory {
            root: root.join("memory"),
            kept: Mutex::new(Stored::open(root.join("memory.json"))),
            work: Mutex::default(),
            projects: Projects::default(),
            around,
            tidying: tidy::Tidying::default(),
            version: AtomicU64::default(),
        }
    }

    fn dir(&self, one: &One) -> PathBuf {
        self.root.join(&one.id)
    }

    fn note_file(&self, one: &One, name: &str) -> PathBuf {
        self.dir(one).join("notes").join(format!("{name}.md"))
    }

    fn whole(&self, one: &One) -> Whole {
        let notes = (files(&self.dir(one).join("notes")).into_iter())
            .map(|(stem, text, at)| {
                let mut note = Note::read(&stem, &text);
                if note.at == 0 {
                    note.at = at;
                }
                note
            })
            .filter(|note| is_name(&note.name))
            .collect();
        Whole {
            notes,
            state: private::load(&self.dir(one).join("state.json")),
        }
    }

    fn keep_state(&self, one: &One, state: &State) -> Result<()> {
        private::save(&self.dir(one).join("state.json"), Some(state))
    }

    // ---------- 哪个项目 ----------

    fn project(&self, dir: &str) -> Option<Project> {
        self.projects.of(&self.around.machine, dir)
    }

    /// 记着的那个：换过远端的，以前的键也算。
    fn kept_one(&self, project: &Project) -> Option<One> {
        let kept = self.kept.locked().get().clone();
        let keys = project.keys();
        let found = kept.projects.iter().find(|one| keys.contains(&one.key));
        let mut one = found?.clone();
        // 开的时候还没有远端
        if one.key != project.key {
            one.was
                .push(std::mem::replace(&mut one.key, project.key.clone()));
            one.name = project.name.clone();
            let moved = one.clone();
            self.kept.locked().apply(|kept| {
                if let Some(old) = kept.projects.iter_mut().find(|old| old.id == moved.id) {
                    *old = moved;
                }
            });
        }
        Some(one)
    }

    /// 键、目录说的是哪一个；没开过的是一个新的（还没存）。
    fn find(&self, key: &str, dir: &str) -> Result<One> {
        if !dir.is_empty() {
            let project = (self.project(dir))
                .ok_or_else(|| refuse(ErrorCode::NotFound, tr("此目录不在仓库中")))?;
            let main = self.main_of(dir);
            return Ok(match self.kept_one(&project) {
                Some(one) if one.dir == main => one,
                Some(one) => One { dir: main, ..one },
                None => fresh_one(&project, main),
            });
        }
        let kept = self.kept.locked().get().clone();
        let known = |one: &&One| one.key == key || one.was.iter().any(|was| was == key);
        if let Some(one) = kept.projects.iter().find(known) {
            return Ok(one.clone());
        }
        ((self.around.repos)().iter())
            .find_map(|dir| {
                let project = self.project(dir).filter(|project| project.is(key))?;
                Some(fresh_one(&project, self.main_of(dir)))
            })
            .ok_or_else(|| refuse(ErrorCode::NotFound, tr("没有这个项目")))
    }

    /// 几个工作树用同一份：主仓库的目录。
    fn main_of(&self, dir: &str) -> String {
        let root = (Path::new(dir).ancestors()).find(|dir| dir.join(".git").exists());
        let root = root.unwrap_or(Path::new(dir));
        let main = crate::about::main_repo(root).unwrap_or_else(|| root.to_path_buf());
        crate::dirs::shown(&main.to_string_lossy())
    }

    fn keep(&self, one: &One) -> Result<()> {
        self.kept.locked().change(|kept| {
            match (kept.projects.iter_mut()).find(|old| old.id == one.id) {
                Some(old) => *old = one.clone(),
                None => kept.projects.push(one.clone()),
            }
        })
    }

    /// `cwd` 所在的项目，开着的。
    fn on(&self, cwd: &str) -> Option<One> {
        let project = self.project(cwd)?;
        self.kept_one(&project).filter(|one| one.on)
    }

    /// 在 `cwd` 里开的会话带不带记忆。
    pub fn carries(&self, cwd: &str) -> bool {
        self.on(cwd).is_some()
    }

    /// 有没有哪个项目开着。
    pub fn any(&self) -> bool {
        self.kept.locked().get().projects.iter().any(|one| one.on)
    }

    // ---------- 读 ----------

    pub fn shelf(&self) -> Shelf {
        let kept = self.kept.locked().get().clone();
        let mut projects: Vec<Place> = Vec::new();
        let configs = (self.around.claude)();
        for dir in (self.around.repos)() {
            let Ok(one) = self.find("", &dir) else {
                continue;
            };
            if !projects.iter().any(|place| place.key == one.key) {
                projects.push(self.place(&one, &configs));
            }
        }
        for one in &kept.projects {
            if !projects.iter().any(|place| place.key == one.key) {
                projects.push(self.place(one, &configs));
            }
        }
        Shelf {
            projects,
            setup: kept.setup,
            run: self.tidying.run(),
            pending: (self.around.pending)(),
        }
    }

    fn place(&self, one: &One, configs: &[PathBuf]) -> Place {
        let whole = self.whole(one);
        let (text, _, left) = whole.index();
        let own = self.own(one, configs);
        let fresh = |(path, text, _): &&(PathBuf, String, u64)| {
            let took = one.took.get(&*path.to_string_lossy());
            took.is_none_or(|took| took.hash != fr_core::mcp::digest_of(text))
        };
        let own_index: usize = (self.own_dirs(one, configs).iter())
            .filter_map(|dir| std::fs::read_to_string(dir.join(INDEX)).ok())
            .map(|text| tokens(&text))
            .sum();
        Place {
            key: one.key.clone(),
            name: one.name.clone(),
            dir: one.dir.clone(),
            on: one.on,
            again: one.opened,
            count: whole.live().len(),
            archived: whole.notes.len() - whole.live().len(),
            tokens: tokens(&text),
            left,
            own: own.len(),
            own_tokens: own_index,
            fresh: match one.on {
                true => own.iter().filter(fresh).count(),
                false => 0,
            },
            talks: self.tidying.waiting(&one.id),
            tidied: one.tidied,
            news: one.news,
            asked: (self.tidied(one).steps.iter())
                .filter(|step| step.state == StepState::Asked)
                .count(),
            trouble: one.trouble.clone(),
            alone: project::is_own(&one.key),
        }
    }

    fn book(&self, one: &One, query: &str) -> Book {
        let whole = self.whole(one);
        let (_, picked, _) = whole.index();
        let mut notes: Vec<Note> = match query.trim().is_empty() {
            true => whole.notes.clone(),
            false => api::search(&whole.notes, query)
                .into_iter()
                .cloned()
                .collect(),
        };
        if query.trim().is_empty() {
            notes.sort_by_key(|note| {
                let pinned = whole.state.pinned.contains(&note.name);
                (
                    !pinned,
                    note.kind,
                    std::cmp::Reverse(note.at),
                    note.name.clone(),
                )
            });
        }
        Book {
            place: self.place(one, &(self.around.claude)()),
            files: crate::dirs::shown(&self.dir(one).join("notes").to_string_lossy()),
            items: (notes.into_iter())
                .map(|note| {
                    let archived = whole.state.archived.contains(&note.name);
                    Item {
                        rev: note.rev(),
                        pinned: whole.state.pinned.contains(&note.name),
                        archived,
                        out: !archived && !picked.contains(&note.name),
                        clash: whole.state.clash.contains(&note.name),
                        name: note.name,
                        about: note.about,
                        kind: note.kind,
                        by: note.by,
                        at: note.at,
                        quote: note.quote,
                    }
                })
                .collect(),
            held: self.held(one),
            run: self.tidying.run(),
        }
    }

    // ---------- 改 ----------

    /// 写进去一条。`rev`：照着哪一版改的，对不上、名字已有人用的不写。
    fn put(&self, one: &One, note: Note, rev: &str) -> Result<Note, Denied> {
        if let Some(wrong) = note.wrong().filter(|wrong| *wrong != Wrong::Quote) {
            return Err(Denied::Wrong(wrong));
        }
        let _work = self.work.locked();
        let mut whole = self.whole(one);
        match whole.get(&note.name) {
            Some(old) if old.rev() != rev => return Err(Denied::Stale(Box::new(old.clone()))),
            Some(_) => {}
            None if whole.notes.len() >= COUNT_MOST => return Err(Denied::Full),
            None => {}
        }
        self.write_note(one, &note)?;
        // 又写了的就是还有用的；冲突的看过、改过了
        let was = whole.state.clone();
        whole.state.archived.remove(&note.name);
        whole.state.clash.remove(&note.name);
        if whole.state != was {
            self.keep_state(one, &whole.state)?;
        }
        Ok(note)
    }

    fn write_note(&self, one: &One, note: &Note) -> Result<()> {
        write(&self.note_file(one, &note.name), &note.write())
    }

    /// 归档、放回、置顶、删除。没有的跳过。
    fn change(&self, one: &One, names: &[String], act: Act) -> Result<usize> {
        let _work = self.work.locked();
        let whole = self.whole(one);
        let mut state = whole.state.clone();
        let mut done = 0;
        for name in names.iter().filter(|name| whole.get(name).is_some()) {
            done += 1;
            match act {
                Act::Archive => {
                    state.pinned.remove(name);
                    state.archived.insert(name.clone());
                }
                Act::Restore => drop(state.archived.remove(name)),
                Act::Pin => drop(state.pinned.insert(name.clone())),
                Act::Unpin => drop(state.pinned.remove(name)),
                Act::Remove => {
                    std::fs::remove_file(self.note_file(one, name))?;
                    state.pinned.remove(name);
                    state.archived.remove(name);
                    state.clash.remove(name);
                }
            }
        }
        if state != whole.state {
            self.keep_state(one, &state)?;
        }
        Ok(done)
    }

    fn changed(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
        (self.around.changed)();
    }

    /// 改完了：Claude Code 那份跟着改，告诉别处。
    fn touched(&self, one: &One) {
        if one.on
            && let Err(err) = self.align(one, true)
        {
            crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
        }
        self.changed();
    }

    /// 开、关。
    fn switch(&self, ask: &Switch) -> Result<()> {
        let mut one = self.find(&ask.key, &ask.dir)?;
        if one.on == ask.on {
            return Ok(());
        }
        let again = one.opened;
        (one.on, one.opened) = (ask.on, one.opened || ask.on);
        self.keep(&one)?;
        // 关着的时候 Claude Code 又写了的，留给人自己导入
        if ask.on && !(again && ask.take == Take::None) {
            self.import(&mut one, ask.take)?;
        }
        self.touched(&one);
        // 导入了再整理；正整理着别的项目的，写在这个项目上，不算没开成
        if ask.on
            && ask.take == Take::Tidy
            && let Some(here) = here()
        {
            let ask = Tidy {
                key: one.key.clone(),
                ..Tidy::default()
            };
            if here.launch(ask, false, true).is_err() {
                self.trouble(&one, tr("已导入，未整理"));
            }
        }
        Ok(())
    }

    /// Claude Code 自己的目录（各套配置）。
    fn own_dirs(&self, one: &One, configs: &[PathBuf]) -> Vec<PathBuf> {
        if one.dir.is_empty() {
            return Vec::new();
        }
        let name = fr_core::claude_code::project_dir(&one.dir);
        (configs.iter())
            .map(|config| config.join("projects").join(&name).join("memory"))
            .filter(|dir| dir.is_dir())
            .collect()
    }

    fn own(&self, one: &One, configs: &[PathBuf]) -> Vec<(PathBuf, String, u64)> {
        (self.own_dirs(one, configs).into_iter())
            .flat_map(|dir| {
                files(&dir)
                    .into_iter()
                    .map(move |(stem, text, at)| (dir.join(format!("{stem}.md")), text, at))
            })
            .collect()
    }

    /// 导入新增的、改过的；[`Take::None`] 只记下看过了。原文件不动。
    fn import(&self, one: &mut One, take: Take) -> Result<usize> {
        let own = self.own(one, &(self.around.claude)());
        let mut done = 0;
        let work = self.work.locked();
        let mut whole = self.whole(one);
        for (path, text, at) in own {
            let place = path.to_string_lossy().into_owned();
            let hash = fr_core::mcp::digest_of(&text);
            let before = one.took.get(&place).cloned().unwrap_or_default();
            if before.hash == hash {
                continue;
            }
            if take == Take::None {
                let took = Took { hash, ..before };
                one.took.insert(place, took);
                continue;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let mut note = mended(Note::read(&stem, &text), at);
            if note.wrong().is_some_and(|wrong| wrong != Wrong::Quote) {
                continue;
            }
            // 导过、这边没再改的照着更新；这边也有别的同名的另存一条
            let mine = whole.get(&before.name).or_else(|| whole.get(&note.name));
            match mine {
                Some(old) if old.rev() == before.rev => note.name = old.name.clone(),
                Some(old) if old.rev() == note.rev() => {}
                Some(old) => {
                    note.name = whole.free(&old.name);
                    whole.state.clash.insert(note.name.clone());
                }
                None => {}
            }
            if whole.get(&note.name).is_none() && whole.notes.len() >= COUNT_MOST {
                break;
            }
            self.write_note(one, &note)?;
            let (name, rev) = (note.name.clone(), note.rev());
            one.took.insert(place, Took { hash, name, rev });
            whole.notes.retain(|old| old.name != note.name);
            whole.notes.push(note);
            done += 1;
        }
        if take == Take::Copy {
            let live = whole.live();
            let (_, rest) = pick(&live, &whole.state.pinned);
            (whole.state.archived).extend(rest.iter().map(|at| live[*at].name.clone()));
        }
        self.keep_state(one, &whole.state)?;
        drop(work);
        self.keep(one)?;
        Ok(done)
    }

    // ---------- 接口 ----------

    pub fn request(&self, method: &str, params: Value, by: Option<&str>) -> Result<Value> {
        use api::method as m;
        let person = || match by {
            Some(_) => Err(refuse(ErrorCode::Denied, tr("只能由用户操作"))),
            None => Ok(()),
        };
        match method {
            m::LIST => {}
            m::BOOK => {
                let ask: Ask = read(params)?;
                let one = self.find(&ask.key, &ask.dir)?;
                return Ok(serde_json::to_value(self.book(&one, &ask.query))?);
            }
            m::READ => {
                let ask: Pick = read(params)?;
                let one = self.find(&ask.key, "")?;
                let whole = self.whole(&one);
                let note = whole.get(&ask.name).ok_or_else(gone)?;
                return Ok(serde_json::to_value(note)?);
            }
            m::SAVE => {
                let ask: Save = read(params)?;
                return Ok(serde_json::to_value(self.save(ask, by.unwrap_or("you"))?)?);
            }
            m::SWITCH => {
                person()?;
                self.switch(&read(params)?)?;
            }
            m::CHANGE => {
                let ask: Change = read(params)?;
                if ask.act == Act::Remove {
                    person()?;
                }
                let one = self.find(&ask.key, "")?;
                if self.change(&one, &ask.names, ask.act)? == 0 {
                    return Err(gone());
                }
                self.touched(&one);
            }
            m::IMPORT => {
                person()?;
                let ask: Ask = read(params)?;
                let mut one = self.find(&ask.key, &ask.dir)?;
                self.import(&mut one, Take::Tidy)?;
                self.touched(&one);
            }
            m::SETUP => {
                person()?;
                let mut setup: Setup = read(params)?;
                setup.every = setup.every.clamp(1, 24 * 30);
                setup.floor = setup.floor.min(95);
                self.kept.locked().change(|kept| kept.setup = setup)?;
            }
            m::CANCEL => self.tidying.cancel(),
            m::TIDIED => {
                let ask: Ask = read(params)?;
                let mut one = self.find(&ask.key, &ask.dir)?;
                if by.is_none() && one.news > 0 {
                    one.news = 0;
                    self.keep(&one)?;
                    self.changed();
                }
                return Ok(serde_json::to_value(self.tidied(&one))?);
            }
            m::UNDO => {
                person()?;
                let ask: Undo = read(params)?;
                let one = self.find(&ask.key, "")?;
                return Ok(serde_json::to_value(self.undo(&one, &ask)?)?);
            }
            _ => return Err(refuse(ErrorCode::Unsupported, tr("不支持的方法"))),
        }
        Ok(serde_json::to_value(self.shelf())?)
    }

    /// 人写的，或者会话里的 AI 用命令行写的。
    fn save(&self, ask: Save, by: &str) -> Result<Note> {
        let one = self.find(&ask.key, &ask.dir)?;
        if !one.on {
            return Err(refuse(ErrorCode::Conflict, tr("此项目未开启记忆")));
        }
        let old = self.whole(&one);
        let old = old.get(&ask.name);
        let mut note = Note {
            name: ask.name.clone(),
            about: short(&ask.about, 10_000),
            kind: ask.kind,
            by: by.to_string(),
            at: now(),
            quote: old.map(|old| old.quote.clone()).unwrap_or_default(),
            title: old.map(|old| old.title.clone()).unwrap_or_default(),
            text: ask.text,
        };
        if note.name.is_empty() {
            let made = name_of(&note.about);
            let sum = fr_core::mcp::digest_of(&note.about);
            let made = match made.len() < 3 {
                true => format!("note-{}", &sum[..8]),
                false => made,
            };
            note.name = self.whole(&one).free(&made);
        }
        let note = self.put(&one, note, &ask.rev).map_err(Denied::said)?;
        self.touched(&one);
        Ok(note)
    }
}

/// 写不进去的原因。
enum Denied {
    Wrong(Wrong),
    /// 已经有了、在别处改过：现在的内容
    Stale(Box<Note>),
    Full,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Denied {
    fn from(err: anyhow::Error) -> Denied {
        Denied::Failed(err)
    }
}

impl Denied {
    /// 给人看的。
    fn said(self) -> anyhow::Error {
        let bad = |text: String| refuse(ErrorCode::BadRequest, text);
        match self {
            Denied::Wrong(Wrong::Name) => bad(tr("名称无效").into()),
            Denied::Wrong(Wrong::Empty | Wrong::Quote) => bad(tr("请填写说明和内容").into()),
            Denied::Wrong(Wrong::Long) => bad(tf!(
                "说明最多 {n} 字，内容最多 {size} KB",
                n = ABOUT_MOST,
                size = TEXT_MOST >> 10
            )),
            Denied::Wrong(Wrong::Secret(line)) => bad(tf!("第 {n} 行疑似密钥", n = line)),
            Denied::Stale(_) => refuse(ErrorCode::Conflict, tr("内容已变化，请重新查看")),
            Denied::Full => bad(tf!("一个项目最多 {n} 条记忆", n = COUNT_MOST)),
            Denied::Failed(err) => err,
        }
    }
}

fn fresh_one(project: &Project, dir: String) -> One {
    One {
        id: fr_core::mcp::digest_of(&project.key)[..12].to_string(),
        key: project.key.clone(),
        name: project.name.clone(),
        dir,
        ..One::default()
    }
}

#[cfg(test)]
mod tests;
