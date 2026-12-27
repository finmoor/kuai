//! 「运行环境」（插件清单里的 `[[runner]]`）怎么选、怎么填、怎么标：新建会话、预设、定时任务里选，会话、归档、
//! 一次运行上标出来。画什么、收成什么由 [`fr_front::runner`] 算，这里只画。
//!
//! 用的人放一个 [`RunnerField`]，画的时候先 [`RunnerField::sync`]，存、发的时候交 [`RunnerField::now`]。

use std::collections::BTreeMap;
use std::rc::Rc;

use fr_core::i18n::trc;
use fr_core::runners::Picked;
use fr_front::runner::{RunnerLook, RunnerMark, Runners};
use fr_front::task_edit::Filling;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::kinds::{self, Lacks};
use crate::plugin_form::{Changed, Entered, Layout, PluginForm, Source};
use crate::{fonts, ui};

/// 上次在各种运行环境里填的（「插件/编号」→ 各格的文字）：换过去先填上。
pub type Boxes = BTreeMap<String, BTreeMap<String, String>>;

/// 一台主机上有哪些运行环境，和写「可访问 …」要的。
pub struct HostRunners {
    pub runners: Runners,
    /// 主机的主目录；没连着的是空的
    pub home: String,
    pub windows: bool,
}

/// 主机 `host` 上的。
pub fn on_host(app: &AppState, host: &str) -> HostRunners {
    let home = (app.live_conn(host)).map(|conn| conn.hello.home.clone());
    HostRunners {
        runners: Runners::of(&app.ssh_machine(host).unwrap_or_default()),
        home: home.unwrap_or_default(),
        windows: app.machine(host).is_some_and(|machine| machine.windows),
    }
}

/// 标在主机 `host` 上的会话、归档、预设、任务上的；在主机上运行的没有。
pub fn mark_on(app: &AppState, host: &str, picked: Option<&Picked>) -> Option<RunnerMark> {
    let picked = picked.filter(|one| !one.runner.is_empty())?;
    on_host(app, host).runners.mark(Some(picked))
}

pub enum RunnerEvent {
    /// 换了一种、填的变了
    Edited,
    /// 在一格里按了回车
    Entered,
    /// 点了「安装插件…」：离开这里，去插件库里这个插件那一页
    Install(String),
}

/// 选着哪一种、填到哪了。
pub struct RunnerField {
    app: Entity<AppState>,
    host: String,
    layout: Layout,
    /// 头一格不在表单里画（[`PluginForm::lead`]）
    lead: bool,
    /// 两格一行（[`PluginForm::paired`]）
    paired: bool,
    /// 没动过是 None：照预设的
    now: Option<Filling>,
    boxes: Boxes,
    look: RunnerLook,
    /// 按过「开始」「保存」：没填对的这时才说
    tried: bool,
    form: Option<(String, Entity<PluginForm>, [Subscription; 2])>,
    lacks: Entity<Lacks>,
    _lacks: Subscription,
}

impl EventEmitter<RunnerEvent> for RunnerField {}

impl RunnerField {
    pub fn new(
        app: Entity<AppState>,
        host: &str,
        layout: Layout,
        now: Option<Filling>,
        cx: &mut Context<Self>,
    ) -> Self {
        let lacks = cx.new(|_| Lacks::new(app.clone()));
        let heard = cx.observe(&lacks, |_, _, cx| cx.notify());
        Self {
            app,
            host: host.to_string(),
            layout,
            lead: false,
            paired: false,
            now,
            boxes: Boxes::new(),
            look: RunnerLook::default(),
            tried: false,
            form: None,
            lacks,
            _lacks: heard,
        }
    }

    /// 上次填的。
    pub fn remembered(mut self, boxes: Boxes) -> Self {
        self.boxes = boxes;
        self
    }

    /// 头一格由用它的那边画在别处。
    pub fn lead(mut self) -> Self {
        self.lead = true;
        self
    }

    /// 两格一行。
    pub fn paired(mut self) -> Self {
        self.paired = true;
        self
    }

    /// 开在另一台主机上了：选过的不再适用。
    pub fn set_host(&mut self, host: &str, cx: &mut Context<Self>) {
        if self.host != host {
            self.host = host.to_string();
            self.form = None;
            self.set_now(None, cx);
        }
    }

    pub fn now(&self) -> Option<&Filling> {
        self.now.as_ref()
    }

    /// 换成 `now`（换了预设、换了主机）。
    pub fn set_now(&mut self, now: Option<Filling>, cx: &mut Context<Self>) {
        self.tried = false;
        if self.now != now {
            self.now = now;
            self.form = None;
        }
        cx.notify();
    }

