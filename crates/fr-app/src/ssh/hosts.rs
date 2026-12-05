//! 主机页（左栏「新建连接」）：窗口的那台主机上保存的主机。
//!
//! 顶上搜索框（输入 `用户名@主机地址` 回车直接连，不用先添加）和「添加 SSH 主机」；下面一行分组筛选
//! （全部、最近、各分组、「+」新建分组）；再下面按分组排的卡片。单击卡片在右边看详情，双击、卡片上
//! 的按钮是连接。分组可以设默认的用户名、密钥、跳板机，组里的主机没填的用它（kuaid 连接时套，见
//! `fr_core::store::Store::resolved`）。

use fr_core::store::Group;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Selectable as _};

use super::*;

/// 卡片最窄这么宽，一行排几张按它算
const CARD_MIN: f32 = 250.;
const CARD_GAP: f32 = 10.;
/// 右边详情、分组面板的宽度
const PANEL_WIDTH: f32 = 320.;
/// 分组可选的颜色
const COLORS: [&str; 6] = [
    "#fb7185", "#fbbf24", "#34d399", "#8aaaff", "#c4a7ff", "#94a3b8",
];

/// 分组筛选。
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    All,
    Recent,
    Group(String),
}

/// 右边的分组面板（新建、编辑）。
pub(super) struct GroupForm {
    /// 改哪个分组；新建是 None
    id: Option<String>,
    name: Entity<InputState>,
    user: Entity<InputState>,
    key: Entity<InputState>,
    color: String,
    jump: Option<String>,
}

