//! 「前后步骤」一页：自上而下执行，运行的内容夹在中间；能拖着换先后。有哪些步骤、每步写什么由
//! `fr_front::task_edit` 算。

use fr_core::i18n::{Lang, lang, tr};
use fr_core::steps::{self, When};
use fr_front::form::FormCell;
use fr_front::task_edit::{Filling, KindChoice, Kit, StepRow, steps_text};
use fr_ui::plugin_form::{Changed, Fit, Layout, PluginForm, Source};
use fr_ui::{fonts, kinds, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{TaskEditor, fixed};

/// 一步、一种任务填到哪了。
pub(super) struct Fill {
    /// 是哪一步：移动、删除别的时认得它
    pub uid: u64,
    pub one: Filling,
    /// `form` 是照它建的
    cells: Vec<FormCell>,
    pub form: Option<Entity<PluginForm>>,
    _heard: Option<Subscription>,
}

impl Fill {
    pub(super) fn new(uid: u64, one: Filling) -> Self {
        Self {
            uid,
            one,
            cells: Vec::new(),
            form: None,
            _heard: None,
        }
    }
}

/// 拖着换先后的那一步。
#[derive(Clone)]
struct DragStep {
    when: When,
    from: usize,
    name: SharedString,
}

impl Render for DragStep {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_sm()
            .child(self.name.clone())
    }
}

/// 元素的编号：运行前、运行后各数各的。
fn id(when: When, before: &'static str, after: &'static str, at: usize) -> ElementId {
    match when {
        When::Before => (before, at).into(),
        When::After => (after, at).into(),
    }
}

fn mark_muted(row: &StepRow, cx: &App) -> Hsla {
    match row.gone {
        true => cx.theme().warning,
        false => cx.theme().muted_foreground,
    }
}

impl TaskEditor {
    /// 新的一份，还没填。
    pub(super) fn fresh(&mut self, key: &str) -> Fill {
        let one = Filling {
            key: key.to_string(),
            ..Filling::default()
        };
        self.fill(one)
    }

    pub(super) fn fill(&mut self, one: Filling) -> Fill {
        self.uids += 1;
        Fill::new(self.uids, one)
    }

    pub(super) fn part(&self, when: When) -> &Vec<Fill> {
        match when {
            When::Before => &self.before,
            When::After => &self.after,
        }
    }

    fn part_mut(&mut self, when: When) -> &mut Vec<Fill> {
        match when {
            When::Before => &mut self.before,
            When::After => &mut self.after,
        }
    }

    /// 一段步骤填着的。
    pub(super) fn filled(&self, when: When) -> Vec<Filling> {
        self.part(when)
            .iter()
            .map(|fill| fill.one.clone())
            .collect()
    }

    fn fill_mut(&mut self, uid: u64) -> Option<&mut Fill> {
        (self.before.iter_mut())
            .chain(&mut self.after)
            .chain(self.jobs.values_mut())
            .find(|fill| fill.uid == uid)
    }

    /// 现在看得见的表单（选着的那种任务、展开着的那一步）建好；插件更新了的跟上。画的时候叫。
    pub(super) fn sync_forms(&mut self, kit: &Kit, window: &mut Window, cx: &mut Context<Self>) {
        if self.job != steps::COMMAND
            && let Some(job) = self.jobs.get(&self.job)
        {
            let (uid, cells) = (job.uid, kit.job_cells(&job.one));
            self.sync_form(uid, "job", cells, window, cx);
        }
        for when in [When::Before, When::After] {
            let Some(at) = (self.part(when).iter()).position(|fill| fill.uid == self.opened) else {
                continue;
            };
            let one = self.part(when)[at].one.clone();
            let row = kit.rows(when, &[one], self.repo.as_deref().unwrap_or_default());
            let cells = row.into_iter().next().map(|row| row.cells);
            self.sync_form(self.opened, "step", cells.unwrap_or_default(), window, cx);
        }
    }

