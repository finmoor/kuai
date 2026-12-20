//! 会话起的名字、从哪个预设开的、为它新建的工作树、不自动休眠（`TermInfo` 的 `name`、`start`、`made`、
//! `no_sleep`），和列表里写的名字（`label`，照 `fr_core::session_name::labels` 算）。
//!
//! 这几样记在 `workspaces.json` 旁边的 `names.json`：升级换程序、常驻进程重启以后接回来的会话
//! （编号和开出来的时刻都对得上的）照旧。会话没了就去掉。

use crate::sync::LockExt as _;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context as _, Result};
use fr_core::tf;

use fr_core::protocol::{SESSION_NAME_MAX, SessionStart, TermInfo};
use fr_core::schedule::Wall;
use fr_core::session_name::{Item, TaskOf, labels};
use fr_core::worktree::Made;
use serde::{Deserialize, Serialize};

/// 记下的开出来的时刻和列表里倒推的差这么多秒以内算同一个会话（列表里只有「开了多久」）
const SLACK: u64 = 3;
/// 列表里没有的会话，记下的名字开出来这么久以后才去掉：刚开的会话还没放进列表
const KEEP_NEW: u64 = 60;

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
}

impl Entry {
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
    }
}

/// 起名字用到的、会话以外的：主机的预设、在跑的定时任务、主机现在的本地时间。
#[derive(Default)]
pub struct Context {
    pub presets: Vec<fr_core::preset::Preset>,
    pub runs: Vec<RunOf>,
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
}

impl Names {
    /// 读 `path` 里记下的，之后的改动写回去。没有的从空的开始；坏了的改名留着，从空的开始；读不了的
    /// 先不写（见 [`Self::write`]）。
    pub fn load(&self, path: PathBuf) {
        match read_file(&path) {
            Ok(read) => *self.map.locked() = read,
            Err(Unread::Broken(err)) => {
                crate::daemon::log(&format!("{} 已损坏，改名留着：{err}", path.display()));
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
            }
            Err(Unread::Failed(err)) => {
                crate::daemon::log(&format!("无法读取 {}：{err}", path.display()));
                *self.unread.locked() = true;
            }
        }
        *self.path.locked() = Some(path);
    }

    /// 常驻进程要停了：之后会话一个个关掉、从列表里消失，记下的不跟着去掉。存成休眠的那些下次
    /// 启动还在原处，名字、预设、工作树照这里记的接回去。
    pub fn freeze(&self) {
        (self.frozen).store(true, std::sync::atomic::Ordering::Release);
    }

