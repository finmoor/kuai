//! 登录一个服务：先问主机去哪登录，窗口里写明网站，人点了才开浏览器。浏览器跳回来的那一下在本机收
//! （[`callback`]），没收到的把网址粘贴过来。服务只认事先登记的客户端时，窗口换成填客户端，存好接着登录。
//!
//! 主机只认发起登录的那条连接，没成的那一次也不能再用：断开、没登录成以后给「重新开始」。关窗口、断开、重新开始都停下
//! 收回调的，让出端口。

use std::sync::Arc;
use std::time::Duration;

use fr_core::callback::{self, Listening, Stop};
use fr_core::i18n::tr;
use fr_core::mcp::{Board, Logging, Login, LoginEnd, method};
use fr_core::oauth;
use fr_front::mcp::{self, McpLogin};
use fr_ui::leave::{self, Filling, Leave};
use futures::channel::oneshot;
use gpui_kit::component::dialog::DialogFooter;

use super::dialogs::{bad_line, rolling};
use super::*;

/// 等浏览器跳回来最多多久，同主机上的
const PATIENCE: Duration = Duration::from_secs(600);
/// 停下收回调的以后多久端口才空出来
const FREED: Duration = Duration::from_millis(250);

/// 正在本机收回调；丢掉就停。
struct Hearing {
    stop: Stop,
    _told: Task<()>,
}

impl Drop for Hearing {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// 开始了的一次登录。
struct Begun {
    conn: Arc<Connection>,
    started: Logging,
    /// 收得到回调的
    listening: Option<Listening>,
}

impl McpPage {
    /// 问主机去哪登录，要连网。
    fn begin(
        &self,
        id: &str,
        cx: &App,
    ) -> impl Future<Output = Result<Begun, String>> + 'static + use<> {
        let conn = self.app.read(cx).live_conn(&self.key);
        let id = id.to_string();
        async move {
            let conn = conn.ok_or_else(|| tr("主机未连接").to_string())?;
            let listening = callback::listen().ok();
            let redirect = match &listening {
                Some(listening) => listening.redirect(),
                None => oauth::redirect(oauth::PORT),
            };
            let ask = json!(Login { id, redirect });
            let started = conn.mcp::<Logging>(method::LOGIN, ask).await;
            let started = started.map_err(|err| format!("{err:#}"))?;
            // 不会跳到这里来的不占着端口
            let listening = listening.filter(|_| !started.paste && !started.needs_client);
            Ok(Begun {
                conn,
                started,
                listening,
            })
        }
    }

    pub(super) fn can_login(&self, cx: &App) -> bool {
        (self.app.read(cx).live_conn(&self.key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_MCP_LOGIN))
    }

    /// 「登录…」：问好了再开窗口。
    pub(super) fn login(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.board.iter().flat_map(|board| &board.servers);
        let name = board
            .filter(|row| row.server.id == id)
            .map(|row| row.server.name.clone())
            .next();
        let Some(name) = name.filter(|_| self.signing.is_none()) else {
            return;
        };
        let id = id.to_string();
        self.signing = Some(id.clone());
        cx.notify();
        let ask = self.begin(&id, cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                this.signing = None;
                cx.notify();
                match got {
                    Ok(begun) => this.login_dialog(id, name, begun, window, cx),
                    Err(why) => window.push_notification(fr_ui::failure::from_text(&why), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn logout(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.signing.is_some() {
            return;
        }
        self.signing = Some(id.to_string());
        let ask = json!({ "id": id });
        self.change(method::LOGOUT, ask, window, cx, |this, _, _, _| {
            this.signing = None;
        });
        cx.notify();
    }

    fn login_dialog(
        &mut self,
        id: String,
        name: String,
        begun: Begun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity();
        let app = self.app.clone();
        let form = cx.new(|cx| LoginDialog::new(page, app, id, name, begun, window, cx));
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| form.read(cx).filling(cx))
        };
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, window, cx| {
            form.update(cx, |form, cx| form.focus_once(window, cx));
            let (enter, click) = (form.clone(), form.clone());
            let now = form.read(cx);
            let (id, label) = match (now.view.client, now.over) {
                (true, _) => ("mcp-login-save", tr("继续")),
                (false, true) => ("mcp-login-again", tr("重新开始")),
                (false, false) => ("mcp-login-open", tr("在浏览器中打开")),
            };
            let blank = match (now.view.client, now.over) {
                (true, _) => now.client.read(cx).value().trim().is_empty(),
                (false, over) => !over && now.view.url.is_empty(),
            };
            let (title, waiting) = (now.view.title.clone(), now.waiting);
            leave
                .on(dialog, cx)
                // 从浏览器回来时点到窗口上：不关
                .overlay_closable(false)
                .title(title)
                .w(px(480.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |form, cx| form.enter(window, cx));
                    false
                })
                .child(rolling("mcp-login", room, form.clone()))
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new(id)
                            .primary()
                            .label(label)
                            .loading(waiting)
                            .disabled(waiting || blank)
                            .on_click(move |_, window, cx| {
                                click.update(cx, |form, cx| form.go(window, cx))
                            }),
                    ),
                )
        });
    }
}

