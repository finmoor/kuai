//! 插件做到一半要人填的（插件的 `host.ask`：验证码、确认证书、选一样）：在最前面的窗口里弹对话框，一个个来。
//! 写明是哪个插件在问；标题、说明、要填的几格由插件给。
//!
//! 引起提问的那件事结束了（做完、取消、断线），还没答的跟着收起来。

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use fr_channel::{FormAsk, FormEvent, FormOwner};
use fr_core::i18n::tr;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::plugin_form::{Changed, Layout, PluginForm};
use fr_ui::plugin_work;
use fr_ui::ui;
use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 等界面处理的。
pub type Forms = UnboundedReceiver<FormEvent>;

/// 交给界面的口子：处理函数一个进程只能登记一次，测试每次换一个口子。
static SEND: Mutex<Option<UnboundedSender<FormEvent>>> = Mutex::new(None);

/// 程序启动时调用：登记处理函数，返回界面这头接收的口子。
pub fn init() -> Forms {
    let (tx, rx) = mpsc::unbounded();
    let first = SEND.lock().unwrap().replace(tx).is_none();
    if first {
        fr_channel::init_forms(|event| {
            if let Some(tx) = &*SEND.lock().unwrap() {
                // 界面没了：丢掉，那件事结束时 kuaid 自己收场
                let _ = tx.unbounded_send(event);
            }
        });
    }
    rx
}

#[derive(Default)]
struct Asks {
    queue: VecDeque<FormAsk>,
    shown: Option<WeakEntity<AskDialog>>,
    /// 同一件事里上次填的：填错了再问一遍时，不是密码的留着
    last: Option<(FormOwner, BTreeMap<String, String>)>,
}

impl Global for Asks {}

/// 依次弹出收到的。返回的任务要留着，丢弃就不再弹。
pub fn show_in_front(app: Entity<AppState>, mut forms: Forms, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        while let Some(event) = forms.next().await {
            cx.update(|cx| {
                let asks = cx.default_global::<Asks>();
                match event {
                    FormEvent::Ask(ask) => asks.queue.push_back(ask),
                    FormEvent::End(owner) => {
                        asks.queue.retain(|ask| ask.owner != owner);
                        if let Some(view) = asks.shown.as_ref().and_then(WeakEntity::upgrade) {
                            view.update(cx, |view, cx| view.end(owner, cx));
                        }
                    }
                }
                next(&app, cx);
            });
        }
    })
}

/// 没有正弹着的就弹下一个。
fn next(app: &Entity<AppState>, cx: &mut App) {
    let shown = (cx.default_global::<Asks>().shown.as_ref()).and_then(WeakEntity::upgrade);
    let shown = shown.and_then(|view| view.read(cx).ask.as_ref().map(|ask| ask.owner));
    let asks = cx.default_global::<Asks>();
    let waiting = (asks.queue.iter().map(|ask| ask.owner))
        .chain(shown)
        .collect();
    plugin_work::asking(waiting, cx);
    let asks = cx.default_global::<Asks>();
    if asks
        .shown
        .as_ref()
        .is_some_and(|view| view.upgrade().is_some())
    {
        return;
    }
    let Some(ask) = asks.queue.pop_front() else {
        return;
    };
    let Some(front) = crate::windows::front(cx) else {
        return ask.answer(None);
    };
    let app = app.clone();
    let opened = front.handle.update(cx, |_, window, cx| {
        // 窗口在后面时提到前面，不然用户不知道在等他
        window.activate_window();
        open(app, ask, window, cx);
    });
    if let Err(err) = opened {
        log::error!("Could not show plugin input dialog: {err:#}");
    }
}

struct AskDialog {
    app: Entity<AppState>,
    /// 答过的是 None
    ask: Option<FormAsk>,
    owner: FormOwner,
    /// 「主机 · 插件」
    who: String,
    text: String,
    form: Option<Entity<PluginForm>>,
    /// 没填对的是哪一项
    bad: Option<String>,
    /// 那件事结束了，该收起来
    ended: bool,
    focus: FocusHandle,
    _changed: Option<Subscription>,
}

impl AskDialog {
    fn answer(&mut self, answer: Option<String>, cx: &mut Context<Self>) {
        if let Some(ask) = self.ask.take() {
            ask.answer(answer);
        }
        let app = self.app.clone();
        cx.default_global::<Asks>().shown = None;
        cx.defer(move |cx| next(&app, cx));
    }

    /// 填好的交回去；没填对的写原因，返回 false。
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(form) = &self.form else {
            self.answer(Some("{}".to_string()), cx);
            return true;
        };
        match form.read(cx).submit(cx) {
            Ok(values) => {
                let typed = form.read(cx).typed(cx);
                cx.default_global::<Asks>().last = Some((self.owner, typed));
                let text = serde_json::to_string(&values).unwrap_or_default();
                self.answer(Some(text), cx);
                true
            }
            Err(err) => {
                self.bad = Some(err);
                cx.notify();
                false
            }
        }
    }

    fn end(&mut self, owner: FormOwner, cx: &mut Context<Self>) {
        if self.owner == owner {
            self.ended = true;
            self.ask = None;
            cx.notify();
        }
    }
}

