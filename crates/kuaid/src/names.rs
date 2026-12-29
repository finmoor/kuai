//! 会话起的名字、从哪个预设开的、为它新建的工作树、不自动休眠、最近一次有人看它的时刻（`TermInfo` 的
//! `name`、`start`、`made`、`no_sleep`、`seen_ms`），和列表里写的名字（`label`，照
//! `fr_core::session_name::labels` 算）。
//!
//! 这几样记在 `workspaces.json` 旁边的 `names.json`：升级换程序、常驻进程重启以后接回来的会话
//! （编号和开出来的时刻都对得上的）照旧。会话没了就去掉。

use crate::go_on::Held;
use crate::native::runners::Wrapped;
use crate::sync::LockExt as _;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context as _, Result};
use fr_core::moment::Moment;
use fr_core::tf;

use fr_core::protocol::{SESSION_NAME_MAX, SessionStart, TermInfo};
use fr_core::schedule::Wall;
use fr_core::session_name::{Item, TaskOf, labels};
use fr_core::worktree::Made;
use serde::{Deserialize, Serialize};

/// 记下的开出来的时刻差这么多秒以内算同一个会话（有的是从「开了多久」倒推的）
const SLACK: u64 = 3;
/// 列表里没有的会话，记下的名字开出来这么久以后才去掉：刚开的会话还没放进列表
const KEEP_NEW: u64 = 60;
/// 还没人看过的会话，[`Entry::seen`] 记成这个
const NEVER: u64 = 0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// 开出来的时刻（1970 年以来的秒数）：编号在常驻进程重启后重用，对得上才算同一个
    created: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<SessionStart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made: Option<Made>,
    /// 不自动休眠（见 `crate::doze`）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    no_sleep: bool,
    /// 开它时点名要的 shell（Windows 上本机的 Kuai 带设置里选的）：休眠后恢复时照它开
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shell: Vec<String>,
    /// 最近一次有人看它的时刻（`session.seen`），没人看过是 [`NEVER`]。没有这一项的见 [`Names::unknown`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen: Option<Moment>,
    /// 放进运行环境运行的：包好的命令，照它认里面的程序（见 `crate::native::runners`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wrapped: Option<Wrapped>,
    /// 停在用量上限上、替不替人继续（见 `crate::go_on`）
    #[serde(default, skip_serializing_if = "Held::is_empty")]
    held: Held,
}

impl Entry {
    fn new(created: u64) -> Entry {
        Entry {
            created,
            name: String::new(),
            start: None,
            made: None,
            no_sleep: false,
            shell: Vec::new(),
            seen: None,
            wrapped: None,
            held: Held::default(),
        }
    }

    fn matches(&self, created: u64) -> bool {
        self.created.abs_diff(created) <= SLACK
    }

    /// 什么都没记：和没有这一条一样
    fn empty(&self) -> bool {
        self.name.is_empty()
            && self.start.is_none()
            && self.made.is_none()
            && !self.no_sleep
            && self.shell.is_empty()
            && self.seen.is_none()
            && self.wrapped.is_none()
            && self.held.is_empty()
    }

    /// 文件读不了的那阵子记下的，缺的几样照文件里的 `old` 补上。
    fn fill(&mut self, old: Entry) {
        if !self.matches(old.created) {
            return;
        }
        if self.name.is_empty() {
            self.name = old.name;
        }
        if self.shell.is_empty() {
            self.shell = old.shell;
        }
        self.start = self.start.take().or(old.start);
        self.made = self.made.take().or(old.made);
        self.no_sleep |= old.no_sleep;
        self.seen = self.seen.max(old.seen);
        self.wrapped = self.wrapped.take().or(old.wrapped);
        if self.held.is_empty() {
            self.held = old.held;
        }
    }
}

/// 起名字用到的、会话以外的：主机的预设、在跑的定时任务、SSH 主机、主机现在的本地时间。
#[derive(Default)]
pub struct Context {
    pub presets: Vec<fr_core::preset::Preset>,
    pub runs: Vec<RunOf>,
    /// SSH 主机叫什么，按编号
    pub hosts: BTreeMap<String, String>,
    pub now: Option<Wall>,
}

/// 一次在跑的定时任务运行开的会话。
pub struct RunOf {
    pub term: String,
    pub task: String,
    pub name: String,
    pub run: String,
    pub at: Wall,
    pub started: u64,
}