/// 分组的颜色：设了的用设的，没设按名字落在可选的几种上。
pub(super) fn group_color(group: &Group, cx: &App) -> Hsla {
    let fallback = COLORS[ui::name_slot(&group.name, COLORS.len())];
    (group.color.as_deref())
        .and_then(hex_color)
        .or_else(|| hex_color(fallback))
        .unwrap_or(cx.theme().muted_foreground)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 搜索框里的字是不是一个能直接连的地址（`用户名@主机地址`，可以带端口）。
fn direct_target(text: &str) -> Option<Target> {
    let text = text.trim();
    if text.contains(char::is_whitespace) || !text.contains('@') || !Target::well_formed(text) {
        return None;
    }
    let target = Target::parse(text);
    let ok = !target.host.is_empty()
        && !target.user.is_empty()
        && (target.port.is_empty() || target.port_ok());
    ok.then_some(target)
}

impl SshPage {
    /// 筛选、搜索以后列出来的主机。
    fn listed(&self, cx: &App) -> Vec<Host> {
        let app = self.app.read(cx);
        let text = self.search.read(cx).value().trim().to_lowercase();
        let mut hosts = app.ssh_hosts(&self.home);
        hosts.retain(|host| {
            let server = host;
            let hit = text.is_empty()
                || server.name.to_lowercase().contains(&text)
                || server.destination.to_lowercase().contains(&text);
            let kept = match &self.filter {
                Filter::All => true,
                Filter::Recent => app.ssh_recent(&self.home, &server.id).is_some(),
                Filter::Group(id) => server.group.as_deref() == Some(id.as_str()),
            };
            hit && kept
        });
        if self.filter == Filter::Recent {
            hosts.sort_by_key(|host| {
                std::cmp::Reverse(app.ssh_recent(&self.home, &host.id).unwrap_or(0))
            });
            hosts.truncate(12);
        }
        hosts
    }

    /// 搜索框里按了回车：是 `用户名@主机地址` 就直接连（表里没有这个地址的先存一台）；不是的话
    /// 只筛出一台时连它。
    pub(super) fn search_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(target) = direct_target(&text) else {
            if let [only] = self.listed(cx).as_slice() {
                let id = only.id.clone();
                self.clear_search(window, cx);
                self.connect_host(&id, window, cx);
            }
            return;
        };
        let destination = target.compose();
        let known = (self.app.read(cx).ssh_hosts(&self.home).into_iter())
            .find(|host| host.destination == destination)
            .map(|host| host.id);
        let id = match known {
            Some(id) => id,
            None => {
                let id = self.app.read(cx).ssh_new_id(&self.home, 'h');
                let host = Host {
                    id: id.clone(),
                    name: target.host.clone(),
                    destination,
                    ..Host::default()
                };
                let home = self.home.clone();
                if !(self.app).update(cx, |app, cx| app.put_host(&home, host, cx)) {
                    return;
                }
                id
            }
        };
        self.clear_search(window, cx);
        self.connect_host(&id, window, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
    }

    fn pick(&mut self, id: &str, cx: &mut Context<Self>) {
        self.picked = Some(id.to_string());
        self.picks.clear();
        self.group_form = None;
        self.import = None;
        cx.notify();
    }

    /// 双击卡片是连接。第一下打开详情、卡片跟着重排，第二下可能落在别的卡片或详情面板上，
    /// 所以按第一下点的那台算，在捕获阶段拦下，不让第二下点到别的东西。
    fn double_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let armed = self.armed.take();
        if event.button == MouseButton::Left
            && event.click_count >= 2
            && let Some(id) = armed
        {
            cx.stop_propagation();
            self.connect_host(&id, window, cx);
        }
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        cx.notify();
    }

    // ---- 主机 ----

    /// 「复制主机」：照它再存一台，名字后面加「副本」，然后打开表单改。
    fn duplicate_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.app.read(cx).ssh_host(&self.home, id) else {
            return;
        };
        let new_id = self.app.read(cx).ssh_new_id(&self.home, 'h');
        let copy = Host {
            id: new_id.clone(),
            name: tf!("{name} 副本", name = host.name),
            ..host
        };
        let home = self.home.clone();
        if (self.app).update(cx, |app, cx| app.put_host(&home, copy, cx)) {
            self.picked = Some(new_id.clone());
            self.edit_host(&new_id, window, cx);
        }
    }

    /// 「移除主机…」：先问一句。
    fn remove_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.app.read(cx).ssh_host(&self.home, id) else {
            return;
        };
        let (app, home, id) = (self.app.clone(), self.home.clone(), id.to_string());
        let mut detail = host.destination.clone();
        // 选它当跳板机的主机改为直接连接
        let users: Vec<String> = (self.app.read(cx).ssh_hosts(&home).iter())
            .filter(|other| other.jump.as_deref() == Some(id.as_str()))
            .map(|other| other.name.clone())
            .collect();
        if !users.is_empty() {
            detail.push('\n');
            let text = tf!(
                "{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n",
                names = users.join(tr("、"))
            );
            detail.push_str(text.trim_end());
        }
        // 它开着的 SSH 终端一起结束
        let count = self.numbers(&id, cx).len();
        if count > 0 {
            detail.push('\n');
            detail.push_str(tf!("将结束 {n} 个终端。", n = count.to_string()).trim_end());
        }
        crate::manager::confirm(
            tf!("移除主机 {name}？", name = host.name),
            detail,
            tr("移除主机"),
            true,
            window,
            cx,
            move |cx| {
                app.update(cx, |app, cx| {
                    app.remove_host(&home, &id, cx);
                })
            },
        );
    }

    // ---- 分组 ----

    fn open_group_form(
        &mut self,
        group: Option<Group>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken = self.app.read(cx).ssh_groups(&self.home).len();
        let mut input = |hint: &'static str, value: &str| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value.to_string(), window, cx);
                state
            })
        };
        let old = group.clone().unwrap_or_default();
        let form = GroupForm {
            id: group.map(|group| group.id),
            name: input(tr("例如「生产」"), &old.name),
            user: input(tr("未设置"), old.user.as_deref().unwrap_or_default()),
            key: input(
                tr("默认密钥和 ssh-agent"),
                old.identity_file.as_deref().unwrap_or_default(),
            ),
            color: old
                .color
                .unwrap_or_else(|| COLORS[taken % COLORS.len()].to_string()),
            jump: old.jump,
        };
        form.name.focus_handle(cx).focus(window, cx);
        self.group_form = Some(form);
        self.picked = None;
        self.import = None;
        cx.notify();
    }

    fn save_group(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.group_form else {
            return;
        };
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let name = read(&form.name);
        if name.is_empty() {
            return;
        }
        let filled = |text: String| (!text.is_empty()).then_some(text);
        let id = match &form.id {
            Some(id) => id.clone(),
            None => self.app.read(cx).ssh_new_id(&self.home, 'g'),
        };
        let group = Group {
            id: id.clone(),
            name,
            color: Some(form.color.clone()),
            user: filled(read(&form.user)),
            identity_file: filled(read(&form.key)),
            jump: form.jump.clone(),
        };
        let fresh = form.id.is_none();
        let home = self.home.clone();
        if (self.app).update(cx, |app, cx| app.put_group(&home, group, cx)) {
            self.group_form = None;
            if fresh {
                self.filter = Filter::Group(id);
            }
        }
        cx.notify();
    }

    fn remove_group(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self.app.read(cx).ssh_groups(&self.home);
        let Some(group) = groups.into_iter().find(|group| group.id == id) else {
            return;
        };
        let (this, id) = (cx.entity().downgrade(), id.to_string());
        crate::manager::confirm(
            tf!("删除分组 {name}？", name = group.name),
            tr("组内的主机将变为未分组，不会移除。").to_string(),
            tr("删除分组"),
            true,
            window,
            cx,
            move |cx| {
                this.update(cx, |this, cx| {
                    let home = this.home.clone();
                    if (this.app).update(cx, |app, cx| app.remove_group(&home, &id, cx)) {
                        this.group_form = None;
                        if this.filter == Filter::Group(id.clone()) {
                            this.filter = Filter::All;
                        }
                    }
                    cx.notify();
                })
                .ok();
            },
        );
    }

    // ---- 画 ----

    /// 筛选那一行的一格。
    fn chip(
        id: impl Into<ElementId>,
        on: bool,
        mark: Option<AnyElement>,
        label: SharedString,
        count: Option<usize>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, selected, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
        );
        let dim = ui::tones(cx).dim;
        h_flex()
            .id(id)
            .flex_none()
            .h(px(28.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(14.))
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .when(on, |chip| chip.bg(selected).text_color(fg))
            .when(!on, |chip| {
                chip.text_color(muted).hover(|s| s.bg(hover).text_color(fg))
            })
            .children(mark)
            .child(label)
            .children(count.map(|count| {
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
                    .child(count.to_string())
            }))
    }

    fn render_chips(&self, hosts: &[Host], groups: &[Group], cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let all = Self::chip(
            "ssh-filter-all",
            self.filter == Filter::All,
            None,
            tr("全部").into(),
            Some(hosts.len()),
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.set_filter(Filter::All, cx)));
        let recent = Self::chip(
            "ssh-filter-recent",
            self.filter == Filter::Recent,
            Some(Icon::new(IconName::Clock).size(px(13.)).into_any_element()),
            tr("最近").into(),
            None,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.set_filter(Filter::Recent, cx)));
        let mut row = h_flex()
            .flex_none()
            .flex_wrap()
            .px(px(20.))
            .pb(px(10.))
            .gap(px(4.))
            .child(all)
            .child(recent);
        for (index, group) in groups.iter().enumerate() {
            let count = (hosts.iter())
                .filter(|host| host.group.as_deref() == Some(group.id.as_str()))
                .count();
            let filter = Filter::Group(group.id.clone());
            let mark = ui::hue_mark(group_color(group, cx), 8.).into_any_element();
            row = row.child(
                Self::chip(
                    ("ssh-filter-group", index),
                    self.filter == filter,
                    Some(mark),
                    group.name.clone().into(),
                    Some(count),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter.clone(), cx))),
            );
        }
        row = row.child(
            Self::chip("ssh-group-add", false, None, "".into(), None, cx)
                .px(px(7.))
                .child(Icon::new(IconName::Plus).size(px(13.)))
                .tooltip(|window, cx| ui::tip(tr("新建分组"), window, cx))
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_group_form(None, window, cx)),
                ),
        );
        if !self.is_local() {
            let home = self.home_name(cx);
            let tip = tf!("主机保存在 {home}，由它发起连接。", home);
            row = row.child(div().flex_1()).child(
                h_flex()
                    .id("ssh-via")
                    .flex_none()
                    .gap(px(6.))
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(Icon::new(IconName::Server).size(px(13.)))
                    .child(tf!("由 {home} 发起连接", home))
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx)),
            );
        }
        row.into_any_element()
    }

    fn render_card(
        &self,
        index: usize,
        host: &Host,
        width: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, border, primary, hover, success) = (
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.list_hover,
            theme.success,
        );
        let server = host;
        let picked = match self.picks.is_empty() {
            true => self.picked.as_deref() == Some(server.id.as_str()),
            false => self.picks.contains(&server.id),
        };
        let on = self.group_form.is_none() && picked;
        let color = self.host_color(Some(host), cx);
        let address = where_text(&self.app.read(cx).ssh_destination(&self.home, host));
        let (for_pick, for_go) = (server.id.clone(), server.id.clone());
        let go = Button::new(("ssh-card-go", index))
            .small()
            .label(match live {
                true => tr("打开"),
                false => tr("连接"),
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.connect_host(&for_go, window, cx);
            }));
        h_flex()
            .id(("ssh-card", index))
            .group("ssh-card")
            .flex_none()
            .w(px(width))
            .h(px(62.))
            .px(px(12.))
            .gap(px(12.))
            .rounded(px(10.))
            .border_1()
            .cursor_pointer()
            .map(|card| match on {
                true => card.border_color(primary).bg(primary.opacity(0.08)),
                false => card.border_color(border).hover(|s| s.bg(hover)),
            })
            .child(host_chip(color, 34.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(ui::text_px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(server.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(address),
                    ),
            )
            // 按钮平时不显示也占着位置：放在标记左边，圆点才贴着卡片右边
            .child(
                div()
                    .flex_none()
                    .invisible()
                    .group_hover("ssh-card", |s| s.visible())
                    .child(go),
            )
            .children(live.then(|| div().flex_none().size(px(7.)).rounded_full().bg(success)))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                // 按住 Ctrl 点：多选
                let modifiers = event.modifiers();
                if modifiers.control || modifiers.platform {
                    this.toggle_pick(&for_pick, cx);
                    return;
                }
                this.armed = Some(for_pick.clone());
                this.pick(&for_pick, cx);
            }))
            .into_any_element()
    }

    /// 一段的标题：色块、分组名、几台，悬停出「编辑分组」。
    fn section_head(
        &self,
        index: usize,
        group: Option<&Group>,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let dim = ui::tones(cx).dim;
        let (mark, name): (AnyElement, SharedString) = match group {
            Some(group) => (
                ui::hue_mark(group_color(group, cx), 8.).into_any_element(),
                group.name.clone().into(),
            ),
            None if self.filter == Filter::Recent => (
                Icon::new(IconName::Clock).size(px(13.)).into_any_element(),
                tr("最近连接").into(),
            ),
            None => (
                ui::hue_mark(dim, 8.).into_any_element(),
                tr("未分组").into(),
            ),
        };
        let edit = group.cloned().map(|group| {
            Self::row_button(("ssh-group-edit", index), IconName::Pencil, cx)
                .invisible()
                .group_hover("ssh-section", |s| s.visible())
                .tooltip(|window, cx| ui::tip(tr("编辑分组"), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_group_form(Some(group.clone()), window, cx)
                }))
        });
        h_flex()
            .id(("ssh-section", index))
            .group("ssh-section")
            .flex_none()
            .w_full()
            .h(px(30.))
            .mt(px(6.))
            .gap(px(8.))
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .child(mark)
            .child(name)
            .child(div().text_color(dim).child(count.to_string()))
            .children(edit)
            .into_any_element()
    }

    /// 详情里的一行：名字、值，值后面可以带「分组」（用的是分组的默认值）。
    fn detail_row(label: &'static str, value: SharedString, inherited: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let (muted, chip_bg) = (theme.muted_foreground, theme.secondary);
        h_flex()
            .items_start()
            .gap(px(12.))
            .text_size(ui::text_px(13.))
            .child(div().w(px(72.)).flex_none().text_color(muted).child(label))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().min_w_0().whitespace_normal().child(value))
                    .children(inherited.then(|| {
                        div()
                            .flex_none()
                            .px(px(6.))
                            .rounded(px(4.))
                            .bg(chip_bg)
                            .text_size(ui::text_px(11.5))
                            .text_color(muted)
                            .child(tr("分组"))
                    })),
            )
    }

    /// 右边的面板壳：顶上一条、中间滚动、底下按钮。
    pub(super) fn panel(head: Div, body: Div, foot: Div, cx: &App) -> AnyElement {
        let theme = cx.theme();
        v_flex()
            .w(px(PANEL_WIDTH))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(head.flex_none().h(px(52.)).px(px(16.)).gap(px(10.)))
            .child(
                div().flex_1().min_h_0().child(
                    body.id("ssh-panel-body")
                        .size_full()
                        .px(px(16.))
                        .pb(px(12.))
                        .gap(px(9.))
                        .overflow_y_scroll(),
                ),
            )
            .child(foot.flex_none().p(px(16.)).gap(px(8.)))
            .into_any_element()
    }

    fn render_details(&self, host: &Host, live: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, success) = (theme.muted_foreground, theme.success);
        let dim = ui::tones(cx).dim;
        let server = host;
        let app = self.app.read(cx);
        let resolved = (app.ssh_resolved(&self.home, &server.id)).unwrap_or_else(|| server.clone());
        let (own, used) = (
            Target::parse(&server.destination),
            Target::parse(&resolved.destination),
        );
        let groups = app.ssh_groups(&self.home);
        let group =
            (server.group.as_deref()).and_then(|id| groups.iter().find(|group| group.id == id));
        let name_of = |id: &str| -> SharedString {
            app.ssh_host(&self.home, id)
                .map_or_else(|| id.to_string(), |host| host.name)
                .into()
        };
        let user: SharedString = match used.user.is_empty() {
            true => tr("默认").into(),
            false => used.user.clone().into(),
        };
        let auth: SharedString = match (server.password_auth, &resolved.identity_file) {
            (true, _) => tr("密码").into(),
            (false, Some(file)) => {
                tf!("密钥 {file}", file = crate::settings::base_name(file)).into()
            }
            (false, None) => tr("密钥").into(),
        };
        let jump: SharedString = match &resolved.jump {
            Some(id) => name_of(id),
            None => tr("无").into(),
        };
        let last: SharedString = match app.ssh_recent(&self.home, &server.id) {
            Some(at) => crate::tasks::text::ago(at, now_secs()).into(),
            None => tr("从未连接").into(),
        };
        let port: SharedString = match used.port.is_empty() {
            true => "22".into(),
            false => used.port.clone().into(),
        };
        let status = match live {
            0 => h_flex()
                .gap(px(6.))
                .child(div().size(px(7.)).rounded_full().bg(dim))
                .child(tr("未连接")),
            n => h_flex()
                .gap(px(6.))
                .child(div().size(px(7.)).rounded_full().bg(success))
                .child(tf!("{n} 个终端", n = n.to_string())),
        };
        let color = self.host_color(Some(host), cx);
        let menu = {
            let (this, id) = (cx.entity().downgrade(), server.id.clone());
            move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                let at = || (this.clone(), id.clone());
                let (term, copy, remove) = (at(), at(), at());
                menu.item(
                    PopupMenuItem::new(tr("新建终端")).on_click(move |_, window, cx| {
                        (term.0)
                            .update(cx, |this, cx| this.open_terminal(&term.1, window, cx))
                            .ok();
                    }),
                )
                .item(
                    PopupMenuItem::new(tr("复制主机")).on_click(move |_, window, cx| {
                        (copy.0)
                            .update(cx, |this, cx| this.duplicate_host(&copy.1, window, cx))
                            .ok();
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(tr("移除主机…")).on_click(move |_, window, cx| {
                        (remove.0)
                            .update(cx, |this, cx| this.remove_host(&remove.1, window, cx))
                            .ok();
                    }),
                )
            }
        };
        let head = h_flex()
            .child(host_chip(color, 30.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(server.name.clone()),
                    )
                    .child(status.text_size(ui::text_px(12.)).text_color(muted)),
            )
            .child(crate::repo::more_tools("ssh-host-more", menu))
            .child(
                ui::head_button("ssh-panel-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picked = None;
                        cx.notify();
                    })),
            );
        let inherits_user = own.user.is_empty() && !used.user.is_empty();
        let inherits_key = !server.password_auth
            && server.identity_file.is_none()
            && resolved.identity_file.is_some();
        let inherits_jump = server.jump.is_none() && resolved.jump.is_some();
        let body = v_flex()
            .child(Self::detail_row(
                tr("主机地址"),
                used.host.clone().into(),
                false,
                cx,
            ))
            .child(Self::detail_row(tr("端口"), port, false, cx))
            .child(Self::detail_row(tr("用户名"), user, inherits_user, cx))
            .child(Self::detail_row(tr("登录方式"), auth, inherits_key, cx))
            .child(Self::detail_row(tr("跳板机"), jump, inherits_jump, cx))
            .child(Self::detail_row(
                tr("分组"),
                match group {
                    Some(group) => group.name.clone().into(),
                    None => tr("未分组").into(),
                },
                false,
                cx,
            ))
            .child(Self::detail_row(tr("上次连接"), last, false, cx))
            .children(
                (server.note.clone())
                    .map(|note| Self::detail_row(tr("备注"), note.into(), false, cx)),
            );
        // 连着的才有负载
        let body = match self.render_load(&server.id, cx) {
            Some(load) => body.child(load.pt(px(6.))),
            None => body,
        };
        let body = body.child(self.render_host_forwards(&server.id, cx));
        let (go, edit) = (server.id.clone(), server.id.clone());
        let foot = v_flex()
            .child(
                Button::new("ssh-detail-go")
                    .primary()
                    .w_full()
                    .label(match live {
                        0 => tr("连接"),
                        _ => tr("打开终端"),
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.connect_host(&go, window, cx)),
                    ),
            )
            .child(
                Button::new("ssh-detail-edit")
                    .w_full()
                    .label(tr("编辑…"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_host(&edit, window, cx)),
                    ),
            );
        Self::panel(head, body, foot, cx)
    }

    fn render_group_form(&self, form: &GroupForm, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let app = self.app.read(cx);
        let hosts = app.ssh_hosts(&self.home);
        let count = match &form.id {
            Some(id) => (hosts.iter())
                .filter(|host| host.group.as_deref() == Some(id.as_str()))
                .count(),
            None => 0,
        };
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(label),
                )
                .child(Input::new(input))
        };
        let dots =
            h_flex()
                .gap(px(8.))
                .children(COLORS.iter().enumerate().map(|(index, color)| {
                    let on = form.color == *color;
                    let fill = hex_color(color).unwrap_or(muted);
                    div()
                        .id(("ssh-group-color", index))
                        .size(px(22.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .border_2()
                        .border_color(if on { fg } else { fill.opacity(0.) })
                        .child(div().size(px(14.)).rounded_full().bg(fill))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = &mut this.group_form {
                                form.color = color.to_string();
                            }
                            cx.notify();
                        }))
                }));
        // 跳板机：这台主机上保存的别的主机
        let choices: Vec<(String, SharedString)> = hosts
            .iter()
            .map(|host| (host.id.clone(), host.name.clone().into()))
            .collect();
        let chosen: SharedString = (form.jump.as_deref())
            .and_then(|id| choices.iter().find(|(other, _)| other == id))
            .map_or_else(|| tr("直接连接").into(), |(_, name)| name.clone());
        let (this, jump_now) = (cx.entity().downgrade(), form.jump.clone());
        let jump = Button::new("ssh-group-jump")
            .outline()
            .w_full()
            .child(h_flex().child(chosen))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let pick = |to: Option<String>| {
                    let this = this.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let to = to.clone();
                        this.update(cx, |this, cx| {
                            if let Some(form) = &mut this.group_form {
                                form.jump = to;
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                };
                let mut menu = menu.min_w(px(260.)).item(
                    PopupMenuItem::new(tr("直接连接"))
                        .checked(jump_now.is_none())
                        .on_click(pick(None)),
                );
                if !choices.is_empty() {
                    menu = menu.separator();
                }
                for (id, name) in &choices {
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(jump_now.as_deref() == Some(id.as_str()))
                            .on_click(pick(Some(id.clone()))),
                    );
                }
                menu
            });
        let title = match form.id.is_some() {
            true => tr("编辑分组"),
            false => tr("新建分组"),
        };
        let head = h_flex()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                ui::head_button("ssh-group-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.group_form = None;
                        cx.notify();
                    })),
            );
        let body = v_flex()
            .child(field(tr("名称"), &form.name))
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(tr("颜色")),
                    )
                    .child(dots),
            )
            .child(
                h_flex()
                    .pt(px(8.))
                    .gap(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(ui::text_px(13.))
                    .child(tr("默认值"))
                    .when(form.id.is_some(), |row| {
                        row.child(
                            div()
                                .font_weight(FontWeight::NORMAL)
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(tf!("{n} 台主机", n = count.to_string())),
                        )
                    }),
            )
            .child(field(tr("用户名"), &form.user))
            .child(field(tr("密钥"), &form.key))
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(tr("跳板机")),
                    )
                    .child(jump),
            )
            .child(
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .whitespace_normal()
                    .child(tr("主机留空的项使用分组默认值。")),
            );
        let named = !form.name.read(cx).value().trim().is_empty();
        let remove = form.id.clone();
        let foot = v_flex()
            .child(
                Button::new("ssh-group-save")
                    .primary()
                    .w_full()
                    .label(tr("保存"))
                    .disabled(!named)
                    .on_click(cx.listener(|this, _, _, cx| this.save_group(cx))),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("ssh-group-cancel")
                            .flex_1()
                            .label(tr("取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.group_form = None;
                                cx.notify();
                            })),
                    )
                    .children(remove.map(|id| {
                        Button::new("ssh-group-remove")
                            .flex_1()
                            .danger()
                            .selected(false)
                            .label(tr("删除分组…"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_group(&id, window, cx)
                            }))
                    })),
            );
        Self::panel(head, body, foot, cx)
    }

    /// 主机页。`room` 是右边这一块的宽度。
    pub(super) fn render_hosts(
        &self,
        room: f32,
        lines: &[HostLines],
        _: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (bg, muted) = (theme.background, theme.muted_foreground);
        let app = self.app.read(cx);
        let loaded = app.machine(&self.home).is_some();
        let all = app.ssh_hosts(&self.home);
        let groups = app.ssh_groups(&self.home);
        let shown = self.listed(cx);
        // 各台连着几个终端
        let live = |id: &str| -> usize {
            (lines.iter())
                .find(|host| host.id == id)
                .map_or(0, |host| host.lines.len())
        };
        let add = Button::new("ssh-add-host")
            .primary()
            .icon(ui::icon(IconName::Plus))
            .label(tr("添加 SSH 主机"))
            .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx)));
        let page = v_flex().flex_1().min_w_0().h_full().bg(bg);
        // 那台主机没连着：主机表读不到
        if !loaded {
            let home = self.home.clone();
            return page
                .items_center()
                .justify_center()
                .gap(px(12.))
                .text_color(muted)
                .child(Icon::new(IconName::Unplug).size(px(28.)))
                .child(div().text_size(ui::text_px(14.)).child(tf!(
                    "{home} 未连接，无法读取主机。",
                    home = self.home_name(cx)
                )))
                .child(
                    Button::new("ssh-home-connect")
                        .small()
                        .primary()
                        .label(tr("重新连接"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            (this.app).update(cx, |app, cx| drop(app.ssh_connect(&home, cx)))
                        })),
                )
                .into_any_element();
        }
        // 一台都没列出来时说的话：搜索框里是 `用户名@主机地址` 就提示能直接连；没搜索是这一组空着
        let typed = self.search.read(cx).value().trim().to_string();
        let unmatched = || match direct_target(&typed) {
            Some(_) => tf!("按 Enter 连接 {address}", address = typed),
            None if typed.is_empty() => tr("暂无主机").to_string(),
            None => tr("没有匹配的主机").to_string(),
        };
        if all.is_empty() && self.group_form.is_none() && self.import.is_none() {
            let hint = (!self.is_local()).then(|| {
                div()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(tf!(
                        "主机保存在 {home}，由它发起连接。",
                        home = self.home_name(cx)
                    ))
            });
            let middle = v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(12.));
            let middle = match typed.is_empty() {
                true => middle
                    .child(Icon::new(IconName::Server).size(px(34.)).text_color(muted))
                    .child(
                        div()
                            .text_size(ui::text_px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("暂无主机")),
                    )
                    .children(hint)
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(self.render_import_button(cx))
                            .child(add),
                    ),
                false => middle
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(unmatched()),
            };
            return page
                .child(
                    h_flex().flex_none().px(px(20.)).pt(px(14.)).child(
                        div()
                            .flex_1()
                            .max_w(px(560.))
                            .child(ui::filter_field(&self.search, cx)),
                    ),
                )
                .child(middle)
                .into_any_element();
        }
        let panel = match (&self.import, &self.group_form, &self.picked) {
            (Some(import), ..) => Some(self.render_import(import, cx)),
            (None, Some(form), _) => Some(self.render_group_form(form, cx)),
            (None, None, _) if self.picks.len() >= 2 => Some(self.render_picks(&all, lines, cx)),
            (None, None, Some(id)) => (all.iter().find(|host| host.id == *id))
                .map(|host| self.render_details(host, live(id), cx)),
            (None, None, None) => None,
        };
        let import = self.render_import_button(cx);
        // 一行排几张卡片
        let avail = room - 40. - if panel.is_some() { PANEL_WIDTH } else { 0. };
        let columns = (((avail + CARD_GAP) / (CARD_MIN + CARD_GAP)).floor()).max(1.);
        let card_width = ((avail - (columns - 1.) * CARD_GAP) / columns)
            .floor()
            .max(180.);
        // 按分组分段；「最近」是一段
        let mut sections: Vec<(Option<&Group>, Vec<&Host>)> = Vec::new();
        if self.filter == Filter::Recent {
            sections.push((None, shown.iter().collect()));
        } else {
            for group in &groups {
                let mine: Vec<&Host> = (shown.iter())
                    .filter(|host| host.group.as_deref() == Some(group.id.as_str()))
                    .collect();
                sections.push((Some(group), mine));
            }
            let loose: Vec<&Host> = (shown.iter())
                .filter(|host| {
                    let group = host.group.as_deref();
                    !groups.iter().any(|other| Some(other.id.as_str()) == group)
                })
                .collect();
            sections.push((None, loose));
        }
        let mut body = v_flex().w_full().px(px(20.)).pb(px(20.));
        let mut index = 0;
        for (at, (group, hosts)) in sections.iter().enumerate() {
            if hosts.is_empty() {
                continue;
            }
            body = body.child(self.section_head(at, *group, hosts.len(), cx));
            let mut grid = h_flex().flex_wrap().items_start().gap(px(CARD_GAP));
            for host in hosts {
                grid =
                    grid.child(self.render_card(index, host, card_width, live(&host.id) > 0, cx));
                index += 1;
            }
            body = body.child(grid);
        }
        if index == 0 {
            body = body.child(
                div()
                    .py(px(40.))
                    .text_center()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(unmatched()),
            );
        }
        page.capture_any_mouse_down(cx.listener(Self::double_click))
            .child(
                h_flex()
                    .flex_none()
                    .px(px(20.))
                    .pt(px(14.))
                    .pb(px(12.))
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(560.))
                            .child(ui::filter_field(&self.search, cx)),
                    )
                    .child(div().flex_1())
                    .child(import)
                    .child(add),
            )
            .child(self.render_chips(&all, &groups, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        div()
                            .id("ssh-hosts-body")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .children(panel),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::direct_target;

    #[test]
    fn 搜索框里带用户名的地址才直接连() {
        let target = direct_target(" dev@203.0.113.7:2222 ").unwrap();
        assert_eq!(
            (
                target.user.as_str(),
                target.host.as_str(),
                target.port.as_str()
            ),
            ("dev", "203.0.113.7", "2222")
        );
        assert!(direct_target("dev@web").is_some());
        // 只是搜索的字、带空格的命令、端口不对的不连
        assert!(direct_target("web").is_none());
        assert!(direct_target("ssh dev@web").is_none());
        assert!(direct_target("dev@web:99999").is_none());
        assert!(direct_target("@web").is_none());
    }
}
