//! 键盘、焦点、复制粘贴、发文件进终端，以及输入法（[`EntityInputHandler`]）。

use super::*;

impl TerminalView {
    pub(super) fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.blink_hidden = false;
        self.focused = focused;
        self.focus_told = false;
        // 人把焦点放进来（点了、按了 →）：「只看」的画面把大小要过来；跟着别处的大小换上的不算
        let follow = std::mem::take(&mut self.follow);
        self.size_wanted = focused && !follow;
        if !focused && self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(&b"\x1b[O"[..]);
        }
        self.tell_focus();
        if !focused {
            self.marked = None;
            // 焦点走了：之后按 Ctrl+Shift+C 不再当成刚在程序里拖选过（程序里那块选区多半没了，转过去的
            // Ctrl+C 会清掉输入、打断程序）
            self.program_selected = None;
        }
        // 焦点进来时把大小要回来：会话页、别的电脑上的 Kuai 往里输入时可能按它们的画面改过（见
        // `claim`）。只发给 kuaid，大小没变它不动；开在 Kuai 进程里的终端没有别人改大小
        if focused
            && self.watch.is_none()
            && let Some((grid, cell)) = self.fitted
            && let Some(session) = &mut self.session
            && !session.in_process()
        {
            session.resize(grid, cell);
        }
        cx.notify();
    }

    /// 焦点在这里、程序要焦点报告（`CSI ? 1004 h`）、还没告诉它焦点进来了：告诉它（`CSI I`）。
    /// Claude Code 这类程序焦点不在时不画光标，没告诉它的话要等敲了字才画出来。刚接上时还原屏幕的
    /// 输出还没到，不知道程序要不要，焦点先进来了的等输出到了再说（每批输出处理完都来一次）。
    pub(super) fn tell_focus(&mut self) {
        if self.focused
            && !self.focus_told
            && self.is_alive()
            && self.mode().contains(TermMode::FOCUS_IN_OUT)
        {
            self.focus_told = true;
            self.write(&b"\x1b[I"[..]);
        }
    }

    /// 鼠标点了画面：焦点放到这里。焦点本来就在这里时再告诉程序一次焦点在这里：同一个终端的别的
    /// 画面（另一页、别的电脑上的 Kuai）焦点出去时说过「焦点出去了」，程序就当没人在看。
    pub(super) fn click_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 点了画面就是这边要用：「只看」的画面把大小要过来（见 `wants_size`）。不靠焦点进来的事件：
        // 窗口不在前台时界面库不发它
        self.size_wanted = true;
        match self.focus.is_focused(window) {
            true => {
                self.focus_told = false;
                self.tell_focus();
            }
            false => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let session = self.session.as_ref()?;
        let text = session.term.lock().selection_to_string()?;
        (!text.is_empty()).then_some(text)
    }

    /// Ctrl+Shift+C 时 Kuai 自己没选字，但刚在要了鼠标的程序里拖选过（opencode 这类自己画选区的）：
    /// 当 Ctrl+C 转给程序，它用 Ctrl+C 复制自己选的字（Windows 终端没选字时也是把这个键交给程序）。
    /// 拖完以后按过键、点过，或者剪贴板已经变了（程序松开时自己复制了，比如 tmux、opencode 设成
    /// 选中即复制）不转：程序那边多半已经没有选区，Ctrl+C 会清空输入框、退出程序或者打断命令。
    /// 返回转了没有。
    pub(super) fn copy_in_program(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(before) = self.program_selected.take() else {
            return false;
        };
        if self.selected_text().is_some() || self.mouse_mode(false).is_none() {
            return false;
        }
        if cx.read_from_clipboard().and_then(|item| item.text()) != before {
            log::info!("Ctrl+Shift+C: the program already copied the selection, skipping Ctrl+C");
            return false;
        }
        log::info!(
            "Ctrl+Shift+C: no Kuai selection, forwarding Ctrl+C after a selection inside the program"
        );
        self.type_in(Typed::Bytes(vec![0x03]), false, cx);
        true
    }

    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        if let Some(session) = &self.session {
            session.term.lock().selection = None;
        }
        cx.notify();
    }

    /// 粘贴。剪贴板里有文字就贴文字；没有文字、是文件（资源管理器里复制的）或者图片（截图）
    /// 就发过去，见 [`Self::send`]。
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        // 截图工具常常同时放一段文字和图片：贴的是文字，说一声图片怎么发（原来图片悄悄没了）
        let mixed = {
            let entries = item.entries();
            let has = |pick: fn(&ClipboardEntry) -> bool| entries.iter().any(pick);
            has(|e| matches!(e, ClipboardEntry::String(_)))
                && has(|e| {
                    matches!(
                        e,
                        ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_)
                    )
                })
        };
        match attach::from_clipboard(item, false, chrono::Local::now()) {
            Some(attach::Pasted::Text(text)) => {
                self.type_in(Typed::Paste(text), false, cx);
                if mixed {
                    self.flash = Some(tr("已粘贴文字。Alt+V 发送图片或文件。").into());
                }
            }
            Some(attach::Pasted::Send(files)) => self.send(files, cx),
            None => {}
        }
    }

    /// Alt+V：剪贴板里有图片（或复制的文件）就由 Kuai 发过去，和 Ctrl+V 一样贴路径（主机上的终端
    /// 先传上去），不看文字：截图工具有时连带放一段文字，这时 Ctrl+V 贴文字、Alt+V 发图；没有就照旧
    /// 交给程序。本机的终端也接：Claude Code 自己读得到剪贴板，别的程序（Codex、OpenCode）
    /// 不认 Alt+V，统一由 Kuai 发，「剪贴板中还有图片」的提示才对谁都成立。返回接了没有。
    pub(super) fn paste_image(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        match attach::from_clipboard(item, true, chrono::Local::now()) {
            Some(attach::Pasted::Send(files)) => {
                self.send(files, cx);
                true
            }
            _ => false,
        }
    }

    /// 让用户选文件，发给终端里的程序。
    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.send(paths.into_iter().map(Attachment::File).collect(), cx);
            })
            .ok();
        })
        .detach();
    }

    /// 把图片、文件发给终端里的程序：发过去的是它们的路径（每个作为一次粘贴）。本机的终端直接给
    /// 本机的路径；服务器上的、开在运行环境里看不到那个文件的，先把文件传过去，给传到的路径。
    pub(crate) fn send(&mut self, items: Vec<Attachment>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        self.flash = None;
        let refuse = if !self.is_alive() {
            Some(tr("终端未运行，无法发送。"))
        } else if self.asleep(cx) {
            Some(tr("会话已休眠，请先点击「继续」。"))
        } else if self.sending.is_some() {
            Some(tr("上一批文件仍在发送。"))
        } else {
            None
        };
        if let Some(why) = refuse {
            self.flash = Some(why.into());
            cx.notify();
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let sees = (self.board_id())
            .zip(cx.try_global::<crate::term_board::BoardHandle>())
            .map(|(id, board)| board.0.read(cx).sees(&id));
        let boxed = matches!(sees, Some(Sees::Under(_)));
        let (seen, items) = match (&sees, boxed) {
            (Some(sees), true) => sees.split(items),
            _ => (Vec::new(), items),
        };
        if items.is_empty() {
            self.paste_paths(&seen, cx);
            return cx.notify();
        }
        let (name, count) = (SharedString::from(items[0].name()), items.len());
        let task = match &session.link {
            Link::Local { .. } => self.send_local(items, cx),
            Link::Remote { local: true, .. } if !boxed => self.send_local(items, cx),
            Link::Remote { conn, .. } => {
                let conn = conn.clone();
                cx.spawn(async move |this, cx| {
                    // 图片转格式、看是不是文件夹放到后台
                    let prepared = cx
                        .background_spawn(async move { attach::uploads(items) })
                        .await;
                    let (uploads, folder) = match prepared {
                        Ok(prepared) => prepared,
                        Err(err) => {
                            this.update(cx, |this, cx| {
                                this.sending = None;
                                this.flash = Some(err.into());
                                cx.notify();
                            })
                            .ok();
                            return;
                        }
                    };
                    let mut paths = seen;
                    let mut failed: Option<SharedString> = None;
                    for (index, (name, source)) in uploads.into_iter().enumerate() {
                        let shown = SharedString::from(name.clone());
                        let begun = this.update(cx, |this, cx| {
                            if let Some(sending) = &mut this.sending {
                                (sending.name, sending.index) = (shown, index);
                                (sending.sent, sending.total) = (0, 0);
                            }
                            cx.notify();
                        });
                        if begun.is_err() {
                            return;
                        }
                        let mut stream = conn.upload(&name, source);
                        let mut path = None;
                        while let Some(item) = stream.next().await {
                            match item {
                                Ok(UploadItem::Progress { sent, total }) => {
                                    let shown = this.update(cx, |this, cx| {
                                        if let Some(sending) = &mut this.sending {
                                            (sending.sent, sending.total) = (sent, total);
                                        }
                                        cx.notify();
                                    });
                                    if shown.is_err() {
                                        return;
                                    }
                                }
                                Ok(UploadItem::Done(remote)) => path = Some(remote),
                                Err(err) => {
                                    let err = format!("{err:#}");
                                    failed = Some(tf!("{name} 上传失败：{err}", name, err).into());
                                }
                            }
                        }
                        match path {
                            Some(path) => paths.push(path),
                            None => {
                                failed.get_or_insert_with(|| {
                                    tf!("{name} 上传失败：主机连接中断", name).into()
                                });
                                break;
                            }
                        }
                    }
                    // 文件夹前面的都传上去了才说文件夹（中途有没传上去的，说的是那一个）
                    if failed.is_none()
                        && let Some(name) = folder
                    {
                        failed = Some(tf!("无法发送文件夹，请先压缩：{name}", name).into());
                    }
                    this.update(cx, |this, cx| {
                        this.sending = None;
                        // 传上去了的照样给程序，没传上去的说一声
                        this.paste_paths(&paths, cx);
                        this.flash = failed;
                        cx.notify();
                    })
                    .ok();
                })
            }
        };
        self.sending = Some(Sending {
            name,
            index: 0,
            count,
            sent: 0,
            total: 0,
            _task: task,
        });
        cx.notify();
    }

    /// 本机的路径直接给。图片要转格式、写文件，放到后台。
    fn send_local(&self, items: Vec<Attachment>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move { attach::local_paths(items) })
                .await;
            this.update(cx, |this, cx| {
                this.sending = None;
                match prepared {
                    Ok(paths) => this.paste_paths(&paths, cx),
                    Err(err) => this.flash = Some(err.into()),
                }
                cx.notify();
            })
            .ok();
        })
    }

    /// 把几个路径贴给程序。名字里有控制字符（换行这些）的不贴：怎么加引号都可能被 shell 当成别的。
    pub(super) fn paste_paths(&mut self, paths: &[String], cx: &mut Context<Self>) {
        let usable: Vec<String> = paths
            .iter()
            .filter(|path| !path.chars().any(char::is_control))
            .cloned()
            .collect();
        if usable.len() != paths.len() {
            self.flash = Some(tr("已跳过名称含控制字符的文件。").into());
            cx.notify();
        }
        let paths = usable.as_slice();
        if paths.is_empty() {
            return;
        }
        // 传的这一会儿休眠了：贴不进去，说一声，不悄悄丢掉
        if self.asleep(cx) {
            self.flash = Some(tr("会话已休眠，未粘贴文件路径。").into());
            cx.notify();
            return;
        }
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        let windows = self.session.as_ref().is_some_and(Session::on_windows);
        self.input(fr_core::keys::paste_paths(paths, bracketed, windows), cx);
    }

    /// 从外面拖文件进来。
    pub(super) fn on_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        if let Some(hook) = self.drop_hook.clone() {
            hook(paths.paths().to_vec(), window, cx);
            return;
        }
        let files = paths
            .paths()
            .iter()
            .cloned()
            .map(Attachment::File)
            .collect();
        self.send(files, cx);
    }

    pub(super) fn on_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 光标在盖着的对话里（见 `set_cover`）：它没要的键不交给程序
        if self.cover.is_some() && !self.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let mods = &keystroke.modifiers;
        let key = keystroke.key.as_str();
        // Alt+F4 留给系统关窗口
        if mods.alt && key == "f4" {
            return;
        }
        if self.flash.take().is_some() {
            cx.notify();
        }
        // 鼠标停着的链接提示：打字时收起来
        self.hide_link_tip(cx);
        // 正打着字的时候光标不闪
        self.typed_at = Instant::now();
        if std::mem::take(&mut self.blink_hidden) {
            cx.notify();
        }
        // Ctrl+加号、Ctrl+减号调字号，Ctrl+0 回到默认（和 Windows 终端一样）；不交给程序。
        // Ctrl+Shift+减号（Ctrl+_，有的程序用它撤销）照旧交给程序
        if mods.control && !mods.alt && !mods.platform && self.watch.is_none() {
            let step = match key {
                "=" | "+" => Some(1.),
                "-" if !mods.shift => Some(-1.),
                "0" if !mods.shift => Some(0.),
                _ => None,
            };
            if let Some(step) = step {
                self.zoom(step, cx);
                cx.stop_propagation();
                return;
            }
        }
        // 正在传文件时 Esc 是不传了（不交给程序）
        if key == "escape" && self.sending.take().is_some() {
            self.flash = Some(tr("已取消上传。").into());
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.is_alive() {
            // 只读的画面（归档、任务回放、程序结束了）照样能复制、Shift+翻页往回看
            let only_ctrl = mods.control && !mods.alt && !mods.platform;
            if only_ctrl && key == "c" && (mods.shift || self.selected_text().is_some()) {
                self.copy(cx);
                cx.stop_propagation();
                return;
            }
            if mods.shift && !mods.control && !mods.alt && matches!(key, "pageup" | "pagedown") {
                if let Some(session) = &self.session {
                    session.term.lock().scroll_display(match key {
                        "pageup" => Scroll::PageUp,
                        _ => Scroll::PageDown,
                    });
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            // 正在连的时候按回车不管；连接断了是重新接上，别的是重新开
            if key == "enter" && self.connecting.is_none() && self.watch.is_none() && !self.embedded
            {
                // 进程结束了按 Enter 是重新启动：从预设开的再输入一遍；连接断了只是重新接上，不再输入
                if self.exited.is_some() {
                    self.run_armed = self.run.is_some();
                }
                self.reopen(cx);
                cx.stop_propagation();
            } else if self.exited.is_none()
                && !self.lost
                && (keystroke.key_char.is_some() || matches!(key, "enter" | "backspace"))
            {
                // 还在开：用户先打了字（这时打的进不去），预设的命令也不替他输入了。快捷键不算
                self.cancel_run();
            }
            return;
        }
        let only_ctrl = mods.control && !mods.alt && !mods.platform;
        // 复制：Ctrl+Shift+C；选着字的时候 Ctrl+C 也是复制（没选字时是中断程序）。Kuai 没选字、刚在
        // 要了鼠标的程序里拖选过时 Ctrl+Shift+C 交给程序复制（见 `copy_in_program`）
        if only_ctrl && key == "c" && (mods.shift || self.selected_text().is_some()) {
            if !(mods.shift && self.copy_in_program(cx)) {
                self.copy(cx);
            }
            cx.stop_propagation();
            return;
        }
        // 粘贴：Ctrl+V、Ctrl+Shift+V、Shift+Insert。设置里让 Ctrl+V 交给程序时只剩后两个，
        // Ctrl+V 照普通的键发给程序
        let shift_insert = key == "insert" && mods.shift && !mods.control && !mods.alt;
        let ctrl_v_pastes = mods.shift || !prefs::get(cx).ctrl_v_to_program;
        if (only_ctrl && key == "v" && ctrl_v_pastes) || shift_insert {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        // Alt+V：发剪贴板里的图片、文件（见 `paste_image`）
        let only_alt = mods.alt && !mods.control && !mods.shift && !mods.platform;
        if only_alt && key == "v" && self.paste_image(cx) {
            cx.stop_propagation();
            return;
        }
        // Shift+翻页：翻看前面的输出
        if mods.shift && !mods.control && !mods.alt && matches!(key, "pageup" | "pagedown") {
            if let Some(session) = &self.session {
                session.term.lock().scroll_display(if key == "pageup" {
                    Scroll::PageUp
                } else {
                    Scroll::PageDown
                });
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let app_cursor = self.mode().contains(TermMode::APP_CURSOR);
        if keys::encode(keystroke, app_cursor).is_some() {
            // 只是一个回车（不是 Shift、Alt 加回车那种换行）：发出去一条消息
            let enter = key == "enter" && !mods.modified();
            if enter {
                self.record_mark();
            }
            self.type_in(Typed::Key(keystroke.clone()), enter, cx);
            cx.stop_propagation();
        }
    }
}

impl Sending {
    /// 传到哪了。
    pub(super) fn notice(&self) -> SharedString {
        let name = &self.name;
        let progress = match self.total {
            0 => String::new(),
            total => tf!(
                "：{sent} / {total}",
                sent = fr_ui::text::human_size(self.sent),
                total = fr_ui::text::human_size(total)
            ),
        };
        if self.count > 1 {
            let (index, count) = (self.index + 1, self.count);
            tf!(
                "正在上传 {index}/{count} · {name}{progress}。按 Esc 取消。",
                index,
                count,
                name,
                progress
            )
            .into()
        } else {
            tf!("正在上传 {name}{progress}。按 Esc 取消。", name, progress).into()
        }
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|marked| 0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    /// 打出来的字、输入法上屏的字。
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() && self.is_alive() {
            self.input(text.as_bytes().to_vec(), cx);
        }
        cx.notify();
    }

    /// 输入法正在组字：先画在光标那里，不发给程序。
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        // 往回翻着时开始组字：和打字一样（见 `type_bytes`），输入区没固定住时先回到最底下，光标（组的
        // 字画在那里、候选框跟着它）才看得见；固定住时光标就在底下固定的那几行里，画面不动
        if self.marked.is_some()
            && self.scroll.fixed.get().len == 0
            && let Some(session) = &self.session
        {
            session.term.lock().scroll_display(Scroll::Bottom);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.geometry.get().cursor
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