impl Render for AskDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 上面还盖着别的对话框时先不关（关的是最上面的那个），它关了、焦点回来再关
        if self.ended && self.focus.contains_focused(window, cx) {
            let this = cx.entity();
            window.defer(cx, move |window, cx| {
                window.close_dialog(cx);
                this.update(cx, |this, cx| this.answer(None, cx));
            });
        }
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        v_flex()
            .id("plugin-ask")
            .test_support()
            .track_focus(&self.focus)
            .gap(px(12.))
            .when(!self.who.is_empty(), |body| {
                body.child(
                    div()
                        .id("plugin-ask-who")
                        .test_support()
                        .aria_label(self.who.clone())
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(self.who.clone()),
                )
            })
            .when(!self.text.is_empty(), |body| {
                let lines = self.text.lines().map(|line| {
                    // 空行也占一行
                    div().min_h(ui::text_px(22.4)).child(line.to_string())
                });
                body.child(
                    v_flex()
                        .text_size(ui::text_px(14.))
                        .line_height(relative(1.6))
                        .text_color(muted)
                        .whitespace_normal()
                        .children(lines),
                )
            })
            .children(self.form.clone().map(|form| {
                // 焦点的外框画在框外面，留出位置免得被裁掉
                div()
                    .id("plugin-ask-form")
                    .m(px(-4.))
                    .p(px(4.))
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(form)
            }))
            .children(self.bad.clone().map(|text| {
                div()
                    .id("plugin-ask-bad")
                    .test_support()
                    .text_size(ui::text_px(13.))
                    .text_color(danger)
                    .whitespace_normal()
                    .child(text)
            }))
    }
}

/// 替登录哪台问的（连远程页的主机途中，插件要口令、验证码）。
fn target(app: &AppState, ask: &FormAsk) -> Option<String> {
    if ask.server.is_empty() {
        return None;
    }
    let keys = std::iter::once(LOCAL.to_string())
        .chain(app.settings.every_server().map(|one| one.id.clone()));
    let home = keys
        .filter(|key| (app.live_conn(key)).is_some_and(|conn| conn.hello.machine == ask.machine))
        .find_map(|key| app.ssh_host(&key, &ask.server));
    home.map(|host| host.name)
        .or_else(|| app.server(&ask.server).map(|one| one.name.clone()))
}

fn open(app: Entity<AppState>, ask: FormAsk, window: &mut Window, cx: &mut App) {
    let form = ask.form.clone();
    let host = plugin_work::about_whom(ask.owner).or_else(|| target(app.read(cx), &ask));
    let who = fr_front::form::who(host, &form.plugin);
    let owner = ask.owner;
    let kept = (cx.default_global::<Asks>().last.clone())
        .filter(|(of, _)| *of == owner && owner.request != 0);
    let view = cx.new(|cx| {
        let fields = (!form.fields.is_empty()).then(|| {
            cx.new(|cx| {
                let given = &form.values;
                let mut made = PluginForm::new(&form.fields, given, &[], Layout::Stack, window, cx);
                if let Some((_, mut typed)) = kept {
                    // 插件另给了先填上的照它的
                    typed.retain(|id, _| !given.contains_key(id));
                    made.fill(&typed, window, cx);
                }
                made.set_errors(form.errors.clone(), cx);
                made
            })
        });
        let changed = fields.as_ref().map(|fields| {
            cx.subscribe(fields, |this: &mut AskDialog, _, _: &Changed, cx| {
                this.bad = None;
                cx.notify();
            })
        });
        // 没填就关了窗口：当取消，接着弹下一个
        cx.on_release(|this: &mut AskDialog, cx| {
            if let Some(ask) = this.ask.take() {
                ask.answer(None);
            }
            let app = this.app.clone();
            cx.defer(move |cx| next(&app, cx));
        })
        .detach();
        AskDialog {
            app,
            ask: Some(ask),
            owner,
            who,
            text: form.text.clone(),
            form: fields,
            bad: None,
            ended: false,
            focus: cx.focus_handle(),
            _changed: changed,
        }
    });
    cx.default_global::<Asks>().shown = Some(view.downgrade());
    let title = SharedString::from(form.title.clone());
    let confirm = SharedString::from(match form.confirm.is_empty() {
        true => tr("确定").to_string(),
        false => form.confirm.clone(),
    });
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            let form = view.read(cx).form.as_ref();
            let input = form.and_then(|form| form.read(cx).first_focus(cx));
            let focus = input.unwrap_or_else(|| view.read(cx).focus.clone());
            focus.focus(window, cx);
        }
        let submit = {
            let view = view.clone();
            move |window: &mut Window, cx: &mut App| {
                if view.update(cx, |view, cx| view.submit(cx)) {
                    window.close_dialog(cx);
                }
            }
        };
        let (enter, dismiss, cancel) = (submit.clone(), view.clone(), view.clone());
        // 只有说明、等人确认的：多半弹在正打着字的时候，回车不算
        let asks = view.read(cx).form.is_none();
        dialog
            .title(title.clone())
            .w(px(440.))
            .on_ok(move |_, window, cx| {
                if !asks {
                    enter(window, cx);
                }
                false
            })
            .on_cancel(move |_, _, cx| {
                dismiss.update(cx, |view, cx| view.answer(None, cx));
                true
            })
            .child(view.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(move |_, window, cx| {
                                cancel.update(cx, |view, cx| view.answer(None, cx));
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(confirm.clone())
                            .on_click(move |_, window, cx| submit(window, cx)),
                    ),
            )
    });
}
