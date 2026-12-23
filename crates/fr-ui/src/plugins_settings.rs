//! 插件的「设置」：清单里声明的几样照着画（[`crate::plugin_form`]），存到主机上。

use std::rc::Rc;

use crate::app_state::AppState;
use crate::plugin_form::{Changed, Layout, PluginForm, Source};
use crate::ui;
use fr_core::i18n::tr;
use fr_core::plugins::{Settings, Using};
use fr_front::store::using_note;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::plugin_host::After;

struct SettingsDialog {
    form: Entity<PluginForm>,
    /// 没填对的是哪一项
    error: Option<String>,
    /// 写在「保存」左边：存了会断开哪些
    note: String,
    _changed: Subscription,
}

/// 打开插件 `name` 的对话框，它在主机 `at`（应用状态、设备键）上。`using` 是它正开着的；`save` 收到的是填好的
/// 值（密码类空着的不带，主机照存着的）；`after` 是没存就关了以后接着做的。
#[allow(clippy::too_many_arguments)]
pub fn open(
    at: (Entity<AppState>, String),
    name: &str,
    settings: Settings,
    using: impl Future<Output = Using> + 'static,
    save: impl Fn(fr_core::form::Values, &mut Window, &mut App) + 'static,
    after: Option<After>,
    window: &mut Window,
    cx: &mut App,
) {
    let (app, key) = at;
    // 它自己就是密钥来源的：设置里的密码不能再向它取
    let refs = (app.read(cx).live_conn(&key)).is_some_and(|conn| {
        (fr_front::view::tabs(&conn.hello.machine, "secret").iter()).all(|one| one.plugin != name)
    });
    let source = Source {
        plugin: name.to_string(),
        of: "setting".to_string(),
        saved: String::new(),
    };
    let view = cx.new(|cx| {
        let form = cx.new(|cx| {
            PluginForm::new(
                &settings.fields,
                &settings.values,
                &settings.set,
                Layout::Beside,
                window,
                cx,
            )
            .on_host(&app, &key, Some(source), refs, cx)
        });
        let changed = cx.subscribe(&form, |this: &mut SettingsDialog, _, _: &Changed, cx| {
            this.error = None;
            cx.notify();
        });
        SettingsDialog {
            form,
            error: None,
            note: String::new(),
            _changed: changed,
        }
    });
    view.update(cx, |_, cx| {
        cx.spawn_in(window, async move |this, cx| {
            let note = using_note(&using.await);
            this.update_in(cx, |this, window, _| {
                this.note = note;
                window.refresh();
            })
            .ok();
        })
        .detach();
    });
    let save = Rc::new(save);
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false)
            && let Some(input) = view.read(cx).form.read(cx).first_focus(cx)
        {
            input.focus(window, cx);
        }
        let submit = {
            let (view, save) = (view.clone(), save.clone());
            move |window: &mut Window, cx: &mut App| {
                let form = view.read(cx).form.clone();
                match form.read(cx).submit(cx) {
                    Ok(values) => {
                        window.close_dialog(cx);
                        save(values, window, cx);
                    }
                    Err(err) => view.update(cx, |this, cx| {
                        this.error = Some(err);
                        cx.notify();
                    }),
                }
            }
        };
        let leave = {
            let after = after.clone();
            move |window: &mut Window, cx: &mut App| {
                if let Some(after) = after.clone() {
                    window.defer(cx, move |window, cx| after(window, cx));
                }
            }
        };
        let (enter, cancel) = (submit.clone(), leave.clone());
        let warning = cx.theme().warning;
        let note = view.read(cx).note.clone();
        dialog
            .title(settings.title.clone())
            .w(px(520.))
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .on_cancel(move |_, window, cx| {
                cancel(window, cx);
                true
            })
            .child(view.clone())
            .footer(
                DialogFooter::new()
                    .when(!note.is_empty(), |footer| {
                        footer.child(
                            div()
                                .id("plugin-settings-note")
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .self_center()
                                .text_size(ui::text_px(13.))
                                .text_color(warning)
                                .child(note),
                        )
                    })
                    .child(Button::new("cancel").label(tr("取消")).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            leave(window, cx);
                        },
                    ))
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tr("保存"))
                            .on_click(move |_, window, cx| submit(window, cx)),
                    ),
            )
    });
}

impl Render for SettingsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        v_flex()
            // 焦点的外框画在框外面，留出位置免得被裁掉：对话框在标题下面裁一次，滚动区自己裁一次
            .pt(px(4.))
            .gap(px(10.))
            .child(
                div()
                    .id("plugin-settings")
                    .m(px(-4.))
                    .p(px(4.))
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(self.form.clone()),
            )
            .children(self.error.clone().map(|text| {
                div()
                    .id("plugin-settings-error")
                    .test_support()
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(text)
            }))
    }
}
