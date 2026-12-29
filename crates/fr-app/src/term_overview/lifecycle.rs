//! 打开、接回、结束、重启、关掉会话；里面还在输出的终端先问一句。

use super::*;

impl TermOverview {
    /// 开（或者重新开）这个位置上的终端，显示它，焦点进去。都是点了以后过一会儿才到这里：这时右边正写着
    /// 新建会话页的不换走，照样开，左栏里多一行。
    pub(super) fn open(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_split(cx);
        // 它那一层收着的话展开：新开的会话要在左栏里看得见
        self.unfold(&slot.entry, cx);
        self.repo = Some(slot.entry.clone());
        self.cursor = Cursor::Term;
        self.shown = Some(slot.clone());
        self.opening = Some(slot.clone());
        let writing = self.writing(cx);
        if self.visible {
            self.open_view(slot, !writing, window, cx);
        }
        if !writing {
            self.leave_aside(cx);
        }
        cx.notify();
    }

    /// 建一个正经接着的画面：kuaid 里没有这个名字的终端就开一个。`focus`：右边就显示它，焦点进去。
    pub(super) fn open_view(
        &mut self,
        slot: TermSlot,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (entry, app, number) = (slot.entry.clone(), self.app.clone(), slot.number);
        // 新建、重启的：新开出来的 shell 里替用户输入预设的命令，起的名字带过去。接上已有的会话的
        // 照 kuaid 记着的预设（重启时再输入）
        let fresh = match self.fresh.iter().position(|(at, ..)| *at == slot) {
            Some(at) => Some(self.fresh.remove(at)),
            None => None,
        };
        if let Some((_, Some(start), _)) = &fresh {
            self.draw_veil(&slot, start, cx);
            if start.term {
                self.as_term.push(slot.clone());
            }
        }
        let listed = match &fresh {
            Some(_) => None,
            None => self.find(&slot, cx).and_then(|row| row.start),
        };
        // 要开在仓库里的哪个目录（只在新开时有）
        let dir = match self.start_dirs.iter().position(|(at, _)| *at == slot) {
            Some(at) => self.start_dirs.remove(at).1,
            None => String::new(),
        };
        // 第一句话只在新开的那一次交给 kuaid（重连、重启时不再带）
        let first = match self.first_runs.iter().position(|(at, _)| *at == slot) {
            Some(at) => Some(self.first_runs.remove(at).1),
            None => None,
        };
        let first = std::cell::Cell::new(first);
        // 新建的工作树同样只在新开的那一次交给 kuaid
        let tree = match self.new_trees.iter().position(|(at, _)| *at == slot) {
            Some(at) => Some(self.new_trees.remove(at).1),
            None => None,
        };
        let tree = std::cell::Cell::new(tree);
        let archive = match self.continued.iter().position(|(at, _)| *at == slot) {
            Some(at) => Some(self.continued.remove(at).1),
            None => None,
        };
        let archive = std::cell::Cell::new(archive);
        let machine = fr_ui::machines::machine_of(&slot.entry).to_string();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(
                move |cx| {
                    let mut launch =
                        fr_term::terminal::terminal_launch(&entry, &app, number, &dir, cx)?;
                    // 退回到开在 Kuai 进程里的终端跟着画面走，这一页换一个终端它就结束了：不退
                    launch.fallback = None;
                    launch.first = first.take();
                    launch.archive = archive.take();
                    match tree.take() {
                        Some(Tree::New(new)) => launch.worktree = Some(new),
                        Some(Tree::Again(made)) => launch.made = Some(made),
                        None => {}
                    }
                    Ok(launch)
                },
                window,
                cx,
            );
            view.set_machine(machine);
            view.banner_outside();
            match fresh {
                Some((_, start, name)) => view.run_on_start(start, name),
                None => view.set_start(listed),
            }
            view
        });
        match focus {
            true => view.focus_handle(cx).focus(window, cx),
            // 右边画着别的，等不到它画出来
            false => view.update(cx, |view, cx| view.start_hidden(cx)),
        }
        let events = self.link_view(&view, &slot.entry, cx);
        let peek = Peek {
            slot,
            id: None,
            view,
            owned: true,
            _events: events,
        };
        self.set_peek(Some(peek), cx);
    }

    /// 结束、重启前先问一句：里面还在输出、或者除了 shell 还有程序在跑的（见 [`fr_term::term_end`]）。
    pub(super) fn ask_first(
        &mut self,
        slot: &TermSlot,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.find(slot, cx) else {
            return;
        };
        // 问的就是这个会话：问的这一会儿这个位置上换成了别的，不能做到别的身上
        let id = row.id.clone();
        let ending = fr_term::term_end::Ending {
            conn: self.board.read(cx).conn(&row.id.machine),
            repo: self.app.read(cx).repo_name(&row.entry),
            name: fr_term::term_look::term_name(&row, cx),
            row: Some(row),
            term: None,
            exited: false,
            restart,
        };
        let slot = slot.clone();
        fr_term::term_end::ask_first(
            self,
            ending,
            window,
            cx,
            move |this, window, cx| match restart {
                true => this.restart_now(&slot, &id, window, cx),
                false => this.end_now(&slot, &id, window, cx),
            },
        );
    }

    /// 结束一个终端。里面还在输出的先问。
    pub(super) fn end(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_first(slot, false, window, cx);
    }

    /// 结束一个终端里的程序，重新开一个，并显示它。里面还在输出的先问。
    pub(super) fn restart(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_first(slot, true, window, cx);
    }

    /// 请 kuaid 结束这个终端。列表里还有它的那一小会儿当它不在了。没连着那台电脑是 None。
    pub(super) fn close(
        &mut self,
        row: &Row,
        archive: bool,
        cx: &mut Context<Self>,
    ) -> Option<terminal::Closing> {
        let conn = self.board.read(cx).conn(&row.id.machine)?;
        let name = if row.named { row.label.as_ref() } else { "" };
        let closing = match archive {
            // 起过的名字一起存下；没起过的由 kuaid 记程序的标题
            true => {
                let call = conn.term_archive(&row.id.term, name);
                futures::FutureExt::boxed(async move { call.await.map(|_| ()) })
            }
            false => conn.term_close(&row.id.term),
        };
        self.ending.push(row.id.clone());
        Some(closing)
    }

    /// 确认以后这个位置上已经换成了别的终端（原来那个结束了，别处又开了一个）：不做，说一声。
    /// 返回换没换。
    pub(super) fn changed(
        row: Option<&Row>,
        id: &TermId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let changed = row.is_some_and(|row| row.id != *id);
        if changed {
            let text = tr("终端已变化，操作已取消。");
            window.push_notification(Notification::warning(text), cx);
        }
        changed
    }

    /// 结束、重启失败了：说一声。
    pub(super) fn failed(restart: bool, err: &str, window: &mut Window, cx: &mut App) {
        let text = match restart {
            true => tf!("终端重启失败：{err}", err),
            false => tf!("结束终端失败：{err}", err),
        };
        window.push_notification(fr_ui::failure::from_text(&text), cx);
    }

    pub(super) fn end_now(
        &mut self,
        slot: &TermSlot,
        id: &TermId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_term(slot, id, false, window, cx);
    }

    /// 结束一个终端（`archive` 时先请 kuaid 存下，见 [`archive`]），显示的是它就换到旁边那个；仓库里
    /// 没有旁边的了就换到别的仓库的。
    pub(super) fn finish_term(
        &mut self,
        slot: &TermSlot,
        id: &TermId,
        archive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.hub(cx);
        // 问的这一会儿它自己没了：不用再结束
        let Some(row) = row_in(&hub, slot).cloned() else {
            return;
        };
        if Self::changed(Some(&row), id, window, cx) {
            return;
        }
        // 显示的是它：换到同一个仓库里旁边那个（按左栏的顺序）
        let next = (self.shown.as_ref() == Some(slot)).then(|| {
            let (_, rows) = repo_in(&hub, &slot.entry)?;
            let pins = &self.app.read(cx).settings.term_hub;
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            let rows: Vec<Row> = pinned.into_iter().chain(own).collect();
            let at = rows.iter().position(|other| other.number == slot.number)?;
            let beside = rows
                .get(at + 1)
                .or(at.checked_sub(1).and_then(|at| rows.get(at)));
            beside.map(Row::slot)
        });
        let Some(closing) = self.close(&row, archive, cx) else {
            return Self::failed(false, tr("未连接"), window, cx);
        };
        if let Some(next) = next {
            self.shown = next;
            // 它是仓库里最后一个：换到别的仓库的会话（这时列表里已经不算它）
            if self.shown.is_none() {
                let hub = self.hub(cx);
                self.show_elsewhere(&hub);
            }
        }
        if self.opening.as_ref() == Some(slot) {
            self.opening = None;
        }
        if self.peek.as_ref().is_some_and(|peek| peek.slot == *slot) {
            self.peek = None;
            self.focus.focus(window, cx);
        }
        if self.chat.as_ref().is_some_and(|chat| chat.slot == *slot) {
            self.chat = None;
            self.focus.focus(window, cx);
        }
        // 固定着的：不用等列表推过来再取消
        let pinned = self.pinned_term(slot, cx);
        if pinned {
            self.toggle_pin_term(slot, cx);
        }
        // 拖动排过它的位置：也马上去掉。下一个新开的终端会用回这个编号（见 `free_number`），不该
        // 排到它这里
        let ranked = self.forget_rank(slot, cx);
        // 没结束掉（连接断了）：不再藏着它，固定、位置也还回去，说一声。原来只记日志，终端在主机上
        // 接着跑，这一页却一直不列它
        // 为它新建的工作树：结束、归档以后看要不要问删不删（删了的「继续」时照分支建回来）
        let made = row.made.clone();
        let (id, slot) = (row.id, slot.clone());
        cx.spawn_in(window, async move |this, cx| {
            let err = match closing.await {
                Ok(()) => {
                    if let Some(made) = made {
                        this.update_in(cx, |this, window, cx| {
                            this.after_session(&id.machine, &id.term, made, window, cx)
                        })
                        .ok();
                    }
                    return;
                }
                Err(err) => err,
            };
            this.update_in(cx, |this, window, cx| {
                this.ending.retain(|other| *other != id);
                if pinned && !this.pinned_term(&slot, cx) {
                    this.toggle_pin_term(&slot, cx);
                }
                if let Some(at) = ranked {
                    this.app.update(cx, |app, cx| {
                        app.edit_term_hub(cx, |hub| {
                            if !hub.order.contains(&slot) {
                                hub.order.insert(at.min(hub.order.len()), slot.clone());
                            }
                        })
                    });
                }
                match archive {
                    true => {
                        let text = tf!("归档失败：{err}", err = format!("{err:#}"));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                    }
                    false => Self::failed(false, &format!("{err:#}"), window, cx),
                }
                this.sync(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.sync(window, cx);
        cx.notify();
    }

    pub(super) fn restart_now(
        &mut self,
        slot: &TermSlot,
        id: &TermId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self.find(slot, cx);
        if Self::changed(row.as_ref(), id, window, cx) {
            return;
        }
        self.leave_aside(cx);
        // 从预设开的：重启以后新开的再输入一遍；起的名字跟到新开的上
        let fresh = row.as_ref().map(|row| {
            let name = match row.named {
                true => row.label.to_string(),
                false => String::new(),
            };
            (slot.clone(), row.start.clone(), name)
        });
        // 重开在原来的目录：为它新建的工作树接着用（删了的由 kuaid 照分支建回来），别的照 kuaid
        // 报的启动目录（仓库外已有的工作树给完整路径），不退回仓库根
        let place = row.as_ref().map(|row| match row.made.clone() {
            Some(made) => (made.path.clone(), Some(Tree::Again(made))),
            None => (archive::launch_dir(&slot.entry.path, &row.cwd), None),
        });
        // 问的这一会儿它自己没了（结束以后被清掉了）：不用关，直接在这个位置上开一个新的
        let closing = match &row {
            Some(row) => match self.close(row, false, cx) {
                Some(closing) => Some(closing),
                None => return Self::failed(true, tr("未连接"), window, cx),
            },
            None => None,
        };
        // 先不显示画面：原来那个正在结束，等它结束了再开，不然接上的还是它
        self.repo = Some(slot.entry.clone());
        self.shown = Some(slot.clone());
        self.opening = Some(slot.clone());
        self.peek = None;
        self.focus.focus(window, cx);
        let slot = slot.clone();
        let Some(closing) = closing else {
            self.reopen(slot, fresh, place, window, cx);
            return;
        };
        let id = id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let closed = closing.await;
            this.update_in(cx, |this, window, cx| {
                // 等的这一会儿换到了别的会话上：重启照样做完（原来的已经结束了），开出来以后切回它
                let waiting = this.opening.as_ref() == Some(&slot);
                match closed {
                    Ok(()) if !on_machine(&this.host, &slot.entry) => {
                        let host = crate::workspace::scope::host_of(&slot.entry);
                        this.host_moved(&host, None, Vec::new(), window, cx);
                    }
                    Ok(()) => this.reopen(slot, fresh, place, window, cx),
                    // 没结束掉：它还在，不开新的（按名字开接上的还是它），说一声
                    Err(err) => {
                        this.ending.retain(|other| *other != id);
                        if waiting {
                            this.opening = None;
                        }
                        Self::failed(true, &format!("{err:#}"), window, cx);
                        this.sync(window, cx);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 重启：原来的结束以后，在同一个位置上开新的（`fresh`：再输入一遍的预设和名字，`place`：开在
    /// 哪个目录、哪个工作树），并显示它。
    pub(super) fn reopen(
        &mut self,
        slot: TermSlot,
        fresh: Option<(TermSlot, Option<presets::Start>, String)>,
        place: Option<(String, Option<Tree>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fresh.extend(fresh);
        if let Some((dir, tree)) = place {
            if !dir.is_empty() {
                self.start_dirs.push((slot.clone(), dir));
            }
            if let Some(tree) = tree {
                self.new_trees.push((slot.clone(), tree));
            }
        }
        self.open(slot, window, cx);
    }

    /// 给一个终端选图片、文件发进去，并显示它。
    pub(super) fn attach(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.select_term(slot.clone(), window, cx);
        // 并排着：发给右键点的那一格，不是单个画面
        if let Some(split) = &self.split {
            let cell = split.cells.iter().find(|cell| cell.slot == *slot);
            if let Some(peek) = cell.and_then(|cell| cell.peek.as_ref()) {
                peek.view.update(cx, |view, cx| view.pick_files(cx));
            }
            return;
        }
        // 对话会话：附到对话页的输入框里，和消息一起发
        if let Some(chat) = self.chat.as_ref().filter(|chat| chat.slot == *slot) {
            chat.view.update(cx, |chat, cx| chat.pick_files(cx));
            return;
        }
        if let Some(peek) = self.peek.as_ref().filter(|peek| peek.slot == *slot) {
            peek.view.update(cx, |view, cx| view.pick_files(cx));
        }
    }
}