struct LoginDialog {
    page: Entity<McpPage>,
    id: String,
    name: String,
    conn: Arc<Connection>,
    started: Logging,
    view: McpLogin,
    hearing: Option<Hearing>,
    /// 粘贴的网址
    back: Entity<InputState>,
    client: Entity<InputState>,
    secret: Entity<InputState>,
    /// 开过浏览器了
    opened: bool,
    waiting: bool,
    /// 这一次不能用了，要重新开始
    over: bool,
    bad: Option<SharedString>,
    focused: bool,
    _heard: [Subscription; 3],
    _watch: Subscription,
}

impl LoginDialog {
    fn new(
        page: Entity<McpPage>,
        app: Entity<AppState>,
        id: String,
        name: String,
        begun: Begun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let back = cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:…"));
        let client = cx.new(|cx| InputState::new(window, cx));
        let secret = cx.new(|cx| InputState::new(window, cx).masked(true));
        let heard = [&back, &client, &secret].map(|input| cx.subscribe(input, Self::typed));
        let watch = cx.observe(&app, Self::follow);
        let mut form = Self {
            page,
            id,
            name,
            conn: begun.conn.clone(),
            started: Logging::default(),
            view: McpLogin::default(),
            hearing: None,
            back,
            client,
            secret,
            opened: false,
            waiting: false,
            over: false,
            bad: None,
            focused: false,
            _heard: heard,
            _watch: watch,
        };
        form.put(begun, window, cx);
        form
    }

