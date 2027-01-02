//! Antigravity CLI（`agy`，<https://antigravity.google>）的 agent 实现。
//!
//! - [`launch`]：启动、恢复的参数表，能选什么
//! - [`models`]：模型的编号和名字
//! - [`oneshot`]：问一句、答一句
//! - [`sessions`]：会话存在哪、列出对话、搜对话
//! - [`records`]：读记录；[`halt`]：记录里不写的停下，照画面补上
//! - [`view`]：认画面
//!
//! 会话号由 kuaid 照进程认出来，放在 `locate` 的参数里。

pub mod halt;
pub mod launch;
pub mod models;
pub mod oneshot;
pub mod records;
pub mod sessions;
pub mod view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::run::Launch;
use fr_plugin::serve::{Agent, Builtin, Host, Reply};
use serde_json::json;

use halt::{Halts, Reread};
use launch::SKIP;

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
    agent: || Agy::new(),
    shelf: true,
}];

/// 程序表里的编号。
pub const PROGRAM: &str = "agy";

/// 问过版本的，这么久以内不再问：几个终端一起恢复时只问一次
const FRESH: Duration = Duration::from_secs(60);
/// 问版本最多等多久
const VERSION_WAIT: Duration = Duration::from_secs(20);
/// 标题隔这么久看一次
const TITLED: Duration = Duration::from_secs(3);

/// 插件自己的数据目录。
fn data() -> Option<PathBuf> {
    let dir = std::env::var_os("KUAI_PLUGIN_DATA")?;
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

/// 一个终端里的这一次运行。
#[derive(Default)]
struct Run {
    run: u64,
    argv: Vec<String>,
    /// 配置目录
    config: PathBuf,
    /// 认出来的会话号；还没有是空的
    conversation: String,
    /// 记录文件：说了第一句话才有
    file: Option<PathBuf>,
    halts: Halts,
    title: Title,
}

/// 程序给对话起的标题在它的列表里，隔一会儿看一次；变了的写进会话信息。还没起的先用第一句话。
#[derive(Default)]
struct Title {
    now: String,
    /// 上次告诉 kuaid 的；还没告诉过是 None
    told: Option<String>,
    looked: Option<Instant>,
    /// 上次读到的会话信息
    info: RecInfo,
}

#[derive(Default)]
struct Version {
    asked: Option<Instant>,
    known: Option<String>,
    /// 新开了会话：程序可能更新过
    renew: bool,
}

#[derive(Default)]
pub struct Agy {
    host: OnceLock<Host>,
    runs: Mutex<HashMap<String, Run>>,
    books: records::Books,
    models: models::Models,
    version: Arc<Mutex<Version>>,
    watches: fr_plugin::watch::Watches,
}

impl Agy {
    pub fn new() -> Arc<Agy> {
        Arc::new(Agy::default())
    }

    /// `at` 说的那次运行。没收到过它的 `session.open`（这个进程重起过）、已经换成下一次的：回「过期」，kuaid 会重新
    /// 打开。
    fn running<T>(&self, at: &At, with: impl FnOnce(&mut Run) -> T) -> Reply<T> {
        let mut runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        match runs.get_mut(&at.session) {
            Some(run) if run.run == at.run => Ok(with(run)),
            _ => Err(RpcError::stale("没有这个会话").en("No such session")),
        }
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
                let ctx = Ctx {
                    program: PROGRAM.into(),
                    ..Ctx::default()
                };
                // 有的版本每运行一次留一个日志，从不清理
                let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
                let started = fr_plugin::run::spawn(&Launch {
                    ctx: &ctx,
                    args: &["--log-file", nowhere, "--version"].map(String::from),
                    drop_env: &[],
                    env: &[],
                });
                let said = (started.ok())
                    .and_then(|started| fr_plugin::run::output(started, VERSION_WAIT).ok());
                let known = said.and_then(|said| {
                    let found = re!(r"\d+\.\d+\.\d+").find(&said.stdout)?;
                    Some(found.as_str().to_string())
                });
                let mut into = into.lock().unwrap_or_else(|e| e.into_inner());
                into.known = known.or(into.known.take());
            });
        }
        version.known.clone()
    }

    /// 记录在哪：运行中的，或者一个对话引用指的。
    fn file(&self, at: Option<&At>, reference: Option<&Ref>) -> Reply<Option<PathBuf>> {
        match at {
            Some(at) => self.running(at, |run| {
                // 还没说第一句话的没有文件
                if run.file.is_none() {
                    run.file = sessions::transcript(&run.config, &run.conversation);
                }
                run.file.clone()
            }),
            None => Ok(referred(reference)),
        }
    }

    /// 标题到时候了的看一眼；变了的、`answer` 里本来就带着会话信息的，写进会话信息。
    fn entitle(&self, at: &At, mut answer: Records) -> Reply<Records> {
        if answer.state != RecordsState::Ok {
            return Ok(answer);
        }
        let due = self.running(at, |run| {
            if let Some(info) = &answer.info {
                run.title.info = info.clone();
            }
            let due = (run.title.looked).is_none_or(|looked| looked.elapsed() >= TITLED);
            due.then(|| {
                // 起过标题的读不到了照旧，不换回第一句话
                let file = run.file.clone().filter(|_| run.title.now.is_empty());
                (run.config.clone(), run.conversation.clone(), file)
            })
        })?;
        let named = due.map(|(config, id, file)| {
            let named = sessions::named(&config, &id);
            let said = || {
                file.and_then(|file| records::first(&file))
                    .unwrap_or_default()
            };
            (
                Some(named)
                    .filter(|named| !named.is_empty())
                    .unwrap_or_else(said),
                id,
            )
        });
        self.running(at, |run| {
            // 看的时候换了对话的不算
            if let Some((named, id)) = named.filter(|(_, id)| *id == run.conversation) {
                run.title.looked = Some(Instant::now());
                if !named.is_empty() {
                    run.title.now = named;
                }
                drop(id);
            }
            let Title {
                now, told, info, ..
            } = &mut run.title;
            if answer.info.is_some() || told.as_ref() != Some(now) {
                *told = Some(now.clone());
                answer.info = Some(RecInfo {
                    title: (!now.is_empty()).then(|| now.clone()),
                    ..info.clone()
                });
            }
            answer
        })
    }
}

