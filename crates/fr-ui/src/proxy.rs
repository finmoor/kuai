//! 主机的代理（原型 `docs/design/proxy/design-demos/proxy.html`）：「管理此主机 → 常驻进程」里的
//! 「代理」一行（地址、OpenCode 以 `--standalone` 启动），会话等代理时的「代理设置…」。
//!
//! 代理存在那台主机上（`Store::proxy`，和预设一起），那台的常驻进程给终端、对话会话的程序和 git
//! 设环境变量，没就绪时先等（见 `kuaid` 的 `proxy`）。本机仓库的 git 在这个进程里运行，跟着本机的
//! 设置（`AppState::sync_git_proxy`）。SSH 不经过代理。

use fr_core::i18n::{tr, trc};
use fr_core::proxy::Proxy;
use fr_core::store::Op;
use fr_core::tf;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;

/// 没填时输入框里的淡字
const EXAMPLE: &str = "http://127.0.0.1:7890";
/// 连不上时多久再问一次常驻进程（这一行显示着时）
const RECHECK: std::time::Duration = std::time::Duration::from_secs(3);
/// 已就绪时多久再问一次：代理停了这一行跟着变
const RECHECK_READY: std::time::Duration = std::time::Duration::from_secs(10);
/// 问到的还是改之前的代理时，多久再问、最多问几次
const STALE: std::time::Duration = std::time::Duration::from_millis(500);
const STALE_TRIES: u8 = 6;

/// 从 `since`（Unix 毫秒）等到现在多久：「42 秒」「1 分 24 秒」。
pub fn waited(since: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |at| at.as_millis() as u64);
    fr_core::task_text::duration(now.saturating_sub(since) / 1000)
}

/// 「代理设置…」：到窗口那台主机的「管理此主机 → 常驻进程」。
pub fn open_settings(cx: &mut App) {
    crate::hooks::host_page(crate::hooks::HostPage::Daemon, cx);
}

/// 主机 `key` 存的代理（规范的写法）；没设是空的。
fn saved(app: &AppState, key: &str) -> String {
    app.machine(key)
        .map(|machine| machine.store.proxy.clone())
        .unwrap_or_default()
}

/// 主机 `key` 上 OpenCode 以 `--standalone` 启动（设了代理时生效）。
fn opencode_standalone(app: &AppState, key: &str) -> bool {
    app.machine(key)
        .is_some_and(|machine| machine.store.opencode_standalone)
}

/// 常驻进程页「代理」一行：标题、说明，下面输入框、「保存」和状态（已就绪、无法连接、写法不对）。
pub struct ProxyField {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    input: Entity<InputState>,
    /// 输入框是照这个填的（那台存的值）：别处改了、这里没动过就跟着换
    base: String,
    /// 连不上、问到的还是改之前的时，过一会儿再问
    recheck: Option<Task<()>>,
    /// 问到的还是改之前的，又问了几次（常驻进程一直没跟上就不问了）
    stale_tries: u8,
    _subscriptions: Vec<Subscription>,
}

impl ProxyField {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = saved(app.read(cx), key);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tf!("例如 {example}", example = EXAMPLE))
        });
        if !base.is_empty() {
            let value = base.clone();
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        let subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.save(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                }),
                cx.observe(&app, |_, _, cx| cx.notify()),
            ];
        Self {
            app,
            key: key.to_string(),
            input,
            base,
            recheck: None,
            stale_tries: 0,
            _subscriptions: subscriptions,
        }
    }

    /// 这一行管的是哪台主机。
    pub fn key(&self) -> &str {
        &self.key
    }

    /// 输入框里的写成存的样子：空的是不用代理；写法不对是 None。
    fn typed(&self, cx: &App) -> Option<String> {
        let text = self.input.read(cx).value().trim().to_string();
        match text.is_empty() {
            true => Some(String::new()),
            false => Proxy::parse(&text).ok().map(|proxy| proxy.url),
        }
    }

    /// 存到那台主机上（写法不对、没改的不存）。地址里可能带着密码，日志里不写。
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(proxy) = self.typed(cx) else {
            return;
        };
        if proxy == saved(self.app.read(cx), &self.key) {
            return;
        }
        log::info!(
            "主机代理：{}",
            if proxy.is_empty() { "清除" } else { "保存" }
        );
        let key = self.key.clone();
        let op = Op::SetProxy {
            proxy: proxy.clone(),
        };
        if self.app.update(cx, |app, cx| app.apply(&key, vec![op], cx)) {
            self.base = proxy.clone();
            // 换成规范的写法（补上 http://、去掉末尾的 /）
            self.input
                .update(cx, |input, cx| input.set_value(proxy, window, cx));
        }
        cx.notify();
    }

    /// 勾选、取消「OpenCode 以 --standalone 启动」：马上存到那台主机上。
    fn set_opencode(&mut self, on: bool, cx: &mut Context<Self>) {
        log::info!("主机代理：OpenCode 以 --standalone 启动 {on}");
        let key = self.key.clone();
        let op = Op::SetOpencodeStandalone { on };
        self.app.update(cx, |app, cx| app.apply(&key, vec![op], cx));
        cx.notify();
    }
}