    /// 按过「开始」「保存」了，还没填对。
    pub fn wrong(&self) -> bool {
        self.tried && !self.look.missing.is_empty()
    }

    /// 上次画的时候算的。
    pub fn look(&self) -> &RunnerLook {
        &self.look
    }

    /// 各种运行环境里填过的，连现在这一种；密码类的不带。
    pub fn boxes(&self) -> Boxes {
        let mut boxes = self.boxes.clone();
        let typed = (self.now.as_ref()).and_then(|now| Some((&now.key, now.typed.as_ref()?)));
        if let Some((key, typed)) = typed.filter(|(key, _)| !key.is_empty()) {
            let secret = |id: &str| {
                (self.look.cells.iter()).any(|cell| cell.id == id && cell.kind == "secret")
            };
            let plain = (typed.iter())
                .filter(|(id, _)| !secret(id))
                .map(|(id, text)| (id.clone(), text.clone()));
            boxes.insert(key.clone(), plain.collect());
        }
        boxes
    }

    /// 改选 `key`（空的是主机）：和预设的一样就照预设，上次填过的先填上。
    pub fn pick(&mut self, key: &str, cx: &mut Context<Self>) {
        if key == self.look.key {
            return;
        }
        if let Some((old, form, _)) = &self.form {
            self.boxes.insert(old.clone(), form.read(cx).typed(cx));
        }
        self.now = (key != self.look.own).then(|| Filling {
            key: key.to_string(),
            values: Default::default(),
            typed: self.boxes.get(key).cloned(),
        });
        self.tried = false;
        self.form = None;
        cx.emit(RunnerEvent::Edited);
        cx.notify();
    }

    /// 没填对，开始、保存不了：写在那一格下面。光标要放进去的是 [`Self::missing_focus`]。
    pub fn complain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tried = true;
        self.sync(self.look.clone(), window, cx);
        cx.notify();
    }

    /// 没填对的那一格（按过「开始」「保存」的）。
    pub fn missing_focus(&self, cx: &App) -> Option<FocusHandle> {
        let (_, form, _) = self.form.as_ref().filter(|_| self.wrong())?;
        form.read(cx).focus_of(&self.look.missing_at, cx)
    }

    /// 照现在算的 `look` 把表单建好、跟上。画的时候叫。
    pub fn sync(&mut self, look: RunnerLook, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.look.cells != look.cells;
        self.look = look;
        let look = &self.look;
        if look.cells.is_empty() || self.form.as_ref().is_some_and(|(key, ..)| *key != look.key) {
            self.form = None;
        }
        if look.cells.is_empty() {
            return;
        }
        match &self.form {
            Some((_, form, _)) if changed => {
                let cells = look.cells.clone();
                form.update(cx, |form, cx| form.refill(cells, window, cx));
            }
            Some(_) => {}
            None => {
                let source = Source::of("runner", &look.key, "");
                let typed = self.now.as_ref().and_then(|now| now.typed.clone());
                let form = cx.new(|cx| {
                    let form = PluginForm::of_cells(look.cells.clone(), self.layout, window, cx);
                    let form = form.on_host(&self.app, &self.host, Some(source), false, cx);
                    let mut form = match (self.lead, self.paired) {
                        (true, _) => form.led(),
                        (_, true) => form.paired(),
                        _ => form,
                    };
                    if let Some(typed) = &typed {
                        form.fill(typed, window, cx);
                    }
                    form
                });
                let edited = cx.subscribe(&form, |this, form, _: &Changed, cx| {
                    this.now = Some(Filling {
                        key: this.look.key.clone(),
                        values: Default::default(),
                        typed: Some(form.read(cx).typed(cx)),
                    });
                    cx.emit(RunnerEvent::Edited);
                    cx.notify();
                });
                let entered = cx.subscribe(&form, |_, _, _: &Entered, cx| {
                    cx.emit(RunnerEvent::Entered);
                });
                self.form = Some((look.key.clone(), form, [edited, entered]));
            }
        }
        // 没填对的跟着现在算的走：改对了这一格，说下一格
        let errors: BTreeMap<String, String> = (self.wrong())
            .then(|| (self.look.missing_at.clone(), self.look.missing.clone()))
            .into_iter()
            .collect();
        if let Some((_, form, _)) = &self.form
            && *form.read(cx).errors() != errors
        {
            form.update(cx, |form, cx| form.set_errors(errors, cx));
        }
    }

    /// 选着的那一种要填的；没有要填的是 None。
    pub fn form(&self) -> Option<Entity<PluginForm>> {
        self.form.as_ref().map(|(_, form, _)| form.clone())
    }

    /// 插件停用、卸载了：缺什么，和去处理的按钮。
    pub fn render_lack(&self, size: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (this, plugin) = (cx.weak_entity(), self.look.plugin.clone());
        let install = Rc::new(move |_: &mut Window, cx: &mut App| {
            this.update(cx, |_, cx| cx.emit(RunnerEvent::Install(plugin.clone())))
                .ok();
        });
        let look = &self.look;
        let (plugin, key) = (&look.plugin, &look.key);
        kinds::lack_row(
            &self.lacks,
            &self.host,
            "runner",
            plugin,
            key,
            size,
            install,
            cx,
        )
    }

    /// 选主机或哪一种的下拉按钮 `button`（预设、定时任务里）。
    pub fn render_drop(&self, button: Button, cx: &mut Context<Self>) -> AnyElement {
        let look = &self.look;
        let muted = cx.theme().muted_foreground;
        let this = cx.weak_entity();
        let (choices, now) = (look.choices.clone(), look.key.clone());
        let blocked = !look.blocked.is_empty();
        ui::field_button(button, cx)
            .disabled(blocked && now.is_empty())
            .accessibility_label(format!("{} {}", trc("字段", "运行环境"), look.name))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.))
                    .child(kinds::mark(&look.mark, 14., muted))
                    .child(div().min_w_0().truncate().child(look.name.clone())),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for one in choices.clone() {
                    let (this, key) = (this.clone(), one.key.clone());
                    let on = one.key == now;
                    // 放不进去的只能选主机；选着的那一种照样列着
                    let off = blocked && !one.key.is_empty() && !on;
                    let id = SharedString::from(format!("runner-choice {key}"));
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .id(id.clone())
                                .test_support()
                                .gap(px(8.))
                                .child(kinds::mark(&one.mark, 14., muted))
                                .child(one.name.clone())
                        })
                        .checked(on)
                        .disabled(off)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.pick(&key, cx)).ok();
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}

