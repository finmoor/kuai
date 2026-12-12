//! 左栏里拖着会话排顺序：跟着鼠标的那一块（[`DragTerm`]）、落在哪、放下后怎么排、固定还是取消固定。

use super::*;

/// 拖着终端排顺序时，放下会落在哪一处。
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Spot {
    /// 左栏里仓库下面的会话
    Row,
    /// 左栏「已固定」里的会话
    Pinned,
}

/// 拖着终端排顺序时鼠标正对着的终端：放下会排到它前面还是后面，固定与否会不会跟着变。
#[derive(Clone, PartialEq)]
pub(super) struct Aim {
    spot: Spot,
    target: TermSlot,
    after: bool,
    /// 放下会改顺序（落回原处、拖到别的仓库的不算）：画位置线
    moves: bool,
    /// 放下以后固定（Some(true)）、取消固定（Some(false)）：跟着鼠标的那一块上写一句
    pin: Option<bool>,
    /// 目标在窗口里的范围：鼠标在同一个目标的同一边挪动时不用重算
    bounds: Bounds<Pixels>,
}

/// 拖着终端排顺序时跟着鼠标的那一块。
#[derive(Clone)]
pub(super) struct DragTerm {
    row: Row,
    pinned: bool,
    /// 这一页：放下会固定、取消固定时，这一块上写一句（见 [`Aim::pin`]）
    view: WeakEntity<TermOverview>,
    /// 按下时鼠标在标签（那一行）里的位置：这一块画在鼠标的下面，不挡着标签和位置线
    grab: Point<Pixels>,
}

impl DragTerm {
    pub(super) fn new(row: &Row, pinned: bool, view: WeakEntity<TermOverview>) -> Self {
        Self {
            row: row.clone(),
            pinned,
            view,
            grab: Point::default(),
        }
    }

    pub(super) fn slot(&self) -> TermSlot {
        self.row.slot()
    }

    /// 给 `on_drag` 的：记下按在哪，建出跟着鼠标的那一块。
    pub(super) fn start(&self, grab: Point<Pixels>, cx: &mut App) -> Entity<Self> {
        let mut drag = self.clone();
        drag.grab = grab;
        cx.new(|_| drag)
    }
}

impl Render for DragTerm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 放下以后固定与否会变：写在这一块上（原型里写在位置线旁边，会被这一块挡住）
        let pin = self.view.upgrade().and_then(|view| {
            let aim = view.read(cx).aim.as_ref()?;
            aim.pin.filter(|_| aim.moves)
        });
        let theme = cx.theme();
        let card = h_flex()
            .h(px(30.))
            .max_w(px(320.))
            .pl(px(10.))
            .pr(px(if pin.is_some() { 4. } else { 10. }))
            .gap(px(7.))
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_md()
            .text_size(fr_ui::ui::text_px(13.))
            .text_color(theme.foreground)
            .when(self.pinned, |el| {
                el.child(
                    Icon::new(IconName::Pin)
                        .size(px(11.))
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
            })
            .child(fr_term::term_look::agent_icon(&self.row, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(fr_term::term_look::term_name(&self.row, cx)),
            )
            .children(pin.map(|pin| {
                h_flex()
                    .flex_none()
                    .h(px(22.))
                    .px(px(7.))
                    .gap(px(4.))
                    .rounded(px(ui::RADIUS - 2.))
                    .bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .text_size(fr_ui::ui::text_px(12.))
                    .child(Icon::new(IconName::Pin).size(px(11.)))
                    .child(match pin {
                        true => tr("放下后固定"),
                        false => tr("放下后取消固定"),
                    })
            }));
        // 这一块的左上角在「鼠标减去按下的位置」：挪到鼠标左下方一点
        div()
            .pl((self.grab.x - px(12.)).max(px(0.)))
            .pt(self.grab.y + px(20.))
            .child(card)
    }
}

impl TermOverview {
    /// 结束一个终端时不再记它排在哪；返回它原来在 `TermHub::order` 里的位置（没排过是 None）。
    pub(super) fn forget_rank(&mut self, slot: &TermSlot, cx: &mut Context<Self>) -> Option<usize> {
        let hub = &self.app.read(cx).settings.term_hub;
        let at = hub.order.iter().position(|other| other == slot)?;
        self.app.update(cx, |app, cx| {
            app.edit_term_hub(cx, |hub| {
                hub.order.remove(at);
            })
        });
        Some(at)
    }

