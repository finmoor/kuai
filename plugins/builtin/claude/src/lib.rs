//! Claude Code 的 agent 实现。
//!
//! - [`config`]：这次运行用的是哪个配置目录
//! - [`locate`]：认会话（`sessions/<进程号>.json`）
//! - [`records`]：读它存的记录（`projects/<目录>/<会话号>.jsonl`），出对话的条目
//! - [`sessions`]：列出一个目录下有过的对话
//! - [`search`]：在存着的全部对话里搜字
//! - [`launch`]：启动、恢复的参数表
//! - [`view`]：认画面
//! - [`tools`]：工具调用和结果 → 条目
//! - [`probe`]：起一次程序问能选什么、额度
//! - [`oneshot`]：问一句、答一句
//! - [`plans`]：确认计划时，计划存在哪个文件

pub mod config;
pub mod launch;
pub mod locate;
pub mod oneshot;
pub mod plans;
pub mod probe;
pub mod records;
pub mod search;
pub mod sessions;
pub mod tools;
pub mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fr_plugin::manifest::Group;
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Reply};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: MANIFEST,
    icons: &[],
    agent: || Claude::new(),
    shelf: false,
}];

/// 程序表里的编号。
pub const PROGRAM: &str = "claude";

/// 一个开着的会话：kuaid `session.open` 时给的，加上认出来的。
#[derive(Clone)]
struct Open {
    open: SessionOpen,
    /// 配置目录
    dir: PathBuf,
    /// 上一次认出来的会话号、记录文件
    conversation: Option<String>,
    records: Option<PathBuf>,
}

/// 认画面用到的：配置目录、会话的目录（计划存在哪）。
struct Seen {
    run: u64,
    dir: PathBuf,
    cwd: PathBuf,
    /// 状态行上写过「完全访问」：设置里开的，启动参数上看不出
    full: bool,
}

#[derive(Default)]
pub struct Claude {
    sessions: Mutex<HashMap<String, Open>>,
    screens: Mutex<HashMap<String, Seen>>,
    books: records::Books,
    watches: fr_plugin::watch::Watches,
}

impl Claude {
    pub fn new() -> Arc<Claude> {
        Arc::new(Claude::default())
    }

    fn session(&self, at: &At) -> Reply<Open> {
        let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        match sessions.get(&at.session) {
            Some(open) if open.open.at.run == at.run => Ok(open.clone()),
            _ => Err(RpcError::stale("没有这个会话").en("No such session")),
        }
    }
}

fn no_sub() -> RpcError {
    RpcError::bad_params("没有这个子会话").en("No such subagent")
}

