//! 这台主机上的项目（规则见 [`fr_core::project`]），存在 `projects.json`；记忆、MCP 服务的使用范围共用这一份。
//!
//! 目录在哪个项目里，读 `.git/config` 的远端认，不起 git。头一次见到的目录、换了远端的，把各个仓库一起重新算一遍
//! （[`Projects::settle`]）：编号下面已经有内容的定住不动，没有的照规矩算。最早的提交在后台慢慢补。
//!
//! 各台把自己的报给同步的主机（[`Projects::spots`] → `Member::projects`）。用户选的「共用」「分开」记在账上
//! （[`fr_core::ledger::PROJECT`]），几台一样。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use fr_core::exec;
use fr_core::i18n::tr;
use fr_core::ledger::{self, Fields, Item};
use fr_core::project::{self, Groups, Project, Spot};
use serde::{Deserialize, Serialize};

use crate::private::Stored;
use crate::replica::homes::{Held, Swap};
use crate::sync::LockExt as _;

/// 账上的编号怎么开头：选了共用的、分出去的
const INTO: &str = "to-";
const APART: &str = "at-";

/// 隔多久看一遍有没有换了的远端；仓库清单变了的马上看
const TICK: Duration = Duration::from_secs(30);

/// 存盘的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    here: Vec<Spot>,
    /// 用户选了共用的：编号 → 并到哪个
    into: BTreeMap<String, String>,
    /// 用户分出去的：哪台的哪个目录（[`project::spot_key`]）→ 编号
    apart: BTreeMap<String, String>,
    /// 见过的编号叫什么、是不是只在这台上：目录没了、别的主机不在了也说得出
    known: BTreeMap<String, Known>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    name: String,
    own: bool,
}

/// 要问别处的。
pub struct Around {
    pub machine: String,
    /// 仓库清单里的目录
    pub repos: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    /// 别的主机报的：机器标识、它的项目
    pub others: Box<dyn Fn() -> Vec<(String, Spot)> + Send + Sync>,
    /// 这个编号下面有内容、哪里选过它
    pub used: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// 用户把一台主机上的分了出去：它写的从头一个编号搬到第二个。第三个是机器标识
    pub moved: Box<dyn Fn(&str, &str, &str) + Send + Sync>,
    /// 变了：告诉别的主机
    pub changed: Box<dyn Fn() + Send + Sync>,
}

/// 某一刻各台主机上的项目。
pub struct View {
    me: String,
    /// 机器标识、它上面的一个。这台的在前
    pub spots: Vec<(String, Spot)>,
    known: BTreeMap<String, Known>,
    groups: Groups,
    /// 不算用户选的
    sure: Groups,
}

impl View {
    fn here(&self) -> impl Iterator<Item = &Spot> {
        (self.spots.iter())
            .filter(|(machine, _)| *machine == self.me)
            .map(|(_, spot)| spot)
    }

    fn project(&self, spot: &Spot) -> Project {
        Project {
            own: self.is_own(&spot.id),
            name: spot.name().to_string(),
            dir: spot.dir.clone(),
            id: spot.id.clone(),
            all: self.groups.all(&spot.id),
        }
    }

    /// 编号 `id` 的：这台上有的照这台的。
    pub fn find(&self, id: &str) -> Option<Project> {
        let all = self.groups.all(id);
        let here = (self.here().find(|spot| spot.id == id))
            .or_else(|| self.here().find(|spot| all.contains(&spot.id)));
        if let Some(spot) = here {
            return Some(self.project(spot));
        }
        let there = self.spots.iter().find(|(_, spot)| all.contains(&spot.id));
        let name = match there {
            Some((_, spot)) => spot.name().to_string(),
            None => all
                .iter()
                .find_map(|id| Some(self.known.get(id)?.name.clone()))?,
        };
        Some(Project {
            id: id.to_string(),
            name,
            own: self.is_own(id),
            all,
            dir: String::new(),
        })
    }

