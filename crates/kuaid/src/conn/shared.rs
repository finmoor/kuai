//! [`Shared`]：所有连接共用的状态（终端、仓库、任务、主机……）和它的方法。

use super::*;
use crate::term::Session;

impl Shared {
    pub fn new(terms: Registry, control: Option<Box<dyn Control>>, build: String) -> Arc<Shared> {
        // 单元测试不往用户的目录里归档
        let archive = match cfg!(test) {
            true => Archive::off(),
            false => Archive::new(Archive::default_dir()),
        };
        // 常驻进程启动时：上一个程序没来得及删的 SSH 日志清掉（接过来的会话的留着）
        if control.is_some() && !cfg!(test) {
            crate::sshx::sweep(&crate::sshx::run_dir(), &terms.ssh_logs());
        }
        // 设了代理的，git 从一开始就带上
        if !cfg!(test) {
            crate::twin::finish(Workspaces::default_file().path());
            crate::replica::unify::prepare(
                Workspaces::default_file().path(),
                &crate::dirs::kuai_root(),
            );
            crate::proxy::init(Workspaces::default_file().path().to_path_buf());
        }
        Self::build(
            terms,
            control,
            build,
            files::default_dir(),
            Workspaces::default_file(),
            archive,
            Box::new(crate::dial::Ssh),
        )
    }

    /// 同 [`Self::new`]，传上来的文件放到 `drop_dir`、仓库列表和工作区存在 `workspaces` 指定的地方（测试用）。
    #[cfg(test)]
    pub fn with_dirs(
        terms: Registry,
        control: Option<Box<dyn Control>>,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
    ) -> Arc<Shared> {
        let archive = Archive::new(workspaces.path().with_file_name("archive"));
        let runner = Box::new(crate::dial::Ssh);
        Self::build(terms, control, build, drop_dir, workspaces, archive, runner)
    }

    /// 同 [`Self::with_dirs`]，连主机时不经 ssh：起 ssh 的事交给 `runner`（测试用）。
    #[cfg(test)]
    pub fn with_runner(
        terms: Registry,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
        runner: Box<dyn crate::dial::Runner>,
    ) -> Arc<Shared> {
        let archive = Archive::new(workspaces.path().with_file_name("archive"));
        Self::build(terms, None, build, drop_dir, workspaces, archive, runner)
    }

