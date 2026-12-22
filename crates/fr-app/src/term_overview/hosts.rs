//! 会话页左栏底部、额度上方的一行：窗口所在主机的 CPU、内存和用得最满的磁盘；点开是主机菜单里的全部主机，
//! 点其中一台：窗口所在的进它的「概览」，别的切换过去。其他主机有快满了的，图标上带圆点。原型 B，见
//! `docs/design/native-chat/design-demos/host-info.html`。
//!
//! 数由这台电脑的 kuaid 经到各台的链路去问（`system.watch` 带 `hosts`，主机的名单在它上面）：平时只问已经连着的，
//! 开着弹窗时没连着的也去连。这一行看不见就不问。

use std::cell::Cell;

use fr_core::protocol::CAP_SYSTEM;
use fr_core::system::{AskHosts, HostsInfo};
use fr_front::system::{self as front, HostView, HostsView, Meter};
use fr_ssh::load::{self, OnScreen};
use gpui_kit::component::skeleton::Skeleton;

use super::*;

/// 弹窗的宽度、圆角，和额度详情一样
const POP_WIDTH: f32 = 324.;
const POP_RADIUS: f32 = 12.;
/// 一行的高度
const ROW: f32 = 32.;

/// 弹窗里点了这台主机。
pub(super) struct PickHost(pub String);

/// 这一行和它的弹窗（一个窗口一个）。
pub(super) struct HostsPanel {
    app: Entity<AppState>,
    /// 窗口那台主机（主机的键，本机是空串）
    host: String,
    latest: Option<HostsInfo>,
    open: bool,
    /// 打开弹窗前拿着焦点的（关上时还给它）
    back: Option<FocusHandle>,
    /// 这一块和里面那一行上一次画在哪：弹窗贴着左栏右边、底边对齐那一行
    block: Rc<Cell<Bounds<Pixels>>>,
    row: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    screen: OnScreen,
    /// 正在问；前面是从哪条连接问、问哪些，变了就重新开始
    reading: Option<((usize, AskHosts), Task<()>)>,
    _observe: Subscription,
}

impl EventEmitter<PickHost> for HostsPanel {}

