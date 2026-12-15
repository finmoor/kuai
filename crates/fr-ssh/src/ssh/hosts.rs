//! 主机页（左栏「新建连接」）：窗口的那台主机上保存的主机。
//!
//! 顶上搜索框（输入 `用户名@主机地址` 回车直接连，不用先添加）和「添加 SSH 主机」。分组树（全部主机、
//! 最近、各级分组、未分组）在分组栏里：叠在缩了一半的左栏上（见 `super` 的 `render`）。下面列出选中的
//! 那一项和它下面各级的主机，按分组分段，段的标题写相对选中分组的路径；搜索时列出全部主机里对上的。
//! 单击卡片在右边看详情，双击、卡片上的按钮是连接，拖到分组树上是移过去。设计见 `docs/design/ssh/`
//! （分组多层级选的方向 B，分组栏选的方向 E）。
//!
//! 分组可以有上级，可以设默认的用户名、密钥、
//! 跳板机、颜色：组里的主机没填的用它，它没填的逐级沿用上级（kuaid 连接时套，见
//! `fr_core::store::Store::resolved`）。

use fr_core::store::{Group, GroupField, GroupTree};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Selectable as _};

use super::data::GROUP_COLORS as COLORS;
use super::*;

/// 卡片最窄这么宽，一行排几张按它算
const CARD_MIN: f32 = 250.;
const CARD_GAP: f32 = 10.;
/// 右边详情、分组面板的宽度
const PANEL_WIDTH: f32 = 320.;
/// 分组树一行的高度
const TREE_ROW: f32 = 31.;
/// 分组树里下一级往右缩进多少
const TREE_INDENT: f32 = 16.;
/// 标题、段落里的路径用它隔开各级；填写、显示一个值时用 [`FIELD_SEP`]
const PATH_SEP: &str = " › ";
const FIELD_SEP: &str = " / ";

/// 左边分组树选中的一项。
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    All,
    Recent,
    /// 这个分组和它下面各级
    Group(String),
    /// 未分组的主机
    Loose,
}

/// 右边的分组面板（新建、编辑）。
pub(super) struct GroupForm {
    /// 改哪个分组；新建是 None
    id: Option<String>,
    name: Entity<InputState>,
    user: Entity<InputState>,
    /// 密钥（[`fr_core::store::Key::id`]）；None 沿用上级
    key: Option<String>,
    /// 上级分组；None 是顶层
    parent: Option<String>,
    /// 显示的颜色：没设自己的颜色时是沿用的那个
    color: String,
    /// 设了自己的颜色（没设的沿用上级）
    own_color: bool,
    jump: Option<String>,
    /// 连接路径；None 沿用上级
    route: Option<String>,
}

/// 拖着的主机卡片：拖到左边的分组上是移过去。
#[derive(Clone)]
pub(super) struct DraggedHost {
    id: String,
    name: SharedString,
    color: Hsla,
    page: WeakEntity<SshPage>,
}

impl Render for DraggedHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 停在哪个分组上：写「移到 …」
        let target = (self.page.upgrade()).and_then(|page| page.read(cx).drop_name(cx));
        let theme = cx.theme();
        h_flex()
            .px(px(10.))
            .py(px(6.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.primary)
            .shadow_md()
            .text_size(ui::text_px(13.))
            .text_color(theme.foreground)
            .child(host_chip(self.color, 20.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.name.clone()),
            )
            .children(target.map(|group| {
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(theme.muted_foreground)
                    .child(tf!("移到 {group}", group))
            }))
    }
}

/// 分组实际用的颜色（`#rrggbb`）：设了的用设的，没设的沿用上级；都没设按顶层分组的名称落在可选的
/// 几种上。
pub(super) fn group_hex(tree: GroupTree, id: &str) -> String {
    if let Some((color, _)) = tree.value(id, GroupField::Color)
        && hex_color(color).is_some()
    {
        return color.to_string();
    }
    let root = tree
        .chain(id)
        .last()
        .map_or("", |group| group.name.as_str());
    COLORS[ui::name_slot(root, COLORS.len())].to_string()
}

pub(super) fn group_color(tree: GroupTree, id: &str, cx: &App) -> Hsla {
    hex_color(&group_hex(tree, id)).unwrap_or(cx.theme().muted_foreground)
}

/// 主机所在的分组：没分组、分组不在了是 None。
fn group_of<'a>(tree: GroupTree<'a>, host: &Host) -> Option<&'a Group> {
    host.group.as_deref().and_then(|id| tree.get(id))
}

/// 分组面板里用户名那一格的提示：上级填了的写沿用的值和填它的分组。
fn user_hint(tree: GroupTree, parent: Option<&str>) -> SharedString {
    match parent.and_then(|parent| tree.value(parent, GroupField::User)) {
        Some((value, from)) => {
            tf!("留空沿用上级：{value}（{group}）", value, group = from.name).into()
        }
        None => tr("未设置").into(),
    }
}

/// 列出来的主机按分组分段：(分组, 标题, 主机)。`under` 是左边选中的分组：它自己那段写它的名称，
/// 下面各级写相对它的路径；没选分组时写完整路径，未分组的在最后。
fn sections<'a>(
    tree: GroupTree<'a>,
    hosts: &'a [Host],
    under: Option<&str>,
) -> Vec<(Option<&'a Group>, String, Vec<&'a Host>)> {
    let order: Vec<&Group> = match under {
        Some(id) => tree.get(id).into_iter().chain(tree.below(id)).collect(),
        None => tree.walk().into_iter().map(|(group, _)| group).collect(),
    };
    let mut out = Vec::new();
    for group in order {
        let mine: Vec<&Host> = (hosts.iter())
            .filter(|host| host.group.as_deref() == Some(group.id.as_str()))
            .collect();
        if mine.is_empty() {
            continue;
        }
        let title = match Some(group.id.as_str()) == under {
            true => group.name.clone(),
            false => tree.path_under(&group.id, under, PATH_SEP),
        };
        out.push((Some(group), title, mine));
    }
    if under.is_none() {
        let loose: Vec<&Host> = (hosts.iter())
            .filter(|host| group_of(tree, host).is_none())
            .collect();
        if !loose.is_empty() {
            out.push((None, tr("未分组").to_string(), loose));
        }
    }
    out
}