#[derive(Default)]
pub struct Names {
    /// 存在哪；空的只记在内存里（测试）
    path: Mutex<Option<PathBuf>>,
    map: Mutex<BTreeMap<String, Entry>>,
    /// 启动时文件读不了（不是没有、不是坏了）：先不往里写，免得盖掉；写之前再读一次
    unread: Mutex<bool>,
    /// 常驻进程在停（[`Self::freeze`]）：列表里没了的不再去掉
    frozen: std::sync::atomic::AtomicBool,
    /// 这个程序什么时候起来的（[`Self::load`]）
    started: Mutex<Option<Moment>>,
}

/// 会话 `id`（`created` 时开的）记的那一条；编号重用的（开出来的时刻对不上）从空的开始。
fn entry_of<'a>(map: &'a mut BTreeMap<String, Entry>, id: &str, created: u64) -> &'a mut Entry {
    let entry = (map.entry(id.to_string())).or_insert_with(|| Entry::new(created));
    if !entry.matches(created) {
        *entry = Entry::new(created);
    }
    entry
}

impl Names {
    /// 读 `path` 里记下的，之后的改动写回去。没有的从空的开始；坏了的改名留着，从空的开始；读不了的
    /// 先不写（见 [`Self::write`]）。
    pub fn load(&self, path: PathBuf) {
        match read_file(&path) {
            Ok(read) => *self.map.locked() = read,
            Err(Unread::Broken(err)) => {
                crate::daemon::log(&format!(
                    "{} is corrupt, kept a renamed copy: {err}",
                    path.display()
                ));
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
            }
            Err(Unread::Failed(err)) => {
                crate::daemon::log(&format!("Could not read {}: {err}", path.display()));
                *self.unread.locked() = true;
            }
        }
        *self.path.locked() = Some(path);
        *self.started.locked() = Some(Moment::now());
    }

    /// 常驻进程要停了：之后会话一个个关掉、从列表里消失，记下的不跟着去掉。存成休眠的那些下次
    /// 启动还在原处，名字、预设、工作树照这里记的接回去。
    pub fn freeze(&self) {
        (self.frozen).store(true, std::sync::atomic::Ordering::Release);
    }

    /// 常驻进程在停。
    pub fn frozen(&self) -> bool {
        (self.frozen).load(std::sync::atomic::Ordering::Acquire)
    }

    /// 新开的会话：记下开它时给的名字、预设、为它新建的工作树和点名要的 shell，还没人看过。
    pub fn opened(
        &self,
        id: &str,
        created: u64,
        name: &str,
        start: Option<SessionStart>,
        made: Option<Made>,
        shell: &[String],
    ) {
        let entry = Entry {
            name: clean(name),
            start,
            made,
            shell: shell.to_vec(),
            seen: Some(self.unknown(created)),
            ..Entry::new(created)
        };
        let mut map = self.map.locked();
        map.insert(id.to_string(), entry);
        self.save(&mut map);
    }

    /// 没开成的会话：记下的去掉。
    pub fn forget(&self, id: &str) {
        let mut map = self.map.locked();
        if map.remove(id).is_some() {
            self.save(&mut map);
        }
    }

    /// 没记过看没看过的会话（`created` 时开的）算什么时候看过。这个程序起来以前就有的，是更早的程序开的（那时
    /// 各个客户端自己记）：算起来的时候，不然升级以后全成了没看过。之后开的还没人看过。
    fn unknown(&self, created: u64) -> Moment {
        let started = *self.started.locked();
        (started.filter(|at| created < at.unix_ms() / 1000)).unwrap_or(Moment::from_unix_ms(NEVER))
    }

    /// 会话 `id`（`created` 时开的）起的名字；没起是空的。
    pub fn name(&self, id: &str, created: u64) -> String {
        let map = self.map.locked();
        (map.get(id))
            .filter(|entry| entry.matches(created))
            .map(|entry| entry.name.clone())
            .unwrap_or_default()
    }

    /// 为会话 `id`（`created` 时开的）新建的工作树。
    pub fn made(&self, id: &str, created: u64) -> Option<Made> {
        let map = self.map.locked();
        (map.get(id))
            .filter(|entry| entry.matches(created))
            .and_then(|entry| entry.made.clone())
    }

    /// 会话 `id`（`created` 时开的）开它的预设。
    pub fn start(&self, id: &str, created: u64) -> Option<SessionStart> {
        let map = self.map.locked();
        (map.get(id))
            .filter(|entry| entry.matches(created))
            .and_then(|entry| entry.start.clone())
    }