/// 一个对话引用指的那份记录。
fn referred(reference: Option<&Ref>) -> Option<PathBuf> {
    let config = sessions::origin_dir(reference);
    sessions::transcript(&config, &reference?.conversation)
}

/// 等人过目的计划在对话的目录里。
fn document(config: &Path, conversation: &str, name: &str) -> Option<view::Document> {
    let file = sessions::data_dir(config).join("brain").join(conversation);
    let file = file.join(Path::new(name).file_name()?);
    let text = String::from_utf8_lossy(&std::fs::read(&file).ok()?).into_owned();
    Some(view::Document {
        file: file.to_string_lossy().into(),
        body: (text.trim_end().split('\n'))
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
            .collect(),
    })
}

impl Agent for Agy {
    fn initialize(&self, _init: Initialize, host: Host) -> Initialized {
        self.watches.start(host.clone());
        let _ = self.host.set(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    /// 一个终端里起了 agy：会话组、画面组各来一次。
    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        let mut runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let run = runs.entry(open.at.session).or_default();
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
        if !open.argv.is_empty() {
            run.argv = open.argv;
        }
        run.config = sessions::config_dir(&open.ctx, &run.argv);
        drop(runs);
        self.version.lock().unwrap_or_else(|e| e.into_inner()).renew = true;
        Ok(())
    }

    /// 在同一个终端里退出再启动：上一次的这一条会在下一次的 `session.open` 之后才到。
    fn session_close(&self, close: SessionClose) {
        let mut runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        if (runs.get(&close.at.session)).is_some_and(|run| run.run == close.at.run) {
            runs.remove(&close.at.session);
            self.watches.drop(&close.at.session);
        }
    }

    /// 预设用的是哪一套配置：休眠、归档以后照它找记录。
    fn config_resolve(&self, ask: ConfigAsk) -> Reply<ConfigResolved> {
        let config = sessions::config_dir(&ask.ctx, &ask.ctx.argv);
        Ok(ConfigResolved {
            origin: Origin {
                config_dir: config.to_string_lossy().into(),
                cwd: ask.ctx.cwd,
            },
            ..ConfigResolved::default()
        })
    }

    fn launch(&self, ask: LaunchAsk) -> Reply<Plan> {
        launch::plan(&ask, false)
    }

    fn resume(&self, ask: LaunchAsk) -> Reply<Plan> {
        launch::plan(&ask, true)
    }

    /// 这次运行连着哪个对话：kuaid 照进程认出来的。还没认出来、命令里写着接哪个的先照命令。
    fn locate(&self, ask: LocateAsk) -> Reply<Located> {
        let sure = ask.conversation.as_ref().is_some_and(|id| !id.is_empty());
        let mut found = self.running(&ask.at, |run| {
            let id = match ask.conversation {
                Some(id) if sure => id,
                _ if !run.conversation.is_empty() => run.conversation.clone(),
                _ => sessions::flag(&run.argv, &["--conversation", "--resume", "-r"]).into(),
            };
            // 启动时给了完全访问的，在哪种模式下都不问
            let loose = run.argv.iter().any(|arg| arg == SKIP);
            if !sessions::proper(&id) {
                return Located {
                    loose,
                    ..Located::default()
                };
            }
            if id != run.conversation {
                run.halts.rebind(run.conversation.is_empty());
                run.conversation = id.clone();
                run.file = None;
                run.title = Title::default();
            }
            if run.file.is_none() {
                run.file = sessions::transcript(&run.config, &id);
            }
            Located {
                state: LocateState::Bound,
                conversation: Some(id),
                records: match &run.file {
                    Some(file) => sessions::records_at(file),
                    None => json!({}),
                },
                sure,
                loose,
                ..Located::default()
            }
        })?;
        found.version = self.version();
        Ok(found)
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let file = self.file(ask.at.as_ref(), ask.reference.as_ref())?;
        if !ask.sub.is_empty() {
            let file = file.and_then(|file| records::sub_record(&file, &ask.sub));
            let file =
                file.ok_or_else(|| RpcError::bad_params("没有这个子会话").en("No such subagent"))?;
            return self.books.read(Some(&file), &ask);
        }
        let failing = || self.books.failing(file.as_deref()?);
        let Some(at) = &ask.at else {
            let mut answer = self.books.read(file.as_deref(), &ask)?;
            // 没在跑的，不会再重试了
            if let Some((error, stop)) = failing().filter(|_| answer.open_turn)
                && let Some(last) = answer.items.last().filter(|one| one.item.id == error)
            {
                let turn = last.item.turn;
                halt::close(&mut answer, turn, stop);
            }
            return Ok(answer);
        };
        let seen = self.running(at, |run| run.halts.seen())?;
        // 先盯上再读：读的时候又写了的也收得到
        let watched = (file.as_ref())
            .is_some_and(|file| self.watches.watch(at, file, &self.books.outside(file)));
        let answer = Records {
            watched,
            ..self.books.read(file.as_deref(), &ask)?
        };
        if ask.mode == ReadMode::Before {
            return self.running(at, |run| run.halts.older(answer));
        }
        let failing = failing().map(|(_, stop)| stop);
        let answer = self.running(at, |run| run.halts.fill(answer, seen, failing))?;
        self.entitle(at, answer)
    }

    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        let mut file = self.file(ask.at.as_ref(), ask.reference.as_ref())?;
        if !ask.sub.is_empty() {
            file = file.and_then(|file| records::sub_record(&file, &ask.sub));
        }
        records::image(file.as_deref(), &ask.id)
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        Ok(sessions::list(&ask))
    }

