//! 主机页（左栏「新建连接」）：窗口的那台主机上保存的主机。
//!
//! 顶上搜索框（输入 `用户名@主机地址` 回车直接连，不用先添加）和「添加主机」。分组树（全部主机、
//! 最近、各级分组、未分组、自动列出主机的各个来源）在分组栏里：叠在缩了一半的左栏上（见 `super` 的 `render`）。下面列出选中的
//! 那一项和它下面各级的主机，按分组分段，段的标题写相对选中分组的路径；搜索时列出全部主机里对上的。
//! 单击卡片在右边看详情，双击、卡片上的按钮是连接，拖到分组树上是移过去。设计见 `docs/design/ssh/`
//! （分组多层级选的方向 B，分组栏选的方向 E）。
//!
//! 分组可以有上级，可以设默认的用户名、密钥、
//! 跳板机：组里的主机没填的用它，它没填的逐级沿用上级（kuaid 连接时套，见
//! `fr_core::store::Store::resolved`）。

use fr_core::store::{Group, GroupField, GroupTree};
use fr_front::remote::{self, HostLook, HostWay, RemoteRow, RemoteSource, WayTab};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::menu::DropdownMenu as _;

use super::open::opens_term;
use super::ways::{group_items, usable};
use super::*;
use crate::host_form::tight;
use fr_ui::lay::{self, SHEET_GAP};
use fr_ui::ui::Faces as _;

/// 详情里点了「显示」的那一格密码。
pub(super) struct Peek {
    host: String,
    field: String,
    look: Peeked,
}

enum Peeked {
    Reading(#[allow(dead_code)] Task<()>),
    Shown(SharedString),
    /// 读不出来的原因
    Failed(SharedString),
}

/// 卡片最窄这么宽，一行排几张按它算
const CARD_MIN: f32 = 204.;
const CARD_GAP: f32 = 8.;
/// 右边详情、分组面板的宽度
const PANEL_WIDTH: f32 = 312.;
/// 分组树一行的高度
const TREE_ROW: f32 = 31.;
/// 分组树里下一级往右缩进多少
const TREE_INDENT: f32 = 16.;
/// 标题、段落里的路径用它隔开各级；填写、显示一个值时用 [`FIELD_SEP`]
const PATH_SEP: &str = " › ";
const FIELD_SEP: &str = " / ";
/// 「未分组」的图标：虚线的文件夹
const LOOSE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-dasharray="3.4 3"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>"#;

/// 左边分组树选中的一项。
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    All,
    Recent,
    /// 这个分组和它下面各级
    Group(String),
    /// 未分组的主机
    Loose,
    /// 这个来源自动列出的（`插件/编号`）
    Source(String),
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
    /// 原来存着的颜色：界面上不用，照样留着
    color: Option<String>,
    jump: Option<String>,
    /// 连接路径；None 沿用上级
    route: Option<String>,
}

/// 拖着的主机卡片：拖到左边的分组上是移过去。
#[derive(Clone)]
pub(super) struct DraggedHost {
    id: String,
    name: SharedString,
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

/// 列出来的一段主机：一个分组的、未分组的、一个来源自动列出的。
struct Part<'a> {
    group: Option<&'a Group>,
    source: bool,
    title: String,
    hosts: Vec<&'a Host>,
}

/// 列出来的主机分段。`under` 是左边选中的分组：它自己那段写它的名称，下面各级写相对它的路径；没选分组时写
/// 完整路径，未分组的在它们后面，自动列出的一个来源一段在最后。`found`：主机是哪个来源列出来的。
fn sections<'a>(
    tree: GroupTree<'a>,
    hosts: &'a [Host],
    under: Option<&str>,
    sources: &[RemoteSource],
    found: impl Fn(&Host) -> Option<String>,
) -> Vec<Part<'a>> {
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
        out.push(Part {
            group: Some(group),
            source: false,
            title,
            hosts: mine,
        });
    }
    if under.is_some() {
        return out;
    }
    let loose: Vec<&Host> = (hosts.iter())
        .filter(|host| group_of(tree, host).is_none() && found(host).is_none())
        .collect();
    let listed = (sources.iter()).map(|source| {
        let mine = (hosts.iter()).filter(|host| found(host).as_ref() == Some(&source.id));
        (true, source.name.clone(), mine.collect())
    });
    let rest = [(false, tr("未分组").to_string(), loose)].into_iter();
    out.extend(
        (rest.chain(listed))
            .filter(|(_, _, hosts): &(bool, String, Vec<&Host>)| !hosts.is_empty())
            .map(|(source, title, hosts)| Part {
                group: None,
                source,
                title,
                hosts,
            }),
    );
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

