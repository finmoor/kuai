//! 订阅（`events.subscribe`）：消息的格式，和客户端把快照、改动还原成整份的办法（桌面端、命令行
//! 共用）。
//!
//! 每个主题先推快照，之后推改动；`state` 的改动是一串 [`Op`]，别的主题是一个个对象的增、改、删。
//! kuaid 补发不了、客户端跟不上时随时再推一份快照，收到就整份换掉。

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;
use crate::moment::Moment;
use crate::store::{Op, Store};

/// 订阅的主题。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    /// 这台电脑保存的仓库列表、工作区、主机（[`Store`]）
    State,
    /// 定时任务（`task`）、运行记录（`run`）、主机的钟（`clock`）
    Tasks,
    /// 归档的会话（`archive`）
    Archives,
    /// 在跑的会话：终端、SSH、对话（`session`）
    Sessions,
    /// 一个仓库（订阅时给 `repo`）：`head`、`file`、`ref`、`stash`、`worktree`、`submodule`、
    /// `remote`，见 [`crate::repo`]。不补发，每次订阅都从快照开始
    Repo,
    /// 同 [`Topic::Sessions`]，只在状态变了时推（还在不在、名字、程序、钩子、对话的状态和等着回答的、
    /// 休眠、在不在干活），不跟最后一行和「还在输出」：手机在后台用，省电。看 `glance` 能力
    /// （[`crate::protocol::CAP_GLANCE`]）
    Glance,
}

/// `events.subscribe` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Subscribe {
    pub topics: Vec<Topic>,
    /// 各主题上次收到的修订号：kuaid 还留着之后的改动就补发，不然推快照
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub since: BTreeMap<Topic, u64>,
    /// 主题 `repo` 订哪个仓库：路径（工作树的根目录，或者其中的目录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// 主题 `repo` 只要 `head`（分支、上游、计数），不要文件、引用这些：总览用
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub summary: bool,
}

/// 推来的一条。`snapshot`、`changes` 有且只有一个。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub topic: Topic,
    pub rev: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Value>,
    /// 对象主题里顺序变了的种类：这一种现在的全部编号，按顺序
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub order: BTreeMap<String, Vec<String>>,
}

/// 对象主题的一个对象：快照里的一项、改动里的一项（改动里没有 `data` 是删掉）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub kind: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// `state` 主题的改动。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateChanges {
    pub ops: Vec<Op>,
}

fn malformed() -> anyhow::Error {
    anyhow::anyhow!(tr("常驻进程返回的结果格式错误"))
}

/// 客户端这边的一个对象主题：收到的快照、改动还原成整份。
#[derive(Debug, Default)]
pub struct Items {
    pub rev: u64,
    order: BTreeMap<String, Vec<String>>,
    map: HashMap<(String, String), Value>,
    /// 各个对象是什么时候收到的
    seen: HashMap<(String, String), Moment>,
}

impl Items {
    /// 照做一条。格式不对报错，调用方重新订阅。
    pub fn apply(&mut self, event: Event) -> Result<()> {
        match (event.snapshot, event.changes) {
            (Some(snapshot), _) => {
                let items: Vec<Item> = serde_json::from_value(snapshot).map_err(|_| malformed())?;
                self.order.clear();
                self.map.clear();
                self.seen.clear();
                for item in items {
                    let data = item.data.ok_or_else(malformed)?;
                    self.order
                        .entry(item.kind.clone())
                        .or_default()
                        .push(item.id.clone());
                    self.seen
                        .insert((item.kind.clone(), item.id.clone()), Moment::now());
                    self.map.insert((item.kind, item.id), data);
                }
            }
            (None, Some(changes)) => {
                let items: Vec<Item> = serde_json::from_value(changes).map_err(|_| malformed())?;
                for item in items {
                    // 顺序另给了的种类，最后整个换掉
                    let ordered = event.order.contains_key(&item.kind);
                    let key = (item.kind, item.id);
                    match item.data {
                        Some(data) => {
                            self.seen.insert(key.clone(), Moment::now());
                            if self.map.insert(key.clone(), data).is_none() && !ordered {
                                self.order.entry(key.0).or_default().push(key.1);
                            }
                        }
                        None => {
                            self.map.remove(&key);
                            self.seen.remove(&key);
                            if let Some(ids) = self.order.get_mut(&key.0).filter(|_| !ordered) {
                                ids.retain(|id| *id != key.1);
                            }
                        }
                    }
                }
                self.order.extend(event.order);
            }
            (None, None) => bail!(malformed()),
        }
        self.rev = event.rev;
        Ok(())
    }

