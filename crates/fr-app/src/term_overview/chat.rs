//! 对话（见 `chat/`）：终端显示成对话页、转交、新建对话。

use super::*;
use fr_core::program::Program;
use fr_front::pick::AiNow;

/// 当终端看着这么久的，连上对话也不自己换过去
const STAY: Duration = Duration::from_secs(3);
/// 正在开的一个对话（见 [`TermOverview::begun`]）。
pub(crate) struct Begun {
    agent: Program,
    repo: Option<RepoEntry>,
    text: String,
    /// 附的图
    shots: Vec<fr_chat::chat::attach::Shot>,
    /// 开它时右边显示着哪个会话
    from: Option<TermSlot>,
}

/// 新开的会话过了这么久里面还没有程序，就是没起来
const EMPTY: Duration = Duration::from_secs(5);

/// 这一行连着 AI 程序的对话：正跑着的，或者休眠着、存下的画面和对话能切换着看的。
fn has_talk(row: &Row) -> bool {
    let saved = row.slept.as_ref().is_some_and(|slept| slept.switches());
    (row.talk.is_some() || saved) && row.online
}

impl TermOverview {
    /// 右边要把终端 `row` 显示成对话：对话页已经接着它就留着，不然建一个。
    pub(super) fn ensure_chat(
        &mut self,
        row: &Row,
        conn: Arc<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = &mut self.chat
            && chat.id == row.id
        {
            chat.slot = row.slot();
            if std::mem::take(&mut self.chat_focus) {
                chat.view.focus_handle(cx).focus(window, cx);
            }
            return;
        }
        let focus = std::mem::take(&mut self.chat_focus);
        self.make_chat(
            row.slot(),
            row.id.clone(),
            row.entry.clone(),
            conn,
            focus,
            window,
            cx,
        );
    }

    /// 终端 `id` 选的是看对话：切过的照切的，没切过的从「新建对话」开的（`chat_first`）是对话，别的照
    /// 设置；正当终端看着的不换。休眠、归档不改变它（归档的 `id` 是 `archive:` 加编号）。
    pub(crate) fn wants_talk(&self, id: &TermId, chat_first: bool, cx: &App) -> bool {
        let default = self.app.read(cx).settings.session_show;
        self.talk_show.get(id).copied().unwrap_or_else(|| {
            (chat_first || default == fr_ui::settings::SessionShow::Chat) && !self.stays(id)
        })
    }

    /// 右边一直当终端看着 `id`：正看着、用着的时候界面不自己换。要看对话点顶栏的按钮；去看了别的再回来，照选的来。
    fn stays(&self, id: &TermId) -> bool {
        (self.plain.as_ref()).is_some_and(|(own, since)| own == id && since.elapsed() >= STAY)
    }

    /// 从预设的菜单里开的 `start`，照设置要显示成对话：直接开成对话，不先开终端再换。自己写的命令、开不成对话的
    /// 是 None。`dir`：开在仓库里的哪个目录。
    pub(super) fn as_talk(
        &self,
        entry: &RepoEntry,
        dir: &str,
        start: &presets::Start,
        cx: &App,
    ) -> Option<crate::session_new::ChatBegin> {
        let show = self.app.read(cx).settings.session_show;
        if show != fr_ui::settings::SessionShow::Chat || !dir.is_empty() {
            return None;
        }
        let machine = machine_of(entry);
        let preset = (presets::all(machine, cx).into_iter())
            .find(|preset| presets::Start::of(preset) == *start)?;
        Some(crate::session_new::ChatBegin {
            agent: preset.chat_program(&presets::machine_id(machine, cx))?,
            command: preset.chat_command(),
            runner: preset.chat_runner(),
            model: String::new(),
            effort: String::new(),
            tier: String::new(),
            mode: String::new(),
            text: String::new(),
        })
    }

    /// 正在开的对话，还停在开它时的那一页（去看别的了就不挡着）。
    pub(super) fn begun(&self) -> Option<&Begun> {
        (self.begun.as_ref()).filter(|begun| begun.from == self.shown && self.composer.is_none())
    }

