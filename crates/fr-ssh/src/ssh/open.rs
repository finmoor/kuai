//! 打开着的文件、网页：插件的连接方式带来的视图（SSH 的文件跟着终端走，不在这里）。一台主机的一种视图开一份，
//! 不看着也开着，关了、主机移除了才断。
//!
//! 主机默认打开的是终端的（SSH、Telnet），一台能开几个终端，左栏一个一行；默认是文件、网页的只占一行，它的终端
//! 也收在这一行里（[`SshPage::many`]）。

use fr_channel::ConnectItem;
use fr_core::plugins::{Up, ViewNow, ViewOpen};
use fr_core::protocol::{Place, SftpAsk};
use fr_webview::HostWeb;
use futures::StreamExt as _;
use gpui_kit::component::button::Button;

use super::plug_form::Trial;
use super::ways::usable;
use super::*;

/// 右边看着哪种视图。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Look {
    #[default]
    Term,
    Files,
    Web,
}

impl Look {
    /// 核心里的编号（`HostWay::views`）；不认得的没有。
    pub(super) fn of(id: &str) -> Option<Look> {
        Some(match id {
            "terminal" => Look::Term,
            "files" => Look::Files,
            "web" => Look::Web,
            _ => return None,
        })
    }

    fn id(self) -> &'static str {
        match self {
            Look::Term => "terminal",
            Look::Files => "files",
            Look::Web => "web",
        }
    }

    /// 主机 `way` 的这种视图叫什么，如「文件」「桌面」。
    pub(super) fn name(self, way: &HostWay) -> String {
        let mut views = way.views.iter();
        let view = views.find(|view| view.id == self.id());
        view.map(|view| view.name.clone()).unwrap_or_default()
    }

    pub(super) fn icon(self) -> IconName {
        match self {
            Look::Term => IconName::SquareTerminal,
            Look::Files => IconName::Files,
            Look::Web => IconName::Globe,
        }
    }
}

/// 主机默认打开哪种视图；打不开的当终端。
pub(super) fn first_look(way: &HostWay) -> Look {
    let first = way.views.first();
    first
        .and_then(|view| Look::of(&view.id))
        .unwrap_or_default()
}

/// 默认开成终端：能再开几个、并排、运行快捷命令。
pub(super) fn opens_term(way: &HostWay) -> bool {
    usable(way) && first_look(way) == Look::Term
}

/// 头一种视图是终端：能开几个，左栏一个一行。
pub(super) fn terminal_first(way: &HostWay) -> bool {
    let first = way.views.first();
    first.is_some_and(|view| Look::of(&view.id) == Some(Look::Term))
}

pub(super) fn has_look(way: &HostWay, look: Look) -> bool {
    usable(way) && way.views.iter().any(|view| view.id == look.id())
}

/// 开着的一个文件、网页视图。
pub(super) struct OpenView {
    host: String,
    look: Look,
    mark: Mark,
    reason: SharedString,
    /// 连着时插件报的做到哪了
    note: SharedString,
    since: Option<u64>,
    /// 连上过
    was: bool,
    /// 和主机断线断的：连回来再打开
    idle: bool,
    web: Option<Entity<HostWeb>>,
    /// 网页还开着。插件说断开了、它还开着的，怎么写归它自己（`plugins/docs/connect.md`），不往上盖
    served: bool,
    _task: Option<Task<()>>,
}

impl OpenView {
    pub(super) fn host(&self) -> &str {
        &self.host
    }

    fn alone(&self) -> bool {
        self.mark == Mark::Lost && self.served
    }
}

impl SshPage {
    fn view(&self, host: &str, look: Look) -> Option<&OpenView> {
        (self.views.iter()).find(|view| view.host == host && view.look == look)
    }

    /// 主机 `id` 开着的网页；关了的没有。
    pub(super) fn web_page(&self, id: &str) -> Option<Entity<HostWeb>> {
        let view = self.view(id, Look::Web).filter(|view| view.served)?;
        view.web.clone()
    }

    fn view_mut(&mut self, host: &str, look: Look) -> Option<&mut OpenView> {
        (self.views.iter_mut()).find(|view| view.host == host && view.look == look)
    }