pub(super) fn now_secs() -> u64 {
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

    /// 同 [`Self::current_filter`]，来源不在了（插件停用了）也算「全部主机」。
    fn shown_filter(&self, tree: GroupTree, sources: &[RemoteSource]) -> Filter {
        match self.current_filter(tree) {
            Filter::Source(id) if !sources.iter().any(|one| one.id == id) => Filter::All,
            filter => filter,
        }
    }

    /// 主机的样子：系统的标志，用什么连。
    fn look(&self, host: &Host, cx: &App) -> HostLook {
        remote::look(host, &self.way(host, cx))
    }

    /// 列出来的主机，照连接方式筛过的；和按连接方式筛选的一行（只有一种时是空的）。
    fn listed(&self, cx: &App) -> (Vec<Host>, Vec<WayTab>) {
        let mut hosts = self.unpicked(cx);
        let ways: Vec<String> = hosts.iter().map(|host| self.look(host, cx).way).collect();
        let tabs = remote::way_tabs(ways.iter().map(String::as_str));
        if tabs
            .iter()
            .any(|tab| !tab.id.is_empty() && tab.id == self.way_pick)
        {
            let mut ways = ways.iter();
            hosts.retain(|_| ways.next() == Some(&self.way_pick));
        }
        (hosts, tabs)
    }

    /// 没照连接方式筛的：搜索时是全部主机里对上的（名称、地址、用户名、连接方式、系统、分组、来源），不然是左边
    /// 选中的那一项下面的。
    fn unpicked(&self, cx: &App) -> Vec<Host> {
        let app = self.app.read(cx);
        let text = self.search.read(cx).value().trim().to_lowercase();
        let groups = app.ssh_groups(&self.home);
        let tree = GroupTree(&groups);
        let store = app.ssh_store(&self.home);
        if !text.is_empty() {
            let mut hosts = app.ssh_every_host(&self.home);
            hosts.retain(|host| {
                let path = (group_of(tree, host))
                    .map(|group| tree.path(&group.id, " "))
                    .unwrap_or_default();
                let used = match host.connect {
                    Some(_) => String::new(),
                    None => app.ssh_destination(&self.home, host),
                };
                let look = self.look(host, cx);
                let source = store.found_by(&host.id).map_or("", |one| one.shown());
                let kind = [&*look.way, &look.system, remote::mark_name(&look)];
                [&*host.name, host.shown_target(), &used, &path, source]
                    .iter()
                    .chain(&kind)
                    .any(|field| field.to_lowercase().contains(&text))
            });
            return hosts;
        }
        let sources = app.ssh_sources(&self.home);
        let mut hosts = app.ssh_hosts(&self.home);
        match self.shown_filter(tree, &sources) {
            Filter::All => hosts = app.ssh_every_host(&self.home),
            Filter::Source(id) => {
                let found = store.found.iter().find(|one| one.id == id);
                hosts = found.map(|one| one.hosts.clone()).unwrap_or_default();
            }
            Filter::Recent => {
                hosts = app.ssh_every_host(&self.home);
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
            if let [only] = self.listed(cx).0.as_slice() {
                let id = only.id.clone();
                self.clear_search(window, cx);
                self.connect_host(&id, window, cx);
            }
            return;
        };
        let destination = target.compose();
        let known = (self.app.read(cx).ssh_hosts(&self.home).into_iter())
            .find(|host| host.connect.is_none() && host.destination == destination)
            .map(|host| host.id);
        let id = match known {
            Some(id) => id,
            None => {
                let id = self.app.read(cx).ssh_new_id(&self.home, 'h');
                let host = Host {
                    id: id.clone(),
                    name: target.default_name(),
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

    pub(super) fn pick(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.picked.as_deref() != Some(id) {
            self.peek = None;
        }
        self.picked = Some(id.to_string());
        self.picks.clear();
        self.group_form = None;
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
            if usable(&self.way_of(&id, cx)) {
                self.connect_host(&id, window, cx);
            }
        }
    }

    // ---- 分组树 ----

    /// 点了左边树里的一项：搜索框清空，选中的分组露出来（各级上级展开）。
    pub(super) fn select_node(
        &mut self,
        filter: Filter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.follow_source(cx);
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
            Filter::All | Filter::Recent | Filter::Source(_) => None,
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
        let mut detail = host.shown_target().to_string();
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
        // 它开着的一起结束
        let (count, open) = self.opened(&id, cx);
        if count > 0 {
            detail.push('\n');
            detail.push_str(tf!("将结束 {n} 个终端。", n = count.to_string()).trim_end());
        } else if open {
            detail.push('\n');
            detail.push_str(tr("将断开现有连接。"));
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
            color: old.color,
            jump: old.jump,
            route: old.route,
        };
        form.name.focus_handle(cx).focus(window, cx);
        self.group_form = Some(form);
        self.picked = None;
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

    /// 分组面板里换了上级：用户名那一格的提示跟着换。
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
            color: form.color.clone(),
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

    /// 分组树里一行的底子：选中的有底色、字重一档，拖着主机停在上面时描边。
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
                true => row.bg(selected).font_weight(FontWeight::MEDIUM),
                false => row.hover(|s| s.bg(hover)),
            })
    }

    /// 分组树一行里的主机数。
    fn tree_count(count: usize, cx: &App) -> Div {
        div()
            .flex_none()
            .mr(px(4.))
            .text_size(ui::text_px(12.))
            .font_weight(FontWeight::NORMAL)
            .text_color(cx.theme().muted_foreground)
            .child(count.to_string())
    }

    /// 分组树一行前面的图标：带一点主色，选中时是主色。
    fn tree_icon(icon: IconName, on: bool, cx: &App) -> Icon {
        let color = fr_ui::side_row::nav_color(on, cx);
        Icon::new(icon).size(px(16.)).flex_none().text_color(color)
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
        Self::tree_row(id, on, cx)
            .pl(px(6.))
            .child(div().w(px(16.)).flex_none())
            .child(Self::tree_icon(icon, on, cx))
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        // 树在分组栏那一层上
        let (primary, background) = (theme.primary, ui::tones(cx).shelf);
        let row_bg = match on {
            true => theme.list_active,
            false => theme.list_hover,
        };
        let dim = ui::tones(cx).dim;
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
            .child(Self::tree_icon(IconName::Folder, on, cx))
            .child(ui::clipped(("ssh-tree-name", index), group.name.clone()).flex_1())
            .child(Self::tree_count(count, cx))
            .child(actions)
            .drag_over::<DraggedHost>(move |style, _, _, _| {
                style.bg(primary.opacity(0.22)).border_color(primary)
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
        let color = fr_ui::side_row::nav_color(on, cx);
        Self::tree_row("ssh-tree-loose", on, cx)
            .pl(px(6.))
            .child(div().w(px(16.)).flex_none())
            .child(ui::plugin_mark(LOOSE, 16., color))
            .child(div().flex_1().min_w_0().truncate().child(tr("未分组")))
            .child(Self::tree_count(count, cx))
            .drag_over::<DraggedHost>(move |style, _, _, _| {
                style.bg(primary.opacity(0.22)).border_color(primary)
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

    /// 分组栏出不出：主机表读到了，有主机、分组或来源（都没有时主机页是「暂无主机」，没有树）。
    pub(super) fn has_group_tree(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        app.machine(&self.home).is_some()
            && !(app.ssh_store(&self.home).every_host().next().is_none()
                && app.ssh_groups(&self.home).is_empty()
                && app.ssh_sources(&self.home).is_empty()
                && self.group_form.is_none())
    }

    /// 分组栏里的分组树。
    pub(super) fn render_group_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let (own, groups) = (app.ssh_hosts(&self.home), app.ssh_groups(&self.home));
        let sources = app.ssh_sources(&self.home);
        let tree = GroupTree(&groups);
        let filter = self.shown_filter(tree, &sources);
        let searching = !self.search.read(cx).value().trim().is_empty();
        self.render_tree(&own, tree, &sources, &filter, searching, cx)
    }

    /// 来源的一行：图标、名字、几台；正在列的转圈，上次没列成的是一个三角。
    fn tree_source(
        &self,
        index: usize,
        source: &RemoteSource,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (color, warning) = (fr_ui::side_row::nav_color(on, cx), theme.warning);
        let node = Filter::Source(source.id.clone());
        let tail = match (self.listing(source), source.error.is_empty()) {
            (true, _) => div()
                .mr(px(4.))
                .child(fr_ui::marks::sticks(13.))
                .into_any_element(),
            (false, true) => Self::tree_count(source.count as usize, cx).into_any_element(),
            (false, false) => {
                let tip: SharedString = tf!("更新失败：{err}", err = source.error).into();
                div()
                    .id(("ssh-tree-source-error", index))
                    .test_support()
                    .flex_none()
                    .mr(px(4.))
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(13.))
                            .text_color(warning),
                    )
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .into_any_element()
            }
        };
        Self::tree_row(("ssh-tree-source", index), on, cx)
            .test_support()
            .aria_label(source.name.clone())
            .pl(px(6.))
            .child(div().w(px(16.)).flex_none())
            .child(ui::plugin_mark(&source.icon, 16., color))
            .child(ui::clipped(("ssh-tree-source-name", index), source.name.clone()).flex_1())
            .child(tail)
            .on_click(
                cx.listener(move |this, _, window, cx| this.select_node(node.clone(), window, cx)),
            )
            .into_any_element()
    }

    /// 分组树：全部主机、最近、各级分组（有子分组的能收起）、未分组、自动列出主机的各个来源。
    fn render_tree(
        &self,
        own: &[Host],
        tree: GroupTree,
        sources: &[RemoteSource],
        filter: &Filter,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let on = |node: &Filter| !searching && filter == node;
        let total = self.app.read(cx).ssh_store(&self.home).every_host().count();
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
                Some(total),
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
                    .child(div().flex_1().child(trc("复数", "分组")))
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
            let count = (own.iter())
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
                cx,
            ));
        }
        let loose = (own.iter())
            .filter(|host| group_of(tree, host).is_none())
            .count();
        column = column.child(self.tree_loose(loose, on(&Filter::Loose), cx));
        if !sources.is_empty() {
            column = column.child(
                h_flex()
                    .flex_none()
                    .h(px(28.))
                    .mt(px(8.))
                    .pl(px(10.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(tr("自动列出")),
            );
        }
        for (index, source) in sources.iter().enumerate() {
            let node = Filter::Source(source.id.clone());
            column = column.child(self.tree_source(index, source, on(&node), cx));
        }
        column.into_any_element()
    }

    /// 右边列表顶上一行：选中的是什么（分组写完整路径，上级能点）、几台；选中分组时有「新建子分组」
    /// 「编辑分组」，选中来源时有什么时候更新的、「立即更新」「来源设置」。
    #[allow(clippy::too_many_arguments)]
    fn render_list_head(
        &self,
        filter: &Filter,
        source: Option<&RemoteSource>,
        searching: bool,
        count: usize,
        tree: GroupTree,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let title: SharedString = match (searching, filter) {
            (true, _) => tr("搜索结果").into(),
            (false, Filter::All) => tr("全部主机").into(),
            (false, Filter::Recent) => tr("最近").into(),
            (false, Filter::Loose) => tr("未分组").into(),
            (false, Filter::Group(id)) => tree
                .get(id)
                .map_or("", |group| group.name.as_str())
                .to_string()
                .into(),
            (false, Filter::Source(_)) => (source.map(|one| one.name.clone()))
                .unwrap_or_default()
                .into(),
        };
        // 分组的上级：从顶层往下
        let above: Vec<&Group> = match (searching, filter) {
            (false, Filter::Group(id)) => tree.chain(id).into_iter().skip(1).collect(),
            _ => Vec::new(),
        };
        let mut row = h_flex()
            .flex_none()
            .h(px(40.))
            .pl(px(20.))
            .pr(px(16.))
            .gap(px(6.))
            .text_size(ui::text_px(15.))
            .text_color(muted);
        for (at, group) in above.into_iter().rev().enumerate() {
            let node = Filter::Group(group.id.clone());
            row = row
                .child(
                    ui::clipped(("ssh-list-above", at), group.name.clone())
                        .max_w(px(180.))
                        .cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_node(node.clone(), window, cx)
                        })),
                )
                .child(Icon::new(IconName::ChevronRight).size(px(13.)).flex_none());
        }
        row = row.child(
            ui::clipped("ssh-list-title", title)
                .min_w_0()
                .text_color(fg)
                .font_weight(FontWeight::SEMIBOLD),
        );
        if searching || *filter != Filter::Recent {
            row = row.child(
                div()
                    .flex_none()
                    .ml(px(4.))
                    .text_size(ui::text_px(12.5))
                    .child(tf!("{n} 台", n = count)),
            );
        }
        if let Some(source) = source {
            row = row
                .child(Self::auto_mark(tr("自动列出，不可修改"), cx))
                .child(div().flex_1())
                .child(self.source_tools(source, cx));
        }
        if let (false, Filter::Group(id)) = (searching, filter) {
            let (parent, edit) = (id.clone(), id.clone());
            row = row
                .child(
                    ui::head_button("ssh-list-sub", IconName::FolderPlus, false, cx)
                        .ml(px(4.))
                        .tooltip(|window, cx| ui::tip(tr("新建子分组"), window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.new_subgroup(&parent, window, cx)
                        })),
                )
                .child(
                    ui::head_button("ssh-list-edit", IconName::Pencil, false, cx)
                        .tooltip(|window, cx| ui::tip(tr("编辑分组"), window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_group(&edit, window, cx)
                        })),
                );
        }
        row
    }

    /// 列表标题下面按连接方式筛选的一行。
    fn render_ways(&self, tabs: Vec<WayTab>, cx: &mut Context<Self>) -> Div {
        let picked = match tabs.iter().any(|tab| tab.id == self.way_pick) {
            true => self.way_pick.as_str(),
            false => "",
        };
        let chips = tabs.iter().enumerate().map(|(at, tab)| {
            let id = tab.id.clone();
            let on = tab.id == picked;
            ui::pick_chip(("ssh-way", at), tab.name.clone(), Some(tab.count), on, cx)
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.way_pick = id.clone();
                    cx.notify();
                }))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap(px(3.))
            .px(px(12.))
            .pt(px(2.))
            .pb(px(6.))
            .children(chips.collect::<Vec<_>>())
    }

    /// 标题后面小小的一句：自动列出。
    fn auto_mark(text: &'static str, cx: &App) -> Div {
        div()
            .flex_none()
            .text_size(ui::text_px(12.))
            .text_color(ui::tones(cx).dim)
            .child(text)
    }

    /// 一张卡片：左边系统标志，右边名称（连着的后面一个点），地址，再下面是连接方式的小牌和经哪台、开着几个终端、
    /// 上次什么时候连的；缺插件的写需要插件。
    /// `open` 是它打开着的几个。
    fn render_card(
        &self,
        index: usize,
        host: &Host,
        width: f32,
        open: Option<&HostLines>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, act, warning) = (theme.muted_foreground, theme.link, theme.warning);
        let hover = ui::tones(cx).card_hover;
        let page_bg = theme.background;
        let way = self.way(host, cx);
        let lack = self.lack(&way, cx);
        let app = self.app.read(cx);
        let found = app.ssh_store(&self.home).found_by(&host.id);
        let off = found.is_some_and(|one| one.off.contains(&host.id));
        let own = found.is_none();
        let picked = match self.picks.is_empty() {
            true => self.picked.as_deref() == Some(host.id.as_str()),
            false => self.picks.contains(&host.id),
        };
        let on = self.group_form.is_none() && picked;
        let address: SharedString = self.address(host, cx).into();
        let route = (host.connect.is_none())
            .then(|| {
                let now = app.ssh_route_now(&self.home, &host.id);
                let jumps = app.ssh_jumps(&self.home, &host.id);
                let name = host.name.clone().into();
                let path = super::route::stops(self.home_name(cx), &now, &jumps, name);
                super::route::by(app, &self.home, &now, &jumps, &path)
            })
            .flatten();
        let recent = app.ssh_recent(&self.home, &host.id);
        // 第三行，小牌后面的：缺插件 > 离线 > 经哪台 > 开着几个终端 > 上次什么时候连的
        let (note, tip): (SharedString, Option<SharedString>) = match (&lack, route) {
            (Some(lack), _) => (lack.text.clone().into(), None),
            (None, _) if off => (tr("离线").into(), None),
            (None, Some((by, path))) => (by, Some(path)),
            (None, None) => match open.filter(|open| open.many) {
                Some(open) => (open.dot(cx).1, None),
                None => {
                    let ago = recent.map(|at| fr_core::task_text::ago(at, now_secs()));
                    (ago.unwrap_or_default().into(), None)
                }
            },
        };
        let need = lack.is_some();
        let look = self.look(host, cx);
        // 方块里已经是连接方式的图标时小牌只写字；缺插件的那句里有插件的名字
        let kind = (!need).then(|| {
            let color = if on { act } else { muted };
            let icon = (!look.mark.is_empty())
                .then(|| ui::reach_mark((way.id.as_str(), way.icon.as_str(), false), 11., color));
            h_flex()
                .flex_none()
                .h(px(18.))
                .px(px(6.))
                .gap(px(4.))
                .rounded(px(5.))
                .bg(if on {
                    act.opacity(0.18)
                } else {
                    theme.list_hover
                })
                .text_size(ui::text_px(11.5))
                .text_color(color)
                .children(icon)
                .child(look.way.clone())
        });
        let mark = ui::host_mark(&look, &way, 36., cx);
        let (for_pick, for_go) = (host.id.clone(), host.id.clone());
        let go_text: Option<SharedString> = match &lack {
            Some(lack) => (!lack.action.is_empty()).then(|| lack.button.clone().into()),
            None if !way.refuse.is_empty() => None,
            None if open.is_some() => Some(tr("打开").into()),
            None => Some(tr("连接").into()),
        };
        let go = go_text.map(|text| {
            Button::new(("ssh-card-go", index))
                .secondary()
                .xsmall()
                .rounded(px(7.))
                .label(text)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.connect_host(&for_go, window, cx);
                }))
        });
        let dragged = DraggedHost {
            id: host.id.clone(),
            name: host.name.clone().into(),
            page: cx.entity().downgrade(),
        };
        let menu = self.host_menu(host, &way, open.is_some(), false, cx);
        let dot = (open.filter(|_| lack.is_none())).map(|open| {
            let (color, tip) = open.dot(cx);
            div()
                .id(("ssh-card-dot", index))
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .bg(color)
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        });
        let small = |id: &'static str, text: SharedString| {
            ui::clipped((id, index), text)
                .h(px(18.))
                .line_height(px(18.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
        };
        h_flex()
            .id(("ssh-card", index))
            .test_support()
            .aria_label(host.name.clone())
            .group("ssh-card")
            .relative()
            .flex_none()
            .w(px(width))
            .pl(px(13.))
            .pr(px(12.))
            .py(px(11.5))
            .gap(px(11.))
            .rounded(px(12.))
            .cursor_pointer()
            .map(|card| match on {
                true => card.picked_face(cx),
                false => card.field_face(cx).hover(|s| s.bg(hover).opacity(1.)),
            })
            // 来源说没开着的淡一点，指着、选中时照常
            .when(off && !on, |card| card.opacity(0.55))
            .child(mark)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .h(px(21.))
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui::text_px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(on, |name| name.text_color(act))
                                    .child(host.name.clone()),
                            )
                            .children(dot),
                    )
                    .child(small("ssh-card-address", address))
                    .child(
                        h_flex()
                            .h(px(19.))
                            .mt(px(2.))
                            .gap(px(7.))
                            .children(kind)
                            .child(
                                small("ssh-card-note", note)
                                    .min_w_0()
                                    .when(need, |note| note.text_color(warning))
                                    .when_some(tip, |note, tip| {
                                        note.tooltip(move |window, cx| {
                                            ui::tip(tip.clone(), window, cx)
                                        })
                                    }),
                            ),
                    ),
            )
            // 指着时按钮盖在右上角，不占位置
            .children(go.map(|go| {
                h_flex()
                    .absolute()
                    .right(px(9.5))
                    .top(px(9.5))
                    .rounded(px(7.))
                    .bg(page_bg)
                    .invisible()
                    .group_hover("ssh-card", |s| s.visible())
                    .child(go)
            }))
            // 自动列出的不能移到分组里
            .when(own, |card| {
                card.on_drag(dragged, |drag, _, _, cx| cx.new(|_| drag.clone()))
            })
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
            .context_menu(menu)
            .into_any_element()
    }

    /// 一段的标题：路径（选中分组下面的写相对它的；上级淡、自己重）、几台，悬停出「添加主机」和分组的菜单；
    /// 来源的一段写「自动列出」。
    fn section_head(&self, index: usize, part: &Part, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let (above, name) = match part.title.rsplit_once(PATH_SEP) {
            Some((above, name)) => (Some(format!("{above}{PATH_SEP}")), name.to_string()),
            None => (None, part.title.clone()),
        };
        let tools = part.group.map(|group| {
            let id = group.id.clone();
            h_flex()
                .flex_none()
                .gap(px(2.))
                .invisible()
                .group_hover("ssh-section", |s| s.visible())
                .child(
                    fr_ui::side_row::row_button(("ssh-group-add", index), IconName::Plus, cx)
                        .cursor_pointer()
                        .tooltip(|window, cx| ui::tip(tr("添加主机"), window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.add_host_in(Some(id.clone()), window, cx)
                        })),
                )
                .child(
                    Button::new(("ssh-group-more", index))
                        .ghost()
                        .xsmall()
                        .icon(ui::icon(IconName::Ellipsis))
                        .dropdown_menu(group_menu(cx.entity().downgrade(), group.id.clone())),
                )
        });
        h_flex()
            .id(("ssh-section", index))
            .group("ssh-section")
            .flex_none()
            .w_full()
            .h(px(30.))
            .mt(px(8.))
            .px(px(4.))
            .gap(px(6.))
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .child(
                h_flex()
                    .min_w_0()
                    .children(above.map(|above| {
                        ui::clipped(("ssh-section-above", index), above).flex_shrink(1.)
                    }))
                    .child(
                        ui::clipped(("ssh-section-title", index), name)
                            .min_w_0()
                            .text_color(fg)
                            .font_weight(FontWeight::MEDIUM),
                    ),
            )
            .child(div().flex_none().child(part.hosts.len().to_string()))
            .children(tools)
            .children((part.source).then(|| Self::auto_mark(tr("自动列出"), cx)))
            .into_any_element()
    }

    /// 详情里的一行：名字、值，值后面可以带「来自 …」（用的是这个分组的默认值）。
    fn detail_row(
        label: SharedString,
        value: SharedString,
        from: Option<SharedString>,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let (muted, chip_bg) = (theme.muted_foreground, theme.list_hover);
        h_flex()
            .items_start()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(div().w(px(70.)).flex_none().text_color(muted).child(label))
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
                            .px(px(7.))
                            .rounded(px(5.))
                            .bg(chip_bg)
                            .text_size(ui::text_px(12.))
                            .text_color(muted)
                            .child(tf!("来自 {group}", group))
                    })),
            )
    }

    /// 详情里的「系统」：点了手动选标志。
    fn system_row(&self, host: &Host, row: RemoteRow, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let list = remote::mark_choices(host);
        let (this, id) = (cx.entity().downgrade(), host.id.clone());
        let button = Button::new("ssh-detail-system")
            .ghost()
            .xsmall()
            .ml(px(-6.))
            .px(px(6.))
            .child(
                h_flex()
                    .gap(px(5.))
                    .text_size(ui::text_px(13.))
                    .child(row.value)
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(13.))
                            .text_color(muted),
                    ),
            )
            .dropdown_menu(move |menu, _, _| {
                let mut menu = ui::long_menu(menu.min_w(px(220.)), list.len() + 1, 372.);
                for (at, choice) in list.iter().enumerate() {
                    let mark = fr_front::os::mark(&choice.id);
                    // 自动识别、不显示和各家隔开
                    if mark.is_none() && at > 0 {
                        menu = menu.separator();
                    }
                    let (this, id, to) = (this.clone(), id.clone(), choice.id.clone());
                    let name: SharedString = choice.name.clone().into();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .id(("ssh-mark", at))
                                .test_support()
                                .aria_label(name.clone())
                                .gap(px(9.))
                                .children(mark.map(|mark| ui::os_mark(mark, 20.)))
                                .child(name.clone())
                        })
                        .checked(choice.on)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.mark_host(&id, &to, cx))
                                .ok();
                        }),
                    );
                    if choice.id.is_empty() {
                        menu = menu.separator();
                    }
                }
                menu
            });
        h_flex()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .w(px(70.))
                    .flex_none()
                    .text_color(muted)
                    .child(row.name),
            )
            .child(button)
    }

    fn mark_host(&mut self, id: &str, mark: &str, cx: &mut Context<Self>) {
        let home = self.home.clone();
        (self.app).update(cx, |app, cx| app.mark_host(&home, id, mark, cx));
        cx.notify();
    }

    /// 详情里存着的密码（主机 `id` 的 `field` 那一格）：点「显示」才向主机读出来，「复制」不用先显示。
    fn secret_row(
        &self,
        id: &str,
        label: SharedString,
        field: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let peek = (self.peek.as_ref()).filter(|one| one.host == id && one.field == field);
        let look = peek.map(|one| &one.look);
        let bare = matches!(look, Some(Peeked::Shown(_)));
        let text: SharedString = match look {
            Some(Peeked::Shown(text) | Peeked::Failed(text)) => text.clone(),
            _ => fr_front::remote::HIDDEN.into(),
        };
        let failed = matches!(look, Some(Peeked::Failed(_)));
        let button = |name: &'static str, icon: IconName, tip: &'static str| {
            let id = SharedString::from(format!("{name}-{field}"));
            (fr_ui::side_row::row_button(id, icon, cx).cursor_pointer())
                .test_support()
                .tooltip(move |window, cx| ui::tip(tip, window, cx))
        };
        let (eye, tip) = match bare {
            true => (IconName::EyeOff, trc("按钮", "隐藏")),
            false => (IconName::Eye, tr("显示")),
        };
        let see = button("ssh-secret-show", eye, tip).on_click(cx.listener({
            let (id, field) = (id.to_string(), field.clone());
            move |this, _, window, cx| match bare {
                true => {
                    this.peek = None;
                    cx.notify();
                }
                false => this.peek_secret(&id, &field, window, cx),
            }
        }));
        let copy = button("ssh-secret-copy", IconName::Copy, tr("复制")).on_click(cx.listener({
            let (id, field) = (id.to_string(), field.clone());
            move |this, _, window, cx| this.copy_secret(&id, &field, window, cx)
        }));
        let reading = matches!(look, Some(Peeked::Reading(_)));
        h_flex()
            .items_start()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(div().w(px(70.)).flex_none().text_color(muted).child(label))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("ssh-secret-text")
                            .test_support()
                            .aria_label(text.clone())
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .when(bare, |text| text.font_family(fr_ui::fonts::mono()))
                            .when(failed, |text| text.text_color(danger))
                            .child(text),
                    )
                    // 按钮比字高，往上收一点，这一行不撑高
                    .child(
                        h_flex()
                            .flex_none()
                            .my(px(-3.))
                            .when(reading, |row| row.child(fr_ui::marks::sticks(15.)))
                            .when(!reading, |row| row.child(see))
                            .child(copy),
                    ),
            )
    }

    fn peek_secret(&mut self, id: &str, field: &str, window: &mut Window, cx: &mut Context<Self>) {
        let asking = (self.app.read(cx)).ssh_secret_show(&self.home, id, field, cx);
        let reading = cx.spawn_in(window, async move |this, cx| {
            let got = asking.await;
            this.update(cx, |this, cx| {
                if let Some(peek) = &mut this.peek {
                    peek.look = match got {
                        Ok(text) => Peeked::Shown(text.into()),
                        Err(err) => Peeked::Failed(err.into()),
                    };
                    cx.notify();
                }
            })
            .ok();
        });
        self.peek = Some(Peek {
            host: id.to_string(),
            field: field.to_string(),
            look: Peeked::Reading(reading),
        });
        cx.notify();
    }

    fn copy_secret(&self, id: &str, field: &str, window: &mut Window, cx: &mut Context<Self>) {
        let asking = (self.app.read(cx)).ssh_secret_show(&self.home, id, field, cx);
        cx.spawn_in(window, async move |_, cx| {
            let got = asking.await;
            cx.update(|window, cx| match got {
                Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                Err(err) => {
                    let said = tf!("复制失败：{err}", err);
                    window.push_notification(Notification::error(said), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// 右边的面板：一块圆角的面。顶上标题、右边一句状态和关闭，下面整块一起滚。
    pub(super) fn panel(
        mark: Option<Div>,
        title: impl Into<SharedString>,
        note: Option<SharedString>,
        close: Stateful<Div>,
        body: Div,
        cx: &App,
    ) -> AnyElement {
        lay::sheet(cx)
            .w(px(PANEL_WIDTH))
            .child(
                h_flex()
                    .flex_none()
                    .pl(px(20.))
                    .pr(px(12.))
                    .pt(px(14.))
                    .gap(px(10.))
                    .children(mark)
                    .child(
                        ui::clipped("ssh-panel-title", title)
                            .flex_1()
                            .text_size(ui::text_px(17.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .children(note.map(|note| {
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(note)
                    }))
                    .child(close),
            )
            .child(
                div().flex_1().min_h_0().child(
                    body.id("ssh-panel-body")
                        .size_full()
                        .px(px(20.))
                        .pb(px(20.))
                        .overflow_y_scroll(),
                ),
            )
            .into_any_element()
    }

    /// 主机的地址：SSH 的补上分组的用户名，插件连的照它写的。
    pub(super) fn address(&self, host: &Host, cx: &App) -> String {
        match host.connect {
            Some(_) => host.shown_target().to_string(),
            None => where_text(&self.app.read(cx).ssh_destination(&self.home, host)),
        }
    }

    /// 主机的菜单（卡片右键）；`brief` 是详情的「更多」，只放底下按钮没有的。自动列出的只能另存一份；缺插件的
    /// 打不开表单，只能改分组、名称。
    fn host_menu(
        &self,
        host: &Host,
        way: &HostWay,
        open: bool,
        brief: bool,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let page = cx.entity().downgrade();
        let id = host.id.clone();
        let own = self.app.read(cx).ssh_found(&self.home, &id).is_none();
        let (lost, can, term) = (!way.missing.is_empty(), usable(way), opens_term(way));
        let (groups, group) = match lost && own {
            true => (self.app.read(cx).ssh_groups(&self.home), host.group.clone()),
            false => Default::default(),
        };
        move |menu, window, cx| {
            type Act = fn(&mut SshPage, &str, &mut Window, &mut Context<SshPage>);
            let act = |run: Act| {
                let (page, id) = (page.clone(), id.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| run(page, &id, window, cx)).ok();
                }
            };
            let removal = |menu: PopupMenu| {
                menu.separator()
                    .item(PopupMenuItem::new(tr("移除主机…")).on_click(act(SshPage::remove_host)))
            };
            if lost && own {
                let (groups, now) = (groups.clone(), group.clone());
                let (page, id) = (page.clone(), id.clone());
                let menu = menu.submenu(tr("移动到分组"), window, cx, move |menu, _, _| {
                    let (page, id) = (page.clone(), id.clone());
                    group_items(
                        menu,
                        &groups,
                        now.as_deref(),
                        std::rc::Rc::new(move |to, _, cx| {
                            page.update(cx, |page, cx| page.move_host(&id, to, cx)).ok();
                        }),
                    )
                });
                return removal(
                    menu.item(
                        PopupMenuItem::new(tr("重命名…")).on_click(act(SshPage::rename_host)),
                    ),
                );
            }
            // 右键菜单不带图标，「⋯」的带
            let muted = cx.theme().muted_foreground;
            let mark = move |item: PopupMenuItem, icon: IconName| match brief {
                true => item.icon(ui::menu_icon(icon, muted)),
                false => item,
            };
            let mut menu = menu;
            if can && !brief {
                let text = match (open, term) {
                    (false, _) => tr("连接"),
                    (true, true) => tr("打开终端"),
                    (true, false) => tr("打开"),
                };
                menu = menu.item(PopupMenuItem::new(text).on_click(act(SshPage::connect_host)));
            }
            if can && term {
                menu = menu.item(
                    mark(PopupMenuItem::new(tr("新建终端")), IconName::Plus)
                        .on_click(act(SshPage::open_terminal)),
                );
            }
            if !own {
                return match brief {
                    true => menu,
                    false => menu.item(
                        PopupMenuItem::new(tr("另存为我的主机…")).on_click(act(SshPage::keep_as)),
                    ),
                };
            }
            if !brief {
                menu = menu.item(PopupMenuItem::new(tr("编辑…")).on_click(act(SshPage::edit_host)));
            }
            removal(
                menu.item(
                    mark(PopupMenuItem::new(tr("复制主机")), IconName::Copy)
                        .on_click(act(SshPage::duplicate_host)),
                ),
            )
        }
    }

    /// 「重命名…」：缺插件的打不开表单，只有名字能改。
    fn rename_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.app.read(cx).ssh_host(&self.home, id) else {
            return;
        };
        let (app, home) = (self.app.clone(), self.home.clone());
        ui::ask_name(
            tr("重命名主机"),
            tr("名称"),
            host.name.clone(),
            tr("重命名"),
            false,
            None,
            window,
            cx,
            move |name, _, cx| {
                let host = Host {
                    name,
                    ..host.clone()
                };
                app.update(cx, |app, cx| app.put_host(&home, host, cx));
            },
        );
    }

    fn render_details(
        &self,
        host: &Host,
        open: Option<&HostLines>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let warning = theme.warning;
        let server = host;
        let way = self.way(host, cx);
        let lack = self.lack(&way, cx);
        let machine = (self.app.read(cx).ssh_machine(&self.home)).unwrap_or_default();
        let app = self.app.read(cx);
        let found = app.ssh_store(&self.home).found_by(&host.id);
        let source: Option<SharedString> = found.map(|one| one.shown().to_string().into());
        let off = found.is_some_and(|one| one.off.contains(&host.id));
        let resolved = (app.ssh_resolved(&self.home, &server.id)).unwrap_or_else(|| server.clone());
        let (own, used) = (
            Target::parse(server.shown_target()),
            Target::parse(resolved.shown_target()),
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
        // 主机、分组都没选的照 ssh 自己的
        let own_key = server.key.is_some()
            || group.is_some_and(|group| tree.value(&group.id, GroupField::Key).is_some());
        let auth: SharedString = match (server.password_auth, resolved.key.as_deref(), own_key) {
            (true, _, _) => tr("密码").into(),
            (false, Some(id), true) => {
                tf!("密钥 {file}", file = super::keys::key_name(&keys, id)).into()
            }
            (false, _, _) => super::keys::fallback(),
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
        // 标题右边的一句：连着的写几个终端、连到哪了
        let status: Option<SharedString> = match (&lack, open) {
            (Some(_), _) => None,
            (None, Some(open)) => Some(open.dot(cx).1),
            (None, None) => Some(tr("未连接").into()),
        };
        // 自动列出的：用户名、密钥是来源的设置里填的
        let user_from = match &source {
            Some(source) => (!used.user.is_empty()).then(|| source.clone()),
            None => from(
                GroupField::User,
                own.user.is_empty() && !used.user.is_empty(),
            ),
        };
        let key_from = match &source {
            Some(source) => server.key.is_some().then(|| source.clone()),
            None => from(
                GroupField::Key,
                !server.password_auth && server.key.is_none(),
            ),
        };
        let jump_from = from(
            GroupField::Jump,
            server.jump.is_none() && resolved.jump.is_some(),
        );
        let group_text: SharedString = match group {
            Some(group) => tree.path(&group.id, FIELD_SEP).into(),
            None => tr("未分组").into(),
        };
        let more = self.host_menu(host, &way, open.is_some(), true, cx);
        // 自动列出的、打不开的可能一项都没有
        let has_more = source.is_none() || (usable(&way) && opens_term(&way));
        let close = ui::head_button("ssh-panel-close", IconName::X, false, cx)
            .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.picked = None;
                this.peek = None;
                cx.notify();
            }));
        let mut rows: Vec<RemoteRow> = Vec::new();
        let mut row = |name: &str, value: SharedString, from: Option<SharedString>| {
            let from = from.map(String::from).unwrap_or_default();
            rows.push(RemoteRow::new(name, value.into(), from));
        };
        if let Some(source) = source.clone() {
            row(tr("来源"), source, None);
            row(
                tr("状态"),
                if off { tr("离线") } else { tr("在线") }.into(),
                None,
            );
        }
        let seen = remote::look(host, &way);
        rows.extend(remote::look_rows(&seen, source.is_some()));
        let mut row = |name: &str, value: SharedString, from: Option<SharedString>| {
            let from = from.map(String::from).unwrap_or_default();
            rows.push(RemoteRow::new(name, value.into(), from));
        };
        let stored = self.stored(&host.id);
        match host.connect {
            Some(_) => rows.extend(fr_front::remote::rows(&machine, host, &stored)),
            None => {
                row(tr("主机地址"), used.host.clone().into(), None);
                row(tr("端口"), port, None);
                row(tr("用户名"), user, user_from);
                row(tr("登录方式"), auth, key_from);
                rows.extend(fr_front::remote::login_row(&machine, host, &stored));
            }
        }
        let mut row = |name: &str, value: SharedString, from: Option<SharedString>| {
            let from = from.map(String::from).unwrap_or_default();
            rows.push(RemoteRow::new(name, value.into(), from));
        };
        // 缺插件的不知道能不能经跳板机
        let jumps =
            host.connect.is_none() || !self.app.read(cx).ssh_jumps(&self.home, &host.id).is_empty();
        if way.missing.is_empty() && jumps && source.is_none() {
            row(tr("跳板机"), jump, jump_from);
        }
        if source.is_none() {
            row(tr("分组"), group_text, None);
        }
        if way.missing.is_empty() {
            row(tr("上次连接"), last, None);
        }
        if let Some(note) = (host.note.clone()).filter(|note| !note.trim().is_empty()) {
            row(tr("备注"), note.into(), None);
        }
        let plain = host.connect.is_none();
        let rows = (rows.into_iter()).map(|one| match one.secret {
            Some(field) => self.secret_row(&host.id, one.name.into(), field, cx),
            None if one.pick => self.system_row(host, one, cx),
            None => {
                let from = Some(one.from).filter(|from| !from.is_empty());
                Self::detail_row(one.name.into(), one.value.into(), from.map(Into::into), cx)
            }
        });
        let facts = v_flex()
            .flex_none()
            .mt(px(18.))
            .gap(px(8.))
            .children(rows.collect::<Vec<_>>());
        let (id, look) = (host.id.clone(), lay::Look::of(cx));
        let go_text: Option<SharedString> = match &lack {
            Some(lack) => (!lack.action.is_empty()).then(|| lack.button.clone().into()),
            None if !way.refuse.is_empty() => None,
            None => Some(
                match (open.is_some(), opens_term(&way)) {
                    (false, _) => tr("连接"),
                    (true, true) => tr("打开终端"),
                    (true, false) => tr("打开"),
                }
                .into(),
            ),
        };
        let act = |name: &'static str| Button::new(name).secondary().small().h(px(28.));
        // 终端连着的，直接去它的文件
        let term = open.and_then(HostLines::live_term);
        let files = term
            .filter(|_| super::open::has_look(&way, Look::Files))
            .map(|line| {
                let slot = line.slot.clone();
                act("ssh-detail-files")
                    .icon(ui::icon_small(IconName::Folder))
                    .label(tr("文件"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_in(slot.clone(), Look::Files, window, cx);
                        this.focus_scene(window, cx);
                    }))
            });
        let desk = self.has_desk(host, &way).then(|| {
            let id = host.id.clone();
            act("ssh-detail-desk")
                .icon(ui::icon_small(IconName::Monitor))
                .label(tr("桌面"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SshEvent::Desk(id.clone()))))
        });
        let acts = lay::acts()
            .children(go_text.map(|text| {
                let id = id.clone();
                Button::new("ssh-detail-go")
                    .primary()
                    .small()
                    .h(px(28.))
                    .label(text)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.connect_host(&id, window, cx)),
                    )
            }))
            .children(desk)
            .children(files)
            .when(lack.is_none() && source.is_none(), |acts| {
                let id = id.clone();
                acts.child(
                    act("ssh-detail-edit")
                        .icon(ui::icon_small(IconName::Pencil))
                        .label(tr("编辑…"))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.edit_host(&id, window, cx)),
                        ),
                )
            })
            .when(source.is_some(), |acts| {
                let id = id.clone();
                acts.child(
                    act("ssh-detail-keep")
                        .label(tr("另存为我的主机…"))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.keep_as(&id, window, cx)),
                        ),
                )
            })
            .when(has_more, |acts| {
                acts.child(fr_ui::ui::more_tools("ssh-host-more", more))
            });
        let mut body = v_flex().child(acts);
        if let Some(lack) = &lack {
            body = body.child(
                lay::nt(lack.text.clone(), look)
                    .mt(px(12.))
                    .text_color(warning),
            );
        }
        let mut body = body.child(facts);
        // 自动列出的不能固定路径，插件连的由插件自己连
        if plain {
            body = body.child(self.render_route_section(server, source.is_none(), cx));
        }
        // 连着的才有负载
        if plain && let Some(load) = self.render_load(&server.id, cx) {
            body = body.child(load.mt(px(20.)));
        }
        if plain && source.is_none() {
            body = body.child(self.render_host_forwards(&server.id, cx));
        }
        if !way.refuse.is_empty() {
            body = body.child(lay::nt(way.refuse.clone(), look).mt(px(12.)));
        }
        let mark = ui::host_mark(&seen, &way, 28., cx);
        Self::panel(Some(mark), host.name.clone(), status, close, body, cx)
    }

    /// 详情里的「连接路径」：选自动、直连还是经哪台（各附上次的结果；`pick` 是能选），下面是要经过的几台。
    fn render_route_section(&self, host: &Host, pick: bool, cx: &mut Context<Self>) -> Div {
        let look = lay::Look::of(cx);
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
            cx,
        );
        v_flex()
            .flex_none()
            .child(
                lay::head(tr("连接路径"), None, look)
                    .justify_between()
                    .when(pick, |row| row.child(picker)),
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
        let (muted, look) = (cx.theme().muted_foreground, lay::Look::of(cx));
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
                .flex_none()
                .gap(px(5.))
                .child(label(text))
                .child(ui::input(input, cx))
        };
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
            let button = ui::field_button(Button::new("ssh-group-parent"), cx)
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
                    let menu = ui::long_menu(menu.min_w(px(260.)), choices.len() + 2, 360.);
                    let mut menu = menu.item(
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
        // 跳板机：这台主机上保存的别的主机（插件连的不经 SSH，跳不了）；没选的沿用上级的
        let choices: Vec<(String, SharedString)> = (hosts.iter())
            .filter(|host| host.connect.is_none())
            .map(|host| (host.id.clone(), host.name.clone().into()))
            .collect();
        let name_of = |id: &str| -> SharedString {
            (hosts.iter().find(|host| host.id == id))
                .map_or_else(|| id.to_string().into(), |host| host.name.clone().into())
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
        let jump = ui::field_button(Button::new("ssh-group-jump"), cx)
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
        // 密钥：没选的沿用上级的，上级也没有照 ssh 自己的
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
            None => super::keys::fallback(),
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
            cx,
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
                cx,
            )
        };
        let title = match (form.id.is_some(), &form.parent) {
            (true, _) => tr("编辑分组"),
            (false, Some(_)) => tr("新建子分组"),
            (false, None) => tr("新建分组"),
        };
        let close = ui::head_button("ssh-group-close", IconName::X, false, cx)
            .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.group_form = None;
                cx.notify();
            }));
        let labeled = |text: &'static str, value: AnyElement| {
            v_flex()
                .flex_none()
                .gap(px(5.))
                .child(label(text))
                .child(value)
        };
        let named = !form.name.read(cx).value().trim().is_empty();
        let hosts_in = form.id.is_some().then(|| tf!("{n} 台主机", n = count));
        let foot = h_flex()
            .flex_none()
            .mt(px(18.))
            .gap(px(6.))
            .children(form.id.clone().map(|id| {
                Button::new("ssh-group-remove")
                    .ghost()
                    .small()
                    .h(px(28.))
                    .ml(px(-10.))
                    .text_color(look.danger)
                    .label(tr("删除分组…"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.remove_group(&id, window, cx)),
                    )
            }))
            .child(div().flex_1())
            .child(
                Button::new("ssh-group-cancel")
                    .secondary()
                    .small()
                    .h(px(28.))
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.group_form = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("ssh-group-save")
                    .primary()
                    .small()
                    .h(px(28.))
                    .label(match form.id.is_some() {
                        true => tr("保存"),
                        false => tr("创建"),
                    })
                    .disabled(!named)
                    .on_click(cx.listener(|this, _, _, cx| this.save_group(cx))),
            );
        let body = v_flex()
            .pt(px(14.))
            .gap(px(12.))
            .child(field(tr("名称"), &form.name))
            .child(parent_field)
            .child(lay::head(tr("默认值"), hosts_in, look).mt(px(8.)).mb_0())
            .child(field(tr("用户名"), &form.user))
            .child(labeled(tr("密钥"), key.into_any_element()))
            .child(labeled(tr("跳板机"), jump.into_any_element()))
            .child(labeled(tr("连接路径"), route.into_any_element()))
            .child(lay::nt(tr("留空沿用上级；主机留空沿用所在分组。"), look))
            .child(foot);
        Self::panel(None, title, None, close, body, cx)
    }

    /// 主机页。`room` 是右边这一块的宽度。
    pub(super) fn render_hosts(
        &self,
        room: f32,
        lines: &[HostLines],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (bg, muted) = (theme.background, theme.muted_foreground);
        let app = self.app.read(cx);
        let loaded = app.machine(&self.home).is_some();
        let all = app.ssh_every_host(&self.home);
        let groups = app.ssh_groups(&self.home);
        let sources = app.ssh_sources(&self.home);
        let tree = GroupTree(&groups);
        let filter = self.shown_filter(tree, &sources);
        let (shown, ways) = self.listed(cx);
        // 各台打开着的几个
        let live = |id: &str| -> Option<&HostLines> {
            (lines.iter()).find(|host| host.id == id && !host.lines.is_empty())
        };
        let source = self.shown_source(cx);
        let add = lay::create("ssh-add-host", tr("添加主机"))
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
                .child(ui::empty_mark(
                    Icon::new(IconName::Unplug).size(px(28.)),
                    cx,
                ))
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
            None if typed.is_empty() => match &source {
                Some(source) if self.listing(source) => tr("正在读取…").to_string(),
                Some(_) => tr("未找到主机").to_string(),
                None => tr("暂无主机").to_string(),
            },
            None => tr("没有匹配的主机").to_string(),
        };
        let bare = all.is_empty() && groups.is_empty() && sources.is_empty();
        if bare && self.group_form.is_none() {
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
                    .child(ui::empty_mark(
                        Icon::new(IconName::Server).size(px(28.)),
                        cx,
                    ))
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
                            .child(self.render_port_buttons(cx))
                            .child(add),
                    ),
                false => middle
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(unmatched()),
            };
            return page
                .child(
                    h_flex()
                        .flex_none()
                        .h(px(54.))
                        .px(px(16.))
                        .child(div().flex_1().child(ui::search_field(&self.search, cx))),
                )
                .child(middle)
                .into_any_element();
        }
        let panel = match (&self.group_form, &self.picked) {
            (Some(form), _) => Some(self.render_group_form(form, cx)),
            (None, _) if self.picks.len() >= 2 => Some(self.render_picks(&all, lines, cx)),
            (None, Some(id)) => (all.iter().find(|host| host.id == *id))
                .map(|host| self.render_details(host, live(id), cx)),
            (None, None) => None,
        };
        let import = self.render_port_buttons(cx);
        // 窗口窄：详情盖在列表右边，不挤卡片。右边、下面让开一条
        let over = tight(window);
        let panel = panel.map(|panel| match over {
            true => {
                let shadow = match cx.theme().is_dark() {
                    true => 0.35,
                    false => 0.1,
                };
                div()
                    .absolute()
                    .top_0()
                    .right(px(SHEET_GAP))
                    .bottom(px(SHEET_GAP))
                    .rounded(px(14.))
                    .occlude()
                    // 盖住的地方不算在页面上，双击的第二下落在这里时照样认
                    .capture_any_mouse_down(cx.listener(Self::double_click))
                    .shadow(vec![
                        BoxShadow::new(px(-14.), px(0.), hsla(0., 0., 0., shadow))
                            .blur_radius(px(34.)),
                    ])
                    .child(panel)
                    .into_any_element()
            }
            false => div()
                .flex_none()
                .h_full()
                .pr(px(SHEET_GAP))
                .pb(px(SHEET_GAP))
                .child(panel)
                .into_any_element(),
        });
        // 一行排几张卡片
        let beside = panel.is_some() && !over;
        let avail = room - 32. - if beside { PANEL_WIDTH + SHEET_GAP } else { 0. };
        let columns = (((avail + CARD_GAP) / (CARD_MIN + CARD_GAP)).floor()).max(1.);
        let card_width = ((avail - (columns - 1.) * CARD_GAP) / columns)
            .floor()
            .max(CARD_MIN);
        let mut body = v_flex().w_full().px(px(16.)).pb(px(24.));
        let mut index = 0;
        let grid = || h_flex().flex_wrap().items_start().gap(px(CARD_GAP));
        // 「最近」和一个来源的没有段头，按列出的顺序排
        let flat = matches!(filter, Filter::Recent | Filter::Source(_)) && !searching;
        if flat {
            if let Some(source) = &source {
                body = body.children(self.source_trouble(source, cx));
            }
            let mut cards = grid().pt(px(4.));
            for host in &shown {
                cards = cards.child(self.render_card(index, host, card_width, live(&host.id), cx));
                index += 1;
            }
            body = body.child(cards);
        } else {
            let under = match (&filter, searching) {
                (Filter::Group(id), false) => Some(id.as_str()),
                _ => None,
            };
            let found = |host: &Host| {
                let app = self.app.read(cx);
                app.ssh_found(&self.home, &host.id).map(|(id, _)| id)
            };
            let parts = sections(tree, &shown, under, &sources, found);
            for (at, part) in parts.into_iter().enumerate() {
                body = body.child(self.section_head(at, &part, cx));
                let mut cards = grid();
                for host in part.hosts {
                    cards =
                        cards.child(self.render_card(index, host, card_width, live(&host.id), cx));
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
        let way_row = (!ways.is_empty()).then(|| self.render_ways(ways, cx));
        let seek = ui::search_field(&self.search, cx);
        let sync = self.render_sync(cx);
        let list_head =
            self.render_list_head(&filter, source.as_ref(), searching, shown.len(), tree, cx);
        page.capture_any_mouse_down(cx.listener(Self::double_click))
            .child(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                h_flex()
                                    .flex_none()
                                    .h(px(54.))
                                    .px(px(16.))
                                    .gap(px(6.))
                                    .child(div().flex_1().min_w(px(120.)).child(seek))
                                    .children(sync)
                                    .child(import)
                                    .child(add),
                            )
                            .child(list_head)
                            .children(way_row)
                            .child(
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
    use fr_front::remote::RemoteSource;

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
            host("tail.peers.nas", None),
        ];
        let tree = GroupTree(&groups);
        let sources = [RemoteSource {
            id: "tail/peers".into(),
            name: "Tailscale".into(),
            ..RemoteSource::default()
        }];
        let found = |host: &Host| host.id.contains('.').then(|| "tail/peers".to_string());
        let titles = |under: Option<&str>| -> Vec<(String, usize)> {
            (sections(tree, &hosts, under, &sources, found).into_iter())
                .map(|part| (part.title, part.hosts.len()))
                .collect()
        };
        // 选中「客户」：它自己没有主机的段不列，下面的写相对它的路径
        assert_eq!(
            titles(Some("cu")),
            [("甲公司".to_string(), 1), ("甲公司 › 生产".to_string(), 1)]
        );
        // 全部主机：完整路径，未分组（含分组不在了的）在后面，自动列出的在最后
        assert_eq!(
            titles(None),
            [
                ("客户 › 甲公司".to_string(), 1),
                ("客户 › 甲公司 › 生产".to_string(), 1),
                ("未分组".to_string(), 2),
                ("Tailscale".to_string(), 1),
            ]
        );
    }
}
