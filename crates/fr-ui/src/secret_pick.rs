//! 从密钥来源（插件的 `[[secret]]`）挑一条：只记下是哪一条，用到时由主机去取。

use std::rc::Rc;
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::plugins::{SecretItem, SecretsAsk};
use fr_core::tf;
use fr_front::form::{self, SecretList, SecretRow};
use fr_front::view::ViewTab;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::ui;

/// 有的来源（命令行工具）问一次要一两秒：打字时等停一下再问
const TYPING: Duration = Duration::from_millis(300);

type Use = Rc<dyn Fn(String, &mut Window, &mut App)>;

struct SecretPick {
    app: Entity<AppState>,
    key: String,
    source: ViewTab,
    query: Entity<InputState>,
    found: Option<Result<Vec<SecretItem>, String>>,
    /// 点过的、打开时写着的
    picked: String,
    chosen: String,
    asking: Option<Task<()>>,
    done: Use,
    _typed: Subscription,
}

/// 打开对话框：`chosen` 是现在写着的那一条；挑好了把名字交给 `done`。
pub fn open(
    app: &Entity<AppState>,
    key: &str,
    source: ViewTab,
    chosen: String,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let title: SharedString = tf!("从 {name} 获取密码", name = source.name.as_str()).into();
    let view = cx.new(|cx| {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索条目")));
        let typed = cx.subscribe_in(
            &query,
            window,
            |this: &mut SecretPick, _, event, window, cx| match event {
                InputEvent::Change => this.load(true, cx),
                InputEvent::PressEnter { .. } => this.take(window, cx),
                _ => {}
            },
        );
        let mut this = SecretPick {
            app: app.clone(),
            key: key.to_string(),
            source,
            query,
            found: None,
            picked: chosen.clone(),
            chosen,
            asking: None,
            done: Rc::new(done),
            _typed: typed,
        };
        this.load(false, cx);
        this
    });
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            let input = view.read(cx).query.clone();
            input.focus_handle(cx).focus(window, cx);
        }
        let none = view.read(cx).list(cx).picked.is_empty();
        let take = view.clone();
        dialog
            .title(title.clone())
            .w(px(460.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tr("使用"))
                            .disabled(none)
                            .on_click(move |_, window, cx| {
                                take.update(cx, |this, cx| this.take(window, cx))
                            }),
                    ),
            )
    });
}

impl SecretPick {
    fn list(&self, cx: &App) -> SecretList {
        let query = self.query.read(cx).value();
        let items = self.found.as_ref().and_then(|found| found.as_ref().ok());
        match items {
            Some(items) => form::secret_list(items, &query, &self.picked, &self.chosen),
            None => SecretList::default(),
        }
    }

    fn load(&mut self, typing: bool, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().trim().to_string();
        if self.found.as_ref().is_some_and(Result::is_err) {
            self.found = None;
        }
        self.asking = Some(cx.spawn(async move |this, cx| {
            if typing && !query.is_empty() {
                cx.background_executor().timer(TYPING).await;
            }
            let Ok(asking) = this.update(cx, |this, cx| {
                let conn = this.app.read(cx).live_conn(&this.key);
                conn.map(|conn| {
                    conn.plugin_secrets(&SecretsAsk {
                        secret: this.source.key.clone(),
                        query,
                    })
                })
            }) else {
                return;
            };
            let found = match asking {
                None => Err(tr("主机未连接").to_string()),
                Some(asking) => (asking.await)
                    .map(|found| found.items)
                    .map_err(|err| format!("{err:#}")),
            };
            this.update(cx, |this, cx| {
                this.found = Some(found);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.list(cx).picked;
        if name.is_empty() {
            return;
        }
        window.close_dialog(cx);
        let done = self.done.clone();
        window.defer(cx, move |window, cx| done(name, window, cx));
    }

    fn render_row(
        &self,
        index: usize,
        row: SecretRow,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, active, accent) = (
            theme.muted_foreground,
            theme.list_hover,
            ui::tones(cx).select_pop,
            theme.link,
        );
        let SecretRow {
            name,
            label,
            detail,
        } = row;
        let picked = name.clone();
        h_flex()
            .id(("secret-item", index))
            .test_support()
            .w_full()
            .min_h(px(46.))
            .px(px(10.))
            .py(px(4.))
            .gap(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(on, |row| row.bg(active))
            .when(!on, |row| row.hover(|s| s.bg(hover)))
            .child(
                Icon::new(IconName::KeyRound)
                    .size(px(15.))
                    .flex_none()
                    .text_color(if on { accent } else { muted }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::clipped_with_tip(("secret-name", index), label, name)
                            .text_size(ui::text_px(13.5))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .when(!detail.is_empty(), |cell| {
                        cell.child(
                            ui::clipped(("secret-detail", index), detail)
                                .text_xs()
                                .text_color(muted),
                        )
                    }),
            )
            .when(on, |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .size(px(15.))
                        .flex_none()
                        .text_color(accent),
                )
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.picked = picked.clone();
                cx.notify();
                window.refresh();
                if event.click_count() > 1 {
                    this.take(window, cx);
                }
            }))
            .into_any_element()
    }
}

impl Render for SecretPick {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let middle = |child: AnyElement| {
            v_flex()
                .h(px(236.))
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(child)
        };
        let body = match &self.found {
            None => middle(crate::marks::sticks(16.).into_any_element()).into_any_element(),
            Some(Err(err)) => middle(
                div()
                    .whitespace_normal()
                    .child(err.clone())
                    .into_any_element(),
            )
            .child(
                Button::new("secret-again")
                    .secondary()
                    .small()
                    .label(tr("重试"))
                    .on_click(cx.listener(|this, _, _, cx| this.load(false, cx))),
            )
            .into_any_element(),
            Some(Ok(_)) => {
                let SecretList { rows, picked } = self.list(cx);
                match rows.is_empty() {
                    true => {
                        middle(div().child(tr("暂无条目")).into_any_element()).into_any_element()
                    }
                    false => {
                        let rows: Vec<AnyElement> = (rows.into_iter().enumerate())
                            .map(|(index, row)| {
                                let on = row.name == picked;
                                self.render_row(index, row, on, cx)
                            })
                            .collect();
                        v_flex()
                            .id("secret-list")
                            .h(px(236.))
                            .mx(px(-4.))
                            .overflow_y_scroll()
                            .children(rows)
                            .into_any_element()
                    }
                }
            }
        };
        v_flex()
            .gap(px(8.))
            .child(ui::search_field(&self.query, cx))
            .child(body)
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("仅保存条目名称，使用时读取密码。")),
            )
    }
}
