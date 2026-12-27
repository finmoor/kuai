//! 「管理此主机 → 连接」左边那一栏：用 SSH 连的是 [`HostForm`]，插件接入的是 [`ReachForm`]；缺插件的、插件自动列出的
//! 只读几行。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::remote::RemoteLack;
use fr_front::servers::{self, ServerWay};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::plugin_host::HostPlugins;
use fr_ui::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::host_form::{FORM_WIDTH, HostForm, Mode, field};
use crate::reach_form::{ReachForm, machine, problem_line, rows};

pub enum HostConnEvent {
    /// 另存了一份：窗口换到它
    Kept(String),
}

pub struct HostConn {
    app: Entity<AppState>,
    /// 哪台主机
    id: String,
    ssh: Option<Entity<HostForm>>,
    /// 接入方式、它的表单
    reach: Option<(String, Entity<ReachForm>)>,
    /// 缺插件时读的插件列表
    plugins: Option<(Entity<HostPlugins>, Subscription)>,
    _watch: Subscription,
}

impl EventEmitter<HostConnEvent> for HostConn {}

impl HostConn {
    pub fn new(app: Entity<AppState>, id: &str, cx: &mut Context<Self>) -> Self {
        Self {
            id: id.to_string(),
            ssh: None,
            reach: None,
            plugins: None,
            _watch: cx.observe(&app, |_, _, cx| cx.notify()),
            app,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// 缺插件的写什么、能怎么办。列表还没读到时不给按钮：没装还是停用了还不知道。
    fn lack(&mut self, way: &ServerWay, cx: &mut Context<Self>) -> RemoteLack {
        let list = match &self.plugins {
            Some((list, _)) => list.clone(),
            None => {
                let list = HostPlugins::of(&self.app, LOCAL, cx);
                let watch = cx.observe(&list, |_, _, cx| cx.notify());
                // 别处早就读过的那一份可能旧了
                let load = list.clone();
                cx.defer(move |cx| load.update(cx, |list, cx| list.load(cx)));
                self.plugins = Some((list.clone(), watch));
                list
            }
        };
        let known =
            (list.read(cx).plugins()).map(|plugins| servers::lack(plugins, &way.missing, &way.id));
        known
            .filter(|lack| !lack.text.is_empty())
            .unwrap_or_else(|| RemoteLack {
                text: tf!("需要插件「{name}」", name = way.missing.as_str()),
                ..RemoteLack::default()
            })
    }

    fn mend(&mut self, action: &str, plugin: &str, window: &mut Window, cx: &mut Context<Self>) {
        match (action, &self.plugins) {
            ("install", _) => fr_ui::hooks::plugin_intro(LOCAL, plugin, window, cx),
            ("enable", Some((list, _))) => {
                (list.clone()).update(cx, |list, cx| list.enable_dialog(plugin, window, cx))
            }
            _ => {}
        }
    }

    fn details(&self, cx: &App) -> Div {
        let app = self.app.read(cx);
        let list = servers::server_rows(app.ssh_store(LOCAL), &machine(app), &self.id);
        let list = (list.into_iter())
            .map(|row| (row.name, row.value))
            .collect();
        rows(list, cx)
    }

    fn render_lack(&mut self, way: &ServerWay, cx: &mut Context<Self>) -> Div {
        let lack = self.lack(way, cx);
        let (action, plugin) = (lack.action, way.missing.clone());
        let button = (!action.is_empty()).then(|| {
            let mend = Button::new("reach-mend").primary().label(lack.button);
            h_flex().pt(px(4.)).child(mend.on_click(
                cx.listener(move |this, _, window, cx| this.mend(&action, &plugin, window, cx)),
            ))
        });
        self.details(cx)
            .gap(px(14.))
            .child(problem_line(lack.text.into(), cx))
            .children(button)
    }

    fn render_listed(&self, way: &ServerWay, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = tf!(
            "由来源「{name}」自动列出，不可修改。",
            name = way.source.as_str()
        );
        let (source, source_id) = (way.source.clone(), way.source_id.clone());
        v_flex()
            .gap(px(14.))
            .child(div().text_xs().text_color(muted).child(note))
            .child(self.details(cx))
            .child(
                h_flex()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(
                        Button::new("reach-keep")
                            .secondary()
                            .label(tr("另存为我的主机…"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.keep_dialog(&source, window, cx)
                            })),
                    )
                    .child(
                        Button::new("reach-source")
                            .secondary()
                            .label(tr("来源设置"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // 存好以后名单由本机的 kuaid 推来
                                let saved = |_, _: &mut Window, _: &mut App| {};
                                let app = &this.app;
                                crate::source_form::open_by_id(
                                    app, LOCAL, &source_id, saved, window, cx,
                                );
                            })),
                    ),
            )
    }