    /// 会话主题里顺带推的「主机上另有的 AI 程序、哪些程序能开成对话」（种类 `programs`，主机上的插件
    /// 变了就推）：记进程序表（[`crate::program::hosted`]）。`machine`：这条连接连的是哪台（握手时说的），
    /// `here`：直接连着的那台（[`crate::program::hosted_here`]）。
    pub fn note_programs(&self, machine: &str, here: bool) {
        let listed = self.list::<crate::program::Hosted>("programs");
        for hosted in listed.iter().flatten() {
            match here {
                true => crate::program::hosted_here(machine, hosted),
                false => crate::program::hosted(machine, hosted),
            }
        }
    }

    /// 一种对象，按顺序，读成 `T`。
    pub fn list<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let Some(ids) = self.order.get(kind) else {
            return Ok(Vec::new());
        };
        ids.iter()
            .filter_map(|id| self.map.get(&(kind.to_string(), id.clone())))
            .map(|data| serde_json::from_value(data.clone()).map_err(|_| malformed()))
            .collect()
    }

    /// 同 [`Self::list`]，另给每个收到多久了：会话的 `idle_ms` 这类相对的时间，没变的那几样 kuaid
    /// 不再推，要加上它。
    pub fn list_aged<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<(T, Duration)>> {
        let Some(ids) = self.order.get(kind) else {
            return Ok(Vec::new());
        };
        ids.iter()
            .filter_map(|id| {
                let key = (kind.to_string(), id.clone());
                let age = (self.seen.get(&key)).map_or(Duration::ZERO, |at| at.elapsed());
                self.map.get(&key).map(|data| (data, age))
            })
            .map(|(data, age)| {
                let item = serde_json::from_value(data.clone()).map_err(|_| malformed())?;
                Ok((item, age))
            })
            .collect()
    }

    /// 同 [`Self::list`]，连编号一起：（编号，内容）。
    pub fn entries<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<(String, T)>> {
        let Some(ids) = self.order.get(kind) else {
            return Ok(Vec::new());
        };
        ids.iter()
            .filter_map(|id| {
                let data = self.map.get(&(kind.to_string(), id.clone()))?;
                Some((id, data))
            })
            .map(|(id, data)| {
                let item = serde_json::from_value(data.clone()).map_err(|_| malformed())?;
                Ok((id.clone(), item))
            })
            .collect()
    }

    /// 只有一个的那种（`clock`，编号为空）。
    pub fn one<T: DeserializeOwned>(&self, kind: &str) -> Result<Option<T>> {
        Ok(self.list(kind)?.into_iter().next())
    }
}

/// 客户端这边的 `state` 主题。`windows`：主机是 Windows（改动照主机的规则做，路径不分大小写）。
#[derive(Debug)]
pub struct StateFeed {
    pub rev: u64,
    store: Option<Store>,
    windows: bool,
}

impl StateFeed {
    pub fn new(windows: bool) -> StateFeed {
        StateFeed {
            rev: 0,
            store: None,
            windows,
        }
    }