    /// 主机 `id` 开着的（最后开的那个）文件、网页，和它连到哪了；和窗口的主机断着时不知道。
    pub(super) fn open_look(&self, id: &str, cx: &App) -> Option<(Look, Mark)> {
        let view = self.views.iter().rev().find(|view| view.host == id)?;
        let cut = self.app.read(cx).ssh_conn(&self.home).is_none();
        let mark = match view.mark {
            Mark::On | Mark::Lost if cut => Mark::Offline,
            mark => mark,
        };
        Some((view.look, mark))
    }

    /// 能开几个终端：默认打开的是终端的，名单上没有的也是（只剩终端还在）。
    pub(super) fn many(&self, id: &str, cx: &App) -> bool {
        let host = self.app.read(cx).ssh_host(&self.home, id);
        host.is_none_or(|host| terminal_first(&self.way(&host, cx)))
    }

    /// 主机 `id` 开着几个终端、有没有开着的文件或网页。
    pub(super) fn opened(&self, id: &str, cx: &App) -> (usize, bool) {
        let views = self.views.iter().any(|view| view.host == id);
        (self.numbers(id, cx).len(), views)
    }

    pub(super) fn shown_host(&self) -> Option<String> {
        data::host_of(&self.shown.as_ref()?.entry).map(str::to_string)
    }

    /// 能不能往这台主机传文件。
    pub(super) fn takes_files(&self, id: &str, cx: &App) -> bool {
        has_look(&self.way_of(id, cx), Look::Files)
    }

