//! 「管理此主机 → 网页」（见 [`fr_core::web`]）：常驻进程内置的网页访问——开关、端口、外部地址，
//! 已登录的浏览器和登录码。设置存在这台主机上，这里只是读、改。

use fr_core::i18n::tr;
use fr_core::protocol::CAP_WEB;
use fr_core::task_text::ago;
use fr_core::tf;
use fr_core::web::{Browser, Code, Set, Status};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::ui::Faces as _;
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct WebPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；还没读过是 None
    status: Option<Result<Status, String>>,
    /// 正在等主机回「改设置」：输入框的失去焦点和回车只算一次
    busy: bool,
    port: Entity<InputState>,
    origin: Entity<InputState>,
    /// 所在窗口：问完主机后要回填输入框、弹通知
    window: AnyWindowHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl WebPage {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let port = cx.new(|cx| InputState::new(window, cx));
        let origin = cx
            .new(|cx| InputState::new(window, cx).placeholder(tr("例如 https://kuai.example.com")));
        // 回车或失去焦点才提交；输入时不动
        let subscriptions = vec![
            cx.subscribe(&port, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_port(cx);
                }
            }),
            cx.subscribe(&origin, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_origin(cx);
                }
            }),
        ];
        let mut page = Self {
            app,
            key: key.to_string(),
            status: None,
            busy: false,
            port,
            origin,
            window: window.window_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        page.load(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 问主机现在的状态。
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.status = Some(Err(tr("主机未连接").to_string()));
            cx.notify();
            return;
        };
        let ask = conn.web_get();
        cx.spawn(async move |this, cx| {
            let status = ask.await.map_err(|err| format!("{err:#}"));
            this.update(cx, |this, cx| this.apply(status, cx)).ok();
        })
        .detach();
    }

    /// 换上新读到的状态，输入框写成现在的值。
    fn apply(&mut self, status: Result<Status, String>, cx: &mut Context<Self>) {
        self.status = Some(status);
        self.refill(cx);
        cx.notify();
    }

    /// 输入框恢复成主机上现在的值。
    fn refill(&self, cx: &mut Context<Self>) {
        let Some(Ok(status)) = &self.status else {
            return;
        };
        let (port, origin) = (status.port.to_string(), status.origin.clone());
        let (port_input, origin_input) = (self.port.clone(), self.origin.clone());
        self.window
            .update(cx, |_, window, cx| {
                port_input.update(cx, |state, cx| state.set_value(port, window, cx));
                origin_input.update(cx, |state, cx| state.set_value(origin, window, cx));
            })
            .ok();
    }

    /// 弹一条失败通知。
    fn fail(&self, text: &str, cx: &mut Context<Self>) {
        let note = fr_ui::failure::from_text(text);
        self.window
            .update(cx, |_, window, cx| window.push_notification(note, cx))
            .ok();
    }

    /// 改设置：成功换掉页面状态，失败弹通知并把输入框恢复。
    fn set(&mut self, set: Set, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        self.busy = true;
        let ask = conn.web_set(&set);
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(status) => this.apply(Ok(status), cx),
                    Err(err) => {
                        this.fail(
                            &tf!("无法更改网页访问：{err}", err = format!("{err:#}")),
                            cx,
                        );
                        this.refill(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn commit_port(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(status)) = &self.status else {
            return;
        };
        if self.busy {
            return;
        }
        let current = status.port;
        let typed = self.port.read(cx).value().trim().parse::<u16>().ok();
        match typed {
            Some(port) if port >= 1024 && port != current => self.set(
                Set {
                    port: Some(port),
                    ..Set::default()
                },
                cx,
            ),
            Some(port) if port >= 1024 => {}
            _ => self.refill(cx),
        }
    }

    fn commit_origin(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(status)) = &self.status else {
            return;
        };
        if self.busy {
            return;
        }
        let typed = self.origin.read(cx).value().trim().to_string();
        if typed != status.origin {
            self.set(
                Set {
                    origin: Some(typed),
                    ..Set::default()
                },
                cx,
            );
        }
    }

    /// 取一个登录码，成功了交给 `done`；失败弹通知（`fail` 是通知的句子）。
    fn code(
        &mut self,
        fail: fn(String) -> String,
        cx: &mut Context<Self>,
        done: impl FnOnce(Code, &mut Window, &mut App) + 'static,
    ) {
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        let ask = conn.web_code();
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| match result {
                Ok(code) => {
                    this.window
                        .update(cx, |_, window, cx| done(code, window, cx))
                        .ok();
                }
                Err(err) => this.fail(&fail(format!("{err:#}")), cx),
            })
            .ok();
        })
        .detach();
    }

    /// 在浏览器中打开：带着登录码的地址。别的主机上只听 127.0.0.1，先把端口转到本机。
    fn open_browser(&mut self, cx: &mut Context<Self>) {
        let direct = self.key == LOCAL
            || matches!(&self.status, Some(Ok(status)) if !status.origin.is_empty());
        let (app, key) = (self.app.clone(), self.key.clone());
        self.code(
            |err| tf!("无法打开：{err}", err),
            cx,
            move |code, window, cx| {
                if direct {
                    if let Err(err) = fr_ui::shell::open_link(&code.url) {
                        window.push_notification(
                            fr_ui::failure::from_text(&tf!("无法打开：{err}", err)),
                            cx,
                        );
                    }
                } else {
                    fr_ui::port_forward::open(app, key, code.url, window, cx);
                }
            },
        );
    }

    /// 生成登录码…：开对话框显示。
    fn show_code(&mut self, cx: &mut Context<Self>) {
        let share = matches!(&self.status, Some(Ok(status)) if !status.origin.is_empty());
        self.code(
            |err| tf!("无法生成登录码：{err}", err),
            cx,
            move |code, window, cx| code_dialog(code, share, window, cx),
        );
    }

    fn remove(&mut self, browser: &Browser, window: &mut Window, cx: &mut Context<Self>) {
        let name = browser_name(browser);
        let (page, id) = (cx.entity().downgrade(), browser.id.clone());
        ui::confirm(
            tf!("移除「{name}」？", name),
            tr("此浏览器须重新登录。").to_string(),
            tr("移除"),
            true,
            window,
            cx,
            move |cx| {
                page.update(cx, |page, cx| page.revoke(id.clone(), cx)).ok();
            },
        );
    }

    fn revoke(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        let ask = conn.web_revoke(&id);
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| {
                if let Err(err) = result {
                    this.fail(&tf!("无法移除：{err}", err = format!("{err:#}")), cx);
                }
                this.load(cx);
            })
            .ok();
        })
        .detach();
    }

    fn render_browser(
        &self,
        index: usize,
        browser: &Browser,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = lay::Look::of(cx);
        let date = date_text(browser.expires);
        let line = match browser.online {
            true => tf!("在线 · 有效期至 {date}", date),
            false => tf!(
                "{when} · 有效期至 {date}",
                when = ago(browser.seen, now),
                date
            ),
        };
        let me = browser.clone();
        prefs::list_row(("web-browser", index), cx)
            .child(
                Icon::new(IconName::Globe)
                    .size(px(17.))
                    .flex_none()
                    .text_color(look.muted),
            )
            .child(lay::words(
                ("web-browser-name", index),
                browser_name(browser),
                line,
                look,
            ))
            .child(
                prefs::button(("web-revoke", index), tr("移除"))
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(&me, window, cx))),
            )
            .into_any_element()
    }
}

