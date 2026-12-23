//! 分派出去的各类请求：订阅、仓库、终端、归档、守护进程日志、对话、文件、工作树和 git。

use super::*;

/// `scope.open`：在这条链路上开一个虚拟连接。握手和单独连上来的一样（主版本对得上才开）。
pub(super) fn open_scope(
    shared: &Shared,
    root: &Conn,
    wire: &Wire,
    scopes: &mut HashMap<Scope, (Arc<Conn>, Watchers)>,
    params: Value,
) -> Result<Value> {
    let open: ScopeOpen = serde_json::from_value(params).map_err(bad)?;
    if open.scope == protocol::ROOT || scopes.contains_key(&open.scope) {
        bail!(bad_param("scope"));
    }
    let lang = Lang::parse(&open.lang);
    let _lang = fr_core::i18n::scoped(lang);
    let greeted = hello(
        shared,
        &HelloAsk {
            api: open.api,
            client: open.client.clone(),
            ..Default::default()
        },
    )?;
    let conn = Conn::join(shared, wire.outbox(open.scope), Some(root), Arc::new(|| {}));
    *conn.lang.locked() = lang;
    *conn.client.locked() = open.client;
    root.carrier.store(true, Ordering::Relaxed);
    scopes.insert(open.scope, (conn, Watchers::new()));
    Ok(greeted)
}

/// `events.subscribe`：各主题推快照（或者补发 `since` 以后的改动），之后推改动，直到取消或断开。
pub(super) fn subscribe(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    id: u64,
    params: Value,
) -> Result<()> {
    let mut ask: Subscribe = serde_json::from_value(params).map_err(bad)?;
    ask.topics.sort();
    ask.topics.dedup();
    if ask.topics.is_empty() {
        bail!(bad_param("topics"));
    }
    if ask.topics.contains(&Topic::Repo) {
        // 一个订阅只订一个仓库，不和别的主题混
        let (true, Some(path)) = (ask.topics.len() == 1, ask.repo) else {
            bail!(bad_param("repo"));
        };
        subscribe_repo(shared, conn, id, path, ask.summary);
        return Ok(());
    }
    let (events, out) = (&shared.events, &conn.out);
    for topic in ask.topics {
        let since = ask.since.get(&topic).copied();
        match topic {
            Topic::State => shared.workspaces.join(events, conn.id, id, out, since),
            Topic::Tasks => shared.tasks.join(events, conn.id, id, out, since),
            Topic::Archives => shared.archive.join(events, conn.id, id, out, since),
            Topic::Sessions | Topic::Glance => {
                (shared.terms).join(events, (conn.id, id), out, topic, since)
            }
            Topic::Repo => unreachable!(),
        }
    }
    Ok(())
}

/// `operation.wait`（写的请求也是）：一个流，变了推一块（最快 0.2 秒一块），做完了马上以最后的样子
/// 结束。`cancel` 只是不等了，操作照做。
pub(super) fn wait_operation(conn: &Arc<Conn>, id: u64, op: Arc<crate::operation::Op>) {
    let flag = Arc::new(AtomicBool::new(false));
    conn.running.locked().insert(id, Stop::Flag(flag.clone()));
    let conn = conn.clone();
    std::thread::spawn(move || {
        let mut seen = 0;
        loop {
            let (now, version) = op.wait(seen, Duration::from_millis(500));
            if flag.load(Ordering::Relaxed) {
                break;
            }
            if now.done {
                conn.running.locked().remove(&id);
                return conn.reply(id, serde_json::to_value(now).map_err(Into::into));
            }
            if version > seen {
                seen = version;
                let chunk = Response {
                    id,
                    chunk: true,
                    result: serde_json::to_value(now).ok(),
                    ..Default::default()
                };
                conn.out.push_latest(id, &chunk, &[]);
                op.wait_done(Duration::from_millis(200));
            }
        }
        conn.running.locked().remove(&id);
    });
}

/// 仓库的读请求：都要跑 git、可能等 git，在自己的线程里做；`cancel` 停下等的。
pub(super) fn repo_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: Vec<u8>,
) {
    let id = request.id;
    let flag = Arc::new(AtomicBool::new(false));
    conn.running.locked().insert(id, Stop::Flag(flag.clone()));
    let (repos, conn) = (shared.repos.clone(), conn.clone());
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        let result = repos.handle(&request.method, request.params, payload, &flag);
        conn.running.locked().remove(&id);
        match result {
            Ok((result, payload)) => {
                let response = Response {
                    id,
                    result: Some(result),
                    bytes: payload.len() as u64,
                    ..Default::default()
                };
                conn.send(&response, &payload);
            }
            Err(err) => conn.reply(id, Err(err)),
        }
    });
}

/// 订阅一个仓库：在自己的线程里读第一遍（不挡这条连接上的别的请求），读完再登记，第一条就是
/// 读到的快照。读的时候取消了就不登记。
pub(super) fn subscribe_repo(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    id: u64,
    path: String,
    summary: bool,
) {
    let flag = Arc::new(AtomicBool::new(false));
    conn.running.locked().insert(id, Stop::Flag(flag.clone()));
    let (shared, conn) = (shared.clone(), conn.clone());
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        let opened = shared.repos.open(&path);
        // 持着这把锁登记：取消要么在这之前（看到标记），要么在这之后（退订掉刚登记的）
        let mut running = conn.running.locked();
        running.remove(&id);
        if flag.load(Ordering::Relaxed) {
            drop(running);
            // 先放掉手上的：收拾时还被人拿着的不收（见 `Repos::tidy`）
            drop(opened);
            shared.repos.tidy();
            return;
        }
        match opened {
            Ok(model) => model.join(&shared.events, conn.id, id, &conn.out, summary),
            Err(err) => {
                drop(running);
                conn.reply(id, Err(err));
            }
        }
    });
}

/// `session.archive`：存下再结束。没给名字用会话起的名字。
pub(super) fn archive_session(shared: &Shared, id: &str, name: &str) -> Result<Value> {
    let given = match name.trim().is_empty() {
        true => (shared.terms.sessions().into_iter())
            .find(|info| info.term == id)
            .map(|info| info.name)
            .unwrap_or_default(),
        false => name.to_string(),
    };
    let name = given.as_str();
    Ok(serde_json::to_value(archive_term(shared, id, name)?)?)
}

/// 马上休眠会话 `id`（`session.sleep`，见 [`crate::doze::sleep_now`]）。休眠不了回 `conflict` 和原因。
pub(super) fn sleep_session(shared: &Shared, id: &str) -> Result<Value> {
    let session = (shared.terms.get(id)).ok_or_else(|| gone(tr("会话已结束")))?;
    match crate::doze::sleep_now(shared, &session) {
        Ok(()) => Ok(json!({})),
        Err(why) => Err(ApiError::new(ErrorCode::Conflict, why).into()),
    }
}