impl HostsPanel {
    pub(super) fn new(app: Entity<AppState>, host: String, cx: &mut Context<Self>) -> Self {
        // 本机的 kuaid 连上了、断了；主机改了名字
        let observe = cx.observe(&app, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        });
        Self {
            app,
            host,
            latest: None,
            open: false,
            back: None,
            block: Rc::new(Cell::new(Bounds::default())),
            row: Rc::new(Cell::new(Bounds::default())),
            focus: cx.focus_handle(),
            screen: OnScreen::default(),
            reading: None,
            _observe: observe,
        }
    }

    /// 窗口换到另一台主机。
    pub(super) fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        self.host = host;
        self.open = false;
        self.back = None;
        self.follow(cx);
        cx.notify();
    }

    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        (self.app.read(cx).live_conn(LOCAL)).filter(|conn| conn.can(CAP_SYSTEM))
    }

    /// 有没有这一行：本机的 kuaid 量得了才有。
    pub(super) fn shown(&self, cx: &App) -> bool {
        self.latest.is_some() || self.conn(cx).is_some()
    }

    /// 看得见就问，不然停下。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx).filter(|_| self.screen.yes()) else {
            self.reading = None;
            return;
        };
        let ask = match self.open {
            true => AskHosts::All,
            false => AskHosts::Linked,
        };
        let from = (Arc::as_ptr(&conn) as usize, ask);
        if (self.reading.as_ref()).is_some_and(|(now, _)| *now == from) {
            return;
        }
        let task = load::watch(
            cx,
            move |this: &Self, cx| Some(this.conn(cx)?.system_hosts(ask)),
            |this, sample: Option<HostsInfo>, cx| {
                if let Some(sample) = sample {
                    this.latest = Some(sample);
                    cx.notify();
                }
            },
        );
        self.reading = Some((from, task));
    }

    /// 画成什么样；还没问到是空的。
    fn view(&self, cx: &App) -> HostsView {
        let Some(latest) = &self.latest else {
            return HostsView::default();
        };
        let app = self.app.read(cx);
        let mut all = latest.clone();
        // 和主机菜单一样：经别的主机连的不列，本机写「本机」
        all.hosts.retain(|one| !one.host.contains('>'));
        for one in &mut all.hosts {
            if one.host == LOCAL {
                one.name = app.machine_name(LOCAL).to_string();
            }
        }
        front::hosts(&all, &self.host)
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
            return;
        }
        self.back = window.focused(cx);
        self.open = true;
        // 拿到焦点才收得到 Esc
        self.focus.focus(window, cx);
        self.follow(cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let back = self.back.take();
        if self.focus.is_focused(window)
            && let Some(back) = back
        {
            back.focus(window, cx);
        }
        self.follow(cx);
        cx.notify();
    }

    fn pick(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        cx.emit(PickHost(host));
    }

    /// 记下画在哪。
    fn measure(at: &Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement + use<> {
        let at = at.clone();
        canvas(move |bounds, _, _| at.set(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    fn render_row(&self, view: &HostsView, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, warning, hover, selected) = (
            theme.muted_foreground,
            theme.warning,
            theme.list_hover,
            theme.sidebar_accent,
        );
        let mine = view.hosts.iter().find(|one| one.host == self.host);
        let info = mine.and_then(|one| one.info.as_ref());
        let far = !view.far.is_empty();
        let mark = div()
            .relative()
            .flex_none()
            .size(px(15.))
            .child(Icon::new(IconName::Activity).size(px(15.)))
            .when(far, |mark| {
                mark.child(
                    div()
                        .absolute()
                        .top(px(-3.))
                        .right(px(-4.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(warning),
                )
            });
        let brief = match mine.filter(|one| !one.on) {
            Some(one) => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(one.state.clone())
                .into_any_element(),
            // 窄了依次放不下 CPU、内存：折到下一行，看不见
            None => div()
                .flex()
                .flex_row_reverse()
                .flex_wrap()
                .content_start()
                .justify_between()
                .flex_1()
                .min_w_0()
                .h(px(ROW))
                .gap_x(px(8.))
                .overflow_hidden()
                .child(Self::slot(
                    tr("磁盘"),
                    info.and_then(|info| info.disk.as_ref()),
                    None,
                    0.,
                    cx,
                ))
                .child(Self::slot(
                    tr("内存"),
                    info.map(|info| &info.mem),
                    None,
                    31.,
                    cx,
                ))
                .child(Self::slot(
                    "CPU",
                    None,
                    info.and_then(|info| info.cpu),
                    31.,
                    cx,
                ))
                .into_any_element(),
        };
        // 给读屏软件：窄了看不见的也念
        let said = [
            format!("CPU {}", load::percent(info.and_then(|info| info.cpu))),
            format!(
                "{} {}",
                tr("内存"),
                load::percent(info.and_then(|info| info.mem.percent))
            ),
            format!(
                "{} {}",
                tr("磁盘"),
                load::percent(info.and_then(|info| info.disk.as_ref()?.percent))
            ),
        ]
        .join(" · ");
        // 哪个磁盘、其他主机上哪里快满了
        let disk = info.and_then(|info| {
            let disk = info.disk.as_ref()?;
            Some(tf!("{name} 已用 {n}%", name = disk.name, n = disk.percent?))
        });
        let tip: Vec<String> = disk.into_iter().chain(view.far.iter().cloned()).collect();
        h_flex()
            .id("hosts-row")
            .aria_label(said)
            .test_support()
            .relative()
            .flex_none()
            .h(px(ROW))
            .px(px(10.))
            .gap(px(9.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .when(self.open, |row| row.bg(selected))
            .when(!self.open, |row| row.hover(|s| s.bg(hover)))
            .child(Self::measure(&self.row))
            .child(mark)
            .child(brief)
            .when(!tip.is_empty() && !self.open, |row| {
                let tip: SharedString = tip.join("\n").into();
                row.tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx))
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .into_any_element()
    }

    /// 那一行里的一样：名称和百分比，数至少占 `width`。
    fn slot(
        label: &'static str,
        meter: Option<&Meter>,
        percent: Option<u32>,
        width: f32,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let high = meter.is_some_and(|meter| meter.high);
        let color = match high {
            true => theme.warning,
            false => theme.foreground,
        };
        h_flex()
            .flex_none()
            .h(px(ROW))
            .gap(px(4.))
            .whitespace_nowrap()
            .when(high, |slot| slot.text_color(theme.warning))
            .child(label)
            .child(
                div()
                    .min_w(ui::text_px(width))
                    .text_color(color)
                    .child(load::percent(
                        percent.or(meter.and_then(|meter| meter.percent)),
                    )),
            )
    }

    /// 弹窗里的一台：名称和状态，连着的有 CPU、内存、磁盘三格。
    fn render_host(&self, index: usize, one: &HostView, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let dot = match one.dot.as_str() {
            "ok" => theme.success,
            "busy" => theme.primary,
            _ => muted,
        };
        let info = one.info.as_ref();
        let go = match one.host == self.host {
            true => tr("概览").to_string(),
            false => tf!("切换到 {name}", name = one.name),
        };
        let tip: SharedString = match one.on || one.why.is_empty() {
            true => go.into(),
            false => one.why.clone().into(),
        };
        let head = h_flex()
            .id(("hosts-head", index))
            .flex_none()
            .h(px(22.))
            .gap(px(8.))
            .text_size(ui::text_px(14.))
            .when(one.on, |head| head.font_weight(FontWeight::MEDIUM))
            .when(!one.on, |head| head.text_color(muted))
            .child(
                h_flex()
                    .flex_none()
                    .w(px(15.))
                    .justify_center()
                    .text_color(muted)
                    .child(
                        Icon::new(match one.host == LOCAL {
                            true => IconName::Monitor,
                            false => IconName::Server,
                        })
                        .size(px(13.)),
                    ),
            )
            .child(div().flex_1().min_w_0().truncate().child(one.name.clone()))
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(5.))
                    .text_size(ui::text_px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(muted)
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(dot))
                    .child(one.state.clone()),
            )
            .tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx));
        let cells = one.on.then(|| {
            let disk = info.and_then(|info| info.disk.as_ref());
            // 每个分区一行
            let disks: Vec<String> = (info.iter().flat_map(|info| &info.disks))
                .map(|disk| {
                    let used = load::percent(disk.percent);
                    format!("{}　{}　{used}", disk.name, disk.pair)
                })
                .collect();
            h_flex()
                .items_start()
                .gap(px(11.))
                .child(
                    Self::cell(
                        "CPU",
                        None,
                        None,
                        info.and_then(|info| info.cpu),
                        info.map(|info| info.cores.clone()),
                        cx,
                    )
                    .flex_none()
                    .w(ui::text_px(60.)),
                )
                .child(
                    Self::cell(tr("内存"), None, info.map(|info| &info.mem), None, None, cx)
                        .flex_none()
                        .w(ui::text_px(78.)),
                )
                .child(
                    Self::cell(
                        tr("磁盘"),
                        disk.map(|disk| disk.name.clone()),
                        disk,
                        None,
                        None,
                        cx,
                    )
                    .flex_1()
                    .id(("hosts-disk", index))
                    .when(!disks.is_empty(), |cell| {
                        let tip: SharedString = disks.join("\n").into();
                        cell.tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx))
                    }),
                )
        });
        let host = one.host.clone();
        v_flex()
            .id(("hosts-pop-row", index))
            .aria_label(format!("{} {}", one.name, one.state))
            .test_support()
            .px(px(14.))
            .map(|row| match one.on {
                true => row.pt(px(7.)).pb(px(9.)),
                false => row.py(px(5.)),
            })
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .child(head)
            .children(cells)
            .on_click(cx.listener(move |this, _, window, cx| this.pick(host.clone(), window, cx)))
            .into_any_element()
    }

    /// 一格：名称和百分比、细条、用了多少。
    fn cell(
        label: &'static str,
        name: Option<String>,
        meter: Option<&Meter>,
        percent: Option<u32>,
        more: Option<String>,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let part = percent.or(meter.and_then(|meter| meter.percent));
        let high = meter.is_some_and(|meter| meter.high);
        let title = match name {
            Some(name) => format!("{label} {name}"),
            None => label.to_string(),
        };
        let bar = div()
            .id(SharedString::from(format!("bar-{label}")))
            .mt(px(4.))
            .w_full()
            .h(px(4.))
            .rounded(px(2.));
        let bar = match part {
            // 还没读到
            None => bar.child(Skeleton::new().h(px(4.)).rounded(px(2.))),
            Some(part) => {
                let color = match high {
                    true => theme.warning,
                    false => theme.primary,
                };
                // 用了一点的至少画 2%，看得出来
                let filled = match part {
                    0 => 0.,
                    part => (part.min(100) as f32).max(2.) / 100.,
                };
                bar.bg(theme.border)
                    .child(div().h_full().rounded(px(2.)).bg(color).w(relative(filled)))
            }
        };
        let more = more
            .or_else(|| Some(meter?.pair.clone()))
            .filter(|more| !more.is_empty())
            .unwrap_or_else(|| "\u{a0}".into());
        v_flex()
            .min_w_0()
            .mt(px(5.))
            .child(
                h_flex()
                    .gap(px(4.))
                    .text_size(ui::text_px(13.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .when(high, |part| part.text_color(theme.warning))
                            .child(load::percent(part)),
                    ),
            )
            .child(bar)
            .child(
                div()
                    .mt(px(4.))
                    .whitespace_nowrap()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(more),
            )
    }

    fn render_pop(&self, view: &HostsView, cx: &mut Context<Self>) -> AnyElement {
        let at = point(self.block.get().right() + px(8.), self.row.get().bottom());
        let hosts: Vec<AnyElement> = (view.hosts.iter().enumerate())
            .map(|(index, one)| self.render_host(index, one, cx))
            .collect();
        let theme = cx.theme();
        let card = v_flex()
            .id("hosts-pop")
            .track_focus(&self.focus)
            .occlude()
            .w(px(POP_WIDTH))
            .max_h(px(640.))
            .overflow_y_scroll()
            .py(px(6.))
            .rounded(px(POP_RADIUS))
            .border_1()
            .border_color(ui::tones(cx).line_strong)
            .bg(theme.popover)
            .shadow_lg()
            .text_color(theme.foreground)
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                // 点的是那一行：交给那一行的单击（再点一次是关上）
                if !this.row.get().contains(&event.position) {
                    this.close(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .children(hosts);
        deferred(
            anchored()
                .anchor(Anchor::BottomLeft)
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .relative()
                        .child(card)
                        .child(fr_ui::floating::mark(px(POP_RADIUS))),
                ),
        )
        .with_priority(gpui_kit::base::POPUP_PRIORITY)
        .into_any_element()
    }
}

impl Render for HostsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        load::on_screen(window, cx, |this| &mut this.screen, Self::follow);
        if !self.shown(cx) {
            return div().into_any_element();
        }
        let view = self.view(cx);
        let row = self.render_row(&view, cx);
        let pop = (self.open && !view.hosts.is_empty()).then(|| self.render_pop(&view, cx));
        v_flex()
            .relative()
            .flex_none()
            .border_t_1()
            .border_color(cx.theme().sidebar_border)
            .px(px(8.))
            .pt(px(4.))
            .child(Self::measure(&self.block))
            .child(row)
            .children(pop)
            .into_any_element()
    }
}
