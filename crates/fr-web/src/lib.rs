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
pub mod quota;
pub mod start;
pub mod task_form;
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

/// 思考深度的编号写成字（空的是「默认」）。
#[wasm_bindgen]
pub fn effort_name(level: &str) -> String {
    fr_core::task_text::effort_label(level)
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

    /// 会话的「⋯」里有什么。`sleeps`：主机有能力 `term_sleep`。
    pub fn session_actions(&self, id: &str, sleeps: bool) -> Option<String> {
        start::session_actions(&self.board, id, sleeps).map(|actions| json(&actions))
    }

    /// 新建页的选项：预设、仓库、工作区。
    pub fn new_form(&self) -> String {
        json(&start::new_form(&self.board))
    }

    /// 预设能选的模型从哪来：`{kind: "ready", choices}`，或者 `{kind: "ask", call}` 要界面去问，问到的
    /// 交给 [`Host::models_from`]。
    pub fn models(&self, preset: &str, chat: bool, refresh: bool) -> Result<String, JsError> {
        (start::models(&self.board, preset, chat, refresh).map(|source| json(&source))).map_err(bad)
    }

    pub fn models_from(&self, preset: &str, chat: bool, result: &str) -> Result<String, JsError> {
        let result = serde_json::from_str(result).map_err(bad)?;
        (start::models_from(&self.board, preset, chat, result).map(|choices| json(&choices)))
            .map_err(bad)
    }

    /// 新建、编辑定时任务的表单里先填好的（[`task_form::Draft`]）；`id` 空着是新建。
    pub fn task_draft(&self, id: &str) -> Result<String, JsError> {
        (task_form::draft(&self.board, id).map(|draft| json(&draft))).map_err(bad)
    }

    /// 表单跟着填的内容变的选项和说明（[`task_form::Look`]）。`host`：这台主机的名称。
    pub fn task_look(&self, draft: &str, host: &str) -> Result<String, JsError> {
        let draft: task_form::Draft = serde_json::from_str(draft).map_err(bad)?;
        Ok(json(&task_form::look(&self.board, &draft, host, self.root)))
    }

    /// 「保存」要调的和存的是哪个任务（[`task_form::Save`]）；填得不对的是错误（说明）。`millis`：现在；
    /// `can_check`：主机认得「运行前检查」。
    pub fn task_save(&self, draft: &str, millis: f64, can_check: bool) -> Result<String, JsError> {
        let draft: task_form::Draft = serde_json::from_str(draft).map_err(bad)?;
        (task_form::save(&self.board, &draft, self.root, millis as u64, can_check)
            .map(|save| json(&save)))
        .map_err(bad)
    }

    /// 不选仓库时请主机建临时目录要调的。
    pub fn dir_ask(&self, preset: &str) -> Result<String, JsError> {
        (start::dir_ask(&self.board, preset).map(|call| json(&call))).map_err(bad)
    }

    /// 「开始」要调的（`chat.open` 或 `term.open`）。`request`：[`start::NewRequest`]；`dir`：仓库、目录
    /// （不选仓库的是主机刚建的）；`listed`：`session.list` 问来的各会话的 `key`（JSON 数组）。
    pub fn start(
        &self,
        request: &str,
        dir: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let request: start::NewRequest = serde_json::from_str(request).map_err(bad)?;
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (start::start(&self.board, &request, dir, listed, cols, rows).map(|call| json(&call)))
            .map_err(bad)
    }

    /// 「继续」一条归档要调的。
    pub fn continue_archive(
        &self,
        archive: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (start::continue_archive(&self.board, archive, listed, cols, rows).map(|call| json(&call)))
            .map_err(bad)
    }

    /// 问额度要带的参数（`quota.get`）；这台主机上没有能查额度的预设是 `undefined`。
    pub fn quota_ask(&self, refresh: bool) -> Option<String> {
        quota::ask(&self.board, refresh).map(|ask| json(&ask))
    }

    /// `quota.get` 问到的排成行。
    pub fn quota_rows(&self, result: &str) -> Result<String, JsError> {
        let got: fr_core::quota::Quota = serde_json::from_str(result).map_err(bad)?;
        Ok(json(&quota::rows(&got)))
    }

    /// 定时任务的一次运行的对话：工作目录和程序；没有这次运行是 `undefined`。
    pub fn run_chat(&self, run: &str) -> Option<String> {
        start::run_chat(&self.board, run).map(|chat| json(&chat))
    }

    /// 一次运行存下的画面多大（没记的是 120×36）：`[列, 行]`。
    pub fn run_size(&self, run: &str) -> Vec<u16> {
        match (self.board.task_run(run)).filter(|run| run.cols > 0 && run.rows > 0) {
            Some(run) => vec![run.cols, run.rows],
            None => vec![120, 36],
        }
    }

    /// 一条归档存下的画面多大（没记的是 120×36）：`[列, 行]`。
    pub fn archive_size(&self, archive: &str) -> Vec<u16> {
        match (self.board.archive(archive)).filter(|info| info.cols > 0 && info.rows > 0) {
            Some(info) => vec![info.cols, info.rows],
            None => vec![120, 36],
        }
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

    /// `chat.watch` 推来的一块（`{"events": [...]}`，每件是 [`fr_core::agent::Event`]）。
    pub fn feed(&mut self, chunk: &str) -> Result<(), JsError> {
        #[derive(serde::Deserialize)]
        struct Chunk {
            #[serde(default)]
            events: Vec<fr_core::agent::Event>,
        }
        let chunk: Chunk = serde_json::from_str(chunk).map_err(bad)?;
        for event in chunk.events {
            if let fr_core::agent::Event::Snapshot(snapshot) = &event
                && snapshot.now > 0
            {
                self.state.skew = snapshot.now as i64 - board::now_ms() as i64;
            }
            self.state.chat.apply(event);
        }
        Ok(())
    }

    /// 只看的一段对话（定时任务的一次运行，`task.turn` 读来的各条）：当成一份闲着的会话。`agent`：
    /// [`Host::run_chat`] 给的程序（JSON，没有是 `null`）。
    pub fn fill(&mut self, agent: &str, items: &str) -> Result<(), JsError> {
        let agent: Option<fr_core::program::Program> = serde_json::from_str(agent).map_err(bad)?;
        let items: Vec<fr_core::agent::Item> = serde_json::from_str(items).map_err(bad)?;
        let mut info = fr_core::agent::Info {
            status: fr_core::agent::Status::Idle,
            cwd: self.state.cwd.clone(),
            ..Default::default()
        };
        if let Some(agent) = agent {
            info.agent = agent;
        }
        let snapshot = fr_core::agent::Snapshot {
            info,
            items,
            ..Default::default()
        };
        (self.state.chat).apply(fr_core::agent::Event::Snapshot(Box::new(snapshot)));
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