/// 浏览器的名称：空的写「未知浏览器」。
fn browser_name(browser: &Browser) -> String {
    match browser.name.trim().is_empty() {
        true => tr("未知浏览器").to_string(),
        false => browser.name.clone(),
    }
}

/// Unix 秒写成本地的年月日。
fn date_text(secs: u64) -> String {
    match fr_ui::clock::at(secs as i64) {
        Some(at) => at.format("%Y-%m-%d").to_string(),
        None => String::new(),
    }
}

fn now_secs() -> u64 {
    (std::time::SystemTime::now())
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |passed| passed.as_secs())
}

/// 一行等宽的文字加复制按钮。
fn copy_line(id: &'static str, text: String, cx: &App) -> Div {
    let copied = text.clone();
    h_flex()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .card_face(cx)
                .font_family(fr_ui::fonts::mono())
                .text_sm()
                .whitespace_normal()
                .child(text),
        )
        .child(
            Button::new(id)
                .ghost()
                .small()
                .icon(ui::icon(IconName::Copy))
                .tooltip(tr("复制"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                }),
        )
}

/// 登录码对话框：链接、登录码；链接手机也能打开（设了外部地址）时左边放二维码。
fn code_dialog(code: Code, share: bool, window: &mut Window, cx: &mut App) {
    let qr = share
        .then(|| {
            qrcode::QrCode::with_error_correction_level(code.url.as_bytes(), qrcode::EcLevel::L)
                .ok()
        })
        .flatten();
    window.open_dialog(cx, move |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let fields = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .child(label(tr("链接")))
            .child(copy_line("web-code-url", code.url.clone(), cx))
            .child(div().h(px(4.)))
            .child(label(tr("登录码")))
            .child(copy_line("web-code-code", code.code.clone(), cx));
        let body = h_flex()
            .gap(px(16.))
            .items_start()
            .children(qr.as_ref().map(|qr| crate::phones::qr_view(qr, false)))
            .child(fields);
        dialog
            .title(tr("登录码"))
            .w(px(if qr.is_some() { 760. } else { 520. }))
            .child(
                v_flex().gap(px(12.)).child(body).child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("10 分钟内有效，仅可使用一次。")),
                ),
            )
            .footer(
                DialogFooter::new().child(
                    Button::new("web-code-close")
                        .secondary()
                        .label(tr("关闭"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

impl Render for WebPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let warning = cx.theme().warning;
        let can = (self.app.read(cx).live_conn(&self.key)).is_some_and(|conn| conn.can(CAP_WEB));
        let said = |text: String, cx: &App| {
            let head = lay::page_head(tr("网页"), "", div(), cx);
            let said = prefs::lead(text, cx).into_any_element();
            prefs::page("host-web", head, prefs::NARROW, None, [said])
        };
        let status = match &self.status {
            _ if !can => return said(tr("主机未连接").to_string(), cx),
            None => return said(tr("正在读取…").to_string(), cx),
            Some(Err(err)) => return said(err.clone(), cx),
            Some(Ok(status)) => status.clone(),
        };
        let running = status.enabled && status.listening.is_some();
        let open = lay::aside("web-open", tr("在浏览器中打开"))
            .disabled(!running)
            .on_click(cx.listener(|this, _, _, cx| this.open_browser(cx)));
        let head = lay::page_head(tr("网页"), "", open, cx);
        // 网页访问
        let toggle = Switch::new("web-enabled")
            .small()
            .accessibility_label(tr("网页访问"))
            .checked(status.enabled)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.set(
                    Set {
                        enabled: Some(*on),
                        ..Set::default()
                    },
                    cx,
                )
            }))
            .into_any_element();
        // 地址：没在监听时不写值；开着却没监听上，错误写在说明位置
        let (address_note, address_bad) = match (&status.error, status.enabled) {
            (Some(error), true) => (error.clone(), true),
            _ => (
                tr("仅监听 127.0.0.1，从其他电脑访问须经 SSH 转发或反向代理。").to_string(),
                false,
            ),
        };
        let address: AnyElement = match status.listening {
            Some(port) => {
                let url = format!("http://127.0.0.1:{port}");
                let copied = url.clone();
                h_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.5))
                            .child(url),
                    )
                    .child(
                        Button::new("web-address-copy")
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Copy))
                            .tooltip(tr("复制"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            }),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        // 端口：设置的被占用、实际换了一个时写出来
        let (port_note, port_bad) = match status.listening {
            Some(listening) if status.enabled && listening != status.port => (
                tf!(
                    "端口 {port} 已被占用，正在使用 {listening}。",
                    port = status.port,
                    listening
                ),
                true,
            ),
            _ => (tr("默认 5824").to_string(), false),
        };
        let login = tf!(
            "使用账号 {user} 的密码登录。开启后常驻进程保持运行，并在开机时启动。",
            user = status.user.clone()
        );
        // 出了岔子的说明用琥珀色
        let row = |title: &'static str, note: String, bad: bool, control: AnyElement| {
            let line = match bad {
                false => prefs::line(title, Some(note.into()), control, cx),
                true => prefs::line_of(
                    v_flex()
                        .min_w_0()
                        .child(prefs::name(title.into(), None, cx))
                        .child(
                            div()
                                .whitespace_normal()
                                .text_size(ui::text_px(12.5))
                                .line_height(px(18.))
                                .text_color(warning)
                                .child(note),
                        ),
                    control,
                ),
            };
            line.into_any_element()
        };
        let field = |input: &Entity<InputState>, width: f32| {
            div()
                .w(px(width))
                .child(ui::input(input, cx).small())
                .into_any_element()
        };
        let settings = prefs::card(
            [
                row(tr("网页访问"), login, false, toggle),
                row(tr("地址"), address_note, address_bad, address),
                row(tr("端口"), port_note, port_bad, field(&self.port, 110.)),
                row(
                    tr("外部地址"),
                    tr("经反向代理访问时填写。").to_string(),
                    false,
                    field(&self.origin, 260.),
                ),
            ],
            cx,
        );
        let missing = (!status.bundled).then(|| {
            lay::strip(IconName::TriangleAlert, warning, cx)
                .mb(px(14.))
                .child(tr("此版本未包含网页。"))
        });
        // 已登录的浏览器
        let now = now_secs();
        let code = prefs::button("web-code", tr("生成登录码…"))
            .disabled(!status.enabled)
            .on_click(cx.listener(|this, _, _, cx| this.show_code(cx)));
        let rows: Vec<AnyElement> = match status.browsers.is_empty() {
            true => vec![prefs::nothing(tr("暂无已登录的浏览器"), cx)],
            false => (status.browsers.iter().enumerate())
                .map(|(index, browser)| self.render_browser(index, browser, now, cx))
                .collect(),
        };
        let body = v_flex()
            .w_full()
            .children(missing)
            .child(prefs::section(None, settings, cx))
            .child(prefs::heading_with(tr("已登录的浏览器"), code, cx))
            .child(prefs::list(rows, cx));
        prefs::page(
            "host-web",
            head,
            prefs::NARROW,
            Some(&self.scroll),
            [body.into_any_element()],
        )
    }
}