    /// 「另存为我的主机…」：只问名称。
    fn keep_dialog(&self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.app.read(cx).machine_name(&self.id).to_string();
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(old.clone(), window, cx);
            state
        });
        let text: SharedString = tf!(
            "将「{name}」另存一份，可修改名称和接入设置。「{source}」中的变化不再同步到这一份。",
            name = old,
            source
        )
        .into();
        let this = cx.entity().downgrade();
        let save = {
            let name = name.clone();
            move |window: &mut Window, cx: &mut App| {
                let name = name.read(cx).value().trim().to_string();
                if name.is_empty() {
                    return;
                }
                let kept = this.update(cx, |this, cx| this.keep(&name, cx));
                if matches!(kept, Ok(true)) {
                    window.close_dialog(cx);
                }
            }
        };
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                name.focus_handle(cx).focus(window, cx);
            }
            let (enter, click) = (save.clone(), save.clone());
            let blank = name.read(cx).value().trim().is_empty();
            let label = div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child(text.clone());
            dialog
                .title(tr("另存为我的主机"))
                .w(px(440.))
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    false
                })
                .child(v_flex().gap(px(14.)).child(label).child(field(
                    tr("名称"),
                    None,
                    ui::input(&name, cx),
                    cx,
                )))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("keep-cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("keep-save")
                                .primary()
                                .label(tr("保存"))
                                .disabled(blank)
                                .on_click(move |_, window, cx| click(window, cx)),
                        ),
                )
        });
    }

    /// 另存一份，和来源没有关系了。
    fn keep(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let store = self.app.read(cx).ssh_store(LOCAL);
        // 编号由 `add_server` 起
        let Some(server) = servers::keep_server(store, &self.id, "", name) else {
            return false;
        };
        let added = (self.app).update(cx, |app, cx| app.add_server(server.into(), cx));
        if let Some(id) = &added {
            cx.emit(HostConnEvent::Kept(id.clone()));
        }
        added.is_some()
    }
}

impl Render for HostConn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let way = servers::server_way(app.ssh_store(LOCAL), &machine(app), &self.id);
        let column = v_flex().w(px(FORM_WIDTH)).max_w_full().min_w_0();
        let Some(way) = way else {
            return column;
        };
        if way.missing.is_empty() {
            self.plugins = None;
        }
        if !way.source.is_empty() {
            return column.child(self.render_listed(&way, cx));
        }
        if !way.missing.is_empty() {
            return column.child(self.render_lack(&way, cx));
        }
        let mode = Mode::Edit(self.id.clone());
        if way.id.is_empty() {
            let form = self.ssh.get_or_insert_with(|| {
                let app = self.app.clone();
                cx.new(|cx| HostForm::new(app, mode, window, cx))
            });
            return column.child(form.clone());
        }
        // 没保存的修改切到别的项再回来还在
        if self.reach.as_ref().is_none_or(|(kind, _)| *kind != way.id) {
            let form = ReachForm::open(&self.app, mode, &way.id, window, cx);
            self.reach = form.map(|form| (way.id.clone(), form));
        }
        column.children(self.reach.as_ref().map(|(_, form)| form.clone()))
    }
}