    pub(super) fn build(
        terms: Registry,
        control: Option<Box<dyn Control>>,
        build: String,
        drop_dir: PathBuf,
        workspaces: Workspaces,
        archive: Archive,
        runner: Box<dyn crate::dial::Runner>,
    ) -> Arc<Shared> {
        let secrets = Arc::new(Secrets::new(workspaces.path()));
        let hosts = Hosts::with_runner(runner, secrets.clone());
        let tasks = Tasks::new(workspaces.path().with_file_name("tasks.json"));
        let events = Arc::new(Events::default());
        if !cfg!(test) {
            crate::sshx::vault::init(workspaces.path());
            crate::let_in::init(workspaces.path());
            crate::dial::pick::init(workspaces.path());
        }
        workspaces.attach(events.clone());
        tasks.attach(events.clone());
        archive.attach(events.clone());
        let web = crate::web::Web::new(
            workspaces.path().with_file_name("web.json"),
            workspaces.path().to_path_buf(),
        );
        let shared = Arc::new(Shared {
            terms,
            web: Arc::new(web),
            conns: Mutex::default(),
            next_conn: AtomicU64::new(1),
            control,
            build,
            drop_dir,
            workspaces,
            tasks,
            archive,
            native: Default::default(),
            forwards: Default::default(),
            hosts,
            secrets,
            repos: Arc::new(crate::repo::Repos::new(events.clone())),
            operations: Default::default(),
            go_on: Default::default(),
            mail: Default::default(),
            awake: Default::default(),
            replica: Default::default(),
            facts: Default::default(),
            let_in: Default::default(),
            sources: Default::default(),
            ssh_asked: Default::default(),
            events,
            last_busy: Mutex::new(Instant::now()),
            started: Instant::now(),
        });
        // 会话的名字、包它的运行环境记在哪（单元测试不往用户的目录里存）
        if !cfg!(test) {
            let file = shared.workspaces.path().with_file_name("names.json");
            shared.terms.names().load(file);
        }
        // 盯着终端里的 AI 程序（单元测试里要用的自己开）
        if !cfg!(test) {
            crate::native::set_machine(shared.workspaces.machine());
            // 还没有主机编号的挑一个
            shared.workspaces.codes();
            let machine = shared.workspaces.machine();
            let weak = Arc::downgrade(&shared);
            (shared.native.plugins().places).set_roster(Box::new(move || {
                let Some(shared) = weak.upgrade() else {
                    return Vec::new();
                };
                let (store, me) = (shared.workspaces.get(), shared.workspaces.machine());
                let tags = fr_core::sync_view::tags(&store, me, "", &fr_core::span::Span::every());
                tags.into_iter()
                    .map(|tag| (tag.machine, tag.name))
                    .collect()
            }));
            (shared.native).load_plugins(crate::dirs::kuai_root(), machine);
            let weak = Arc::downgrade(&shared);
            (shared.native.plugins().share).on_change(Box::new(move || {
                if let Some(shared) = weak.upgrade() {
                    shared.replica.changed();
                }
            }));
            // 起程序以前：会话要带的 MCP 服务从这里来
            let projects = Arc::new(shared.projects());
            crate::mcp::install(shared.mcp_hub(projects.clone()));
            crate::skills::start(shared.skill_lib());
            crate::memory::start(Arc::new(shared.memory(projects.clone())));
            crate::projects::start(projects);
            let weak = Arc::downgrade(&shared);
            let store = move || weak.upgrade().map(|shared| shared.workspaces.get());
            let store = Box::new(move || store().unwrap_or_default());
            crate::folders::start(Arc::new(crate::folders::Folders::new(store)));
            start::resume(&shared);
            shared.native.start(&shared.terms);
            let weak = Arc::downgrade(&shared);
            (shared.native.notices()).set_tasks(Box::new(move |term| {
                weak.upgrade().and_then(|shared| shared.tasks.task_of(term))
            }));
            let weak = Arc::downgrade(&shared);
            (shared.native.notices()).set_host(Box::new(move || {
                weak.upgrade()
                    .map(|shared| shared.workspaces.called())
                    .unwrap_or_default()
            }));
            // 定时任务挂着的触发器：要盯哪些、插件说该运行了叫谁
            let weak = Arc::downgrade(&shared);
            (shared.native.triggers()).set_source(Box::new(move || {
                weak.upgrade()
                    .map(|shared| shared.tasks.wanted_triggers())
                    .unwrap_or_default()
            }));
            let weak = Arc::downgrade(&shared);
            (shared.native.triggers()).set_fire(Box::new(move |fired| {
                if let Some(shared) = weak.upgrade() {
                    shared.tasks.fire(&shared, fired);
                }
            }));
        }
        // 不经 ssh 的主机怎么进去问插件（单元测试自己给）
        if !cfg!(test) {
            let weak = Arc::downgrade(&shared);
            shared.hosts.set_reacher(Box::new(move |reach, wake| {
                let shared = weak.upgrade().context(tr("连接失败"))?;
                shared.native.reach(reach, wake)
            }));
        }
        // 程序结束时归档
        let weak = Arc::downgrade(&shared);
        shared.terms.on_end(Box::new(move |session, code| {
            weak.upgrade()
                .is_some_and(|shared| Archive::ended(&shared, session, code))
        }));
        // 起名字用到的会话以外的
        let weak = Arc::downgrade(&shared);
        shared.terms.set_context(Box::new(move || {
            weak.upgrade()
                .map(|shared| shared.name_context())
                .unwrap_or_default()
        }));
        shared
    }

    /// 起名字用到的会话以外的：主机的预设、在跑的定时任务、SSH 主机、主机现在的本地时间。
    pub(super) fn name_context(&self) -> crate::names::Context {
        let store = self.workspaces.get();
        let hosts = (store.every_host())
            .map(|host| (host.id.clone(), host.name.clone()))
            .collect();
        let presets = fr_core::preset::resolved("", &store);
        let file = self.tasks.get();
        let runs = (file.runs.iter())
            .filter(|run| run.ended.is_none())
            .filter_map(|run| {
                let task = file.task(&run.task)?;
                Some(crate::names::RunOf {
                    term: run.term.clone()?,
                    task: task.id.clone(),
                    name: task.name.clone(),
                    run: run.id.clone(),
                    at: run.at,
                    started: run.started,
                })
            })
            .collect();
        crate::names::Context {
            presets,
            runs,
            hosts,
            now: Some(crate::clock::now().wall),
        }
    }

