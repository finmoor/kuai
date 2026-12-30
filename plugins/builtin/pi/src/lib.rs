//! pi（<https://pi.dev>）的 agent 实现。
//!
//! - [`launch`]：启动、恢复的参数表，问一句，能选什么；[`commands`]：「/」菜单里列的
//! - [`sessions`]：会话存在哪，这次运行连着哪个，列出对话、搜对话
//! - [`records`]：读记录
//! - [`view`]：认画面
//!
//! 在程序里新开、换到别的对话（`/new`、`/resume`）时记录里不写，看画面才知道，见 [`Run::look`]。

mod carry;
pub mod commands;
pub mod launch;
pub mod records;
pub mod sessions;
pub mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Host, Reply};

use sessions::{Found, Moved, Trace, records_at};
use view::Turned;

/// 只编一次的正则。
macro_rules! re {
    ($pattern:expr $(,)?) => {{
        static RE: std::sync::LazyLock<regex_lite::Regex> =
            std::sync::LazyLock::new(|| regex_lite::Regex::new($pattern).expect($pattern));
        &*RE
    }};
}
use re;

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: MANIFEST,
    icons: &[],
    agent: || Pi::new(),
    shelf: true,
}];

/// 程序表里的编号。
pub const PROGRAM: &str = "pi";

/// 问过版本的，这么久以内不再问：几个终端一起恢复时只问一次
const FRESH: Duration = Duration::from_secs(60);
/// 停在输入框上这么久才算停了：转圈换一种写法时中间会空一下
const RESTED: Duration = Duration::from_millis(1500);
/// 在程序里换了对话时，照屏幕认是哪个：只在最近改过的这么多个里找
const CANDIDATES: usize = 40;

/// 一个终端里的这一次运行。
#[derive(Default)]
struct Run {
    run: u64,
    trace: Trace,
    /// 认出来的会话号；还没有是空的
    conversation: String,
    /// 记录文件：说了第一句话才有
    file: Option<PathBuf>,
    /// 停在输入框上多久了；在干活的没有
    idle: Option<Instant>,
    room: Room,
    /// 开着恢复会话的面板
    picking: bool,
    /// 屏幕上现在有的「换了对话」的记号
    turned: Option<Turned>,
    viewed: bool,
}

/// 上下文一共多大只在屏幕上有。
#[derive(Default)]
struct Room {
    now: u64,
    /// 上次告诉 kuaid 的
    told: u64,
    /// 上次读到的会话信息
    info: RecInfo,
}

impl Room {
    /// 补进会话信息里；变了的再给一次。
    fn fill(&mut self, mut answer: Records) -> Records {
        if let Some(info) = &answer.info {
            self.info = info.clone();
        }
        let due = answer.info.is_some() || self.now != self.told;
        if let Some(context) = self.info.context
            && answer.state == RecordsState::Ok
            && self.now > 0
            && due
        {
            self.told = self.now;
            answer.info = Some(RecInfo {
                context: Some(ContextUse {
                    max: self.now,
                    ..context
                }),
                ..self.info.clone()
            });
        }
        answer
    }
}

impl Run {
    /// 看了一眼屏幕。
    fn look(&mut self, screen: &Screen, seen: &View) {
        self.picking |=
            seen.ask.kind == "dialog" && re!(r"(?i)^Resume Session").is_match(&seen.ask.title);
        // 只看输入框那一屏：开着面板时记号还在屏幕上，关了不算新出现的
        if seen.screen == ScreenKind::Input {
            self.idle = (seen.busy == Tri::No).then(|| self.idle.unwrap_or_else(Instant::now));
            self.room.now = match view::room_of(screen) {
                0 => self.room.now,
                room => room,
            };
            let turned = view::turned(screen, seen);
            let kind = turned.as_ref().map(|(kind, _)| *kind);
            // 屏幕上新出现「新开了对话」「换到了别的对话」、换了一种、或刚从恢复会话的面板出来：从这时起原来那个不算
            // 数了
            if let Some((kind, above)) = turned
                && (self.turned != Some(kind) || (kind == Turned::Resumed && self.picking))
            {
                self.moved(kind, &above);
            }
            (self.turned, self.picking) = (kind, false);
        }
        self.viewed = true;
    }

