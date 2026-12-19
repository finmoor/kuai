//! [`Shared`]：所有连接共用的状态（终端、仓库、任务、主机……）和它的方法。

use super::*;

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
        // 单元测试不往用户的目录里存
        let agents = crate::agent::Agents::new(match cfg!(test) {
            true => None,
            false => Some(workspaces.path().with_file_name("agents")),
        });
        let listed = agents.clone();
        terms.set_extra(Box::new(move || listed.list()));
        // ACP 程序在终端里登录：开一个终端替人输入登录命令
        if !cfg!(test) {
            let opener = terms.clone();
            crate::agent::set_term_opener(Arc::new(move |cwd, line, name| {
                open_login_term(&opener, cwd, line, name)
            }));
        }
        let events = Arc::new(Events::default());
        if !cfg!(test) {
            crate::sshx::vault::init(workspaces.path());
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
            agents,
            native: Default::default(),
            forwards: Default::default(),
            hosts,
            secrets,
            repos: Arc::new(crate::repo::Repos::new(events.clone())),
            operations: Default::default(),
            awake: Default::default(),
            replica: Default::default(),
            events,
            last_busy: Mutex::new(Instant::now()),
            started: Instant::now(),
        });
        // 盯着终端里的 AI 程序（单元测试里要用的自己开）
        if !cfg!(test) {
            shared.native.start(&shared.terms);
        }
        let agents = shared.agents.clone();
        shared.native.set_caps(Box::new(move |program| {
            agents.caps(&fr_core::agent::CapsAsk {
                agent: program,
                command: String::new(),
                refresh: false,
            })
        }));
        // 程序结束时归档
        let weak = Arc::downgrade(&shared);
        shared.terms.on_end(Box::new(move |session, code| {
            weak.upgrade()
                .is_some_and(|shared| Archive::ended(&shared, session, code))
        }));
        // 会话的名字：记在哪（单元测试不往用户的目录里存），起名字用到的会话以外的
        if !cfg!(test) {
            let file = shared.workspaces.path().with_file_name("names.json");
            shared.terms.names().load(file);
        }
        let weak = Arc::downgrade(&shared);
        shared.terms.set_context(Box::new(move || {
            weak.upgrade()
                .map(|shared| shared.name_context())
                .unwrap_or_default()
        }));
        shared
    }

    /// 起名字用到的会话以外的：主机的预设、在跑的定时任务、主机现在的本地时间。
    pub(super) fn name_context(&self) -> crate::names::Context {
        let presets = (self.workspaces.get().presets).unwrap_or_else(fr_core::preset::builtins);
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
            now: Some(crate::clock::now().wall),
        }
    }

    /// 常驻进程启动后：读回休眠的终端，补存上次意外退出时在跑的会话（跑着 AI 程序的按休眠留着），
    /// 开始记在跑的。
    pub fn start_archive(self: &Arc<Self>) {
        // 编号接着上次的往下编（休眠的读回来以前设：读回来的编号也往后让）
        (self.terms).set_id_file(crate::dirs::kuai_root().join("term-next"));
        crate::doze::start(self);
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
        );
        self.archive.repair_codex(&crate::archive::codex_home());
        Archive::start(self);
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
        // 有按时运行的任务、干着活的对话会话、开着的端口转发、到别的主机的链路也不算闲着：退出了
        // 就没人按时运行、干活和转发也断了
        if !self.conns.locked().is_empty()
            || self.terms.count() > 0
            || self.tasks.has_scheduled()
            || self.agents.busy()
            || self.forwards.busy()
            || self.hosts.busy()
            // 开着网页访问：退出了浏览器就打不开了
            || self.web.enabled()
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

    /// 升级换程序前：在做的 Git 写先做完（最多等 30 秒，联网的到时取消），不再接新的（见
    /// `Operations::drain`）。还没完就报错、照常接，这次不换。
    pub fn drain_writes(&self) -> Result<()> {
        if self.operations.drain(Duration::from_secs(30)) {
            return Ok(());
        }
        self.operations.reopen();
        bail!(tr("无法更新：Git 操作仍在进行"))
    }

    pub fn info(&self) -> DaemonInfo {
        DaemonInfo {
            api: protocol::API,
            version: VERSION.into(),
            build: self.build.clone(),
            pid: std::process::id(),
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

    /// 名单变了（从 `before` 到 `after`），跟着收拾：照旧设置连着的链路断开；删掉的主机、登录方式
    /// 改了的主机，存着的和输入过的密码、口令不留（旧密码不交给新地址）。
    pub fn follow_servers(&self, before: &Store, after: &Store) {
        if before.servers == after.servers {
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
                crate::daemon::log(&format!("删不掉主机 {} 存着的密码、口令：{err:#}", old.id));
            }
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

    /// SSH 页这几台主机的登录变了（地址、用户名、登录方式、私钥，含分组带来的）或者删了：存着的、
    /// 这次连接期间输入过的、客户端带来过的密码和口令都不再交给它们，闲着的文件连接断开。
    pub fn ssh_logins_changed(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        crate::sshx::secrets::prune(&self.ssh_secrets(), &self.workspaces.get(), ids);
        self.ssh_forget_cached(ids);
    }

    /// SSH 页的数据从 `before` 变成了 `after`（合并了别的主机给的，见 [`crate::replica`]）：做和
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

    /// SSH 页这几台主机：各个客户端连着的期间输入过、带来过的密码和口令不再用。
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
        let Ok(helper) = crate::exe() else {
            return;
        };
        let store = self.workspaces.get();
        let mut secrets = crate::sshx::secrets::load(&self.ssh_secrets(), &store);
        let (conn, env, quiet) = match asker {
            Some((conn, carried)) => {
                secrets.extend(carried);
                (conn.id, conn.env(), false)
            }
            None => (0, Vec::new(), true),
        };
        let dial = crate::sshx::sftp::Dial {
            store,
            secrets,
            conn,
            env,
            helper,
            run: self.ssh_run_dir(),
        };
        self.forwards.sync(dial, quiet);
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
            shared.upgrade()?.prompted(tag?, prompt)
        });
        match started {
            Ok(env) => fr_core::git::set_extra_env(env),
            // 开不了也照常工作，只是要密码的操作会直接失败
            Err(err) => crate::daemon::log(&format!("密码转发不可用：{err:#}")),
        }
    }
}

