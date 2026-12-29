//! 「管理此主机 → 通知」（见 [`fr_core::notice`]）：此主机上的事发到哪。各个通知渠道的列表，添加、编辑、
//! 停用、删除、发测试通知；最近一次没发出去的写原因。
//!
//! 渠道要填的几样由提供它的插件声明，对话框里照着画（`fr_ui::plugin_form`）。

use std::collections::HashMap;

use fr_core::i18n::tr;
use fr_core::ledger::{self, Class};
use fr_core::notice::{Board, Draft, Filled, Row, method};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::plugin_form::{self, Changed, Layout, PluginForm, Source};
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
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
                        log::warn!("Notification channel {method} failed: {err:#}");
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
                        log::warn!("Test notification failed: {err:#}");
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
        let body = tf!(
            "将删除「{name}」及其设置，此操作无法撤销。",
            name = row.name.as_str()
        );
        let key = ledger::key(ledger::CHANNEL, &id);
        let body = fr_ui::sync::with_also(&self.app, &self.key, &key, body, cx);
        ui::confirm_in(
            tr("删除通知渠道？").to_string(),
            body,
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

    fn render_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let look = lay::Look::of(cx);
        let busy = self.busy;
        // 右边那一格：测试通知发出去了、没发出去和原因；平常的不写
        let sent = self.sent.as_deref() == Some(row.id.as_str());
        let bad = !matches!(row.tone, "ok" | "");
        let mut parts: Vec<String> = Vec::new();
        match (sent, bad) {
            (true, _) => parts.push(tr("测试通知已发送").to_string()),
            (false, true) => parts.push(row.state.clone()),
            (false, false) => {}
        }
        if !sent && !row.note.is_empty() {
            parts.push(row.note.clone());
        }
        let said = (!parts.is_empty()).then(|| {
            ui::clipped(("notify-note", index), parts.join(" · "))
                .test_support()
                .flex_shrink(1.)
                .max_w(px(280.))
                .text_size(ui::text_px(12.5))
                .text_color(match (sent, row.tone) {
                    (false, "bad") => look.danger,
                    (false, "warn") => look.warning,
                    _ => look.muted,
                })
        });
        let tools = row.usable.then(|| {
            let (test, toggle) = (row.id.clone(), row.id.clone());
            h_flex()
                .flex_none()
                .gap(px(12.))
                .child(
                    prefs::button(("notify-test", index), tr("测试"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.test(test.clone(), cx))),
                )
                .child(
                    Switch::new(("notify-toggle", index))
                        .small()
                        .accessibility_label(row.name.clone())
                        .checked(row.enabled)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _: &bool, window, cx| {
                            let wanted = this.board().and_then(|board| board.toggled(&toggle));
                            if let Some(wanted) = wanted {
                                this.run(method::SET, json!(wanted), window, cx);
                            }
                        })),
                )
        });
        let (page, gone) = (cx.entity().downgrade(), row.clone());
        let more = Button::new(("notify-more", index))
            .ghost()
            .small()
            .icon(ui::icon(IconName::Ellipsis))
            .tooltip(tr("更多"))
            .disabled(busy)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (edit_on, edit) = (page.clone(), gone.id.clone());
                let (remove_on, gone) = (page.clone(), gone.clone());
                let item = |id: &'static str, text: &'static str, red: bool| {
                    PopupMenuItem::element(move |_, cx| {
                        div()
                            .id(id)
                            .test_support()
                            .when(red, |item| item.text_color(cx.theme().danger))
                            .child(text)
                    })
                };
                menu.min_w(px(130.))
                    .when(gone.usable, |menu| {
                        menu.item(item("notify-edit", tr("编辑…"), false).on_click(
                            move |_, window, cx| {
                                edit_on
                                    .update(cx, |page, cx| page.edit(&edit, window, cx))
                                    .ok();
                            },
                        ))
                        .separator()
                    })
                    .item(item("notify-remove", tr("删除…"), true).on_click(
                        move |_, window, cx| {
                            remove_on
                                .update(cx, |page, cx| page.remove(&gone, window, cx))
                                .ok();
                        },
                    ))
            });
        let small = [row.channel.as_str(), row.kinds.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        prefs::list_row(("notify-row", index), cx)
            .child(lay::words(
                ("notify-name", index),
                row.name.clone(),
                small,
                look,
            ))
            .children(said)
            .children(tools)
            .child(more)
            .into_any_element()
    }
}

impl Render for NotifyPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        let add = lay::create("notify-add", tr("添加通知渠道…"))
            .disabled(!live || self.busy || self.board().is_none())
            .on_click(cx.listener(|this, _, window, cx| this.edit("", window, cx)));
        let sync = fr_ui::sync::pill(&self.app, &self.key, Class::Notify, cx);
        let head = lay::page_head(
            tr("通知"),
            tr("此主机将通知发送到以下渠道，Kuai 未打开时也发送。"),
            h_flex().flex_none().gap(px(6.)).children(sync).child(add),
            cx,
        );
        let rows: Vec<AnyElement> = match &self.board {
            None => vec![prefs::nothing(tr("正在读取…"), cx)],
            Some(Err(err)) => vec![prefs::nothing(err.clone(), cx)],
            Some(Ok(board)) if board.destinations.is_empty() => {
                vec![prefs::nothing(tr("暂无通知渠道"), cx)]
            }
            Some(Ok(board)) => (board.view().iter().enumerate())
                .map(|(index, row)| self.render_row(index, row, cx))
                .collect(),
        };
        let list = prefs::list(rows, cx).into_any_element();
        prefs::page("host-notify", head, prefs::WIDE, None, [list])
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
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let channels =
            ui::segs(cx)
                .flex_wrap()
                .children(
                    (self.draft.channels.iter().enumerate()).map(|(index, one)| {
                        let on = one.key == self.draft.channel;
                        let key = one.key.clone();
                        ui::seg(("notify-type", index), one.name.clone(), on, cx).on_click(
                            cx.listener(move |this, _, window, cx| this.pick(&key, window, cx)),
                        )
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
                                .text_size(ui::text_px(12.))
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
                ui::input(&self.name, cx),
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
                        true => muted,
                        false => danger,
                    })
                    .whitespace_normal()
                    .child(text)
            }))
    }
}
