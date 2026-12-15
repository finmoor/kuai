//! 网页端的 Rust 核心，编成 WebAssembly 给浏览器里的界面用（见 `Cargo.toml` 的说明）。
//!
//! 给界面的是两个对象，进出都是 JSON 文字：
//!
//! - [`Host`]：一台主机的会话列表、归档、定时任务。把 `events.subscribe` 推来的每一条原样交进来
//!   （[`Host::event`]），要画的时候取分好组、算好状态的那一份。
//! - [`Chat`]：一个打开着的对话会话。把 `chat.watch` 推来的每一条交进来，取排好的行。
//!
//! 连接、请求、订阅在界面那边（TypeScript）；这里不碰网络，也不存东西（「看过」由界面存进浏览器）。

pub mod board;
pub mod chat;
pub mod tasks;

use std::collections::HashMap;

use anyhow::Result;
use fr_core::events::{Event, Items, StateFeed, Topic};
use fr_core::i18n::Lang;
use fr_core::protocol::{Archived, TermInfo};
use fr_core::tasks::TaskFile;
use serde::Serialize;
use wasm_bindgen::prelude::*;
use web_time::Instant;

use board::Board;
use chat::ChatState;

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

fn bad(err: impl std::fmt::Display) -> JsError {
    JsError::new(&format!("{err:#}"))
}

/// 界面的语言（`zh-CN`、`en`）：状态、提示这些由核心写的字照它写。
#[wasm_bindgen]
pub fn set_lang(code: &str) {
    if let Some(lang) = Lang::parse(code) {
        fr_core::i18n::set_lang(lang);
    }
}

/// 核心的版本：和 kuaid、电脑版同一个版本号。
#[wasm_bindgen]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

/// 网页连上来以后能不能调用这个方法（和网关用同一张名单，界面据此决定显示哪些功能）。
#[wasm_bindgen]
pub fn method_allowed(method: &str) -> bool {
    fr_core::web::method_allowed(method)
}

/// 一台主机。
#[wasm_bindgen]
pub struct Host {
    board: Board,
    state: StateFeed,
    sessions: Items,
    archives: Items,
    tasks: Items,
    /// 常驻进程以 root 运行（握手时报的）
    root: bool,
    online: bool,
}

#[wasm_bindgen]
impl Host {
    /// `seen`：这个浏览器上次记下的「看过」（[`Host::seen`] 给的 JSON），没记过给 `undefined`。
    /// `os`、`machine`、`root` 是握手（`hello`）的结果里的。
    #[wasm_bindgen(constructor)]
    pub fn new(seen: Option<String>, os: &str, machine: &str, root: bool) -> Host {
        let seen: Option<HashMap<String, u64>> =
            seen.and_then(|text| serde_json::from_str(&text).ok());
        let windows = os == "windows";
        let mut board = Board::new(seen, windows);
        board.set_machine(machine.to_string());
        Host {
            board,
            state: StateFeed::new(windows),
            sessions: Items::default(),
            archives: Items::default(),
            tasks: Items::default(),
            root,
            online: true,
        }
    }

    /// 连着没有：断开时状态都写成不确定。
    pub fn set_online(&mut self, online: bool) {
        self.online = online;
    }

    /// `events.subscribe` 推来的一条。返回是哪个主题（`state`、`sessions`、`archives`、`tasks`）。
    pub fn event(&mut self, text: &str) -> Result<String, JsError> {
        let event: Event = serde_json::from_str(text).map_err(bad)?;
        let topic = event.topic;
        self.apply(event).map_err(bad)?;
        Ok(serde_json::to_value(topic)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default())
    }

    /// 在这个浏览器里看了这个会话。
    pub fn see(&mut self, id: &str) {
        self.board.see(id);
    }

    /// 「看过」变了的话给出整份（JSON），界面存起来；没变是 `undefined`。
    pub fn seen(&mut self) -> Option<String> {
        self.board.take_dirty().then(|| json(self.board.seen()))
    }

    /// 按仓库分好组的会话。
    pub fn groups(&self) -> String {
        json(&self.board.groups(self.online))
    }

    /// 归档，按仓库分组。
    pub fn archive_groups(&self) -> String {
        json(&self.board.archive_groups())
    }

    /// 要人处理的、有新回复的各有几个：`[要处理, 新回复]`。
    pub fn counts(&self) -> Vec<u32> {
        let (needs, unread) = self.board.counts(self.online);
        vec![needs, unread]
    }

    /// 待查看的会话（通知、标签页标题上的数字）。`host`、`name`：这台主机的编号和名称，原样写进每一行。
    pub fn waiting(&self, host: &str, name: &str) -> String {
        json(&self.board.waiting_rows(host, name))
    }

    /// 定时任务。
    pub fn tasks(&self) -> String {
        json(&self.board.tasks(self.online))
    }

    /// 新建会话能选的仓库、目录。
    pub fn repos(&self) -> String {
        json(&self.board.repo_views())
    }