    /// 常驻进程启动后：读回休眠的终端，补存上次意外退出时在跑的会话（跑着 AI 程序的按休眠留着），
    /// 开始记在跑的。
    pub fn start_archive(self: &Arc<Self>) {
        // 编号接着上次的往下编（休眠的读回来以前设：读回来的编号也往后让）
        (self.terms).set_id_file(crate::dirs::kuai_root().join("term-next"));
        self.native.start_runners(&crate::dirs::kuai_root());
        crate::doze::start(self);
        crate::old_chats::adopt(self, &self.workspaces.path().with_file_name("agents"));
        let adopted: Vec<(String, u64)> = self
            .terms
            .all()
            .iter()
            .map(|session| (session.id.clone(), session.created_at()))
            .collect();
        let names = self.terms.names();
        self.archive.recover(
            &adopted,
            |recovered| crate::doze::recovered(self, recovered),
            |term, created| crate::archive::Named {
                name: names.name(term, created),
                made: names.made(term, created),
                start: names.start(term, created),
            },
            &self.presets(),
        );
        self.archive.repair_codex(&crate::archive::codex_home());
        Archive::start(self);
    }

    /// 主机上现在的预设，内置的也在里面。
    /// MCP 服务的清单，存在仓库列表旁边。
    fn skill_lib(self: &Arc<Self>) -> Arc<crate::skills::Lib> {
        let weak = || Arc::downgrade(self);
        let (programs, offers, changed) = (weak(), weak(), weak());
        let around = crate::skills::Around {
            programs: Box::new(move || {
                let shared = programs.upgrade();
                shared.map_or_else(Vec::new, |shared| {
                    crate::skills::known(&shared.native, &shared.presets())
                })
            }),
            builtin: Box::new(|| crate::skills::builtin(fr_core::i18n::lang())),
            offers: Box::new(move || {
                let shared = offers.upgrade();
                shared.map_or_else(Vec::new, |shared| shared.native.skill_offers())
            }),
            took: Box::new(crate::skill::forget),
            changed: Box::new(move || {
                if let Some(shared) = changed.upgrade() {
                    shared.replica.changed();
                }
            }),
            sources: Box::new(SkillSources(weak())),
        };
        crate::skills::Lib::new(crate::dirs::kuai_root(), around)
    }

    /// 这台主机上的项目。
    fn projects(self: &Arc<Self>) -> crate::projects::Projects {
        let weak = || Arc::downgrade(self);
        let (repos, others, changed) = (weak(), weak(), weak());
        let machine = self.workspaces.machine().to_string();
        let me = machine.clone();
        let around = crate::projects::Around {
            machine,
            repos: Box::new(move || {
                let shared = repos.upgrade();
                shared.map_or_else(Vec::new, |shared| shared.workspaces.get().repos.clone())
            }),
            others: Box::new(move || {
                let Some(shared) = others.upgrade() else {
                    return Vec::new();
                };
                let members = shared.workspaces.get().replica.members.clone();
                (members.into_iter())
                    .filter(|(machine, member)| *machine != me && !member.is_gone())
                    .flat_map(|(machine, member)| {
                        (member.projects.into_iter()).map(move |spot| (machine.clone(), spot))
                    })
                    .collect()
            }),
            // 还没起来的当用着：编号先不换
            used: Box::new(|id| {
                crate::memory::here().is_none_or(|memory| memory.uses(id))
                    || crate::mcp::hub().is_none_or(|hub| hub.uses(id))
            }),
            moved: Box::new(|from, to, machine| {
                if let Some(memory) = crate::memory::here() {
                    memory.moved(from, to, machine);
                }
            }),
            changed: Box::new(move || {
                if let Some(shared) = changed.upgrade() {
                    shared.replica.changed();
                }
            }),
        };
        crate::projects::Projects::load(&crate::dirs::kuai_root(), around)
    }