    /// 照做一条，返回现在的整份。格式不对、改动做不了报错，调用方重新订阅。
    pub fn apply(&mut self, event: Event) -> Result<&Store> {
        match (event.snapshot, event.changes) {
            (Some(snapshot), _) => {
                self.store = Some(serde_json::from_value(snapshot).map_err(|_| malformed())?);
            }
            (None, Some(changes)) => {
                let changes: StateChanges =
                    serde_json::from_value(changes).map_err(|_| malformed())?;
                let store = self.store.as_mut().ok_or_else(malformed)?;
                store.apply(&changes.ops, self.windows)?;
            }
            (None, None) => bail!(malformed()),
        }
        self.rev = event.rev;
        self.store
            .as_ref()
            .context(tr("常驻进程返回的结果格式错误"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(rev: u64, snapshot: Option<Value>, changes: Option<Value>) -> Event {
        Event {
            topic: Topic::Sessions,
            rev,
            snapshot,
            changes,
            order: BTreeMap::new(),
        }
    }

    #[test]
    fn 对象主题_快照之后按改动增删改() {
        let mut items = Items::default();
        let snapshot = json!([
            { "kind": "run", "id": "r2", "data": { "n": 2 } },
            { "kind": "run", "id": "r1", "data": { "n": 1 } },
            { "kind": "clock", "id": "", "data": { "now": 1 } },
        ]);
        items.apply(event(3, Some(snapshot), None)).unwrap();
        let runs: Vec<Value> = items.list("run").unwrap();
        assert_eq!(runs, [json!({ "n": 2 }), json!({ "n": 1 })]);

        // 改一个、删一个、钟换新的：没给顺序就保持原来的
        let changes = json!([
            { "kind": "run", "id": "r1", "data": { "n": 10 } },
            { "kind": "clock", "id": "", "data": { "now": 2 } },
        ]);
        items.apply(event(4, None, Some(changes))).unwrap();
        assert_eq!(items.list::<Value>("run").unwrap()[1], json!({ "n": 10 }));
        assert_eq!(
            items.one::<Value>("clock").unwrap(),
            Some(json!({ "now": 2 }))
        );

        // 新的排在前面：顺序另给
        let mut add = event(
            5,
            None,
            Some(json!([{ "kind": "run", "id": "r3", "data": { "n": 3 } }])),
        );
        add.order
            .insert("run".into(), vec!["r3".into(), "r2".into(), "r1".into()]);
        items.apply(add).unwrap();
        let ns: Vec<i64> = (items.list::<Value>("run").unwrap().iter())
            .map(|run| run["n"].as_i64().unwrap())
            .collect();
        assert_eq!(ns, [3, 2, 10]);

        let gone = event(6, None, Some(json!([{ "kind": "run", "id": "r2" }])));
        items.apply(gone).unwrap();
        assert_eq!(items.list::<Value>("run").unwrap().len(), 2);
        assert_eq!(items.rev, 6);

        // 再来一份快照：整份换掉
        items.apply(event(9, Some(json!([])), None)).unwrap();
        assert!(items.list::<Value>("run").unwrap().is_empty());
    }

    #[test]
    fn 主机状态_按改动照做() {
        let mut feed = StateFeed::new(false);
        let store = Store::default();
        let snapshot = Event {
            topic: Topic::State,
            ..event(1, Some(serde_json::to_value(&store).unwrap()), None)
        };
        feed.apply(snapshot).unwrap();
        let ops = vec![Op::AddRepo {
            path: "/srv/demo".into(),
        }];
        let changes = Event {
            topic: Topic::State,
            ..event(2, None, Some(json!({ "ops": ops })))
        };
        let now = feed.apply(changes).unwrap();
        let mut want = store.clone();
        want.apply(&ops, false).unwrap();
        assert_eq!(*now, want);
        assert_eq!(feed.rev, 2);
        // 没有快照就来改动：格式不对
        let mut fresh = StateFeed::new(false);
        assert!(
            fresh
                .apply(event(1, None, Some(json!({ "ops": [] }))))
                .is_err()
        );
    }
}