    /// 两个编号共用着一份。
    pub fn same(&self, a: &str, b: &str) -> bool {
        self.groups.same(a, b)
    }

    /// 自动认出来的，不是用户选的。
    pub fn sure(&self, a: &str, b: &str) -> bool {
        self.sure.same(a, b)
    }

    /// 只在这台主机上：没有远端，也没有和别的主机上的共用。
    pub fn is_own(&self, id: &str) -> bool {
        let all = self.groups.all(id);
        let mut found = (self.spots.iter())
            .filter(|(_, spot)| all.contains(&spot.id))
            .peekable();
        match found.peek().is_some() {
            true => found.all(|(machine, spot)| *machine == self.me && spot.at.is_empty()),
            // 目录已经没了的
            false => self.known.get(id).is_some_and(|known| known.own),
        }
    }
}

/// 目录的 `.git/config` 上次改动的时刻、那时的远端。
type Seen = HashMap<PathBuf, (Option<SystemTime>, String)>;

pub struct Projects {
    kept: Mutex<Stored<Kept>>,
    seen: Mutex<Seen>,
    /// 算编号时拿着：两处同时算会互相盖掉
    work: Mutex<()>,
    /// 找过最早的提交的
    rooted: Mutex<BTreeSet<String>>,
    around: Around,
}

static HERE: OnceLock<Arc<Projects>> = OnceLock::new();

/// 常驻进程里只有一份；命令行、单元测试里没有。
pub fn here() -> Option<&'static Arc<Projects>> {
    HERE.get()
}

/// 记忆、MCP 都起来以后再叫：算编号要问它们用没用着。
pub fn start(projects: Arc<Projects>) {
    let watch = Arc::downgrade(&projects);
    let _ = HERE.set(projects);
    std::thread::spawn(move || {
        while let Some(projects) = watch.upgrade() {
            projects.settle(None);
            projects.root_some();
            let listed = (projects.around.repos)();
            drop(projects);
            let looked = Instant::now();
            while looked.elapsed() < TICK {
                std::thread::sleep(Duration::from_secs(1));
                let Some(projects) = watch.upgrade() else {
                    return;
                };
                if (projects.around.repos)() != listed {
                    break;
                }
            }
        }
    });
}

/// `dir` 所在的主仓库；不在仓库里的是 None。
fn main_of(dir: &str) -> Option<PathBuf> {
    let dir = Path::new(dir);
    let root = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    // 几个工作树是同一个项目
    Some(crate::about::main_repo(root).unwrap_or_else(|| root.to_path_buf()))
}

fn shown(main: &Path) -> String {
    crate::dirs::shown(&main.to_string_lossy())
}

/// 同一个目录：Windows 上不分大小写和斜杠。
fn alike(a: &str, b: &str) -> bool {
    match cfg!(windows) {
        true => fr_core::dir::windows_key(a) == fr_core::dir::windows_key(b),
        false => a == b,
    }
}

impl Projects {
    /// `root`：kuaid 的主目录。
    pub fn load(root: &Path, around: Around) -> Projects {
        Projects {
            kept: Mutex::new(Stored::open(root.join("projects.json"))),
            seen: Mutex::default(),
            work: Mutex::default(),
            rooted: Mutex::default(),
            around,
        }
    }

    pub fn machine(&self) -> &str {
        &self.around.machine
    }

    /// 只在这台主机上的（[`View::is_own`]）。
    pub fn is_own(&self, id: &str) -> bool {
        self.view().is_own(id)
    }

    /// 主仓库的远端（[`project::address`]）；没有的是空的。按配置文件改动的时间记着。
    fn address(&self, main: &Path) -> String {
        let config = main.join(".git").join("config");
        let at = config.metadata().and_then(|meta| meta.modified()).ok();
        if let Some((of, address)) = self.seen.locked().get(main)
            && *of == at
        {
            return address.clone();
        }
        let text = std::fs::read_to_string(&config).unwrap_or_default();
        let made = address_in(&text, &fr_core::dir::home());
        self.seen
            .locked()
            .insert(main.to_path_buf(), (at, made.clone()));
        made
    }