    /// 项目记忆。
    fn memory(self: &Arc<Self>, projects: Arc<crate::projects::Projects>) -> crate::memory::Memory {
        let weak = || Arc::downgrade(self);
        let (presets, changed, called) = (weak(), weak(), weak());
        let (hosts, far, happened) = (weak(), weak(), weak());
        let around = crate::memory::Around {
            projects,
            called: Box::new(move |machine| {
                let store = called.upgrade()?.workspaces.get();
                let member = store.replica.members.get(machine)?;
                Some(member.name.clone())
            }),
            hosts: Box::new(move || {
                let shared = hosts.upgrade();
                shared.map_or_else(Vec::new, |shared| crate::replica::hosts(&shared))
            }),
            far: Box::new(move |machine, method, params| {
                let gone = || anyhow::anyhow!("shutting down");
                let shared = far.upgrade().ok_or_else(gone)?;
                crate::replica::ask(&shared, machine, method, params)
            }),
            claude: Box::new(move || {
                let shared = presets.upgrade();
                shared.map_or_else(Vec::new, |shared| {
                    crate::skills::configs(&shared.native, &shared.presets(), "claude")
                })
            }),
            changed: Box::new(move || {
                // 只认自己配置文件的那家跟着写、去掉
                if let Some(hub) = crate::mcp::hub() {
                    hub.refresh();
                }
                if let Some(shared) = changed.upgrade() {
                    shared.replica.changed();
                }
            }),
            happened: Box::new(move |change| {
                if let Some(shared) = happened.upgrade() {
                    shared.native.told_memory(change);
                }
            }),
            talks: Box::new(crate::memory::talks::Real(weak())),
            seats: Box::new(|| crate::mcp::hub().map_or_else(Vec::new, |hub| hub.seats())),
        };
        crate::memory::Memory::load(&crate::dirs::kuai_root(), around)
    }

    fn mcp_hub(self: &Arc<Self>, projects: Arc<crate::projects::Projects>) -> Arc<crate::mcp::Hub> {
        fn with<T: Default>(shared: &std::sync::Weak<Shared>, ask: impl FnOnce(&Shared) -> T) -> T {
            (shared.upgrade()).map_or_else(T::default, |shared| ask(&shared))
        }
        let weak = || Arc::downgrade(self);
        let (presets, alive, changed) = (weak(), weak(), weak());
        let (login, boxed) = (weak(), weak());
        let around = crate::mcp::Around {
            home: fr_core::dir::home(),
            presets: Box::new(move || with(&presets, Shared::presets)),
            // 正在关机的都当还在
            alive: Box::new(move |term| {
                (alive.upgrade()).is_none_or(|shared| shared.terms.find(term).is_some())
            }),
            changed: Box::new(move || with(&changed, |shared| shared.replica.changed())),
            boxed: Box::new(move |dir, ticket| {
                crate::mcp::boxed::listen(boxed.clone(), dir, ticket)
            }),
            login: Box::new(move |id, name| {
                with(&login, |shared| shared.native.told_login(id, name))
            }),
            memory: Box::new(|dir, program| {
                crate::memory::here().is_some_and(|memory| match dir {
                    Some(dir) => memory.carries(dir, program),
                    None => memory.serves(program),
                })
            }),
        };
        crate::mcp::Hub::new(
            crate::dirs::kuai_root(),
            self.native.clone(),
            around,
            projects,
        )
    }

    pub fn presets(&self) -> Vec<fr_core::preset::Preset> {
        fr_core::preset::resolved_by("", self.workspaces.machine(), &self.workspaces.get())
    }

    /// 会话现在连着哪个对话记到归档那边：归档线程隔 10 秒才看一次，刚连上的归档、休眠以后也要接得上。
    pub fn note_talk(&self, session: &Session) {
        (self.archive).note_talk(session, self.linked(&session.id));
    }

    /// 终端 `term` 里现在连着的对话。
    pub fn linked(&self, term: &str) -> Option<crate::archive::Linked> {
        let (program, conversation) = self.native.term_resume(term)?;
        Some(crate::archive::Linked {
            program,
            conversation,
            mode: self.native.mode(term),
            title: self.native.title(term),
        })
    }

    /// 会话里的 AI 程序（`claude` 这样）和它的会话号；没认出程序是 None。
    pub fn resume_of(&self, session: &Session) -> Option<(String, Option<String>)> {
        self.note_talk(session);
        self.archive.resume_of(session)
    }

    /// 连着几个客户端。别的电脑的 kuaid 连过来的那条链路自己不算，算它上面开的虚拟连接。
    pub fn clients(&self) -> usize {
        let conns = self.conns.locked();
        (conns.values())
            .filter(|conn| !conn.carrier.load(Ordering::Relaxed))
            .count()
    }

