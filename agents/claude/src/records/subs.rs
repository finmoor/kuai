//! 子任务的记录：`<会话号>/subagents/agent-<编号>.jsonl`，旁边的 `agent-<编号>.meta.json` 记着是主对话里
//! 哪次调用起的（`toolUseId`）、做完没有（`finished`，不是每个都写：还看最后一条回答是不是说完了）。
//! 最后的报告经 `SubagentHandback` 这个调用交回（更早的版本是最后一段话）。2.1.353 上核对过。
//!
//! 读出子任务一步步调了什么工具、最后答了什么，挂到起它的那次调用上（[`super::Book`]）。子任务自己
//! 再起的子任务（`toolUseId` 指着子任务里的调用）在主对话里对不上，只在上一层里算一步。

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use fr_core::agent::{Item, ItemStatus, Sub};
use serde::Deserialize;
use serde_json::Value;

use crate::tools;

/// 挂到调用上的最多这么多步（留最近的）
const STEPS: usize = 50;
/// 子任务交回报告的调用：不算一步
const HANDBACK: &str = "SubagentHandback";
/// 记录这么久没动的子任务不再去看它的 `meta.json`
const IDLE: std::time::Duration = std::time::Duration::from_secs(600);

/// 一个会话的各个子任务。
#[derive(Default)]
pub struct Subs {
    dir: PathBuf,
    /// 文件名去掉后缀（`agent-<编号>`）→ 读到的
    subs: HashMap<String, Task>,
}

/// 一个子任务读到的。
#[derive(Default)]
pub struct Task {
    /// 主对话里起它的那次调用
    pub call: String,
    /// `meta.json` 里写着做完了
    finished: bool,
    /// 最后一条回答说完了（没有再调工具）
    ended: bool,
    offset: u64,
    steps: Vec<Item>,
    /// 等结果的调用：编号 → 在 `steps` 里的位置
    waiting: HashMap<String, usize>,
    /// 最后说的一段话
    report: String,
}

#[derive(Deserialize)]
struct Meta {
    #[serde(rename = "toolUseId")]
    call: Option<String>,
    #[serde(default)]
    finished: bool,
}

/// 一行里先读的这几样（请求的存档这类很大的行不展开）。
#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type")]
    kind: Option<String>,
    uuid: Option<String>,
}

impl Subs {
    /// `record` 是会话的记录文件（`<会话号>.jsonl`）。
    pub fn new(record: &Path) -> Subs {
        Subs {
            dir: record.with_extension("").join("subagents"),
            subs: HashMap::new(),
        }
    }

    /// 读新增的。有变化返回 true。
    pub fn refresh(&mut self) -> bool {
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return false;
        };
        let mut moved = false;
        for entry in dir.flatten() {
            let name = entry.file_name();
            let Some(stem) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".meta.json"))
            else {
                continue;
            };
            let record = self.dir.join(format!("{stem}.jsonl"));
            let stat = std::fs::metadata(&record).ok();
            let len = stat.as_ref().map_or(0, |meta| meta.len());
            // 记录没再长，做完了或者好一阵没动了（没写做完的、中途断了的）：不用看
            let idle = (stat.and_then(|meta| meta.modified().ok()))
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|since| since > IDLE);
            let known = self.subs.get(stem);
            if known.is_some_and(|task| task.offset == len && (task.done() || idle)) {
                continue;
            }
            let meta = std::fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Meta>(&bytes).ok());
            let Some(Meta {
                call: Some(call),
                finished,
            }) = meta
            else {
                continue;
            };
            let task = self.subs.entry(stem.to_string()).or_default();
            moved |= task.call != call || task.finished != finished;
            task.call = call;
            task.finished = finished;
            moved |= task.feed(&record);
        }
        moved
    }

    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.subs.values()
    }
}

impl Task {
    fn done(&self) -> bool {
        self.finished || self.ended
    }

