//! 并排：2～4 个终端排在一起；「同时输入」开着时，在一个里敲的字也送进其余几个。
//!
//! 并排的是哪几个记在 [`SshPage::split`] 里；左栏选了其中一个，右边就是并排的样子，选了别的终端
//! 是它自己（并排的那几个留着）。主机页按住 Ctrl 多选后的面板（并排打开、全部连接、运行快捷命令）
//! 也在这里。

use fr_term::terminal::Typed;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Selectable as _};

use super::*;

/// 最多并排几个
const MAX: usize = 4;
/// 并排着的终端之间的空
const GAP: f32 = 10.;

impl SshPage {
    /// 右边现在是不是并排着：显示着的终端在并排的那几个里。
    pub(super) fn splitting(&self) -> bool {
        let shown = self.shown.as_ref();
        self.split.len() >= 2 && shown.is_some_and(|slot| self.split.contains(slot))
    }

    /// 把终端 `slot` 和眼前的排在一起；已经在并排里的拿出来。
    pub(super) fn toggle_split(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.splitting() && self.split.contains(slot) {
            let beside = self.unsplit(slot);
            if self.shown.as_ref() == Some(slot) {
                self.shown = beside;
            }
        } else {
            // 眼前这个不在并排里：从它开始另排
            if !self.splitting() {
                self.split = self.shown.iter().cloned().collect();
                self.broadcast = false;
            }
            if self.split.len() < MAX && !self.split.contains(slot) {
                self.ensure_tab(slot, window, cx);
                self.split.push(slot.clone());
            }
            if self.split.len() < 2 {
                self.split.clear();
            }
        }
        self.focus_scene(window, cx);
        cx.notify();
    }

    fn end_split(&mut self, cx: &mut Context<Self>) {
        self.split.clear();
        self.broadcast = false;
        cx.notify();
    }

    /// 终端 `slot` 不在并排里了（移出、结束了）。返回它旁边的那个；剩下不到两个就不算并排了。
    pub(super) fn unsplit(&mut self, slot: &TermSlot) -> Option<TermSlot> {
        let at = self.split.iter().position(|item| item == slot)?;
        self.split.remove(at);
        let beside = (self.split.get(at)).or(self.split.last()).cloned();
        if self.split.len() < 2 {
            self.split.clear();
            self.broadcast = false;
        }
        beside
    }

    /// 终端 `from` 里敲了字：并排着、开着「同时输入」时也送进其余几个（各按自己的模式编）。
    pub(super) fn typed_in(&mut self, from: &TermSlot, typed: &Typed, cx: &mut Context<Self>) {
        if !self.broadcast || !self.splitting() || !self.split.contains(from) {
            return;
        }
        for slot in self.split.iter().filter(|slot| *slot != from) {
            if let Some(tab) = self.tab(slot) {
                tab.view.update(cx, |view, cx| view.mirror(typed, cx));
            }
        }
    }