    /// 没有客户端连着、也没有终端会话，已经这样多久了。还有的话是 0。
    pub fn idle_for(&self) -> Duration {
        let mut last_busy = self.last_busy.locked();
        // 有按时运行的任务、开着的端口转发、到别的主机的链路也不算闲着：退出了就没人按时运行、转发
        // 也断了
        if !self.conns.locked().is_empty()
            || self.terms.count() > 0
            || self.tasks.has_scheduled()
            || self.forwards.busy()
            || self.hosts.busy()
            // 开着网页访问：退出了浏览器就打不开了
            || self.web.enabled()
            || tray_shown()
        {
            *last_busy = Instant::now();
            return Duration::ZERO;
        }
        last_busy.elapsed()
    }

    /// 杀掉所有客户端正在跑的 git（升级换程序前）。
    pub fn kill_git(&self) {
        for conn in self.conns.locked().values() {
            conn.kill_git();
        }
    }

    /// 升级换程序前：在做的 Git 写、正替人往终端里写的、正在开的终端先做完（各最多等 30 秒，联网的到时取消），结果也
    /// 送到，不再接新的（见 `Operations::drain`、`Starts::halt`、`Registry::hold_opens`）。还没完就报错、照常接，
    /// 这次不换。
    pub fn drain_writes(&self) -> Result<()> {
        let limit = Duration::from_secs(30);
        if !self.operations.drain(limit) {
            self.operations.reopen();
            bail!(tr("无法更新：Git 操作仍在进行"));
        }
        if !self.terms.starts().halt(limit) {
            self.terms.starts().go();
            self.operations.reopen();
            bail!(tr("无法更新：仍在向终端输入"));
        }
        if !self.terms.hold_opens(limit) {
            self.terms.release_opens();
            self.operations.reopen();
            bail!(tr("无法更新：有会话正在启动"));
        }
        // 没送到的，那头当没做成，会再发一遍
        let conns: Vec<_> = self.conns.locked().values().cloned().collect();
        let until = Instant::now() + Duration::from_secs(2);
        for conn in conns {
            conn.out
                .drain(until.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }

    pub fn info(&self) -> DaemonInfo {
        DaemonInfo {
            api: protocol::API,
            version: VERSION.into(),
            build: self.build.clone(),
            pid: std::process::id(),
            run: crate::twin::run().to_string(),
            terms: self.terms.count(),
            clients: self.clients(),
            #[cfg(windows)]
            session: Some(crate::win::session_id()),
            #[cfg(not(windows))]
            session: None,
            #[cfg(windows)]
            guarded: crate::win::redirect_guarded(),
            #[cfg(not(windows))]
            guarded: false,
        }
    }

    /// `daemon.status`：常驻进程的情况、开机时启动开没开、几个定时任务。
    pub fn status(&self) -> DaemonStatus {
        let (autostart, autostart_error) = match crate::autostart::enabled() {
            Ok(on) => (Some(on), String::new()),
            Err(err) => (None, format!("{err:#}")),
        };
        let (tasks, task_terms) = self.tasks.counts();
        DaemonStatus {
            info: self.info(),
            uptime: self.started.elapsed().as_secs(),
            clock: crate::clock::now().clock,
            autostart,
            autostart_error,
            tasks,
            task_terms,
            proxy: crate::proxy::state(),
            #[cfg(windows)]
            logon: crate::logon::status(),
            #[cfg(not(windows))]
            logon: None,
            awake: Some(self.awake.status(!self.workspaces.get().awake_off)),
        }
    }

    /// 从什么时候运行的（1970 年以来的秒）。
    #[cfg(windows)]
    pub fn since(&self) -> u64 {
        let started = std::time::SystemTime::now() - self.started.elapsed();
        (started.duration_since(std::time::UNIX_EPOCH)).map_or(0, |since| since.as_secs())
    }

    /// 用自己这一版重新起一遍，会话留着。办成了不返回。
    pub fn restart(&self) -> anyhow::Error {
        match (&self.control, super::own_exe()) {
            (Some(control), Ok(exe)) => control.upgrade(self, &exe.to_string_lossy()),
            (Some(_), Err(err)) => err,
            (None, _) => super::not_resident(),
        }
    }

    /// 关闭：全部会话结束，明确说启动之前一直关着（见 [`crate::closed`]）。
    #[cfg(windows)]
    pub fn close(&self) {
        if let Some(control) = &self.control {
            crate::closed::set();
            control.shutdown(self);
        }
    }

    /// 有客户端连着。
    pub fn has_clients(&self) -> bool {
        !self.conns.locked().is_empty()
    }

    /// 名单变了（从 `before` 到 `after`），跟着收拾：照旧设置连着的链路断开；删掉的主机、登录方式
    /// 改了的主机，存着的和输入过的密码、口令不留（旧密码不交给新地址）。
    pub fn follow_servers(&self, before: &Store, after: &Store) {
        if before.every_server().eq(after.every_server()) {
            return;
        }
        self.hosts.follow(after);
        // 替别的电脑连着名单里的主机的（转接）也一样
        let conns: Vec<Arc<Conn>> = self.conns.locked().values().cloned().collect();
        for conn in conns {
            conn.relays.follow(after);
        }
        for old in &before.servers {
            let dropped = match after.server(&old.id) {
                None => {
                    self.hosts.forget(&old.id);
                    self.secrets.delete(&old.id)
                }
                Some(new) if !crate::secrets::same_login(old, new) => {
                    self.hosts.forget_stale(new);
                    self.secrets.drop_stale(new)
                }
                Some(_) => continue,
            };
            if let Err(err) = dropped {
                crate::daemon::log(&format!(
                    "Could not delete saved password and passphrase for host {}: {err:#}",
                    old.id
                ));
            }
        }
    }

    /// 同 [`Self::follow_servers`]，名单是和别的主机的合并出来的。`folded`：并掉的编号和留下的编号，存着的密码跟着换。别处
    /// 改了地址的，存着的密码留着：对不上现在的地址就用不了，改回来还能用。
    pub fn follow_merged(&self, before: &Store, after: &Store, folded: &[(String, String)]) {
        if before.servers == after.servers {
            return;
        }
        for (from, to) in folded {
            if let Err(err) = self.secrets.rename(from, to) {
                crate::daemon::log(&format!("Could not move saved password: {err:#}"));
            }
        }
        self.hosts.follow(after);
        let conns: Vec<Arc<Conn>> = self.conns.locked().values().cloned().collect();
        for conn in conns {
            conn.relays.follow(after);
        }
        let gone = |old: &&Server| {
            after.server(&old.id).is_none() && !folded.iter().any(|(from, _)| *from == old.id)
        };
        for old in before.servers.iter().filter(gone) {
            self.hosts.forget(&old.id);
            if let Err(err) = self.secrets.delete(&old.id) {
                crate::daemon::log(&format!("Could not delete saved password: {err:#}"));
            }
        }
    }

    /// 断开主机 `machine` 连过来的：不再放行它了。
    pub fn cut(&self, machine: &str) {
        let conns: Vec<Arc<Conn>> = (self.conns.locked().values())
            .filter(|conn| *conn.from.locked() == machine)
            .cloned()
            .collect();
        for conn in conns {
            (conn.hangup)();
        }
    }

    /// 预设变了（从 `before` 到 `after`），用着它们的任务跟着（见 [`Tasks::follow_presets`]）。
    pub fn follow_presets(&self, before: &Store, after: &Store, folded: Option<(&str, &str)>) {
        if before.presets != after.presets {
            let list = |store: &Store| fr_core::preset::resolved("", store);
            (self.tasks).follow_presets(&list(before), &list(after), folded);
        }
    }

    /// Kuai 保存的密钥放在哪（状态文件旁边，见 [`crate::sshx::vault`]）。
    pub fn ssh_keys(&self) -> PathBuf {
        self.workspaces
            .path()
            .with_file_name(crate::sshx::vault::FOLDER)
    }

    /// SSH 主机的密码、口令存在哪（状态文件旁边，见 [`crate::sshx::secrets`]）。
    pub fn ssh_secrets(&self) -> PathBuf {
        crate::sshx::secrets::path(self.workspaces.path())
    }

    /// 远程页这几台主机的登录变了（地址、用户名、登录方式、私钥，含分组带来的）或者删了：存着的、
    /// 这次连接期间输入过的、客户端带来过的密码和口令都不再交给它们，闲着的文件连接断开。
    pub fn ssh_logins_changed(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        crate::sshx::secrets::prune(&self.ssh_secrets(), &self.workspaces.get(), ids);
        self.ssh_forget_cached(ids);
    }

    /// 远程页的数据从 `before` 变成了 `after`（合并了别的主机给的，见 [`crate::replica`]）：做和
    /// `state.apply` 一样的后续：登录变了的不再交出存着的密码，删了的主机结束开着的会话，转发对一遍。
    pub fn ssh_store_changed(&self, before: &Store, after: &Store) {
        self.ssh_logins_changed(&crate::sshx::changed_logins(before, after));
        let removed: Vec<String> = (before.hosts.iter())
            .filter(|host| after.host(&host.id).is_none())
            .map(|host| host.id.clone())
            .collect();
        if !removed.is_empty() {
            self.terms.close_ssh_hosts(&removed);
        }
        let routes = |store: &Store| {
            serde_json::json!([store.hosts, store.groups, store.forwards]).to_string()
        };
        if routes(before) != routes(after) {
            self.sync_forwards(None);
        }
    }

    /// 远程页这几台主机：各个客户端连着的期间输入过、带来过的密码和口令不再用。
    pub fn ssh_forget_cached(&self, ids: &[String]) {
        crate::sshx::answers::forget_hosts(ids);
        let conns: Vec<Arc<Conn>> = self.conns.locked().values().cloned().collect();
        for conn in conns {
            conn.sftp.forget_hosts(ids);
        }
    }

    /// 照存着的把端口转发对一遍（见 [`crate::sshx::forward::Forwards::sync`]）。`asker`：新起的要
    /// 密码时问哪个客户端、它带来的密码；没有就不问人（常驻进程启动时、改了设置）。
    pub fn sync_forwards(&self, asker: Option<(&Conn, BTreeMap<String, String>)>) {
        let quiet = asker.is_none();
        let (conn, carried) = asker.unzip();
        if let Ok(dial) = self.ssh_dial(conn, carried.unwrap_or_default()) {
            self.forwards.sync(dial, quiet);
        }
    }

    /// 连远程页的主机要的东西：这台电脑存着的密码，加上客户端带来的 `carried`。`conn`：问哪个客户端。
    pub fn ssh_dial(
        &self,
        conn: Option<&Conn>,
        carried: BTreeMap<String, String>,
    ) -> Result<crate::sshx::sftp::Dial> {
        let store = self.workspaces.get();
        let mut secrets = crate::sshx::secrets::load(&self.ssh_secrets(), &store);
        secrets.extend(carried);
        Ok(crate::sshx::sftp::Dial {
            store,
            secrets,
            conn: conn.map_or(0, |conn| conn.id),
            env: conn.map(Conn::env).unwrap_or_default(),
            helper: own_exe()?,
            run: self.ssh_run_dir(),
            native: self.native.clone(),
        })
    }

    /// SSH 会话的日志放在哪：运行目录；单元测试放在状态文件旁边，不碰用户的目录。
    pub(crate) fn ssh_run_dir(&self) -> PathBuf {
        match cfg!(test) {
            true => self.workspaces.path().with_file_name("run"),
            false => crate::sshx::run_dir(),
        }
    }

    /// 服务器上的 git、ssh 要密码时转给客户端：把自己设成 askpass 程序，助手进程连回来时带着
    /// 是哪个客户端的 git 在问（[`Conn::env`] 里的标记），就去问那个客户端。
    /// `dir` 是放套接字文件的目录。
    pub fn start_askpass(self: &Arc<Self>, dir: &Path) {
        let Ok(exe) = crate::exe() else {
            return;
        };
        let shared = Arc::downgrade(self);
        let started = fr_core::askpass::serve_tagged_in(dir, &exe, move |prompt, tag| {
            let shared = shared.upgrade().ok_or(None)?;
            shared.prompted(tag.ok_or(None)?, prompt)
        });
        match started {
            Ok(env) => fr_core::git::set_extra_env(env),
            // 开不了也照常工作，只是要密码的操作会直接失败
            Err(err) => crate::daemon::log(&format!("Password forwarding unavailable: {err:#}")),
        }
    }
}

impl Shared {
    /// 带着标记 `tag` 的 git、ssh 问了 `prompt`：怎么答。Err 是不答（它的这次认证失败），说得出原因的带着。
    pub(super) fn prompted(&self, tag: &str, prompt: &str) -> Result<String, Option<String>> {
        use crate::sshx::answers::{self, Asked, Reply};
        // SSH 会话、连主机、转接的 ssh：存着的密码、口令先答一次，别的问发起的客户端
        let asked = match answers::reply(tag, prompt) {
            Some(Reply::Saved(secret)) => return Ok(secret),
            Some(Reply::Refuse) => return Err(None),
            Some(Reply::Fetch { from, asked, ask }) => {
                let taken = self.fetch(tag, &from, &asked, ask);
                match &taken {
                    Ok(secret) => answers::answered(tag, prompt, secret),
                    Err(_) => answers::declined(tag),
                }
                return taken.map_err(Some);
            }
            Some(Reply::Ask(asked)) => asked,
            // 客户端自己的标记：它的 git 在问
            None => Asked {
                conn: (tag.strip_prefix('c'))
                    .and_then(|conn| conn.parse().ok())
                    .ok_or(None)?,
                ..Asked::default()
            },
        };
        // 先放开连接表再问：等人回答的时候别的客户端也在问、在连
        let conn = self.conns.locked().get(&asked.conn).cloned();
        let answer = conn.and_then(|conn| conn.ask(&asked, prompt));
        match &answer {
            Some(answer) => answers::answered(tag, prompt, answer),
            None => answers::declined(tag),
        }
        answer.ok_or(None)
    }

    /// 带着标记 `tag` 的 ssh 要的密码存的是引用：替发起的客户端向密钥来源取。`ask`：问不问得到人。
    fn fetch(
        &self,
        tag: &str,
        from: &fr_core::secrets::SecretRef,
        asked: &crate::sshx::answers::Asked,
        ask: bool,
    ) -> Result<String, String> {
        let conn = self.conns.locked().get(&asked.conn).cloned();
        let stopped = crate::sshx::answers::stopper(tag);
        let caller = match &conn {
            Some(conn) if ask => conn.caller_of(asked.request, stopped, false),
            Some(conn) => conn.caller_of(asked.request, stopped, false).silent(),
            None => caller::Caller::nobody(stopped),
        };
        let lang = conn.as_ref().and_then(|conn| *conn.lang.locked());
        let _lang = fr_core::i18n::scoped(lang);
        let _caller = caller::scoped(Some(caller));
        if let Some(conn) = &conn {
            conn.fetching.fetch_add(1, Ordering::Relaxed);
        }
        let taken = self.native.take_secret(from);
        if let Some(conn) = &conn {
            conn.fetching.fetch_sub(1, Ordering::Relaxed);
        }
        taken
    }
}

/// 通知区里挂着图标：闲着也不退出，不然图标自己没了（见 `tray`）。
fn tray_shown() -> bool {
    #[cfg(windows)]
    return crate::tray::shown();
    #[cfg(not(windows))]
    false
}

/// 名单上的来源里和技能有关的。
struct SkillSources(std::sync::Weak<Shared>);

impl crate::skills::Sources for SkillSources {
    fn list(&self, url: &str) -> Option<Vec<fr_core::skills::Listed>> {
        let shared = self.0.upgrade()?;
        let ask = fr_core::source::Ask {
            url: url.to_string(),
            refresh: true,
            ..Default::default()
        };
        let items = shared.native.plugins().library.items(&ask).ok()?;
        items.error.is_empty().then_some(items.skills)
    }

    fn take(
        &self,
        url: &str,
        name: &str,
        beside: &Path,
    ) -> Option<Result<(crate::native::source::Staged, fr_core::skills::Listed), String>> {
        let shared = self.0.upgrade()?;
        (shared.native.plugins().library).take_skill(url, name, beside)
    }

    fn folders(&self) -> Vec<String> {
        let shared = self.0.upgrade();
        shared.map_or_else(Vec::new, |shared| shared.native.plugins().library.folders())
    }

    fn login(&self, url: &str) -> Option<(String, crate::native::library::Header)> {
        let shared = self.0.upgrade()?;
        shared.native.plugins().library.login(url)
    }

    fn auto(&self) -> Vec<(String, Option<Vec<fr_core::skills::Listed>>)> {
        let shared = self.0.upgrade();
        shared.map_or_else(Vec::new, |shared| shared.native.plugins().library.auto())
    }

    fn follow(&self, dir: &Path) -> Result<(), String> {
        let shared = self.0.upgrade().ok_or_else(String::new)?;
        let url = fr_core::dir::show(dir);
        let plugins = shared.native.plugins();
        // 加过的只打开自动加入
        let set = fr_core::source::Set {
            url: url.clone(),
            auto: Some(true),
            ..Default::default()
        };
        if plugins.library.set(&set).is_ok() {
            return Ok(());
        }
        let add = fr_core::source::Add {
            url,
            auto: true,
            ..Default::default()
        };
        plugins.add_source(&add).map(drop)
    }

    fn copy_of(&self, url: &str) -> Option<PathBuf> {
        let shared = self.0.upgrade()?;
        let at = crate::projects::address_of(url, &fr_core::dir::home());
        let spots = shared.projects().told();
        let mut same = spots
            .into_iter()
            .filter(|one| !at.is_empty() && one.at == at);
        same.next().map(|one| PathBuf::from(one.dir))
    }
}
