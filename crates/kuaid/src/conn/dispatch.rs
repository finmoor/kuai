//! 一条请求按方法分派（[`handle`]），以及 Windows 上的登录请求和给 1.x 客户端的过渡回话。

use super::*;

/// `mcp.send`：收到一条推一条，取消、断开时停下。
fn send_mcp(conn: &Arc<Conn>, id: u64, params: Value) {
    let conn = conn.clone();
    spawn(move || {
        let mut hold = |killer| {
            (conn.running.locked()).insert(id, Stop::Kill(killer));
        };
        let done = crate::mcp::send(params, &mut hold, &mut |sent| {
            let response = Response {
                id,
                chunk: true,
                result: serde_json::to_value(sent).ok(),
                ..Default::default()
            };
            conn.send(&response, &[]);
        });
        conn.running.locked().remove(&id);
        conn.reply(id, done);
    });
}

pub(super) fn handle(
    shared: &Arc<Shared>,
    conn: &Arc<Conn>,
    request: Request,
    payload: Vec<u8>,
    watchers: &mut Watchers,
) {
    let id = request.id;
    let param = |name: &str| request.params.get(name);
    let text = |name: &str| {
        param(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match request.method.as_str() {
        m::GIT_EXEC => start_git(conn, request, payload),
        "cancel" => {
            if let Some(target) = param("id").and_then(Value::as_u64) {
                // 不会卡住读下一个请求：Windows 上要启动 taskkill，kill 放在别的线程里做
                if let Some(running) = conn.running.locked().get(&target).cloned() {
                    running.stop();
                }
                conn.unask(target);
                watchers.remove(&target);
                shared.events.leave(conn.id, Some(target));
                shared.repos.tidy();
                conn.opening.locked().remove(&target);
                shared.terms.detach(conn.id, Some(target));
                shared.native.unwatch(conn.id, Some(target));
                conn.relays.kill(target);
                conn.sftp.cancel(target);
            }
        }
        m::EVENTS_SUBSCRIBE => {
            if let Err(err) = subscribe(shared, conn, id, request.params) {
                conn.reply(id, Err(err));
            }
        }
        method if m::REPO_READS.contains(&method) => repo_request(shared, conn, request, payload),
        method if fr_core::write::METHODS.contains(&method) => {
            let ask = match fr_core::write::WriteAsk::parse(method, request.params, payload) {
                Some(Ok(ask)) => ask,
                Some(Err(err)) => return conn.reply(id, Err(bad(err))),
                None => return conn.reply(id, Err(bad_param("method"))),
            };
            // 移除工作树（Git 页）：同会话页的「移除」（`worktree.remove`），还有会话开在里面就不删。
            // 原来只看 Git 页自己进过的那一层，会话页、别的窗口开在里面的会话照删
            if let fr_core::write::Write::WorktreeDelete(remove) = &ask.write
                && worktree_busy(shared, &remove.path)
            {
                let busy = ApiError::new(ErrorCode::Conflict, tr("此工作树中仍有会话，请先结束"));
                return conn.reply(id, Err(anyhow::anyhow!(busy)));
            }
            let op = shared
                .operations
                .start(method, std::slice::from_ref(&ask.repo));
            shared.repos.write(op.clone(), ask, conn.env());
            wait_operation(conn, id, op);
        }
        m::REPO_CLONE => {
            let ask: fr_core::write::CloneAsk = match serde_json::from_value(request.params) {
                Ok(ask) => ask,
                Err(err) => return conn.reply(id, Err(bad(err))),
            };
            let target = format!("{}/{}", ask.parent.trim_end_matches(['/', '\\']), ask.name);
            let op = shared.operations.start(m::REPO_CLONE, &[target]);
            shared.repos.clone_repo(op.clone(), ask, conn.env());
            wait_operation(conn, id, op);
        }
        m::REPO_FETCH | m::REPO_PULL => {
            let ask: fr_core::operation::RemoteAsk =
                match serde_json::from_value(request.params).map_err(bad) {
                    Ok(ask) => ask,
                    Err(err) => return conn.reply(id, Err(err)),
                };
            if ask.repos.is_empty() {
                return conn.reply(id, Err(bad_param("repos")));
            }
            let op = shared.operations.start(&request.method, &ask.repos);
            let pull = request.method == m::REPO_PULL;
            shared.repos.remote(op.clone(), pull, ask.prune, conn.env());
            conn.reply(
                id,
                serde_json::to_value(op.snapshot().0).map_err(Into::into),
            );
        }
        m::OPERATION_GET | m::OPERATION_CANCEL => {
            let found =
                (param("id").and_then(Value::as_str)).and_then(|op| shared.operations.get(op));
            let Some(op) = found else {
                return conn.reply(id, Err(gone(tr("操作不存在或已过期"))));
            };
            if request.method == m::OPERATION_CANCEL {
                op.cancel();
            }
            conn.reply(
                id,
                serde_json::to_value(op.snapshot().0).map_err(Into::into),
            );
        }
        m::OPERATION_WAIT => {
            let found =
                (param("id").and_then(Value::as_str)).and_then(|op| shared.operations.get(op));
            let Some(op) = found else {
                return conn.reply(id, Err(gone(tr("操作不存在或已过期"))));
            };
            wait_operation(conn, id, op);
        }
        // 归档
        "archive.delete" => {
            let deleted = required(&request.params, "id")
                .and_then(|archive| shared.archive.delete(&archive))
                .map(|_| json!({}));
            conn.reply(id, deleted);
        }
        "archive.rename" => {
            let name = text("name");
            let renamed = required(&request.params, "id")
                .and_then(|archive| shared.archive.rename(&archive, &name));
            conn.reply(id, renamed.map(|()| json!({})));
        }
        "archive.view" => {
            match required(&request.params, "id")
                .and_then(|archive| shared.archive.screen(&archive))
            {
                Ok((info, dump)) => {
                    let opened = TermOpened {
                        term: format!("{ARCHIVE_TERM}{}", info.id),
                        created: false,
                        restore: vec![dump.len() as u64],
                    };
                    let header = Response {
                        id,
                        chunk: true,
                        result: Some(json!(opened)),
                        ..Default::default()
                    };
                    conn.out.push(&header, &[]);
                    crate::term::push_dump(&conn.out, id, &dump);
                    conn.out
                        .push(&crate::term::exit_message(id, info.exit, None), &[]);
                }
                Err(err) => conn.reply(id, Err(err)),
            }
        }
        // 存画面、认会话号要读文件，放到自己的线程里
        m::SESSION_ARCHIVE => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(session) => {
                let name = text("name");
                let (conn, shared) = (conn.clone(), shared.clone());
                // 为它新建的工作树照仓库的设置处理：删了的「继续」时照分支建回来
                spawn(move || {
                    let made = made_of(&shared, &session);
                    conn.reply(id, archive_session(&shared, &session, &name));
                    worktree_after(&shared, made);
                });
            }
        },
        m::RELAY_OPEN => {
            let params = match serde_json::from_value::<RelayOpen>(request.params) {
                Ok(params) => params,
                Err(err) => return conn.reply(id, Err(bad(err))),
            };
            let listed = shared.workspaces.get();
            if (listed.server(&params.server)).is_some_and(|server| server.reach.is_some()) {
                // 问插件要等：放到自己的线程里
                conn.relays.reserve(id);
                let (shared, conn) = (shared.clone(), conn.clone());
                return spawn(move || relay_reach(&shared, &conn, id, &params));
            }
            let opened = Ok(params).and_then(|params| {
                let helper = own_exe()?;
                let store = shared.workspaces.get();
                let env = conn.env();
                let asker = crate::sshx::login::Asker {
                    conn: conn.id,
                    request: id,
                    env: &env,
                    helper: &helper,
                    quiet: params.quiet,
                };
                let secret_of = |host: &str| {
                    let server = store.server(host)?;
                    (shared.hosts.secret(server))
                        .filter(|_| !(params.plain && !server.password_auth))
                };
                let server = (params.server.as_str(), params.command.as_str());
                let askpass = shared.hosts.askpass_env();
                let (cmd, tags, way) =
                    crate::relay::command(&store, &secret_of, server, &asker, &askpass)?;
                // 用知道的私钥口令只试公钥认证的（被拒绝时告诉客户端，它不带口令再来一次）
                let keyed = {
                    let (target, route) = way.nodes();
                    (route.iter().chain([target]))
                        .any(|node| !node.password_auth && secret_of(&node.id).is_some())
                };
                // 标记在转接结束、起不来时撤掉
                let tags = crate::dial::Tags(tags);
                let pipes = shared.hosts.spawn(cmd)?;
                // 客户端答的密码、口令登录上了就记着：它这次连接后面的 ssh、之后重连不用再问
                let hosts = shared.hosts.clone();
                conn.relays.open(
                    id,
                    (pipes, Some(way), keyed),
                    &conn.out,
                    move |login| match login {
                        Login::Passed => hosts.remember(&store, &tags.0),
                        Login::Denied => hosts.distrust(&tags.0, |_| false),
                    },
                );
                Ok(())
            });
            if let Err(err) = opened {
                conn.reply(id, Err(err));
            }
        }
        m::RELAY_INPUT => {
            if let Some(relay) = param("relay").and_then(Value::as_u64) {
                if let Some(count) = param("ack").and_then(Value::as_u64) {
                    return conn.relays.ack(relay, count);
                }
                let eof = param("eof").and_then(Value::as_bool) == Some(true);
                conn.relays.input(relay, payload, eof);
            }
        }
        "task.apply" => {
            let client = conn.client.locked().clone();
            let mut params = request.params;
            shared.tasks.fill(&mut params);
            let applied = serde_json::from_value::<TaskApply>(params)
                .map_err(bad)
                .and_then(|params| {
                    let bad = |err| ApiError::new(fr_core::protocol::ErrorCode::BadRequest, err);
                    // 挂的触发器、插件带来的步骤和任务种类：有这一种、要填的填了才收
                    for op in &params.ops {
                        let fr_core::tasks::TaskOp::Set { task, .. } = op else {
                            continue;
                        };
                        let old = shared.tasks.task(&task.id);
                        if let Some(on) = &task.on {
                            let old = old.as_ref().and_then(|old| old.on.as_ref());
                            shared.native.check_on(on, old).map_err(bad)?;
                        }
                        (shared.native.check_steps(task, old.as_ref())).map_err(bad)?;
                        crate::tasks::check_runner(shared, task, old.as_ref())?;
                    }
                    shared.tasks.apply_from(params.ops, &client)
                })
                .and_then(|file| Ok(serde_json::to_value(file)?));
            shared.native.sync_triggers();
            conn.reply(id, applied);
        }
        fr_core::tasks::TRIGGERS => {
            // `errors`：挂了触发器而插件盯不了的任务（编号 → 原因）
            let triggers = shared.native.trigger_kinds();
            let errors = shared.native.triggers().errors();
            let listed = serde_json::json!({ "triggers": triggers, "errors": errors });
            conn.reply(id, Ok(listed));
        }
        fr_core::steps::KINDS => {
            let kinds = shared.native.task_kinds();
            conn.reply(id, Ok(json!(kinds)));
        }
        fr_core::runners::KINDS => {
            let kinds = shared.native.runner_kinds();
            conn.reply(id, Ok(json!(kinds)));
        }
        m::TASK_STEP => {
            let index = (request.params.get("index").and_then(Value::as_u64)).unwrap_or_default();
            let output = required(&request.params, "run")
                .and_then(|run| shared.tasks.output(&run, index as usize))
                .map(|output| json!(output));
            conn.reply(id, output);
        }
        // 开会话要等一会儿：放到自己的线程里
        m::TASK_CONTINUE => match required(&request.params, "run") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(run) => {
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || {
                    let made = shared.tasks.continue_run(&shared, &conn, &run);
                    conn.reply(id, made.map(|id| json!({ "id": id })));
                });
            }
        },
        // 立即运行：开终端可能要等一会儿（Windows 上要等托管进程起来），放到自己的线程里
        "task.run" => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(task) => {
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || {
                    let run = shared.tasks.run_now(&shared, &task);
                    conn.reply(id, run.and_then(|run| Ok(serde_json::to_value(run)?)));
                });
            }
        },
        // 读模型列表要运行程序（OpenCode、Antigravity CLI 要好几秒），放到自己的线程里
        "models.list" => {
            let asked =
                serde_json::from_value::<fr_core::tasks::ModelAsk>(request.params).map_err(bad);
            let conn = conn.clone();
            let shared = shared.clone();
            spawn(move || {
                let list = asked.and_then(|ask| crate::models::list(&ask, &shared.native));
                conn.reply(id, list.and_then(|list| Ok(serde_json::to_value(list)?)));
            });
        }
        // 给 AI 程序的 kuai 技能：从预设推目录在 Linux 上要问登录 shell 的环境变量，放到自己的线程里
        method if method.starts_with("skill.") => {
            let store = shared.workspaces.get();
            let conn = conn.clone();
            spawn(move || conn.reply(id, crate::skill::request(&store, &request)));
        }
        // 查、写信任：Linux 上头一次要问登录 shell 的环境变量，也放到自己的线程里
        m::TRUST_GET | m::TRUST_GRANT => {
            let grant = request.method == m::TRUST_GRANT;
            let asked = serde_json::from_value::<fr_core::tasks::TrustAsk>(request.params)
                .map_err(bad)
                .map(|ask| fr_core::tasks::TrustAsk { grant, ..ask });
            let conn = conn.clone();
            spawn(move || {
                let state = asked.and_then(|ask| crate::tasks::trust(&ask));
                conn.reply(id, state.and_then(|state| Ok(serde_json::to_value(state)?)));
            });
        }
        // 添加手机（见 `pair`）：读写 authorized_keys、试连、等提权的进程代写，放到自己的线程里；
        // 客户端取消、断开了不等
        m::PAIR_CHECK
        | m::PAIR_START
        | m::PAIR_LIST
        | m::PAIR_ANSWER
        | m::PAIR_CANCEL
        | m::PAIR_PROBE
        | m::PAIR_ADDRESSES
        | m::PAIR_WAIT
        | m::PHONE_LIST
        | m::PHONE_REMOVE => {
            let (method, params, conn) = (request.method.clone(), request.params, conn.clone());
            let origin = conn.pair_origin();
            let shared = shared.clone();
            let stop = Arc::new(AtomicBool::new(false));
            (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
            spawn(move || {
                let stopped = || stop.load(Ordering::Relaxed);
                let result = crate::pair::request(&method, params, origin, &stopped);
                // 提权的进程写过公钥了：主机的那些也在里面
                if method == m::PAIR_WAIT
                    && let Ok(done) = &result
                    && let Ok(done) = serde_json::from_value(done.clone())
                    && let Err(err) = crate::let_in::written(&shared, &done)
                {
                    crate::daemon::log(&format!("Could not save host keys: {err:#}"));
                }
                conn.running.locked().remove(&id);
                if !stopped() {
                    conn.reply(id, result);
                }
            });
        }
        // 名单里的主机登录这台（见 `let_in`）：写公钥可能要等提权的进程
        m::HOST_ENTER
        | m::HOST_PASS
        | m::HOST_ASK
        | m::HOST_LEAVE
        | m::HOST_SUCCEED
        | m::HOST_RENEW
        | m::HOST_KEYS
        | m::HOST_JOIN_START
        | m::HOST_JOIN_STATE
        | m::HOST_JOIN_CANCEL
        | m::HOST_JOIN
        | m::HOST_JOIN_TAKE
        | m::HOST_JOIN_FINISH => {
            let (shared, conn) = (shared.clone(), conn.clone());
            let origin = conn.pair_origin();
            let stop = Arc::new(AtomicBool::new(false));
            (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
            spawn(move || {
                let stopped = || stop.load(Ordering::Relaxed);
                let result = listed_request(&shared, request, origin, &stopped);
                conn.running.locked().remove(&id);
                if !stopped() {
                    conn.reply(id, result);
                }
            });
        }
        // 排查、录样本用（`kuai api talk.inspect`）：各终端里的 AI 程序现在认成了什么；一个终端现在的
        // 一屏和对它的判断（见 `crate::native`）
        "talk.inspect" => {
            let term = request.params["term"].as_str();
            conn.reply(id, Ok(shared.native.inspect(term)));
        }
        // 在各家存着的全部对话里找字
        fr_core::talk_search::METHOD => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let found = serde_json::from_value(params)
                    .map_err(bad)
                    .and_then(|ask| super::talks::search(&shared, &ask));
                conn.reply(id, found.and_then(|found| Ok(serde_json::to_value(found)?)));
            });
        }
        // 原生会话：这个目录下有过的对话；只读地看一个没在跑的对话；在一个对话里找字。要起插件、读文件，
        // 各在各的线程里
        "conversations.list" | fr_core::talk_search::PAST | m::CHAT_READ | m::CHAT_FIND => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (request.method.clone(), request.params);
            called.spawn(move || {
                let result = match method.as_str() {
                    m::CHAT_READ => serde_json::from_value(params)
                        .map_err(bad)
                        .and_then(|ask| shared.native.read(&ask))
                        .and_then(|page| Ok(serde_json::to_value(page)?)),
                    fr_core::talk_search::PAST => serde_json::from_value(params)
                        .map_err(bad)
                        .and_then(|ask| super::talks::past(&shared, &ask))
                        .and_then(|found| Ok(serde_json::to_value(found)?)),
                    m::CHAT_FIND => serde_json::from_value(params)
                        .map_err(bad)
                        .and_then(|ask| super::talks::find(&shared, &ask))
                        .and_then(|found| Ok(serde_json::to_value(found)?)),
                    _ => serde_json::from_value(params)
                        .map_err(bad)
                        .and_then(|ask| shared.native.conversations(&ask))
                        .and_then(|list| Ok(serde_json::to_value(list)?)),
                };
                conn.reply(id, result);
            });
        }
        // 插件带来的命令：运行一条
        fr_core::plugins::method::RUN => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = serde_json::from_value::<fr_core::plugins::RunAsk>(params)
                    .map_err(bad)
                    .and_then(|ask| {
                        let fill = |target| targets::fill(&shared, target);
                        shared.native.run_command(ask, fill)
                    });
                conn.reply(id, done.and_then(|done| Ok(serde_json::to_value(done)?)));
            });
        }
        // 点了插件加的链接
        fr_core::plugins::method::LINK_OPEN => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = serde_json::from_value::<fr_core::plugins::LinkAsk>(params)
                    .map_err(bad)
                    .and_then(|mut ask| {
                        place(&shared, &ask.session, &mut ask.cwd);
                        shared.native.open_link(ask)
                    });
                conn.reply(id, done.and_then(|done| Ok(serde_json::to_value(done)?)));
            });
        }
        // 打一个字问一次，字变了客户端取消上一次的
        fr_core::plugins::method::MENTION => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = serde_json::from_value::<fr_core::plugins::MentionAsk>(params)
                    .map_err(bad)
                    .and_then(|mut ask| {
                        place(&shared, &ask.session, &mut ask.cwd);
                        let sessions =
                            crate::mail::mentions(&shared, &ask.query, &ask.session, &ask.cwd);
                        // 只打了 `@`：先回会话，再叫插件起来
                        if ask.query.is_empty() {
                            let found = fr_core::plugins::Mentions {
                                items: sessions,
                                ..Default::default()
                            };
                            conn.reply(id, Ok(serde_json::to_value(found)?));
                            shared.native.mentions(ask);
                            return Ok(None);
                        }
                        let mut found = shared.native.mentions(ask);
                        found.items.splice(0..0, sessions);
                        Ok(Some(serde_json::to_value(found)?))
                    });
                if let Some(done) = done.transpose() {
                    conn.reply(id, done);
                }
            });
        }
        fr_core::plugins::method::CONTEXT => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = serde_json::from_value::<fr_core::plugins::BackgroundAsk>(params)
                    .map_err(bad)
                    .and_then(|ask| {
                        // 接着以前的对话、子代理：插件的资料不再给
                        let mut found = match ask.how.as_str() {
                            "resume" | "subagent" => fr_core::plugins::Background::default(),
                            _ => shared.native.background(&ask),
                        };
                        if let Some(hub) = crate::mcp::hub().filter(|_| !ask.term.is_empty()) {
                            found.project = hub.project_note(&ask.term);
                        }
                        Ok(serde_json::to_value(found)?)
                    });
                conn.reply(id, done);
            });
        }
        // 找套着的仓库可能慢
        fr_core::folders::BRIEF => {
            let (conn, params) = (conn.clone(), request.params);
            spawn(move || {
                let done = serde_json::from_value::<fr_core::folders::Ask>(params)
                    .map_err(bad)
                    .and_then(|ask| {
                        let brief = crate::folders::here().map(|folders| folders.brief(&ask));
                        Ok(serde_json::to_value(brief.unwrap_or_default())?)
                    });
                conn.reply(id, done);
            });
        }
        // 要跑 git
        fr_core::plugins::method::LINK_WEB => {
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            spawn(move || {
                let done = serde_json::from_value::<fr_core::plugins::WebAsk>(params)
                    .map_err(bad)
                    .and_then(|mut ask| {
                        place(&shared, &ask.session, &mut ask.cwd);
                        let web = crate::repo::web_at(&ask.cwd);
                        Ok(serde_json::to_value(fr_core::plugins::RepoWeb { web })?)
                    });
                conn.reply(id, done);
            });
        }
        // 可能要等他解锁
        fr_core::plugins::method::SECRET_LIST => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| shared.native.secrets(ask))
                    .and_then(|found| Ok(serde_json::to_value(found)?));
                conn.reply(id, done);
            });
        }
        fr_core::plugins::method::FIELD_OPTIONS => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| shared.native.field_options(ask))
                    .and_then(|found| Ok(serde_json::to_value(found)?));
                conn.reply(id, done);
            });
        }
        fr_core::plugins::method::CONNECT_TEST => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| crate::sshx::plugged::test(&shared, &conn, ask))
                    .map(|message| json!(fr_core::plugins::Connected { message }));
                conn.reply(id, done);
            });
        }
        // 一直不结束：开着的样子变了回一块，取消、断开就关
        fr_core::plugins::method::CONNECT_OPEN => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| connect_web(&shared, &conn, id, ask))
                    .map(|()| json!({}));
                conn.reply(id, done);
            });
        }
        fr_core::plugins::method::USING => {
            let done = required(&request.params, "plugin")
                .and_then(|plugin| shared.native.using(&plugin))
                .and_then(|using| Ok(serde_json::to_value(using)?));
            conn.reply(id, done);
        }
        fr_core::plugins::method::LOG => plugin_log(shared, conn, request),
        fr_core::plugins::method::VIEW_OPEN => open_view(shared, conn, request),
        fr_core::plugins::method::VIEW_SELECT => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| shared.native.select_view(&ask));
                conn.reply(id, done.map(|()| json!({})));
            });
        }
        fr_core::plugins::method::VIEW_ACTION => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| shared.native.act_view(ask))
                    .and_then(|done| Ok(serde_json::to_value(done)?));
                conn.reply(id, done);
            });
        }
        // 网关（或别的主机的 kuaid）跟着一个网页看它开在哪个端口
        fr_core::plugins::method::VIEW_WEB => view_web(shared, conn, request),
        // 浏览器要看插件的网页。可能要等链路
        fr_core::plugins::method::VIEW_TICKET => {
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            spawn(move || {
                let browser = conn.browser.get().map(String::as_str);
                let done = (serde_json::from_value(params).map_err(bad))
                    .and_then(|ask| crate::web::ticket(&shared, browser, &ask))
                    .and_then(|ticket| Ok(serde_json::to_value(ticket)?));
                conn.reply(id, done);
            });
        }
        // PATH 要问登录 shell，头一回要等
        fr_core::shell::LIST => {
            let conn = conn.clone();
            spawn(move || {
                let shells = crate::term::installed_shells();
                conn.reply(id, serde_json::to_value(shells).map_err(Into::into));
            });
        }
        // 导出对话：要读整段记录，可能要起插件
        fr_core::export::FORMATS => {
            let formats = shared.native.formats();
            conn.reply(id, Ok(serde_json::json!({ "formats": formats })));
        }
        fr_core::export::METHOD => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let term = params["id"].as_str().unwrap_or_default();
                let format = params["format"].as_str().unwrap_or_default();
                let done = export_chat(&shared, term, format);
                conn.reply(id, done.and_then(|done| Ok(serde_json::to_value(done)?)));
            });
        }
        // 几台主机之间的同步：要读各家存着的，可能要停插件、取代码
        method if method.starts_with("sync.") => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            spawn(move || conn.reply(id, sync_request(&shared, &method, params)));
        }
        // 会话之间互发消息：要等送到，来取的要等有新的
        method if method.starts_with("mail.") => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            spawn(move || conn.reply(id, crate::mail::request(&shared, &method, params)));
        }
        // MCP 服务的清单。`mcp.open`、`mcp.send` 只给 `kuai mcp run`，凭条说得出是哪次启动
        fr_core::mcp::method::SEND => send_mcp(conn, id, request.params),
        method if method.starts_with("mcp.") => {
            let conn = conn.clone();
            let (method, params) = (method.to_string(), request.params);
            let from = crate::mcp::From {
                conn: conn.id,
                pid: (conn.origin.as_ref()).and_then(|peer| peer.pid),
            };
            spawn(move || conn.reply(id, crate::mcp::answer(&method, params, from)));
        }
        // 技能库
        method if method.starts_with("skills.") => {
            let conn = conn.clone();
            let (method, params) = (method.to_string(), request.params);
            let pid = (conn.origin.as_ref()).and_then(|peer| peer.pid);
            spawn(move || {
                let done = match crate::skills::lib() {
                    None => Err(anyhow::anyhow!("starting")),
                    Some(lib) => {
                        let asker = pid.and_then(|pid| crate::mcp::hub()?.asker(pid));
                        lib.request(&method, params, asker)
                    }
                };
                conn.reply(id, done)
            });
        }
        // 来源：插件、技能、MCP 共用一份名单。要联网
        method if method.starts_with("source.") => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            let pid = (conn.origin.as_ref()).and_then(|peer| peer.pid);
            called.spawn(move || {
                let by_ai = pid.and_then(|pid| crate::mcp::hub()?.asker(pid)).is_some();
                let done = crate::origins::request(&shared, &method, params, by_ai);
                conn.reply(id, done);
            });
        }
        // 项目记忆。`memory.tool` 只给 `kuai mcp run`，凭条说得出是哪次启动
        method if method.starts_with("memory.") => {
            let conn = conn.clone();
            let (method, params) = (method.to_string(), request.params);
            let pid = (conn.origin.as_ref()).and_then(|peer| peer.pid);
            spawn(move || {
                let asker = || pid.and_then(|pid| crate::mcp::hub()?.asker(pid));
                let done = match method == fr_core::memory::method::TOOL {
                    true => crate::memory::told(params),
                    false => {
                        let by = asker().map(|asked| asked.program);
                        crate::memory::answer(&method, params, by.as_deref())
                    }
                };
                conn.reply(id, done)
            });
        }
        // 通知渠道：配、测试。测试要等插件发完
        method if method.starts_with("notify.") => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            called.spawn(move || {
                let done = shared.native.notify_request(&method, params);
                use fr_core::notice::method as n;
                let changes = [n::SET, n::REMOVE];
                if done.is_ok() && changes.contains(&method.as_str()) {
                    shared.replica.changed();
                }
                conn.reply(id, done);
            });
        }
        // 文件预览：交给插件转，可能慢
        fr_core::preview::METHOD => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                conn.reply(id, shared.native.preview(params));
            });
        }
        fr_core::preview_diff::METHOD => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            called.spawn(move || {
                let done = (serde_json::from_value(params).map_err(|err| {
                    ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{err}", err)).into()
                }))
                .and_then(|ask| shared.native.preview_diff(&ask));
                conn.reply(id, done.and_then(|done| Ok(serde_json::to_value(done)?)));
            });
        }
        // 插件：装着哪些、各家程序的各组由谁做；装、更新、卸、启用、停用、指定。要取代码、算摘要，
        // 放到自己的线程里
        // 装到其他主机：这台打成一份交给客户端，客户端再交给那台装上
        "plugin.export" => {
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            spawn(move || conn.reply_with(id, shared.native.plugin_export(params)));
        }
        // 插件的配图：头一次要去取
        fr_core::library::method::SHOT => {
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            spawn(move || conn.reply_with(id, shared.native.plugin_shot(params)));
        }
        "plugin.import" => {
            let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
            spawn(move || conn.reply(id, shared.native.plugin_import(params, &payload)));
        }
        // 主机来源：要起插件、等它列完
        method if method.starts_with("plugin.hosts.") => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            called.spawn(move || {
                conn.reply(id, shared.sources.request(&shared, &method, params));
            });
        }
        // 托管平台：要读仓库的远程、问平台
        method if method.starts_with(fr_core::forge::PREFIX) => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            called.spawn(move || {
                let repos = || shared.workspaces.get().repos.clone();
                let done = (shared.native.plugins()).forge_request(&method, params, repos);
                use fr_core::forge::method as f;
                let changes = [f::SET, f::DELETE];
                if done.is_ok() && changes.contains(&method.as_str()) {
                    shared.replica.changed();
                }
                conn.reply(id, done);
            });
        }
        // 要找程序装没装、问程序
        fr_core::oneshot::GET | fr_core::oneshot::SET | fr_core::oneshot::MESSAGE => {
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (request.method.clone(), request.params);
            called.spawn(move || conn.reply(id, oneshot::request(&shared, &method, params)));
        }
        method if method.starts_with("plugin.") => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (method.to_string(), request.params);
            spawn(move || {
                let removed = (method == "plugin.remove").then(|| params.clone());
                let done = shared.native.plugin_request(&method, params);
                let reads = method == "plugin.list" || method.starts_with("plugin.store.");
                if done.is_ok() && !reads {
                    if let Some(removed) = removed {
                        let name = removed["name"].as_str().unwrap_or_default();
                        shared
                            .sources
                            .removed(&shared, name, removed["data"] == true);
                    }
                    shared.sources.changed(&shared);
                }
                if done.is_ok() && !reads {
                    shared.replica.changed();
                }
                conn.reply(id, done);
            });
        }
        // 要问插件
        "talk.sample" => {
            let term = required(&request.params, "term");
            let (conn, shared) = (conn.clone(), shared.clone());
            spawn(move || {
                let sample = term.and_then(|term| {
                    shared.native.sample(&term).or_else(|err| {
                        // 没连着对话的终端（还没有插件做这家程序）：只给画面
                        let shot = shared.terms.get(&term).and_then(|session| session.shot());
                        let screen = shot
                            .and_then(|shot| crate::native::plain_screen(shot, true))
                            .ok_or(err)?;
                        Ok(serde_json::json!({ "screen": screen }))
                    })
                });
                conn.reply(id, sample);
            });
        }
        // 给不绑仓库的会话建目录、替程序信任它：和 `task_trust` 一样放到自己的线程里
        "session.dir" => {
            let asked = serde_json::from_value::<fr_core::tasks::SessionDirAsk>(request.params)
                .map_err(bad);
            let conn = conn.clone();
            spawn(move || {
                let made = asked.and_then(|ask| crate::tasks::session_dir(&ask));
                conn.reply(id, made.and_then(|made| Ok(serde_json::to_value(made)?)));
            });
        }
        // 定时任务运行出来的：先存下最后的画面再结束，收拾工作树。要在任务锁里跑 git，
        // 放到自己的线程里，不堵着这条连接上的后续请求
        m::SESSION_CLOSE => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(term) => {
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || {
                    let made = made_of(&shared, &term);
                    let session = shared.terms.get(&term);
                    let closed =
                        shared.tasks.close_term(&shared, &term) || shared.terms.close(&term);
                    if let Some(session) = session {
                        session.end_left();
                    }
                    shared.archive.forget_live(&term);
                    conn.reply(id, Ok(json!({ "closed": closed })));
                    worktree_after(&shared, made);
                });
            }
        },
        // 要运行几家的程序、上 npm 查：放到自己的线程里
        m::PROGRAMS_STATUS => {
            let ask = serde_json::from_value::<fr_core::programs::ProgramsAsk>(request.params)
                .unwrap_or_default();
            let (conn, shared) = (conn.clone(), shared.clone());
            spawn(move || {
                let presets = fr_core::preset::resolved("", &shared.workspaces.get());
                let status = crate::programs::status(ask.refresh, &presets);
                // 多半是刚装好、刚登录
                if ask.refresh {
                    shared.replica.changed();
                }
                conn.reply(id, Ok(serde_json::to_value(status).unwrap_or_default()));
            });
        }
        // 要运行程序问登录、读脚本：也放到自己的线程里
        m::PRESET_HOMES => {
            let ask = serde_json::from_value::<fr_core::programs::HomesAsk>(request.params);
            let conn = conn.clone();
            spawn(move || {
                let homes = ask.map(|ask| crate::homes::homes(&ask)).map_err(bad);
                conn.reply(
                    id,
                    homes.map(|homes| serde_json::to_value(homes).unwrap_or_default()),
                );
            });
        }
        m::PRESET_INSPECT => {
            let ask = serde_json::from_value::<fr_core::programs::InspectAsk>(request.params)
                .unwrap_or_default();
            let conn = conn.clone();
            spawn(move || {
                let found = crate::homes::inspect(&ask.command);
                conn.reply(id, Ok(serde_json::to_value(found).unwrap_or_default()));
            });
        }
        m::WORKTREE_STATUS | m::WORKTREE_REMOVE | m::WORKTREE_LIST => {
            let (conn, shared) = (conn.clone(), shared.clone());
            let (method, params) = (request.method.clone(), request.params);
            spawn(move || conn.reply(id, worktree_request(&shared, &method, params)));
        }
        // 不再等代理：终端里的命令不输入
        m::SESSION_CANCEL_LAUNCH => {
            let cancelled = required(&request.params, "id").and_then(|session| {
                let term = shared
                    .terms
                    .get(&session)
                    .ok_or_else(|| gone(tr("终端已结束")))?;
                if !term.cancel_launch() {
                    bail!(ApiError::new(ErrorCode::Conflict, tr("未在等待代理")));
                }
                // 命令不输入了：不再算从预设开的（列表里不叫预设的名字，重启也不再输入）。从「新建对话」开的
                // 照没起来算，能重新启动
                if shared.native.expected(&session).is_none() {
                    shared.terms.set(&session, None, Some(None), None)?;
                }
                Ok(json!({}))
            });
            conn.reply(id, cancelled);
        }
        m::TASK_CANCEL => {
            let cancelled = required(&request.params, "run")
                .and_then(|run| match shared.tasks.stop(shared, &run) {
                    true => Ok(()),
                    false => shared.tasks.cancel(&run),
                })
                .map(|()| json!({}));
            conn.reply(id, cancelled);
        }
        m::TASK_REDO => {
            let redone = required(&request.params, "run")
                .and_then(|run| shared.tasks.redo(shared, &run))
                .map(|()| json!({}));
            conn.reply(id, redone);
        }
        "task.screen" => {
            match required(&request.params, "run").and_then(|run| shared.tasks.screen(&run)) {
                Ok(bytes) => {
                    let response = Response {
                        id,
                        result: Some(json!({})),
                        bytes: bytes.len() as u64,
                        ..Default::default()
                    };
                    conn.send(&response, &bytes);
                }
                Err(err) => conn.reply(id, Err(err)),
            }
        }
        m::SESSION_LIST => {
            let items = shared.terms.sessions();
            conn.reply(id, Ok(json!({ "items": items })));
        }
        m::ARCHIVE_LIST => {
            let items = shared.archive.list();
            conn.reply(id, Ok(json!({ "items": items })));
        }
        m::SESSION_SET => {
            let set = (|| {
                let wanted = required(&request.params, "id")?;
                let name = match param("name") {
                    None => None,
                    Some(value) => Some(value.as_str().ok_or_else(|| bad_param("name"))?),
                };
                // null 是去掉
                let start = match param("start") {
                    None => None,
                    Some(Value::Null) => Some(None),
                    Some(value) => Some(Some(serde_json::from_value(value.clone()).map_err(bad)?)),
                };
                let no_sleep = match param("no_sleep") {
                    None => None,
                    Some(value) => Some(value.as_bool().ok_or_else(|| bad_param("no_sleep"))?),
                };
                shared.terms.set(&wanted, name, start, no_sleep)
            })();
            conn.reply(id, set.map(|()| json!({})));
        }
        m::SESSION_SEEN => {
            let ids = (request.params.get("ids"))
                .cloned()
                .and_then(|ids| serde_json::from_value::<Vec<String>>(ids).ok())
                .ok_or_else(|| bad_param("ids"));
            let saw = ids.map(|ids| {
                shared.terms.saw(&ids);
                json!({})
            });
            conn.reply(id, saw);
        }
        // 马上休眠：要量内存、看进程，放到自己的线程里
        m::SESSION_SLEEP => match required(&request.params, "id") {
            Err(err) => conn.reply(id, Err(err)),
            Ok(session) => {
                let (conn, shared) = (conn.clone(), shared.clone());
                spawn(move || conn.reply(id, sleep_session(&shared, &session)));
            }
        },
        m::SESSION_GET => {
            let found = required(&request.params, "id")
                .and_then(|wanted| {
                    shared
                        .terms
                        .sessions()
                        .into_iter()
                        .find(|info| info.term == wanted)
                        .ok_or_else(|| gone(tr("会话已结束")))
                })
                .and_then(|info| Ok(serde_json::to_value(info)?));
            conn.reply(id, found);
        }
        "ssh.open" => {
            let called = Called::new(conn, id, &request.params);
            let params = serde_json::from_value::<SshOpen>(request.params).map_err(bad);
            let plugged = (params.as_ref()).is_ok_and(|params| {
                let store = shared.workspaces.get();
                (store.host(&params.host)).is_some_and(|host| host.connect.is_some())
            });
            let (conn, shared) = (conn.clone(), shared.clone());
            let job = called.wrap(move || {
                let opened = params.and_then(|params| open_ssh(&shared, &conn, id, &params));
                if let Err(err) = opened {
                    conn.reply(id, Err(err));
                }
            });
            // 插件连的要问插件，可能还要问人
            match plugged {
                true => spawn(job),
                false => job(),
            }
        }
        method if method.starts_with("chat.") || method.starts_with("quota.") => {
            let method = method.to_string();
            agent_request(shared, conn, request, &method);
        }
        // 可能要等登录、等网络：各在各的线程里做，这边接着读下一个请求（其中可能就有密码的回答）
        method if method.starts_with("sftp.") => {
            let called = Called::new(conn, id, &request.params);
            let (shared, conn) = (shared.clone(), conn.clone());
            called.spawn(move || {
                let result = sftp_request(&shared, &conn, request, &payload);
                conn.sftp.end(id);
                match result {
                    Ok((result, bytes)) => {
                        let response = Response {
                            id,
                            result: Some(result),
                            bytes: bytes.len() as u64,
                            ..Default::default()
                        };
                        conn.send(&response, &bytes);
                    }
                    Err(err) => conn.reply(id, Err(err)),
                }
            });
        }
        // 远程页的主机当手机的跳板机：要等登录，同上
        m::SSH_PAIR_CHECK
        | m::SSH_PAIR_START
        | m::SSH_PAIR_ALLOW
        | m::SSH_PAIR_CANCEL
        | m::SSH_PAIR_PROBE
        | m::SSH_PHONE_LIST
        | m::SSH_PHONE_REMOVE => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, ssh_pair_request(&shared, &conn, request)));
        }
        // 要起 ssh-keygen、可能要等登录：同上
        method if method.starts_with("ssh.key.") => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                conn.reply(id, ssh_key_request(&shared, &conn, request, &payload));
            });
        }
        // 读别的程序存的会话、起 ssh-keygen、派生口令：同上
        m::SSH_IMPORT_SCAN | m::SSH_IMPORT_READ | m::SSH_IMPORT_APPLY | m::SSH_EXPORT => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, ssh_import_request(&shared, request)));
        }
        // 一直开着，隔几秒回一份：同上
        m::SYSTEM_WATCH => system_watch(shared, conn, request),
        m::SYSTEM_USES => system_uses(shared, conn, request),
        m::SYSTEM_TREND => {
            let trend = serde_json::from_value::<fr_core::system::TrendAsk>(request.params)
                .map(|ask| json!(crate::system::past::trend(ask.span)));
            conn.reply(id, trend.map_err(bad));
        }
        // 等它退出
        m::SYSTEM_END => match serde_json::from_value(request.params) {
            Ok(ask) => {
                let conn = conn.clone();
                spawn(move || {
                    conn.reply(id, crate::system::uses::end(ask).map(|()| json!({})));
                });
            }
            Err(err) => conn.reply(id, Err(bad(err))),
        },
        // 要连自己的远程桌面端口看一眼：同上
        m::DESKTOP_INFO => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                let info = crate::desktop::info(&shared.facts.get());
                conn.reply(id, serde_json::to_value(info).map_err(Into::into));
            });
        }
        m::SSH_LOAD => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                conn.reply(id, ssh_load_request(&shared, &conn, request));
            });
        }
        // 要等登录：同上
        m::SSH_FORWARD_START | m::SSH_FORWARD_STOP | m::SSH_FORWARD_OPEN => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                conn.reply(id, ssh_forward_request(&shared, &conn, request));
            });
        }
        "state.apply" => {
            let applied = serde_json::from_value::<StateApply>(request.params)
                .map_err(bad)
                .and_then(|mut params| {
                    use fr_core::store::Op;
                    // 插件连的主机：地址代好，密码另存
                    let filed = crate::sshx::plugged::settle(shared, &mut params.ops)?;
                    // 删知道是哪台机器的主机，等于移除它
                    let leaving = crate::let_in::leaving(shared, &params.ops)?;
                    let (before, store) = shared.workspaces.apply_seen(&params.ops, params.rev)?;
                    crate::let_in::expel(shared, &leaving)?;
                    crate::sshx::plugged::file(shared, &store, filed)?;
                    shared.follow_servers(&before, &store);
                    crate::let_in::farewell(shared, before.clone(), leaving);
                    shared.follow_presets(&before, &store, None);
                    // 远程页的主机删了、登录变了（含分组带来的用户名、私钥）：密码、口令不再交给它
                    shared.ssh_logins_changed(&crate::sshx::changed_logins(&before, &store));
                    // 删了的主机：开着的 SSH 会话一起结束（桌面端、命令行删的都一样）
                    let removed: Vec<String> = (before.hosts.iter())
                        .filter(|host| store.host(&host.id).is_none())
                        .map(|host| host.id.clone())
                        .collect();
                    if !removed.is_empty() {
                        shared.terms.close_ssh_hosts(&removed);
                    }
                    // 转发、它经过的主机改了：开着的照新的重起，删了的停
                    let rerouted = |op: &Op| {
                        matches!(
                            op,
                            Op::PutForward { .. }
                                | Op::RemoveForward { .. }
                                | Op::PutHost { .. }
                                | Op::RemoveHost { .. }
                                | Op::PutGroup { .. }
                                | Op::RemoveGroup { .. }
                                | Op::SetServers { .. }
                        )
                    };
                    if params.ops.iter().any(rerouted) {
                        shared.sync_forwards(None);
                    }
                    // 代理改了：git、自己发的请求马上换，插件用到时换，新开的会话用新的
                    if (params.ops.iter()).any(|op| matches!(op, Op::SetProxy { .. })) {
                        crate::proxy::refresh();
                    }
                    // 不睡眠的开关改了：马上照新的挡或放开
                    if params
                        .ops
                        .iter()
                        .any(|op| matches!(op, Op::SetAwake { .. }))
                    {
                        crate::awake::Awake::nudge(shared);
                    }
                    Ok(serde_json::to_value(store)?)
                });
            conn.reply(id, applied);
        }
        m::REPO_WATCH => {
            // 自己结束了的（仓库目录没了、换了）不再留着
            watchers.retain(|_, watcher| watcher.is_running());
            let repo = param("repo").and_then(Value::as_str).unwrap_or_default();
            let (out, end) = (conn.out.clone(), conn.out.clone());
            let started = fr_core::watch::watch(
                Path::new(repo),
                move || {
                    let changed = Response {
                        id,
                        chunk: true,
                        ..Default::default()
                    };
                    // 「有变化」都一样：还没发出去的有一条就够了
                    out.push_latest(id, &changed, &[]);
                },
                // 告诉客户端监听结束了：它过一会儿重新装，装在原处新建的那个目录上
                move |reason| {
                    let ended = Response {
                        id,
                        error: Some(ApiError::new(ErrorCode::Failed, reason)),
                        ..Default::default()
                    };
                    end.push(&ended, &[]);
                },
            );
            match started {
                Ok(watcher) => {
                    watchers.insert(id, watcher);
                }
                Err(err) => conn.reply(id, Err(err)),
            }
        }
        "answer" => {
            let waiter = param("id")
                .and_then(Value::as_u64)
                .and_then(|ask| conn.asks.locked().remove(&ask));
            if let Some((_, waiter)) = waiter {
                let answer = param("answer").and_then(Value::as_str).map(str::to_string);
                let _ = waiter.send(answer);
            }
        }
        m::BRIDGE_AGENT | legacy::BRIDGE => {
            conn.bridged.store(true, Ordering::Relaxed);
            let reported = param("auth_sock")
                .and_then(Value::as_str)
                .map(str::to_string);
            // 固定地址马上改指到这条连接转发来的：按编号接回的旧终端（term_attach 不经 term_env）
            // 里的 shell 用的也是固定地址，原来要等下次新开终端才改指，期间指着断掉的连接
            if let (Some(control), Some(sock)) = (&shared.control, &reported) {
                control.auth_sock(sock);
            }
            *conn.auth_sock.locked() = reported;
        }
        "term.open" => {
            let params = serde_json::from_value::<TermOpen>(request.params)
                .map_err(bad)
                .and_then(|params| argv_launch(params, || shared.presets()));
            let params = match params {
                Ok(params) => params,
                Err(err) => return conn.reply(id, Err(err)),
            };
            // 起伪终端、建工作树、请插件包命令都要一会儿，目录在断开的网络盘上的更久：放到自己的线程里
            conn.opening.locked().insert(id);
            let (conn, shared) = (conn.clone(), shared.clone());
            spawn(move || {
                let opened = term_open(&shared, &conn, id, params);
                if !conn.opening.locked().remove(&id) {
                    shared.terms.detach(conn.id, Some(id));
                }
                if let Err(err) = opened {
                    conn.reply(id, Err(err));
                }
            });
        }
        "term.attach" => {
            let attached = term_params(&request).and_then(|params| {
                let size = Size::new(params.cols, params.rows);
                shared
                    .terms
                    .attach(&params.term, size, params.watch, conn.caller(id), &conn.out)
            });
            if let Err(err) = attached {
                conn.reply(id, Err(err));
            }
        }
        "term.input" => {
            let term = param("term").and_then(Value::as_str).unwrap_or_default();
            if let Some(session) = shared.terms.find(term) {
                session.placed(conn.id, &payload);
                session.fingers(&payload);
                session.typed(payload);
            }
        }
        m::TERM_WAKE => {
            let woke = required(&request.params, "id").and_then(|term| {
                let session = shared
                    .terms
                    .get(&term)
                    .ok_or_else(|| gone(tr("会话已结束")))?;
                session.wake_up();
                Ok(json!({}))
            });
            conn.reply(id, woke);
        }
        // 读对话（Codex 要先起它的服务）要等一会儿：放到自己的线程里
        m::TERM_TRANSCRIPT => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                let page = serde_json::from_value::<fr_core::agent::HistoryAsk>(request.params)
                    .map_err(bad)
                    .and_then(|ask| term_transcript(&shared, &ask))
                    .and_then(|page| Ok(serde_json::to_value(page)?));
                conn.reply(id, page);
            });
        }
        // 读程序的对话（Codex 要先起它的服务）、核对路径要等一会儿：放到自己的线程里
        m::SESSION_MENTIONS => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || {
                let found =
                    serde_json::from_value::<fr_core::mentions::MentionsAsk>(request.params)
                        .map_err(bad)
                        .and_then(|ask| crate::mentions::session_mentions(&shared, &ask.id))
                        .and_then(|found| Ok(serde_json::to_value(found)?));
                conn.reply(id, found);
            });
        }
        m::TERM_CAPTURE | m::TERM_SEND | m::TERM_KEYS => {
            // `term.send` 回车前要等一会儿：放到自己的线程里，等完再回
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, term_request(&shared, request)));
        }
        m::DAEMON_LOG => daemon_log(conn, id, request.params),
        "term.resize" => {
            if let Ok(params) = term_params(&request)
                && let Some(session) = shared.terms.find(&params.term)
            {
                session.resize(
                    Size::new(params.cols, params.rows),
                    params.hold.then_some(conn.id),
                );
            }
        }
        "fs.upload" => {
            // 压缩包里不能写
            let reply = (shared.native)
                .archive_request("fs.upload", &request.params)
                .and_then(|_| serde_json::from_value::<FilePut>(request.params).map_err(bad))
                .and_then(|params| conn.uploads.locked().put(params, &payload))
                .and_then(|mut reply| {
                    reply.path = reply.path.map(|path| crate::dirs::shown(&path));
                    Ok(serde_json::to_value(reply)?)
                });
            conn.reply(id, reply);
        }
        method if method.starts_with("fs.") || method == m::REPO_SUBREPOS => {
            // 读写文件可能慢（大文件、网络盘）：放到自己的线程里，这边接着读下一个请求。同一个文件的
            // 写入排着队做（见 `Writes`）
            let queue = (method == "fs.pwrite").then(|| {
                let text = |name: &str| param(name).and_then(Value::as_str).unwrap_or_default();
                format!("{}\n{}", text("repo"), text("path"))
            });
            let writes = conn.writes.clone();
            let called = Called::new(conn, id, &request.params);
            let (conn, shared) = (conn.clone(), shared.clone());
            let lang = fr_core::i18n::lang();
            let job = called.wrap(move || {
                let done = {
                    let _lang = fr_core::i18n::scoped(Some(lang));
                    let inside = (shared.native).archive_request(&request.method, &request.params);
                    inside.and_then(|done| match done {
                        Some(done) => Ok(done),
                        None => fs_request(request, &payload),
                    })
                };
                match done {
                    Ok((result, bytes)) => {
                        let response = Response {
                            id,
                            result: Some(result),
                            bytes: bytes.len() as u64,
                            ..Default::default()
                        };
                        conn.send(&response, &bytes);
                    }
                    Err(err) => conn.reply(id, Err(err)),
                }
            });
            match queue {
                Some(key) => writes.push(key, Box::new(job)),
                None => spawn(job),
            }
        }
        m::DAEMON_UPGRADE => {
            let failed = match (&shared.control, required(&request.params, "exe")) {
                (Some(control), Ok(exe)) => control.upgrade(shared, &exe),
                (Some(_), Err(err)) => err,
                (None, _) => not_resident(),
            };
            conn.reply(id, Err(failed));
        }
        // 用自己这一版重新起一遍（Windows 上从会话 0 搬到桌面上用）。办成了不回答，连接直接断
        m::DAEMON_MOVE => {
            let failed = match (&shared.control, own_exe()) {
                (Some(control), Ok(exe)) => control.upgrade(shared, &exe.to_string_lossy()),
                (Some(_), Err(err)) => err,
                (None, _) => not_resident(),
            };
            conn.reply(id, Err(failed));
        }
        m::DAEMON_SHUTDOWN => match &shared.control {
            Some(control) => {
                // 先记下再回话：对方收到时已经作数
                if request.params["stay"] == true {
                    crate::closed::set();
                }
                conn.reply(id, Ok(json!({})));
                conn.out.drain(Duration::from_secs(2));
                control.shutdown(shared);
            }
            None => conn.reply(id, Err(not_resident())),
        },
        m::LANG_SET => {
            let lang = (request.params.get("lang").and_then(Value::as_str)).and_then(Lang::parse);
            *conn.lang.locked() = lang;
            conn.reply(id, Ok(json!({})));
        }
        m::HELLO => {
            let ask: HelloAsk = serde_json::from_value(request.params).unwrap_or_default();
            if ask.protocol.is_some() {
                legacy::hello(conn, id);
                return;
            }
            let lang = Lang::parse(&ask.lang);
            *conn.lang.locked() = lang;
            *conn.client.locked() = ask.client.clone();
            // 握手时说的语言马上就用：版本对不上的错误也照它的语言写
            let _lang = fr_core::i18n::scoped(lang);
            if ask.host.is_empty() {
                // 别的主机连过来的：没有登录权的不接
                let refused = match ask.from.is_empty() {
                    true => None,
                    false => crate::let_in::refusal(shared, &ask.from),
                };
                *conn.from.locked() = ask.from.clone();
                conn.reply(
                    id,
                    refused.map_or_else(|| hello(shared, &ask), |no| Err(no.into())),
                );
            } else if conn.scoped {
                // 别的电脑的 kuaid 经这台去连再往后一台，走的是转接（`relay.open`），不在虚拟连接里套
                let nested =
                    ApiError::new(ErrorCode::Unsupported, tr("无法经此连接再连接其他主机"));
                conn.reply(id, Err(nested.into()));
            } else {
                let (shared, conn) = (shared.clone(), conn.clone());
                spawn(move || connect_host(&shared, &conn, id, &ask));
            }
        }
        m::HOST_TEST => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || test_host(&shared, &conn, id, request.params));
        }
        m::HOST_FORWARD => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || forward_host(&shared, &conn, id, request.params));
        }
        // 找路（见 `sshx::route`）：`kuaid --ssh-via` 问、报；开 TCP 连接要拨号、要等，另起线程
        m::SSH_ROUTE => {
            let planned = serde_json::from_value(request.params)
                .map_err(bad)
                .and_then(|ask| crate::sshx::route::begin(shared, &ask))
                .and_then(|plan| Ok(serde_json::to_value(plan)?));
            conn.reply(id, planned);
        }
        m::SSH_ROUTE_REPORT => {
            if let Ok(report) = serde_json::from_value(request.params) {
                crate::sshx::route::report(shared, &report);
            }
        }
        m::HOST_REACH => {
            let (shared, conn, params) = (shared.clone(), conn.clone(), request.params);
            spawn(move || reach_host(&shared, &conn, id, &params));
        }
        m::NET_OPEN => {
            conn.relays.reserve(id);
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || net_open(&shared, &conn, id, request.params));
        }
        legacy::INFO => legacy::info(shared, conn, id),
        // 目录可能在断开的网络盘上
        m::DIR_LIST => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, simple(&shared, &request)));
        }
        // 带着代理的状态：要连一下代理（连不上的等到超时），不卡住这条连接
        m::DAEMON_STATUS | m::AUTOSTART_SET => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, simple(&shared, &request)));
        }
        // 网页访问：开、关要起停监听，核对开机时启动要跑系统命令
        m::WEB_GET | m::WEB_SET | m::WEB_CODE | m::WEB_REVOKE => {
            let (shared, conn) = (shared.clone(), conn.clone());
            spawn(move || conn.reply(id, crate::web::request(&shared, &request)));
        }
        #[cfg(windows)]
        m::DAEMON_LOGON
        | m::DAEMON_LOGON_TAKE
        | m::DAEMON_LOGON_DONE
        | m::DAEMON_LOGON_WAIT
        | m::DAEMON_KEYS_TAKE
        | m::DAEMON_KEYS_DONE => logon_request(shared, conn, request),
        _ => conn.reply(id, simple(shared, &request)),
    }
}

