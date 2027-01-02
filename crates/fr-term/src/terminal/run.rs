//! 启动终端、收会话送来的输出和事件，以及开好后自动敲进预设命令。

use super::*;

impl TerminalView {
    pub(super) fn mode(&self) -> TermMode {
        self.session
            .as_ref()
            .map_or(TermMode::NONE, |session| *session.term.lock().mode())
    }

    /// 面板画出来时调用：还没启动就按这个大小启动，大小变了就告诉程序。
    pub(super) fn fit(&mut self, grid: Grid, cell: Size<Pixels>, cx: &mut Context<Self>) {
        self.fitted = Some((grid, cell));
        match &mut self.session {
            None if self.error.is_none() && self.connecting.is_none() => {
                self.start(grid, cell, cx);
            }
            Some(session) if session.grid != grid => session.resize(grid, cell),
            _ => {}
        }
    }

    pub(super) fn start(&mut self, grid: Grid, cell: Size<Pixels>, cx: &mut Context<Self>) {
        let Some(launcher) = &self.launcher else {
            return;
        };
        self.exited = None;
        self.lost = false;
        self.run_due = false;
        self.run_quiet = None;
        self.run_give_up = None;
        // 换了一个会话：接上 kuaid 里留着的会话时它再把记着的消息发过来
        self.marks.clear();
        self.scroll.reset();
        let launch = match launcher(cx) {
            Ok(launch) => launch,
            Err(err) => {
                self.error = Some(tf!("终端启动失败：{err}", err).into());
                return;
            }
        };
        // 先等连接（多半已经连着，马上就好）
        let Launch {
            connect,
            key,
            cwd,
            shell,
            fallback,
            first,
            worktree,
            made,
            archive,
            ssh,
        } = launch;
        self.local = fallback.is_some();
        self.ssh = ssh.is_some();
        self.ssh_brief = None;
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let connected = connect.await;
            this.update(cx, |this, cx| {
                this.connecting = None;
                // 等的这一会儿面板的大小可能变了，用现在的
                let (grid, cell) = this.fitted.unwrap_or((grid, cell));
                match (connected, fallback) {
                    (Ok(conn), _) => {
                        this.hosted |= conn.local;
                        let attach = this.attach.take();
                        // 新开时要运行的命令一律交给 kuaid 输入（主机设了代理时它先等代理就绪）：
                        // 带第一句话的照新建会话页给的，别的（预设、默认运行、继续、重启）照 `run`
                        let first = match attach {
                            Some(_) => None,
                            None => first.or_else(|| this.run_launch()),
                        };
                        if first.is_some() {
                            this.run_armed = false;
                            this.run_remote = true;
                        }
                        // 新开的会话叫什么、从哪个预设开的交给 kuaid 记（接上已有的会话时不管）。
                        // 不再输入命令的（断线重连）不算那个预设的
                        let start =
                            (this.run.clone()).filter(|_| this.run_armed || this.run_remote);
                        let open = TermOpen {
                            key,
                            cwd,
                            shell,
                            launch: first,
                            start,
                            name: std::mem::take(&mut this.run_name),
                            // 接上已有的会话时不再建
                            worktree: worktree.filter(|_| attach.is_none()),
                            made: made.filter(|_| attach.is_none()),
                            archive: archive.filter(|_| attach.is_none()),
                            ..TermOpen::default()
                        };
                        let session =
                            Session::attach(conn, open, attach.as_deref(), ssh, grid, cell, cx);
                        this.session = Some(session);
                    }
                    // 本机的 kuaid 用不了：这个终端还没在它里面开过，就开在 Kuai 进程里
                    (Err(err), Some(fallback)) if !this.hosted => {
                        log::warn!(
                            "Local kuaid unavailable, opening terminal in the Kuai process: {err}"
                        );
                        match Session::spawn(fallback, grid, cell, cx) {
                            Ok(session) => {
                                this.session = Some(session);
                                this.run_opened(true, cx);
                            }
                            Err(err) => {
                                this.error = Some(tf!("终端启动失败：{err}", err).into());
                            }
                        }
                    }
                    (Err(err), Some(_)) => {
                        this.error = Some(tf!("无法连接常驻进程：{err}", err).into());
                        this.unreachable = true;
                    }
                    (Err(err), None) => {
                        this.error = Some(tf!("无法连接主机：{err}", err).into());
                        this.unreachable = true;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn on_feed(&mut self, feed: Feed, cx: &mut Context<Self>) {
        match feed {
            Feed::Term(event) => return self.on_event(event, cx),
            // 只看的不改那个终端的大小，编号也早就知道
            Feed::Opened(..) if self.watch.is_some() => {}
            Feed::Opened(id, created) => {
                // 要新开、接上的却是已有的会话（序号被别处重用了），或者断线后那个会话没了、新开了
                // 一个：这个终端不算从预设开的，重启时不再输入它的命令
                if (self.run_armed || self.run_remote) != created {
                    self.run = None;
                }
                self.run_opened(created, cx);
                if let Some(Session {
                    link: Link::Remote { conn, term, .. },
                    grid,
                    ..
                }) = &self.session
                {
                    // 请求发出去以后面板的大小可能又变了，那时还不知道编号，没法说
                    conn.term_resize(&id, grid.cols as u16, grid.rows as u16);
                    *term.borrow_mut() = Some(id);
                }
            }
            Feed::Exited(code) => self.exited = Some(code),
            Feed::Ssh(brief) => self.ssh_brief = Some(brief),
            Feed::Marks(marks) => {
                self.marks = marks;
                self.scroll.hovered = None;
            }
            Feed::Lost(reason) => {
                if !reason.is_empty() {
                    log::warn!("Terminal disconnected from kuaid: {reason}");
                }
                self.lost = true;
            }
            // 画面换成新接上的；正在发的文件、输入法正在组的字不动（还是同一个终端）
            Feed::Lagging => {
                log::warn!("Terminal output backlog too large, reconnecting");
                if let Some(session) = &mut self.session {
                    session.resync(self.watch.is_some(), cx);
                }
                self.title = None;
                self.selecting = false;
                self.scroll_rest = 0.;
            }
        }
        cx.notify();
    }

    pub(super) fn on_event(&mut self, event: TermEvent, cx: &mut Context<Self>) {
        match event {
            // 只看的不回答程序的话（见 [`Self::watch`]）
            TermEvent::PtyWrite(_)
            | TermEvent::ColorRequest(..)
            | TermEvent::TextAreaSizeRequest(_)
                if self.watch.is_some() => {}
            TermEvent::PtyWrite(text) => self.write(text.into_bytes()),
            TermEvent::Title(title) => {
                // 提示过「程序没装」，后来程序起来了（自己装好后再运行的，它改了终端的标题，不再是
                // shell 的）：提示条用不着了，收起
                if self.missing.is_some() && !fr_ui::presets::shell_title(&title) {
                    self.missing = None;
                }
                self.title = Some(title.into());
            }
            TermEvent::ResetTitle => self.title = None,
            TermEvent::ClipboardStore(_, text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                // 程序自己复制了（OSC 52）：拖选过的不用再转 Ctrl+C。只看剪贴板变没变的话，复制的
                // 和原来的一样时认不出来
                self.program_selected = None;
            }
            // 程序问某个颜色是什么（常用来判断终端是深色还是浅色）
            TermEvent::ColorRequest(index, format) => {
                let theme = cx.theme();
                let palette = Palette::new(theme.foreground, theme.background, theme.is_dark());
                let color = match index {
                    0..=255 => Color::Indexed(index as u8),
                    256 => Color::Named(NamedColor::Foreground),
                    257 => Color::Named(NamedColor::Background),
                    258 => Color::Named(NamedColor::Cursor),
                    _ => return,
                };
                if let Some(session) = &self.session {
                    let rgb = {
                        let term = session.term.lock();
                        colors::to_rgb(palette.resolve(color, term.colors()))
                    };
                    self.write(format(rgb).into_bytes());
                }
            }
            TermEvent::TextAreaSizeRequest(format) => {
                if let Some(session) = &self.session {
                    let size = window_size(session.grid, session.cell);
                    self.write(format(size).into_bytes());
                }
            }
            TermEvent::ChildExit(status) => self.exited = Some(status.code()),
            TermEvent::Exit => {
                self.exited.get_or_insert(None);
            }
            // 读剪贴板（OSC 52 的读）不给：服务器上的程序不该能拿到本机剪贴板里的东西
            TermEvent::ClipboardLoad(..) => {}
            // 往回翻着时来了新输出：回到底部的按钮上一个蓝点。只是输入区里的字变了（往回翻着打字的
            // 回显）不算，见 `scroll::outside_digest`、`settle_outside`
            TermEvent::Wakeup => {
                self.check_missing(cx);
                self.scroll.saw_output();
                self.watch_outside(cx);
                self.run_output(cx);
            }
            TermEvent::Bell | TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => {}
        }
        cx.notify();
    }

    /// 会话开好了：是新开的、要输入预设的命令，就开始等提示符。
    pub(super) fn run_opened(&mut self, created: bool, cx: &mut Context<Self>) {
        // 命令由 kuaid 输入的：程序没装时一样要说清楚（它等提示符出来才输入，多看一会儿）
        if std::mem::take(&mut self.run_remote) && created {
            if let Some(start) = &self.run
                && let Some(word) = fr_core::task::program_word(&start.command)
            {
                let until = Instant::now() + MISSING_CHECK;
                self.run_check = Some((
                    word.trim_matches(['"', '\'']).to_string(),
                    start.name.clone(),
                    until,
                ));
            }
            return;
        }
        if !std::mem::take(&mut self.run_armed) || !created || self.run.is_none() {
            return;
        }
        self.run_due = true;
        self.run_give_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RUN_GIVE_UP).await;
            this.update(cx, |this, _| this.type_run()).ok();
        }));
    }

    /// 有新输出：等它停下来，光标不在行首（提示符画出来了）就输入预设的命令。shell 起来以后一般先
    /// 清屏、设标题、读配置，最后画提示符等输入；PowerShell 的提示符画完还会问一次光标在哪。
    pub(super) fn run_output(&mut self, cx: &mut Context<Self>) {
        if !self.run_due {
            return;
        }
        self.run_quiet = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RUN_QUIET).await;
            this.update(cx, |this, _| {
                if this.at_prompt() {
                    this.type_run();
                }
            })
            .ok();
        }));
    }

    /// 光标不在行首：shell 画了提示符在等输入。
    pub(super) fn at_prompt(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.term.lock().grid().cursor.point.column.0 > 0)
    }

    /// 输入预设的命令、回车。
    pub(super) fn type_run(&mut self) {
        if !std::mem::take(&mut self.run_due) {
            return;
        }
        self.run_quiet = None;
        self.run_give_up = None;
        if let Some(start) = &self.run {
            // 只记是哪个预设，不记命令：命令里可能带着密码、令牌（日志会转给别人看）
            log::info!(
                "Entering commands from preset '{}' in new terminal",
                start.name
            );
            // 指定程序的标记是 Kuai 自己认程序用的，不输入
            let line = fr_core::task::shown_command(&start.command);
            self.write(format!("{line}\r").into_bytes());
            // 程序没装时 shell 只留一行「command not found」：看一会儿，认出来了在终端上面说清楚
            if let Some(word) = fr_core::task::program_word(&start.command) {
                let until = Instant::now() + MISSING_CHECK;
                self.run_check = Some((
                    word.trim_matches(['"', '\'']).to_string(),
                    start.name.clone(),
                    until,
                ));
            }
        }
    }

    /// 输入预设的命令以后有新输出：最近几行里有「找不到命令」（bash、zsh、sh、PowerShell、cmd 的说法，
    /// 中英文）并且提到了这个命令，就在终端上面提示没装、怎么装。
    pub(super) fn check_missing(&mut self, cx: &mut Context<Self>) {
        let Some((word, name, until)) = self.run_check.clone() else {
            return;
        };
        if Instant::now() > until {
            self.run_check = None;
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let lines = {
            let term = session.term.lock();
            let grid = term.grid();
            let cols = grid.columns();
            let cursor = grid.cursor.point.line.0;
            let top = (cursor - 6).max(-(grid.history_size() as i32));
            (top..=cursor)
                .map(|line| {
                    let row = &grid[GridLine(line)];
                    // 两格宽的字后面那一格是占位的空格，留着的话「无法将」这些中文说法对不上
                    (0..cols)
                        .map(|col| &row[GridColumn(col)])
                        .filter(|cell| {
                            let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
                            !cell.flags.intersects(spacer)
                        })
                        .map(|cell| cell.c)
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        if lines.iter().any(|line| not_found_line(line, &word)) {
            self.run_check = None;
            let (remote, windows) = (session.is_remote(), session.on_windows());
            let proxied = self.proxied(cx);
            log::info!("Program for preset '{name}' not found on host");
            let host = self.conn().map(|conn| conn.hello.machine.clone());
            let on = Place {
                host: host.unwrap_or_default(),
                remote,
                proxied,
            };
            self.missing = Some(missing_tool(&on, &word, &name, windows));
            // 程序没起来，这个终端只是个 shell：不再算这个预设的，不叫它的名字（原来标签页、会话页
            // 一直写着「Claude Code」），重启时也不再输入那条命令
            if let (Some(conn), Some(term)) = (self.conn(), self.term_id()) {
                let call = conn.session_drop_start(&term);
                cx.background_executor()
                    .spawn(async move {
                        if let Err(err) = call.await {
                            log::warn!("Could not remove session preset: {err:#}");
                        }
                    })
                    .detach();
            }
            self.run = None;
            cx.notify();
        }
    }

    /// 不再替用户输入预设的命令（他已经开始敲了）。还没开好的也不输入了。
    pub(super) fn cancel_run(&mut self) {
        self.run_armed = false;
        self.run_due = false;
        self.run_quiet = None;
        self.run_give_up = None;
    }

    /// 往程序的输入里写。休眠着的不写：敲了字、粘贴了（不是鼠标、焦点这些转义序列）的提示点「继续」。
    pub(super) fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if self.dormant.get() {
            if typed(&bytes) {
                self.blocked.set(true);
            }
            return;
        }
        if let (Some(session), true) = (&self.session, self.is_alive() && !self.archived) {
            session.write(bytes);
        }
    }

    /// 按了回车：开在 Kuai 进程里的终端自己从屏幕上读出这条消息记下（kuaid 里的由
    /// kuaid 记）。
    pub(super) fn record_mark(&mut self) {
        let Some(session) = self.session.as_ref().filter(|session| session.in_process()) else {
            return;
        };
        let Some((text, continued)) = scroll::message(&session.term.lock()) else {
            return;
        };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        fr_core::term_text::record(&mut self.marks, text, continued, at);
    }

    /// 用户敲进去的东西（粘贴、输入法）：先回到最底下、去掉选区，再写。
    pub(super) fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.type_in(Typed::Bytes(bytes), false, cx);
    }

    /// 写用户敲的东西（按这个终端的模式编好，见 [`Typed`]）。往回翻着、输入区固定住时画面不动（看得见
    /// 输入区里打的字），`enter`（按的是回车）才回到最底下；没固定住时和原来一样，一打字就回到最底下，
    /// 不然看不见光标。
    pub(super) fn type_in(&mut self, typed: Typed, enter: bool, cx: &mut Context<Self>) {
        let Some(bytes) = keys::encode_typed(&typed, self.mode()) else {
            return;
        };
        // 这边在往里输入：「只看」的画面把大小要过来（见 `wants_size`）
        self.size_wanted = true;
        // 用户抢先敲了：预设的命令不替他输入了
        self.cancel_run();
        // 按了键：程序里选的字多半没了（见 `copy_in_program`）
        self.program_selected = None;
        if let Some(session) = &self.session {
            let mut term = session.term.lock();
            if enter || self.scroll.fixed.get().len == 0 {
                term.scroll_display(Scroll::Bottom);
            } else {
                log::info!(
                    "Typing in scrollback, keeping viewport at offset {}",
                    term.grid().display_offset()
                );
            }
            term.selection = None;
        }
        if let Some(hook) = self.typed_hook.clone() {
            hook(&typed, cx);
        }
        self.write(bytes);
        cx.notify();
    }
}