    /// `dir` 在哪个仓库：这台上的一个。
    fn spot(&self, dir: &str) -> Option<Spot> {
        let main = main_of(dir)?;
        let (at, here) = (self.address(&main), shown(&main));
        let find = || {
            let mut kept = self.kept.locked();
            let mut all = kept.get().here.iter();
            all.find(|one| alike(&one.dir, &here) && one.at == at)
                .cloned()
        };
        find().or_else(|| {
            self.settle(Some(&main));
            find()
        })
    }

    /// `dir` 所在的项目；不在仓库里的是 None。
    pub fn of(&self, dir: &str) -> Option<Project> {
        let spot = self.spot(dir)?;
        Some(self.view().project(&spot))
    }

    /// 仓库清单里的，照清单的先后，一个项目一条。
    pub fn known(&self) -> Vec<Project> {
        let spots: Vec<Spot> = ((self.around.repos)().iter())
            .filter_map(|dir| self.spot(dir))
            .collect();
        let view = self.view();
        let mut made: Vec<Project> = Vec::new();
        for spot in &spots {
            if !made.iter().any(|one| one.is(&spot.id)) {
                made.push(view.project(spot));
            }
        }
        made
    }

    /// 现在的样子：要问好几个的时候看一次。
    pub fn view(&self) -> View {
        let kept = self.kept.locked().get().clone();
        let others = (self.around.others)();
        let me = self.around.machine.clone();
        let spots: Vec<(String, Spot)> = (kept.here.iter())
            .map(|spot| (me.clone(), spot.clone()))
            .chain(others)
            .collect();
        View {
            groups: project::groups(&spots, &kept.into),
            sure: project::groups(&spots, &BTreeMap::new()),
            spots,
            me,
            known: kept.known,
        }
    }

    /// 这台报给别的主机的。
    pub fn told(&self) -> Vec<Spot> {
        let here = self.kept.locked().get().here.clone();
        (here.into_iter())
            .filter(|spot| Path::new(&spot.dir).join(".git").exists())
            .collect()
    }

    // ---------- 编号 ----------

    /// 各个仓库（加上 `extra`）重新算一遍编号。
    pub fn settle(&self, extra: Option<&Path>) {
        let moved = {
            let _work = self.work.locked();
            self.settled(extra)
        };
        let me = &self.around.machine;
        for (from, to) in moved {
            (self.around.moved)(&from, &to, me);
        }
    }