    /// 读新增的行。有变化返回 true。
    fn feed(&mut self, path: &Path) -> bool {
        let Ok(mut file) = File::open(path) else {
            return false;
        };
        let len = file.metadata().map_or(0, |meta| meta.len());
        // 变短了：不是原来那一份，从头再读
        if len < self.offset {
            *self = Task {
                call: std::mem::take(&mut self.call),
                finished: self.finished,
                ..Task::default()
            };
        }
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let mut reader = BufReader::with_capacity(256 * 1024, &mut file);
        let mut line = Vec::new();
        let mut read = false;
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            // 没写完的一行：下次再读
            if line.last() != Some(&b'\n') {
                break;
            }
            self.offset += line.len() as u64;
            read |= self.line(&line);
        }
        read
    }

    /// 一行：调用记成一步，结果放回那一步，说的话记下最后一段。有变化返回 true。
    fn line(&mut self, line: &[u8]) -> bool {
        let Ok(head) = serde_json::from_slice::<Head>(line) else {
            return false;
        };
        let kind = head.kind.as_deref();
        if head.uuid.is_none() || !matches!(kind, Some("assistant" | "user")) {
            return false;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return false;
        };
        let at = (value["timestamp"].as_str())
            .and_then(fr_core::quota::parse_time_ms)
            .unwrap_or_default();
        // 说完了：最后一条回答不再调工具，或者交回了报告；之后又来了话（接着派活）就不算
        let content = &value["message"]["content"];
        let mut ended = match kind {
            Some("assistant") => value["message"]["stop_reason"] == "end_turn",
            _ if content.is_string() => false,
            _ => self.ended,
        };
        let mut changed = false;
        for block in content.as_array().into_iter().flatten() {
            match (kind, block["type"].as_str()) {
                (Some("assistant"), Some("tool_use")) if block["name"] == HANDBACK => {
                    let report = block["input"]["message"].as_str().unwrap_or_default();
                    self.report = report.trim().to_string();
                    ended = true;
                }
                (Some("user"), Some("text")) => ended = false,
                (Some("assistant"), Some("tool_use")) => {
                    let Some(id) = block["id"].as_str() else {
                        continue;
                    };
                    let name = block["name"].as_str().unwrap_or_default();
                    self.waiting.insert(id.to_string(), self.steps.len());
                    self.steps.push(Item {
                        id: id.to_string(),
                        turn: 0,
                        at,
                        end: None,
                        status: ItemStatus::Running,
                        body: tools::step_body(name, &block["input"]),
                    });
                    changed = true;
                }
                (Some("assistant"), Some("text")) => {
                    let text = block["text"].as_str().unwrap_or_default().trim();
                    if !text.is_empty() {
                        self.report = text.to_string();
                        changed = true;
                    }
                }
                (Some("user"), Some("tool_result")) => {
                    let id = block["tool_use_id"].as_str().unwrap_or_default();
                    let Some(step) =
                        (self.waiting.remove(id)).and_then(|at| self.steps.get_mut(at))
                    else {
                        continue;
                    };
                    step.status = match block["is_error"] == true {
                        true => ItemStatus::Failed,
                        false => ItemStatus::Done,
                    };
                    step.end = Some(at);
                    changed = true;
                }
                _ => {}
            }
        }
        changed |= self.ended != ended;
        self.ended = ended;
        changed
    }

    /// 挂到调用上的：一共几步、最近的若干步。做完了还没结果的步（被打断的）算停了。
    pub fn sub(&self) -> Sub {
        let from = self.steps.len().saturating_sub(STEPS);
        let mut steps = self.steps[from..].to_vec();
        if self.done() {
            for step in &mut steps {
                if step.status == ItemStatus::Running {
                    step.status = ItemStatus::Stopped;
                }
            }
        }
        Sub {
            total: self.steps.len() as u32,
            steps,
        }
    }

    /// 做完以后最后说的那段话（后台跑的子任务，调用的结果里没有它）。
    pub fn report(&self) -> Option<&str> {
        (self.done() && !self.report.is_empty()).then_some(self.report.as_str())
    }
}