/// 存下终端的画面再结束它。定时任务的终端不归档。
pub(super) fn archive_term(
    shared: &Shared,
    term: &str,
    name: &str,
) -> Result<fr_core::protocol::Archived> {
    let session = shared
        .terms
        .get(term)
        .ok_or_else(|| gone(tr("终端已结束")))?;
    if shared.tasks.owns(&session) {
        bail!(ApiError::new(
            ErrorCode::Conflict,
            tr("此终端由定时任务运行。请在「定时任务」页结束。")
        ));
    }
    shared.note_talk(&session);
    let saved = shared
        .archive
        .save(
            &session,
            fr_core::protocol::ArchiveReason::Manual,
            name,
            true,
            &shared.presets(),
        )?
        .ok_or_else(|| ApiError::new(ErrorCode::Unsupported, tr("当前主机未开启归档")))?;
    session.discard();
    shared.terms.close(term);
    Ok(saved)
}

/// `term.capture`、`term.send`、`term.keys`。
/// `term.transcript`：休眠的、归档的终端里那个 AI 程序的对话，程序自己存的，由 agent 实现读（和运行
/// 中看到的对话是同一份）。一次给一页（`before` 为 0 是最后一页）。没休眠的不读：程序开着时历史在它
/// 自己的画面里翻。
pub(super) fn term_transcript(
    shared: &Shared,
    ask: &fr_core::agent::HistoryAsk,
) -> Result<fr_core::agent::History> {
    let source = term_source(shared, &ask.id)?;
    let reference = source.found(shared)?;
    (shared.native).page(&ask.id, &reference, ask.before, ask.limit)
}

/// `chat.export`：一个会话的整段对话写成 `format` 这种格式。开着的读连着的那份；休眠、归档的读程序存的
/// （`term` 的写法同 `term.transcript`）。
pub(super) fn export_chat(
    shared: &Shared,
    term: &str,
    format: &str,
) -> Result<fr_core::export::Exported> {
    use fr_core::session_name;
    let info = (shared.terms.sessions().into_iter()).find(|info| info.term == term);
    let archived = match term.strip_prefix(fr_core::protocol::ARCHIVE_TERM) {
        Some(id) => Some(shared.archive.info(id)?),
        None => None,
    };
    let (title, cwd) = match (&info, &archived) {
        (Some(info), _) => (session_name::shown(info), info.cwd.clone()),
        (_, Some(archived)) => {
            let presets = fr_core::preset::resolved(&shared.workspaces.get());
            let title = session_name::archived(archived, &presets);
            (title, archived.cwd.clone())
        }
        _ => {
            return Err(ApiError::not_found(tr("未找到终端会话（可能已结束）")));
        }
    };
    let asleep = info.as_ref().is_some_and(|info| info.slept.is_some());
    let (agent, (items, model)) = if asleep || archived.is_some() {
        let source = term_source(shared, term)?;
        let reference = source.found(shared)?;
        (Some(source.agent), shared.native.whole_saved(reference)?)
    } else {
        let talk = info.and_then(|info| info.talk);
        (talk.map(|talk| talk.agent), shared.native.whole(term)?)
    };
    let now = crate::clock::now().wall;
    let meta = fr_core::export::Meta {
        title,
        program: agent
            .map(|agent| agent.name.to_string())
            .unwrap_or_default(),
        model,
        cwd,
        host: fr_core::pair::computer_name(),
        when: format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            now.year, now.month, now.day, now.hour, now.minute
        ),
    };
    shared.native.export(items, format, meta)
}

/// 休眠、归档的终端里那个对话：哪家程序、起它的命令（认配置目录）、目录、程序那边的会话号。
struct TermSource {
    agent: fr_core::program::Program,
    command: String,
    cwd: String,
    session: String,
}

impl TermSource {
    /// 给 agent 实现的引用（[`crate::native::Native::reference_of`]）。
    fn reference(&self, shared: &Shared) -> Option<fr_plugin::proto::Ref> {
        (shared.native).reference_of(self.agent, &self.command, &self.cwd, &self.session)
    }

    /// 同 [`Self::reference`]，没有的写明原因。
    fn found(&self, shared: &Shared) -> Result<fr_plugin::proto::Ref> {
        self.reference(shared)
            .ok_or_else(|| match shared.native.reads(self.agent.id) {
                true => ApiError::not_found(tr("未找到会话记录")),
                false => anyhow::anyhow!(tr("无法读取该程序的对话")),
            })
    }
}

/// 休眠、归档的终端里那个对话，给 agent 实现的引用。
pub(super) fn saved_source(shared: &Shared, term: &str) -> Result<fr_plugin::proto::Ref> {
    term_source(shared, term)?.found(shared)
}

fn term_source(shared: &Shared, term: &str) -> Result<TermSource> {
    let unreadable = || anyhow::anyhow!(tr("无法读取该程序的对话"));
    if let Some(id) = term.strip_prefix(fr_core::protocol::ARCHIVE_TERM) {
        let info = shared.archive.info(id)?;
        let agent = info.talk().ok_or_else(unreadable)?;
        let resume = info.resume.as_deref().ok_or_else(unreadable)?;
        let command = (info.start.as_ref())
            .map(|start| start.command.as_str())
            .filter(|command| fr_core::preset::program_of(command) == info.program)
            .unwrap_or_default();
        return Ok(TermSource {
            agent,
            command: command.to_string(),
            cwd: info.cwd.clone(),
            session: resume.to_string(),
        });
    }
    let session = (shared.terms.get(term))
        .ok_or_else(|| ApiError::not_found(tr("未找到终端会话（可能已结束）")))?;
    let asleep = session.asleep().ok_or_else(unreadable)?;
    let plan = &asleep.plan;
    let agent = fr_core::program::Program::by_bin(&plan.program).ok_or_else(unreadable)?;
    let cwd = plan.cwd.as_deref().unwrap_or(&session.cwd);
    Ok(TermSource {
        agent,
        command: plan.command.clone(),
        cwd: cwd.to_string(),
        session: plan.resume.clone(),
    })
}

pub(super) fn term_request(shared: &Shared, request: Request) -> Result<Value> {
    let session = |term: &str| {
        (shared.terms.get(term))
            .ok_or_else(|| ApiError::not_found(tr("未找到终端会话（可能已结束）")))
    };
    match request.method.as_str() {
        m::TERM_CAPTURE => {
            let ask: TermCapture = serde_json::from_value(request.params).map_err(bad)?;
            Ok(json!({ "text": session(&ask.term)?.capture(&ask) }))
        }
        m::TERM_SEND => {
            let ask: TermSend = serde_json::from_value(request.params).map_err(bad)?;
            session(&ask.term)?.send(&ask.text, ask.paste, ask.enter);
            Ok(json!({}))
        }
        _ => {
            let ask: TermKeys = serde_json::from_value(request.params).map_err(bad)?;
            session(&ask.term)?.keys(&ask.keys)?;
            Ok(json!({}))
        }
    }
}

