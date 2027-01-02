//! 项目记忆（[`fr_core::memory`]，`memory.*`）：一个项目一份，由 Kuai 启动的各家 AI 程序共用。
//!
//! - 一条一个文件，在 `~/.kuai/memory/<编号>/notes/`；归档没有、置顶没有在 `state.json`；总开关、使用范围、导入过
//!   什么在 `~/.kuai/memory.json`（[`Kept`]）。**只有这里写正本**，一次只改一处（[`Memory::work`]）。
//! - 编号见 [`crate::projects`]。和别的项目共用着的合起来看（[`Memory::seats`]），各条还在各自的编号下：改哪条写回
//!   哪条，新的写在自己的编号下。所以共用能随时取消。
//! - Claude Code 用它自己的文件工具写，拦不住：给它单独一份，对齐见 [`claude`]。别家经 `kuai mcp run`
//!   （[`serve`]）用五个工具，凭条决定是哪个项目、谁写的。
//! - 会话里的 AI 能新增、修改、归档；开关、删除只能人来。
//! - 每台主机都存着全部主机的（[`sync`]），所以在哪台上都看得到、改得了别的主机上的（[`Memory::shelf`] 的 `on`），那台没
//!   连着也行。给这台上的 AI 看的只有这台的项目、这台用得上的几条（[`Note::suits`]）。
//! - 整理见 [`tidy`]，几台主机间同步见 [`sync`]。

mod claude;
mod noted;
mod plugin;
pub mod serve;
mod sync;
pub mod talks;
mod tidy;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Result;
use fr_core::i18n::{self, tr};
use fr_core::memory::{self as api, *};
use fr_core::project::{self, Project, Spot};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::private::{self, Stored};
use crate::projects::{Projects, View};
use crate::sync::LockExt as _;

/// 隔多久看一次 Claude Code 那份
const TICK: Duration = Duration::from_secs(5);
/// 写了以后静了这么久才收
const QUIET: Duration = Duration::from_secs(5);

/// 隔多久看一次有没有新用上的项目要导入
const ADMIT: u64 = 60;

/// 存盘的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// 总开关
    on: bool,
    range: Range,
    /// 排除的、选着的，分开存：来回切换都还在。没选过「仅所选项目」的是 None
    skip: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picked: Option<BTreeSet<String>>,
    /// 用上一个项目时导入 Claude Code 已有的
    takes: bool,
    /// 不用记忆的程序（编号）
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    off: BTreeSet<String>,
    projects: Vec<One>,
    setup: Setup,
}

impl Kept {
    /// 编号是 `all` 的项目在不在使用范围里。
    fn covers(&self, all: &[String]) -> bool {
        let has = |list: &BTreeSet<String>| all.iter().any(|id| list.contains(id));
        match self.range {
            Range::All => !has(&self.skip),
            Range::Picked => self.picked.as_ref().is_some_and(has),
        }
    }
}

/// 一个项目，这台主机上的。不存的几样照 [`crate::projects`] 填。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct One {
    /// 项目的编号，也是目录名
    id: String,
    name: String,
    /// 在这台主机上的主仓库；别处同步来的空着
    dir: String,
    /// 共用着的全部编号，自己的在最前
    #[serde(skip)]
    all: Vec<String>,
    /// 总开关开着，又在使用范围里
    #[serde(skip)]
    on: bool,
    /// 看的是哪台主机上的（机器标识）；这台的空着
    #[serde(skip)]
    far: String,
    /// 用上过：导入过，或者选了不导
    opened: bool,
    /// Claude Code 自己目录里的文件，导入过的、选了不导的
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    took: BTreeMap<String, Took>,
    /// 各个会话整理到第几轮、什么时候说的（Unix 毫秒）：看完了的是那时它最近一次写
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    marks: BTreeMap<String, (usize, u64)>,
    /// 这个时刻（Unix 秒）以前写的会话都整理过了，只找这以后的；0 是还没整理过
    seen: u64,
    /// 上次整理是什么时候
    tidied: u64,
    /// 上次把各条通看一遍是什么时候；0 是还没有过
    reviewed: u64,
    /// 上次整理改了几处，人还没看过
    news: usize,
    /// 上次整理没成的原因
    #[serde(skip_serializing_if = "String::is_empty")]
    trouble: String,
    /// 它停在半路，做完的几批写进去了，还有没看的
    halted: bool,
    /// 是用户取消的
    cancelled: bool,
    /// 3.6.0-preview.4 存的：地址或目录，按项目一个个开的
    #[serde(skip_serializing)]
    key: String,
    #[serde(rename = "on", skip_serializing)]
    was_on: bool,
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

/// 问一台主机：机器标识、方法、参数。
type Far = Box<dyn Fn(&str, &str, Value) -> Result<Value> + Send + Sync>;

/// 要问别处的。
pub struct Around {
    pub projects: Arc<Projects>,
    /// 主机叫什么（机器标识 → 名称）
    pub called: Box<dyn Fn(&str) -> Option<String> + Send + Sync>,
    /// 共用设置的各台，这台在前，和各自报的
    pub hosts: Box<dyn Fn() -> Vec<(api::Host, Report)> + Send + Sync>,
    pub far: Far,
    /// Claude Code 的各套配置目录
    pub claude: Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>,
    /// 变了：同步给别的主机、各家的配置文件跟着改
    pub changed: Box<dyn Fn() + Send + Sync>,
    /// 在这台上改了几条：说给订阅的插件
    pub happened: Box<dyn Fn(&Edited) + Send + Sync>,
    pub talks: Box<dyn tidy::Talks>,
    /// 能用记忆的程序，没装的、还没同意写配置文件的也在里面
    pub seats: Box<dyn Fn() -> Vec<fr_core::mcp::Seat> + Send + Sync>,
}