    /// 打开主机 `id` 的文件、网页；开着的重新打开。网页的那条流一直留着，插件要问的跟着它来；文件先列一次试通不通，
    /// 以后由两栏自己列。
    pub(super) fn open_view(
        &mut self,
        id: &str,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (home, id) = (self.home.clone(), id.to_string());
        self.views
            .retain(|view| view.host != id || view.look != look);
        let connecting = (self.app).update(cx, |app, cx| app.ssh_connect(&home, cx));
        let host = id.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let conn = match connecting.await {
                Ok(conn) => conn,
                Err(err) => {
                    let end = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.view_ended(&id, look, Err(anyhow::anyhow!("{err}")), true, window, cx)
                    };
                    this.update_in(cx, end).ok();
                    return;
                }
            };
            let ended = match look {
                Look::Files => {
                    let place = Place {
                        host: Some(id.clone()),
                        path: String::new(),
                    };
                    let ask = SftpAsk {
                        place,
                        ..SftpAsk::default()
                    };
                    conn.sftp_list(ask).await.map(drop)
                }
                _ => {
                    let mut stream = conn.plugin_connect_open(&ViewOpen {
                        host: id.clone(),
                        ..ViewOpen::default()
                    });
                    loop {
                        match stream.next().await {
                            Some(Ok(chunk)) => {
                                let heard = this.update_in(cx, |this, window, cx| {
                                    this.view_heard(&id, look, chunk, window, cx)
                                });
                                if heard.is_err() {
                                    return;
                                }
                            }
                            Some(Err(err)) => break Err(err),
                            None => break Ok(()),
                        }
                    }
                }
            };
            let alive = conn.is_alive();
            this.update_in(cx, |this, window, cx| {
                this.view_ended(&id, look, ended, alive, window, cx)
            })
            .ok();
        });
        self.views.push(OpenView {
            host,
            look,
            mark: Mark::Connecting,
            reason: SharedString::default(),
            note: SharedString::default(),
            since: None,
            was: false,
            idle: false,
            web: None,
            served: false,
            _task: Some(task),
        });
        cx.notify();
    }

    fn view_heard(
        &mut self,
        id: &str,
        look: Look,
        chunk: ConnectItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ViewNow {
            web, state, text, ..
        } = match chunk {
            ConnectItem::Now(now) => now,
            ConnectItem::Progress { progress } => {
                if let Some(view) = self.view_mut(id, look) {
                    view.note = progress.text.into();
                }
                return cx.notify();
            }
        };
        let (app, home) = (self.app.clone(), self.home.clone());
        let Some(view) = self.view_mut(id, look) else {
            return;
        };
        let up = state == Up::Up && web.port != 0;
        view.served = web.port != 0;
        view.was = true;
        view.note = SharedString::default();
        view.reason = text.into();
        view.since = up.then(|| view.since.unwrap_or_else(hosts::now_secs));
        view.mark = if up { Mark::On } else { Mark::Lost };
        // 插件没了的端口是 0：留着原来的画面，换了端口再打开
        let same = |now: &Entity<HostWeb>| now.read(cx).same(web.port, &web.path);
        if web.port != 0 && !view.web.as_ref().is_some_and(same) {
            let space = format!("connect-{home}-{id}");
            let at = (web.port, web.path.as_str());
            view.web = Some(cx.new(|cx| {
                let setup = |view: fr_webview::WebView| view.keep_running().terminal_keys();
                HostWeb::new(&app, &home, at, &space, setup, window, cx)
            }));
        }
        if up {
            self.view_up(id, look, window, cx);
        }
        self.tell_form(id, look, cx);
        cx.notify();
    }

    fn view_ended(
        &mut self,
        id: &str,
        look: Look,
        ended: anyhow::Result<()>,
        alive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.view_mut(id, look) else {
            return;
        };
        (view.served, view.note, view.since) = (false, SharedString::default(), None);
        match ended {
            Ok(()) if look == Look::Files => {
                (view.mark, view.since) = (Mark::On, Some(hosts::now_secs()));
                self.ensure_files(id, window, cx);
                self.view_up(id, look, window, cx);
            }
            Ok(()) => view.mark = Mark::Lost,
            Err(_) if !alive => {
                (view.mark, view.idle) = (Mark::Lost, true);
                view.reason = SharedString::default();
            }
            Err(err) => {
                view.mark = if view.was { Mark::Lost } else { Mark::Failed };
                view.reason = format!("{err:#}").into();
            }
        }
        self.tell_form(id, look, cx);
        cx.notify();
    }

    /// 添加主机的表单正试着打开它的：告诉表单怎么样了。
    fn tell_form(&mut self, id: &str, look: Look, cx: &mut Context<Self>) {
        let Some(form) = self.form.clone() else {
            return;
        };
        if form.read(cx).trying(cx).as_deref() != Some(id) {
            return;
        }
        let Some(view) = self.view(id, look) else {
            return;
        };
        let trial = match view.mark {
            Mark::On => Trial::Passed(SharedString::default()),
            Mark::Connecting => Trial::Running,
            _ if view.reason.is_empty() => Trial::Failed(tr("连接已关闭").into()),
            _ => Trial::Failed(view.reason.clone()),
        };
        form.update(cx, |form, cx| form.heard(trial, cx));
    }

    /// 连上了：打开它时等着进去的，焦点进去。
    fn view_up(&mut self, id: &str, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.scene == Scene::Term && self.look == look;
        if here && self.entering && self.shown_host().as_deref() == Some(id) {
            self.focus_scene(window, cx);
        }
    }

    /// 右边看着的视图还没开、和主机断线停了的：打开它。插件说断了的等人点「重新连接」。
    pub(super) fn wake_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown_host().filter(|_| self.scene == Scene::Term) else {
            return;
        };
        let look = self.look;
        if !self.own_view(&id, cx) || !has_look(&self.way_of(&id, cx), look) {
            return;
        }
        let conn = self.app.read(cx).ssh_conn(&self.home);
        let asleep = match self.view(&id, look) {
            Some(view) => view.idle && conn.is_some_and(|conn| conn.is_alive()),
            None => true,
        };
        if asleep {
            self.open_view(&id, look, window, cx);
        }
    }

    /// 右边看着的是这里开着的视图：不是终端，也不是跟着终端走的文件。
    pub(super) fn own_view(&self, id: &str, cx: &App) -> bool {
        match self.look {
            Look::Term => false,
            Look::Files => !self.many(id, cx),
            Look::Web => true,
        }
    }

    /// 顶栏上换视图。
    pub(super) fn switch_look(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slot) = self.shown.clone() else {
            return;
        };
        self.show_in(slot, look, window, cx);
        self.focus_scene(window, cx);
    }

    /// 主机 `id` 开着的文件、网页都关了。
    pub(super) fn drop_views(&mut self, id: &str) {
        self.views.retain(|view| view.host != id);
    }

    /// 「关闭连接」（左栏只占一行的主机）：连同它的终端。
    pub(super) fn close_row(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = data::host_of(&slot.entry).map(str::to_string) else {
            return;
        };
        // 文件、网页那一行：它的终端都收在里面
        let numbers = match self.open_look(&id, cx) {
            Some(_) => self.numbers(&id, cx),
            None => vec![slot.number],
        };
        if self.stuck(slot, &numbers, window, cx) {
            return;
        }
        self.drop_views(&id);
        for number in numbers {
            let entry = slot.entry.clone();
            self.kill_term(&TermSlot { entry, number }, window, cx);
        }
        let shown = self.shown.clone().filter(|now| now.entry == slot.entry);
        self.leave(&shown.unwrap_or_else(|| slot.clone()), window, cx);
        self.prune_files(window, cx);
        cx.notify();
    }

    /// 关掉看着的文件、网页：主机默认是终端、还有终端的回到终端，别的连同它的终端一起关。
    pub(super) fn close_view(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = data::host_of(&slot.entry).map(str::to_string) else {
            return;
        };
        if !self.many(&id, cx) || !self.numbers(&id, cx).contains(&slot.number) {
            return self.close_row(slot, window, cx);
        }
        self.drop_views(&id);
        if self.shown.as_ref() == Some(slot) {
            self.switch_look(Look::Term, window, cx);
        }
        cx.notify();
    }

    /// 终端连到一半「取消」：默认不是终端的主机回到它默认的视图，别的同结束。
    pub(super) fn cancel_term(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = data::host_of(&slot.entry).map(str::to_string);
        let look = id
            .filter(|id| !self.many(id, cx))
            .map(|id| first_look(&self.way_of(&id, cx)));
        match look {
            Some(look) if look != Look::Term => {
                self.kill_term(slot, window, cx);
                self.show_in(slot.clone(), look, window, cx);
                self.focus_scene(window, cx);
            }
            _ => self.end_now(slot, window, cx),
        }
    }

    /// 「重新连接」：没连上的、断开了的再来一次。
    pub(super) fn reopen(
        &mut self,
        slot: &TermSlot,
        look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (look, data::host_of(&slot.entry).map(str::to_string)) {
            (Look::Term, _) | (_, None) => self.reconnect(slot, window, cx),
            (_, Some(id)) => {
                self.open_view(&id, look, window, cx);
                self.focus_scene(window, cx);
            }
        }
    }

    /// 看着的文件、网页要焦点；还没连上的等连上。
    pub(super) fn focus_view(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match self.look {
            Look::Files => self.files.get(id).map(|files| files.focus_handle(cx)),
            _ => (self.view(id, self.look))
                .filter(|view| view.served)
                .and_then(|view| Some(view.web.as_ref()?.focus_handle(cx))),
        };
        self.entering = focus.is_none();
        focus
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
    }

    /// 右边：打开着的文件、网页。
    pub(super) fn render_open(
        &self,
        lines: &[HostLines],
        (host, line): (&HostLines, &Line),
        server: Option<&Host>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (bg, border) = (theme.background, theme.border);
        let head = self.render_term_head(lines, (host, line), server, true, cx);
        let page = v_flex().flex_1().min_w_0().h_full().bg(bg).child(head);
        let view = self.view(&host.id, self.look);
        let mark = match (view, self.app.read(cx).ssh_conn(&self.home)) {
            (Some(view), None) if view.mark != Mark::Connecting => Mark::Offline,
            (Some(view), _) => view.mark,
            (None, _) => Mark::Connecting,
        };
        let able = has_look(&host.way, self.look);
        // 文件不用一直连着：列出来以后由两栏自己列
        let listed = self.look == Look::Files && view.is_some_and(|view| view.mark == Mark::On);
        if let Some(files) = self.files.get(&host.id).filter(|_| listed && able) {
            let body = div().flex_1().min_h_0().mx(px(12.)).mb(px(12.));
            return page.child(body.child(files.clone())).into_any_element();
        }
        let alone = view.is_some_and(OpenView::alone) && mark == Mark::Lost;
        let shown = self.look == Look::Web && (mark == Mark::On || alone);
        let web = view
            .and_then(|view| view.web.clone())
            .filter(|_| able && self.look == Look::Web);
        let cover = self.render_view_cover(host, line, server, (view, mark), able, cx);
        let lost = view.filter(|_| alone).map(|view| view.reason.clone());
        let since = view.and_then(|view| view.since);
        let detail = (self.detail && shown)
            .then(|| self.render_term_detail(host, line, server, since, lost, cx));
        if let Some(web) = &web {
            web.update(cx, |web, cx| {
                web.set_corners(Corners::all(px(11.)), cx);
            });
        }
        let frame = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(12.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .overflow_hidden()
            .children(web.map(|web| div().size_full().child(web)))
            .children(cover);
        page.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .mx(px(12.))
                .mb(px(12.))
                .gap(px(10.))
                .child(frame)
                .children(detail),
        )
        .into_any_element()
    }

    /// 盖在文件、网页上的：正在连、连不上（居中），断开了（底下一条）。网页自己写断开的不盖。
    fn render_view_cover(
        &self,
        host: &HostLines,
        line: &Line,
        server: Option<&Host>,
        (view, mark): (Option<&OpenView>, Mark),
        able: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !usable(&host.way) {
            return Some(self.render_lack(lack_title(&host.name), &host.way, cx));
        }
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        if !able {
            let text = div().text_color(muted).child(tr("未找到此页面"));
            return Some(cover(v_flex().items_center().child(text), cx));
        }
        let (slot, look, id) = (line.slot.clone(), self.look, host.id.clone());
        let close = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.close_view(&slot, window, cx)
        };
        let again = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.open_view(&id, look, window, cx);
            this.focus_scene(window, cx);
        };
        let graph = |result: SharedString, failed: bool, cx: &App| {
            let mut chain = self.app.read(cx).ssh_jumps(&self.home, &host.id);
            chain.push(host.name.clone());
            route::graph(route::once(&self.home_name(cx), &chain, result, failed), cx)
        };
        match mark {
            Mark::On => None,
            Mark::Connecting => {
                let address = server
                    .map(|host| self.address(host, cx))
                    .filter(|address| !address.is_empty())
                    .unwrap_or_else(|| host.name.to_string());
                let note = (view.map(|view| view.note.clone()))
                    .filter(|note| !note.is_empty())
                    .unwrap_or_else(|| tr("正在连接…").into());
                let inner = v_flex()
                    .child(busy_title(tf!("正在连接 {name}…", name = address)))
                    .child(graph(note, false, cx))
                    .child(
                        Button::new("ssh-view-cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(
                                cx.listener(move |this, _, window, cx| close(this, window, cx)),
                            ),
                    );
                Some(cover(inner, cx))
            }
            Mark::Failed => {
                let reason = view.map(|view| view.reason.clone()).unwrap_or_default();
                let edit = host.id.clone();
                let own = self.app.read(cx).ssh_found(&self.home, &host.id).is_none();
                let title = tf!("无法连接 {host}", host = host.name);
                let inner = v_flex()
                    .child(dot_title(danger, title))
                    .child(graph(tr("连接失败").into(), true, cx))
                    .children((!reason.is_empty()).then(|| why(reason, true, cx)))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                Button::new("ssh-view-retry")
                                    .primary()
                                    .label(tr("重试"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        again(this, window, cx)
                                    })),
                            )
                            .when(own, |row| {
                                row.child(
                                    Button::new("ssh-view-edit")
                                        .secondary()
                                        .label(tr("编辑…"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.edit_host(&edit, window, cx)
                                        })),
                                )
                            }),
                    );
                Some(cover(inner, cx))
            }
            Mark::Offline => {
                let home = self.home.clone();
                let button = Button::new("ssh-view-online")
                    .small()
                    .primary()
                    .label(tr("重新连接"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        (this.app).update(cx, |app, cx| drop(app.ssh_connect(&home, cx)))
                    }));
                let title = tf!("{host} 未连接", host = self.home_name(cx));
                Some(lost_bar(
                    title,
                    SharedString::default(),
                    false,
                    vec![button],
                    cx,
                ))
            }
            Mark::Lost => {
                let view = view.filter(|view| !view.idle && !view.alone())?;
                let buttons = vec![
                    Button::new("ssh-view-again")
                        .small()
                        .primary()
                        .label(tr("重新连接"))
                        .on_click(cx.listener(move |this, _, window, cx| again(this, window, cx))),
                    Button::new("ssh-view-close")
                        .secondary()
                        .small()
                        .label(tr("关闭"))
                        .on_click(cx.listener(move |this, _, window, cx| close(this, window, cx))),
                ];
                let title = tr("连接已断开");
                Some(lost_bar(title, view.reason.clone(), true, buttons, cx))
            }
        }
    }

    /// 缺插件的、这里打不开的：盖住右边，写缺什么、怎么办。
    pub(super) fn render_lack(
        &self,
        title: String,
        way: &HostWay,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dim = ui::tones(cx).dim;
        let lack = self.lack(way, cx);
        let text = match &lack {
            Some(lack) => lack.text.clone(),
            None => way.refuse.clone(),
        };
        let button = lack.filter(|lack| !lack.action.is_empty()).map(|lack| {
            let way = way.clone();
            Button::new("ssh-lack-mend")
                .primary()
                .label(lack.button)
                .on_click(cx.listener(move |this, _, window, cx| this.mend(&way, window, cx)))
        });
        let inner = v_flex()
            .child(dot_title(dim, title))
            .child(why(text.into(), false, cx))
            .children(button);
        cover(inner, cx)
    }
}

