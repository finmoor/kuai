//! 派出去的子代理（`collaboration.spawn_agent`，0.179 上核对过）。
//!
//! - 主对话的记录里有 `SubAgentActivity`：它的会话号、哪一步派的、做完没有、又给它发话了没有。
//! - 它自己的对话是另一份记录，在同一个 `sessions` 里，开头写着 `thread_source: subagent` 和它是谁
//!   （`agent_path`）。带着前文派出去的，前文照抄在开头（只有原文，没有整理好的条目）。
//! - 派它的话在它的记录里是一条 `agent_message`，多半是加密的：读得出才写。
//!
//! 它做了几步、最后答了什么，读它自己的记录，挂到派它的那一步上。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fr_core::agent::{Body, Item, Sub, SubTalk};
use fr_plugin::proto::RecSub;
use serde_json::Value;

use super::{Book, OUTPUT_MAX, tail};
use crate::locate;

/// 挂上去的最多这么多步（留最近的）
const STEPS: usize = 50;
/// 只看最近派的这么多个：从头读一份长记录时，早先的不一个个去翻
const RECENT: usize = 40;
/// 还没找到它的记录：过这么久再找
const AGAIN: Duration = Duration::from_secs(2);
/// 加密的话至少这么长、中间没有空白
const SEALED: usize = 60;

/// 派出去的一个。
pub struct Spawn {
    /// 它的会话号
    pub id: String,
    /// 派它的那一步在第几条
    pub item: usize,
    name: String,
    /// 派它的话的头一行
    title: String,
    at: u64,
    /// 主对话里写着它做完了
    pub done: bool,
    /// 做完了，它自己的记录也收了尾：不用再看
    pub settled: bool,
    book: Option<Box<Book>>,
    looked: Option<Instant>,
}

impl Spawn {
    pub fn new(id: &str, item: usize, name: &str, asked: &str, at: u64) -> Spawn {
        let line = asked.lines().next().unwrap_or_default();
        Spawn {
            id: id.to_string(),
            item,
            name: name.to_string(),
            title: line.chars().take(super::TITLE_MAX).collect(),
            at,
            done: false,
            settled: false,
            book: None,
            looked: None,
        }
    }

    /// 读它的记录里新增的。有变化返回 true。
    fn look(&mut self, home: &Path) -> bool {
        if self.settled {
            return false;
        }
        if self.book.is_none() {
            if self.looked.is_some_and(|at| at.elapsed() < AGAIN) {
                return false;
            }
            self.looked = Some(Instant::now());
            self.book = (locate::record_near(home, &self.id, self.at))
                .map(|path| Box::new(Book::new(&path)));
        }
        let Some(book) = &mut self.book else {
            return false;
        };
        let before = book.epoch;
        book.refresh();
        self.settled = self.done && !book.reader.open;
        book.epoch != before
    }

    fn going(&self) -> bool {
        match &self.book {
            Some(book) => book.reader.open,
            None => !self.done,
        }
    }

    /// 列着的样子。做完了又给它发话的，照它现在这一轮：什么时候开始的、派的什么（读得出的）、做了几步。
    fn listed(&self) -> RecSub {
        let mut talk = SubTalk {
            id: self.id.clone(),
            name: self.name.clone(),
            title: self.title.clone(),
            at: self.at,
            steps: 0,
        };
        let mut last = self.at;
        if let Some(book) = &self.book {
            let reader = &book.reader;
            last = last.max(reader.last);
            talk.at = talk.at.max(reader.started);
            for item in reader.items.iter().map(|entry| &entry.rec.item) {
                match &item.body {
                    _ if item.turn != reader.turn => {}
                    Body::User { text, .. } => {
                        let line = text.lines().next().unwrap_or_default();
                        talk.title = line.chars().take(super::TITLE_MAX).collect();
                    }
                    _ => talk.steps += u32::from(brief(item).is_some()),
                }
            }
        }
        RecSub { talk, last }
    }

    /// 它做的几步、最后答了什么。
    fn made(&self) -> (Sub, String) {
        let items = (self.book.iter()).flat_map(|book| &book.reader.items);
        let mut report = "";
        let mut steps = Vec::new();
        for entry in items {
            match &entry.rec.item.body {
                Body::Assistant { text } => report = text,
                _ => steps.extend(brief(&entry.rec.item)),
            }
        }
        let total = steps.len();
        let sub = Sub {
            id: self.id.clone(),
            total: total as u32,
            steps: steps.split_off(total.saturating_sub(STEPS)),
        };
        (sub, tail(report, OUTPUT_MAX))
    }
}