    /// 会话 `id`（`created` 时开的）开它时点名要的 shell；没点名是空的。
    pub fn shell(&self, id: &str, created: u64) -> Vec<String> {
        let map = self.map.locked();
        (map.get(id))
            .filter(|entry| entry.matches(created))
            .map(|entry| entry.shell.clone())
            .unwrap_or_default()
    }

    /// 会话 `id`（`created` 时开的）里包好的命令；不在运行环境里的是 None。
    pub fn wrapped(&self, id: &str, created: u64) -> Option<Wrapped> {
        let map = self.map.locked();
        (map.get(id))
            .filter(|entry| entry.matches(created))
            .and_then(|entry| entry.wrapped.clone())
    }

    /// 会话 `id`（`created` 时开的）里要运行的是包好的 `wrapped`，插件给的那一句是 `label`：在开好终端、输入命令
    /// 之前记下。
    pub fn wrap(&self, id: &str, created: u64, wrapped: Wrapped, label: &str) {
        let mut map = self.map.locked();
        let entry = entry_of(&mut map, id, created);
        if let Some(runner) = entry.start.as_mut().and_then(|start| start.runner.as_mut()) {
            runner.label = label.to_string();
        }
        entry.wrapped = Some(wrapped);
        self.save(&mut map);
    }

    /// 会话 `id`（`created` 时开的）设了不自动休眠。
    pub fn no_sleep(&self, id: &str, created: u64) -> bool {
        let map = self.map.locked();
        (map.get(id)).is_some_and(|entry| entry.matches(created) && entry.no_sleep)
    }

    /// 会话 `id`（`created` 时开的）停在哪次用量上限上，替不替人继续（见 `crate::go_on`）。
    pub fn held(&self, id: &str, created: u64) -> Held {
        let map = self.map.locked();
        (map.get(id))
            .filter(|entry| entry.matches(created))
            .map(|entry| entry.held.clone())
            .unwrap_or_default()
    }

    /// 改 [`Self::held`]。
    pub fn hold(&self, id: &str, created: u64, held: Held) {
        let mut map = self.map.locked();
        let same = (map.get(id).filter(|entry| entry.matches(created)))
            .map_or(held.is_empty(), |entry| entry.held == held);
        if !same {
            entry_of(&mut map, id, created).held = held;
            self.save(&mut map);
        }
    }

    /// 改起的名字（空的是改回默认的）、开它的预设（None 是去掉）、不自动休眠，没给的不变。先写进文件，
    /// 写成了才算改了：写不进去报错，内存里也不改。返回改没改。
    pub fn set(
        &self,
        id: &str,
        created: u64,
        name: Option<&str>,
        start: Option<Option<SessionStart>>,
        no_sleep: Option<bool>,
    ) -> Result<bool> {
        let mut map = self.map.locked();
        let old = map.get(id).filter(|entry| entry.matches(created)).cloned();
        let mut entry = old.clone().unwrap_or(Entry::new(created));
        if let Some(name) = name {
            entry.name = clean(name);
        }
        if let Some(start) = start {
            entry.start = start;
        }
        if let Some(no_sleep) = no_sleep {
            entry.no_sleep = no_sleep;
        }
        // 什么都没有的不记，和没记一样
        let empty = entry.empty();
        let changed = match (&old, empty) {
            (None, true) => false,
            (old, _) => old.as_ref() != Some(&entry),
        };
        if !changed {
            return Ok(false);
        }
        let mut next = map.clone();
        match empty {
            true => drop(next.remove(id)),
            false => drop(next.insert(id.to_string(), entry)),
        }
        self.write(&mut next)?;
        *map = next;
        Ok(true)
    }

    /// 有人看过了这几个会话（编号、开出来的时刻）。
    pub fn saw(&self, sessions: &[(&str, u64)]) {
        let now = Moment::now();
        let mut map = self.map.locked();
        for (id, created) in sessions {
            entry_of(&mut map, id, *created).seen = Some(now);
        }
        self.save(&mut map);
    }

    /// 这几个会话（编号、开出来的时刻）最近一次有人看的时刻，没人看过是 None。
    pub fn seen(&self, sessions: &[(&str, u64)]) -> Vec<Option<Moment>> {
        let mut map = self.map.locked();
        // 启动时文件读不了的先再读一次，免得把记着的当没记过
        let _ = self.reread(&mut map);
        let mut filled = false;
        let seen = (sessions.iter())
            .map(|(id, created)| {
                let entry = entry_of(&mut map, id, *created);
                let at = *entry.seen.get_or_insert_with(|| {
                    filled = true;
                    self.unknown(*created)
                });
                (at.unix_ms() != NEVER).then_some(at)
            })
            .collect();
        if filled {
            self.save(&mut map);
        }
        seen
    }