    /// 正在开的对话：主机回话以前先摆出对话页，写的第一句话已经在上面。
    pub(super) fn render_begun(&self, begun: &Begun, cx: &App) -> AnyElement {
        let own =
            (begun.repo.as_ref()).filter(|entry| !fr_core::protocol::is_session_dir(&entry.path));
        let repo: SharedString = match own {
            Some(entry) => self.app.read(cx).repo_name(entry),
            None => tr("临时会话").into(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .h(px(HEAD_HEIGHT))
                    .flex_none()
                    .items_baseline()
                    .gap(px(10.))
                    .pl(px(24.))
                    .pt(px(12.))
                    .child(
                        div()
                            .text_size(ui::text_px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(begun.agent.label()),
                    )
                    .child(
                        div()
                            .text_size(ui::text_px(12.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(repo),
                    ),
            )
            .child(fr_chat::chat::opening::page(
                begun.agent,
                &begun.text,
                &begun.shots,
                cx,
            ))
            .into_any_element()
    }

    /// 在 `slot` 新开了 `start`，要显示成对话的：连上以前先不露出终端。程序一起来就问的（信不信任这个目录）不会
    /// 先在终端里闪一下，再变成对话里的卡片。
    pub(super) fn draw_veil(
        &mut self,
        slot: &TermSlot,
        start: &presets::Start,
        cx: &mut Context<Self>,
    ) {
        let default = self.app.read(cx).settings.session_show;
        let chat = start.chat || default == fr_ui::settings::SessionShow::Chat && !start.term;
        let talks = Program::of_command(&start.command).is_some_and(Program::talks);
        self.veil = (chat && talks).then(|| (slot.clone(), Instant::now()));
        if self.veil.is_none() {
            return;
        }
        // 到时候没连上的照实显示终端
        for wait in [EMPTY, super::archive::RAISE] {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
    }

    /// 右边的会话刚开、还没连上对话：遮着终端。`row` 是它在列表里的那一行。
    pub(super) fn veiled(&self, row: Option<&Row>) -> bool {
        let Some((slot, at)) = &self.veil else {
            return false;
        };
        // 程序没起来（没装、命令写错）：终端里写着原因
        let failed = at.elapsed() >= EMPTY
            && row.is_some_and(|row| {
                !row.alive || row.programs.as_ref().is_some_and(|all| all.is_empty())
            });
        self.shown.as_ref() == Some(slot)
            && at.elapsed() < super::archive::RAISE
            && !failed
            && row.is_none_or(|row| row.online && row.talk.is_none())
    }

    /// 右边把 `row` 显示成终端。刚才是对话的（断线、常驻进程重启）、休眠着的（盖着对话）恢复以后照旧是对话。
    pub(super) fn mark_plain(&mut self, row: &Row) {
        if self.veiled(Some(row)) || (self.plain.as_ref()).is_some_and(|(id, _)| *id == row.id) {
            return;
        }
        if row.slept.is_some() {
            self.talked = Some(row.id.clone());
        }
        self.talked.take_if(|id| *id != row.id);
        let plain = self.talked.is_none();
        self.plain = plain.then(|| (row.id.clone(), Instant::now()));
    }

    /// 这个终端现在显示成对话页：里面的 AI 程序连着对话、没休眠（休眠的另盖只读的对话，见 `cover`），
    /// 选的是对话。
    pub(crate) fn shows_talk(&self, row: &Row, cx: &App) -> bool {
        row.talk.is_some() && row.online && self.wants_talk(&row.id, row.chat_first, cx)
    }

    /// 顶栏的切换：这个终端在终端和对话之间换。换到对话光标进输入框，换回终端光标进终端。
    pub(super) fn toggle_talk(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let chat = !self.wants_talk(&row.id, row.chat_first, cx);
        self.talk_show.insert(row.id.clone(), chat);
        // 马上照新选的建、撤对话页（不等下一次列表变化）；切到对话时光标进它的输入框
        self.chat_focus = chat;
        self.sync(window, cx);
        if !chat && let Some(peek) = &self.peek {
            peek.view.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// 对话页里点了「切换到终端」。
    fn show_terminal(&mut self, id: &TermId, window: &mut Window, cx: &mut Context<Self>) {
        self.talk_show.insert(id.clone(), false);
        self.sync(window, cx);
        if let Some(peek) = &self.peek {
            peek.view.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// 顶栏上「对话、终端」两格，点没选中的那格换过去。连着对话的终端才有；休眠着、存下的画面和对话能
    /// 切换着看的也有。
    pub(super) fn talk_button(&self, row: &Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !has_talk(row) {
            return None;
        }
        let chat = self.wants_talk(&row.id, row.chat_first, cx);
        let one = |talk: bool, label: &'static str, cx: &mut Context<Self>| {
            let (on, row) = (chat == talk, row.clone());
            let id = if on { "hub-talk-on" } else { "hub-talk" };
            (ui::seg(id, label, on, cx).test_support().aria_label(label)).when(!on, |seg| {
                seg.on_click(
                    cx.listener(move |this, _, window, cx| this.toggle_talk(&row, window, cx)),
                )
            })
        };
        let segs = ui::segs(cx)
            .child(one(true, trc("会话", "对话"), cx))
            .child(one(false, tr("终端"), cx));
        Some(segs.into_any_element())
    }

    /// 建对话页（`focus`：建好以后光标进它的输入框）。点了回复里仓库中的文件：到文件页打开。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn make_chat(
        &mut self,
        slot: TermSlot,
        id: TermId,
        entry: RepoEntry,
        conn: Arc<Connection>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, host) = (self.app.clone(), self.host.clone());
        let view = cx.new(|cx| {
            let mut view = ChatView::new(conn, id.clone(), entry.clone(), false, window, cx);
            view.hands_off(move |cx| {
                crate::session_new::kept_talks(&app.read(cx).host_view(&host).form)
            });
            view
        });
        let from = id.clone();
        let events = cx.subscribe_in(
            &view,
            window,
            move |this, view, event: &ChatEvent, window, cx| match event {
                ChatEvent::Resume { query } => this.open_past(view, query, window, cx),
                ChatEvent::OpenFile { path, at, dir } => cx.emit(Go::File {
                    entry: entry.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                }),
                ChatEvent::HandOff { preset, picks } => {
                    let to = (preset.clone(), picks.clone());
                    this.hand_off(from.clone(), entry.clone(), to, window, cx)
                }
                ChatEvent::ShowTerminal => this.show_terminal(&from, window, cx),
                ChatEvent::OpenNumber { number } => cx.emit(Go::Number {
                    from: from.machine.clone(),
                    number: number.clone(),
                }),
                ChatEvent::SwapProvider { program } => cx.emit(Go::Provider {
                    program: program.clone(),
                }),
            },
        );
        if focus {
            view.focus_handle(cx).focus(window, cx);
        }
        self.plain = None;
        self.talked = Some(id.clone());
        self.chat = Some(AgentChat {
            slot,
            id,
            view,
            _events: events,
        });
    }

    /// 转交（[`fr_chat::chat::handoff`]）：在 `entry` 里用预设 `preset` 开新的对话会话，带上 `from` 的
    /// 对话（kuaid 结束 `from` 的程序）。`picks` 是选好的模型、思考深度、速度，没选的照新建会话页给这个预设
    /// 记下的。开好了显示新会话。
    pub(super) fn hand_off(
        &mut self,
        from: TermId,
        entry: RepoEntry,
        (preset, picks): (String, Option<AiNow>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.board.read(cx).conn(&from.machine) else {
            let host = self.app.read(cx).machine_name(&from.machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        let Some(preset) = presets::all(&from.machine, cx)
            .into_iter()
            .find(|p| p.id == preset)
        else {
            return;
        };
        let Some(agent) = preset.chat_program(&presets::machine_id(&from.machine, cx)) else {
            return;
        };
        let form = self.app.read(cx).host_view(&self.host).form;
        let AiNow {
            model,
            effort,
            tier,
            ..
        } = picks.unwrap_or_else(|| {
            let mut kept = crate::session_new::kept_talks(&form).0;
            kept.remove(&preset.id).unwrap_or_default()
        });
        let mode = form.chat_modes.get(&preset.id).cloned().unwrap_or_default();
        log::info!(
            "Sessions: handing off {} to preset {}",
            from.term,
            preset.id
        );
        self.close_composer(cx);
        let (machine, host) = (from.machine.clone(), self.host.clone());
        self.begun = Some(Begun {
            agent,
            repo: Some(entry.clone()),
            text: String::new(),
            shots: Vec::new(),
            from: self.shown.clone(),
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let opened: Result<(u32, String), String> = async {
                let number = archive::free_slot(&this, &conn, &entry, cx).await?;
                let open = fr_core::agent::Open {
                    agent,
                    command: preset.chat_command(),
                    key: terminal::session_key(&entry.path, number),
                    cwd: entry.path.clone(),
                    model,
                    effort,
                    tier,
                    mode,
                    runner: preset.chat_runner(),
                    from: from.term.clone(),
                    ..Default::default()
                };
                let opened = conn
                    .agent_open(&open)
                    .await
                    .map_err(|err| format!("{err:#}"))?;
                Ok((number, opened.id))
            }
            .await;
            this.update_in(cx, |this, window, cx| match opened {
                Ok((number, term)) => {
                    let slot = TermSlot { entry, number };
                    let id = TermId { machine, term };
                    this.begun = None;
                    if this.host != host {
                        let (kind, text) = (NotificationType::Info, tr("转交已完成"));
                        let go = Go::Session(id);
                        return this.note_go("handoff-go", kind, text.into(), go, window, cx);
                    }
                    this.show_agent(slot, id, conn, window, cx);
                }
                Err(err) => {
                    this.begun = None;
                    cx.notify();
                    let text = tf!("转交失败：{err}", err);
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 能不能转交：连着对话的会话都能，和显示成终端还是对话无关；主机要认得转交。
    pub(super) fn can_hand_off(&self, row: &Row, cx: &App) -> bool {
        has_talk(row)
            && (self.board.read(cx).conn(&row.id.machine))
                .is_some_and(|conn| conn.can(fr_core::protocol::CAP_HANDOFF))
    }

    /// 「转交」的菜单（顶栏的按钮、右键菜单里的那一项）：选了预设就把 `row` 转交给它。
    pub(super) fn handoff_menu(
        view: WeakEntity<Self>,
        row: &Row,
        cx: &App,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let choices = fr_chat::chat::handoff::choices(&row.id.machine, cx);
        let (from, entry) = (row.id.clone(), row.entry.clone());
        let pick: fr_chat::chat::handoff::Pick = Rc::new(move |preset, window, cx| {
            let (from, entry) = (from.clone(), entry.clone());
            view.update(cx, |this, cx| {
                this.hand_off(from, entry, (preset, None), window, cx)
            })
            .ok();
        });
        move |menu, _, cx| fr_chat::chat::handoff::menu(menu, &choices, pick.clone(), cx)
    }

    /// 顶栏的「转交」。
    pub(super) fn handoff_button(&self, row: &Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.can_hand_off(row, cx) {
            return None;
        }
        let view = cx.entity().downgrade();
        Some(
            Button::new("hub-handoff")
                .ghost()
                .small()
                .h(px(28.))
                .rounded(px(8.))
                .icon(ui::icon(IconName::ArrowLeftRight))
                .label(tr("转交"))
                .dropdown_menu_with_anchor(Anchor::TopRight, Self::handoff_menu(view, row, cx))
                .into_any_element(),
        )
    }

    /// 新开的对话会话（`chat.open` 回来了）：显示它，光标进输入框。右边正写着新建会话页的不换走，左栏里多
    /// 一行。
    pub(super) fn show_agent(
        &mut self,
        slot: TermSlot,
        id: TermId,
        conn: Arc<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let begun = self.begun.take();
        self.unfold(&slot.entry, cx);
        if self.writing(cx) {
            return cx.notify();
        }
        self.leave_split(cx);
        self.repo = Some(slot.entry.clone());
        self.cursor = Cursor::Term;
        self.shown = Some(slot.clone());
        self.opening = Some(slot.clone());
        self.set_peek(None, cx);
        let entry = slot.entry.clone();
        self.make_chat(slot, id, entry, conn, true, window, cx);
        if let (Some(begun), Some(chat)) = (begun, &self.chat) {
            (chat.view).update(cx, |view, cx| {
                view.opened(begun.agent, &begun.text, begun.shots, cx)
            });
        }
        self.leave_aside(cx);
        cx.notify();
    }

    /// 新建会话页选了对话：在仓库里（不选仓库的开在主机的临时目录里）开一个对话会话，写的第一句话
    /// 和附的图片、文件一起交给程序。
    pub(super) fn new_agent(
        &mut self,
        repo: Option<RepoEntry>,
        begin: crate::session_new::ChatBegin,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        place: crate::session_new::Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match &repo {
            Some(entry) => machine_of(entry).to_string(),
            None => self.host.clone(),
        };
        let connecting = self.app.update(cx, |app, cx| match host.as_str() {
            fr_ui::machines::LOCAL => Some(app.connect_local(cx)),
            host if app.knows_server(host) => Some(app.connect(host, cx)),
            _ => None,
        });
        let Some(connecting) = connecting else {
            let err = tr("未找到主机设置").to_string();
            return self.agent_failed(repo, begin.text, drafts, err, window, cx);
        };
        let window_host = self.host.clone();
        self.leave_split(cx);
        self.begun = Some(Begun {
            agent: begin.agent,
            repo: repo.clone(),
            text: begin.text.clone(),
            shots: fr_chat::chat::attach::shots(&drafts),
            from: self.shown.clone(),
        });
        cx.notify();
        // 开在本机的：终端用设置里选的 shell（和手动开的终端一样）
        let shell = fr_ui::shell::local_shell_command(&self.app, cx);
        cx.spawn_in(window, async move |this, cx| {
            let opened: Result<(TermSlot, TermId, Arc<Connection>), String> = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                // 不选仓库：请主机建一个临时目录（目录照主机报的写，见 `new_bare_first`）
                let entry = match repo.clone() {
                    Some(entry) => entry,
                    None => {
                        let ask = fr_core::tasks::SessionDirAsk {
                            command: begin.command.clone(),
                        };
                        let dir = conn
                            .session_dir(&ask)
                            .await
                            .map_err(|err| format!("{err:#}"))?;
                        RepoEntry {
                            server: (host != fr_ui::machines::LOCAL).then(|| host.clone()),
                            path: fr_core::dir::forward_slashes(&dir.path),
                        }
                    }
                };
                let number = archive::free_slot(&this, &conn, &entry, cx).await?;
                // 图片转好格式；别的文件给路径，主机上的先传上去
                let local = entry.server.is_none();
                let sees = {
                    use crate::session_new::Place;
                    let dir = match &place {
                        Place::Here => entry.path.as_str(),
                        Place::New(_) => "",
                        Place::Tree(path) => path.as_str(),
                    };
                    fr_chat::chat::attach::Sees::of(local, begin.runner.as_ref(), dir)
                };
                let items = fr_chat::chat::attach::attachments(&drafts);
                let prepared = cx
                    .background_spawn(async move { fr_chat::chat::attach::prepare(items, &sees) })
                    .await?;
                let mut paths = prepared.paths;
                if !prepared.uploads.is_empty() {
                    let uploaded = fr_chat::chat::attach::upload(conn.clone(), prepared.uploads);
                    paths.extend(uploaded.await?);
                }
                use crate::session_new::Place;
                let (cwd, worktree) = match place {
                    Place::Here => (entry.path.clone(), None),
                    Place::New(tree) => (entry.path.clone(), Some(tree)),
                    Place::Tree(path) => (path, None),
                };
                let open = fr_core::agent::Open {
                    agent: begin.agent,
                    command: begin.command.clone(),
                    shell: match local {
                        true => shell,
                        false => Vec::new(),
                    },
                    key: terminal::session_key(&entry.path, number),
                    cwd,
                    worktree,
                    model: begin.model.clone(),
                    effort: begin.effort.clone(),
                    tier: begin.tier.clone(),
                    mode: begin.mode.clone(),
                    runner: begin.runner.clone(),
                    text: fr_chat::chat::attach::with_paths(&begin.text, &paths),
                    images: prepared.images,
                    ..Default::default()
                };
                let opened = conn
                    .agent_open(&open)
                    .await
                    .map_err(|err| format!("{err:#}"))?;
                let id = TermId {
                    machine: machine_of(&entry).to_string(),
                    term: opened.id,
                };
                Ok((TermSlot { entry, number }, id, conn))
            }
            .await;
            this.update_in(cx, |this, window, cx| match opened {
                // 窗口已换到别的主机：会话开在原主机上，留在那台的会话列表里，不在这一页显示
                Ok((_, id, _)) if this.host != window_host => {
                    this.begun = None;
                    log::info!(
                        "Sessions: started chat {} after the window switched hosts",
                        id.term
                    );
                }
                Ok((slot, id, conn)) => {
                    log::info!("Sessions: started chat {}", id.term);
                    this.show_agent(slot, id, conn, window, cx);
                }
                Err(err) if this.host != window_host => {
                    this.begun = None;
                    log::info!("Sessions: could not start chat: {err}");
                    let text = tf!("会话启动失败：{err}", err);
                    this.left_behind(&window_host, text, begin.text, drafts, window, cx);
                }
                Err(err) => this.agent_failed(repo, begin.text, drafts, err, window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// 对话会话没开成：说一声，新建会话页带着写好的话和附件重开。
    pub(super) fn agent_failed(
        &mut self,
        repo: Option<RepoEntry>,
        text: String,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        err: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begun = None;
        log::info!("Sessions: could not start chat: {err}");
        let note = tf!("会话启动失败：{err}", err);
        window.push_notification(Notification::error(note).autohide(false), cx);
        self.restore_composer(repo, text, drafts, window, cx);
    }
}