    /// 主机上存的那一份（仓库、工作区、预设、名单），原样给界面。
    pub fn store(&self) -> String {
        json(self.board.store())
    }

    /// 列表里的这个会话（`TermInfo`）；没有是 `undefined`。
    pub fn session(&self, id: &str) -> Option<String> {
        self.board.info(id).map(json)
    }
}

impl Host {
    fn apply(&mut self, event: Event) -> Result<()> {
        match event.topic {
            Topic::State => {
                let store = self.state.apply(event)?.clone();
                self.board.set_store(store);
            }
            Topic::Sessions => {
                self.sessions.apply(event)?;
                // 没再推的那几个，相对的时间加上收到以后过了多久（同 `fr-channel`）
                let list = self.sessions.list_aged::<TermInfo>("session")?;
                let list = (list.into_iter())
                    .map(|(mut info, age)| {
                        let ms = age.as_millis() as u64;
                        info.age += age.as_secs();
                        info.idle_ms = info.idle_ms.map(|idle| idle + ms);
                        info.work_ms = info.work_ms.map(|work| work + ms);
                        info
                    })
                    .collect();
                self.board.set_sessions(list);
            }
            Topic::Archives => {
                self.archives.apply(event)?;
                let list: Vec<Archived> = self.archives.list("archive")?;
                self.board.set_archives(list);
            }
            Topic::Tasks => {
                self.tasks.apply(event)?;
                // 主机的钟按收到的时刻往后数
                let clock = self.tasks.list_aged::<fr_core::tasks::Clock>("clock")?;
                let clock = clock.into_iter().next().map(|(mut clock, age)| {
                    clock.seen = Instant::now().checked_sub(age).unwrap_or(clock.seen);
                    clock
                });
                let file = TaskFile {
                    tasks: self.tasks.list("task")?,
                    runs: self.tasks.list("run")?,
                    clock,
                    root: self.root,
                    ..TaskFile::default()
                };
                self.board.set_tasks(&file);
            }
            _ => {}
        }
        Ok(())
    }
}

/// 一个打开着的对话会话。
#[wasm_bindgen]
pub struct Chat {
    state: ChatState,
}

#[wasm_bindgen]
impl Chat {
    /// `cwd`：会话列表里它的工作目录。
    #[wasm_bindgen(constructor)]
    pub fn new(cwd: &str) -> Chat {
        Chat {
            state: ChatState::new(cwd),
        }
    }

    /// 主机的能力（握手时报的）：能不能撤回排着的话、能不能强制结束和压缩。
    pub fn set_caps(&mut self, unqueue: bool, recover: bool) {
        self.state.can_unqueue = unqueue;
        self.state.can_recover = recover;
    }

    /// 看的是归档：不在干活，没有要回答的事。
    pub fn set_archived(&mut self, archived: bool) {
        self.state.archived = archived;
    }

    /// 正在读更早的对话。
    pub fn set_older(&mut self, older: bool) {
        self.state.older = older;
    }

    /// 刚发出去的话：到会话里之前先淡显着。
    pub fn set_pending(&mut self, text: Option<String>) {
        self.state.pending = text.map(|text| (text, Instant::now()));
    }

    /// `chat.watch` 推来的一条（[`fr_core::agent::Event`]）。
    pub fn event(&mut self, text: &str) -> Result<(), JsError> {
        let event: fr_core::agent::Event = serde_json::from_str(text).map_err(bad)?;
        if let fr_core::agent::Event::Snapshot(snapshot) = &event
            && snapshot.now > 0
        {
            self.state.skew = snapshot.now as i64 - board::now_ms() as i64;
        }
        self.state.chat.apply(event);
        Ok(())
    }

    /// `chat.history` 读来的更早的几条，接在前面。`first`：这几条里第一条是整个会话的第几条。
    pub fn prepend(&mut self, items: &str, first: usize) -> Result<(), JsError> {
        let mut older: Vec<fr_core::agent::Item> = serde_json::from_str(items).map_err(bad)?;
        older.append(&mut self.state.chat.items);
        self.state.chat.items = older;
        self.state.chat.first = first;
        Ok(())
    }

    /// 现在留着的第一条是整个会话的第几条（0：前面没有了）。
    pub fn first(&self) -> usize {
        self.state.chat.first
    }

    /// 排好的行。
    pub fn rows(&mut self) -> String {
        self.state.settle_pending();
        json(&self.state.rows())
    }

    /// 顶上、输入框周围要的：状态、模型、要回答的事。
    pub fn info(&self) -> String {
        json(&self.state.info())
    }

    /// 会话里能换的：模型、思考深度、速度、模式。
    pub fn settings(&self) -> String {
        json(&self.state.settings())
    }

    /// 「显示更早的对话」一次读多少条。
    pub fn history_page() -> usize {
        chat::HISTORY_PAGE
    }
}
