//! 任务编辑框里的「触发器」：选哪一种，下面是它要填的（插件声明的，照着画，见 `fr_ui::plugin_form`）。
//! 和「时间」并存，见 [`fr_core::tasks::On`]。

use std::collections::HashMap;
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::protocol::CAP_NOTIFY;
use fr_core::tasks::{On, Triggers};
use fr_ui::app_state::AppState;
use fr_ui::plugin_form::{Changed, Layout, PluginForm, Source};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 选的、填的变了。
pub struct Edited;

/// 没读成的隔多久再读
const AGAIN: Duration = Duration::from_secs(5);

pub struct TriggerField {
    app: Entity<AppState>,
    /// 任务原来挂着的
    old: Option<On>,
    /// 选的哪一种（[`fr_core::tasks::TriggerDraft::key`]）；空的是不使用
    key: String,
    /// 哪台主机上的；换了主机重新读
    machine: Option<String>,
    /// 读到的；还在读、读不到的是 None，存的时候照原来的
    got: Option<Triggers>,
    failed: Option<SharedString>,
    /// 各种要填的：选过的才建，换来换去填着的都在
    forms: HashMap<String, Entity<PluginForm>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Edited> for TriggerField {}

impl TriggerField {
    pub fn new(app: Entity<AppState>, old: Option<On>) -> Self {
        Self {
            app,
            key: old.as_ref().map(On::key).unwrap_or_default(),
            old,
            machine: None,
            got: None,
            failed: None,
            forms: HashMap::new(),
            _subscriptions: Vec::new(),
        }
    }

    /// 主机的常驻进程认得触发器：才有这一栏。
    pub fn usable(&self, machine: &str, cx: &App) -> bool {
        (self.app.read(cx).live_conn(machine)).is_some_and(|conn| conn.can(CAP_NOTIFY))
    }

    /// 选着的那一种叫什么；没选、还没读到的没有。
    pub fn name(&self) -> Option<String> {
        let draft = self.got.as_ref()?.draft(self.old.as_ref());
        let one = (draft.choices.into_iter()).find(|one| one.key == self.key)?;
        Some(one.name).filter(|_| self.picked())
    }

    /// 选着一种。
    pub fn picked(&self) -> bool {
        !self.key.is_empty()
    }

    /// 选着哪一种、它的几格改过没有。
    pub fn shape(&self, cx: &App) -> (String, bool) {
        let form = self.forms.get(&self.key);
        let edited = form.is_some_and(|form| form.read(cx).edited(cx));
        (self.key.clone(), edited)
    }

    /// 编辑框画的时候叫：换了主机，读那台有哪些；没读成的过几秒再读，断着的等重新连上。
    pub fn sync(&mut self, machine: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.machine.as_deref() == Some(machine) || !self.usable(machine, cx) {
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(machine) else {
            return;
        };
        self.machine = Some(machine.to_string());
        self.got = None;
        self.forms.clear();
        let asked = self.machine.clone();
        let ask = conn.task_triggers();
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                if this.machine != asked {
                    return;
                }
                match got {
                    Ok(got) => {
                        (this.got, this.failed) = (Some(got), None);
                        this.build_form(window, cx);
                    }
                    Err(err) => this.failed = Some(format!("{err:#}").into()),
                }
                cx.notify();
            })
            .ok();
            cx.background_executor().timer(AGAIN).await;
            this.update(cx, |this, cx| {
                if this.got.is_none() && this.machine == asked {
                    this.machine = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 选着的那一种的表单。
    fn build_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((fields, values, set)) = (self.got.as_ref())
            .and_then(|got| got.filled(&self.key, self.old.as_ref()))
            .filter(|(fields, _, _)| !fields.is_empty())
        else {
            return;
        };
        if self.forms.contains_key(&self.key) {
            return;
        }
        let (app, host) = (self.app.clone(), self.machine.clone().unwrap_or_default());
        let source = Source::of("trigger", &self.key, "");
        let form = cx.new(|cx| {
            PluginForm::new(&fields, &values, &set, Layout::Above, window, cx).on_host(
                &app,
                &host,
                Some(source),
                false,
                cx,
            )
        });
        self._subscriptions
            .push(cx.subscribe(&form, |_, _, _: &Changed, cx| cx.emit(Edited)));
        self.forms.insert(self.key.clone(), form);
    }

    fn pick(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.key = key;
        self.build_form(window, cx);
        cx.emit(Edited);
        cx.notify();
    }

    /// 存进任务的；没填对的说是哪一项。没读到有哪些时照原来的。
    pub fn build(&self, cx: &App) -> Result<Option<On>, String> {
        let Some(got) = &self.got else {
            return Ok(self.old.clone());
        };
        let typed = (self.forms.get(&self.key))
            .map(|form| form.read(cx).typed(cx))
            .unwrap_or_default();
        got.build(&self.key, &typed, self.old.as_ref())
    }
}

impl Render for TriggerField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let draft = (self.got.as_ref()).map(|got| got.draft(self.old.as_ref()));
        let choices = draft.map(|draft| draft.choices).unwrap_or_default();
        let label = match (&self.got, &self.failed) {
            (None, Some(_)) => tr("读取失败").to_string(),
            (None, None) => tr("正在读取…").to_string(),
            (Some(_), _) => (choices.iter())
                .find(|one| one.key == self.key)
                .map_or_else(|| tr("不使用").to_string(), |one| one.name.clone()),
        };
        let this = cx.entity().downgrade();
        let now = self.key.clone();
        let button = Button::new("task-trigger")
            .secondary()
            .small()
            .flex_shrink(1.)
            .min_w_0()
            .label(label)
            .dropdown_caret(true)
            .disabled(self.got.is_none())
            .dropdown_menu(move |mut menu, _, _| {
                let none = (String::new(), tr("不使用").to_string());
                let rest = choices
                    .iter()
                    .map(|one| (one.key.clone(), one.name.clone()));
                for (key, name) in std::iter::once(none).chain(rest) {
                    let pick = this.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(key == now).on_click(
                        move |_, window, cx| {
                            let key = key.clone();
                            pick.update(cx, |this, cx| this.pick(key, window, cx)).ok();
                        },
                    ));
                }
                menu
            });
        v_flex()
            .gap(px(8.))
            .child(div().flex().child(button))
            .children(self.forms.get(&self.key).cloned())
            .children(self.failed.clone().map(|text| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(text)
            }))
    }
}