/// 改了哪几条：不带说明和正文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edited {
    pub project: String,
    pub dir: String,
    /// 名称
    pub notes: Vec<String>,
    /// `save`、`archive`、`restore`、`remove`
    pub did: &'static str,
}

pub struct Memory {
    root: PathBuf,
    kept: Mutex<Stored<Kept>>,
    /// 改正本时拿着
    work: Mutex<()>,
    around: Around,
    /// 上次看有没有要导入的
    admitted: AtomicU64,
    tidying: tidy::Tidying,
    /// 变过几次
    version: AtomicU64,
    /// 别的主机改了开关、使用范围，还没照着做
    restless: AtomicBool,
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
        let mut live = None;
        let mut healed = false;
        loop {
            std::thread::sleep(TICK);
            let Some(memory) = watch.upgrade() else {
                return;
            };
            if !std::mem::replace(&mut healed, true) {
                memory.heal();
            }
            if memory.restless.swap(false, Ordering::Relaxed) {
                memory.admit_all();
                // 各家的配置文件跟着改
                (memory.around.changed)();
                memory.tidying.uncounted.store(true, Ordering::Relaxed);
            }
            // 要问各家的插件，几秒：不在这里等
            if memory.tidying.uncounted.swap(false, Ordering::Relaxed) {
                let memory = memory.clone();
                std::thread::spawn(move || memory.count_talks());
            }
            memory.watch();
            // 哪台连上了、断开了：页面上写着
            let now_live = memory.any().then(|| memory.online());
            if std::mem::replace(&mut live, now_live.clone()) != now_live {
                memory.changed();
            }
            if now() >= memory.admitted.load(Ordering::Relaxed) + ADMIT {
                memory.admit_all();
                memory.count_own();
            }
        }
    });
}

/// `memory.*`（不含 [`method::TOOL`]）。`by`：会话里的哪家 AI 在问，人来问的是 None。
pub fn answer(method: &str, params: Value, by: Option<&str>) -> Result<Value> {
    let memory = here().ok_or_else(|| refuse(ErrorCode::Unsupported, tr("不支持的方法")))?;
    if method == api::method::TIDY {
        memory.launch(read(params)?, false, false)?;
        return Ok(serde_json::to_value(memory.shelf(""))?);
    }
    memory.request(method, params, by)
}