    /// 回用户分出去、编号跟着换了的：原来的、现在的。
    fn settled(&self, extra: Option<&Path>) -> Vec<(String, String)> {
        let before = self.kept.locked().get().clone();
        let others = (self.around.others)();
        // 主仓库、远端，各一次
        let mut mains: Vec<(String, String)> = Vec::new();
        let listed = (self.around.repos)();
        let old = before.here.iter().map(|spot| spot.dir.clone());
        let dirs = (listed.iter().cloned().chain(old))
            .filter_map(|dir| main_of(&dir))
            .chain(extra.map(Path::to_path_buf));
        for main in dirs {
            let here = shown(&main);
            if !mains.iter().any(|(one, _)| alike(one, &here)) {
                mains.push((here, self.address(&main)));
            }
        }
        let many = |at: &str| {
            let mut count: BTreeMap<&str, usize> = BTreeMap::new();
            for (machine, _) in others.iter().filter(|(_, spot)| spot.at == at) {
                *count.entry(machine).or_default() += 1;
            }
            let here = mains.iter().filter(|(_, one)| one == at).count();
            count.into_values().chain([here]).max() > Some(1)
        };
        let me = self.around.machine.as_str();
        let of = |dir: &str| before.here.iter().find(|spot| alike(&spot.dir, dir));
        // 目录没了、有内容的：搬到了新的目录，还是盘没接上
        let mut lost: Vec<&Spot> = (before.here.iter())
            .filter(|spot| !mains.iter().any(|(dir, _)| alike(dir, &spot.dir)))
            .filter(|spot| spot.apart || (self.around.used)(&spot.id))
            .collect();
        let mut taken = BTreeSet::new();
        let mut made: Vec<Spot> = Vec::new();
        let mut open: Vec<(String, String, String)> = Vec::new();
        let mut apart = Vec::new();
        for (dir, at) in &mains {
            let was = of(dir);
            let root = was.filter(|was| was.at == *at).map(|was| was.root.clone());
            let chosen = before.apart.get(&project::spot_key(me, dir)).cloned();
            let kept = was.filter(|was| was.apart || (self.around.used)(&was.id));
            // 新见到的目录，有内容的旧目录刚好没了一个：搬过来的
            let alone = |list: usize| list == 1;
            let moved = match (kept, was, at.is_empty()) {
                (None, None, false)
                    if alone(lost.iter().filter(|one| one.at == *at).count())
                        && alone(mains.iter().filter(|(_, one)| one == at).count()) =>
                {
                    lost.iter().position(|one| one.at == *at)
                }
                _ => None,
            };
            if let (Some(id), Some(was)) = (&chosen, was)
                && was.id != *id
            {
                apart.push((was.id.clone(), id.clone()));
            }
            let id = match (&chosen, kept, moved) {
                (Some(id), ..) => Some(id.clone()),
                (None, Some(kept), _) => Some(kept.id.clone()),
                (None, None, Some(at)) => Some(lost.remove(at).id.clone()),
                _ => None,
            };
            match id {
                Some(id) => {
                    taken.insert(id.clone());
                    made.push(Spot {
                        id,
                        dir: dir.clone(),
                        at: at.clone(),
                        root: root.unwrap_or_default(),
                        apart: chosen.is_some() || kept.is_some_and(|kept| kept.apart),
                    });
                }
                None => open.push((dir.clone(), at.clone(), root.unwrap_or_default())),
            }
        }
        for (dir, at, root) in open {
            let mut id = project::natural(me, &dir, &at, many(&at));
            // 这台上已经有一个用着这个编号：目录名也一样的几份、先有内容的那份
            if !taken.insert(id.clone()) {
                id = project::split_id(&at, &dir);
                if !taken.insert(id.clone()) {
                    id = project::local_id(me, &dir);
                    taken.insert(id.clone());
                }
            }
            made.push(Spot {
                id,
                dir,
                at,
                root,
                apart: false,
            });
        }
        made.extend(lost.into_iter().cloned());
        // 照原来的先后，新的接在后面
        made.sort_by_key(|spot| {
            let at = (before.here.iter()).position(|old| alike(&old.dir, &spot.dir));
            at.unwrap_or(usize::MAX)
        });
        let mut known = before.known.clone();
        for spot in &made {
            let now = Known {
                name: spot.name().to_string(),
                own: spot.at.is_empty(),
            };
            known.insert(spot.id.clone(), now);
        }
        for (_, spot) in &others {
            known.entry(spot.id.clone()).or_insert(Known {
                name: spot.name().to_string(),
                own: false,
            });
        }
        if made != before.here || known != before.known {
            let told = made != before.here;
            self.kept.locked().apply(|kept| {
                kept.here = made;
                kept.known = known;
            });
            if told {
                (self.around.changed)();
            }
        }
        apart
    }

    // ---------- 用户选的 ----------