    /// 拖着 `dragged` 放到 `target`（`spot` 那一处）的前面或后面会排成什么样（见 [`rearrange`]）。
    /// 别的仓库的终端只能在「已固定」里排。
    pub(super) fn plan_drop(
        &self,
        dragged: &TermSlot,
        spot: Spot,
        target: &TermSlot,
        after: bool,
        cx: &App,
    ) -> Option<(Vec<TermSlot>, Vec<TermSlot>)> {
        if spot != Spot::Pinned && dragged.entry != target.entry {
            return None;
        }
        let hub = &self.app.read(cx).settings.term_hub;
        let into_pinned = spot == Spot::Pinned || hub.pinned_terms.contains(target);
        let own: Vec<TermSlot> = match into_pinned {
            true => Vec::new(),
            false => {
                let rows: Vec<Row> = self
                    .board
                    .read(cx)
                    .listed_of(&target.entry)?
                    .into_iter()
                    .filter(|row| !self.ending.contains(&row.id))
                    .collect();
                let (_, own) = ordered(&rows, &hub.pinned_terms, &hub.order);
                own.iter().map(Row::slot).collect()
            }
        };
        rearrange(
            &hub.pinned_terms,
            &hub.order,
            &own,
            dragged,
            target,
            into_pinned,
            after,
        )
    }

    /// 拖着终端经过 `target`（`spot` 那一处）：鼠标在它上面就记下放下会排到它前面还是后面，画位置线；
    /// 移开了就不记。滚动区里滚出去的行位置还在，鼠标得在露出来的范围里才算。
    pub(super) fn aim_at(
        &mut self,
        spot: Spot,
        target: &TermSlot,
        event: &DragMoveEvent<DragTerm>,
        cx: &mut Context<Self>,
    ) {
        let at = event.event.position;
        let clip = self.tree_clip;
        let here = |aim: &Aim| aim.spot == spot && aim.target == *target;
        if !event.bounds.contains(&at) || clip.is_some_and(|clip| !clip.contains(&at)) {
            if self.aim.as_ref().is_some_and(here) {
                self.aim = None;
                cx.notify();
            }
            return;
        }
        let middle = event.bounds.center();
        let after = at.y > middle.y;
        let same = |aim: &Aim| here(aim) && aim.after == after && aim.bounds == event.bounds;
        if self.aim.as_ref().is_some_and(same) {
            return;
        }
        let dragged = event.drag(cx).slot();
        let plan = self.plan_drop(&dragged, spot, target, after, cx);
        let was = self.pinned_term(&dragged, cx);
        let pin = plan
            .as_ref()
            .map(|(pins, _)| pins.contains(&dragged))
            .filter(|now| *now != was);
        self.aim = Some(Aim {
            spot,
            target: target.clone(),
            after,
            moves: plan.is_some(),
            pin,
            bounds: event.bounds,
        });
        cx.notify();
    }

    /// 拖着的终端在 `target` 上放下：按刚才记下的前后排进去（见 [`rearrange`]）。
    ///
    /// 放下时取消排着队的悬停提示：拖的时候鼠标停过的那个标签（行）排了提示，半秒后在放下的
    /// 地方弹出来；标签按位置编号，排过以后那个位置换了一个终端，提示上写的却是原来那个的名字。
    pub(super) fn drop_on(
        &mut self,
        spot: Spot,
        target: &TermSlot,
        drag: &DragTerm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        ui::cancel_pending_tip(window, cx);
        let after = self
            .aim
            .take()
            .filter(|aim| aim.spot == spot && aim.target == *target)
            .is_some_and(|aim| aim.after);
        self.dragging = None;
        let dragged = drag.slot();
        if let Some((pins, order)) = self.plan_drop(&dragged, spot, target, after, cx) {
            log::info!(
                "会话页拖动排序：{} 的第 {} 个放到第 {} 个{}",
                dragged.entry.path,
                dragged.number,
                target.number,
                if after { "后面" } else { "前面" }
            );
            self.app.update(cx, |app, cx| {
                app.edit_term_hub(cx, |hub| {
                    hub.pinned_terms = pins;
                    hub.order = order;
                })
            });
        }
        cx.notify();
    }

    /// 拖动排序的位置线：`after` 为真画在后面（标签的右边、行的下边）。
    pub(super) fn aim_line(&self, spot: Spot, slot: &TermSlot, cx: &App) -> Option<Div> {
        let aim = self
            .aim
            .as_ref()
            .filter(|aim| aim.moves && aim.spot == spot && aim.target == *slot)?;
        let line = div().absolute().bg(cx.theme().primary).rounded_full();
        let line = line.left(px(10.)).right(px(10.)).h(px(2.));
        Some(match aim.after {
            true => line.bottom(px(-1.)),
            false => line.top(px(-1.)),
        })
    }
}