    fn typed(&mut self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            // 要重新开始的，原因留着
            self.bad = self.bad.take().filter(|_| self.over);
            cx.notify();
        }
    }

    /// 换成新开始的一次。
    fn put(&mut self, begun: Begun, window: &mut Window, cx: &mut Context<Self>) {
        self.view = mcp::login(&self.name, &begun.started, begun.listening.is_some());
        self.hearing = (begun.listening).map(|listening| Self::hear(listening, window, cx));
        self.conn = begun.conn;
        self.started = begun.started;
        self.back
            .update(cx, |back, cx| back.set_value("", window, cx));
        (self.opened, self.over, self.focused) = (false, false, false);
        self.bad = None;
        cx.notify();
    }

    fn hear(listening: Listening, window: &mut Window, cx: &mut Context<Self>) -> Hearing {
        let stop = listening.stopper();
        let (tell, told) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tell.send(listening.wait(PATIENCE));
        });
        let told = cx.spawn_in(window, async move |this, cx| {
            let Ok(url) = told.await else { return };
            this.update_in(cx, |this, window, cx| match url {
                Some(url) => this.finish(url, window, cx),
                None => this.lost(tr("登录已超时，请重新开始"), cx),
            })
            .ok();
        });
        Hearing { stop, _told: told }
    }

    /// 这一次不能用了。
    fn lost(&mut self, why: &str, cx: &mut Context<Self>) {
        self.hearing = None;
        self.over = true;
        self.bad = Some(why.to_string().into());
        cx.notify();
    }

    /// 断开了、换了一条连接：主机不再认这一次。
    fn follow(&mut self, app: Entity<AppState>, cx: &mut Context<Self>) {
        let now = app.read(cx).live_conn(&self.page.read(cx).key);
        let same = now.is_some_and(|now| Arc::ptr_eq(&now, &self.conn));
        if !same && !self.over && !self.waiting && !self.view.client {
            self.lost(tr("主机未连接"), cx);
        }
    }

    fn filling(&self, cx: &App) -> Filling {
        let typed = |input: &Entity<InputState>| !input.read(cx).value().is_empty();
        Filling {
            changed: self.view.client && (typed(&self.client) || typed(&self.secret)),
            saving: self.waiting,
        }
    }

    fn focus_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.focused, true) {
            return;
        }
        let first = match (self.view.client, self.view.only_paste) {
            (true, _) => &self.client,
            (false, true) => &self.back,
            (false, false) => return,
        };
        first.update(cx, |input, cx| input.focus(window, cx));
    }

    /// 回车：粘贴了的交上去，不然同主按钮；开过浏览器的不再开。
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pasted = !self.back.read(cx).value().trim().is_empty();
        match (self.view.client, pasted) {
            (false, true) => self.paste(window, cx),
            (false, false) if self.opened && !self.over => {}
            _ => self.go(window, cx),
        }
    }

    /// 主按钮。
    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.waiting, self.view.client, self.over) {
            (true, ..) => {}
            (_, true, _) => self.save_client(window, cx),
            (_, _, true) => self.again(window, cx),
            _ if self.view.url.is_empty() => {}
            _ => {
                cx.open_url(&self.view.url);
                self.opened = true;
                cx.notify();
            }
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.back.read(cx).value().trim().to_string();
        if !url.is_empty() {
            self.finish(url, window, cx);
        }
    }

    /// 浏览器跳回来的、粘贴的网址交给主机。
    fn finish(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.waiting, true) {
            return;
        }
        self.bad = None;
        cx.notify();
        let login = self.started.login.clone();
        let ask = json!(LoginEnd { login, url });
        let ask = self.conn.mcp::<Board>(method::LOGIN_DONE, ask);
        let ask = async move { ask.await.map_err(|err| format!("{err:#}")) };
        leave::wait(ask, window, cx, |this, got, window, cx| {
            this.waiting = false;
            cx.notify();
            match got {
                Ok(board) => {
                    window.close_dialog(cx);
                    this.page.update(cx, |page, cx| {
                        page.put(board);
                        cx.notify();
                    });
                }
                // 还能再粘贴一次，粘错了的主机还等着；收回调的也留着
                Err(why) => {
                    this.over = true;
                    this.bad = Some(why.into());
                }
            }
        });
    }

    /// 重新问一次去哪登录。
    fn again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 原来的停了，端口空出来再听
        let pause = match self.hearing.take() {
            Some(_) => FREED,
            None => Duration::ZERO,
        };
        self.waiting = true;
        self.bad = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let ask = this.update(cx, |this, cx| this.page.read(cx).begin(&this.id, cx));
            let Ok(ask) = ask else { return };
            let got = ask.await;
            this.update_in(cx, |this, window, cx| this.began(got, window, cx))
                .ok();
        })
        .detach();
    }

    fn began(&mut self, got: Result<Begun, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.waiting = false;
        match got {
            Ok(begun) => self.put(begun, window, cx),
            Err(why) => self.lost(&why, cx),
        }
    }

    /// 存下登记好的客户端，接着登录。
    fn save_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let (client, secret) = (text(&self.client), text(&self.secret));
        if client.is_empty() {
            return;
        }
        let page = self.page.read(cx);
        let board = page.board.as_ref();
        let save = board.and_then(|board| mcp::login_client(board, &self.id, &client, &secret));
        let Some(save) = save else {
            self.bad = Some(tr("此服务由插件提供，无法填写客户端").into());
            return cx.notify();
        };
        let ask = page.call::<Board>(method::SAVE, json!(save), cx);
        self.waiting = true;
        self.bad = None;
        cx.notify();
        leave::wait(ask, window, cx, |this, got, window, cx| {
            this.waiting = false;
            cx.notify();
            match got {
                Ok(board) => {
                    this.page.update(cx, |page, cx| {
                        page.put(board);
                        cx.notify();
                    });
                    this.again(window, cx);
                }
                Err(why) => this.bad = Some(why.into()),
            }
        });
    }

    /// 填客户端：要登记的回调地址，客户端 ID、密钥。
    fn render_client(&self, cx: &App) -> Div {
        let look = Look::of(cx);
        let redirect = self.view.redirect.clone();
        let label = |text: &'static str| div().text_color(look.muted).child(text);
        let address = h_flex()
            .gap(px(6.))
            .pl(px(12.))
            .pr(px(6.))
            .py(px(6.))
            .rounded(px(10.))
            .bg(ui::tones(cx).sheet)
            .child(
                code_text("mcp-login-redirect", &redirect, look.fg)
                    .test_support()
                    .flex_1(),
            )
            .child(
                Button::new("mcp-login-copy")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Copy))
                    .tooltip(tr("复制"))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(redirect.clone()))
                    }),
            );
        let field = |id: &'static str, name: &'static str, input: &Entity<InputState>| {
            v_flex().gap(px(5.)).child(label(name)).child(
                div()
                    .id(id)
                    .test_support()
                    .child(ui::input(input, cx).aria_label(name)),
            )
        };
        v_flex()
            .gap(px(12.))
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(label(tr("回调地址")))
                    .child(address),
            )
            .child(field("mcp-login-client", tr("客户端 ID"), &self.client))
            .child(field(
                "mcp-login-secret",
                tr("客户端密钥（可选）"),
                &self.secret,
            ))
    }

    /// 等着浏览器跳回来，粘贴网址的那一格。
    fn render_paste(&self, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let blank = self.back.read(cx).value().trim().is_empty();
        let waits = self.opened && self.hearing.is_some() && !self.over;
        let waits = waits.then(|| {
            let text = tr("等待登录…");
            h_flex()
                .id("mcp-login-waits")
                .test_support()
                .aria_label(text)
                .gap(px(8.))
                .child(fr_ui::marks::sticks(14.))
                .child(text)
        });
        v_flex().gap(px(12.)).children(waits).child(
            v_flex()
                .gap(px(6.))
                .child(
                    div()
                        .id("mcp-login-paste-note")
                        .test_support()
                        .aria_label(self.view.paste.clone())
                        .whitespace_normal()
                        .text_size(ui::text_px(12.5))
                        .line_height(px(19.))
                        .text_color(look.muted)
                        .child(self.view.paste.clone()),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("mcp-login-back")
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .font_family(fr_ui::fonts::mono())
                                .child(
                                    ui::input(&self.back, cx).aria_label(self.view.paste.clone()),
                                ),
                        )
                        .child(
                            Button::new("mcp-login-paste")
                                .secondary()
                                .label(tr("继续"))
                                .disabled(blank || self.waiting)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.paste(window, cx)),
                                ),
                        ),
                ),
        )
    }
}

impl Render for LoginDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.view.client {
            true => self.render_client(cx),
            false => self.render_paste(cx),
        };
        v_flex()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .id("mcp-login-text")
                    .test_support()
                    .aria_label(self.view.text.clone())
                    .whitespace_normal()
                    .child(self.view.text.clone()),
            )
            .child(body)
            .children(bad_line(self.bad.clone(), cx))
    }
}
