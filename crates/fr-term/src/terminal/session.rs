//! 终端背后的会话：开在 kuaid 里的（接上、收输出）或开在 Kuai 进程里的退路，以及收输出喂给仿真器的那条泵。

use super::*;

/// 送回界面线程的事。
pub(super) enum Feed {
    /// 仿真器的事件（有新内容、标题变了、程序问颜色……）
    Term(TermEvent),
    /// 服务器上的终端接上了：会话的编号，是不是新开的（为假是接上了已有的会话）
    Opened(String, bool),
    /// 服务器上的终端里的程序结束了：退出码
    Exited(Option<i32>),
    /// 和服务器的连接断了（终端里的程序还在跑）
    Lost(String),
    /// 输出处理不过来、积压太多，流断了（见 [`TermItem::Lagging`]，终端里的程序还在跑）
    Lagging,
    /// kuaid 记着的发出去的消息（全部，从早到晚）
    Marks(Vec<TermMark>),
    /// SSH 会话连到哪一步了；结束前的那一次带着是怎么断的
    Ssh(SshBrief),
}

/// 把仿真器的事件送回界面线程。「有新内容」只在上一个还没处理时不送：输出来得再快，排着的也
/// 只有一个，界面线程不会被一长串一样的唤醒占住（画面本来就是一帧画一次，画的是那时的内容）。
#[derive(Clone)]
pub(super) struct Proxy {
    tx: mpsc::UnboundedSender<Feed>,
    /// 有一个「有新内容」送出去了、界面还没处理（见 [`Session::deliver`]）
    pub(super) woken: Arc<AtomicBool>,
}

impl Proxy {
    pub(super) fn new() -> (Proxy, mpsc::UnboundedReceiver<Feed>) {
        let (tx, rx) = mpsc::unbounded();
        let woken = Arc::new(AtomicBool::new(false));
        (Proxy { tx, woken }, rx)
    }

    /// 送一件事给界面。界面那头没了返回假。
    pub(super) fn send(&self, feed: Feed) -> bool {
        if matches!(feed, Feed::Term(TermEvent::Wakeup)) && self.woken.swap(true, Ordering::AcqRel)
        {
            return !self.tx.is_closed();
        }
        self.tx.unbounded_send(feed).is_ok()
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        self.send(Feed::Term(event));
    }
}

/// 几行几列。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Grid {
    pub(super) cols: usize,
    pub(super) rows: usize,
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

pub(super) fn window_size(grid: Grid, cell: Size<Pixels>) -> WindowSize {
    WindowSize {
        num_lines: grid.rows as u16,
        num_cols: grid.cols as u16,
        cell_width: f32::from(cell.width).round() as u16,
        cell_height: f32::from(cell.height).round() as u16,
    }
}

/// 上一帧画在哪、每格多大：鼠标的位置靠它换成第几行第几列。
#[derive(Clone, Copy, Default)]
pub(super) struct Geometry {
    pub(super) origin: Point<Pixels>,
    pub(super) cell: Size<Pixels>,
    pub(super) grid: Option<Grid>,
    /// 光标那一格在窗口里的位置（输入法的候选框跟着它）
    pub(super) cursor: Option<Bounds<Pixels>>,
}

/// 一个开着的终端。丢弃时本机的进程结束，服务器上的只是断开。
pub(super) struct Session {
    pub(super) term: Arc<FairMutex<Term<Proxy>>>,
    pub(super) grid: Grid,
    pub(super) cell: Size<Pixels>,
    pub(super) link: Link,
    _events: Task<()>,
}

/// 程序在哪跑、怎么把输入和大小交给它。
pub(super) enum Link {
    Local {
        sender: EventLoopSender,
        _keep: Option<Box<dyn Any>>,
    },
    Remote {
        conn: Arc<Connection>,
        /// 连的是这台电脑上的 kuaid：文件不用传，路径就是本机的
        local: bool,
        /// kuaid 给这个会话的编号；刚发出请求、还没回来时是空的
        term: RefCell<Option<String>>,
        /// 收输出、喂给仿真器的任务；丢弃就从会话上断开
        _pump: Task<()>,
    },
}

impl Session {
    pub(super) fn spawn(
        launch: LocalLaunch,
        grid: Grid,
        cell: Size<Pixels>,
        cx: &mut Context<TerminalView>,
    ) -> std::io::Result<Self> {
        let (proxy, rx) = Proxy::new();
        let woken = proxy.woken.clone();
        let term = Term::new(prefs::config(&prefs::get(cx)), &grid, proxy.clone());
        let term = Arc::new(FairMutex::new(term));
        let mut env: HashMap<String, String> = launch.env.into_iter().collect();
        env.entry("TERM".into())
            .or_insert_with(|| "xterm-256color".into());
        env.entry("COLORTERM".into())
            .or_insert_with(|| "truecolor".into());
        let options = Options {
            // 命令行是直接拼的，程序路径里有空格要自己加引号；参数由库按 C 运行时的规则转义
            shell: Some(Shell::new(quoted(&launch.program), launch.args)),
            working_directory: launch.cwd,
            drain_on_exit: true,
            env,
            #[cfg(target_os = "windows")]
            escape_args: true,
        };
        let pty = tty::new(&options, window_size(grid, cell), 0)?;
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        Ok(Self {
            term,
            grid,
            cell,
            link: Link::Local {
                sender,
                _keep: launch.keep,
            },
            _events: Self::deliver(rx, woken, cx),
        })
    }