    /// 列表里的会话填上记下的名字、预设，去掉列表里已经没有的会话的，再算好列表里写的名字。
    /// `created`：和 `list` 一一对应，各在什么时刻开出来的。不从「开了多久」倒推：电脑忙的时候，从算它到
    /// 这里可能过了好几秒，对不上就成了没起过名字的。`now`：这一刻。都是 1970 年以来的秒数。
    pub fn apply(&self, list: &mut [TermInfo], created: &[u64], context: &Context, now: u64) {
        {
            let mut map = self.map.locked();
            let before = map.len();
            if !self.frozen() {
                map.retain(|id, entry| {
                    list.iter().any(|info| info.term == *id) || now < entry.created + KEEP_NEW
                });
            }
            for (info, &created) in list.iter_mut().zip(created) {
                if let Some(entry) = map.get(&info.term).filter(|entry| entry.matches(created)) {
                    info.name = entry.name.clone();
                    info.start = entry.start.clone();
                    info.no_sleep = entry.no_sleep;
                    // 对话会话的记在它自己那里（列表里已经带着）
                    if entry.made.is_some() {
                        info.made = entry.made.clone();
                    }
                }
            }
            if map.len() != before {
                self.save(&mut map);
            }
        }
        let items: Vec<Item> = list
            .iter()
            .map(|info| Item {
                info,
                task: (context.runs.iter())
                    .find(|run| run.term == info.term)
                    .map(|run| TaskOf {
                        task: &run.task,
                        name: &run.name,
                        run: &run.run,
                        at: &run.at,
                        started: run.started,
                    }),
                host: (info.ssh.as_ref())
                    .and_then(|ssh| context.hosts.get(&ssh.host))
                    .map(String::as_str),
            })
            .collect();
        let named = labels(&items, &context.presets, context.now.as_ref());
        for (info, label) in list.iter_mut().zip(named) {
            info.label = label;
        }
    }

    /// 顺带写回文件（新开、去掉没了的会话）：写不进去只记日志，重启以后这几个的名字没了。
    fn save(&self, map: &mut BTreeMap<String, Entry>) {
        if let Err(err) = self.write(map) {
            crate::daemon::log(&format!("Could not save session names: {err:#}"));
        }
    }

    /// 启动时文件读不了的再读一次，读到了把里面的合进来；还读不了报错。
    fn reread(&self, map: &mut BTreeMap<String, Entry>) -> Result<()> {
        let mut unread = self.unread.locked();
        if !*unread {
            return Ok(());
        }
        let Some(path) = self.path.locked().clone() else {
            return Ok(());
        };
        match read_file(&path) {
            Ok(read) => {
                for (id, old) in read {
                    match map.get_mut(&id) {
                        Some(entry) => entry.fill(old),
                        None => drop(map.insert(id, old)),
                    }
                }
            }
            Err(Unread::Broken(_)) => {}
            Err(Unread::Failed(err)) => {
                return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
            }
        }
        *unread = false;
        Ok(())
    }

    /// 写回文件（没设文件的只在内存里）。启动时读不了、现在还读不了的报错，不盖掉它。
    fn write(&self, map: &mut BTreeMap<String, Entry>) -> Result<()> {
        let Some(path) = self.path.locked().clone() else {
            return Ok(());
        };
        self.reread(map)?;
        let text = serde_json::to_vec_pretty(map)?;
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, text)
            .and_then(|()| std::fs::rename(&temp, &path))
            .with_context(|| tf!("无法写入 {path}", path = path.display()))
    }
}

/// [`read_file`] 读不出来：坏了（读得到、解析不了），还是读不了。
enum Unread {
    Broken(serde_json::Error),
    Failed(std::io::Error),
}

/// 读记下的；文件没有是空的。
fn read_file(path: &std::path::Path) -> std::result::Result<BTreeMap<String, Entry>, Unread> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(Unread::Broken),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(Unread::Failed(err)),
    }
}