/// 打不开的主机写的一句。
pub(super) fn lack_title(name: &str) -> String {
    tf!("无法连接 {host}", host = name)
}

/// 盖住右边、居中的一块。
pub(super) fn cover(inner: Div, cx: &App) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(cx.theme().background)
        .flex()
        .items_center()
        .justify_center()
        .px(px(24.))
        .child(inner.w(px(680.)).max_w_full().items_start().gap(px(18.)))
        .into_any_element()
}

fn title_row(mark: impl IntoElement, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    h_flex().gap(px(10.)).child(mark).child(
        div()
            .id("ssh-cover-title")
            .test_support()
            .aria_label(text.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .child(text),
    )
}

/// 「正在连接 X…」。
pub(super) fn busy_title(text: impl Into<SharedString>) -> Div {
    title_row(fr_ui::marks::sticks(15.), text)
}

/// 前面一个圆点的一句，如「无法连接 X」。
pub(super) fn dot_title(color: Hsla, text: impl Into<SharedString>) -> Div {
    title_row(div().size(px(8.)).rounded_full().bg(color), text)
}

/// 没连上的原因；ssh、插件报的用等宽字（`raw`），自己写的不用。
pub(super) fn why(text: SharedString, raw: bool, cx: &App) -> Div {
    div()
        .max_w(px(560.))
        .when(raw, |el| el.font_family(fr_ui::fonts::mono()))
        .text_size(ui::text_px(if raw { 12.5 } else { 13. }))
        .text_color(cx.theme().muted_foreground)
        .whitespace_normal()
        .child(text)
}

/// 断开了：底下一条，左边写怎么了（`raw` 同 [`why`]），右边几个按钮。
pub(super) fn lost_bar(
    title: impl Into<SharedString>,
    text: SharedString,
    raw: bool,
    buttons: Vec<Button>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .px(px(14.))
        .py(px(10.))
        .gap(px(10.))
        .bg(theme.sidebar)
        .border_t_1()
        .border_color(theme.border)
        .text_size(ui::text_px(13.))
        .child(
            div()
                .flex_none()
                .size(px(8.))
                .rounded_full()
                .bg(ui::tones(cx).dim),
        )
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
        .child(
            ui::clipped("ssh-lost-why", text)
                .flex_1()
                .when(raw, |why| {
                    why.font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.))
                })
                .text_color(theme.muted_foreground),
        )
        .children(buttons)
        .into_any_element()
}