    /// 新开的会话：记下开它时给的名字、预设、为它新建的工作树和点名要的 shell（都没有就不记）。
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
            created,
            name: clean(name),
            start,
            made,
            no_sleep: false,
            shell: shell.to_vec(),
        };
        let mut map = self.map.locked();
        match entry.empty() {
            true => drop(map.remove(id)),
            false => drop(map.insert(id.to_string(), entry)),
        }
        self.save(&mut map);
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

    /// 会话 `id`（`created` 时开的）设了不自动休眠。
    pub fn no_sleep(&self, id: &str, created: u64) -> bool {
        let map = self.map.locked();
        (map.get(id)).is_some_and(|entry| entry.matches(created) && entry.no_sleep)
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
        let mut entry = old.clone().unwrap_or(Entry {
            created,
            name: String::new(),
            start: None,
            made: None,
            no_sleep: false,
            shell: Vec::new(),
        });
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

    /// 列表里的会话填上记下的名字、预设，去掉列表里已经没有的会话的，再算好列表里写的名字。
    /// `now`：这一刻（1970 年以来的秒数），按「开了多久」倒推开出来的时刻。
    pub fn apply(&self, list: &mut [TermInfo], context: &Context, now: u64) {
        {
            let mut map = self.map.locked();
            let before = map.len();
            if !self.frozen.load(std::sync::atomic::Ordering::Acquire) {
                map.retain(|id, entry| {
                    list.iter().any(|info| info.term == *id) || now < entry.created + KEEP_NEW
                });
            }
            for info in list.iter_mut() {
                let created = now.saturating_sub(info.age);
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
            crate::daemon::log(&format!("无法保存会话的名字：{err:#}"));
        }
    }

    /// 写回文件（没设文件的只在内存里）。启动时读不了的先再读一次，读到了把文件里有、内存里没有的
    /// 合进来再写；还读不了报错，不盖掉它。
    fn write(&self, map: &mut BTreeMap<String, Entry>) -> Result<()> {
        let Some(path) = self.path.locked().clone() else {
            return Ok(());
        };
        let mut unread = self.unread.locked();
        if *unread {
            match read_file(&path) {
                Ok(read) => {
                    for (id, entry) in read {
                        map.entry(id).or_insert(entry);
                    }
                    *unread = false;
                }
                Err(Unread::Broken(_)) => *unread = false,
                Err(Unread::Failed(err)) => {
                    return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
                }
            }
        }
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

    #[test]
    fn 起名_重名加序号_改回默认() {
        let names = Names::default();
        let key2 = fr_core::task::term_key("c:/a", 2);
        let mut list = [info("t1", "c:/a", 10), info("t2", &key2, 5)];
        names.apply(&mut list, &Context::default(), 1000);
        assert_eq!([&list[0].label, &list[1].label], ["pwsh", "pwsh #2"]);
        assert!(names.set("t2", 995, Some("  后端  "), None, None).unwrap());
        assert!(
            !names.set("t2", 996, Some("后端"), None, None).unwrap(),
            "没变"
        );
        names.apply(&mut list, &Context::default(), 1001);
        assert_eq!(
            (list[1].name.as_str(), list[1].label.as_str()),
            ("后端", "后端")
        );
        assert!(names.set("t2", 995, Some(""), None, None).unwrap());
        let mut list = [info("t1", "c:/a", 11), info("t2", &key2, 6)];
        names.apply(&mut list, &Context::default(), 1001);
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
        names.apply(&mut list, &Context::default(), 1005);
        assert_eq!(list[0].start.as_ref(), Some(&start));
        assert_eq!(list[0].label, "codex");
        // 常驻进程重启以后又开了一个 t1（开出来的时刻对不上）：不是它
        let mut list = [info("t1", "c:/a", 5)];
        names.apply(&mut list, &Context::default(), 9000);
        assert_eq!(list[0].start, None);
        assert_eq!(list[0].label, "pwsh");
        // 程序没起来：不再算预设的，起的名字留着
        names.opened("t2", 9000, "前端", Some(start.clone()), None, &[]);
        assert!(names.set("t2", 9000, None, Some(None), None).unwrap());
        let mut list = [info("t2", "c:/a", 1)];
        names.apply(&mut list, &Context::default(), 9001);
        assert_eq!(
            (list[0].start.as_ref(), list[0].label.as_str()),
            (None, "前端")
        );
        // 列表里没有、开了一会儿的去掉
        names.apply(&mut [], &Context::default(), 9100);
        assert!(names.map.locked().is_empty());
    }

    #[test]
    fn 常驻进程在停_列表里没了的不去掉() {
        let names = Names::default();
        let start = SessionStart::command("codex");
        names.opened("t1", 1000, "后端", Some(start), None, &[]);
        names.opened("t2", 1000, "前端", None, None, &[]);
        // 平时：列表里没了的（开出来超过一分钟）去掉
        names.apply(&mut [info("t1", "c:/a", 500)], &Context::default(), 1500);
        assert_eq!(names.name("t2", 1000), "");
        // 在停：会话都关了、列表空了，记下的留给下次启动
        names.freeze();
        names.apply(&mut [], &Context::default(), 1600);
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
        names.apply(&mut list, &Context::default(), 3005);
        assert!(list[0].no_sleep);
        assert!(names.set("t5", 3000, None, None, Some(false)).unwrap());
        assert!(names.map.locked().is_empty(), "什么都没记的不留");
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
        names.apply(&mut list, &Context::default(), 101);
        assert_eq!(list[0].name, "", "没写成的不算改了");
        // 后来读得到了（这里是删掉了）：照常写
        std::fs::remove_dir_all(&blocked).unwrap();
        assert!(names.set("t2", 100, Some("后端"), None, None).unwrap());
        assert!(blocked.exists());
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
        again.apply(&mut list, &Context::default(), 2001);
        assert_eq!(list[0].label, "构建");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