/// 分组的菜单（树里右键、行尾的「更多」）。
fn group_menu(
    page: WeakEntity<SshPage>,
    id: String,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, _, _| {
        let act = |run: fn(&mut SshPage, &str, &mut Window, &mut Context<SshPage>)| {
            let (page, id) = (page.clone(), id.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| run(page, &id, window, cx)).ok();
            }
        };
        menu.item(PopupMenuItem::new(tr("打开")).on_click(act(SshPage::open_node)))
            .item(PopupMenuItem::new(tr("新建子分组")).on_click(act(SshPage::new_subgroup)))
            .item(PopupMenuItem::new(tr("编辑分组")).on_click(act(SshPage::edit_group)))
            .separator()
            .item(PopupMenuItem::new(tr("删除分组…")).on_click(act(SshPage::remove_group)))
    }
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
    /// 左边选中的那一项；选中的分组不在了（别处删了）算「全部主机」。
    pub(super) fn current_filter(&self, tree: GroupTree) -> Filter {
        match &self.filter {
            Filter::Group(id) if tree.get(id).is_none() => Filter::All,
            filter => filter.clone(),
        }
    }

    /// 列出来的主机：搜索时是全部主机里对上的（名称、地址、用户名、分组），不然是左边选中的那一项
    /// 下面的。
    fn listed(&self, cx: &App) -> Vec<Host> {
        let app = self.app.read(cx);
        let text = self.search.read(cx).value().trim().to_lowercase();
        let groups = app.ssh_groups(&self.home);
        let tree = GroupTree(&groups);
        let mut hosts = app.ssh_hosts(&self.home);
        if !text.is_empty() {
            hosts.retain(|host| {
                let path = (group_of(tree, host))
                    .map(|group| tree.path(&group.id, " "))
                    .unwrap_or_default();
                let used = app.ssh_destination(&self.home, host);
                [&host.name, &host.destination, &used, &path]
                    .iter()
                    .any(|field| field.to_lowercase().contains(&text))
            });
            return hosts;
        }
        match self.current_filter(tree) {
            Filter::All => {}
            Filter::Recent => {
                hosts.retain(|host| app.ssh_recent(&self.home, &host.id).is_some());
                hosts.sort_by_key(|host| {
                    std::cmp::Reverse(app.ssh_recent(&self.home, &host.id).unwrap_or(0))
                });
                hosts.truncate(12);
            }
            Filter::Group(id) => {
                let ids = tree.subtree(&id);
                hosts.retain(|host| host.group.as_deref().is_some_and(|id| ids.contains(&id)));
            }
            Filter::Loose => hosts.retain(|host| group_of(tree, host).is_none()),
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

    // ---- 分组树 ----

    /// 点了左边树里的一项：搜索框清空，选中的分组露出来（各级上级展开）。
    fn select_node(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        // 添加主机的表单开着时分组栏也在：点了回到列表，和「返回」一样收尾（添加到一半的不留）
        if self.scene == Scene::Form {
            match self.form.clone() {
                Some(page) => page.update(cx, |page, cx| page.back(cx)),
                None => self.show_hosts(window, cx),
            }
        }
        if !self.search.read(cx).value().is_empty() {
            self.clear_search(window, cx);
        }
        if let Filter::Group(id) = &filter {
            self.reveal(id, cx);
        }
        self.filter = filter;
        cx.notify();
    }

    /// 菜单里的「打开」。
    fn open_node(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select_node(Filter::Group(id.to_string()), window, cx);
    }

    /// 展开分组 `id` 的各级上级。
    fn reveal(&mut self, id: &str, cx: &App) {
        let groups = self.app.read(cx).ssh_groups(&self.home);
        for group in GroupTree(&groups).chain(id).into_iter().skip(1) {
            self.collapsed.remove(&group.id);
        }
    }

    fn toggle_node(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_string());
        }
        cx.notify();
    }

    /// 拖着主机在树上移动：停在哪一项上记下来（拖着的卡片上写「移到 …」）。
    fn drag_over_node(
        &mut self,
        node: &Filter,
        event: &DragMoveEvent<DraggedHost>,
        cx: &mut Context<Self>,
    ) {
        let inside = event.bounds.contains(&event.event.position);
        let target = match (inside, &self.drop_target) {
            (true, _) => Some(node.clone()),
            (false, Some(now)) if now == node => None,
            _ => return,
        };
        if self.drop_target != target {
            self.drop_target = target;
            cx.notify();
        }
    }

    /// 拖着的主机停在的那个分组的名称（「未分组」也算）。
    fn drop_name(&self, cx: &App) -> Option<SharedString> {
        match self.drop_target.as_ref()? {
            Filter::Group(id) => {
                let groups = self.app.read(cx).ssh_groups(&self.home);
                let group = GroupTree(&groups).get(id)?;
                Some(group.name.clone().into())
            }
            Filter::Loose => Some(tr("未分组").into()),
            _ => None,
        }
    }

    /// 主机拖到了分组上：移过去（`group` 是 None：未分组）。
    fn move_host(&mut self, id: &str, group: Option<String>, cx: &mut Context<Self>) {
        self.drop_target = None;
        if let Some(mut host) = self.app.read(cx).ssh_host(&self.home, id)
            && host.group != group
        {
            host.group = group;
            let home = self.home.clone();
            (self.app).update(cx, |app, cx| app.put_host(&home, host, cx));
        }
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
        // 经它连接的主机（直接选它当跳板机的、经分组默认值或别的跳板机间接经过它的）改为直接连接
        let users: Vec<String> = (self.app.read(cx).machine(&home))
            .map(|machine| machine.store.rerouted_without(&id))
            .unwrap_or_default()
            .into_iter()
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
        fr_ui::ui::confirm(
            tf!("移除主机 {name}？", name = host.name),
            detail,
            tr("移除主机"),
            true,
            window,
            cx,
            move |cx| {
                app.update(cx, |app, cx| {
                    super::data::remove_host(app, &home, &id, cx);
                })
            },
        );
    }

    // ---- 分组 ----

    /// 打开分组面板：`group` 是改哪个；None 是新建，建在 `parent` 下面。
    fn open_group_form(
        &mut self,
        group: Option<Group>,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 分组面板在主机列表右边：从添加主机的表单里打开时先回到列表
        if self.scene == Scene::Form {
            self.show_hosts(window, cx);
        }
        let groups = self.app.read(cx).ssh_groups(&self.home);
        let tree = GroupTree(&groups);
        let parent = match &group {
            Some(group) => group.parent.clone(),
            None => parent,
        };
        // 子分组没设自己的颜色时沿用上级的
        let (color, own_color) = match (&group, &parent) {
            (Some(group), _) => (
                group_hex(tree, &group.id),
                group.own(GroupField::Color).is_some(),
            ),
            (None, Some(parent)) => (group_hex(tree, parent), false),
            (None, None) => (COLORS[groups.len() % COLORS.len()].to_string(), true),
        };
        let user_hint = user_hint(tree, parent.as_deref());
        let old = group.clone().unwrap_or_default();
        let mut input = |hint: SharedString, value: &str| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value.to_string(), window, cx);
                state
            })
        };
        let form = GroupForm {
            id: group.map(|group| group.id),
            name: input(tr("例如「生产」").into(), &old.name),
            user: input(user_hint, old.user.as_deref().unwrap_or_default()),
            key: old.key,
            parent,
            color,
            own_color,
            jump: old.jump,
            route: old.route,
        };
        form.name.focus_handle(cx).focus(window, cx);
        self.group_form = Some(form);
        self.picked = None;
        self.import = None;
        cx.notify();
    }

    /// 「新建子分组」。
    fn new_subgroup(&mut self, parent: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal(parent, cx);
        self.collapsed.remove(parent);
        self.open_group_form(None, Some(parent.to_string()), window, cx);
    }

    /// 「编辑分组」。
    fn edit_group(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let group =
            (self.app.read(cx).ssh_groups(&self.home).into_iter()).find(|group| group.id == id);
        if group.is_some() {
            self.open_group_form(group, None, window, cx);
        }
    }

    /// 分组面板里换了上级：没设自己颜色的跟着新上级的颜色（改到顶层的就用现在这个），用户名
    /// 那一格的提示跟着换。
    fn set_group_parent(
        &mut self,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let groups = self.app.read(cx).ssh_groups(&self.home);
        let tree = GroupTree(&groups);
        let Some(form) = &mut self.group_form else {
            return;
        };
        if !form.own_color {
            match &parent {
                Some(parent) => form.color = group_hex(tree, parent),
                None => form.own_color = true,
            }
        }
        form.parent = parent;
        let hint = user_hint(tree, form.parent.as_deref());
        let user = form.user.clone();
        user.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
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
            parent: form.parent.clone(),
            color: form.own_color.then(|| form.color.clone()),
            user: filled(read(&form.user)),
            key: form.key.clone(),
            jump: form.jump.clone(),
            route: form.route.clone(),
            ..Group::default()
        };
        let fresh = form.id.is_none();
        let home = self.home.clone();
        if (self.app).update(cx, |app, cx| app.put_group(&home, group, cx)) {
            self.group_form = None;
            if fresh {
                self.reveal(&id, cx);
                self.filter = Filter::Group(id);
            }
        }
        cx.notify();
    }

    /// 「删除分组…」：先问一句，写明子分组、主机移到哪。
    fn remove_group(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (groups, hosts) = {
            let app = self.app.read(cx);
            (app.ssh_groups(&self.home), app.ssh_hosts(&self.home))
        };
        let tree = GroupTree(&groups);
        let Some(group) = tree.get(id) else {
            return;
        };
        let subs = tree.children(Some(id)).len();
        let direct = (hosts.iter())
            .filter(|host| host.group.as_deref() == Some(id))
            .count();
        let parent = group.parent.as_deref().and_then(|parent| tree.get(parent));
        let detail = match (subs + direct, parent) {
            (0, _) => tr("该分组为空。").to_string(),
            (_, Some(parent)) => {
                let items: Vec<String> = [
                    (subs > 0).then(|| tf!("{n} 个子分组", n = subs)),
                    (direct > 0).then(|| tf!("{n} 台主机", n = direct)),
                ]
                .into_iter()
                .flatten()
                .collect();
                tf!(
                    "其中的 {items}将移到 {parent} 下，不会移除。",
                    items = items.join(tr("、")),
                    parent = parent.name
                )
            }
            (_, None) => {
                let parts: Vec<String> = [
                    (subs > 0).then(|| tf!("{n} 个子分组将移到顶层", n = subs)),
                    (direct > 0).then(|| tf!("{n} 台主机将变为未分组", n = direct)),
                ]
                .into_iter()
                .flatten()
                .collect();
                tf!("其中的 {parts}，不会移除。", parts = parts.join(tr("，")))
            }
        };
        let name = group.name.clone();
        let after = match parent {
            Some(parent) => Filter::Group(parent.id.clone()),
            None => Filter::All,
        };
        let (this, id) = (cx.entity().downgrade(), id.to_string());
        fr_ui::ui::confirm(
            tf!("删除分组 {name}？", name),
            detail,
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
                            this.filter = after.clone();
                        }
                    }
                    cx.notify();
                })
                .ok();
            },
        );
    }

    // ---- 画 ----

    /// 分组树里一行的底子：选中的有底色，拖着主机停在上面时描边。
    fn tree_row(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, selected, hover) = (theme.foreground, theme.list_active, theme.list_hover);
        h_flex()
            .id(id)
            .flex_none()
            .relative()
            .w_full()
            .h(px(TREE_ROW))
            .pr(px(4.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .text_size(ui::text_px(13.5))
            .text_color(fg)
            .map(|row| match on {
                true => row.bg(selected),
                false => row.hover(|s| s.bg(hover)),
            })
    }

    /// 分组树一行里的主机数。
    fn tree_count(count: usize, cx: &App) -> Div {
        div()
            .flex_none()
            .mr(px(4.))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(count.to_string())
    }

    /// 「全部主机」「最近」。
    #[allow(clippy::too_many_arguments)]
    fn tree_top(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        count: Option<usize>,
        node: Filter,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        Self::tree_row(id, on, cx)
            .pl(px(6.))
            .child(div().w(px(16.)).flex_none())
            .child(Icon::new(icon).size(px(15.)).text_color(muted))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(count.map(|count| Self::tree_count(count, cx)))
            .on_click(
                cx.listener(move |this, _, window, cx| this.select_node(node.clone(), window, cx)),
            )
            .into_any_element()
    }

    /// 一个分组：箭头（有子分组时，点了收起、展开）、文件夹、名称、主机数（含下面各级）；悬停时
    /// 行尾盖上「新建子分组」「更多」；右键是同一个菜单；主机拖到上面是移过去。
    #[allow(clippy::too_many_arguments)]
    fn tree_group(
        &self,
        index: usize,
        group: &Group,
        depth: usize,
        count: usize,
        open: Option<bool>,
        on: bool,
        tree: GroupTree,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        // 树在分组栏那张卡片上
        let (primary, background) = (theme.primary, ui::tones(cx).card);
        let row_bg = match on {
            true => theme.list_active,
            false => theme.list_hover,
        };
        let dim = ui::tones(cx).dim;
        let color = group_color(tree, &group.id, cx);
        let page = cx.entity().downgrade();
        let chevron = div()
            .id(("ssh-tree-toggle", index))
            .flex_none()
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(dim)
            .when_some(open, |chevron, open| {
                let id = group.id.clone();
                let icon = match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                };
                chevron
                    .child(Icon::new(icon).size(px(12.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_node(&id, cx);
                    }))
            });
        // 盖在行尾的按钮：底色和行一样（不透明），挡住下面的名称、主机数
        let sub = {
            let parent = group.id.clone();
            fr_ui::side_row::row_button(("ssh-tree-sub", index), IconName::Plus, cx)
                .size(px(22.))
                .tooltip(|window, cx| ui::tip(tr("新建子分组"), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.new_subgroup(&parent, window, cx);
                }))
        };
        let more = div()
            .id(("ssh-tree-more-tip", index))
            .flex_none()
            .tooltip(|window, cx| ui::tip(tr("更多"), window, cx))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                Button::new(("ssh-tree-more", index))
                    .ghost()
                    .xsmall()
                    .icon(ui::icon(IconName::Ellipsis))
                    .dropdown_menu(group_menu(page.clone(), group.id.clone())),
            );
        let actions = h_flex()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(2.))
            .pl(px(4.))
            .gap(px(2.))
            .bg(background.blend(row_bg))
            .invisible()
            .group_hover("ssh-tree-row", |s| s.visible())
            .child(sub)
            .child(more);
        let node = Filter::Group(group.id.clone());
        let (on_move, on_drop) = (node.clone(), Some(group.id.clone()));
        Self::tree_row(("ssh-tree-group", index), on, cx)
            .group("ssh-tree-row")
            .pl(px(6. + depth as f32 * TREE_INDENT))
            .child(chevron)
            .child(Icon::new(IconName::Folder).size(px(15.)).text_color(color))
            .child(ui::clipped(("ssh-tree-name", index), group.name.clone()).flex_1())
            .child(Self::tree_count(count, cx))
            .child(actions)
            .drag_over::<DraggedHost>(move |style, _, _, _| {
                style.bg(primary.opacity(0.15)).border_color(primary)
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedHost>, _, cx| {
                    this.drag_over_node(&on_move, event, cx)
                }),
            )
            .on_drop(cx.listener(move |this, drag: &DraggedHost, _, cx| {
                this.move_host(&drag.id, on_drop.clone(), cx)
            }))
            .on_click(
                cx.listener(move |this, _, window, cx| this.select_node(node.clone(), window, cx)),
            )
            .context_menu(group_menu(page, group.id.clone()))
            .into_any_element()
    }

    /// 「未分组」：主机拖到上面是移出分组。
    fn tree_loose(&self, count: usize, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let primary = cx.theme().primary;
        let dim = ui::tones(cx).dim;
        Self::tree_row("ssh-tree-loose", on, cx)
            .pl(px(6.))
            .child(div().w(px(16.)).flex_none())
            .child(Icon::new(IconName::Folder).size(px(15.)).text_color(dim))
            .child(div().flex_1().min_w_0().truncate().child(tr("未分组")))
            .child(Self::tree_count(count, cx))
            .drag_over::<DraggedHost>(move |style, _, _, _| {
                style.bg(primary.opacity(0.15)).border_color(primary)
            })
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedHost>, _, cx| {
                    this.drag_over_node(&Filter::Loose, event, cx)
                }),
            )
            .on_drop(
                cx.listener(|this, drag: &DraggedHost, _, cx| this.move_host(&drag.id, None, cx)),
            )
            .on_click(
                cx.listener(|this, _, window, cx| this.select_node(Filter::Loose, window, cx)),
            )
            .into_any_element()
    }

    /// 分组栏出不出：主机表读到了，有主机或分组（都没有时主机页是「暂无主机」，没有树）。
    pub(super) fn has_group_tree(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        app.machine(&self.home).is_some()
            && !(app.ssh_hosts(&self.home).is_empty()
                && app.ssh_groups(&self.home).is_empty()
                && self.group_form.is_none()
                && self.import.is_none())
    }

    /// 分组栏里的分组树。
    pub(super) fn render_group_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let (all, groups) = (app.ssh_hosts(&self.home), app.ssh_groups(&self.home));
        let tree = GroupTree(&groups);
        let filter = self.current_filter(tree);
        let searching = !self.search.read(cx).value().trim().is_empty();
        self.render_tree(&all, tree, &filter, searching, cx)
    }

    /// 分组树：全部主机、最近、各级分组（有子分组的能收起）、未分组。
    #[allow(clippy::too_many_arguments)]
    fn render_tree(
        &self,
        all: &[Host],
        tree: GroupTree,
        filter: &Filter,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let on = |node: &Filter| !searching && filter == node;
        let mut column = v_flex()
            .id("ssh-tree")
            .size_full()
            .px(px(8.))
            .pt(px(8.))
            .pb(px(12.))
            .overflow_y_scroll()
            .child(self.tree_top(
                "ssh-tree-all",
                IconName::Server,
                tr("全部主机"),
                Some(all.len()),
                Filter::All,
                on(&Filter::All),
                cx,
            ))
            .child(self.tree_top(
                "ssh-tree-recent",
                IconName::Clock,
                tr("最近"),
                None,
                Filter::Recent,
                on(&Filter::Recent),
                cx,
            ))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(28.))
                    .mt(px(8.))
                    .pl(px(10.))
                    .pr(px(4.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(div().flex_1().child(tr("分组")))
                    .child(
                        fr_ui::side_row::row_button("ssh-tree-new", IconName::FolderPlus, cx)
                            .size(px(22.))
                            .tooltip(|window, cx| ui::tip(tr("新建分组"), window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_group_form(None, None, window, cx)
                            })),
                    ),
            );
        // 收起的分组：下面各级不列
        let mut folded: Option<usize> = None;
        for (index, (group, depth)) in tree.walk().into_iter().enumerate() {
            if folded.is_some_and(|at| depth > at) {
                continue;
            }
            let has_children = !tree.children(Some(&group.id)).is_empty();
            let open = !self.collapsed.contains(&group.id);
            folded = (has_children && !open).then_some(depth);
            let ids = tree.subtree(&group.id);
            let count = (all.iter())
                .filter(|host| host.group.as_deref().is_some_and(|id| ids.contains(&id)))
                .count();
            let node = Filter::Group(group.id.clone());
            column = column.child(self.tree_group(
                index,
                group,
                depth,
                count,
                has_children.then_some(open),
                on(&node),
                tree,
                cx,
            ));
        }
        let loose = (all.iter())
            .filter(|host| group_of(tree, host).is_none())
            .count();
        column
            .child(self.tree_loose(loose, on(&Filter::Loose), cx))
            .into_any_element()
    }

    /// 右边列表顶上一行：选中的是什么（分组写完整路径）、几台；选中分组时有「新建子分组」
    /// 「编辑分组」。
    #[allow(clippy::too_many_arguments)]
    fn render_list_head(
        &self,
        filter: &Filter,
        searching: bool,
        count: usize,
        tree: GroupTree,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let title: SharedString = match (searching, filter) {
            (true, _) => tr("搜索结果").into(),
            (false, Filter::All) => tr("全部主机").into(),
            (false, Filter::Recent) => tr("最近").into(),
            (false, Filter::Loose) => tr("未分组").into(),
            (false, Filter::Group(id)) => tree.path(id, PATH_SEP).into(),
        };
        let mut row = h_flex()
            .flex_none()
            .h(px(40.))
            .px(px(20.))
            .gap(px(8.))
            .child(
                ui::clipped("ssh-list-title", title)
                    .min_w_0()
                    .text_size(ui::text_px(14.5))
                    .font_weight(FontWeight::SEMIBOLD),
            );
        if searching || *filter != Filter::Recent {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(tf!("{n} 台", n = count)),
            );
        }
        if let (false, Filter::Group(id)) = (searching, filter) {
            row = row.child(div().flex_1());
            let parent = id.clone();
            row = row.child(
                Button::new("ssh-list-sub")
                    .small()
                    .icon(ui::icon(IconName::FolderPlus))
                    .label(tr("新建子分组"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_subgroup(&parent, window, cx)
                    })),
            );
            let edit = id.clone();
            row = row.child(
                Button::new("ssh-list-edit")
                    .small()
                    .icon(ui::icon(IconName::Pencil))
                    .label(tr("编辑分组"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_group(&edit, window, cx)),
                    ),
            );
        }
        row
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
        let dragged = DraggedHost {
            id: server.id.clone(),
            name: server.name.clone().into(),
            color,
            page: cx.entity().downgrade(),
        };
        let tag = {
            let app = self.app.read(cx);
            let now = app.ssh_route_now(&self.home, &server.id);
            let path = super::route::stops(
                self.home_name(cx),
                &now,
                &app.ssh_jumps(&self.home, &server.id),
                server.name.clone().into(),
            );
            super::route::tag(("ssh-card-route", index), app, &self.home, &now, &path, cx)
        };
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
                        h_flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui::text_px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child(server.name.clone()),
                            )
                            .children(tag),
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
            .on_drag(dragged, |drag, _, _, cx| cx.new(|_| drag.clone()))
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

    /// 一段的标题：色块、路径（选中分组下面的写相对它的）、几台，悬停出「编辑分组」。
    fn section_head(
        &self,
        index: usize,
        group: Option<&Group>,
        title: String,
        count: usize,
        tree: GroupTree,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let dim = ui::tones(cx).dim;
        let mark = match group {
            Some(group) => ui::hue_mark(group_color(tree, &group.id, cx), 8.),
            None => ui::hue_mark(dim, 8.),
        };
        let edit = group.map(|group| {
            let id = group.id.clone();
            fr_ui::side_row::row_button(("ssh-group-edit", index), IconName::Pencil, cx)
                .invisible()
                .group_hover("ssh-section", |s| s.visible())
                .tooltip(|window, cx| ui::tip(tr("编辑分组"), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.edit_group(&id, window, cx)))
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
            .child(
                ui::clipped(("ssh-section-title", index), title)
                    .min_w_0()
                    .text_color(fg)
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(div().flex_none().text_color(dim).child(count.to_string()))
            .children(edit)
            .into_any_element()
    }

    /// 详情里的一行：名字、值，值后面可以带「来自 …」（用的是这个分组的默认值）。
    fn detail_row(
        label: &'static str,
        value: SharedString,
        from: Option<SharedString>,
        cx: &App,
    ) -> Div {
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
                    .children(from.map(|group| {
                        div()
                            .flex_none()
                            .px(px(6.))
                            .rounded(px(4.))
                            .bg(chip_bg)
                            .text_size(ui::text_px(11.5))
                            .text_color(muted)
                            .child(tf!("来自 {group}", group))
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
        let tree = GroupTree(&groups);
        let group = group_of(tree, server);
        // 用的是分组的默认值：写来自哪一级
        let from = |field: GroupField, inherits: bool| -> Option<SharedString> {
            let group = group.filter(|_| inherits)?;
            let (_, from) = tree.value(&group.id, field)?;
            Some(from.name.clone().into())
        };
        let name_of = |id: &str| -> SharedString {
            app.ssh_host(&self.home, id)
                .map_or_else(|| id.to_string(), |host| host.name)
                .into()
        };
        let user: SharedString = match used.user.is_empty() {
            true => tr("默认").into(),
            false => used.user.clone().into(),
        };
        let keys = app.ssh_keys(&self.home);
        // 主机、分组都没选的用默认密钥
        let own_key = server.key.is_some()
            || group.is_some_and(|group| tree.value(&group.id, GroupField::Key).is_some());
        let auth: SharedString = match (server.password_auth, resolved.key.as_deref(), own_key) {
            (true, _, _) => tr("密码").into(),
            (false, Some(id), true) => {
                tf!("密钥 {file}", file = super::keys::key_name(&keys, id)).into()
            }
            (false, _, _) => super::keys::fallback(&keys),
        };
        let jump: SharedString = match &resolved.jump {
            Some(id) => name_of(id),
            None => tr("无").into(),
        };
        let last: SharedString = match app.ssh_recent(&self.home, &server.id) {
            Some(at) => fr_core::task_text::ago(at, now_secs()).into(),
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
        let user_from = from(
            GroupField::User,
            own.user.is_empty() && !used.user.is_empty(),
        );
        let key_from = from(
            GroupField::Key,
            !server.password_auth && server.key.is_none(),
        );
        let jump_from = from(
            GroupField::Jump,
            server.jump.is_none() && resolved.jump.is_some(),
        );
        let group_text: SharedString = match group {
            Some(group) => tree.path(&group.id, FIELD_SEP).into(),
            None => tr("未分组").into(),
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
            .child(fr_ui::ui::more_tools("ssh-host-more", menu))
            .child(
                ui::head_button("ssh-panel-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picked = None;
                        cx.notify();
                    })),
            );
        let body = v_flex()
            .child(Self::detail_row(
                tr("主机地址"),
                used.host.clone().into(),
                None,
                cx,
            ))
            .child(Self::detail_row(tr("端口"), port, None, cx))
            .child(Self::detail_row(tr("用户名"), user, user_from, cx))
            .child(Self::detail_row(tr("登录方式"), auth, key_from, cx))
            .child(Self::detail_row(tr("跳板机"), jump, jump_from, cx))
            .child(Self::detail_row(tr("分组"), group_text, None, cx))
            .child(Self::detail_row(tr("上次连接"), last, None, cx))
            .children(
                (server.note.clone())
                    .map(|note| Self::detail_row(tr("备注"), note.into(), None, cx)),
            );
        let body = body.child(self.render_route_section(server, cx));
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

    /// 详情里的「连接路径」：选自动、直连还是经哪台（各附上次的结果），下面是要经过的几台。
    fn render_route_section(&self, host: &Host, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let app = self.app.read(cx);
        let now = app.ssh_route_now(&self.home, &host.id);
        let tries = app.ssh_route_tries(&self.home, &host.id);
        let last = app.ssh_route_last(&self.home, &host.id);
        let inherit = (self.inherited_route(host.group.as_deref(), cx))
            .map(|(value, group)| tf!("沿用分组：{value}（{group}）", value, group).into());
        let list = super::route::choices(
            app,
            &self.home,
            inherit,
            host.route.as_deref(),
            Some((&tries, last.as_deref())),
        );
        let path = super::route::stops(
            self.home_name(cx),
            &now,
            &app.ssh_jumps(&self.home, &host.id),
            host.name.clone().into(),
        );
        let (this, id) = (cx.entity().downgrade(), host.id.clone());
        let picker = super::route::picker(
            "ssh-detail-route",
            list,
            host.route.clone(),
            true,
            move |to, _, cx| {
                this.update(cx, |this, cx| this.pin_route(&id, to, cx)).ok();
            },
        );
        v_flex()
            .mt(px(8.))
            .pt(px(12.))
            .gap(px(10.))
            .border_t_1()
            .border_color(border)
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(8.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(tr("连接路径"))
                    .child(picker),
            )
            .child(super::route::chain(&path, cx))
    }

    /// 分组 `group`（主机所在的、或上级）逐级往上固定的路径：写给人看的、哪个分组的；没固定是 None。
    fn inherited_route(&self, group: Option<&str>, cx: &App) -> Option<(SharedString, String)> {
        let app = self.app.read(cx);
        let groups = app.ssh_groups(&self.home);
        let (value, from) = GroupTree(&groups).value(group?, GroupField::Route)?;
        Some((
            app.ssh_route_name(&self.home, Some(value)),
            from.name.clone(),
        ))
    }

    /// 详情里改了主机的连接路径：马上存。
    fn pin_route(&mut self, id: &str, to: Option<String>, cx: &mut Context<Self>) {
        let Some(mut host) = self.app.read(cx).ssh_host(&self.home, id) else {
            return;
        };
        if host.route == to {
            return;
        }
        host.route = to;
        let home = self.home.clone();
        self.app.update(cx, |app, cx| app.put_host(&home, host, cx));
        cx.notify();
    }

    fn render_group_form(&self, form: &GroupForm, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let app = self.app.read(cx);
        let hosts = app.ssh_hosts(&self.home);
        let groups = app.ssh_groups(&self.home);
        let tree = GroupTree(&groups);
        // 组里的主机（含下面各级）
        let count = match &form.id {
            Some(id) => {
                let ids = tree.subtree(id);
                (hosts.iter())
                    .filter(|host| host.group.as_deref().is_some_and(|id| ids.contains(&id)))
                    .count()
            }
            None => 0,
        };
        let label = |text: &'static str| {
            div()
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(text)
        };
        let field = |text: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap(px(5.))
                .child(label(text))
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
                                form.own_color = true;
                            }
                            cx.notify();
                        }))
                }));
        // 上级分组：不能选它自己和它下面的
        let parent_field = {
            let shown: SharedString = match &form.parent {
                Some(parent) => tree.path(parent, FIELD_SEP).into(),
                None => tr("无（顶层）").into(),
            };
            let mine: Vec<&str> = (form.id.as_deref()).map_or_else(Vec::new, |id| tree.subtree(id));
            let choices: Vec<(String, SharedString, usize)> = (tree.walk().into_iter())
                .filter(|(group, _)| !mine.contains(&group.id.as_str()))
                .map(|(group, depth)| (group.id.clone(), group.name.clone().into(), depth))
                .collect();
            let (this, now) = (cx.entity().downgrade(), form.parent.clone());
            let button = Button::new("ssh-group-parent")
                .outline()
                .w_full()
                .child(h_flex().min_w_0().child(div().truncate().child(shown)))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    let pick = |to: Option<String>| {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            let to = to.clone();
                            this.update(cx, |this, cx| this.set_group_parent(to, window, cx))
                                .ok();
                        }
                    };
                    let mut menu = menu.min_w(px(260.)).max_h(px(360.)).scrollable(true).item(
                        PopupMenuItem::new(tr("无（顶层）"))
                            .checked(now.is_none())
                            .on_click(pick(None)),
                    );
                    if !choices.is_empty() {
                        menu = menu.separator();
                    }
                    for (id, name, depth) in &choices {
                        let (name, indent) = (name.clone(), *depth as f32 * TREE_INDENT);
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                div().pl(px(indent)).child(name.clone())
                            })
                            .checked(now.as_deref() == Some(id.as_str()))
                            .on_click(pick(Some(id.clone()))),
                        );
                    }
                    menu
                });
            v_flex()
                .gap(px(5.))
                .child(label(tr("上级分组")))
                .child(button)
        };
        // 跳板机：这台主机上保存的别的主机；没选的沿用上级的
        let choices: Vec<(String, SharedString)> = hosts
            .iter()
            .map(|host| (host.id.clone(), host.name.clone().into()))
            .collect();
        let name_of = |id: &str| -> SharedString {
            (choices.iter().find(|(other, _)| other == id))
                .map_or_else(|| id.to_string().into(), |(_, name)| name.clone())
        };
        let none: SharedString = match form
            .parent
            .as_deref()
            .and_then(|parent| tree.value(parent, GroupField::Jump))
        {
            Some((jump, from)) => tf!(
                "沿用上级：{value}（{group}）",
                value = name_of(jump),
                group = from.name
            )
            .into(),
            None => tr("直接连接").into(),
        };
        let chosen: SharedString = match form.jump.as_deref() {
            Some(id) => name_of(id),
            None => none.clone(),
        };
        let (this, jump_now) = (cx.entity().downgrade(), form.jump.clone());
        let jump = Button::new("ssh-group-jump")
            .outline()
            .w_full()
            .child(h_flex().min_w_0().child(div().truncate().child(chosen)))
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
                    PopupMenuItem::new(none.clone())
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
        // 密钥：没选的沿用上级的，上级也没有用默认密钥
        let keys = self.app.read(cx).ssh_keys(&self.home);
        let key_none: SharedString = match form
            .parent
            .as_deref()
            .and_then(|parent| tree.value(parent, GroupField::Key))
        {
            Some((key, from)) => tf!(
                "沿用上级：{value}（{group}）",
                value = super::keys::key_name(&keys, key),
                group = from.name
            )
            .into(),
            None => super::keys::fallback(&keys),
        };
        let this = cx.entity().downgrade();
        let key = super::keys::key_picker(
            "ssh-group-key",
            &keys,
            form.key.as_deref(),
            key_none,
            move |to, _, cx| {
                this.update(cx, |this, cx| {
                    if let Some(form) = &mut this.group_form {
                        form.key = to;
                    }
                    cx.notify();
                })
                .ok();
            },
        );
        // 连接路径：没选的沿用上级的，上级也没有是自动
        let route = {
            let inherit = (self.inherited_route(form.parent.as_deref(), cx))
                .map(|(value, group)| tf!("沿用上级：{value}（{group}）", value, group).into());
            let list = super::route::choices(
                self.app.read(cx),
                &self.home,
                inherit,
                form.route.as_deref(),
                None,
            );
            let this = cx.entity().downgrade();
            super::route::picker(
                "ssh-group-route",
                list,
                form.route.clone(),
                false,
                move |to, _, cx| {
                    this.update(cx, |this, cx| {
                        if let Some(form) = &mut this.group_form {
                            form.route = to;
                        }
                        cx.notify();
                    })
                    .ok();
                },
            )
        };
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
            .child(v_flex().gap(px(5.)).child(label(tr("颜色"))).child(dots))
            .child(parent_field)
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
            .child(v_flex().gap(px(5.)).child(label(tr("密钥"))).child(key))
            .child(v_flex().gap(px(5.)).child(label(tr("跳板机"))).child(jump))
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(label(tr("连接路径")))
                    .child(route),
            )
            .child(
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .whitespace_normal()
                    .child(tr("留空沿用上级；主机留空沿用所在分组。")),
            );
        let named = !form.name.read(cx).value().trim().is_empty();
        let remove = form.id.clone();
        let foot = v_flex()
            .child(
                Button::new("ssh-group-save")
                    .primary()
                    .w_full()
                    .label(match form.id.is_some() {
                        true => tr("保存"),
                        false => tr("创建"),
                    })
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
        let tree = GroupTree(&groups);
        let filter = self.current_filter(tree);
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
                    "{home} 未连接，无法读取主机列表。",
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
        let searching = !typed.is_empty();
        let unmatched = || match direct_target(&typed) {
            Some(_) => tf!("按 Enter 连接 {address}", address = typed),
            None if typed.is_empty() => tr("暂无主机").to_string(),
            None => tr("没有匹配的主机").to_string(),
        };
        if all.is_empty() && groups.is_empty() && self.group_form.is_none() && self.import.is_none()
        {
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
        let mut body = v_flex().w_full().px(px(20.)).pb(px(20.));
        let mut index = 0;
        let grid = || h_flex().flex_wrap().items_start().gap(px(CARD_GAP));
        if filter == Filter::Recent && !searching {
            let mut cards = grid().pt(px(4.));
            for host in &shown {
                cards =
                    cards.child(self.render_card(index, host, card_width, live(&host.id) > 0, cx));
                index += 1;
            }
            body = body.child(cards);
        } else {
            let under = match (&filter, searching) {
                (Filter::Group(id), false) => Some(id.as_str()),
                _ => None,
            };
            for (at, (group, title, hosts)) in sections(tree, &shown, under).into_iter().enumerate()
            {
                body = body.child(self.section_head(at, group, title, hosts.len(), tree, cx));
                let mut cards = grid();
                for host in hosts {
                    cards = cards.child(self.render_card(
                        index,
                        host,
                        card_width,
                        live(&host.id) > 0,
                        cx,
                    ));
                    index += 1;
                }
                body = body.child(cards);
            }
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
        let sync = self.render_sync(cx);
        let list_head = self.render_list_head(&filter, searching, shown.len(), tree, cx);
        page.capture_any_mouse_down(cx.listener(Self::double_click))
            .child(
                h_flex()
                    .flex_none()
                    .px(px(20.))
                    .pt(px(14.))
                    .pb(px(12.))
                    .gap(px(8.))
                    // 搜索框先占满（最宽 560），剩下的空白把右边的按钮推到头
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(560.))
                            .child(ui::filter_field(&self.search, cx)),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .ml_auto()
                            .gap(px(8.))
                            .children(sync)
                            .child(import)
                            .child(add),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        v_flex().flex_1().min_w_0().h_full().child(list_head).child(
                            div()
                                .id("ssh-hosts-body")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(body),
                        ),
                    )
                    .children(panel),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use fr_core::store::{Group, GroupTree, Host};

    use super::{direct_target, sections};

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

    #[test]
    fn 按分组分段_标题写相对选中分组的路径() {
        let group = |id: &str, name: &str, parent: Option<&str>| Group {
            id: id.into(),
            name: name.into(),
            parent: parent.map(Into::into),
            ..Group::default()
        };
        let groups = [
            group("cu", "客户", None),
            group("a", "甲公司", Some("cu")),
            group("p", "生产", Some("a")),
        ];
        let host = |id: &str, group: Option<&str>| Host {
            id: id.into(),
            group: group.map(Into::into),
            ..Host::default()
        };
        let hosts = [
            host("office", Some("a")),
            host("db", Some("p")),
            host("nas", None),
            host("lost", Some("gone")),
        ];
        let tree = GroupTree(&groups);
        let titles = |under: Option<&str>| -> Vec<(String, usize)> {
            (sections(tree, &hosts, under).into_iter())
                .map(|(_, title, hosts)| (title, hosts.len()))
                .collect()
        };
        // 选中「客户」：它自己没有主机的段不列，下面的写相对它的路径
        assert_eq!(
            titles(Some("cu")),
            [("甲公司".to_string(), 1), ("甲公司 › 生产".to_string(), 1)]
        );
        // 全部主机：完整路径，未分组（含分组不在了的）在最后
        assert_eq!(
            titles(None),
            [
                ("客户 › 甲公司".to_string(), 1),
                ("客户 › 甲公司 › 生产".to_string(), 1),
                ("未分组".to_string(), 2),
            ]
        );
    }
}