/// `daemon.log`：不跟着时回一次；跟着时先推已有的，之后新写的接着推，直到取消或断开。
pub(super) fn daemon_log(conn: &Arc<Conn>, id: u64, params: Value) {
    let ask = match serde_json::from_value::<LogAsk>(params) {
        Ok(ask) => ask,
        Err(err) => return conn.reply(id, Err(bad(err))),
    };
    // 先登记再起线程：马上来的取消也停得下
    let stop = Arc::new(AtomicBool::new(false));
    if ask.follow {
        (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
    }
    let conn = conn.clone();
    spawn(move || {
        let chunk = |lines| Response {
            id,
            chunk: true,
            result: serde_json::to_value(LogLines { lines }).ok(),
            ..Default::default()
        };
        let read = crate::daemon::Paths::new()
            .map(|paths| paths.log())
            .and_then(|path| Ok((crate::inspect::read(&path, &ask)?, path)));
        match read {
            Err(err) => conn.reply(id, Err(err)),
            Ok(((lines, _, _), _)) if !ask.follow => {
                conn.reply(id, Ok(json!(LogLines { lines })));
            }
            Ok(((lines, offset, last), path)) => {
                conn.send(&chunk(lines), &[]);
                crate::inspect::follow(&path, offset, ask.since, last, &stop, |lines| {
                    conn.send(&chunk(lines), &[]);
                    !conn.out.is_closed()
                });
            }
        }
        conn.running.locked().remove(&id);
    });
}

/// 马上就有结果的那些方法。
pub(super) fn simple(shared: &Shared, request: &Request) -> Result<Value> {
    let param = |name: &str| request.params.get(name).and_then(Value::as_str);
    match request.method.as_str() {
        // 只用来测往返延迟
        m::PING => Ok(json!({})),
        m::DAEMON_INFO => Ok(serde_json::to_value(shared.info())?),
        "state.get" => Ok(serde_json::to_value(shared.workspaces.get())?),
        m::SESSION_INSERT => {
            let ask: fr_core::protocol::SessionInsert =
                serde_json::from_value(request.params.clone()).map_err(bad)?;
            let session = shared.terms.get(&ask.term).filter(|term| term.is_alive());
            let session = session.ok_or_else(|| gone(tr("会话已结束")))?;
            session.insert(&ask.text);
            Ok(json!({}))
        }
        m::SSH_SECRET_SET | m::SSH_SECRET_DELETE => {
            let host = param("host").filter(|host| !host.is_empty());
            let host = host.ok_or_else(|| bad_param("host"))?;
            let secret = match request.method == m::SSH_SECRET_SET {
                true => Some(
                    fr_core::secrets::given(&request.params["secret"])
                        .ok_or_else(|| bad_param("secret"))?,
                ),
                false => None,
            };
            let secret = secret.as_deref();
            shared.native.vouch_text(secret.unwrap_or_default())?;
            let store = shared.workspaces.get();
            let plugged = store.host(host).filter(|host| host.connect.is_some());
            let hosts = match plugged {
                // 插件连的：哪一样（`field`）
                Some(host) => {
                    let field = param("field").unwrap_or_default();
                    crate::sshx::plugged::set_secret(shared, &store, host, field, secret)?
                }
                None => crate::sshx::secrets::set(&shared.ssh_secrets(), &store, host, secret)?,
            };
            // 存了新的、清除了：这次连接期间输入过的、客户端带来过的不再用
            shared.ssh_forget_cached(&[host.to_string()]);
            shared.replica.changed(shared);
            Ok(json!({ "items": hosts }))
        }
        m::SSH_SYNC => {
            let ask: fr_core::protocol::SyncAsk =
                serde_json::from_value(request.params.clone()).map_err(bad)?;
            Ok(serde_json::to_value(crate::replica::answer(shared, ask)?)?)
        }
        m::SSH_SYNC_STATUS => {
            if request.params.get("now").and_then(Value::as_bool) == Some(true) {
                shared.replica.poke();
            }
            Ok(serde_json::to_value(shared.replica.status(shared))?)
        }
        m::SSH_SECRET_LIST => {
            let store = shared.workspaces.get();
            let saved = crate::sshx::secrets::saved(&shared.ssh_secrets(), &store);
            let fields = crate::sshx::plugged::saved_fields(shared, &store);
            let refs = crate::sshx::plugged::refs(shared, &store);
            Ok(json!({ "items": saved, "fields": fields, "refs": refs }))
        }
        m::HOST_SECRET_SET | m::HOST_SECRET_DELETE | m::HOST_SECRET_STATUS => {
            host_secret(shared, request)
        }
        m::SSH_FORWARD_STATES => Ok(json!({ "items": shared.forwards.states() })),
        "term.record" => {
            let session = shared.terms.get(param("term").unwrap_or_default());
            let session = session.ok_or_else(|| gone(tr("终端已结束")))?;
            let on = request.params.get("on").and_then(Value::as_bool);
            // 文件名用主机的名字；主机表里已经没有的用 id
            let host = session.ssh.as_ref().map(|link| link.host().to_string());
            let host = host.unwrap_or_default();
            let name = match shared.workspaces.get().host(&host) {
                Some(host) if !host.name.trim().is_empty() => host.name.clone(),
                _ => host,
            };
            Ok(serde_json::to_value(
                session.record(on.unwrap_or(false), &name)?,
            )?)
        }
        "task.get" => Ok(serde_json::to_value(shared.tasks.get())?),
        "daemon.status" => Ok(serde_json::to_value(shared.status())?),
        "autostart.set" => {
            let on = request
                .params
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            crate::autostart::set(on)?;
            Ok(serde_json::to_value(shared.status())?)
        }
        "dir.list" => Ok(serde_json::to_value(crate::dirs::list_dir(
            param("path").unwrap_or(""),
            request
                .params
                .get("hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )?)?),
        m::ARCHIVE_LIST => Ok(json!({ "items": shared.archive.list() })),
        m::DROP_LIST => Ok(json!({ "items": files::list(&shared.drop_dir) })),
        m::DROP_DELETE => {
            files::delete(&shared.drop_dir, &required(&request.params, "name")?)?;
            Ok(json!({}))
        }
        m::DAEMON_PATHS => Ok(json!({ "items": crate::inspect::paths(shared) })),
        m::TERM_PROGRAMS => Ok(json!({
            "items": shared.terms.programs(param("term").unwrap_or_default())
        })),
        m::TERM_HOOK => {
            let hook: fr_core::protocol::TermHook =
                serde_json::from_value(request.params.clone()).map_err(bad)?;
            if let Some(session) = shared.terms.get(&hook.term) {
                session.hook(&hook.program, hook.event);
            }
            Ok(json!({}))
        }
        other => Err(unknown(other)),
    }
}

/// 对话的请求（`chat.*`，编号是终端的：里面的 AI 程序连着的对话，见 `crate::native`）和额度。要启动
/// 程序、读文件、往终端里写的放到自己的线程里。
pub(super) fn agent_request(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    method: &str,
) {
    use fr_core::agent;
    let id = request.id;
    let text = |name: &str| {
        request
            .params
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let target = text("id");
    match method {
        "chat.watch" => {
            if let Err(err) = shared.native.watch(conn.id, id, &target, &conn.out) {
                conn.reply(id, Err(err));
            }
        }
        "chat.history" => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let params = request.params;
            spawn(move || {
                let history = serde_json::from_value::<agent::HistoryAsk>(params)
                    .map_err(bad)
                    .and_then(|ask| shared.native.history(&ask))
                    .and_then(|history| Ok(serde_json::to_value(history)?));
                conn.reply(id, history);
            });
        }
        "chat.image" => {
            let (conn, shared, image) = (conn.clone(), shared.clone(), text("image"));
            spawn(move || {
                // 休眠、归档的终端：照它存的那个对话去取
                let reference = || {
                    (term_source(&shared, &target).ok())
                        .and_then(|source| source.reference(&shared))
                };
                match shared.native.image(&target, &image, reference) {
                    Ok((mime, bytes)) => {
                        let response = Response {
                            id,
                            result: Some(json!({ "mime": mime })),
                            bytes: bytes.len() as u64,
                            ..Default::default()
                        };
                        conn.send(&response, &bytes);
                    }
                    Err(err) => conn.reply(id, Err(err)),
                }
            });
        }
        // 往终端里写的：每一步都要等屏幕上出现结果，另起线程
        "chat.send" | "chat.cancel" | "chat.answer" | "chat.set" => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let (params, method) = (request.params, method.to_string());
            spawn(move || {
                let native = &shared.native;
                let result = match method.as_str() {
                    "chat.send" => serde_json::from_value::<agent::Send>(params)
                        .map_err(bad)
                        .and_then(|send| native.send(&send.id, &send.text, &send.images))
                        .and_then(|sent| Ok(serde_json::to_value(sent)?)),
                    "chat.cancel" => native.interrupt(&target).map(|()| json!({})),
                    "chat.set" => serde_json::from_value::<agent::Set>(params)
                        .map_err(bad)
                        .and_then(|set| native.set(&set))
                        .map(|()| json!({})),
                    _ => serde_json::from_value::<agent::Answer>(params)
                        .map_err(bad)
                        .and_then(|answer| native.answer(&answer))
                        .map(|()| json!({})),
                };
                let result = result.map_err(|err| crate::native::with_swap(native, &target, err));
                conn.reply(id, result);
            });
        }
        // 要起程序、读文件的
        "chat.open" | "chat.caps" | "chat.files" | "quota.get" => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let method = method.to_string();
            let params = request.params;
            spawn(move || {
                let unable = || anyhow::anyhow!(tr("此程序不能开成对话会话"));
                let result: Result<Value> = match method.as_str() {
                    "chat.open" => serde_json::from_value::<agent::Open>(params)
                        .map_err(bad)
                        .and_then(|mut open| {
                            if !shared.native.launches(open.agent.id) {
                                return Err(unable());
                            }
                            // 转交：只交一句带路径的开场白
                            let mut more = ChatMore::default();
                            if let Some((text, path)) = handoff_text(&shared, &open)? {
                                open.text = text;
                                open.from.clear();
                                more.handoff = Some(path);
                            }
                            chat_open_native(&shared, &conn, open, more)
                        })
                        .and_then(|id| Ok(serde_json::to_value(agent::Opened { id })?)),
                    "chat.caps" => serde_json::from_value::<agent::CapsAsk>(params)
                        .map_err(bad)
                        .and_then(|ask| {
                            // 测试用的假 Claude Code 不认问能力的那套参数
                            #[cfg(debug_assertions)]
                            if ask.command.contains("fake-claude") {
                                return Ok(crate::native::fake::caps());
                            }
                            (shared.native.caps(ask.agent, &ask.command, ask.refresh))
                                .unwrap_or_else(|| Err(unable()))
                        })
                        .and_then(|caps| Ok(serde_json::to_value(caps)?)),
                    "chat.files" => serde_json::from_value::<agent::FilesAsk>(params)
                        .map_err(bad)
                        .and_then(|ask| crate::chat_files::files(&ask))
                        .and_then(|files| Ok(serde_json::to_value(files)?)),
                    _ => serde_json::from_value::<fr_core::quota::QuotaAsk>(params)
                        .map_err(bad)
                        .map(|ask| crate::quota::get(&shared.native, &ask))
                        .and_then(|quota| Ok(serde_json::to_value(quota)?)),
                };
                conn.reply(id, result);
            });
        }
        other => conn.reply(id, Err(unknown(other))),
    }
}

/// 仓库里的文件（文件页用）：返回结果和跟在后面的原始字节。
pub(super) fn fs_request(request: Request, payload: &[u8]) -> Result<(Value, Vec<u8>)> {
    use fr_core::files;
    let text = |name: &str| {
        request
            .params
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let number = |name: &str| request.params.get(name).and_then(Value::as_u64);
    let flag = |name: &str| request.params.get(name).and_then(Value::as_bool) == Some(true);
    let (repo, path) = (text("repo"), text("path"));
    let done = |result: Value| Ok((result, Vec::new()));
    // 只认仓库里的（本机网页服务、Markdown 预览读的）
    let confine = flag("confine");
    match request.method.as_str() {
        "fs.list" if confine => done(json!({ "items": files::list_confined(repo, path)? })),
        "fs.list" => done(json!({ "items": files::list_with(repo, path, flag("all"))? })),
        "repo.subrepos" => done(serde_json::to_value(files::find_repos(repo)?)?),
        "fs.stat" if confine => done(serde_json::to_value(files::stat_confined(repo, path)?)?),
        "fs.stat" => done(serde_json::to_value(files::stat(repo, path)?)?),
        "fs.read" => {
            let (offset, len) = (number("offset").unwrap_or(0), number("len"));
            let len = len.unwrap_or(files::READ_MAX);
            let read = match confine {
                true => files::read_confined,
                false => files::read,
            };
            let (stat, bytes) = read(repo, path, offset, len, number("whole"))?;
            Ok((serde_json::to_value(stat)?, bytes))
        }
        "fs.write" => {
            let params: FsWrite = serde_json::from_value(request.params.clone()).map_err(bad)?;
            done(serde_json::to_value(files::write(&params, payload)?)?)
        }
        // `mode`：建的时候就按它定权限（能力 `fs_mode`）
        "fs.mkdir" => files::make_dir_mode(repo, path, number("mode").map(|mode| mode as u32))
            .and_then(|()| done(json!({}))),
        "fs.sync" => done(serde_json::to_value(files::sync(repo, path)?)?),
        "fs.remove" => match (text("kind"), flag("shallow")) {
            ("file", _) => files::remove_kind(repo, path, false),
            ("dir", _) => files::remove_kind(repo, path, true),
            (_, true) => files::remove_shallow(repo, path),
            (_, false) => files::remove(repo, path),
        }
        .and_then(|()| done(json!({}))),
        "fs.rename" => match flag("replace") {
            true => files::rename_over(repo, path, text("to")),
            false => files::rename(repo, path, text("to")),
        }
        .and_then(|()| done(json!({}))),
        // `id`：只写身份是它的那个文件，路径上已换成别的就拒绝（映射盘上开着旧文件的程序）
        "fs.pwrite" if flag("append") => {
            let id = number("id").unwrap_or(0);
            done(serde_json::to_value(files::append(
                repo, path, payload, id,
            )?)?)
        }
        "fs.pwrite" => {
            let (offset, id) = (number("offset").unwrap_or(0), number("id").unwrap_or(0));
            let stat = files::write_at(repo, path, offset, payload, flag("create"), id)?;
            done(serde_json::to_value(stat)?)
        }
        "fs.chmod" => {
            let mode = number("mode").ok_or_else(|| bad_param("mode"))?;
            done(serde_json::to_value(files::set_mode(
                repo,
                path,
                mode as u32,
            )?)?)
        }
        "fs.resize" => {
            let size = number("size").ok_or_else(|| bad_param("size"))?;
            done(serde_json::to_value(files::resize_mode(
                repo,
                path,
                size,
                flag("new"),
                number("mode").map(|mode| mode as u32),
                number("id").unwrap_or(0),
            )?)?)
        }
        "fs.touch" => {
            let mtime = number("mtime").ok_or_else(|| bad_param("mtime"))?;
            done(serde_json::to_value(files::set_mtime(repo, path, mtime)?)?)
        }
        "fs.space" => done(serde_json::to_value(files::space(repo)?)?),
        other => Err(unknown(other)),
    }
}

pub(super) fn term_params(request: &Request) -> Result<TermParams> {
    serde_json::from_value(request.params.clone()).map_err(bad)
}

/// 终端里的 shell 多带的环境变量：这条连接转发了 ssh-agent 的话，给它一个不随连接变的地址。
/// 会话 `id` 为它新建的工作树（[`fr_core::protocol::TermInfo::made`]）。
pub(super) fn made_of(shared: &Shared, id: &str) -> Option<fr_core::worktree::Made> {
    (shared.terms.sessions().into_iter())
        .find(|info| info.term == id)
        .and_then(|info| info.made)
}

/// 还有会话开在工作树 `path` 里：别动它。
pub(super) fn worktree_busy(shared: &Shared, path: &str) -> bool {
    (shared.terms.sessions().iter()).any(|info| fr_core::worktree::inside(&info.cwd, path))
}

/// 会话结束了：为它新建的工作树按仓库的设置处理（见 [`crate::worktree::after_end`]）。
pub(super) fn worktree_after(shared: &Shared, made: Option<fr_core::worktree::Made>) {
    if let Some(made) = made {
        let busy = worktree_busy(shared, &made.path);
        crate::worktree::after_end(&shared.workspaces.get(), &made, busy);
    }
}

/// `worktree.*`（见 `crate::worktree`）：要跑 git，在自己的线程里。
pub(super) fn worktree_request(shared: &Shared, method: &str, params: Value) -> Result<Value> {
    match method {
        m::WORKTREE_STATUS => {
            let made: fr_core::worktree::Made = serde_json::from_value(params).map_err(bad)?;
            Ok(serde_json::to_value(crate::worktree::status(&made)?)?)
        }
        m::WORKTREE_REMOVE => {
            let path = required(&params, "path")?;
            // 没给仓库（命令行只给目录）：问 git 它的主工作树
            let repo = match required(&params, "repo") {
                Ok(repo) => repo,
                Err(_) => crate::worktree::main_of(&path)?,
            };
            if worktree_busy(shared, &path) {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    tr("此工作树中仍有会话，请先结束")
                ));
            }
            crate::worktree::remove_keep_branch(&repo, &path)?;
            Ok(json!({}))
        }
        _ => {
            let repo = required(&params, "repo")?;
            Ok(json!({ "items": crate::worktree::list(&repo)? }))
        }
    }
}

/// `term.open` 用哪个运行环境：开它的预设选的，继续归档的照它原来的。只开 shell、不运行命令的没有。
pub(super) fn term_runner(shared: &Shared, params: &TermOpen) -> Option<fr_core::runners::Picked> {
    params.launch.as_ref()?;
    let own = (params.start.as_ref()).and_then(|start| start.runner.clone());
    let archived = || {
        let id = params.archive.as_deref()?;
        let found = shared.archive.list().into_iter().find(|one| one.id == id)?;
        found.start?.runner
    };
    fr_core::runners::chosen(own.or_else(archived).as_ref(), None)
}

/// `term.open` 里要先做别的、可能等一会儿的：
/// - 带 `worktree`（按仓库的设置新开工作树、拷文件，见 `crate::worktree`）或 `made`（继续归档的会话：工作树
///   删了照分支建回来）：终端开在里面；建了的、仓库设了准备命令的先输入它，运行完再输入要运行的命令。
/// - 选了运行环境（[`term_runner`]）：先请插件把命令包起来。
pub(super) fn term_open_slow(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    id: u64,
    mut params: TermOpen,
) -> Result<()> {
    let runner = term_runner(shared, &params);
    let (new, old) = (params.worktree.take(), params.made.take());
    // 同名的会话已经有了（连着点了两次）：只接上，不再建工作树
    if (shared.terms.keys()).contains(&crate::term::session_key(&params.key)) {
        let env = term_env(shared, conn);
        (shared.terms).open_made(&params, None, env, conn.caller(id), &conn.out)?;
        return Ok(());
    }
    let store = shared.workspaces.get();
    // 第二项：要运行的准备命令（刚建的、建回来的）；第三项：刚建的（开不成要删）
    let (made, prep, fresh) = match (new, old) {
        (Some(new), _) => {
            let setup = store.worktree_of(&params.cwd, cfg!(windows));
            // 和 Git 页的写一样：用这个客户端的 git 环境获取，在仓库的写锁里建
            let (made, failed) = (shared.repos).with_write_lock(Path::new(&params.cwd), || {
                crate::worktree::for_session(&params.cwd, &new, &setup, &conn.env())
            })?;
            log_failed(&made, &failed);
            (Some(made), setup.prep, true)
        }
        (None, Some(old)) => {
            let setup = store.worktree_of(&old.repo, cfg!(windows));
            let (failed, again) = crate::worktree::restore(&old, &setup)?;
            log_failed(&old, &failed);
            let prep = if again { setup.prep } else { String::new() };
            (Some(old), prep, false)
        }
        (None, None) => (None, String::new(), false),
    };
    if let Some(made) = &made {
        params.cwd = made.path.clone();
    }
    let mut env = term_env(shared, conn);
    if let Some(first) = &params.launch {
        env.push((fr_core::task::PROMPT_ENV.to_string(), first.prompt.clone()));
    }
    let mut boxed = None;
    let opened = repo_vars_launch(&mut params, &shared.workspaces.get()).and_then(|()| {
        if let Some(picked) = runner {
            boxed = Some(term_box(shared, &mut params, picked, &mut env)?);
        }
        (shared.terms).open_made(&params, made.clone(), env, conn.caller(id), &conn.out)
    });
    // 开不成：刚建的工作树和分支一起删掉（还没人动过）
    let created = opened.inspect_err(|_| {
        if let Some(made) = made.as_ref().filter(|_| fresh) {
            let repo = std::path::Path::new(&made.repo);
            crate::worktree::remove(repo, &made.path, Some(&made.branch), Some(&made.base));
        }
    })?;
    if let Some(session) = created {
        if let Some(boxed) = boxed {
            session.wrap(boxed.wrapped, &boxed.picked.label);
        }
        if let Some(archive) = &params.archive {
            shared.archive.continue_from(&session, archive);
            name_back(shared, &session.id, &archived_name(shared, archive));
        }
        let name = params
            .start
            .as_ref()
            .map_or("", |start| start.name.as_str());
        match (!prep.is_empty(), params.launch) {
            (true, first) => crate::tasks::type_prep(session, prep, first, name, &params.shell),
            (false, Some(first)) => crate::tasks::type_first(session, first, name, &params.shell),
            (false, None) => {}
        }
    }
    Ok(())
}

/// `params` 里要运行的命令请插件包起来，换成包好的；开终端要设的环境加进 `env`。
fn term_box(
    shared: &Shared,
    params: &mut TermOpen,
    picked: fr_core::runners::Picked,
    env: &mut Vec<(String, String)>,
) -> Result<crate::native::runners::Boxed> {
    let first = params.launch.as_mut().context("no launch")?;
    // 带第一句话的加上界面上不写的参数（同 `type_first_now`）
    let own = match first.prompt.trim().is_empty() {
        true => first.launch.clone(),
        false => first.launch.typed(),
    };
    let start = params.start.as_ref().map_or("", |start| &start.command);
    let boxed = shared.native.wrap(crate::native::runners::Want {
        picked,
        command: &own.command,
        program: fr_core::program::Program::of_command(start),
        env: crate::launch_env::lift(start).into_iter().collect(),
        cwd: &params.cwd,
        tty: true,
        ..Default::default()
    })?;
    first.launch = boxed.launch(&own, crate::tasks::shell_kind(&params.shell))?;
    env.extend(boxed.env.iter().cloned());
    params
        .start
        .get_or_insert_with(|| fr_core::protocol::SessionStart::command(&own.command))
        .runner = Some(boxed.picked.clone());
    Ok(boxed)
}

/// 程序输入以后这么久还没在 shell 里跑起来：没装、参数不对，不等了
const CHAT_START_WAIT: Duration = Duration::from_secs(10);
/// 第一句话最多拿着这么久：程序一直在问（信任目录、登录）没人答，不交了
const CHAT_FIRST_WAIT: Duration = Duration::from_secs(600);
/// 连着这么多次（半秒看一次）都停在输入框上才交第一句话
const CHAT_FIRST_STEADY: u32 = 3;

/// 转交（`chat.open` 带 `from`）时交给新程序的第一句话：一句开场白带着原来那份记录的路径，后面接用户写
/// 的。不导出原对话（换一家多半是因为原来那家额度用完了，程序自己读得懂）；原会话不动。没带 `from` 是
/// None。
fn handoff_text(shared: &Shared, open: &fr_core::agent::Open) -> Result<Option<(String, String)>> {
    if open.from.is_empty() {
        return Ok(None);
    }
    let unable = || anyhow::anyhow!(tr("无法转交：未找到原会话的记录"));
    let reference = (shared.native.term_reference(&open.from))
        .or_else(|| term_source(shared, &open.from).ok()?.reference(shared))
        .ok_or_else(unable)?;
    let found = shared.native.handoff_path(&reference)?;
    let program = fr_core::program::Program::by_id(&reference.program)
        .map_or(reference.program.as_str(), |program| program.label());
    let line = match &found.conversation {
        Some(id) => tf!(
            "请接续 {path} 中的会话 {id}（{program} 的对话记录）",
            path = found.path,
            id = id,
            program = program
        ),
        None => tf!(
            "请接续会话 {path}（{program} 的对话记录）",
            path = found.path,
            program = program
        ),
    };
    let text = match open.text.trim() {
        "" => line,
        text => format!("{line}\n\n{text}"),
    };
    Ok(Some((text, found.path)))
}

/// [`chat_open_native`] 另外要知道的。
#[derive(Default)]
pub(crate) struct ChatMore {
    /// 接着用的现成的工作树（定时任务那次运行建的，已经建回原处），结束时照常处理它
    pub kept: Option<fr_core::worktree::Made>,
    /// 转交的记录在哪
    pub handoff: Option<String>,
}

/// 开成对话的 `open` 用哪个运行环境：这次说的；接着归档的会话照它原来的；别的照命令对得上的预设。
fn chat_runner(
    shared: &Shared,
    open: &fr_core::agent::Open,
    preset: Option<&fr_core::preset::Preset>,
) -> Option<fr_core::runners::Picked> {
    let archived = (!open.resume.is_empty() && open.runner.is_none())
        .then(|| shared.archive.list())
        .and_then(|list| {
            (list.into_iter()).find(|one| one.resume.as_deref() == Some(open.resume.as_str()))
        });
    match archived {
        Some(archived) => fr_core::runners::chosen(archived.start?.runner.as_ref(), None),
        None => fr_core::runners::chosen(
            open.runner.as_ref(),
            preset.and_then(|preset| preset.runner.as_ref()),
        ),
    }
}

/// `chat.open`：开一个没有客户端接着的终端，照 agent 实现
/// 给的启动计划替用户输入命令和第一句话，回终端的编号。各端先把它显示成对话
/// （[`fr_core::protocol::SessionStart::chat`]）；程序连上对话以前会话列表里报「正在启动」
/// （[`crate::native::Native::expect`]），没起来就不再报，各端显示终端，看得到出了什么错。
pub(crate) fn chat_open_native(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    open: fr_core::agent::Open,
    more: ChatMore,
) -> Result<String> {
    use fr_core::task::{Launch, PromptVia};
    // 第一句话附的图片：存到主机上，路径接在话后面
    let mut open = open;
    if !open.images.is_empty() {
        open.text = shared
            .native
            .attach(&open.text, &std::mem::take(&mut open.images))?;
    }
    let program = open.agent;
    let mut options = std::collections::BTreeMap::new();
    for (name, value) in [
        ("model", &open.model),
        ("effort", &open.effort),
        ("mode", &open.mode),
        ("tier", &open.tier),
    ] {
        if !value.is_empty() {
            options.insert(name.to_string(), json!(value));
        }
    }
    // 和读归档的一样认是哪一套配置、哪个目录，插件照它找记录
    let resume = (!open.resume.is_empty()).then(|| {
        (shared.native)
            .reference(program.id, &open.command, &open.cwd, &open.resume)
            .unwrap_or_else(|| fr_plugin::proto::Ref {
                program: program.id.to_string(),
                conversation: open.resume.clone(),
                ..Default::default()
            })
    });
    let shell = crate::tasks::shell_kind(&open.shell);
    let unsafe_word = |word: String| {
        ApiError::new(
            ErrorCode::BadRequest,
            tf!(
                "无法在此主机的 shell 中原样传入参数 {word}。请将命令写成一行。",
                word = word
            ),
        )
    };
    // 没用预设的照程序表里的命令（进不进备用屏这些写在那里）
    let builtin = program.spec().preset.as_ref().map_or("", |own| own.command);
    let base = match open.command.trim() {
        "" => builtin,
        base => base,
    };
    // 会话照开它的预设起名、画图标（同从预设开的终端）：命令对得上的那个预设；对不上的照程序的名字
    let presets = fr_core::preset::resolved(&shared.workspaces.get());
    let preset = presets.iter().find(|preset| preset.run() == base);
    let runner = chat_runner(shared, &open, preset);
    // 选了运行环境的要知道开在哪个目录才问得了：先看能不能包，工作树建好了再问
    let planned = match &runner {
        Some(picked) => {
            (shared.native).check_runner(picked, Some(base).filter(|base| !base.is_empty()))?;
            None
        }
        None => {
            let plan = (shared.native).plan(program.id, &open.cwd, options.clone(), resume.clone());
            let plan = plan?;
            if let Some(why) = crate::native::runners::unmet(&plan, &options, true) {
                bail!("{why}");
            }
            Some(plan)
        }
    };
    // 新开工作树：照仓库的设置建，终端开在里面，先运行准备命令
    let (mut cwd, mut made, mut prep) = (open.cwd.clone(), more.kept, None);
    let mut fresh = None;
    if let Some(new) = &open.worktree {
        let setup = shared
            .workspaces
            .get()
            .worktree_of(&open.cwd, cfg!(windows));
        let (tree, failed) = (shared.repos).with_write_lock(Path::new(&open.cwd), || {
            crate::worktree::for_session(&open.cwd, new, &setup, &conn.env())
        })?;
        log_failed(&tree, &failed);
        cwd = tree.path.clone();
        prep = (!setup.prep.is_empty()).then(|| setup.prep.clone());
        fresh = Some(tree.clone());
        made = Some(tree);
    }
    // 开不成：刚建的工作树和分支一起删掉（还没人动过）
    let undo = || {
        if let Some(tree) = &fresh {
            let repo = Path::new(&tree.repo);
            crate::worktree::remove(repo, &tree.path, Some(&tree.branch), Some(&tree.base));
        }
    };
    let own = program.bin().to_string();
    let mut boxed = match runner {
        Some(picked) => {
            let wrapped = shared.native.wrap(crate::native::runners::Want {
                picked,
                command: if base.is_empty() { &own } else { base },
                program: Some(program),
                cwd: &cwd,
                options,
                resume,
                handoff: more.handoff,
                chat: true,
                tty: true,
                ..Default::default()
            });
            Some(wrapped.inspect_err(|_| undo())?)
        }
        None => None,
    };
    let plan = planned
        .or_else(|| boxed.as_mut()?.plan.take())
        .unwrap_or_default();
    // 预设的命令（前面带着配置目录）后面接上计划给的参数；没用预设的整条照计划
    let command = match (&boxed, base) {
        (Some(boxed), _) => boxed.command.clone(),
        (None, "") => shell.argv_line(&plan.argv).map_err(unsafe_word)?,
        (None, base) => {
            let args = plan.argv.get(1..).unwrap_or_default();
            let args = shell.args_line(args).map_err(unsafe_word)?;
            format!("{base} {args}").trim().to_string()
        }
    };
    // 第一句话当参数传（程序自己拿着，先问信任目录也不丢）。传不了的（计划里没有这种写法；PowerShell、
    // cmd 里引号没法保证原样到达）kuaid 拿着，等程序停在输入框上再交（见 `first_when_idle`）
    let tail = (plan.with_prompt.as_ref())
        .filter(|with| with.argv.last().is_some_and(|last| last == "{prompt}"))
        .and_then(|with| with.argv.get(plan.argv.len()..with.argv.len() - 1));
    let (prompt, prompt_flag) = match tail {
        Some([]) => (PromptVia::Arg, String::new()),
        Some([flag]) => (PromptVia::Arg, flag.clone()),
        _ => (PromptVia::Paste, String::new()),
    };
    let launch = Launch {
        command: command.clone(),
        prompt,
        prompt_flag,
        exits: false,
    };
    let launch = match &boxed {
        Some(boxed) => boxed.launch(&launch, shell).inspect_err(|_| undo())?,
        None => launch,
    };
    let held = (launch.prompt_via(shell) == PromptVia::Paste && !open.text.trim().is_empty())
        .then(|| open.text.clone());
    let first = fr_core::protocol::TermLaunch {
        launch,
        prompt: match held {
            Some(_) => String::new(),
            None => open.text.clone(),
        },
        repo_vars: false,
    };
    let start = fr_core::protocol::SessionStart {
        command: command.clone(),
        chat: true,
        runner: boxed.as_ref().map(|boxed| boxed.picked.clone()),
        ..match preset {
            Some(preset) => fr_core::protocol::SessionStart::of(preset),
            None => fr_core::protocol::SessionStart::command(&command),
        }
    };
    let mut env = term_env(shared, conn);
    env.push((fr_core::task::PROMPT_ENV.to_string(), open.text.clone()));
    env.extend(plan.env.set.clone());
    env.extend(boxed.iter().flat_map(|boxed| boxed.env.iter().cloned()));
    let size = crate::term::Size::new(120, 32);
    // 进列表以前先记下：列表里头一次出现就带着「正在启动」
    let (native, first_held) = (shared.native.clone(), held.clone());
    let picks = crate::native::Picks {
        model: open.model.clone(),
        effort: open.effort.clone(),
        mode: open.mode.clone(),
    };
    let opened = (shared.terms).open_detached_made(
        &open.key,
        &cwd,
        size,
        env,
        open.shell.clone(),
        Some(start),
        made.clone(),
        Some(Box::new(move |term| {
            native.expect(term, program, first_held, picks)
        })),
    );
    let session = opened.inspect_err(|_| undo())?;
    if let Some(boxed) = boxed {
        session.wrap(boxed.wrapped, &boxed.picked.label);
    }
    let ready = Duration::from_millis(plan.ready_ms.max(30_000));
    let (id, shared, shell) = (session.id.clone(), shared.clone(), open.shell.clone());
    let watched = std::thread::Builder::new()
        .name(format!("chat-open-{id}"))
        .spawn(move || {
            let term = session.id.clone();
            let typed = prep.is_none_or(|prep| crate::tasks::type_prep_now(&session, prep))
                && crate::tasks::type_first_now(&session, first, "", &shell);
            let since = Instant::now();
            let mut ran = false;
            while typed {
                std::thread::sleep(Duration::from_millis(500));
                if shared.native.bound(&term) {
                    if let Some(text) = held {
                        first_when_idle(&shared, &session, &text);
                    }
                    return;
                }
                if !session.glance().alive || since.elapsed() >= ready {
                    break;
                }
                // 没跑起来（没装、参数不对），跑起来又退出了
                let busy = session.busy();
                ran |= busy;
                if !busy && (ran || since.elapsed() >= CHAT_START_WAIT) {
                    break;
                }
            }
            shared.native.unexpect(&term);
        });
    if let Err(err) = watched {
        shared_log(&format!("起不了等 {id} 启动的线程：{err}"));
    }
    Ok(id)
}

fn shared_log(text: &str) {
    crate::daemon::log(text);
}

/// 「新建对话」写的第一句话，没当参数传的：等程序停在输入框上（先问信任目录的，答完以后）交给它。程序
/// 退出了、[`CHAT_FIRST_WAIT`] 还没等到的不交。
fn first_when_idle(shared: &Shared, session: &crate::term::Session, text: &str) {
    let since = Instant::now();
    let waiting = || session.glance().alive && since.elapsed() < CHAT_FIRST_WAIT;
    // 连着几次都停在输入框上才交：刚起来时输入框会闪一下，接着换成别的（问信任目录）
    let mut steady = 0;
    let sent = loop {
        let status = shared.native.stage(&session.id);
        steady = match status {
            Some(fr_core::agent::Status::Idle) => steady + 1,
            _ => 0,
        };
        match status {
            Some(fr_core::agent::Status::Idle) if steady < CHAT_FIRST_STEADY => {}
            Some(fr_core::agent::Status::Idle) => {
                match shared.native.send(&session.id, text, &[]) {
                    // 刚看到的输入框又被盖住了（启动时一闪而过，接着问信任目录）：什么都还没写，接着等
                    Err(err) if crate::native::not_ready(&err) && waiting() => {}
                    sent => break sent.map(|_| ()),
                }
            }
            Some(_) if waiting() => {}
            _ => break Err(anyhow::anyhow!("没等到程序停在输入框上")),
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    if let Err(err) = &sent {
        shared_log(&format!(
            "会话 {} 的第一句话没交给程序：{err:#}",
            session.id
        ));
    }
    shared.native.held_done(&session.id, sent.is_ok());
}

/// 拷不进工作树的文件记日志（终端里没处写）。
pub(super) fn log_failed(made: &fr_core::worktree::Made, failed: &[String]) {
    for line in failed {
        crate::daemon::log(&format!("工作树 {} 拷文件失败：{line}", made.path));
    }
}

/// 归档起的名字（归档时从名字登记表记下的）；没起是空的。
pub(super) fn archived_name(shared: &Shared, archive: &str) -> String {
    (shared.archive.info(archive)).map_or_else(|_| String::new(), |info| info.name)
}

/// 归档「继续」开出来的会话 `id`：名字照归档时起的。
pub(super) fn name_back(shared: &Shared, id: &str, name: &str) {
    if name.is_empty() {
        return;
    }
    if let Err(err) = shared.terms.set(id, Some(name), None, None) {
        crate::daemon::log(&format!("会话 {id} 从归档继续，名字没写上：{err:#}"));
    }
}

pub(super) fn term_env(shared: &Shared, conn: &Conn) -> Vec<(String, String)> {
    let sock = conn.auth_sock.locked().clone();
    let stable = match (&shared.control, sock) {
        (Some(control), Some(sock)) => control.auth_sock(&sock),
        (_, sock) => sock,
    };
    stable
        .map(|sock| vec![("SSH_AUTH_SOCK".to_string(), sock)])
        .unwrap_or_default()
}

/// 启动 git，在单独的线程里收输出，处理请求的线程接着读下一个请求。
pub(super) fn start_git(conn: &Arc<Conn>, request: Request, payload: Vec<u8>) {
    let id = request.id;
    let params: GitParams = match serde_json::from_value(request.params).map_err(bad) {
        Ok(params) => params,
        Err(err) => return conn.reply(id, Err(err)),
    };
    let stdin = (request.bytes > 0).then_some(payload);
    let on_stderr: Option<OnStderr> = (params.stream && params.progress).then(|| {
        let out = conn.out.clone();
        Box::new(move |chunk: &[u8]| {
            let header = Response {
                id,
                chunk: true,
                err: true,
                bytes: chunk.len() as u64,
                ..Default::default()
            };
            out.send(&header, chunk);
        }) as OnStderr
    });
    let spawned = exec::spawn_env(
        Path::new(&params.repo),
        &params.args,
        stdin,
        on_stderr,
        &conn.env(),
    );
    let (process, killer) = match spawned {
        Ok(started) => started,
        Err(err) => return conn.reply(id, Err(err)),
    };
    conn.running.locked().insert(id, Stop::Kill(killer));

    let conn = conn.clone();
    spawn(move || {
        let outcome = if params.stream {
            process
                .finish(|chunk| {
                    let header = Response {
                        id,
                        chunk: true,
                        bytes: chunk.len() as u64,
                        ..Default::default()
                    };
                    conn.send(&header, chunk);
                })
                .map(|finished| (finished, Vec::new()))
        } else {
            process
                .collect()
                .map(|(stdout, finished)| (finished, stdout))
        };
        conn.running.locked().remove(&id);
        match outcome {
            Ok((finished, stdout)) => {
                let result = GitResult {
                    code: finished.code,
                    stderr: finished.stderr,
                    ms: finished.elapsed.as_millis() as u64,
                };
                let response = Response {
                    id,
                    result: Some(serde_json::to_value(result).unwrap_or_default()),
                    bytes: stdout.len() as u64,
                    ..Default::default()
                };
                conn.send(&response, &stdout);
            }
            Err(err) => conn.reply(id, Err(err)),
        }
    });
}

/// 这台电脑上 git 的版本（`git --version` 的输出，没有 git 为空）。每次握手都重新问：常驻进程一直在，主机上
/// 升级了 git，新连上的客户端要看到新的版本（Git 页按它核对最低版本，见
/// `fr_core::git::MIN_VERSION`）。不开窗口：Windows 上常驻进程没有控制台，起的 git 会新开一个，
/// 桌面上闪一下（默认终端是 Windows Terminal 时，远程桌面断开着还会留下接不上的控制台进程），
/// 命令行每条命令都握一次手。
pub(super) fn git_version() -> String {
    version_of(&fr_core::git::program())
        .or_else(refind_git)
        .unwrap_or_default()
}

/// `program --version` 的输出；起不来、出错是 None。
pub(super) fn version_of(program: &std::ffi::OsStr) -> Option<String> {
    let mut cmd = Command::new(program);
    fr_core::ssh::no_window(&mut cmd);
    cmd.arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// 起不来 git 时再找一次，找到了回它的 `--version`。Windows：常驻进程启动以后才装的 git 不在它自己的
/// PATH 里，照注册表现在的 PATH 找；找到了以后起 git 都用它（[`fr_core::git::set_program`]）。装好以后
/// 重新连接、在 Git 页点「重试」就行，不用重启常驻进程。
pub(crate) fn refind_git() -> Option<String> {
    #[cfg(windows)]
    if let Some(git) = crate::win::fresh_program("git.exe")
        && let Some(found) = version_of(git.as_os_str())
    {
        crate::daemon::log(&format!("找到新装的 git：{}", git.display()));
        fr_core::git::set_program(git);
        return Some(found);
    }
    None
}
