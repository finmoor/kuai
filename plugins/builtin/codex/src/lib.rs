//! Codex 的 agent 实现。
//!
//! - [`config`]：这次运行用的是哪个目录（`CODEX_HOME`）
//! - [`locate`]：认会话（按目录、建的时刻找它写的那份记录）
//! - `marks`：回答里夹着的标记换成链接这些
//! - [`records`]：读它存的记录（`sessions/年/月/日/rollout-*.jsonl`），出对话的条目
//! - [`sessions`]：列出一个目录下有过的对话
//! - [`search`]：在存着的全部对话里搜字
//! - [`launch`]：启动、恢复的参数表
//! - [`view`]：认画面
//! - [`original`]：批准框里要做的事的原文，在记录里找
//! - [`oneshot`]：问一句、答一句
//!
//! 往终端里写的动作用 kuaid 的默认做法（清单里声明）。

mod aside;
mod carry;
pub mod config;
mod later;
pub mod launch;
pub mod locate;
mod marks;
pub mod oneshot;
mod original;
pub mod probe;
pub mod records;
pub mod search;
pub mod sessions;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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
    agent: || Codex::new(),
    shelf: false,
}];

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
    /// 输入框底下的字（[`view::foot`]）
    foot: String,
    /// 同时开着几个对话：底下写的名字换了就是换了一个
    several: bool,
}

#[derive(Default)]
pub struct Codex {
    sessions: Mutex<HashMap<String, Open>>,
    /// 各个对话最近是哪个终端认的。它另开了一个、休眠了，也不归同一个目录里的别的终端
    past: Mutex<HashMap<String, String>>,
    scan: Mutex<locate::Scan>,
    books: records::Books,
    watches: fr_plugin::watch::Watches,
    originals: original::Originals,
    sides: aside::Sides,
}

