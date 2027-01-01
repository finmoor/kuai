//! 本机的「管理此主机 › 连接」：本机在主机名单里的那一条。名称、别的主机连它用的地址、SSH 服务、能不能连接其他主机。

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_front::roll::{RollOwn, RollView, save_own};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::sync::HostSync;
use fr_ui::{lay, roll, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct OwnConn {
    app: Entity<AppState>,
    name: Entity<InputState>,
    public: Entity<InputState>,
    /// 「主机编号」那一行
    code: Entity<crate::host_code::HostCode>,
    /// 表单里原来填的（名称、公网地址）；还没读到是 None
    base: Option<(String, String)>,
    problem: Option<SharedString>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl OwnConn {
    pub fn new(
        app: Entity<AppState>,
        code: Entity<crate::host_code::HostCode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let public = cx.new(|cx| {
            let hint = tf!("例如 {example}", example = "example.com:2222");
            InputState::new(window, cx).placeholder(hint)
        });
        let sync = HostSync::of(&app, LOCAL, cx);
        let mut subscriptions =
            vec![cx.observe_in(&sync, window, |this, _, window, cx| this.follow(window, cx))];
        for input in [&name, &public] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => this.problem = None,
                        InputEvent::PressEnter { .. } => this.save(window, cx),
                        _ => {}
                    }
                    cx.notify();
                },
            ));
        }
        let mut this = Self {
            app,
            name,
            public,
            code,
            base: None,
            problem: None,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.follow(window, cx);
        this
    }

    fn typed(&self, cx: &App) -> (String, String) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        (text(&self.name), text(&self.public))
    }

    fn dirty(&self, cx: &App) -> bool {
        (self.base.as_ref()).is_some_and(|base| *base != self.typed(cx))
    }

    /// 别处改了、头一次读到：表单里没在改的跟着变。
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = roll::view(&self.app, cx)
            && !self.dirty(cx)
        {
            self.fill(&view.own, window, cx);
        }
        cx.notify();
    }

    fn fill(&mut self, own: &RollOwn, window: &mut Window, cx: &mut Context<Self>) {
        let now = (own.name.clone(), own.public.clone());
        if self.base.as_ref() == Some(&now) && !self.dirty(cx) {
            return;
        }
        for (input, text) in [(&self.name, &now.0), (&self.public, &now.1)] {
            input.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        }
        self.base = Some(now);
        self.problem = None;
    }

    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.base = None;
        self.follow(window, cx);
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dirty(cx) {
            return;
        }
        let (name, public) = self.typed(cx);
        let sync = HostSync::of(&self.app, LOCAL, cx);
        let ops =
            (sync.read(cx).read(cx)).map(|(store, status)| save_own(store, status, &name, &public));
        match ops {
            Some(Ok(ops)) => {
                if self.app.update(cx, |app, cx| app.apply(LOCAL, ops, cx)) {
                    self.base = Some((name, public));
                }
            }
            Some(Err(problem)) => self.problem = Some(problem.into()),
            None => {}
        }
        cx.notify();
    }

    fn render_form(&self, view: &RollView, cx: &mut Context<Self>) -> Div {
        let (muted, warning, danger) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.warning, theme.danger)
        };
        let own = &view.own;
        let line = |text: String| div().text_size(ui::text_px(13.)).child(text);
        let addresses = match own.addresses.is_empty() {
            true => v_flex().child(line(tr("无").into()).text_color(muted)),
            false => v_flex()
                .gap(px(4.))
                .font_family(fr_ui::fonts::mono())
                .children(own.addresses.iter().cloned().map(line)),
        };
        let ssh = match own.ssh {
            true => h_flex()
                .min_h(px(32.))
                .gap(px(10.))
                .child(line(tr("已开启").into()))
                .child(lay::form_note(tf!("端口 {port}", port = own.port), cx)),
            false => h_flex()
                .min_h(px(32.))
                .gap(px(10.))
                .child(
                    line(tr("未开启，其他主机无法连接此主机").into())
                        .text_color(warning)
                        .whitespace_normal(),
                )
                .child(
                    Button::new("own-ssh")
                        .secondary()
                        .small()
                        .label(tr("开启…"))
                        .on_click(|_, window, cx| ssh_help(window, cx)),
                ),
        };
        let switch = view.listed.then(|| {
            let app = self.app.clone();
            let (can, asked) = (view.can, view.asked);
            let note = match asked {
                true => tr("等待允许").to_string(),
                false => own.note.clone(),
            };
            let switch = Switch::new("own-can").small().checked(can).on_click(
                move |on: &bool, window, cx| match on {
                    true => crate::join_dialog::show(&app, window, cx),
                    false => roll::close_own(&app, window, cx),
                },
            );
            let body = h_flex()
                .min_h(px(32.))
                .gap(px(10.))
                .child(switch)
                .child(lay::form_note(note, cx).flex_1());
            lay::form_row(tr("可连接其他主机"), body, cx)
        });
        let dirty = self.dirty(cx);
        let noted = |body: AnyElement, note: &'static str, cx: &App| {
            v_flex()
                .gap(px(5.))
                .child(body)
                .child(lay::form_note(note, cx))
        };
        v_flex()
            .w_full()
            .gap(px(14.))
            .child(lay::form_row(
                tr("名称"),
                ui::input(&self.name, cx).aria_label(tr("名称")),
                cx,
            ))
            .child(lay::form_row(
                tr("地址"),
                noted(addresses.into_any_element(), tr("自动更新"), cx),
                cx,
            ))
            .child(lay::form_row(
                tr("公网地址"),
                noted(
                    (ui::input(&self.public, cx).aria_label(tr("公网地址"))).into_any_element(),
                    tr("其他主机不在同一网络时使用"),
                    cx,
                ),
                cx,
            ))
            .child(lay::form_row(tr("SSH 服务"), ssh, cx))
            .child(self.code.clone())
            .children(switch)
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .child(lay::form_row(
                Empty,
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("own-save")
                            .primary()
                            .label(tr("保存"))
                            .disabled(!dirty)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("own-revert")
                            .secondary()
                            .label(tr("放弃修改"))
                            .disabled(!dirty)
                            .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
                    ),
                cx,
            ))
    }

    fn render_card(&self, view: &RollView, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let row = |label: &'static str, value: String| {
            h_flex()
                .items_start()
                .gap(px(12.))
                .text_size(ui::text_px(13.))
                .child(div().w(px(64.)).flex_none().text_color(muted).child(label))
                .child(div().flex_1().min_w_0().child(value))
        };
        let version = (self.app.read(cx).live_conn(LOCAL)).map(|conn| conn.hello.version.clone());
        let join = (!view.listed).then(|| {
            let app = self.app.clone();
            h_flex().pt(px(6.)).child(
                Button::new("own-join")
                    .primary()
                    .small()
                    .label(tr("加入已有主机…"))
                    .on_click(move |_, window, cx| crate::join_dialog::show(&app, window, cx)),
            )
        });
        let heirs = view.own.heirs.clone();
        let succeed = (!heirs.is_empty()).then(|| {
            let (app, own) = (self.app.clone(), view.own.server.clone());
            h_flex().pt(px(6.)).child(
                Button::new("own-succeed")
                    .secondary()
                    .small()
                    .label(tr("接替其他主机…"))
                    .on_click(move |_, window, cx| {
                        crate::heir_dialog::show(&app, &own, heirs.clone(), window, cx)
                    }),
            )
        });
        lay::form_card(cx)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("本机")))
            .children(version.map(|version| row("Kuai", version)))
            .children((!view.own.code.is_empty()).then(|| row(tr("设备码"), view.own.code.clone())))
            .children(
                (view.listed).then(|| row(tr("名单"), tf!("{n} 台主机", n = view.others + 1))),
            )
            .children(join)
            .children(succeed)
    }
}