/// 对话里的一条：写记忆的那一步换成「已写入记忆」。
pub fn noted(item: &mut fr_core::agent::Item) {
    if let Some(memory) = here() {
        memory.noted(item);
    }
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

/// 目录里的各条：文件名（不带 `.md`）、正文、改动的时候。链接、超过 [`FILE_MOST`] 的不看。
fn files(dir: &Path) -> Vec<(String, String, u64)> {
    let mut made: Vec<(String, String, u64)> = (std::fs::read_dir(dir).into_iter().flatten())
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".md")?.to_string();
            let meta = entry.path().symlink_metadata().ok()?;
            if !meta.is_file() || meta.len() > FILE_MOST || stem.eq_ignore_ascii_case("memory") {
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

/// 别处写的（Claude Code 的文件）补齐成能存的一条：没有说明的取正文头一行，太长的说明截短、全文留在正文里。正文多长
/// 都照留。
fn mended(mut note: Note, at: u64) -> Note {
    if note.name.is_empty() {
        let sum = fr_core::mcp::digest_of(&format!("{}{}", note.title, note.text));
        note.name = format!("note-{}", &sum[..8]);
    }
    let bare = note.about.trim().is_empty();
    if bare {
        let first = note.text.lines().find(|line| !line.trim().is_empty());
        note.about = first
            .unwrap_or(&note.name)
            .trim_start_matches('#')
            .trim()
            .to_string();
    }
    if note.about.chars().count() > ABOUT_MOST {
        if !bare {
            note.text = format!("{}\n\n{}", note.about, note.text);
        }
        note.about = short(&note.about, ABOUT_MOST);
    }
    if note.text.trim().is_empty() {
        note.text = note.about.clone();
    }
    if note.by.is_empty() {
        note.by = "claude".into();
    }
    if note.at == 0 {
        note.at = at;
    }
    note
}

/// 一条在哪：哪个编号下的哪个文件，合起来看时叫什么。
struct Seat {
    id: String,
    /// 文件名
    file: String,
    name: String,
}

/// 一个项目现在的样子：共用着的几个合起来。
struct Whole {
    notes: Vec<Note>,
    state: State,
    /// 在哪台主机上看
    at: String,
}

/// 排好的索引，里面是名称。
struct Listed {
    text: String,
    /// 名称连说明都写着的、只有名称的
    full: BTreeSet<String>,
    named: BTreeSet<String>,
    /// 没列出来的几条
    left: usize,
}

impl Whole {
    /// 那台主机上正用着的。
    fn live(&self) -> Vec<Note> {
        (self.notes.iter())
            .filter(|note| !self.state.archived.contains(&note.name) && note.suits(&self.at))
            .cloned()
            .collect()
    }

    /// 只用于别的主机的去掉：给会话里的 AI 看的。
    fn here(mut self) -> Whole {
        let at = std::mem::take(&mut self.at);
        self.notes.retain(|note| note.suits(&at));
        Whole { at, ..self }
    }

    fn get(&self, name: &str) -> Option<&Note> {
        self.notes.iter().find(|note| note.name == name)
    }

    fn index(&self, reader: Reader) -> Listed {
        let live = self.live();
        let laid = lay(&live, &self.state.pinned);
        let names = |list: &[usize]| list.iter().map(|at| live[*at].name.clone()).collect();
        Listed {
            text: index(&live, &laid, reader, i18n::lang()),
            full: names(&laid.full),
            named: names(&laid.named),
            left: laid.left.len(),
        }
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
        let mut kept: Stored<Kept> = Stored::open(root.join("memory.json"));
        let root = root.join("memory");
        if kept.get().projects.iter().any(|one| !one.key.is_empty()) {
            let mut now = kept.get().clone();
            around.projects.seed(from_old(&mut now, &root));
            kept.apply(|kept| *kept = now);
        }
        Memory {
            root,
            kept: Mutex::new(kept),
            work: Mutex::default(),
            around,
            admitted: AtomicU64::default(),
            tidying: tidy::Tidying::default(),
            version: AtomicU64::default(),
            restless: AtomicBool::default(),
        }
    }

    fn machine(&self) -> &str {
        self.around.projects.machine()
    }

    /// [`api::HERE`] 换成这台的机器标识。
    fn placed(&self, only: &mut String) {
        if only == api::HERE {
            *only = self.machine().to_string();
        }
    }

    fn dir(&self, one: &One) -> PathBuf {
        self.root.join(&one.id)
    }

    /// 编号 `id` 下的各条。
    fn raw(&self, id: &str) -> Whole {
        let notes = (files(&self.root.join(id).join("notes")).into_iter())
            .map(|(stem, text, at)| {
                let mut note = Note::read(&stem, &text);
                if note.at == 0 {
                    note.at = at;
                }
                self.placed(&mut note.only);
                note
            })
            .filter(|note| is_name(&note.name))
            .collect();
        Whole {
            at: self.machine().to_string(),
            notes,
            state: private::load(&self.root.join(id).join("state.json")),
        }
    }

    /// 各条在哪。几个编号下有同名的：内容一样的算一条，不一样的后面加上编号的头几个字。
    fn seats(&self, one: &One) -> (Whole, Vec<Seat>) {
        let mut all = Whole {
            notes: Vec::new(),
            state: State::default(),
            at: match one.far.is_empty() {
                true => self.machine().to_string(),
                false => one.far.clone(),
            },
        };
        let mut seats = Vec::new();
        for id in one
            .all
            .iter()
            .chain((one.all.is_empty()).then_some(&one.id))
        {
            let raw = self.raw(id);
            for mut note in raw.notes {
                let file = note.name.clone();
                let twin = all.get(&file).map(|old| old.rev() == note.rev());
                if twin == Some(false) {
                    note.name = format!("{}-{}", &file[..file.len().min(59)], &id[..4]);
                }
                for (from, to) in [
                    (&raw.state.archived, &mut all.state.archived),
                    (&raw.state.pinned, &mut all.state.pinned),
                    (&raw.state.clash, &mut all.state.clash),
                ] {
                    if from.contains(&file) {
                        to.insert(note.name.clone());
                    }
                }
                seats.push(Seat {
                    id: id.clone(),
                    file,
                    name: note.name.clone(),
                });
                if twin != Some(true) {
                    all.notes.push(note);
                }
            }
        }
        (all, seats)
    }

    fn whole(&self, one: &One) -> Whole {
        self.seats(one).0
    }

    /// `name` 存在哪几个文件里；还没有的在自己的编号下。
    fn places(&self, one: &One, name: &str) -> Vec<(PathBuf, String)> {
        let file = |id: &str, file: &str| {
            let path = self.root.join(id).join("notes").join(format!("{file}.md"));
            (path, file.to_string())
        };
        if one.all.len() < 2 {
            return vec![file(&one.id, name)];
        }
        let found: Vec<_> = (self.seats(one).1.iter())
            .filter(|seat| seat.name == name)
            .map(|seat| file(&seat.id, &seat.file))
            .collect();
        match found.is_empty() {
            true => vec![file(&one.id, name)],
            false => found,
        }
    }

    fn drop_note(&self, one: &One, name: &str) -> Result<()> {
        for (path, file) in self.places(one, name) {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            self.forget(&path, &file);
        }
        Ok(())
    }

    /// 各条的状态写回各自的编号下。
    fn keep_state(&self, one: &One, state: &State) -> Result<()> {
        let seats = self.seats(one).1;
        let ids: BTreeSet<&String> = (seats.iter().map(|seat| &seat.id))
            .chain([&one.id])
            .collect();
        for id in ids {
            let part = |set: &BTreeSet<String>| -> BTreeSet<String> {
                (seats.iter())
                    .filter(|seat| seat.id == **id && set.contains(&seat.name))
                    .map(|seat| seat.file.clone())
                    .collect()
            };
            let made = State {
                archived: part(&state.archived),
                pinned: part(&state.pinned),
                clash: part(&state.clash),
            };
            let path = self.root.join(id).join("state.json");
            if private::load::<State>(&path) != made {
                private::save(&path, Some(&made))?;
            }
        }
        Ok(())
    }

    // ---------- 哪个项目 ----------

    /// 记着的，加上现在是不是在用、和谁共用。
    fn one_of(kept: &Kept, project: Project) -> One {
        let found = kept.projects.iter().find(|one| one.id == project.id);
        One {
            on: kept.on && kept.covers(&project.all),
            all: project.all,
            id: project.id,
            name: project.name,
            dir: project.dir,
            ..found.cloned().unwrap_or_default()
        }
    }

    /// 编号、目录说的是哪一个。
    fn find(&self, key: &str, dir: &str) -> Result<One> {
        let kept = self.kept.locked().get().clone();
        let projects = &self.around.projects;
        if !dir.is_empty() {
            let project = (projects.of(dir))
                .ok_or_else(|| refuse(ErrorCode::NotFound, tr("此目录不在仓库中")))?;
            return Ok(Memory::one_of(&kept, project));
        }
        (projects.view().find(key))
            .or_else(|| {
                let one = kept.projects.iter().find(|one| one.id == key)?;
                Some(Project {
                    id: one.id.clone(),
                    all: vec![one.id.clone()],
                    name: one.name.clone(),
                    ..Project::default()
                })
            })
            .map(|project| Memory::one_of(&kept, project))
            .ok_or_else(|| refuse(ErrorCode::NotFound, tr("没有这个项目")))
    }

    /// 这台主机上的：仓库清单里的，加上有内容、在这台上还有目录的，和哪台上都没有目录了的；一起共用的只出现一次。
    fn ones(&self) -> Vec<One> {
        let known = self.around.projects.known();
        let kept = self.kept.locked().get().clone();
        let view = self.around.projects.view();
        let mut made = known;
        for old in &kept.projects {
            let far = || (view.spots.iter()).any(|(_, spot)| view.same(&spot.id, &old.id));
            let here = || view.find(&old.id).is_some_and(|one| !one.dir.is_empty());
            if made.iter().any(|one| one.is(&old.id)) || (!here() && far()) {
                continue;
            }
            made.push(view.find(&old.id).unwrap_or_else(|| Project {
                id: old.id.clone(),
                all: vec![old.id.clone()],
                name: old.name.clone(),
                ..Project::default()
            }));
        }
        (made.into_iter())
            .map(|project| Memory::one_of(&kept, project))
            .collect()
    }

    /// 主机 `machine` 上的，照它报的。
    fn ones_on(&self, machine: &str, view: &View) -> Vec<(One, Spot)> {
        let mut made: Vec<(One, Spot)> = Vec::new();
        for (_, spot) in view.spots.iter().filter(|(at, _)| at == machine) {
            if made.iter().any(|(one, _)| one.all.contains(&spot.id)) {
                continue;
            }
            if let Ok(one) = self.find(&spot.id, "") {
                let far = machine.to_string();
                made.push((One { far, ..one }, spot.clone()));
            }
        }
        made
    }

    /// 正在用着、用上过的。
    fn live(&self) -> Vec<One> {
        let kept = self.kept.locked().get().clone();
        if !kept.on {
            return Vec::new();
        }
        let view = self.around.projects.view();
        let mut made: Vec<One> = Vec::new();
        for old in kept.projects.iter().filter(|one| one.opened) {
            if let Some(project) = view.find(&old.id)
                && !project.dir.is_empty()
                && !made.iter().any(|one| one.id == project.id)
            {
                made.push(Memory::one_of(&kept, project));
            }
        }
        made.retain(|one| one.on);
        made
    }

    /// 编号 `id` 下有内容、名单里有它：不能换编号。
    pub fn uses(&self, id: &str) -> bool {
        let kept = self.kept.locked().get().clone();
        let listed = kept.skip.contains(id) || kept.picked.is_some_and(|list| list.contains(id));
        listed
            || (std::fs::read_dir(self.root.join(id).join("notes")))
                .is_ok_and(|mut dir| dir.next().is_some())
    }

    fn keep(&self, one: &One) -> Result<()> {
        self.kept.locked().change(|kept| {
            match (kept.projects.iter_mut()).find(|old| old.id == one.id) {
                // 整理到哪了照存着的：`one` 是先前读的，这阵整理可能往前走了
                Some(old) => {
                    *old = One {
                        marks: std::mem::take(&mut old.marks),
                        seen: old.seen,
                        tidied: old.tidied,
                        ..one.clone()
                    }
                }
                None => kept.projects.push(one.clone()),
            }
        })
    }

    /// `cwd` 所在的项目，正在用的。头一次用上的先导入。
    fn on(&self, cwd: &str) -> Option<One> {
        let mut one = self.find("", cwd).ok().filter(|one| one.on)?;
        if !one.opened
            && let Err(err) = self.admit(&mut one)
        {
            crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
        }
        Some(one)
    }

    /// 在 `cwd` 里开的程序 `program` 的会话带不带记忆。
    pub fn carries(&self, cwd: &str, program: &str) -> bool {
        self.serves(program) && self.find("", cwd).is_ok_and(|one| one.on)
    }

    /// 开没开。
    pub fn any(&self) -> bool {
        self.kept.locked().get().on
    }

    /// 开着，程序 `program` 也没关掉。
    pub fn serves(&self, program: &str) -> bool {
        let mut kept = self.kept.locked();
        kept.get().on && !kept.get().off.contains(program)
    }

    /// 头一次用上：照开总开关时选的，导入 Claude Code 已有的，或者记下不导。
    fn admit(&self, one: &mut One) -> Result<()> {
        let take = match self.kept.locked().get().takes {
            true => Take::Copy,
            false => Take::None,
        };
        one.opened = true;
        self.import(one, take)?;
        self.tidying.uncounted.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// 各个用得上的项目，还没导入的。
    fn admit_all(&self) {
        self.admitted.store(now(), Ordering::Relaxed);
        if !self.any() {
            return;
        }
        let configs = (self.around.claude)();
        let fresh = (self.ones().into_iter())
            .filter(|one| one.on && !one.opened && !self.own_dirs(one, &configs).is_empty());
        for mut one in fresh {
            match self.admit(&mut one) {
                Ok(()) => self.touched(&one),
                Err(err) => crate::daemon::log(&format!("Memory for {}: {err:#}", one.name)),
            }
        }
    }

    /// 用户把主机 `machine` 上的从项目 `from` 分了出去，编号是 `to`：它写的跟着过去。
    pub fn moved(&self, from: &str, to: &str, machine: &str) {
        let done = || -> Result<()> {
            let _work = self.work.locked();
            let (old, mut state) = (self.raw(from), self.raw(to).state);
            let mut left = old.state.clone();
            let dir = |id: &str| self.root.join(id).join("notes");
            for note in old.notes.iter().filter(|note| note.host == machine) {
                let file = format!("{}.md", note.name);
                write(&dir(to).join(&file), &note.file())?;
                self.forget(&dir(from).join(&file), &note.name);
                std::fs::remove_file(dir(from).join(&file))?;
                for (from, to) in [
                    (&mut left.archived, &mut state.archived),
                    (&mut left.pinned, &mut state.pinned),
                    (&mut left.clash, &mut state.clash),
                ] {
                    to.extend(from.take(&note.name));
                }
            }
            private::save(&self.root.join(from).join("state.json"), Some(&left))?;
            private::save(&self.root.join(to).join("state.json"), Some(&state))?;
            // 在不在用、导入过什么，照原来的
            self.kept.locked().change(|kept| {
                for list in [Some(&mut kept.skip), kept.picked.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    if list.contains(from) {
                        list.insert(to.to_string());
                    }
                }
                let old = kept.projects.iter().find(|one| one.id == from).cloned();
                if !kept.projects.iter().any(|one| one.id == to) {
                    let mut new = One {
                        id: to.to_string(),
                        ..One::default()
                    };
                    if machine == self.around.projects.machine() {
                        new = One {
                            id: to.to_string(),
                            ..old.unwrap_or_default()
                        };
                    }
                    kept.projects.push(new);
                }
            })
        };
        if let Err(err) = done() {
            crate::daemon::log(&format!("Cannot split memory: {err:#}"));
        }
        self.changed();
    }

    // ---------- 读 ----------

    pub fn shelf(&self, on: &str) -> Shelf {
        let configs = (self.around.claude)();
        let kept = self.kept.locked().get().clone();
        let view = self.around.projects.view();
        let hosts = (self.around.hosts)();
        let far = |machine: &str| -> Vec<Place> {
            let report = (hosts.iter()).find(|(host, _)| host.machine == machine);
            (self.ones_on(machine, &view).iter())
                .map(|(one, spot)| {
                    self.place_on(one, spot, report.map(|(_, report)| report), &view)
                })
                .collect()
        };
        let mine = || -> Vec<Place> {
            (self.ones().iter())
                .map(|one| self.place(one, &configs, &view))
                .collect()
        };
        let projects = match on {
            api::EVERY => {
                let mut made = mine();
                for (host, _) in hosts
                    .iter()
                    .filter(|(host, _)| host.machine != self.machine())
                {
                    let new = far(&host.machine);
                    let known = |one: &Place| made.iter().any(|old| view.same(&old.key, &one.key));
                    let new: Vec<Place> = new.into_iter().filter(|one| !known(one)).collect();
                    made.extend(new);
                }
                made
            }
            on if on.is_empty() || on == self.machine() => mine(),
            on => far(on),
        };
        let list = match kept.range {
            Range::All => kept.skip.clone(),
            Range::Picked => kept.picked.clone().unwrap_or_default(),
        };
        let mut named: Vec<Named> = Vec::new();
        for id in &list {
            let found = view
                .find(id)
                .filter(|_| !named.iter().any(|old| view.same(&old.key, id)));
            named.extend(found.map(|project| Named {
                key: id.clone(),
                name: project.name,
                hosts: self.hosts_of(id, &view),
            }));
        }
        Shelf {
            on: kept.on,
            range: kept.range,
            skip: kept.skip.into_iter().collect(),
            picked: kept.picked.unwrap_or_default().into_iter().collect(),
            takes: kept.takes,
            projects,
            named,
            setup: kept.setup,
            run: self.tidying.run(),
            seats: (self.around.seats)(),
            off: kept.off.into_iter().collect(),
            hosts: hosts.into_iter().map(|(host, _)| host).collect(),
        }
    }

    /// 哪几台主机上有它，写名称；共用设置的各台都有的是空的。
    fn hosts_of(&self, id: &str, view: &View) -> Vec<String> {
        let hosts = (self.around.hosts)();
        let has = |host: &api::Host| {
            let mut spots = view.spots.iter();
            spots.any(|(machine, spot)| *machine == host.machine && view.same(&spot.id, id))
        };
        let on: Vec<String> = (hosts.iter().map(|(host, _)| host))
            .filter(|host| has(host))
            .map(|host| host.name.clone())
            .collect();
        match on.len() == hosts.len() {
            true => Vec::new(),
            false => on,
        }
    }

    /// 别的主机上的一个，照同步来的写。
    fn place_on(&self, one: &One, spot: &Spot, report: Option<&Report>, view: &View) -> Place {
        Place {
            key: spot.id.clone(),
            name: spot.name().to_string(),
            dir: spot.dir.clone(),
            talks: (report.and_then(|report| report.talks.get(&spot.id))).map_or(0, |n| *n),
            trouble: String::new(),
            halted: false,
            ..self.place(one, &[], view)
        }
    }

    fn place(&self, one: &One, configs: &[PathBuf], view: &View) -> Place {
        let whole = self.whole(one);
        let listed = whole.index(Reader::Tools);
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
            key: one.id.clone(),
            also: one
                .all
                .iter()
                .filter(|id| **id != one.id)
                .cloned()
                .collect(),
            name: one.name.clone(),
            dir: one.dir.clone(),
            on: one.on,
            used: self.kept.locked().get().covers(&one.all),
            count: whole.live().len(),
            archived: whole.notes.len() - whole.live().len(),
            tokens: tokens(&listed.text),
            left: listed.left,
            named: listed.named.len(),
            own: own.len(),
            own_tokens: own_index,
            fresh: match one.opened {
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
            halted: one.halted,
            cancelled: one.cancelled,
            seats: self.seats_of(one, view),
        }
    }

    /// 哪几台主机的哪个目录在用它，看的那台在前。
    fn seats_of(&self, one: &One, view: &View) -> Vec<api::Seat> {
        let at = match one.far.is_empty() {
            true => self.machine(),
            false => &one.far,
        };
        let hosts = (self.around.hosts)();
        let talks = |machine: &str, id: &str| match machine == self.machine() {
            true => self.tidying.waiting(id),
            false => (hosts.iter().find(|(host, _)| host.machine == machine))
                .and_then(|(_, report)| report.talks.get(id).copied())
                .unwrap_or(0),
        };
        let live =
            |machine: &str| (hosts.iter()).any(|(host, _)| host.machine == machine && host.live);
        let mut seats: Vec<api::Seat> = (view.spots.iter())
            .filter(|(_, spot)| view.same(&spot.id, &one.id))
            .map(|(machine, spot)| api::Seat {
                talks: talks(machine, &spot.id),
                live: live(machine),
                machine: machine.clone(),
                host: self.named(machine),
                name: spot.name().to_string(),
                dir: spot.dir.clone(),
            })
            .collect();
        seats.sort_by_key(|seat| (seat.machine != at, seat.host.clone()));
        seats
    }

    /// 主机 `machine` 叫什么；空着的是空的。
    fn named(&self, machine: &str) -> String {
        match machine {
            "" => String::new(),
            machine => (self.around.called)(machine).unwrap_or_else(|| tr("其他主机").into()),
        }
    }

    /// 别的主机上写的：它叫什么。这台的、不知道的是空的。
    fn far(&self, note: &Note) -> String {
        match note.host == self.machine() {
            true => String::new(),
            false => self.named(&note.host),
        }
    }

    /// 整理结果里写上限定到哪台。
    fn hosted(&self, mut made: api::Tidied) -> api::Tidied {
        for step in &mut made.steps {
            let only = step.new.as_ref().map_or("", |note| &note.only);
            step.host = self.named(only);
        }
        made
    }

    /// 给 AI 看的：别的主机上写的、里面有路径的，说一声。
    fn told_far(&self, note: &Note) -> Note {
        match self.far(note) {
            far if far.is_empty() => note.clone(),
            far => from_far(note, &far, i18n::lang()),
        }
    }

    fn book(&self, one: &One, query: &str) -> Book {
        let (whole, seats) = self.seats(one);
        let sync = |note: &Note| {
            (seats.iter().find(|seat| seat.name == note.name))
                .map(|seat| {
                    let id = format!("{}-{}", seat.id, seat.file);
                    fr_core::ledger::key(fr_core::ledger::MEMORY, &id)
                })
                .unwrap_or_default()
        };
        let listed = whole.index(Reader::Tools);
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
        // 写在里面会把锁拿到整条造完，`place` 又要拿它
        let range = self.kept.locked().get().range;
        Book {
            main: self.any(),
            range,
            place: {
                let view = self.around.projects.view();
                let spot = (view.spots.iter())
                    .find(|(machine, spot)| *machine == one.far && view.same(&spot.id, &one.id));
                match spot {
                    Some((_, spot)) => self.place_on(one, spot, None, &view),
                    None => self.place(one, &(self.around.claude)(), &view),
                }
            },
            files: crate::dirs::shown(&self.dir(one).join("notes").to_string_lossy()),
            items: (notes.into_iter())
                .map(|note| {
                    let archived = whole.state.archived.contains(&note.name);
                    let named = listed.named.contains(&note.name);
                    let shown = named || listed.full.contains(&note.name);
                    Item {
                        rev: note.rev(),
                        pinned: whole.state.pinned.contains(&note.name),
                        archived,
                        out: !archived && !shown && note.suits(&whole.at),
                        named,
                        clash: whole.state.clash.contains(&note.name),
                        others: (seats.iter().filter(|seat| seat.name == note.name))
                            .map(|seat| self.others(&seat.id, &seat.file).len())
                            .sum(),
                        host: self.named(&note.host),
                        only_name: self.named(&note.only),
                        sync: sync(&note),
                        only: note.only,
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

    /// 人、AI、插件写的一条，不能太长（[`Note::overlong`]）。
    fn put(&self, one: &One, note: Note, rev: &str) -> Result<Note, Denied> {
        match note.overlong(self.whole(one).get(&note.name)) {
            true => Err(Denied::Wrong(Wrong::Long)),
            false => self.put_any(one, note, rev),
        }
    }

    /// 写进去一条。`rev`：照着哪一版改的，对不上、名字已有人用的不写。
    fn put_any(&self, one: &One, note: Note, rev: &str) -> Result<Note, Denied> {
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
        self.happened(one, vec![note.name.clone()], "save");
        Ok(note)
    }

    fn happened(&self, one: &One, notes: Vec<String>, did: &'static str) {
        if !notes.is_empty() {
            (self.around.happened)(&Edited {
                project: one.name.clone(),
                dir: one.dir.clone(),
                notes,
                did,
            });
        }
    }

    fn write_note(&self, one: &One, note: &Note) -> Result<()> {
        for (path, name) in self.places(one, &note.name) {
            let old = (std::fs::read_to_string(&path).ok()).map(|text| {
                let mut old = Note::read(&name, &text);
                self.placed(&mut old.only);
                old
            });
            let note = Note {
                name,
                ..note.clone()
            };
            let note = match old {
                Some(old) => note.after(&old),
                None => Note {
                    past: Vec::new(),
                    ..note
                },
            };
            write(&path, &note.file())?;
        }
        Ok(())
    }

    /// 归档、放回、置顶、换只用于哪台（`host`）、删除。没有的跳过。
    fn change(&self, one: &One, names: &[String], act: Act, host: &str) -> Result<usize> {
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
                Act::Only => {
                    let mut note = whole.get(name).cloned().unwrap_or_default();
                    note.only = host.to_string();
                    self.placed(&mut note.only);
                    self.write_note(one, &note)?;
                }
                Act::Remove => {
                    self.drop_note(one, name)?;
                    state.pinned.remove(name);
                    state.archived.remove(name);
                    state.clash.remove(name);
                }
            }
        }
        if state != whole.state {
            self.keep_state(one, &state)?;
        }
        let did = match act {
            Act::Archive => "archive",
            Act::Restore => "restore",
            Act::Remove => "remove",
            Act::Only => "save",
            Act::Pin | Act::Unpin => return Ok(done),
        };
        let names = names.iter().filter(|name| whole.get(name).is_some());
        self.happened(one, names.cloned().collect(), did);
        Ok(done)
    }

    /// 现在连得上的主机。
    fn online(&self) -> Vec<String> {
        ((self.around.hosts)()
            .into_iter()
            .filter(|(host, _)| host.live))
        .map(|(host, _)| host.machine)
        .collect()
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

    /// 总开关、使用范围。
    fn switch(&self, ask: &Switch) -> Result<()> {
        if let (Some(used), false) = (ask.used, ask.program.is_empty()) {
            self.kept.locked().change(|kept| match used {
                true => drop(kept.off.remove(&ask.program)),
                false => drop(kept.off.insert(ask.program.clone())),
            })?;
            self.changed();
            return Ok(());
        }
        let one = match ask.used {
            Some(_) => Some(self.find(&ask.key, &ask.dir)?),
            None => None,
        };
        // 头一次选「仅所选项目」：带上已有内容的
        let first = ask.range == Some(Range::Picked)
            && ask.list.is_none()
            && self.kept.locked().get().picked.is_none();
        let filled: Option<BTreeSet<String>> = first.then(|| {
            (self.ones().into_iter())
                .filter(|one| !self.whole(one).notes.is_empty())
                .map(|one| one.id)
                .collect()
        });
        let was = self.kept.locked().get().on;
        self.kept.locked().change(|kept| {
            if let Some(on) = ask.on {
                kept.on = on;
                if on && !was {
                    kept.takes = ask.take != Take::None;
                }
            }
            if let Some(range) = ask.range {
                kept.range = range;
            }
            if let Some(filled) = filled {
                kept.picked = Some(filled);
            }
            let list = match kept.range {
                Range::All => &mut kept.skip,
                Range::Picked => kept.picked.get_or_insert_default(),
            };
            if let Some(now) = &ask.list {
                *list = now.iter().cloned().collect();
            }
            if let (Some(used), Some(one)) = (ask.used, &one) {
                // 两份名单说的是反的
                match used == (kept.range == Range::Picked) {
                    true => drop(list.insert(one.id.clone())),
                    false => list.retain(|id| !one.all.contains(id)),
                }
            }
        })?;
        self.admit_all();
        self.tidying.uncounted.store(true, Ordering::Relaxed);
        self.changed();
        Ok(())
    }

    /// 各台主机上的项目，哪些和 `one` 共用着。像是同一个的在前。
    fn peers(&self, one: &One) -> Peers {
        let view = self.around.projects.view();
        let me = self.around.projects.machine();
        let mine = (view.spots.iter())
            .find(|(machine, spot)| machine == me && spot.id == one.id)
            .map(|(_, spot)| spot.clone())
            .unwrap_or_default();
        let last = |text: &str| project::name_of(text).to_lowercase();
        let mut list: Vec<Peer> = (view.spots.iter())
            .filter(|(machine, spot)| machine != me || spot.id != one.id)
            .map(|(machine, spot)| {
                let on = view.same(&one.id, &spot.id);
                let roots = !mine.root.is_empty() && mine.root == spot.root;
                Peer {
                    here: machine == me,
                    host: (self.around.called)(machine).unwrap_or_default(),
                    machine: machine.clone(),
                    name: spot.name().to_string(),
                    dir: spot.dir.clone(),
                    on,
                    sure: on && view.sure(&one.id, &spot.id),
                    near: roots
                        || last(&spot.dir) == one.name.to_lowercase()
                        || (!spot.at.is_empty() && last(&spot.at) == last(&mine.at)),
                }
            })
            .collect();
        list.sort_by_key(|peer| (!peer.on, !peer.near, !peer.here, peer.host.clone()));
        Peers {
            place: one.id.clone(),
            name: one.name.clone(),
            list,
        }
    }

    /// 换成只和 `with` 里的几个共用。
    fn share(&self, one: &One, with: &[(String, String)]) -> Result<()> {
        let projects = &self.around.projects;
        let is = |peer: &Peer| {
            let mut all = with.iter();
            all.any(|(machine, dir)| *machine == peer.machine && *dir == peer.dir)
        };
        for peer in self.peers(one).list {
            match (peer.on, is(&peer)) {
                (true, false) => projects.part(&peer.machine, &peer.dir)?,
                (false, true) => {
                    let view = projects.view();
                    let other = (view.spots.iter())
                        .find(|(machine, spot)| *machine == peer.machine && spot.dir == peer.dir);
                    if let Some((_, spot)) = other {
                        projects.join(&one.id, &spot.id)?;
                    }
                }
                _ => {}
            }
        }
        // Claude Code 那份跟着变
        if let Ok(one) = self.find(&one.id, "") {
            self.touched(&one);
        }
        Ok(())
    }

    /// Claude Code 自己的目录（各套配置）。
    fn own_dirs(&self, one: &One, configs: &[PathBuf]) -> Vec<PathBuf> {
        if one.dir.is_empty() {
            return Vec::new();
        }
        let name = fr_core::claude_code::project_dir(&one.dir);
        // 几套配置的 `projects` 可能是同一个目录（链接）：算一份
        let mut seen = BTreeSet::new();
        (configs.iter())
            .map(|config| config.join("projects").join(&name).join("memory"))
            .filter(|dir| dir.is_dir())
            .filter(|dir| seen.insert(dir.canonicalize().unwrap_or_else(|_| dir.clone())))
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
            note.host = self.around.projects.machine().to_string();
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
        self.relink(one)?;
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

    pub fn request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        by: Option<&str>,
    ) -> Result<Value> {
        use api::method as m;
        let person = || match by {
            Some(_) => Err(refuse(ErrorCode::Denied, tr("只能由用户操作"))),
            None => Ok(()),
        };
        match method {
            m::LIST => {
                let ask: On = read(params)?;
                return Ok(serde_json::to_value(self.shelf(&ask.on))?);
            }
            m::BOOK => {
                let ask: Ask = read(params)?;
                let mut one = self.find(&ask.key, &ask.dir)?;
                if ask.on != self.machine() {
                    one.far = ask.on;
                }
                self.gather(&one);
                return Ok(serde_json::to_value(self.book(&one, &ask.query))?);
            }
            m::READ => {
                let ask: Pick = read(params)?;
                let one = self.find(&ask.key, "")?;
                self.gather(&one);
                return Ok(serde_json::to_value(self.opened(&one, &ask.name)?)?);
            }
            m::SETTLE => {
                person()?;
                let ask: Settle = read(params)?;
                let one = self.find(&ask.key, "")?;
                self.settle(&one, &ask)?;
                self.touched(&one);
                return Ok(serde_json::to_value(self.opened(&one, &ask.name)?)?);
            }
            m::SAVE => {
                let ask: Save = read(params)?;
                return Ok(serde_json::to_value(self.save(ask, by.unwrap_or("you"))?)?);
            }
            m::SWITCH => {
                person()?;
                self.switch(&read(params)?)?;
            }
            m::PEERS => {
                let ask: Ask = read(params)?;
                let one = self.find(&ask.key, &ask.dir)?;
                return Ok(serde_json::to_value(self.peers(&one))?);
            }
            m::SHARE => {
                person()?;
                let ask: Share = read(params)?;
                let one = self.find(&ask.key, &ask.dir)?;
                self.share(&one, &ask.with)?;
                return Ok(serde_json::to_value(self.peers(&one))?);
            }
            m::CHANGE => {
                let ask: Change = read(params)?;
                if ask.act == Act::Remove {
                    person()?;
                }
                let one = self.find(&ask.key, "")?;
                if self.change(&one, &ask.names, ask.act, &ask.host)? == 0 {
                    return Err(gone());
                }
                self.touched(&one);
            }
            m::IMPORT => {
                person()?;
                let ask: Ask = read(params)?;
                let mut one = self.find(&ask.key, &ask.dir)?;
                one.opened = true;
                self.import(&mut one, Take::All)?;
                self.touched(&one);
            }
            m::SETUP => {
                person()?;
                let mut setup: Setup = read(params)?;
                setup.every = setup.every.clamp(1, 24 * 30);
                setup.floor = setup.floor.min(95);
                self.kept.locked().change(|kept| kept.setup = setup)?;
                self.changed();
            }
            m::EXCERPTS => {
                person()?;
                return Ok(serde_json::to_value(self.excerpts(&read(params)?)?)?);
            }
            m::REACHED => {
                person()?;
                self.told_reached(&read(params)?)?;
                return Ok(Value::Null);
            }
            m::CANCEL => self.tidying.cancel(),
            m::TIDIED => {
                let ask: Ask = read(params)?;
                let mut one = self.find(&ask.key, &ask.dir)?;
                // 停在半路的看过也一直写着，接着整理完才不写
                if by.is_none() && one.news > 0 && !self.tidying.on(&one.all) {
                    one.news = 0;
                    self.keep(&one)?;
                    self.changed();
                }
                return Ok(serde_json::to_value(self.hosted(self.tidied(&one)))?);
            }
            m::UNDO => {
                person()?;
                let ask: Undo = read(params)?;
                let one = self.find(&ask.key, "")?;
                return Ok(serde_json::to_value(self.hosted(self.undo(&one, &ask)?))?);
            }
            _ => return Err(refuse(ErrorCode::Unsupported, tr("不支持的方法"))),
        }
        Ok(serde_json::to_value(self.shelf(""))?)
    }

    /// 人写的，或者会话里的 AI 用命令行写的。
    fn save(&self, ask: Save, by: &str) -> Result<Note> {
        let mut one = self.find(&ask.key, &ask.dir)?;
        if !one.on {
            return Err(refuse(ErrorCode::Conflict, tr("此项目未使用记忆")));
        }
        if !one.opened {
            self.admit(&mut one)?;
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
            host: self.around.projects.machine().to_string(),
            only: (ask.only)
                .or_else(|| Some(old?.only.clone()))
                .unwrap_or_default(),
            past: Vec::new(),
        };
        self.placed(&mut note.only);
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

/// 3.6.0-preview.4 存的换过来：逐个开过的变成「仅所选项目」；目录名换成现在的编号。回各个项目的目录，编号接着用。
fn from_old(kept: &mut Kept, root: &Path) -> Vec<Spot> {
    let mut spots = Vec::new();
    let mut picked = BTreeSet::new();
    for one in &mut kept.projects {
        let key = std::mem::take(&mut one.key);
        if key.is_empty() {
            continue;
        }
        let id = fr_core::mcp::digest_of(&key)[..12].to_string();
        // 开的时候还没有远端的，目录名是照目录算的
        if one.id != id && std::fs::rename(root.join(&one.id), root.join(&id)).is_ok() {
            one.id = id;
        }
        if std::mem::take(&mut one.was_on) {
            picked.insert(one.id.clone());
        }
        if !one.dir.is_empty() {
            spots.push(Spot {
                id: one.id.clone(),
                dir: one.dir.clone(),
                at: key.strip_prefix("remote:").unwrap_or_default().to_string(),
                ..Spot::default()
            });
        }
    }
    kept.on |= !picked.is_empty();
    if kept.picked.is_none() && !picked.is_empty() {
        (kept.range, kept.picked) = (Range::Picked, Some(picked));
    }
    spots
}

#[cfg(test)]
mod tests;