    /// 编号 `other` 和 `id` 共用一份。
    pub fn join(&self, id: &str, other: &str) -> anyhow::Result<()> {
        if self.view().same(id, other) {
            return Ok(());
        }
        self.kept.locked().change(|kept| {
            // 它已经并到别处的：连着那边一起过来
            let mut from = other;
            for _ in 0..kept.into.len() {
                match kept.into.get(from) {
                    Some(to) => from = to,
                    None => break,
                }
            }
            let from = from.to_string();
            kept.into.insert(from, id.to_string());
        })?;
        (self.around.changed)();
        Ok(())
    }

    /// 主机 `machine` 的目录 `dir` 不再和别的共用。
    pub fn part(&self, machine: &str, dir: &str) -> anyhow::Result<()> {
        let spots = self.view().spots;
        let is = |one: &&(String, Spot)| one.0 == machine && one.1.dir == dir;
        let Some((_, spot)) = spots.iter().find(is) else {
            return Ok(());
        };
        let old = spot.id.clone();
        // 编号就是一样的：给它换一个；不一样的，从选过的里去掉
        let shared = spots.iter().filter(|one| one.1.id == old).count() > 1;
        let new = match shared {
            true => project::apart_id(&old, machine, dir),
            false => old.clone(),
        };
        self.kept.locked().change(|kept| {
            kept.apart
                .insert(project::spot_key(machine, dir), new.clone());
            if shared {
                return;
            }
            let near: BTreeSet<String> = (kept.into.iter())
                .filter(|(from, to)| **from == old || **to == old)
                .flat_map(|(from, to)| [from.clone(), to.clone()])
                .filter(|id| *id != old)
                .collect();
            kept.into.retain(|from, to| *from != old && *to != old);
            // 剩下的几个还共用着
            let mut near = near.into_iter();
            if let Some(head) = near.next() {
                kept.into.extend(near.map(|id| (id, head.clone())));
            }
        })?;
        self.settle(None);
        if new != old && machine != self.around.machine {
            (self.around.moved)(&old, &new, machine);
        }
        (self.around.changed)();
        Ok(())
    }

    /// 账上的：选了共用的、分出去的，一条一个。
    pub fn read_sync(&self) -> Result<Vec<Item>, String> {
        let mut kept = self.kept.locked();
        kept.ready().map_err(|err| format!("{err:#}"))?;
        let kept = kept.get();
        let item = |kind: &str, (key, id): (&String, &String)| Item {
            key: ledger::key(ledger::PROJECT, &format!("{kind}{key}")),
            fields: Fields::from([("id".to_string(), id.as_str().into())]),
            since: None,
        };
        let into = kept.into.iter().map(|one| item(INTO, one));
        Ok(into
            .chain(kept.apart.iter().map(|one| item(APART, one)))
            .collect())
    }