/// 只留画一行要的；不是工具的是 None。
fn brief(item: &Item) -> Option<Item> {
    let mut item = item.clone();
    match &mut item.body {
        Body::Command {
            command,
            detail,
            output,
            ..
        } => {
            let line = command.lines().next().unwrap_or_default();
            *command = line.chars().take(300).collect();
            detail.clear();
            output.clear();
        }
        Body::Edit { files, output } => {
            files.iter_mut().for_each(|file| file.hunks.clear());
            output.clear();
        }
        Body::Tool {
            input,
            output,
            images,
            sub,
            ..
        } => {
            input.clear();
            output.clear();
            images.clear();
            *sub = None;
        }
        _ => return None,
    }
    Some(item)
}

impl Book {
    /// 派出去的各看一遍，做到哪了写到派它们的那几步上。
    pub(super) fn look_subs(&mut self) {
        let Some(home) = locate::home_of(&self.path) else {
            return;
        };
        let spawns = &mut self.reader.spawns;
        if spawns.is_empty() {
            return;
        }
        let skip = spawns.len().saturating_sub(RECENT);
        let mut moved = Vec::new();
        for (at, spawn) in spawns.iter_mut().enumerate().skip(skip) {
            if spawn.look(&home) {
                moved.push(at);
            }
        }
        let going = (self.reader.spawns.iter().skip(skip))
            .filter(|spawn| spawn.going())
            .map(Spawn::listed);
        let going = Some(going.collect::<Vec<_>>());
        if moved.is_empty() && self.reader.info.subs == going {
            return;
        }
        self.epoch += 1;
        self.reader.epoch = self.epoch;
        if self.reader.info.subs != going {
            self.reader.info.subs = going;
            self.reader.info_changed = self.epoch;
        }
        for at in moved {
            let spawn = &self.reader.spawns[at];
            let ((steps, report), ended) = (spawn.made(), !spawn.going());
            let Some(entry) = self.reader.items.get_mut(spawn.item) else {
                continue;
            };
            if let Body::Tool { sub, output, .. } = &mut entry.rec.item.body {
                *sub = Some(steps);
                if ended {
                    *output = report;
                }
                entry.rec.rev += 1;
                entry.changed = self.epoch;
            }
        }
    }

    /// 还在做的子代理的记录在哪几个目录里。
    pub(super) fn outside(&self) -> Vec<PathBuf> {
        (self.reader.spawns.iter())
            .filter(|spawn| !spawn.settled)
            .filter_map(|spawn| Some(spawn.book.as_ref()?.path.parent()?.to_path_buf()))
            .collect()
    }
}

/// 主对话 `main`（它的记录）派出去的 `id` 的记录。没有、不是它派的是 None。
pub fn record_of(main: &Path, id: &str) -> Option<PathBuf> {
    let path = locate::record_near(&locate::home_of(main)?, id, 0)?;
    // 一个对话派出去的（它们再派的也算）都写着同一个 `session_id`
    let root = |path: &Path| locate::root_of(path);
    (root(&path)? == root(main)?).then_some(path)
}

/// `agent_message`（一个代理给另一个的话）写的什么：去掉前面几行说明。加密的、空的是 None。
pub fn said(message: &Value) -> Option<String> {
    let mut parts = (message["content"].as_array().into_iter().flatten()).filter_map(|part| {
        part["text"]
            .as_str()
            .or_else(|| part["encrypted_content"].as_str())
    });
    let head = parts.next()?;
    let mut text = match head.split_once("Payload:\n") {
        Some((_, rest)) => rest.to_string(),
        None => head.to_string(),
    };
    for part in parts {
        if sealed(part) {
            return None;
        }
        text.push_str(part);
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 是加密的：一长串没有空白的字母数字。
pub fn sealed(text: &str) -> bool {
    text.len() >= SEALED
        && (text.bytes()).all(|b| b.is_ascii_alphanumeric() || b"+/=_-.".contains(&b))
}
