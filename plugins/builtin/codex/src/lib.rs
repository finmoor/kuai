//! Codex 的 agent 实现。
//!
//! - [`config`]：这次运行用的是哪个目录（`CODEX_HOME`）
//! - [`locate`]：认会话（按目录、建的时刻找它写的那份记录）
//! - [`records`]：读它存的记录（`sessions/年/月/日/rollout-*.jsonl`），出对话的条目
//! - [`sessions`]：列出一个目录下有过的对话
//! - [`search`]：在存着的全部对话里搜字
//! - [`launch`]：启动、恢复的参数表
//! - [`view`]：认画面
//! - [`original`]：批准框里要做的事的原文，在记录里找
//! - [`oneshot`]：问一句、答一句
//!
//! 往终端里写的动作用 kuaid 的默认做法（清单里声明）。

pub mod config;
pub mod launch;
pub mod locate;
pub mod oneshot;
mod original;
pub mod probe;
pub mod records;
pub mod search;
pub mod sessions;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fr_plugin::manifest::Group;
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Reply};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 程序表里的编号。
pub const PROGRAM: &str = "codex";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// 一个开着的会话：kuaid `session.open` 时给的，加上认出来的。
#[derive(Clone)]
struct Open {
    open: SessionOpen,
    /// Codex 的目录
    dir: PathBuf,
    /// 这个进程什么时候起来的（kuaid 没给就从接手的时候算）
    since: u64,
    how: locate::How,
    claim: Option<locate::Claim>,
}

#[derive(Default)]
pub struct Codex {
    sessions: Mutex<HashMap<String, Open>>,
    scan: Mutex<locate::Scan>,
    books: records::Books,
    watches: fr_plugin::watch::Watches,
    originals: original::Originals,
}

impl Codex {
    pub fn new() -> Arc<Codex> {
        Arc::new(Codex::default())
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Open>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn scan(&self) -> std::sync::MutexGuard<'_, locate::Scan> {
        self.scan.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Agent for Codex {
    fn initialize(&self, _init: Initialize, host: fr_plugin::serve::Host) -> Initialized {
        self.watches.start(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        // 画面组不用记：认画面是纯函数
        if open.group != Group::Session {
            return Ok(());
        }
        let kept = Open {
            dir: config::dir(&open.ctx),
            since: match open.started {
                0 => now_ms(),
                started => started,
            },
            how: locate::How::of(&open.argv),
            claim: None,
            open,
        };
        self.sessions().insert(kept.open.at.session.clone(), kept);
        Ok(())
    }

    fn session_close(&self, close: SessionClose) {
        if close.group != Group::Session {
            return;
        }
        let mut sessions = self.sessions();
        if (sessions.get(&close.at.session)).is_some_and(|open| open.open.at.run == close.at.run) {
            sessions.remove(&close.at.session);
            self.watches.drop(&close.at.session);
            self.originals.forget(&close.at.session);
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
        let mut sessions = self.sessions();
        let open = match sessions.get(&ask.at.session) {
            Some(open) if open.open.at.run == ask.at.run => open.clone(),
            _ => return Err(RpcError::stale("没有这个会话").en("No such session")),
        };
        // 用同一个目录的别的终端：认了的不抢，同一个工作目录里还没认出来的要分清
        let place = locate::place_key(&open.open.ctx.cwd);
        let (mut taken, mut rivals) = (HashSet::new(), Vec::new());
        for (id, other) in sessions.iter() {
            if *id == ask.at.session || other.dir != open.dir {
                continue;
            }
            match &other.claim {
                Some(claim) => {
                    taken.insert(claim.conversation.clone());
                }
                None if locate::place_key(&other.open.ctx.cwd) == place => {
                    rivals.push(other.since);
                }
                None => {}
            }
        }
        let (found, claim) = locate::locate(
            &mut self.scan(),
            &locate::Ask {
                home: &open.dir,
                cwd: &open.open.ctx.cwd,
                since: open.since,
                how: &open.how,
                claim: open.claim.as_ref(),
                taken: &taken,
                rivals: &rivals,
                now: now_ms(),
            },
        );
        // 认领过的不会回到「还认不出」
        if let (Some(claim), Some(kept)) = (claim, sessions.get_mut(&ask.at.session)) {
            kept.claim = Some(claim);
        }
        Ok(found)
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let path = match (&ask.at, &ask.reference) {
            (Some(at), _) => {
                let mut sessions = self.sessions();
                let open = match sessions.get_mut(&at.session) {
                    Some(open) if open.open.at.run == at.run => open,
                    _ => return Err(RpcError::stale("没有这个会话").en("No such session")),
                };
                let dir = open.dir.clone();
                match open.claim.as_mut() {
                    // 认出了会话号、记录还没找到：再找一次
                    Some(claim) if claim.path.is_none() => {
                        claim.path = self.scan().find(&dir, &claim.conversation);
                        claim.path.clone()
                    }
                    Some(claim) => claim.path.clone(),
                    None => None,
                }
            }
            // 没在跑的对话：记录找不到就是没了
            (None, Some(reference)) => match sessions::records_of(&mut self.scan(), reference) {
                Some(path) => Some(path),
                None => {
                    return Ok(Records {
                        state: RecordsState::Gone,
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
        // 运行中的：盯着记录文件，变了告诉 kuaid
        let watched = match (&ask.at, &path) {
            (Some(at), Some(path)) => self.watches.watch(at, path, &[]),
            _ => false,
        };
        Ok(Records {
            watched,
            ..self.books.read(path.as_deref(), &ask)
        })
    }

    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        let path = match (&ask.at, &ask.reference) {
            (Some(at), _) => {
                let sessions = self.sessions();
                let open = (sessions.get(&at.session)).filter(|open| open.open.at.run == at.run);
                let open =
                    open.ok_or_else(|| RpcError::stale("没有这个会话").en("No such session"))?;
                open.claim.as_ref().and_then(|claim| claim.path.clone())
            }
            (None, Some(reference)) => sessions::records_of(&mut self.scan(), reference),
            (None, None) => {
                return Err(
                    RpcError::bad_params("没说读哪个对话").en("No conversation to read was given")
                );
            }
        };
        path.and_then(|path| records::image(&path, &ask.id))
            .ok_or_else(|| RpcError::bad_params("没有这张图").en("Image not found"))
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        Ok(sessions::list(&mut self.scan(), &ask))
    }

    fn sessions_search(&self, ask: SearchAsk) -> Reply<Searched> {
        Ok(search::search(&self.scan, &ask))
    }

    fn oneshot(&self, ask: OneshotAsk) -> Reply<Oneshot> {
        oneshot::ask(&ask)
    }

    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        let path = sessions::records_of(&mut self.scan(), &ask.reference).ok_or_else(|| {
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
        let session = &ask.at.session;
        let path =
            (self.sessions().get(session)).and_then(|open| open.claim.as_ref()?.path.clone());
        (self.originals).fill(session, path.as_deref(), ask.screen.cols, &mut view);
        Ok(view)
    }
}

/// 在标准输入输出上服务（`kuaid agent-impl codex-official`）。
pub fn serve() {
    fr_plugin::serve::serve(Codex::new());
}
