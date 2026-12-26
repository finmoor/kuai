//! 「管理此主机 → 通知」（见 [`fr_core::notice`]）：此主机上的事发到哪。各个通知渠道的列表，添加、编辑、
//! 停用、删除、发测试通知；最近一次没发出去的写原因。
//!
//! 渠道要填的几样由提供它的插件声明，对话框里照着画（`fr_ui::plugin_form`）。

use std::collections::HashMap;

use fr_core::i18n::{tr, tr_key};
use fr_core::notice::{Board, Draft, Filled, Row, method};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::plugin_form::{self, Changed, Layout, PluginForm, Source};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

pub struct NotifyPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；还没读过是 None
    board: Option<Result<Board, String>>,
    loading: bool,
    /// 正在路上的那一份可能是改之前的，读完再读一遍
    again: bool,
    /// 正在等主机做完一个改动、发完一条测试的：按钮灰着
    busy: bool,
    /// 刚往哪个发成了测试通知
    sent: Option<String>,
}

impl NotifyPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            app,
            key: key.to_string(),
            board: None,
            loading: false,
            again: false,
            busy: false,
            sent: None,
        };
        page.load(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    fn board(&self) -> Option<&Board> {
        self.board.as_ref()?.as_ref().ok()
    }

    /// 问主机；读到之前留着上次的。
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.again = true;
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.board = Some(Err(tr("主机未连接").to_string()));
            cx.notify();
            return;
        };
        self.loading = true;
        let ask = conn.notify(method::LIST, json!({}));
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                this.board = Some(got.map_err(|err| format!("{err:#}")));
                if std::mem::take(&mut this.again) {
                    this.load(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 一个改动做完了，回的是 `board`。
    fn changed(&mut self, board: Board) {
        self.again |= self.loading;
        self.board = Some(Ok(board));
    }

    /// 让主机做一个改动（回的是改完以后的整份）；出错弹一条不自动消失的通知，再读一遍。
    fn run(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        self.busy = true;
        self.sent = None;
        let ask = conn.notify(method, params);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match got {
                    Ok(board) => this.changed(board),
                    Err(err) => {
                        log::warn!("通知渠道：{method}：{err:#}");
                        let note = fr_ui::failure::from_text(&format!("{err:#}"));
                        window.push_notification(note, cx);
                        this.load(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 往一个去处发一条测试的。没发出去的原因主机记在那一行，再读一遍就有，不另弹通知。
    fn test(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        self.busy = true;
        self.sent = None;
        let ask = conn.notify(method::TEST, json!({ "id": id }));
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match got {
                    Ok(board) => {
                        this.changed(board);
                        this.sent = Some(id);
                    }
                    Err(err) => {
                        log::warn!("测试通知：{err:#}");
                        this.load(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 添加（`id` 空着）、编辑一个。
    fn edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = self.board().cloned() else {
            return;
        };
        let page = cx.entity();
        let title = match id.is_empty() {
            true => tr("添加通知渠道"),
            false => tr("编辑通知渠道"),
        };
        let action = match id.is_empty() {
            true => tr("添加"),
            false => tr("保存"),
        };
        let id = id.to_string();
        // 表单建的时候读不了这一页（正在改着）
        let host = (self.app.clone(), self.key.clone());
        let form = cx.new(|cx| NotifyForm::new(page, host, board, &id, window, cx));
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, cx| {
            let (test, save) = (form.clone(), form.clone());
            let waiting = form.read(cx).waiting;
            dialog
                .title(title)
                .w(px(560.))
                .on_ok(|_, _, _| false)
                .child(
                    // 窗口矮时表单在里面滚，按钮留在下面
                    div()
                        .id("notify-form")
                        .max_h((room - px(210.)).max(px(200.)))
                        .overflow_y_scroll()
                        .child(form.clone()),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("notify-test-draft")
                                .ghost()
                                .label(tr("发送测试通知"))
                                .disabled(waiting)
                                .on_click(move |_, _, cx| {
                                    test.update(cx, |form, cx| form.test(cx))
                                }),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("notify-save")
                                .primary()
                                .label(action)
                                .disabled(waiting)
                                .on_click(move |_, window, cx| {
                                    save.update(cx, |form, cx| form.save(window, cx))
                                }),
                        ),
                )
        });
    }

    fn remove(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let id = row.id.clone();
        ui::confirm_in(
            tr("删除通知渠道？").to_string(),
            tf!(
                "将删除「{name}」及其设置，此操作无法撤销。",
                name = row.name.as_str()
            ),
            tr("删除"),
            true,
            window,
            cx,
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.run(method::REMOVE, json!({ "id": id }), window, cx)
                })
                .ok();
            },
        );
    }

    fn render_row(&self, index: usize, row: &Row, compact: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let tone = match row.tone {
            "ok" => theme.success,
            "warn" => theme.warning,
            "bad" => theme.danger,
            _ => muted,
        };
        let name = v_flex()
            .min_w_0()
            .child(
                ui::clipped(("notify-name", index), row.name.clone())
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                ui::clipped(("notify-channel", index), row.channel.clone())
                    .text_xs()
                    .text_color(muted),
            );
        let note = match self.sent.as_deref() == Some(row.id.as_str()) {
            true => tr("测试通知已发送").to_string(),
            false => row.note.clone(),
        };
        let state = v_flex()
            .items_start()
            .gap(px(2.))
            .child(
                div()
                    .px(px(7.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(match row.tone {
                        "" => border,
                        _ => tone.opacity(0.4),
                    })
                    .text_xs()
                    .text_color(tone)
                    .whitespace_nowrap()
                    .child(row.state.clone()),
            )
            .when(!note.is_empty(), |cell| {
                cell.child(
                    ui::clipped(("notify-note", index), note)
                        .max_w_full()
                        .text_xs()
                        .text_color(muted)
                        .test_support(),
                )
            });
        let busy = self.busy;
        let mut actions = h_flex().gap(px(2.)).justify_end();
        let button = |id: &'static str, label: &'static str| {
            Button::new((id, index))
                .small()
                .ghost()
                .label(label)
                .disabled(busy)
        };
        if row.usable {
            let (test, edit, toggle) = (row.id.clone(), row.id.clone(), row.id.clone());
            actions = actions
                .child(
                    button("notify-test", tr("测试"))
                        .on_click(cx.listener(move |this, _, _, cx| this.test(test.clone(), cx))),
                )
                .child(
                    button("notify-edit", tr("编辑")).on_click(
                        cx.listener(move |this, _, window, cx| this.edit(&edit, window, cx)),
                    ),
                )
                .child(
                    button(
                        "notify-toggle",
                        match row.enabled {
                            true => tr("停用"),
                            false => tr("启用"),
                        },
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let wanted = this.board().and_then(|board| board.toggled(&toggle));
                        if let Some(wanted) = wanted {
                            this.run(method::SET, json!(wanted), window, cx);
                        }
                    })),
                );
        }
        let gone = row.clone();
        actions = actions.child(
            button("notify-remove", tr("删除"))
                .on_click(cx.listener(move |this, _, window, cx| this.remove(&gone, window, cx))),
        );
        let kinds = ui::clipped(("notify-kinds", index), row.kinds.clone());
        if compact {
            // 放不下四列：前三样叠起来，按钮在右下（同网页）
            return h_flex()
                .items_end()
                .gap(px(12.))
                .px(px(14.))
                .py(px(8.))
                .when(index > 0, |line| line.border_t_1().border_color(border))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(name)
                        .child(kinds)
                        .child(state),
                )
                .child(div().flex_none().child(actions));
        }
        cells(
            border,
            name.into_any_element(),
            kinds.into_any_element(),
            state.into_any_element(),
            actions.into_any_element(),
        )
    }
}

/// 窗口窄过它：表格四列放不下，叠起来
const STACK_BELOW: f32 = 1000.;

/// 表格的一行：名称、通知类型、状态、按钮。
fn cells(
    border: Hsla,
    name: AnyElement,
    kinds: AnyElement,
    state: AnyElement,
    act: AnyElement,
) -> Div {
    h_flex()
        .gap(px(12.))
        .px(px(14.))
        .py(px(6.))
        .min_h(px(44.))
        .border_t_1()
        .border_color(border)
        .child(div().flex_1().min_w(px(120.)).child(name))
        .child(div().flex_1().flex_grow(2.).min_w(px(80.)).child(kinds))
        .child(div().w(px(130.)).min_w(px(110.)).child(state))
        .child(div().flex_none().w(px(212.)).child(act))
}

impl Render for NotifyPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width.as_f32() < STACK_BELOW;
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.sidebar);
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        let head = h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("通知")),
            )
            .child(
                div().flex_1().min_w_0().child(
                    ui::clipped(
                        "notify-about",
                        tr("此主机将通知发送到以下渠道，Kuai 未打开时也发送。"),
                    )
                    .text_xs()
                    .text_color(muted),
                ),
            )
            .child(
                Button::new("notify-add")
                    .small()
                    .secondary()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("添加通知渠道…"))
                    .disabled(!live || self.busy || self.board().is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.edit("", window, cx))),
            );
        let head_cell = |text: &'static str| {
            div()
                .text_xs()
                .text_color(muted)
                .whitespace_nowrap()
                .child(tr(text))
                .into_any_element()
        };
        let message = |text: String| {
            div()
                .px(px(14.))
                .py(px(12.))
                .border_t_1()
                .border_color(border)
                .text_color(muted)
                .whitespace_normal()
                .child(text)
        };
        let mut table = v_flex()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(panel)
            .text_sm();
        let some = (self.board.as_ref())
            .is_some_and(|got| matches!(got, Ok(board) if !board.destinations.is_empty()));
        if !(compact && some) {
            table = table.child(
                cells(
                    border,
                    head_cell(tr_key("名称")),
                    head_cell(tr_key("通知类型")),
                    head_cell(tr_key("状态")),
                    div().into_any_element(),
                )
                .min_h(px(32.))
                .border_t_0(),
            );
        }
        match &self.board {
            None => table = table.child(message(tr("正在读取…").to_string())),
            Some(Err(err)) => table = table.child(message(err.clone())),
            Some(Ok(board)) if board.destinations.is_empty() => {
                table = table.child(message(tr("暂无通知渠道").to_string()))
            }
            Some(Ok(board)) => {
                let rows: Vec<Div> = (board.view().iter().enumerate())
                    .map(|(index, row)| self.render_row(index, row, compact, cx))
                    .collect();
                table = table.children(rows);
            }
        }
        v_flex().gap(px(16.)).child(head).child(table)
    }
}