    /// 接上开在 kuaid 里的终端：请 kuaid 接上（或者按 `open` 新开）名字是 `open.key` 的会话，它的
    /// 输出喂给这里的仿真器。给了 `id` 就只按编号接那一个，不在了也不新开。
    pub(super) fn attach(
        conn: Arc<Connection>,
        mut open: TermOpen,
        id: Option<&str>,
        ssh: Option<SshLaunch>,
        grid: Grid,
        cell: Size<Pixels>,
        cx: &mut Context<TerminalView>,
    ) -> Self {
        let (cols, rows) = (grid.cols as u16, grid.rows as u16);
        let stream = match (id, ssh) {
            (Some(id), _) => conn.term_attach(id, cols, rows),
            (None, Some(ssh)) => conn.ssh_open(&fr_core::protocol::SshOpen {
                host: ssh.host,
                key: open.key,
                cols,
                rows,
                secrets: ssh.secrets,
                dir: ssh.dir,
                quiet: false,
            }),
            (None, None) => {
                (open.cols, open.rows) = (cols, rows);
                conn.term_open(&open)
            }
        };
        Self::remote(conn, stream, id.map(str::to_string), grid, cell, cx)
    }

    /// 把 kuaid 里一个终端的输出流 `stream` 喂给这里新建的仿真器。`id` 是会话的编号（按名字开的
    /// 要等 kuaid 回话才知道）。
    pub(super) fn remote(
        conn: Arc<Connection>,
        stream: TermStream,
        id: Option<String>,
        grid: Grid,
        cell: Size<Pixels>,
        cx: &mut Context<TerminalView>,
    ) -> Self {
        let (proxy, rx) = Proxy::new();
        let woken = proxy.woken.clone();
        let term = Term::new(prefs::config(&prefs::get(cx)), &grid, proxy.clone());
        let term = Arc::new(FairMutex::new(term));
        let executor = cx.background_executor().clone();
        // 解析输出放在后台：大段输出不卡界面
        let pump = cx
            .background_executor()
            .spawn(pump(stream, term.clone(), proxy, executor));
        Self {
            term,
            grid,
            cell,
            link: Link::Remote {
                local: conn.local,
                conn,
                term: RefCell::new(id),
                _pump: pump,
            },
            _events: Self::deliver(rx, woken, cx),
        }
    }

    /// 输出处理不过来、流断了（见 [`Feed::Lagging`]）：按编号重新接上同一个终端，换一个新的仿真器，
    /// 从 kuaid 给的现在的屏幕接着。`watch` 是只看的接法（见 [`Self::view`]）。
    pub(super) fn resync(&mut self, watch: bool, cx: &mut Context<TerminalView>) {
        let Link::Remote { conn, term, .. } = &self.link else {
            return;
        };
        let Some(id) = term.borrow().clone() else {
            return;
        };
        let conn = conn.clone();
        let stream = match watch {
            true => conn.term_view(&id),
            false => conn.term_attach(&id, self.grid.cols as u16, self.grid.rows as u16),
        };
        *self = Self::remote(conn, stream, Some(id), self.grid, self.cell, cx);
    }

    /// 接上 kuaid 里编号是 `id` 的终端，用「只看」的接法（`term.attach` 带 `watch`）：不改它的大小，
    /// 这里的仿真器按它现在的行列数 `grid` 建。敲的字照样写得进去（按编号写，和怎么接的无关）。
    pub(super) fn view(
        conn: Arc<Connection>,
        id: &str,
        grid: Grid,
        cell: Size<Pixels>,
        cx: &mut Context<TerminalView>,
    ) -> Self {
        let stream = conn.term_view(id);
        Self::remote(conn, stream, Some(id.to_string()), grid, cell, cx)
    }

