//! 添加主机页（主机菜单里的「添加主机…」；原型见 `docs/design/host-pages/design-demos/
//! host-pages-v3.html`）。
//!
//! 左边是主机表单（[`HostForm`]，和「管理此主机 → 连接」是同一张；本机装着接入方式的插件时最上面选怎么接入，插件的
//! 是 [`ReachForm`]），右边一张卡片：还没开始连时列
//! 主机要求，点了「连接」以后是连到哪一步了。连上了给两个去处（在这个窗口打开、在新窗口打开）；连
//! 不上写明原因，可以改了再连、「仍然保存」，取消就把它移除（连得上才算添加）。
//!
//! 第一次连接要确认的主机密钥指纹、要输入的密码照旧由连接时的对话框问（`prompt.rs`）。

use std::collections::HashMap;

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_front::servers;
use fr_ui::app_state::AppState;
use fr_ui::{lay, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::host_form::{HostForm, HostFormEvent, Mode, Step, field, way_chips};
use crate::join_code::JoinCode;
use crate::reach_form::{ReachForm, machine};

pub enum HostAddEvent {
    /// 连上了，要看这台：`fresh` 是在新窗口里看
    Open { id: String, fresh: bool },
    /// 不加了（没存，或者存了又移除了）、存下了但先不看：关掉这一页
    Close,
}

pub struct HostAdd {
    app: Entity<AppState>,
    /// 选着的接入方式（`插件/编号`）；SSH 是空的
    way: String,
    ssh: Entity<HostForm>,
    /// 用加入码添加：由新主机来加入
    code: Option<Entity<JoinCode>>,
    /// 选过的插件接入方式的表单：改选回来填过的还在
    plug: HashMap<String, Entity<ReachForm>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostAddEvent> for HostAdd {}

impl HostAdd {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| {
            let mut form = HostForm::new(app.clone(), Mode::Add, window, cx);
            form.apart = true;
            form
        });
        let subscriptions = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe(&form, |_, _, event: &HostFormEvent, cx| match event {
                HostFormEvent::Close | HostFormEvent::Kept(_) => cx.emit(HostAddEvent::Close),
            }),
        ];
        Self {
            app,
            way: String::new(),
            ssh: form,
            code: None,
            plug: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    /// 选着的插件的表单；SSH 是 None。
    fn reach(&self) -> Option<&Entity<ReachForm>> {
        self.plug.get(&self.way)
    }

    pub fn focus_address(&self, window: &mut Window, cx: &mut App) {
        match self.reach() {
            Some(form) => form
                .clone()
                .update(cx, |form, cx| form.focus_first(window, cx)),
            None => (self.ssh).update(cx, |form, cx| form.focus_address(window, cx)),
        }
    }

    /// 改选接入方式：填过的都留着，各种都有的几样带过去。
    fn pick(&mut self, way: &str, window: &mut Window, cx: &mut Context<Self>) {
        if way == self.way {
            return;
        }
        if !way.is_empty() && !self.plug.contains_key(way) {
            let Some(form) = ReachForm::open(&self.app, Mode::Add, way, window, cx) else {
                return;
            };
            form.update(cx, |form, _| form.apart = true);
            self._subscriptions
                .push(cx.observe(&form, |_, _, cx| cx.notify()));
            self._subscriptions
                .push(cx.subscribe(&form, |_, _, _: &HostFormEvent, cx| {
                    cx.emit(HostAddEvent::Close)
                }));
            self.plug.insert(way.to_string(), form);
        }
        // 上一种没连上的那台不留；连上了的留着（连上以后插件停用，也会走到这里）
        let ready = matches!(self.step(cx).0, Step::Ready(_));
        let common = match self.reach().cloned() {
            Some(form) => form.update(cx, |form, cx| {
                if !ready {
                    form.discard(cx);
                }
                form.common(cx)
            }),
            None => self.ssh.update(cx, |form, cx| {
                if !ready {
                    form.discard(cx);
                }
                form.common(cx)
            }),
        };
        self.way = way.to_string();
        match self.reach().cloned() {
            Some(form) => form.update(cx, |form, cx| form.set_common(common, window, cx)),
            None => (self.ssh).update(cx, |form, cx| form.set_common(common, window, cx)),
        }
        self.focus_address(window, cx);
        cx.notify();
    }

    /// 走到哪一步了，存下的是哪台。
    fn step(&self, cx: &App) -> (Step, String) {
        let (step, added) = match self.reach() {
            Some(form) => {
                let form = form.read(cx);
                (form.step(cx), form.added())
            }
            None => {
                let form = self.ssh.read(cx);
                (form.step(cx), form.added())
            }
        };
        (step, added.cloned().unwrap_or_default())
    }

    /// 「添加方式」：从这里用 SSH 连过去，或者生成加入码由新主机来加入。本机自己不可连接其他主机的引荐不了，不摆。
    fn render_how(&self, cx: &mut Context<Self>) -> Option<Div> {
        let can = fr_ui::roll::view(&self.app, cx).is_some_and(|view| view.can);
        if !can && self.code.is_none() {
            return None;
        }
        let fixed = matches!(self.step(cx).0, Step::Connecting(_) | Step::Ready(_));
        let seg = |id: &'static str, label: &'static str, code: bool, cx: &mut Context<Self>| {
            let on = self.code.is_some() == code;
            ui::seg(id, label, on, cx)
                .test_support()
                .when(!on && !fixed, |el| {
                    el.on_click(cx.listener(move |this, _, window, cx| {
                        this.code = code.then(|| {
                            let app = this.app.clone();
                            cx.new(|cx| JoinCode::new(app, window, cx))
                        });
                        cx.notify();
                    }))
                })
        };
        let list = ui::segs(cx)
            .child(seg("add-by-ssh", tr("SSH 连接"), false, cx))
            .child(seg("add-by-code", tr("加入码"), true, cx));
        let list = h_flex().min_h(px(32.)).child(list);
        Some(field(tr("添加方式"), None, list, cx))
    }

    /// 选着「加入码」时右边的卡片：加入以后有什么。
    fn render_after(&self, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let row = |label: &'static str, value: &'static str| {
            h_flex()
                .items_start()
                .gap(px(12.))
                .text_size(ui::text_px(13.))
                .child(div().w(px(46.)).flex_none().text_color(muted).child(label))
                .child(div().flex_1().min_w_0().whitespace_normal().child(value))
        };
        lay::form_card(cx)
            .child(
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(tr("加入后")),
            )
            .child(row(tr("同步"), tr("主机名单、远程、插件、预设和界面设置")))
            .child(row(tr("连接"), tr("可连接名单中的所有主机")))
    }

    /// 「接入方式」；本机没装这种插件时只有 SSH，不摆。
    fn render_ways(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ways = servers::reaches(&machine(self.app.read(cx)));
        if ways.len() < 2 {
            return None;
        }
        let ways = (ways.into_iter())
            .map(|way| (way.id, way.name, way.icon))
            .collect();
        let fixed = matches!(self.step(cx).0, Step::Connecting(_) | Step::Ready(_));
        let this = cx.entity().downgrade();
        let pick = move |id: &str, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.pick(id, window, cx)).ok();
        };
        let list = way_chips(ways, &self.way, fixed, pick, cx);
        Some(field(trc("字段", "接入方式"), None, list, cx))
    }

    /// 关掉这一页（标签上的 ×、Ctrl+W）：连上了的留着，没连上的同「取消」。
    pub fn close(&mut self, cx: &mut Context<Self>) {
        match self.reach().cloned() {
            Some(form) => form.update(cx, |form, cx| form.close(cx)),
            None => self.ssh.update(cx, |form, cx| form.close(cx)),
        }
    }

    /// 右边：还没开始连时列主机要求，开始以后是连接到哪一步了。
    fn render_progress(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, success, danger) = (theme.muted_foreground, theme.foreground, theme.danger);
        let card = lay::form_card(cx);
        let (step, id) = self.step(cx);
        let name = self.app.read(cx).machine_name(&id);
        let body = match step {
            Step::Form => {
                let row = |label: &'static str, value: &'static str| {
                    h_flex()
                        .items_start()
                        .gap(px(12.))
                        .text_size(ui::text_px(13.))
                        .child(div().w(px(46.)).flex_none().text_color(muted).child(label))
                        .child(div().flex_1().min_w_0().child(value))
                };
                card.child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(tr("主机要求")),
                )
                .child(row(tr("系统"), tr("x86_64 的 Linux 或 Windows")))
                .child(row("Git", tr("2.31 及以上")))
                .children((self.reach().is_none()).then(|| row(tr("登录"), tr("SSH 密钥或密码"))))
                .child(
                    lay::form_note(
                        match self.reach() {
                            None => tr(
                                "首次连接时核对主机密钥指纹，并在主机的 ~/.kuai/ 安装 kuaid，无需 root 权限。",
                            ),
                            Some(_) => {
                                tr("首次连接时在主机的 ~/.kuai/ 安装 kuaid，无需 root 权限。")
                            }
                        },
                        cx,
                    ),
                )
            }
            Step::Connecting(text) => card
                .child(
                    h_flex()
                        .gap(px(10.))
                        .child(fr_ui::marks::sticks(15.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("正在连接 {name}…", name = name.as_ref())),
                        ),
                )
                .child(div().text_sm().text_color(muted).child(text)),
            Step::Failed(err, retrying) => {
                let app = self.app.clone();
                card.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(danger))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("无法连接 {host}", host = name.as_ref())),
                        ),
                )
                .child(div().text_sm().whitespace_normal().child(err))
                .children(retrying.map(|text| div().text_sm().text_color(muted).child(text)))
                .child(
                    h_flex().child(
                        Button::new("add-diagnose")
                            .secondary()
                            .small()
                            .label(tr("诊断…"))
                            .on_click(move |_, window, cx| {
                                fr_ui::diagnose::Diagnose::open(app.clone(), &id, None, window, cx)
                            }),
                    ),
                )
            }
            Step::Ready(text) => {
                let (here, fresh) = (id.clone(), id);
                card.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(success))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("已连接 {name}", name = name.as_ref())),
                        ),
                )
                .child(div().text_sm().text_color(muted).child(text))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .pt(px(6.))
                        .child(
                            Button::new("add-open")
                                .primary()
                                .small()
                                .label(tr("打开"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(HostAddEvent::Open {
                                        id: here.clone(),
                                        fresh: false,
                                    })
                                })),
                        )
                        .child(
                            Button::new("add-open-fresh")
                                .secondary()
                                .small()
                                .label(tr("在新窗口打开"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(HostAddEvent::Open {
                                        id: fresh.clone(),
                                        fresh: true,
                                    })
                                })),
                        ),
                )
            }
        };
        body.into_any_element()
    }
}