    fn sessions_search(&self, ask: SearchAsk) -> Reply<Searched> {
        Ok(sessions::search(&ask))
    }

    /// 转交给别家时：记录在哪个文件。
    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        let file = referred(Some(&ask.reference)).ok_or_else(|| {
            RpcError::new(RpcError::MISSING, "未找到该对话的记录")
                .en("The record of this conversation was not found")
        })?;
        Ok(HandoffPath {
            path: file.to_string_lossy().into(),
            conversation: None,
        })
    }

    fn caps(&self, ask: CapsQuery) -> Reply<fr_core::agent::Caps> {
        launch::caps(&ask.ctx, &self.models, launch::ask_models)
    }

    fn oneshot(&self, ask: OneshotAsk) -> Reply<Oneshot> {
        oneshot::ask(&ask, &self.models)
    }

    /// 一屏字 → 现在是哪种界面。
    fn view(&self, ask: ViewAsk) -> Reply<View> {
        let names = self.models.names();
        let run = self.running(&ask.at, |run| {
            (
                run.config.clone(),
                run.conversation.clone(),
                run.file.clone(),
            )
        });
        let Ok((config, conversation, file)) = run else {
            return Ok(view::view(&ask.screen, &names, |_| None));
        };
        let mut seen = view::view(&ask.screen, &names, |name| {
            document(&config, &conversation, name)
        });
        if seen.ask.about == "edit"
            && let Some(file) = file
            && let Some(item) = view::recorded(&seen.ask, &self.books.waiting(&file))
        {
            (seen.ask.item, seen.ask.complete) = (item, true);
        }
        let stopped = match seen.busy {
            Tri::No => view::stopped(&ask.screen),
            _ => None,
        };
        let idle = seen.screen == ScreenKind::Input && seen.busy == Tri::No;
        let jobs = view::jobs(&ask.screen);
        let reread = self.running(&ask.at, |run| {
            // 启动时给了完全访问的，状态行上照样写着「自动」这些，做什么都不问；「规划」是另一回事
            if let Some(mode) = seen.status.mode.as_mut().filter(|mode| *mode != "plan")
                && run.argv.iter().any(|arg| arg == SKIP)
            {
                *mode = "full".into();
            }
            run.halts.look(stopped, idle, jobs)
        });
        match (reread, self.host.get()) {
            (Ok(Reread::Now), Some(host)) => host.records_dirty(&ask.at),
            (Ok(Reread::Later), Some(host)) => {
                let (host, at) = (host.clone(), ask.at);
                std::thread::spawn(move || {
                    std::thread::sleep(halt::BARE + Duration::from_millis(100));
                    host.records_dirty(&at);
                });
            }
            _ => {}
        }
        Ok(seen)
    }
}

#[cfg(test)]
mod tests;