/// 会话 `session` 在的话，`cwd` 换成它现在的目录。
fn place(shared: &Shared, session: &str, cwd: &mut String) {
    let info = (shared.terms.sessions().into_iter())
        .find(|info| !session.is_empty() && info.term == session);
    if let Some(info) = info {
        *cwd = info.cwd;
    }
}

/// `plugin.connect.open`：打开着、每次变了回一块，直到不要了。
fn connect_web(
    shared: &Shared,
    conn: &Conn,
    id: u64,
    ask: fr_core::plugins::ViewOpen,
) -> Result<()> {
    let dial = shared.ssh_dial(Some(conn), ask.secrets)?;
    let host = (dial.store.host(&ask.host))
        .ok_or_else(|| ApiError::not_found(tf!("未找到主机 {id}", id = ask.host.as_str())))?;
    if host.connect.is_none() {
        let no = tf!(
            "主机 {name} 使用 SSH 连接，没有网页",
            name = host.name.as_str()
        );
        return Err(ApiError::new(ErrorCode::Unsupported, no).into());
    }
    let ready = crate::sshx::plugged::ready(&dial, host)?;
    let (_open, changes) = shared.native.open_web(&ready)?;
    super::hosts::touch(shared, &ask.host);
    let stopped = || caller::current().is_some_and(|caller| caller.stopped());
    while !stopped() {
        match changes.recv_timeout(Duration::from_millis(200)) {
            Ok(now) => {
                let chunk = Response {
                    id,
                    chunk: true,
                    result: serde_json::to_value(now).ok(),
                    ..Default::default()
                };
                conn.out.push(&chunk, &[]);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

/// 名单里的主机互相登录、加入（`host.enter`、`host.pass`、`host.join.*` 这些，见 `let_in`、`join`）。
fn listed_request(
    shared: &Arc<Shared>,
    request: Request,
    origin: crate::pair::Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Value> {
    use crate::{join, let_in};
    fn of<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
        serde_json::from_value(params).map_err(bad)
    }
    let params = request.params;
    let done = || Ok(json!({}));
    match request.method.as_str() {
        m::HOST_ENTER => {
            let entered = let_in::enter(shared, &of(params)?, origin, stopped)?;
            Ok(serde_json::to_value(entered)?)
        }
        m::HOST_PASS => {
            let elevate = let_in::pass(shared, &of(params)?, origin, stopped)?;
            Ok(json!({ "elevate": elevate }))
        }
        m::HOST_ASK => {
            let cancel = params["cancel"].as_bool().unwrap_or(false);
            let_in::ask(shared, cancel).and_then(|()| done())
        }
        m::HOST_LEAVE => let_in::leave(shared).and_then(|()| done()),
        m::HOST_SUCCEED => {
            let_in::succeed(
                shared,
                &required(&params, "old")?,
                &required(&params, "id")?,
            )?;
            done()
        }
        m::HOST_RENEW => {
            crate::twin::renew(shared, &required(&params, "run")?)?;
            done()
        }
        m::HOST_KEYS => {
            let elevate = let_in::write_waiting(shared, origin, stopped)?;
            Ok(json!({ "elevate": elevate }))
        }
        m::HOST_JOIN_START => {
            let started = join::start(shared, &of(params)?, origin, stopped)?;
            Ok(serde_json::to_value(started)?)
        }
        m::HOST_JOIN_STATE => Ok(serde_json::to_value(join::state(&required(
            &params, "id",
        )?))?),
        m::HOST_JOIN_CANCEL => {
            crate::pair::cancel(&required(&params, "id")?, origin, stopped)?;
            done()
        }
        m::HOST_JOIN => {
            let joined = join::join(shared, &of(params)?, origin, stopped)?;
            Ok(serde_json::to_value(joined)?)
        }
        m::HOST_JOIN_TAKE => Ok(serde_json::to_value(join::take(shared, &of(params)?)?)?),
        _ => Ok(serde_json::to_value(join::finish(shared, &of(params)?)?)?),
    }
}

/// `sync.*`。
fn sync_request(shared: &Shared, method: &str, params: Value) -> Result<Value> {
    use crate::replica;
    fn of<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
        serde_json::from_value(params).map_err(bad)
    }
    match method {
        m::SYNC_EXCHANGE => {
            let reply = replica::answer(shared, of(params)?)?;
            return Ok(serde_json::to_value(reply)?);
        }
        m::SYNC_STATUS => {
            if params["now"] == true {
                shared.replica.poke();
            }
            return Ok(serde_json::to_value(shared.replica.status(shared))?);
        }
        m::SYNC_RETRY => replica::retry(shared, &of(params)?),
        _ => return Err(unknown(method)),
    }
    Ok(json!({}))
}

/// `plugin.log`：不跟着时回一次；跟着时先回已有的，之后新的一块块回，直到取消、断开。
fn plugin_log(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    use fr_core::plugins::LogAsk;
    /// 隔这么久看一眼还要不要
    const LOOK: Duration = Duration::from_millis(500);
    /// 一条接一条来的攒一下再给
    const GATHER: Duration = Duration::from_millis(100);
    let id = request.id;
    let found = serde_json::from_value::<LogAsk>(request.params.clone())
        .map_err(bad)
        .and_then(|ask| {
            let journal = shared.native.plugins().journal_of(&ask.name);
            let none = || tf!("插件「{name}」未安装", name = ask.name.as_str());
            Ok((journal.ok_or_else(|| ApiError::not_found(none()))?, ask))
        });
    let (journal, ask) = match found {
        Err(err) => return conn.reply(id, Err(err)),
        Ok((journal, ask)) if !ask.follow => {
            return conn.reply(id, Ok(json!(journal.read(&ask, 0))));
        }
        Ok(found) => found,
    };
    let called = Called::new(conn, id, &request.params);
    let stop = called.caller.stopped.clone();
    let conn = conn.clone();
    called.spawn(move || {
        let mut last = None;
        while !stop.load(Ordering::Relaxed) {
            let log = journal.read(&ask, last.unwrap_or(0));
            if last.is_none() || !log.lines.is_empty() {
                last = Some(log.lines.last().map_or(last.unwrap_or(0), |line| line.seq));
                let chunk = Response {
                    id,
                    chunk: true,
                    result: serde_json::to_value(log).ok(),
                    ..Default::default()
                };
                conn.out.push(&chunk, &[]);
            }
            journal.wait(last.unwrap_or(0), LOOK);
            std::thread::sleep(GATHER);
        }
        conn.reply(id, Ok(json!({})));
    });
}

/// `plugin.view.open`：先回内容，之后每次变化一块，取消、断开就是关。
fn open_view(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    let id = request.id;
    let called = Called::new(conn, id, &request.params);
    let stop = called.caller.stopped.clone();
    let (conn, shared, params) = (conn.clone(), shared.clone(), request.params);
    called.spawn(move || {
        let done = serde_json::from_value(params).map_err(bad).and_then(|ask| {
            let block = |chunk: fr_core::view::Chunk| Response {
                id,
                chunk: true,
                result: serde_json::to_value(chunk).ok(),
                ..Default::default()
            };
            shared.native.open_view(
                ask,
                &|| stop.load(Ordering::Relaxed),
                &mut |chunk, whole| {
                    // 收得慢的不越积越多：前面的还没发出去就换成现在的整份。第 0 路是插件报的进度
                    conn.out
                        .push_change((id, 1), &block(chunk), || block(whole()));
                },
            )
        });
        conn.reply(id, done.map(|()| json!({})));
    });
}

/// `plugin.view.web`：每次换地方回一块，关了才结束。
fn view_web(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    let id = request.id;
    let opens = &shared.native.plugins().opens;
    let found = required(&request.params, "view").and_then(|view| {
        (opens.follow(&view)).ok_or_else(|| ApiError::not_found(tr("页面已关闭")).into())
    });
    let pages = match found {
        Ok(pages) => pages,
        Err(err) => return conn.reply(id, Err(err)),
    };
    let flag = Arc::new(AtomicBool::new(false));
    (conn.running.locked()).insert(id, Stop::Flag(flag.clone()));
    let conn = conn.clone();
    spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            match pages.recv_timeout(Duration::from_millis(500)) {
                Ok(page) => {
                    let chunk = Response {
                        id,
                        chunk: true,
                        result: serde_json::to_value(page).ok(),
                        ..Default::default()
                    };
                    conn.out.push(&chunk, &[]);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        conn.running.locked().remove(&id);
        conn.reply(id, Ok(json!({})));
    });
}

/// `daemon.logon*`：保存 Windows 密码；`daemon.keys.*`：代写公钥（见 `logon`）。要等的（注册、交给提权的进程办、等活）都在
/// 自己的线程里，客户端断开、取消时不等了。
#[cfg(windows)]
pub(super) fn logon_request(shared: &Arc<Shared>, conn: &Arc<Conn>, request: Request) {
    use fr_core::protocol::{LogonAsk, LogonDone, LogonReply, LogonTake, LogonWait};
    let id = request.id;
    let stop = Arc::new(AtomicBool::new(false));
    (conn.running.locked()).insert(id, Stop::Flag(stop.clone()));
    let (shared, conn) = (shared.clone(), conn.clone());
    spawn(move || {
        let stopped = || stop.load(Ordering::Relaxed);
        let from = conn.requester();
        let params = request.params;
        let result: Result<Value> = (|| match request.method.as_str() {
            m::DAEMON_LOGON => {
                let ask: LogonAsk = serde_json::from_value(params).map_err(bad)?;
                let reply = match crate::logon::set(&ask, &from, &stopped)? {
                    crate::logon::Outcome::Done => LogonReply {
                        status: Some(shared.status()),
                        elevate: None,
                    },
                    crate::logon::Outcome::Elevate(elevate) => LogonReply {
                        status: None,
                        elevate: Some(elevate),
                    },
                };
                Ok(serde_json::to_value(reply)?)
            }
            m::DAEMON_LOGON_TAKE => {
                let ask: LogonTake = serde_json::from_value(params).map_err(bad)?;
                // 等活的转接程序不算客户端
                if ask.token.is_none() {
                    conn.carrier.store(true, Ordering::Relaxed);
                }
                crate::logon::take(&ask, &from, &stopped)
            }
            m::DAEMON_LOGON_DONE => {
                let ask: LogonDone = serde_json::from_value(params).map_err(bad)?;
                crate::logon::done(&ask, &from)?;
                Ok(json!({}))
            }
            // 代写 administrators_authorized_keys（添加手机，见 `pair`）
            m::DAEMON_KEYS_TAKE => {
                let ask: LogonTake = serde_json::from_value(params).map_err(bad)?;
                // 头一次来等活：还有没删掉的，交给它
                if ask.token.is_none() && !conn.carrier.swap(true, Ordering::Relaxed) {
                    crate::let_in::drop_waiting(&shared);
                }
                crate::logon::keys_take(&ask, &from, &stopped)
            }
            m::DAEMON_KEYS_DONE => {
                let report = serde_json::from_value(params).map_err(bad)?;
                crate::logon::keys_done(report, &from)?;
                Ok(json!({}))
            }
            _ => {
                let ask: LogonWait = serde_json::from_value(params).map_err(bad)?;
                crate::logon::wait(&ask, &stopped)?;
                Ok(serde_json::to_value(shared.status())?)
            }
        })();
        conn.running.locked().remove(&id);
        // 客户端取消、断开了：不回
        if !stopped() {
            conn.reply(id, result);
        }
    });
}

/// 过渡（只留 2.0 一版）：1.x 的 Kuai 连上已经换成 2.0 的常驻进程（另一台电脑上的 Kuai 先更新了）。
/// 它的转接程序先问 `info`、再报 `bridge`，Kuai 握手带 `protocol`；`error` 当一句话读，读不了 v1 的
/// 对象，原来转接程序一直重问 `info` 到超时。回它读得懂的，Kuai 上显示「请更新 Kuai」。Windows 上
/// 1.x 连的是回环端口，到不了这里。
pub(super) mod legacy {
    use super::*;

    pub const INFO: &str = "info";
    pub const BRIDGE: &str = "bridge";

    /// `daemon.info` 加上 1.x 必有的 `protocol`。版本比它新，它不会来换。
    pub fn info(shared: &Shared, conn: &Conn, id: u64) {
        let mut info = serde_json::to_value(shared.info()).unwrap_or_default();
        if let Some(info) = info.as_object_mut() {
            info.insert("protocol".into(), json!(0));
        }
        conn.out.push_raw(&json!({ "id": id, "result": info }));
    }

    pub fn hello(conn: &Conn, id: u64) {
        let message = tf!(
            "主机 kuaid {version}。请将 Kuai 更新至 2.0 或更高版本。",
            version = VERSION
        );
        conn.out.push_raw(&json!({ "id": id, "error": message }));
    }
}