impl Render for HostAdd {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 选着的插件停用、卸载了：回到 SSH
        let machine = machine(self.app.read(cx));
        if !(servers::reaches(&machine).iter()).any(|way| way.id == self.way) {
            self.pick("", window, cx);
        }
        let how = self.render_how(cx);
        if let Some(code) = self.code.clone() {
            let form = v_flex().w_full().gap(px(14.)).children(how).child(code);
            let after = self.render_after(cx);
            return lay::form_page("host-add", tr("添加主机"), div(), form, after, None, cx);
        }
        let ways = self.render_ways(cx);
        let (form, buttons) = match self.reach().cloned() {
            Some(form) => {
                let buttons = form.update(cx, |form, cx| form.render_buttons(cx));
                (form.into_any_element(), buttons)
            }
            None => {
                let buttons = self.ssh.update(cx, |form, cx| form.render_buttons(cx));
                (self.ssh.clone().into_any_element(), buttons)
            }
        };
        let progress = self.render_progress(cx);
        let form = v_flex()
            .w_full()
            .gap(px(14.))
            .children(how)
            .children(ways)
            .child(form);
        let buttons = h_flex().children(buttons);
        lay::form_page(
            "host-add",
            tr("添加主机"),
            buttons,
            form,
            progress,
            None,
            cx,
        )
    }
}