    /// 「并排」点开的菜单：别的终端，点一个和眼前的排到一起；并排着时是加进来、拿出去，最后一项
    /// 「取消并排」。
    fn split_menu(
        &self,
        lines: &[HostLines],
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let splitting = self.splitting();
        let full = splitting && self.split.len() >= MAX;
        // 名字、哪个终端、在不在并排里
        let mut items: Vec<(SharedString, TermSlot, bool)> = Vec::new();
        // 能开几个终端的才并排
        for host in lines.iter().filter(|host| host.many) {
            for line in host.lines.iter().filter(|line| line.look == Look::Term) {
                if !splitting && self.shown.as_ref() == Some(&line.slot) {
                    continue;
                }
                let name = format!("{} / {}", host.name, line.name);
                let on = splitting && self.split.contains(&line.slot);
                items.push((name.into(), line.slot.clone(), on));
            }
        }
        move |mut menu, _, _| {
            if items.is_empty() {
                return menu.item(PopupMenuItem::new(tr("暂无其他终端")).disabled(true));
            }
            for (name, slot, on) in &items {
                let (this, slot) = (this.clone(), slot.clone());
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .checked(*on)
                        .disabled(full && !*on)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.toggle_split(&slot, window, cx))
                                .ok();
                        }),
                );
            }
            if !splitting {
                return menu;
            }
            let this = this.clone();
            menu.separator().item(
                PopupMenuItem::new(tr("取消并排")).on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.end_split(cx)).ok();
                }),
            )
        }
    }

    /// 顶栏的「并排」。
    pub(super) fn render_split_button(
        &self,
        lines: &[HostLines],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let splitting = self.splitting();
        let button = Button::new("ssh-split")
            .ghost()
            .small()
            .icon(ui::icon(IconName::Columns2))
            .selected(splitting);
        // 并排着的时候写出字来（和「同时输入」一排）；平时只有图标
        let button = match splitting {
            true => button.label(tr("并排")),
            false => button,
        };
        div()
            .id("ssh-split-tip")
            .flex_none()
            .when(!splitting, |el| {
                el.tooltip(|window, cx| ui::tip(tr("并排"), window, cx))
            })
            .child(button.dropdown_menu_with_anchor(Anchor::TopRight, self.split_menu(lines, cx)))
            .into_any_element()
    }

    /// 并排着的几个终端。
    pub(super) fn render_split(
        &self,
        lines: &[HostLines],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (bg, fg, border, primary) = (
            theme.background,
            theme.foreground,
            theme.border,
            theme.primary,
        );
        let panes: Vec<(&HostLines, &Line, &Tab)> = (self.split.iter())
            .filter_map(|slot| {
                let mut hosts = lines.iter();
                let host = hosts.find(|host| host.lines.iter().any(|line| line.slot == *slot))?;
                let line = host.lines.iter().find(|line| line.slot == *slot)?;
                Some((host, line, self.tab(slot)?))
            })
            .collect();
        // 一台主机只并排着一个终端时只写主机名
        let label = |host: &HostLines, line: &Line| -> SharedString {
            match panes
                .iter()
                .filter(|(other, ..)| other.id == host.id)
                .count()
            {
                1 => host.name.clone(),
                _ => format!("{} / {}", host.name, line.name).into(),
            }
        };
        let typing =
            (panes.iter()).any(|(.., tab)| tab.view.focus_handle(cx).contains_focused(window, cx));
        let title: Vec<String> = (panes.iter())
            .map(|(host, line, _)| label(host, line).to_string())
            .collect();
        // 快捷命令：同时输入时各个都运行，平时只在眼前这个里
        let terms: Vec<TermId> = (panes.iter())
            .filter(|(_, line, _)| {
                line.mark == Mark::On && (self.broadcast || self.shown.as_ref() == Some(&line.slot))
            })
            .filter_map(|(_, line, _)| line.id.clone())
            .collect();
        let head = h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(6.))
            .child(
                ui::clipped("ssh-split-title", title.join(tr("、")))
                    .flex_1()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .child(self.render_split_button(lines, cx))
            .child(
                Button::new("ssh-broadcast")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Keyboard))
                    .label(tr("同时输入"))
                    .selected(self.broadcast)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.broadcast = !this.broadcast;
                        this.focus_scene(window, cx);
                        cx.notify();
                    })),
            )
            .child(self.render_snippet_button(terms, cx));
        let mut cells: Vec<AnyElement> = Vec::new();
        for (index, (host, line, tab)) in panes.iter().enumerate() {
            let state = tab.view.read(cx).ssh_state();
            let focused = tab.view.focus_handle(cx).contains_focused(window, cx);
            // 同时输入时，敲的字各个都收得到：都亮
            let lit = focused || (self.broadcast && typing);
            let server = self.app.read(cx).ssh_host(&self.home, &host.id);
            let overlay = self.render_overlay(host, line, server.as_ref(), &state, cx);
            let dimmed = matches!(state, SshState::Lost(_) | SshState::Offline);
            let (focus_slot, out_slot) = (line.slot.clone(), line.slot.clone());
            let out = fr_ui::side_row::row_button(("ssh-pane-out", index), IconName::X, cx)
                .cursor_pointer()
                .tooltip(|window, cx| ui::tip(tr("移出并排"), window, cx))
                // 不算点了这一格：眼前的那个不跟着换
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_split(&out_slot, window, cx);
                }));
            let top = h_flex()
                .flex_none()
                .h(px(30.))
                .pl(px(10.))
                .pr(px(4.))
                .gap(px(8.))
                .border_b_1()
                .border_color(border)
                .text_size(ui::text_px(13.))
                .child(host_chip(host.color, 16., &host.way))
                .child(div().flex_1().min_w_0().truncate().child(label(host, line)))
                .child(Self::mark_badge(line.mark, cx))
                .child(out);
            let cell = v_flex()
                .id(("ssh-pane", index))
                .flex_1()
                .min_w_0()
                .h_full()
                .rounded(px(12.))
                .border_1()
                .border_color(if lit { primary.opacity(0.5) } else { border })
                .bg(bg)
                .overflow_hidden()
                .on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                    // 点了哪个，左栏就亮哪个，快捷命令也送进它
                    this.shown = Some(focus_slot.clone());
                    cx.notify();
                }))
                .child(top)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .p(px(4.))
                        .on_drag_move(Self::drag_watch(line.slot.clone(), cx))
                        .child(
                            div()
                                .size_full()
                                .when(dimmed, |el| el.opacity(0.55))
                                .child(tab.view.clone()),
                        )
                        .children(overlay)
                        .children(self.render_drop_tip(host, &line.slot, cx)),
                );
            cells.push(cell.into_any_element());
        }
        // 四个是两行，别的排成一行
        let row = |cells: Vec<AnyElement>| h_flex().flex_1().min_h_0().gap(px(GAP)).children(cells);
        let body = v_flex()
            .flex_1()
            .min_h_0()
            .mx(px(12.))
            .mb(px(12.))
            .gap(px(GAP));
        let body = match cells.len() {
            4 => {
                let bottom = cells.split_off(2);
                body.child(row(cells)).child(row(bottom))
            }
            _ => body.child(row(cells)),
        };
        let hosts: Vec<&str> = panes.iter().map(|(host, ..)| host.id.as_str()).collect();
        let uploads = self.render_uploads(&hosts, cx);
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(head)
            .child(body)
            .children(uploads)
            .into_any_element()
    }

    // ---- 主机页的多选 ----

    /// 按住 Ctrl 点卡片：加进多选，已经选了的去掉。选了两台以上右边是多选的面板。
    pub(super) fn toggle_pick(&mut self, id: &str, cx: &mut Context<Self>) {
        // 头一回：正看着详情的那台也算上
        if self.picks.is_empty() {
            self.picks = self.picked.iter().cloned().collect();
        }
        match self.picks.iter().position(|item| item == id) {
            Some(at) => drop(self.picks.remove(at)),
            None => self.picks.push(id.to_string()),
        }
        // 只剩一台：看它的详情
        self.picked = self.picks.last().cloned();
        if self.picks.len() < 2 {
            self.picks.clear();
        }
        self.armed = None;
        self.group_form = None;
        cx.notify();
    }

    /// 主机 `id` 打开着的头一个；没有就照默认的视图打开，连不上、断开了的再连一次。不转过去；缺插件的不动。
    fn wake_host(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TermSlot> {
        let way = self.way_of(id, cx);
        let look = match self
            .open_look(id, cx)
            .filter(|_| !open::terminal_first(&way))
        {
            Some((look, mark)) => {
                if matches!(mark, Mark::Failed | Mark::Lost) {
                    self.open_view(id, look, window, cx);
                }
                return None;
            }
            None if !self.numbers(id, cx).is_empty() => Look::Term,
            None if !usable(&way) => return None,
            None => open::first_look(&way),
        };
        if look != Look::Term {
            self.open_view(id, look, window, cx);
            return None;
        }
        let slot = TermSlot {
            entry: data::entry(&self.home, id),
            number: self.numbers(id, cx).first().copied().unwrap_or(1),
        };
        self.ensure_tab(&slot, window, cx);
        if let Some(tab) = self.tab(&slot) {
            let state = tab.view.read(cx).ssh_state();
            if matches!(state, SshState::Failed(_) | SshState::Lost(_)) {
                tab.view.update(cx, |view, cx| view.reconnect(cx));
            }
        }
        Some(slot)
    }

    /// 「并排打开」：选的各台的第一个终端排在一起（没有的开一个）。
    fn open_beside(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let slots: Vec<TermSlot> = (ids.iter().take(MAX))
            .filter_map(|id| self.wake_host(id, window, cx))
            .collect();
        let Some(first) = slots.first().cloned() else {
            return;
        };
        self.split = slots;
        self.broadcast = false;
        self.picks.clear();
        self.select(first, window, cx);
    }

    /// 「全部连接」：选的各台都连上，留在主机页。
    fn connect_all(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        for id in ids {
            // 终端画不出来，等不到画出来时再开
            let slot = self.wake_host(id, window, cx);
            if let Some(tab) = slot.and_then(|slot| self.tab(&slot)) {
                tab.view.update(cx, |view, cx| view.start_hidden(cx));
            }
        }
        cx.notify();
    }

    /// 多选了几台时右边的面板。
    pub(super) fn render_picks(
        &self,
        hosts: &[Host],
        lines: &[HostLines],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let picked: Vec<&Host> = (self.picks.iter())
            .filter_map(|id| hosts.iter().find(|host| host.id == *id))
            .collect();
        let ids: Vec<String> = picked.iter().map(|host| host.id.clone()).collect();
        // 各台里能运行命令的那个终端（第一个连着的）
        let terms: Vec<TermId> = (lines.iter())
            .filter(|host| ids.contains(&host.id))
            .filter_map(|host| host.live_term()?.id.clone())
            .collect();
        let head = h_flex()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf!("已选 {n} 台", n = picked.len().to_string())),
            )
            .child(
                ui::head_button("ssh-picks-clear", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("取消选择"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picks.clear();
                        this.picked = None;
                        cx.notify();
                    })),
            );
        let body = v_flex().children(picked.iter().map(|host| {
            h_flex()
                .h(px(28.))
                .gap(px(10.))
                .text_size(ui::text_px(13.5))
                .child(host_chip(
                    self.host_color(Some(host), cx),
                    18.,
                    &self.way(host, cx),
                ))
                .child(div().flex_1().min_w_0().truncate().child(host.name.clone()))
        }));
        // 只有打开就是终端的能并排
        let beside: Vec<String> = (picked.iter())
            .filter(|host| open::opens_term(&self.way(host, cx)))
            .map(|host| host.id.clone())
            .collect();
        let (over, few, all) = (beside.len() > MAX, beside.len() < 2, ids);
        let foot = v_flex()
            .child(
                Button::new("ssh-picks-split")
                    .primary()
                    .w_full()
                    .icon(ui::icon(IconName::Columns2))
                    .label(tr("并排打开"))
                    .disabled(over || few)
                    .when(few, |button| {
                        button.tooltip(tr("至少需要 2 台能打开终端的主机"))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_beside(&beside, window, cx)
                    })),
            )
            .when(over, |foot| {
                foot.child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(tf!("最多并排 {n} 台。", n = MAX.to_string())),
                )
            })
            .child(
                Button::new("ssh-picks-connect")
                    .secondary()
                    .w_full()
                    .label(tr("全部连接"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.connect_all(&all, window, cx)),
                    ),
            )
            .child(
                Button::new("ssh-picks-run")
                    .secondary()
                    .w_full()
                    .icon(ui::icon(IconName::Zap))
                    .label(tr("运行快捷命令"))
                    .dropdown_menu(self.snippet_menu(terms, cx)),
            );
        Self::panel(head, body, foot, cx)
    }
}
