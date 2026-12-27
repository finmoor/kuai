//! 主机来源（插件的 `[[hosts]]`）的设置：插件要填的在前，它列的用 SSH 连的再填默认的用户名、密钥。存下以后来源
//! 马上再列一次。

use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::plugins::HostSource;
use fr_core::store::Key;
use fr_core::tf;
use fr_front::remote::{self, SourceForm};
use fr_ui::app_state::AppState;
use fr_ui::leave::{self, Filling, Leave};
use fr_ui::machines::LOCAL;
use fr_ui::plugin_form::{self, Changed, Layout, PluginForm, Source};
use fr_ui::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 存好以后做的事：收到再列过一次的来源。
type Saved = Rc<dyn Fn(HostSource, &mut Window, &mut App)>;

struct SourceDialog {
    app: Entity<AppState>,
    /// 名单在哪台主机上（设备键）
    home: String,
    /// 打开时的样子：开着的时候又列了一次也照它
    raw: HostSource,
    form: SourceForm,
    cells: Entity<PluginForm>,
    /// 「默认用户名」
    user: Entity<InputState>,
    /// 「默认密钥」
    key: Option<String>,
    keys: Vec<Key>,
    error: Option<String>,
    saving: bool,
    saved: Saved,
    _subscriptions: Vec<Subscription>,
}

/// 先向主机 `home` 读一次来源 `id`，再打开它的设置。
pub fn open_by_id(
    app: &Entity<AppState>,
    home: &str,
    id: &str,
    saved: impl Fn(HostSource, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(conn) = app.read(cx).live_conn(home) else {
        window.push_notification(fr_ui::failure::from_text(tr("主机未连接")), cx);
        return;
    };
    let (app, home, ask) = (app.clone(), home.to_string(), conn.plugin_source(id, false));
    window
        .spawn(cx, async move |cx| {
            let got = ask.await;
            cx.update(|window, cx| match got {
                Ok(raw) => open(&app, &home, raw, saved, window, cx),
                Err(err) => {
                    window.push_notification(fr_ui::failure::from_text(&format!("{err:#}")), cx)
                }
            })
            .ok();
        })
        .detach();
}

pub fn open(
    app: &Entity<AppState>,
    home: &str,
    raw: HostSource,
    saved: impl Fn(HostSource, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let form = remote::source_form(&raw);
    let title = form.title.clone();
    let view = cx.new(|cx| {
        let id = raw.found.id.clone();
        let cells = cx.new(|cx| {
            PluginForm::of_cells(form.cells.clone(), Layout::Beside, window, cx).on_host(
                app,
                home,
                Some(Source::of("hosts", &id, &id)),
                true,
                cx,
            )
        });
        let me = fr_core::ssh::local_user();
        let hint = match home == LOCAL && !me.is_empty() {
            true => tf!("留空使用本机用户名 {user}", user = me),
            false => tf!(
                "留空使用 {home} 的用户名",
                home = app.read(cx).machine_name(home)
            ),
        };
        let user = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(hint);
            state.set_value(form.user.clone(), window, cx);
            state
        });
        let subscriptions = vec![
            cx.subscribe(&cells, |this: &mut SourceDialog, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
            cx.subscribe(&user, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        SourceDialog {
            app: app.clone(),
            home: home.to_string(),
            raw,
            cells,
            user,
            key: Some(form.key.clone()).filter(|key| !key.is_empty()),
            keys: app.read(cx).ssh_keys(home),
            form,
            error: None,
            saving: false,
            saved: Rc::new(saved),
            _subscriptions: subscriptions,
        }
    });
    let leave = {
        let view = view.clone();
        Leave::new(move |cx| view.read(cx).filling(cx))
    };
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let form = view.read(cx);
            let focus =
                (form.cells.read(cx).first_focus(cx)).unwrap_or_else(|| form.user.focus_handle(cx));
            focus.focus(window, cx);
        }
        let saving = view.read(cx).saving;
        let (enter, click) = (view.clone(), view.clone());
        leave
            .on(dialog, cx)
            .title(title.clone())
            .w(px(520.))
            .on_ok(move |_, window, cx| {
                enter.update(cx, |this, cx| this.save(window, cx));
                false
            })
            .child(view.clone())
            .footer(
                DialogFooter::new().child(leave.button("cancel", cx)).child(
                    Button::new("ok")
                        .primary()
                        .label(tr("保存"))
                        .loading(saving)
                        .disabled(saving)
                        .on_click(move |_, window, cx| {
                            click.update(cx, |this, cx| this.save(window, cx))
                        }),
                ),
            )
    });
}

impl SourceDialog {
    /// 填到哪了，见 [`Leave`]。
    fn filling(&self, cx: &App) -> Filling {
        Filling {
            changed: self.cells.read(cx).edited(cx)
                || self.user.read(cx).value() != self.form.user.as_str()
                || self.key.as_deref().unwrap_or_default() != self.form.key,
            saving: self.saving,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let user = self.user.read(cx).value().to_string();
        let typed = self.cells.read(cx).typed(cx);
        let key = self.key.clone().unwrap_or_default();
        let set = match remote::source_set(&self.raw, &typed, &user, &key) {
            Ok(set) => set,
            Err(err) => {
                self.error = Some(err);
                return cx.notify();
            }
        };
        let Some(conn) = self.app.read(cx).live_conn(&self.home) else {
            self.error = Some(tr("主机未连接").to_string());
            return cx.notify();
        };
        self.saving = true;
        let ask = conn.plugin_source_set(&set);
        let ask = async move { ask.await.map_err(|err| format!("{err:#}")) };
        leave::wait(ask, window, cx, |this, got, window, cx| {
            this.saving = false;
            match got {
                Ok(one) => {
                    let saved = this.saved.clone();
                    window.close_dialog(cx);
                    window.defer(cx, move |window, cx| saved(one, window, cx));
                }
                Err(err) => this.error = Some(err),
            }
            window.refresh();
            cx.notify();
        });
        window.refresh();
        cx.notify();
    }
}

impl Render for SourceDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let login = self.form.login.then(|| {
            let this = cx.entity().downgrade();
            let key = crate::ssh::key_picker(
                "source-key",
                &self.keys,
                self.key.as_deref(),
                crate::ssh::key_fallback(),
                move |to, _, cx| {
                    this.update(cx, |this, cx| {
                        this.key = to;
                        cx.notify();
                    })
                    .ok();
                },
                cx,
            );
            v_flex()
                .gap(px(10.))
                .child(plugin_form::row(
                    tr("默认用户名"),
                    false,
                    ui::input(&self.user, cx),
                    cx,
                ))
                .child(plugin_form::row(
                    tr("默认密钥"),
                    false,
                    h_flex().w_full().child(key),
                    cx,
                ))
        });
        v_flex()
            // 焦点的外框画在框外面，留出位置免得被裁掉
            .pt(px(4.))
            .gap(px(10.))
            .child(
                div()
                    .id("source-settings")
                    .m(px(-4.))
                    .p(px(4.))
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .gap(px(10.))
                            .when(!self.form.cells.is_empty(), |list| {
                                list.child(self.cells.clone())
                            })
                            .children(login),
                    ),
            )
            .children(self.error.clone().map(|text| {
                div()
                    .id("source-settings-error")
                    .test_support()
                    .text_size(ui::text_px(13.))
                    .text_color(danger)
                    .whitespace_normal()
                    .child(text)
            }))
    }
}