/// 去掉前后的空白，最长 [`SESSION_NAME_MAX`] 个字。
fn clean(name: &str) -> String {
    name.trim().chars().take(SESSION_NAME_MAX).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(term: &str, key: &str, age: u64) -> TermInfo {
        TermInfo {
            term: term.into(),
            key: key.into(),
            title: Some("C:\\Windows\\pwsh.exe".into()),
            age,
            alive: true,
            ..TermInfo::default()
        }
    }

    /// 在 `now` 这一刻填名字，「开了多久」也是这一刻的。
    fn apply(names: &Names, list: &mut [TermInfo], now: u64) {
        let created: Vec<u64> = list.iter().map(|info| now - info.age).collect();
        names.apply(list, &created, &Context::default(), now);
    }

    #[test]
    fn 列表算好以后过了好几秒才填名字_照样对得上() {
        let names = Names::default();
        names.set("t1", 990, Some("后端"), None, None).unwrap();
        // 1000 的时候算的「开了 10 秒」，忙到 1030 才轮到这里
        let mut list = [info("t1", "c:/a", 10)];
        names.apply(&mut list, &[990], &Context::default(), 1030);
        assert_eq!(list[0].label, "后端");
    }

    #[test]
    fn 起名_重名加序号_改回默认() {
        let names = Names::default();
        let key2 = fr_core::task::term_key("c:/a", 2);
        let mut list = [info("t1", "c:/a", 10), info("t2", &key2, 5)];
        apply(&names, &mut list, 1000);
        assert_eq!([&list[0].label, &list[1].label], ["pwsh", "pwsh #2"]);
        assert!(names.set("t2", 995, Some("  后端  "), None, None).unwrap());
        assert!(
            !names.set("t2", 996, Some("后端"), None, None).unwrap(),
            "没变"
        );
        apply(&names, &mut list, 1001);
        assert_eq!(
            (list[1].name.as_str(), list[1].label.as_str()),
            ("后端", "后端")
        );
        assert!(names.set("t2", 995, Some(""), None, None).unwrap());
        let mut list = [info("t1", "c:/a", 11), info("t2", &key2, 6)];
        apply(&names, &mut list, 1001);
        assert_eq!(
            (list[1].name.as_str(), list[1].label.as_str()),
            ("", "pwsh #2")
        );
    }

    #[test]
    fn 预设开的叫预设的名字_编号重用的不认() {
        let names = Names::default();
        let start = SessionStart::command("codex");
        names.opened("t1", 1000, "", Some(start.clone()), None, &[]);
        let mut list = [info("t1", "c:/a", 5)];
        apply(&names, &mut list, 1005);
        assert_eq!(list[0].start.as_ref(), Some(&start));
        assert_eq!(list[0].label, "codex");
        // 常驻进程重启以后又开了一个 t1（开出来的时刻对不上）：不是它
        let mut list = [info("t1", "c:/a", 5)];
        apply(&names, &mut list, 9000);
        assert_eq!(list[0].start, None);
        assert_eq!(list[0].label, "pwsh");
        // 程序没起来：不再算预设的，起的名字留着
        names.opened("t2", 9000, "前端", Some(start.clone()), None, &[]);
        assert!(names.set("t2", 9000, None, Some(None), None).unwrap());
        let mut list = [info("t2", "c:/a", 1)];
        apply(&names, &mut list, 9001);
        assert_eq!(
            (list[0].start.as_ref(), list[0].label.as_str()),
            (None, "前端")
        );
        // 列表里没有、开了一会儿的去掉
        apply(&names, &mut [], 9100);
        assert!(names.map.locked().is_empty());
    }

    #[test]
    fn 常驻进程在停_列表里没了的不去掉() {
        let names = Names::default();
        let start = SessionStart::command("codex");
        names.opened("t1", 1000, "后端", Some(start), None, &[]);
        names.opened("t2", 1000, "前端", None, None, &[]);
        // 平时：列表里没了的（开出来超过一分钟）去掉
        apply(&names, &mut [info("t1", "c:/a", 500)], 1500);
        assert_eq!(names.name("t2", 1000), "");
        // 在停：会话都关了、列表空了，记下的留给下次启动
        names.freeze();
        apply(&names, &mut [], 1600);
        assert_eq!(names.name("t1", 1000), "后端");
        assert!(names.start("t1", 1000).is_some());
    }

    #[test]
    fn 不自动休眠_记下_改回去就去掉() {
        let names = Names::default();
        assert!(!names.no_sleep("t5", 3000));
        assert!(names.set("t5", 3000, None, None, Some(true)).unwrap());
        assert!(names.no_sleep("t5", 3001), "开出来的时刻差一两秒也认");
        assert!(!names.no_sleep("t5", 9000), "编号重用的不认");
        let mut list = [info("t5", "c:/a", 5)];
        apply(&names, &mut list, 3005);
        assert!(list[0].no_sleep);
        assert!(names.set("t5", 3000, None, None, Some(false)).unwrap());
        assert!(names.map.locked().is_empty(), "什么都没记的不留");
    }

    #[test]
    fn 看过的时刻_跟着会话存_编号重用的不认() {
        let names = Names::default();
        let before = Moment::now();
        names.saw(&[("t1", 990)]);
        let seen = names.seen(&[("t1", 991), ("t2", 990)]);
        assert!(seen[0].is_some_and(|at| at >= before) && seen[1].is_none());
        // 编号重用：不是它
        assert_eq!(names.seen(&[("t1", 9_000)]), [None]);
    }

    #[test]
    fn 更早的程序写的文件_原来开着的会话算看过_新开的不算() {
        let dir = std::env::temp_dir().join(format!("kuaid-names-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("names.json");
        let now = fr_core::store::now_ms() / 1000;
        let old = format!(
            "{{\"t1\": {{\"created\": {}, \"name\": \"后端\"}}}}",
            now - 600
        );
        std::fs::write(&path, old).unwrap();
        let names = Names::default();
        names.load(path.clone());
        // 起过名字的、什么都没记的，都是原来开着的；第三个是新开的
        let fresh = fr_core::store::now_ms() / 1000;
        names.opened("t3", fresh, "", None, None, &[]);
        let sessions = [("t1", now - 600), ("t2", now - 600), ("t3", fresh)];
        let seen = names.seen(&sessions);
        assert!(seen[0].is_some() && seen[1].is_some() && seen[2].is_none());
        // 再启动一次：照记下的，没看过的不会跟着算看过
        let again = Names::default();
        again.load(path);
        let kept: Vec<_> = (again.seen(&sessions).iter())
            .map(|at| at.map(Moment::unix_ms))
            .collect();
        let seen: Vec<_> = seen.iter().map(|at| at.map(Moment::unix_ms)).collect();
        assert_eq!(kept, seen);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 坏了的改名留着_读不了的不盖掉_改名写不进去报错() {
        let dir = std::env::temp_dir().join(format!("kuaid-names-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 坏了的：改名留着，从空的开始
        let path = dir.join("names.json");
        std::fs::write(&path, b"{not json").unwrap();
        let names = Names::default();
        names.load(path.clone());
        assert!(dir.join("names.json.bad").exists());
        assert!(names.set("t1", 100, Some("前端"), None, None).unwrap());
        // 读不了的（这里是个目录）：改名报错，内存里也不改
        let blocked = dir.join("blocked.json");
        std::fs::create_dir_all(&blocked).unwrap();
        let names = Names::default();
        names.load(blocked.clone());
        assert!(names.set("t2", 100, Some("后端"), None, None).is_err());
        let mut list = [info("t2", "c:/a", 1)];
        apply(&names, &mut list, 101);
        assert_eq!(list[0].name, "", "没写成的不算改了");
        // 后来读得到了（这里是删掉了）：照常写
        std::fs::remove_dir_all(&blocked).unwrap();
        assert!(names.set("t2", 100, Some("后端"), None, None).unwrap());
        assert!(blocked.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 启动时读不了_后来读到了_名字和看没看过照文件里的() {
        let dir = std::env::temp_dir().join(format!("kuaid-names-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("names.json");
        // 读不了（这里是个目录）的那阵子列过会话、有人看过 t1
        std::fs::create_dir_all(&path).unwrap();
        let names = Names::default();
        names.load(path.clone());
        names.seen(&[("t1", 100)]);
        names.saw(&[("t1", 100)]);
        std::fs::remove_dir_all(&path).unwrap();
        let file = r#"{"t1": {"created": 100, "name": "前端", "seen": 0},
            "t2": {"created": 200, "name": "后端", "seen": 0}}"#;
        std::fs::write(&path, file).unwrap();
        let seen = names.seen(&[("t1", 100), ("t2", 200)]);
        assert!(seen[0].is_some() && seen[1].is_none());
        assert_eq!(
            [names.name("t1", 100), names.name("t2", 200)],
            ["前端", "后端"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 存进文件_重新读回来() {
        let dir = std::env::temp_dir().join(format!("kuaid-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("names.json");
        let names = Names::default();
        names.load(path.clone());
        names.opened("t3", 2000, " 构建 ", None, None, &[]);
        let again = Names::default();
        again.load(path);
        let mut list = [info("t3", "c:/a", 1)];
        apply(&again, &mut list, 2001);
        assert_eq!(list[0].label, "构建");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