    fn sync_form(
        &mut self,
        uid: u64,
        kind: &'static str,
        cells: Vec<FormCell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, host) = (self.app.clone(), self.machine.clone());
        let Some(fill) = self.fill_mut(uid) else {
            return;
        };
        if cells.is_empty() || fill.cells == cells {
            return;
        }
        fill.cells = cells.clone();
        if let Some(form) = fill.form.clone() {
            return form.update(cx, |form, cx| form.refill(cells, window, cx));
        }
        let key = fill.one.key.as_str();
        let own = key.split('/').next() == Some(steps::OWN);
        let source = (!own).then(|| Source::of(kind, key, ""));
        let fit = Fit {
            label: match lang() {
                Lang::En => 128.,
                Lang::Zh => 96.,
            },
            number: (kind == "step").then_some(96.),
            code: matches!(key, steps::COMMAND | steps::CHECK),
        };
        let typed = fill.one.typed.clone();
        let form = cx.new(|cx| {
            let form = PluginForm::of_cells(cells, Layout::Beside, window, cx).fit(fit);
            let mut form = form.on_host(&app, &host, source, false, cx);
            if let Some(typed) = &typed {
                form.fill(typed, window, cx);
            }
            form
        });
        let heard = cx.subscribe(&form, move |this, form, _: &Changed, cx| {
            let typed = form.read(cx).typed(cx);
            if let Some(fill) = this.fill_mut(uid) {
                fill.one.typed = Some(typed);
            }
            this.miss = None;
            cx.notify();
        });
        if let Some(fill) = self.fill_mut(uid) {
            fill.form = Some(form);
            fill._heard = Some(heard);
        }
    }

    /// 展开哪一步（0 是都收着），光标放进它的头一格。
    pub(super) fn open_step(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = uid;
        let kit = self.kit(cx);
        self.sync_forms(&kit, window, cx);
        let form = self.fill_mut(uid).and_then(|fill| fill.form.clone());
        let focus = form.and_then(|form| form.read(cx).first_focus(cx));
        match focus {
            Some(focus) => focus.focus(window, cx),
            // 原来的焦点可能在收起来的那一格里
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    fn add_step(
        &mut self,
        when: When,
        one: &KindChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fill = self.fresh(&one.key);
        let uid = fill.uid;
        let list = self.part_mut(when);
        list.insert(one.at.min(list.len()), fill);
        self.miss = None;
        self.open_step(uid, window, cx);
    }

    fn move_step(&mut self, when: When, from: usize, to: usize, cx: &mut Context<Self>) {
        let list = self.part_mut(when);
        if from < list.len() && to < list.len() && from != to {
            let one = list.remove(from);
            list.insert(to, one);
            self.miss = None;
            cx.notify();
        }
    }

    fn drop_step(&mut self, when: When, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.part_mut(when).remove(at);
        self.miss = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn steps_brief(&self) -> String {
        steps_text(self.before.len(), self.after.len())
    }

    pub(super) fn render_steps(&mut self, kit: &Kit, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (accent, border, muted) = (theme.primary, theme.border, theme.muted_foreground);
        let (text, code) = match self.job.as_str() {
            "" => (self.prompt.read(cx).value().to_string(), false),
            key => (kit.job_text(&self.job_now()), key == steps::COMMAND),
        };
        let text = text.trim().lines().next().unwrap_or_default().to_string();
        let core = h_flex()
            .id("task-steps-core")
            .test_support()
            .aria_label(tr("编辑运行内容"))
            .w_full()
            .min_h(px(42.))
            .gap(px(9.))
            .pl(px(24.))
            .pr(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(border.blend(accent.opacity(0.28)))
            .bg(accent.opacity(0.07))
            .hover(|s| s.bg(accent.opacity(0.12)))
            .cursor_pointer()
            .child(self.run_icon(kit, 15., cx))
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(14.))
                    .child(self.run_name(kit, cx)),
            )
            .child(
                ui::clipped("task-steps-core-text", text)
                    .flex_1()
                    .text_size(ui::text_px(if code { 12. } else { 12.5 }))
                    .text_color(muted)
                    .when(code, |text| text.font_family(fonts::mono())),
            )
            .tooltip(|window, cx| ui::tip(tr("编辑运行内容"), window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.show_content(cx)));
        let core = v_flex()
            .gap(px(6.))
            .child(Self::label(tr("运行"), cx))
            .child(core);
        let failed = tr("任一步失败则不运行");
        let before = self.render_part(kit, When::Before, tr("运行前"), failed, cx);
        let failed = tr("运行成功后执行，任一步失败则跳过其后的步骤");
        let after = self.render_part(kit, When::After, tr("运行后"), failed, cx);
        vec![fixed(before), fixed(core), fixed(after)]
    }

    fn render_part(
        &mut self,
        kit: &Kit,
        when: When,
        name: &'static str,
        note: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = self.filled(when);
        let repo = self.repo.clone().unwrap_or_default();
        let count = list.len();
        let rows: Vec<AnyElement> = (kit.rows(when, &list, &repo).into_iter().enumerate())
            .map(|(at, row)| self.render_row(when, at, count, row, cx))
            .collect();
        let choices = kit.addable(when, &list, &repo);
        let this = cx.entity().downgrade();
        let add = match when {
            When::Before => "task-add-before",
            When::After => "task-add-after",
        };
        let add = Button::new(add)
            .small()
            .secondary()
            .icon(ui::icon(IconName::Plus))
            .label(tr("添加步骤"))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for one in choices.clone() {
                    let (this, chosen) = (this.clone(), one.clone());
                    let off = !one.blocked.is_empty();
                    let item = PopupMenuItem::element(move |_, cx| choice_row(&one, cx));
                    menu = menu.item(item.disabled(off).on_click(move |_, window, cx| {
                        let (this, one) = (this.clone(), chosen.clone());
                        // 等菜单收好：它收起时把焦点还给按钮
                        window.defer(cx, move |window, cx| {
                            this.update(cx, |this, cx| this.add_step(when, &one, window, cx))
                                .ok();
                        });
                    }));
                }
                menu.min_w(px(260.))
            });
        let theme = cx.theme();
        let (border, second, dim) = (
            theme.border,
            theme.secondary,
            theme.muted_foreground.opacity(0.8),
        );
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(Self::label(name, cx).flex_none())
                    .when(count > 0, |row| {
                        row.child(
                            ui::clipped(id(when, "task-before-note", "task-after-note", 0), note)
                                .flex_shrink(1.)
                                .text_xs()
                                .text_color(dim),
                        )
                    })
                    .child(div().flex_1())
                    .child(add),
            )
            .when(!rows.is_empty(), |part| {
                part.child(
                    v_flex()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(border)
                        .bg(second.opacity(0.45))
                        .overflow_hidden()
                        .children(rows),
                )
            })
            .into_any_element()
    }

    /// 一步：名字、一句话，点开是它的设置；移动、删除在悬停和展开时出现。
    fn render_row(
        &mut self,
        when: When,
        at: usize,
        count: usize,
        row: StepRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, danger, accent) = (
            theme.border,
            theme.muted_foreground,
            theme.danger,
            theme.primary,
        );
        let fill = &self.part(when)[at];
        let (uid, form) = (fill.uid, fill.form.clone());
        let open = uid == self.opened;
        let near = self.hovered == uid;
        let moving = cx.has_active_drag() && self.dragged == uid;
        let drag = DragStep {
            when,
            from: at,
            name: row.name.clone().into(),
        };
        let grip = div()
            .id(id(when, "task-before-grip", "task-after-grip", at))
            .flex_none()
            .w(px(16.))
            .flex()
            .justify_center()
            .cursor_grab()
            .when(!near, |grip| grip.invisible())
            .child(
                ui::icon(IconName::GripVertical)
                    .size(px(13.))
                    .text_color(muted.opacity(0.8)),
            )
            .tooltip(|window, cx| ui::tip(tr("拖动排序"), window, cx));
        // 正在填的不催
        let said = match (row.gone, row.problem.is_empty()) {
            (true, _) => None,
            (false, true) => Some((row.text.clone(), muted, row.code)),
            (false, false) => (!open).then(|| (row.problem.clone(), danger, false)),
        };
        let head = h_flex()
            .id(id(when, "task-before-step", "task-after-step", at))
            .test_support()
            .aria_label(row.name.clone())
            .min_w_0()
            .min_h(px(42.))
            .gap(px(9.))
            .map(|head| match row.gone {
                true => head.flex_shrink(1.),
                false => head.flex_1(),
            })
            .cursor_pointer()
            .child(kinds::mark(&row.mark, 15., mark_muted(&row, cx)))
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(14.))
                    .child(row.name.clone()),
            )
            .children(said.map(|(text, color, code)| {
                ui::clipped(id(when, "task-before-text", "task-after-text", at), text)
                    .flex_1()
                    .text_size(ui::text_px(if code { 12. } else { 12.5 }))
                    .text_color(color)
                    .when(code, |text| text.font_family(fonts::mono()))
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                let next = if this.opened == uid { 0 } else { uid };
                this.open_step(next, window, cx)
            }));
        let lack = match row.gone {
            true => self.render_lack("step", &row.plugin, &row.key, 12.5, cx),
            false => Vec::new(),
        };
        let tool = |name: ElementId, icon: IconName, tip: &'static str, on: bool| {
            ui::icon_button(name, icon, false, (24., 13.), cx)
                .test_support()
                .aria_label(tip)
                .when(!on, |button| button.invisible())
                .tooltip(move |window, cx| ui::tip(tip, window, cx))
        };
        let up = tool(
            id(when, "task-before-up", "task-after-up", at),
            IconName::ChevronUp,
            tr("上移"),
            at > 0,
        );
        let down = tool(
            id(when, "task-before-down", "task-after-down", at),
            IconName::ChevronDown,
            tr("下移"),
            at + 1 < count,
        );
        let drop = tool(
            id(when, "task-before-drop", "task-after-drop", at),
            IconName::X,
            tr("删除"),
            true,
        );
        let tools = (near || open).then(|| {
            h_flex()
                .flex_none()
                .gap(px(2.))
                .child(up.on_click(cx.listener(move |this, _, _, cx| {
                    this.move_step(when, at, at.saturating_sub(1), cx)
                })))
                .child(down.on_click(
                    cx.listener(move |this, _, _, cx| this.move_step(when, at, at + 1, cx)),
                ))
                .child(drop.on_click(
                    cx.listener(move |this, _, window, cx| this.drop_step(when, at, window, cx)),
                ))
        });
        let weak = cx.entity().downgrade();
        let header = h_flex()
            .id(id(when, "task-before-row", "task-after-row", at))
            .gap(px(4.))
            .pl(px(4.))
            .pr(px(8.))
            .child(grip)
            .child(head)
            .children(lack)
            .children(tools)
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                match (*on, this.hovered == uid) {
                    (true, _) => this.hovered = uid,
                    (false, true) => this.hovered = 0,
                    _ => return,
                }
                cx.notify();
            }))
            .on_drag(drag, move |drag, _, _, cx| {
                weak.update(cx, |this, cx| {
                    this.dragged = uid;
                    cx.notify();
                })
                .ok();
                cx.new(|_| drag.clone())
            });
        let set = (open && !row.gone).then_some(form).flatten().map(|form| {
            let inset = match lang() {
                Lang::En => 140.,
                Lang::Zh => 108.,
            };
            v_flex()
                .gap(px(6.))
                .pt(px(4.))
                .pl(px(45.))
                .pr(px(14.))
                .pb(px(14.))
                .child(div().max_w(px(560.)).child(form))
                .when(!row.note.is_empty(), |set| {
                    set.child(Self::note(row.note.clone(), cx).pl(px(inset)))
                })
        });
        v_flex()
            .when(at > 0, |one| one.border_t_1().border_color(border))
            .when(moving, |one| one.opacity(0.45))
            .drag_over::<DragStep>(move |style, drag, _, _| {
                if drag.when != when || drag.from == at {
                    return style;
                }
                let y = if at < drag.from { 2. } else { -2. };
                style.shadow(vec![BoxShadow::new(px(0.), px(y), accent).inset()])
            })
            .on_drop(cx.listener(move |this, drag: &DragStep, _, cx| {
                if drag.when == when {
                    this.move_step(when, drag.from, at, cx);
                }
            }))
            .child(header)
            .children(set)
            .into_any_element()
    }
}

/// 「添加步骤」菜单里的一项：后面写不能加的原因、哪个插件带来的。
fn choice_row(one: &KindChoice, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let off = !one.blocked.is_empty();
    let trail = match off {
        true => one.blocked.clone(),
        false => one.by.clone(),
    };
    h_flex()
        .id(SharedString::from(format!("task-add-{}", one.key)))
        .test_support()
        .aria_label(one.name.clone())
        .w_full()
        .gap(px(8.))
        .child(kinds::mark(&one.mark, 14., muted))
        .child(div().flex_1().min_w_0().child(one.name.clone()))
        .child(
            div()
                .flex_none()
                .pl(px(8.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(trail),
        )
        .into_any_element()
}
