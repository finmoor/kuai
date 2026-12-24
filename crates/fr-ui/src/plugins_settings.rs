//! 插件的「设置」：清单里声明的几样照着画（[`crate::plugin_form`]），存到主机上。

use crate::app_state::AppState;
use crate::leave::{self, Filling, Leave};
use crate::plugin_form::{Changed, Layout, PluginForm, Source};
use crate::ui;
use fr_core::form::Values;
use fr_core::i18n::tr;
use fr_core::plugins::{Settings, Using};
use fr_front::store::using_note;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::plugin_host::After;

/// 存到主机上；没成的回原因。
type Save = Box<dyn Fn(Values, &mut App) -> Task<Result<(), String>>>;

struct SettingsDialog {
    form: Entity<PluginForm>,
    /// 没填对的是哪一项，没存成的原因
    error: Option<String>,
    saving: bool,
    save: Save,
    after: Option<After>,
    /// 写在「保存」左边：存了会断开哪些
    note: String,
    _changed: Subscription,
}

/// 打开插件 `name` 的对话框，它在主机 `at`（应用状态、设备键）上。`using` 是它正开着的；`save` 收到的是填好的
/// 值（密码类空着的不带，主机照存着的）；`after` 是关了以后（存好了、没改）接着做的。
#[allow(clippy::too_many_arguments)]
pub fn open(
    at: (Entity<AppState>, String),
    name: &str,
    settings: Settings,
    using: impl Future<Output = Using> + 'static,
    save: impl Fn(Values, &mut App) -> Task<Result<(), String>> + 'static,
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
            saving: false,
            save: Box::new(save),
            after: after.clone(),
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
    let leave = {
        let view = view.clone();
        Leave::new(move |cx| {
            let this = view.read(cx);
            Filling {
                changed: this.form.read(cx).edited(cx),
                saving: this.saving,
            }
        })
        .then(move |window, cx| {
            if let Some(after) = &after {
                after(window, cx);
            }
        })
    };
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false)
            && let Some(input) = view.read(cx).form.read(cx).first_focus(cx)
        {
            input.focus(window, cx);
        }
        let (enter, submit) = (view.clone(), view.clone());
        let warning = cx.theme().warning;
        let (note, saving) = (view.read(cx).note.clone(), view.read(cx).saving);
        leave
            .on(dialog, cx)
            .title(settings.title.clone())
            .w(px(520.))
            .on_ok(move |_, window, cx| {
                enter.update(cx, |this, cx| this.submit(window, cx));
                false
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
                    .child(leave.button("cancel", cx))
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tr("保存"))
                            .disabled(saving)
                            .on_click(move |_, window, cx| {
                                submit.update(cx, |this, cx| this.submit(window, cx))
                            }),
                    ),
            )
    });
}

impl SettingsDialog {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        cx.notify();
        let values = match self.form.read(cx).submit(cx) {
            Ok(values) => values,
            Err(err) => return self.error = Some(err),
        };
        (self.saving, self.error) = (true, None);
        let asking = (self.save)(values, cx);
        leave::wait(asking, window, cx, |this, got, window, cx| {
            this.saving = false;
            cx.notify();
            match got {
                Ok(()) => {
                    window.close_dialog(cx);
                    if let Some(after) = this.after.clone() {
                        window.defer(cx, move |window, cx| after(window, cx));
                    }
                }
                Err(err) => this.error = Some(err),
            }
        });
    }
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
                    .aria_label(text.clone())
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(text)
            }))
    }
}