impl Agent for Claude {
    fn initialize(&self, _init: Initialize, host: fr_plugin::serve::Host) -> Initialized {
        self.watches.start(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        let dir = config::dir(&open.ctx, &open.argv);
        if open.group == Group::Screen {
            let mut screens = self.screens.lock().unwrap_or_else(|e| e.into_inner());
            let seen = Seen {
                run: open.at.run,
                dir,
                cwd: PathBuf::from(&open.ctx.cwd),
                full: false,
            };
            screens.insert(open.at.session.clone(), seen);
            return Ok(());
        }
        if open.group != Group::Session {
            return Ok(());
        }
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions.insert(
            open.at.session.clone(),
            Open {
                open,
                dir,
                conversation: None,
                records: None,
            },
        );
        Ok(())
    }

    fn session_close(&self, close: SessionClose) {
        if close.group == Group::Screen {
            let mut screens = self.screens.lock().unwrap_or_else(|e| e.into_inner());
            if (screens.get(&close.at.session)).is_some_and(|seen| seen.run == close.at.run) {
                screens.remove(&close.at.session);
            }
            return;
        }
        if close.group != Group::Session {
            return;
        }
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if (sessions.get(&close.at.session)).is_some_and(|open| open.open.at.run == close.at.run) {
            sessions.remove(&close.at.session);
            self.watches.drop(&close.at.session);
        }
    }

    fn config_resolve(&self, ask: ConfigAsk) -> Reply<ConfigResolved> {
        Ok(config::resolve(&ask.ctx))
    }

    fn launch(&self, ask: LaunchAsk) -> Reply<Plan> {
        launch::plan(&ask, None)
    }

    fn resume(&self, ask: LaunchAsk) -> Reply<Plan> {
        let Some(reference) = ask.reference.clone() else {
            return Err(
                RpcError::bad_params("没给要恢复的对话").en("No conversation to resume was given")
            );
        };
        launch::plan(&ask, Some(&reference))
    }

    fn locate(&self, ask: LocateAsk) -> Reply<Located> {
        let open = self.session(&ask.at)?;
        let mut found = locate::locate(&open.dir, &open.open);
        found.loose = launch::skips(&open.open.argv) || {
            let screens = self.screens.lock().unwrap_or_else(|e| e.into_inner());
            (screens.get(&ask.at.session)).is_some_and(|seen| seen.run == ask.at.run && seen.full)
        };
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(kept) = sessions.get_mut(&ask.at.session) {
            kept.conversation = found.conversation.clone();
            kept.records = locate::records_path(&found.records);
        }
        Ok(found)
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let path = match (&ask.at, &ask.reference) {
            (Some(at), _) => {
                let open = self.session(at)?;
                match (&open.records, &open.conversation) {
                    (Some(path), _) => Some(path.clone()),
                    // 认出了会话号、记录还没建：再找一次
                    (None, Some(conversation)) => {
                        let found = locate::transcript(&open.dir, &open.open.ctx.cwd, conversation);
                        if found.is_some() {
                            let mut sessions =
                                self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(kept) = sessions.get_mut(&at.session) {
                                kept.records = found.clone();
                            }
                        }
                        found
                    }
                    (None, None) => None,
                }
            }
            // 没在跑的对话：记录找不到就是没了（运行中的找不到是还没建）
            (None, Some(reference)) => match sessions::records_of(reference) {
                Some(path) => Some(path),
                None => {
                    return Ok(Records {
                        state: fr_plugin::proto::RecordsState::Gone,
                        ..Records::default()
                    });
                }
            },
            (None, None) => {
                return Err(
                    RpcError::bad_params("没说读哪个对话").en("No conversation to read was given")
                );
            }
        };
        let path = match ask.sub.is_empty() {
            true => path,
            false => match path.and_then(|path| records::sub_record(&path, &ask.sub)) {
                Some(path) => Some(path),
                None => return Err(no_sub()),
            },
        };
        // 运行中的：盯着记录文件和子任务的目录，变了告诉 kuaid
        let at = ask.at.as_ref().filter(|_| ask.sub.is_empty());
        let watched = match (at, &path) {
            (Some(at), Some(path)) => {
                let subs = path.with_extension("").join("subagents");
                self.watches.watch(at, path, &[subs])
            }
            _ => false,
        };
        Ok(Records {
            watched,
            ..self.books.read(path.as_deref(), &ask)
        })
    }

    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        let path = match (&ask.at, &ask.reference) {
            (Some(at), _) => self.session(at)?.records,
            (None, Some(reference)) => sessions::records_of(reference),
            (None, None) => {
                return Err(
                    RpcError::bad_params("没说读哪个对话").en("No conversation to read was given")
                );
            }
        };
        let path = match ask.sub.is_empty() {
            true => path,
            false => path.and_then(|path| records::sub_record(&path, &ask.sub)),
        };
        path.and_then(|path| records::image(&path, &ask.id))
            .ok_or_else(|| RpcError::bad_params("没有这张图").en("Image not found"))
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        Ok(sessions::list(&ask))
    }

    fn sessions_search(&self, ask: SearchAsk) -> Reply<Searched> {
        Ok(search::search(&ask))
    }

    fn oneshot(&self, ask: OneshotAsk) -> Reply<Oneshot> {
        oneshot::ask(&ask)
    }

    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        let path = sessions::records_of(&ask.reference).ok_or_else(|| {
            RpcError::other("找不到这个对话的记录")
                .en("The record of this conversation was not found")
        })?;
        Ok(HandoffPath {
            path: path.to_string_lossy().into(),
            conversation: None,
        })
    }

    fn caps(&self, ask: CapsQuery) -> Reply<fr_core::agent::Caps> {
        probe::caps(&ask.ctx)
    }

    fn quota(&self, ask: QuotaQuery) -> Reply<QuotaRead> {
        probe::quota(&ask.ctx)
    }

    fn view(&self, ask: ViewAsk) -> Reply<View> {
        let mut view = view::view(&ask.screen);
        let mut screens = self.screens.lock().unwrap_or_else(|e| e.into_inner());
        if view.status.mode.as_deref() == Some("full")
            && let Some(seen) = screens.get_mut(&ask.at.session)
        {
            seen.full = true;
        }
        if !view.ask.file.is_empty() {
            let found = (screens.get(&ask.at.session))
                .and_then(|seen| plans::find(&view.ask.file, &seen.dir, &seen.cwd));
            if let Some(file) = found {
                view.ask.file = file.to_string_lossy().into();
            }
        }
        Ok(view)
    }
}