    /// 把后台送来的事交给界面线程上的视图。攒着的一次交过去（一次更新）。
    pub(super) fn deliver(
        mut rx: mpsc::UnboundedReceiver<Feed>,
        woken: Arc<AtomicBool>,
        cx: &mut Context<TerminalView>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(feed) = rx.next().await {
                let mut feeds = vec![feed];
                while let Ok(feed) = rx.try_recv() {
                    feeds.push(feed);
                }
                // 先放下「排着」再处理：处理的时候又来了新内容的，会再送一个
                woken.store(false, Ordering::Release);
                let delivered = this.update(cx, |this, cx| {
                    for feed in feeds {
                        this.on_feed(feed, cx);
                    }
                    // 程序要不要焦点报告，可能这批输出里才知道（刚接上时还原屏幕的那几段）
                    this.tell_focus();
                });
                if delivered.is_err() {
                    break;
                }
            }
        })
    }

    /// 写给程序。
    pub(super) fn write(&self, bytes: Cow<'static, [u8]>) {
        match &self.link {
            Link::Local { sender, .. } => {
                let _ = sender.send(Msg::Input(bytes));
            }
            // 会话的编号还没回来的那一瞬间敲的字不要了
            Link::Remote { conn, term, .. } => {
                if let Some(term) = term.borrow().as_deref() {
                    conn.term_input(term, bytes.into_owned());
                }
            }
        }
    }

    pub(super) fn resize(&mut self, grid: Grid, cell: Size<Pixels>) {
        self.grid = grid;
        self.cell = cell;
        self.term.lock().resize(grid);
        match &self.link {
            Link::Local { sender, .. } => {
                let _ = sender.send(Msg::Resize(window_size(grid, cell)));
            }
            Link::Remote { conn, term, .. } => {
                if let Some(term) = term.borrow().as_deref() {
                    conn.term_resize(term, grid.cols as u16, grid.rows as u16);
                }
            }
        }
    }

    /// 开在别的电脑（服务器）上。
    pub(super) fn is_remote(&self) -> bool {
        matches!(self.link, Link::Remote { local: false, .. })
    }

    /// 开在 Kuai 进程里：Kuai 退出它就结束。
    pub(super) fn in_process(&self) -> bool {
        matches!(self.link, Link::Local { .. })
    }

    /// 里面的 shell 是 Windows 上的（路径加引号的规则不一样）。开在本机的（Kuai 进程里的、本机 kuaid
    /// 的）看本机是什么系统，主机上的看那台：原来本机的一律当 Windows，Linux 上贴进去的路径也按
    /// Windows 的规则加引号，带 `$`、反斜杠的名字 shell 认错。
    pub(super) fn on_windows(&self) -> bool {
        match &self.link {
            Link::Local { .. } => cfg!(windows),
            Link::Remote { local: true, .. } => cfg!(windows),
            Link::Remote { conn, .. } => conn.hello.os == "windows",
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // 本机：读输出的线程收到后退出，伪终端跟着关掉，里面的进程结束。
        // 服务器上的：收输出的任务跟着丢弃，kuaid 那边只是少了一个接着的客户端
        if let Link::Local { sender, .. } = &self.link {
            let _ = sender.send(Msg::Shutdown);
        }
    }
}

/// 收服务器上终端的输出，喂给仿真器。连接断了、程序结束了就停。
pub(super) async fn pump(
    mut stream: TermStream,
    term: Arc<FairMutex<Term<Proxy>>>,
    proxy: Proxy,
    executor: BackgroundExecutor,
) {
    let mut parser: Processor = Processor::new();
    let mut restore = Restore::default();
    let send = |feed: Feed| proxy.send(feed);
    loop {
        // 程序开了「同步刷新」（攒着一起画）又迟迟不结束：到时间就画出来
        let item = match parser.sync_timeout().sync_timeout() {
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                futures::select_biased! {
                    item = stream.next().fuse() => item,
                    _ = executor.timer(wait).fuse() => {
                        parser.stop_sync(&mut *term.lock());
                        if !send(Feed::Term(TermEvent::Wakeup)) {
                            return;
                        }
                        continue;
                    }
                }
            }
            None => stream.next().await,
        };
        let alive = match item {
            Some(Ok(TermItem::Opened {
                term: id,
                created,
                restore: parts,
            })) => {
                restore.start(parts);
                send(Feed::Opened(id, created))
            }
            Some(Ok(TermItem::Marks(marks))) => send(Feed::Marks(marks)),
            Some(Ok(TermItem::Ssh(brief))) => send(Feed::Ssh(brief)),
            Some(Ok(TermItem::Output(bytes))) => {
                let fed = restore.take(&bytes, |part| parser.advance(&mut *term.lock(), part));
                !fed || send(Feed::Term(TermEvent::Wakeup))
            }
            Some(Ok(TermItem::Exited(code))) => {
                send(Feed::Exited(code));
                false
            }
            Some(Ok(TermItem::Lagging)) => {
                send(Feed::Lagging);
                false
            }
            Some(Err(err)) => {
                send(Feed::Lost(format!("{err:#}")));
                false
            }
            None => {
                send(Feed::Lost(String::new()));
                false
            }
        };
        if !alive {
            return;
        }
    }
}