impl Codex {
    pub fn new() -> Arc<Codex> {
        Arc::new(Codex::default())
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Open>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn past(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.past.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 要读很多份记录，可能拿着好几秒。拿着 `sessions` 的时候不要拿它：认画面要 `sessions`，等久了批准不了。
    fn scan(&self) -> std::sync::MutexGuard<'_, locate::Scan> {
        self.scan.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 主对话（记录是 `main`）派出去的子代理 `id` 的记录。
fn sub_of(main: Option<&Path>, id: &str) -> Reply<PathBuf> {
    main.and_then(|main| records::subs::record_of(main, id))
        .ok_or_else(|| RpcError::bad_params("没有这个子会话").en("No such subagent"))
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
            foot: String::new(),
            several: false,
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

    fn carry_apply(&self, ask: CarryAsk) -> Reply<CarryPlan> {
        carry::plan(&ask)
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
        // 从头到尾拿着 `scan`：一个一个认，两个终端不会认成同一个。读记录的时候不拿 `sessions`（见 `scan`）
        let mut scan = self.scan();
        let (mut taken, mut rivals, mut crowded) = (HashSet::new(), Vec::new(), false);
        let open = {
            let sessions = self.sessions();
            let open = match sessions.get(&ask.at.session) {
                Some(open) if open.open.at.run == ask.at.run => open.clone(),
                _ => return Err(RpcError::stale("没有这个会话").en("No such session")),
            };
            // 用同一个目录的别的终端：认了的不抢，同一个工作目录里还没认出来的要分清
            let place = locate::place_key(&open.open.ctx.cwd);
            for (id, other) in sessions.iter() {
                if *id == ask.at.session || other.dir != open.dir {
                    continue;
                }
                let beside = locate::place_key(&other.open.ctx.cwd) == place;
                crowded |= beside;
                match &other.claim {
                    Some(claim) => {
                        taken.insert(claim.conversation.clone());
                    }
                    None if beside => rivals.push(other.since),
                    None => {}
                }
            }
            open
        };
        let past = |all: &HashMap<String, String>| -> HashSet<String> {
            let others = all.iter().filter(|(_, by)| **by != ask.at.session);
            others.map(|(id, _)| id.clone()).collect()
        };
        let past = past(&self.past());
        let (found, claim) = locate::locate(
            &mut scan,
            &locate::Ask {
                home: &open.dir,
                cwd: &open.open.ctx.cwd,
                since: open.since,
                how: &open.how,
                claim: open.claim.as_ref(),
                open: &ask.open,
                foot: &open.foot,
                elsewhere: &ask.elsewhere,
                taken: &taken,
                past: &past,
                rivals: &rivals,
                crowded,
                entered: ask.entered,
                now: now_ms(),
            },
        );
        if let Some(claim) = &claim {
            let by = ask.at.session.clone();
            self.past().insert(claim.conversation.clone(), by);
        }
        if let Some(kept) = self.sessions().get_mut(&ask.at.session)
            && kept.open.at.run == ask.at.run
        {
            // 认领过的不会回到「还认不出」
            kept.claim = claim.or(kept.claim.take());
            kept.several = ask.open.len() > 1;
        }
        Ok(found)
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let path = match (&ask.at, &ask.reference) {
            (Some(at), _) => {
                let (dir, claim) = match self.sessions().get(&at.session) {
                    Some(open) if open.open.at.run == at.run => {
                        (open.dir.clone(), open.claim.clone())
                    }
                    _ => return Err(RpcError::stale("没有这个会话").en("No such session")),
                };
                match claim {
                    // 认出了会话号、记录还没找到：再找一次
                    Some(claim) if claim.path.is_none() => {
                        let path = self.scan().find(&dir, &claim.conversation);
                        if let Some(kept) = self.sessions().get_mut(&at.session)
                            && kept.open.at.run == at.run
                            && let Some(kept) = kept.claim.as_mut()
                            && kept.conversation == claim.conversation
                        {
                            kept.path = path.clone();
                        }
                        path
                    }
                    claim => claim.and_then(|claim| claim.path),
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
        if !ask.sub.is_empty() {
            let path = sub_of(path.as_deref(), &ask.sub)?;
            return Ok(self.books.read(Some(&path), &ask));
        }
        let read = self.books.read(path.as_deref(), &ask);
        // 运行中的：盯着记录文件（和还在做的子代理的），变了告诉 kuaid
        let watched = match (&ask.at, &path) {
            (Some(at), Some(path)) => self.watches.watch(at, path, &self.books.outside(path)),
            _ => false,
        };
        Ok(Records { watched, ..read })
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
        let path = match ask.sub.is_empty() {
            true => path,
            false => Some(sub_of(path.as_deref(), &ask.sub)?),
        };
        path.and_then(|path| records::image(&path, &ask.id))
            .ok_or_else(|| RpcError::bad_params("没有这张图").en("Image not found"))
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        Ok(sessions::list(&self.scan, &ask))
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

    fn quota_reset(&self, ask: QuotaResetAsk) -> Reply<fr_core::quota::Reset> {
        probe::quota_reset(&ask)
    }

    fn view(&self, ask: ViewAsk) -> Reply<View> {
        let mut view = view::view(&ask.screen);
        let session = &ask.at.session;
        let foot = view::foot(&ask.screen);
        let mut main = None;
        let now = ask.at.run;
        let mut sessions = self.sessions();
        let open = sessions
            .get_mut(session)
            .filter(|open| open.open.at.run == now);
        let path = open.and_then(|open| {
            let claim = open.claim.as_ref();
            main = claim.map(|claim| (open.dir.clone(), claim.conversation.clone()));
            if !foot.is_empty() && open.foot != foot {
                open.foot = foot;
                view.rebind = open.several;
            }
            open.claim.as_ref()?.path.clone()
        });
        drop(sessions);
        let cols = view::columns(&ask.screen);
        (self.originals).fill(session, path.as_deref(), cols, &mut view);
        if view::side_chat(&ask.screen)
            && let Some((home, conversation)) = main
        {
            view.aside = self.sides.latest(&home, &conversation);
            // 画完了、记录还没写完的，屏幕不再变也再看
            if view.aside.as_ref().is_some_and(|aside| aside.busy) {
                view.ttl_ms = 300;
            }
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// 开着代理列表时命令照对话那一栏的宽度折行：对得上记录里的原文，批准的是整条、写得出在哪个目录里运行。
    #[test]
    fn 开着侧栏时_折了行的命令也找得到原文() {
        let sample = include_str!("../samples/0.179.0/agents-approve.json");
        let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
        let mut screen: Screen = serde_json::from_value(sample["screen"].clone()).unwrap();
        let command = "cargo test --workspace --all-features -- --skip needs_network --skip \
                       takes_a_very_long_time --test-threads 4 --nocapture";
        let at = (screen.lines.iter())
            .position(|line| line.text.contains("$ git push"))
            .unwrap();
        // 列表连着竖线、一个空格是 38 格；右边那一栏一行最多写到倒数第三格
        let list = |row: usize| screen.lines[row].text.chars().take(38).collect::<String>();
        let cut = (command.match_indices(' '))
            .map(|(at, _)| at)
            .take_while(|at| 4 + at <= usize::from(screen.cols) - 38 - 2)
            .last()
            .unwrap();
        let rows = [
            format!("{}  $ {}", list(at), &command[..cut]),
            format!("{}  {}", list(at + 1), &command[cut + 1..]),
        ];
        // 多折出一行：上面的往上挤，挤掉一行空的
        let blank = Line {
            text: list(at + 1),
            ..screen.lines[at + 1].clone()
        };
        assert!(screen.lines.remove(4).text.trim_end().ends_with('│'));
        for (row, text) in rows.into_iter().enumerate() {
            screen.lines[at - 1 + row].text = text;
        }
        screen.lines.insert(at + 1, blank);

        let dir = std::env::temp_dir().join(format!("agent-codex-side-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rollout.jsonl");
        let js = format!("await tools.exec_command({{cmd: {command:?}, workdir: \"/work/app\"}})");
        let call = serde_json::json!({"type": "response_item", "payload": {
            "type": "custom_tool_call", "name": "exec", "call_id": "c1", "input": js}});
        std::fs::write(&path, format!("{call}\n")).unwrap();

        let codex = Codex::new();
        let at = At {
            session: "t1".into(),
            run: 1,
            ..At::default()
        };
        let open = serde_json::json!({ "at": at, "group": Group::Session, "started": 1 });
        codex
            .session_open(serde_json::from_value(open).unwrap())
            .unwrap();
        codex.sessions().get_mut("t1").unwrap().claim = Some(locate::Claim {
            conversation: "01900000-aaaa-7000-8000-000000000001".into(),
            path: Some(path),
            created: 0,
        });
        let ask = codex.view(ViewAsk { at, screen }).unwrap().ask;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((ask.body, ask.guess), (vec![command.to_string()], false));
        assert_eq!(ask.cwd, "/work/app");
    }

    /// 同时开着几个对话的，底下写的会话名换了就是换了一个：马上重新认。
    #[test]
    fn 底下的字换了_同时开着几个的重新认() {
        let sample = include_str!("../samples/0.179.0/agents.json");
        let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
        let screen: Screen = serde_json::from_value(sample["screen"].clone()).unwrap();
        assert!(view::foot(&screen).ends_with(" · go2"));
        // 列表盖住了对话，看不到底下的
        let covered = include_str!("../samples/0.179.0/agents-60.json");
        let covered: serde_json::Value = serde_json::from_str(covered).unwrap();
        let covered: Screen = serde_json::from_value(covered["screen"].clone()).unwrap();
        assert_eq!(view::foot(&covered), "");

        let codex = Codex::new();
        let at = At {
            session: "t1".into(),
            run: 1,
            ..At::default()
        };
        let open = serde_json::json!({ "at": at, "group": Group::Session, "started": 1 });
        codex
            .session_open(serde_json::from_value(open).unwrap())
            .unwrap();
        let mut other = screen.clone();
        for line in &mut other.lines {
            line.text = line.text.replace(" · go2", " · go3");
        }
        let moved = |screen: &Screen| {
            let ask = ViewAsk {
                at: at.clone(),
                screen: screen.clone(),
            };
            codex.view(ask).unwrap().rebind
        };
        // 只开着一个
        assert!(!moved(&screen) && !moved(&other));
        codex.sessions().get_mut("t1").unwrap().several = true;
        assert!(!moved(&other) && moved(&screen) && !moved(&screen));
        assert!(!moved(&covered) && !moved(&screen) && moved(&other));
    }

    /// 存着几千份记录时读一遍要好几秒：这期间照样认画面，不然所有 Codex 终端都批准不了。
    #[test]
    fn 在读记录时_认会话等着_认画面不等() {
        let codex = Codex::new();
        let at = |session: &str| At {
            session: session.into(),
            run: 1,
            ..At::default()
        };
        for session in ["t1", "t2"] {
            let open = serde_json::json!({ "at": at(session), "group": Group::Session,
                "ctx": { "env": { "CODEX_HOME": "/nowhere/codex" } }, "started": 1 });
            codex
                .session_open(serde_json::from_value(open).unwrap())
                .unwrap();
        }
        // 认出了会话号、还没找到记录的：读记录时要去找
        codex.sessions().get_mut("t2").unwrap().claim = Some(locate::Claim {
            conversation: "01900000-aaaa-7000-8000-000000000001".into(),
            path: None,
            created: 0,
        });
        let scan = codex.scan();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                codex.locate(LocateAsk {
                    at: at("t1"),
                    ..LocateAsk::default()
                })
            });
            scope.spawn(|| {
                codex.records_read(RecordsAsk {
                    at: Some(at("t2")),
                    ..RecordsAsk::default()
                })
            });
            std::thread::sleep(Duration::from_millis(200));
            let (done, seen) = std::sync::mpsc::channel();
            scope.spawn(|| {
                let screen = Screen::default();
                let _ = codex.view(ViewAsk {
                    at: at("t1"),
                    screen,
                });
                let _ = { done }.send(());
            });
            let seen = seen.recv_timeout(Duration::from_secs(10));
            drop(scan);
            seen.expect("认画面要等读完记录");
        });
    }
}