impl Shared {
    /// 带着标记 `tag` 的 git、ssh 问了 `prompt`：怎么答。None 是不答（它的这次认证失败）。
    pub(super) fn prompted(&self, tag: &str, prompt: &str) -> Option<String> {
        use crate::sshx::answers::{self, Asked, Reply};
        // SSH 会话、连主机、转接的 ssh：存着的密码、口令先答一次，别的问发起的客户端
        let asked = match answers::reply(tag, prompt) {
            Some(Reply::Saved(secret)) => return Some(secret),
            Some(Reply::Refuse) => return None,
            Some(Reply::Ask(asked)) => asked,
            // 客户端自己的标记：它的 git 在问
            None => Asked {
                conn: tag.strip_prefix('c')?.parse().ok()?,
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
        answer
    }
}

/// 开一个终端、等提示符出来替人输入 `line`（ACP 程序在终端里登录，见 [`crate::agent::TermOpener`]）。
/// 会话开在 `cwd`，叫 `name`。返回的那头说命令运行完了没有：输入之后 shell 里有程序在跑、又闲下来
/// （见 [`crate::term::Session::busy`]）；一直没见它跑起来的（没装、参数不对，马上就退出了）等
/// [`LOGIN_START_WAIT`] 也算完。
pub(crate) fn open_login_term(
    terms: &Registry,
    cwd: &str,
    line: &str,
    name: &str,
) -> anyhow::Result<crate::agent::LoginTerm> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let key = crate::tasks::free_key(&terms.keys(), cwd, 2);
    let start = fr_core::protocol::SessionStart {
        name: name.to_string(),
        command: line.to_string(),
        ..Default::default()
    };
    let size = crate::term::Size::new(120, 32);
    let session = terms.open_detached(&key, cwd, size, Vec::new(), Vec::new(), Some(start))?;
    let launch = fr_core::protocol::TermLaunch {
        launch: fr_core::task::Launch {
            command: line.to_string(),
            prompt: fr_core::task::PromptVia::Paste,
            prompt_flag: String::new(),
            exits: false,
        },
        prompt: String::new(),
        repo_vars: false,
    };
    let done = Arc::new(AtomicBool::new(false));
    {
        let (done, name) = (done.clone(), name.to_string());
        std::thread::spawn(move || {
            if crate::tasks::type_first_now(&session, launch, &name, &[]) {
                let typed = std::time::Instant::now();
                let mut ran = false;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if !session.glance().alive {
                        break;
                    }
                    let busy = session.busy();
                    ran |= busy;
                    if !busy && (ran || typed.elapsed() >= LOGIN_START_WAIT) {
                        break;
                    }
                }
            }
            done.store(true, Ordering::SeqCst);
        });
    }
    Ok(crate::agent::LoginTerm {
        name: name.to_string(),
        done: Box::new(move || done.load(Ordering::SeqCst)),
    })
}

/// 登录命令输入之后这么久还没见它跑起来：当它已经运行完了（马上就退出的）。
const LOGIN_START_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(all(test, target_os = "linux"))]
mod login_term_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// 真开一个伪终端：登录命令还在运行时不算完，运行完（shell 又闲下来）才算完。
    #[test]
    fn 登录的终端_命令运行完才算完() {
        let terms = Registry::new(crate::term::pty::spawner(None));
        let cwd = std::env::temp_dir();
        let cwd = cwd.to_string_lossy();
        let term = open_login_term(&terms, &cwd, "sleep 3", "登录 Fake").unwrap();
        assert_eq!(term.name, "登录 Fake");
        let opened = Instant::now();
        let mut running = 0;
        while !(term.done)() {
            running += 1;
            assert!(opened.elapsed() < Duration::from_secs(60), "一直没运行完");
            std::thread::sleep(Duration::from_millis(100));
        }
        // 命令要运行 3 秒：这之前没有说运行完
        assert!(
            opened.elapsed() >= Duration::from_secs(3),
            "{:?}",
            opened.elapsed()
        );
        assert!(running > 10, "{running}");
        for key in terms.keys() {
            terms.close(&key);
        }
    }
}