/// 添加、编辑的对话框里的表单。
struct NotifyForm {
    page: Entity<NotifyPage>,
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    board: Board,
    draft: Draft,
    name: Entity<InputState>,
    /// 各种渠道要填的：选过的才建，换来换去填着的都在
    forms: HashMap<String, Entity<PluginForm>>,
    /// 正在存、正在发测试的
    waiting: bool,
    /// 按钮上面的一句：没填对、没存成、没发出去；发成了测试通知（真是好消息）
    said: Option<(bool, SharedString)>,
    _subscriptions: Vec<Subscription>,
}

impl NotifyForm {
    fn new(
        page: Entity<NotifyPage>,
        (app, key): (Entity<AppState>, String),
        board: Board,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = board.draft(id);
        let name = cx.new(|cx| InputState::new(window, cx));
        if !draft.name.is_empty() {
            let text = draft.name.clone();
            name.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        let typed = cx.subscribe(&name, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.quiet(cx);
            }
        });
        let picked = draft.channel.clone();
        let mut form = Self {
            page,
            app,
            key,
            board,
            draft,
            name,
            forms: HashMap::new(),
            waiting: false,
            said: None,
            _subscriptions: vec![typed],
        };
        form.pick(&picked, window, cx);
        form
    }

    /// 改了什么：上一次的那句收掉。
    fn quiet(&mut self, cx: &mut Context<Self>) {
        if self.said.take().is_some() {
            cx.notify();
        }
    }

    /// 选一种渠道。
    fn pick(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.channel = key.to_string();
        self.said = None;
        if let Some(one) = self.draft.channels.iter().find(|one| one.key == key) {
            let unnamed = one.unnamed.clone();
            (self.name).update(cx, |state, cx| state.set_placeholder(unnamed, window, cx));
        }
        let channel = key
            .split_once('/')
            .and_then(|(plugin, id)| self.board.channel(plugin, id));
        if let Some(channel) = channel
            && !self.forms.contains_key(key)
        {
            let kept = (self.board.destinations.iter()).find(|one| {
                !self.draft.id.is_empty()
                    && one.id == self.draft.id
                    && one.plugin == channel.plugin
                    && one.channel == channel.id
            });
            let (values, set) = match kept {
                Some(one) => (one.values.clone(), one.set.clone()),
                None => Default::default(),
            };
            let fields = channel.fields.clone();
            let (app, host) = (self.app.clone(), self.key.clone());
            let source = Source::of("notify", key, &self.draft.id);
            let form = cx.new(|cx| {
                PluginForm::new(&fields, &values, &set, Layout::Beside, window, cx).on_host(
                    &app,
                    &host,
                    Some(source),
                    true,
                    cx,
                )
            });
            self._subscriptions
                .push(cx.subscribe(&form, |this, _, _: &Changed, cx| this.quiet(cx)));
            self.forms.insert(key.to_string(), form);
        }
        cx.notify();
    }

    fn filled(&self, cx: &App) -> Filled {
        Filled {
            id: self.draft.id.clone(),
            name: self.name.read(cx).value().to_string(),
            channel: self.draft.channel.clone(),
            typed: (self.forms.get(&self.draft.channel))
                .map(|form| form.read(cx).typed(cx))
                .unwrap_or_default(),
            kinds: (self.draft.kinds.iter().filter(|one| one.on))
                .map(|one| one.id.clone())
                .collect(),
        }
    }

    /// 填好的收成一个去处，问主机；没填对的写原因。
    fn ask(
        &mut self,
        method: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<impl Future<Output = anyhow::Result<Board>> + use<>> {
        if self.waiting {
            return None;
        }
        self.said = None;
        cx.notify();
        let wanted = match self.board.build(&self.filled(cx)) {
            Ok(wanted) => wanted,
            Err(problem) => {
                self.said = Some((false, problem.into()));
                return None;
            }
        };
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.said = Some((false, tr("主机未连接").into()));
            return None;
        };
        self.waiting = true;
        Some(conn.notify(
            method,
            match method {
                method::TEST => json!({ "destination": wanted }),
                _ => json!(wanted),
            },
        ))
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.ask(method::TEST, cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.waiting = false;
                this.said = Some(match got {
                    Ok(_) => (true, tr("测试通知已发送").into()),
                    Err(err) => (false, format!("{err:#}").into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.ask(method::SET, cx) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                this.waiting = false;
                match got {
                    Ok(board) => {
                        this.page.update(cx, |page, cx| {
                            page.board = Some(Ok(board));
                            page.sent = None;
                            cx.notify();
                        });
                        window.close_dialog(cx);
                    }
                    Err(err) => this.said = Some((false, format!("{err:#}").into())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for NotifyForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, secondary, background) = (
            theme.muted_foreground,
            theme.border,
            theme.secondary,
            theme.background,
        );
        let (success, danger) = (theme.success, theme.danger);
        let channels = h_flex()
            .flex_wrap()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(ui::RADIUS))
            .bg(secondary)
            .children(
                (self.draft.channels.iter().enumerate()).map(|(index, one)| {
                    let on = one.key == self.draft.channel;
                    let key = one.key.clone();
                    div()
                        .id(("notify-type", index))
                        .h(px(26.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .when(on, |b| b.bg(background).shadow_xs())
                        .when(!on, |b| b.text_color(muted))
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.pick(&key, window, cx)),
                        )
                        .child(one.name.clone())
                }),
            );
        let kinds: Vec<Div> = (self.draft.kinds.iter().enumerate())
            .map(|(index, one)| {
                h_flex()
                    .w(relative(0.5))
                    .gap(px(7.))
                    .pr(px(12.))
                    .min_w_0()
                    .child(
                        Checkbox::new(("notify-kind", index))
                            .label(one.name.clone())
                            .checked(one.on)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                if let Some(kind) = this.draft.kinds.get_mut(index) {
                                    kind.on = *on;
                                }
                                this.said = None;
                                cx.notify();
                            })),
                    )
                    .when(!one.plugin.is_empty(), |row| {
                        row.child(
                            ui::clipped(("notify-kind-from", index), one.plugin.clone())
                                .px(px(7.))
                                .rounded(px(9.))
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .text_color(muted),
                        )
                    })
            })
            .collect();
        v_flex()
            .gap(px(10.))
            .text_sm()
            .child(plugin_form::row(
                tr("种类"),
                false,
                h_flex().child(channels),
                cx,
            ))
            .child(plugin_form::row(
                tr("名称"),
                false,
                Input::new(&self.name),
                cx,
            ))
            .children(self.forms.get(&self.draft.channel).cloned())
            .child(
                div()
                    .pt(px(6.))
                    .text_xs()
                    .text_color(muted)
                    .child(tr("通知类型")),
            )
            .child(h_flex().flex_wrap().gap_y(px(8.)).children(kinds))
            .children(self.said.clone().map(|(good, text)| {
                div()
                    .id(match good {
                        true => "notify-good",
                        false => "notify-bad",
                    })
                    .test_support()
                    .text_color(match good {
                        true => success,
                        false => danger,
                    })
                    .whitespace_normal()
                    .child(text)
            }))
    }
}