    /// 照账上的换一条。
    pub fn put_sync(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let id = ledger::id_of(&step.key);
        let bad = || Held::Failed(tr("内容无法识别").to_string());
        let good = |id: &str| id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit());
        let (into, key) = match (id.strip_prefix(INTO), id.strip_prefix(APART)) {
            (Some(key), _) => (true, key),
            (_, Some(key)) => (false, key),
            _ => return Err(bad()),
        };
        let to = match step
            .to
            .as_ref()
            .map(|to| to.get("id").and_then(|id| id.as_str()))
        {
            None => None,
            Some(Some(to)) if good(to) && good(key) => Some(to.to_string()),
            Some(_) => return Err(bad()),
        };
        let fields = |id: &String| Fields::from([("id".to_string(), id.as_str().into())]);
        let same = {
            let mut kept = self.kept.locked();
            kept.ready()?;
            let list = |kept: &Kept| match into {
                true => kept.into.get(key).cloned(),
                false => kept.apart.get(key).cloned(),
            };
            let same = list(kept.get()).as_ref().map(fields) == step.from;
            if same {
                kept.change(|kept| {
                    let list = match into {
                        true => &mut kept.into,
                        false => &mut kept.apart,
                    };
                    match &to {
                        Some(to) => list.insert(key.to_string(), to.clone()),
                        None => list.remove(key),
                    };
                })?;
            }
            same
        };
        if !same {
            return Err(Held::Moved);
        }
        self.settle(None);
        Ok(to.as_ref().map(fields))
    }

    /// preview.4 里按地址开过记忆的：那个目录接着用原来的编号。
    pub fn seed(&self, spots: Vec<Spot>) {
        if !spots.is_empty() {
            self.kept.locked().apply(|kept| {
                if kept.here.is_empty() {
                    kept.here = spots;
                }
            });
        }
    }

    // ---------- 最早的提交 ----------

    /// 补几个仓库最早的提交，各找一次。一轮只补几个，免得一开机就起一串 git。
    fn root_some(&self) {
        let here = self.kept.locked().get().here.clone();
        let wanted: Vec<String> = (here.into_iter())
            .filter(|spot| spot.root.is_empty() && !spot.at.is_empty())
            .map(|spot| spot.dir)
            .filter(|dir| self.rooted.locked().insert(dir.clone()))
            .take(4)
            .collect();
        for dir in wanted {
            let root = first_commit(Path::new(&dir));
            if root.is_empty() {
                continue;
            }
            self.kept.locked().apply(|kept| {
                if let Some(one) = kept.here.iter_mut().find(|one| one.dir == dir) {
                    one.root = root;
                }
            });
        }
    }
}

/// 沿第一父提交走到头的那个；浅克隆的走不到头，不算。
fn first_commit(dir: &Path) -> String {
    if dir.join(".git/shallow").exists() {
        return String::new();
    }
    let args = ["rev-list", "--first-parent", "--max-parents=0", "HEAD"].map(String::from);
    let Ok((running, _killer)) = exec::spawn_env(dir, &args, None, None, &[]) else {
        return String::new();
    };
    match running.collect() {
        Ok((out, finished)) if finished.code == Some(0) => {
            String::from_utf8_lossy(&out).trim().to_string()
        }
        _ => String::new(),
    }
}

/// 配置里的远端是哪个仓库。`home`：主目录，里面有用户的 git、SSH 配置。
fn address_in(config: &str, home: &str) -> String {
    let global = [".gitconfig", ".config/git/config"]
        .map(|file| std::fs::read_to_string(Path::new(home).join(file)).unwrap_or_default());
    let rules: Vec<(String, String)> = (global.iter().map(String::as_str).chain([config]))
        .flat_map(|text| sections(text, "url", "insteadof"))
        .collect();
    let remotes = sections(config, "remote", "url");
    let Some(url) = project::pick(&remotes) else {
        return String::new();
    };
    address_of(&project::instead(url, &rules), home)
}

/// 远端 `url` 是哪个仓库（[`project::address`]）；认不出的是空的。
pub fn address_of(url: &str, home: &str) -> String {
    let ssh = || std::fs::read_to_string(Path::new(home).join(".ssh/config")).unwrap_or_default();
    project::address(url, |host| project::host_name(&ssh(), host)).unwrap_or_default()
}

/// git 配置里各个 `[section "名字"]` 的 `key`：名字、值。
fn sections(text: &str, section: &str, key: &str) -> Vec<(String, String)> {
    let mut made = Vec::new();
    let mut name = None;
    for line in text.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix('[') {
            name = (head.split_once(" \""))
                .filter(|(one, _)| one.trim().eq_ignore_ascii_case(section))
                .and_then(|(_, rest)| rest.split_once("\"]"))
                .map(|(name, _)| name.to_string());
        } else if let (Some(name), Some((one, value))) = (&name, line.split_once('='))
            && one.trim().eq_ignore_ascii_case(key)
        {
            made.push((name.clone(), value.trim().trim_matches('"').to_string()));
        }
    }
    made
}

#[cfg(test)]
#[path = "projects_tests.rs"]
mod tests;