/// 小图标：会话、预设名字后面。悬停写是哪种、哪一个。
pub fn icon(id: impl Into<ElementId>, mark: &RunnerMark, cx: &App) -> AnyElement {
    let tip = mark.tip.clone();
    div()
        .id(id)
        .test_support()
        .aria_label(mark.tip.clone())
        .flex_none()
        .child(kinds::mark(&mark.mark, 13., cx.theme().muted_foreground))
        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        .into_any_element()
}

/// 会话、归档用的那一种不在了：缺什么、去处理的按钮（不能办的没有）。
pub struct Gone {
    pub text: String,
    pub mend: Option<Button>,
}

/// 主机 `host` 上的 `picked` 不在了；在的、在主机上运行的、插件列表还没读到的是 None。
pub fn gone(
    lacks: &Entity<Lacks>,
    host: &str,
    picked: Option<&Picked>,
    cx: &mut App,
) -> Option<Gone> {
    let picked = picked.filter(|one| !one.runner.is_empty())?;
    let plugin = picked.plugin().to_string();
    let lack = lacks.update(cx, |lacks, cx| {
        lacks.known(host, "runner", &plugin, &picked.runner, cx)
    })?;
    let (at, name) = (host.to_string(), plugin.clone());
    let install: kinds::OnInstall =
        Rc::new(move |window, cx| crate::hooks::plugin_intro(&at, &name, window, cx));
    let name = format!("runner {}", picked.runner);
    let mend = kinds::mend_button(lacks, &lack, &name, &plugin, install);
    Some(Gone {
        text: lack.text,
        mend,
    })
}

/// 窗口窄于这么多时小牌只留图标（同网页）
const NARROW: f32 = 1000.;

/// 小牌：会话的标题栏、归档页、一次运行的标题后面。窄的时候只留图标。
pub fn tag(id: impl Into<ElementId>, mark: &RunnerMark, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, line) = (theme.muted_foreground, ui::tones(cx).line_strong);
    let narrow = window.viewport_size().width <= px(NARROW);
    let tip = mark.tip.clone();
    h_flex()
        .id(id)
        .test_support()
        .aria_label(mark.tip.clone())
        .flex_none()
        .h(px(22.))
        .max_w(px(200.))
        .px(px(if narrow { 5. } else { 8. }))
        .gap(px(5.))
        .rounded(px(6.))
        .border_1()
        .border_color(line)
        .text_size(fonts::chat_px(12.))
        .text_color(muted)
        .child(kinds::mark(&mark.mark, 13., muted))
        .when(!narrow, |tag| {
            tag.child(div().min_w_0().truncate().child(mark.name.clone()))
        })
        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        .into_any_element()
}
