//! 插件页的「设置」：清单里声明的几样照着画（[`fr_ui::plugin_form`]），存到主机上。

use fr_core::i18n::tr;
use fr_core::plugins::Settings;
use fr_ui::plugin_form::{Changed, Layout, PluginForm};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

struct SettingsDialog {
    form: Entity<PluginForm>,
    /// 没填对的是哪一项
    error: Option<String>,
    _changed: Subscription,
}

/// 打开对话框。`save` 收到的是填好的值（密码类空着的不带，主机照存着的）。
pub fn open(
    settings: Settings,
    save: impl Fn(fr_core::form::Values, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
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
        });
        let changed = cx.subscribe(&form, |this: &mut SettingsDialog, _, _: &Changed, cx| {
            this.error = None;
            cx.notify();
        });
        SettingsDialog {
            form,
            error: None,
            _changed: changed,
        }
    });
    let save = std::rc::Rc::new(save);
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false)
            && let Some(input) = view.read(cx).form.read(cx).input(0).cloned()
        {
            input.focus_handle(cx).focus(window, cx);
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
        let enter = submit.clone();
        dialog
            .title(settings.title.clone())
            .w(px(520.))
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .child(view.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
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
            .gap(px(10.))
            .child(
                div()
                    .id("plugin-settings")
                    // 焦点的外框画在框外面，留出位置免得被裁掉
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