    /// 在程序里换了对话。`above` 是记号上面各行的字。
    fn moved(&mut self, kind: Turned, above: &[&str]) {
        // 头一屏就带着的（这个插件重起过）：不知道是什么时候换的，从进程起来算
        let since = match (self.viewed, self.trace.started) {
            (false, started @ 1..) => started,
            _ => now(),
        };
        match kind {
            Turned::Fresh => {
                (self.trace.moved, self.trace.guess) = (Moved::Fresh(since), None);
                (self.file, self.conversation) = (None, String::new());
            }
            Turned::Resumed => {
                let recent = sessions::recent(&self.trace.ctx, CANDIDATES);
                let found = sessions::shown(&recent, above, |file| records::said(file, 3));
                if found.is_some() {
                    self.file = found.clone();
                }
                (self.trace.moved, self.trace.guess) = (Moved::Switched(since), found);
            }
        }
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

pub(crate) fn lost() -> RpcError {
    RpcError::new(RpcError::MISSING, "未找到该对话的记录")
        .en("The record of this conversation was not found")
}

#[derive(Default)]
struct Runs {
    /// 会话 → 它的这一次运行
    now: HashMap<String, Run>,
    /// 各个对话最近是哪个会话连着的：它另开了对话、休眠了，也不归同一个目录里的别的终端
    owners: HashMap<String, String>,
}

impl Runs {
    /// `at` 说的那次运行。没收到过它的 `session.open`（这个进程重起过）、已经换成下一次的：回「过期」，kuaid 会重新
    /// 打开。
    fn running(&mut self, at: &At) -> Reply<&mut Run> {
        (self.now.get_mut(&at.session))
            .filter(|run| run.run == at.run)
            .ok_or_else(|| RpcError::stale("没有这个会话").en("No such session"))
    }

    /// 这次运行连着哪个对话。同一个目录里可能开着几个，别的终端的不认。
    fn locate(&mut self, at: &At) -> Reply<Option<Found>> {
        let others = (self.owners.iter()).filter(|(_, by)| **by != at.session);
        let others = others.map(|(id, _)| id.clone()).collect();
        let rivals = (self.now.iter())
            .filter(|(session, run)| **session != at.session && run.conversation.is_empty());
        let rivals: Vec<Trace> = rivals.map(|(_, run)| run.trace.clone()).collect();
        let run = self.running(at)?;
        let held = Some(&*run.conversation).filter(|held| !held.is_empty());
        let found = run.trace.locate(&others, &rivals, held);
        let id = found
            .as_ref()
            .map_or(String::new(), |found| found.id.clone());
        let was = std::mem::replace(&mut run.conversation, id.clone());
        if let Some(found) = &found {
            // 认过一次就定下来，别的对话后来被写了也不换
            if matches!(run.trace.moved, Moved::Switched(_)) {
                run.trace.guess = found.file.clone();
            }
            run.file = found.file.clone();
            // 换过去又换回来的：那个是别的终端的，还给它
            let back = self.owners.insert(id.clone(), at.session.clone());
            if was != id && back.as_ref() == Some(&at.session) {
                self.owners.remove(&was);
            }
        }
        Ok(found)
    }
}

#[derive(Default)]
struct Version {
    asked: Option<Instant>,
    known: Option<String>,
    /// 新开了会话：程序可能更新过
    renew: bool,
}

#[derive(Default)]
pub struct Pi {
    runs: Mutex<Runs>,
    books: records::Books,
    version: Arc<Mutex<Version>>,
    watches: fr_plugin::watch::Watches,
}

impl Pi {
    pub fn new() -> Arc<Pi> {
        Arc::new(Pi::default())
    }

    fn runs(&self) -> MutexGuard<'_, Runs> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 装着的是哪一版。先回手上的，不等：问到了下一次 `locate` 带上。问到了的一直用，新开了会话再问
    /// （[`Version::renew`]）。
    fn version(&self) -> Option<String> {
        let mut version = self.version.lock().unwrap_or_else(|e| e.into_inner());
        let due = version.known.is_none() || version.renew;
        if due && version.asked.is_none_or(|asked| asked.elapsed() >= FRESH) {
            version.renew = false;
            version.asked = Some(Instant::now());
            let into = self.version.clone();
            std::thread::spawn(move || {
                let known = launch::version(&Ctx {
                    program: PROGRAM.into(),
                    ..Ctx::default()
                });
                let mut into = into.lock().unwrap_or_else(|e| e.into_inner());
                into.known = known.or(into.known.take());
            });
        }
        version.known.clone()
    }
}

impl Agent for Pi {
    fn initialize(&self, _init: Initialize, host: Host) -> Initialized {
        self.watches.start(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    /// 一个终端里起了 pi：会话组、画面组各来一次。
    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        let mut runs = self.runs();
        let run = runs.now.entry(open.at.session).or_default();
        if run.run > open.at.run {
            return Ok(());
        }
        if run.run < open.at.run {
            // 上一次运行留下的不要
            *run = Run {
                run: open.at.run,
                ..Run::default()
            };
        }
        let Trace {
            ctx,
            started,
            conversation,
            ..
        } = &mut run.trace;
        // 只有会话组带着变量
        ctx.env.extend(open.ctx.env);
        ctx.home = open.ctx.home;
        if !open.ctx.cwd.is_empty() {
            ctx.cwd = open.ctx.cwd;
        }
        if !open.argv.is_empty() {
            ctx.argv = open.argv;
        }
        if open.started > 0 {
            *started = open.started;
        }
        if let Some(id) = open.conversation {
            *conversation = id;
        }
        drop(runs);
        self.version.lock().unwrap_or_else(|e| e.into_inner()).renew = true;
        Ok(())
    }

    /// 在同一个终端里退出再启动：上一次的这一条会在下一次的 `session.open` 之后才到。
    fn session_close(&self, close: SessionClose) {
        let mut runs = self.runs();
        if runs.running(&close.at).is_ok() {
            runs.now.remove(&close.at.session);
            self.watches.drop(&close.at.session);
        }
    }

    /// 预设用的是哪一套配置、会话另放在哪：休眠、归档以后照它找记录。
    fn config_resolve(&self, ask: ConfigAsk) -> Reply<ConfigResolved> {
        let ctx = ask.ctx;
        let moved = sessions::moved_to(&ctx);
        Ok(ConfigResolved {
            records: moved.map_or(
                serde_json::Value::Null,
                |dir| serde_json::json!({ "dir": dir.to_string_lossy() }),
            ),
            origin: Origin {
                config_dir: sessions::agent_dir(&ctx).to_string_lossy().into(),
                cwd: ctx.cwd,
            },
        })
    }

    fn launch(&self, ask: LaunchAsk) -> Reply<Plan> {
        launch::plan(&ask, false)
    }

    fn carry_apply(&self, ask: CarryAsk) -> Reply<CarryPlan> {
        carry::plan(&ask)
    }

    fn resume(&self, ask: LaunchAsk) -> Reply<Plan> {
        launch::plan(&ask, true)
    }

    /// 这次运行连着哪个对话。
    fn locate(&self, ask: LocateAsk) -> Reply<Located> {
        let mut runs = self.runs();
        let found = runs.locate(&ask.at)?;
        let dir = sessions::session_dir(&runs.running(&ask.at)?.trace.ctx);
        drop(runs);
        let version = self.version();
        Ok(match found {
            None => Located {
                version,
                ..Located::default()
            },
            Some(Found { file, id, sure }) => Located {
                state: LocateState::Bound,
                conversation: Some(id),
                records: records_at(file.as_deref(), &dir),
                sure,
                version,
                ..Located::default()
            },
        })
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let Some(at) = &ask.at else {
            let file = sessions::referred(ask.reference.as_ref());
            return self.books.read(file.as_deref(), &ask, true);
        };
        let mut runs = self.runs();
        // 指定了会话号、还没说第一句话的没有文件
        if runs.running(at)?.file.is_none() {
            runs.locate(at)?;
        }
        let run = runs.running(at)?;
        // 等着再试时按了 Esc 这类，记录里不再写什么，只有屏幕上看得到
        let stopped = run.idle.is_some_and(|idle| idle.elapsed() >= RESTED);
        let file = run.file.clone();
        drop(runs);
        // 先盯上再读：读的时候又写了的也收得到
        let watched = (file.as_ref()).is_some_and(|file| self.watches.watch(at, file, &[]));
        let answer = Records {
            watched,
            ..self.books.read(file.as_deref(), &ask, stopped)?
        };
        Ok(self.runs().running(at)?.room.fill(answer))
    }

    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        let file = match &ask.at {
            Some(at) => self.runs().running(at)?.file.clone(),
            None => sessions::referred(ask.reference.as_ref()),
        };
        file.and_then(|file| records::image(&file, &ask.id))
            .ok_or_else(|| RpcError::new(RpcError::MISSING, "找不到这张图").en("Image not found"))
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        Ok(sessions::list(&ask))
    }

    fn sessions_search(&self, ask: SearchAsk) -> Reply<Searched> {
        Ok(sessions::search(&ask))
    }

    /// 转交给别家时：记录在哪个文件。
    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        let file = sessions::referred(Some(&ask.reference)).ok_or_else(lost)?;
        Ok(HandoffPath {
            path: file.to_string_lossy().into(),
            conversation: None,
        })
    }

    fn oneshot(&self, ask: OneshotAsk) -> Reply<Oneshot> {
        launch::oneshot(ask)
    }

    fn caps(&self, ask: CapsQuery) -> Reply<fr_core::agent::Caps> {
        launch::caps(&ask.ctx)
    }

    /// 一屏字 → 现在是哪种界面。
    fn view(&self, ask: ViewAsk) -> Reply<View> {
        let seen = view::view(&ask.screen);
        if let Ok(run) = self.runs().running(&ask.at) {
            run.look(&ask.screen, &seen);
        }
        Ok(seen)
    }
}

#[cfg(test)]
mod tests;