impl Render for ProxyField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = saved(self.app.read(cx), &self.key);
        let text = self.input.read(cx).value().trim().to_string();
        // 别处改了（另一台电脑、命令行）、这里没动过：跟着换（画完再换）
        if saved != self.base && text == self.base {
            self.base = saved.clone();
            let (input, value) = (self.input.clone(), saved.clone());
            window.defer(cx, move |window, cx| {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            });
        }
        let typed = self.typed(cx);
        let changed = typed.as_ref().is_some_and(|typed| *typed != saved);
        let asked = (self.app.read(cx).daemon(&self.key)).map(|daemon| daemon.status.proxy.clone());
        // 新版 kuaid 报的地址密码换成了 `***`
        let state = (asked.clone().flatten()).filter(|state| {
            !saved.is_empty() && (state.url == saved || state.url == fr_core::proxy::shown(&saved))
        });
        // 问到的还是改之前的（刚保存、别处刚改）：马上再问；连不上：过一会儿再问，代理起来了这里
        // 就换成「已就绪」；已就绪：隔得久些再问，代理停了换成「无法连接」。没问过的由常驻进程那一栏去问
        let stale = state.is_none() && asked.is_some() && !saved.is_empty();
        if !stale {
            self.stale_tries = 0;
        }
        let again = match &state {
            None if stale && self.stale_tries < STALE_TRIES => Some(STALE),
            Some(state) if !state.ready => Some(RECHECK),
            Some(_) => Some(RECHECK_READY),
            None => None,
        };
        if let Some(after) = again
            && self.recheck.is_none()
        {
            let (app, key) = (self.app.clone(), self.key.clone());
            self.recheck = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                this.update(cx, |this, cx| {
                    this.recheck = None;
                    if stale {
                        this.stale_tries += 1;
                    }
                    app.update(cx, |app, cx| app.refresh_daemon(&key, cx));
                })
                .ok();
            }));
        }
        let theme = cx.theme();
        let (muted, border, success, warning, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.success,
            theme.warning,
            theme.danger,
        );
        let dot = |color: Hsla| div().flex_none().size(px(7.)).rounded_full().bg(color);
        let status: Option<AnyElement> = match (&typed, changed, &state) {
            (None, ..) => Some(
                div()
                    .text_color(danger)
                    .child(tr("代理地址须为 http://主机:端口"))
                    .into_any_element(),
            ),
            (Some(_), false, Some(state)) if state.ready => Some(
                h_flex()
                    .gap(px(6.))
                    .child(dot(success))
                    .child(div().text_color(success).child(tr("已就绪")))
                    .into_any_element(),
            ),
            (Some(_), false, Some(state)) => Some(
                h_flex()
                    .gap(px(6.))
                    .child(dot(warning))
                    .child(div().text_color(warning).child(tr("无法连接")))
                    .when(state.waiting > 0, |line| {
                        line.child(div().text_color(muted).child("·")).child(
                            div()
                                .text_color(muted)
                                .child(tf!("{n} 个会话等待中", n = state.waiting)),
                        )
                    })
                    .into_any_element(),
            ),
            // 没设：写明，免得把灰色的例子当成填好的
            (Some(_), false, None) if saved.is_empty() => Some(
                div()
                    .text_color(muted)
                    .child(tr("未使用代理"))
                    .into_any_element(),
            ),
            _ => None,
        };
        let save = Button::new("proxy-save")
            .secondary()
            .small()
            .label(tr("保存"))
            .disabled(!changed)
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let save = match changed {
            true => save.primary(),
            false => save,
        };
        v_flex()
            .gap(px(8.))
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(border)
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(trc("标题", "代理")),
                    )
                    .child(div().text_xs().text_color(muted).whitespace_normal().child(tr(
                        "终端、对话会话和 Git 经此代理访问网络，SSH 除外；对新建的会话生效。",
                    ))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(div().w(px(260.)).child(Input::new(&self.input).small()))
                    .child(save)
                    .children(status.map(|status| div().text_xs().child(status))),
            )
            // 没设代理时这一项没有意义
            .when(!saved.is_empty(), |this| {
                this.child(
                    Checkbox::new("proxy-opencode")
                        .small()
                        .label(tr("OpenCode 也经此代理（以 --standalone 启动）"))
                        .checked(opencode_standalone(self.app.read(cx), &self.key))
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.set_opencode(*checked, cx)
                        })),
                )
            })
    }
}