/// 怎么开 SSH 服务：给命令，用户自己以管理员身份运行。
fn ssh_help(window: &mut Window, cx: &mut App) {
    let (lead, command) = match cfg!(windows) {
        true => (
            tr("在管理员 PowerShell 中运行："),
            "Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0\n\
             Set-Service sshd -StartupType Automatic\n\
             Start-Service sshd",
        ),
        false => (
            tr("安装 openssh-server 后，在终端中运行："),
            "sudo systemctl enable --now sshd || sudo systemctl enable --now ssh",
        ),
    };
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(tr("开启 SSH 服务"))
            .w(px(560.))
            .child(
                v_flex()
                    .gap(px(10.))
                    .child(div().text_sm().child(lead))
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(cx.theme().secondary)
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.5))
                            .whitespace_normal()
                            .child(command),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("ssh-help-close")
                            .secondary()
                            .label(tr("关闭"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ssh-help-copy")
                            .primary()
                            .label(tr("复制命令"))
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

impl Render for OwnConn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = roll::view(&self.app, cx).unwrap_or_default();
        let form = self.render_form(&view, cx);
        let card = self.render_card(&view, cx);
        let (title, scroll) = (trc("标题", "连接"), Some(&self.scroll));
        lay::form_page("server-main", title, div(), form, card, scroll, cx)
    }
}
