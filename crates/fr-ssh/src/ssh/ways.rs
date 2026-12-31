//! 主机怎么连：SSH，或者插件带来的连接方式（[`fr_front::remote`]）。图标、缺插件时写什么能怎么办、选分组的菜单。

use std::rc::Rc;

use fr_core::store::{Group, GroupTree};
use fr_front::remote::{self, HostWay, RemoteLack};
use fr_ui::plugin_host::HostPlugins;

use super::*;

/// 主机的图标，灰的：SSH 是主机图标，插件连的画连接方式的，缺插件的画断开的插头。
pub(super) fn way_mark(size: f32, way: &HostWay, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let glyph = |name: IconName| {
        let icon = Icon::new(name).size(px(size)).flex_none();
        icon.text_color(muted).into_any_element()
    };
    match (way.missing.is_empty(), way.id.is_empty()) {
        (false, _) => glyph(IconName::Unplug),
        (true, true) => glyph(IconName::Server),
        (true, false) => ui::plugin_mark(&way.icon, size, muted),
    }
}

/// 能连：不缺插件，电脑版也打得开。
pub(super) fn usable(way: &HostWay) -> bool {
    way.missing.is_empty() && way.refuse.is_empty()
}

/// 要做的事：选中的分组（没有是未分组）。
type PickGroup = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

/// 往菜单里列各个分组（下级缩进）；`now` 是现在的。
pub(crate) fn group_items(
    menu: PopupMenu,
    groups: &[Group],
    now: Option<&str>,
    pick: PickGroup,
) -> PopupMenu {
    let choose = |to: Option<String>| {
        let pick = pick.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| pick(to.clone(), window, cx)
    };
    let menu = ui::long_menu(menu.min_w(px(250.)), groups.len() + 2, 360.);
    let mut menu = menu.item(
        PopupMenuItem::new(tr("未分组"))
            .checked(now.is_none())
            .on_click(choose(None)),
    );
    let tree = GroupTree(groups);
    if !groups.is_empty() {
        menu = menu.separator();
    }
    for (group, depth) in tree.walk() {
        let (name, indent) = (SharedString::from(group.name.clone()), depth as f32 * 16.);
        menu = menu.item(
            PopupMenuItem::element(move |_, _| div().pl(px(indent)).child(name.clone()))
                .checked(now == Some(group.id.as_str()))
                .on_click(choose(Some(group.id.clone()))),
        );
    }
    menu
}

/// 选分组的下拉；`new` 是「新建分组…」做的，没有的不列。
pub(crate) fn group_picker(
    id: &'static str,
    groups: Vec<Group>,
    now: Option<String>,
    new: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    pick: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let tree = GroupTree(&groups);
    let now = now.filter(|id| tree.get(id).is_some());
    let shown: SharedString = match now.as_deref() {
        Some(id) => tree.path(id, " / ").into(),
        None => tr("未分组").into(),
    };
    let pick: PickGroup = Rc::new(pick);
    use gpui_kit::component::menu::DropdownMenu as _;
    ui::field_button(Button::new(id), cx)
        .w_full()
        .child(h_flex().min_w_0().child(div().truncate().child(shown)))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let menu = group_items(menu, &groups, now.as_deref(), pick.clone());
            match new.clone() {
                None => menu,
                Some(new) => (menu.separator()).item(
                    PopupMenuItem::new(tr("新建分组…"))
                        .on_click(move |_, window, cx| new(window, cx)),
                ),
            }
        })
        .into_any_element()
}

/// 缺的插件：读着的插件列表（[`HostPlugins`]），和上次照哪几个缺的读的。
#[derive(Default)]
pub(super) struct Lacks {
    list: Option<(Entity<HostPlugins>, Subscription)>,
    seen: Vec<String>,
}

impl SshPage {
    pub(super) fn way(&self, host: &Host, cx: &App) -> HostWay {
        self.app.read(cx).ssh_way(&self.home, host)
    }

    /// 用 SSH 连的 Windows，这台电脑又有系统的远程桌面控件：能开桌面（在标题栏上多一个标签，见 [`crate::link`]）。
    pub(super) fn has_desk(&self, host: &Host, way: &HostWay) -> bool {
        let windows = || remote::look(host, way).mark == "windows";
        host.connect.is_none() && usable(way) && fr_rdp::available() && windows()
    }

    /// 主机 `id` 怎么连；名单上没有它的当 SSH。
    pub(super) fn way_of(&self, id: &str, cx: &App) -> HostWay {
        let host = self.app.read(cx).ssh_host(&self.home, id);
        self.way(&host.unwrap_or_default(), cx)
    }

    /// 缺插件的写什么、能怎么办；不缺的是 None。插件列表还没读到时先不给按钮：没装还是停用了还不知道。
    pub(super) fn lack(&self, way: &HostWay, cx: &App) -> Option<RemoteLack> {
        if way.missing.is_empty() {
            return None;
        }
        let list = self.lacks.list.as_ref().map(|(list, _)| list.read(cx));
        Some(match list.and_then(|list| list.plugins()) {
            Some(plugins) => remote::lack(plugins, &way.missing, &way.id),
            None => RemoteLack {
                text: tf!("需要插件「{name}」", name = way.missing),
                ..RemoteLack::default()
            },
        })
    }

    /// 名单上有缺插件的：读那台主机的插件列表。缺的变了再读一遍（装了、停用了的按钮不一样）。
    pub(super) fn watch_lacks(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let mut missing: Vec<String> = (app.ssh_store(&self.home).every_host())
            .filter_map(|host| {
                host.connect
                    .is_some()
                    .then(|| app.ssh_way(&self.home, host))
            })
            .map(|way| way.missing)
            .filter(|name| !name.is_empty())
            .collect();
        missing.sort();
        missing.dedup();
        if app.ssh_conn(&self.home).is_none() || missing == self.lacks.seen {
            return;
        }
        self.lacks.seen = missing;
        if self.lacks.seen.is_empty() {
            return;
        }
        match &self.lacks.list {
            Some((list, _)) => list.clone().update(cx, |list, cx| list.load(cx)),
            None => {
                let list = HostPlugins::of(&self.app, &self.home, cx);
                let watch = cx.observe(&list, |_, _, cx| cx.notify());
                // 别处早就读过的那一份可能旧了
                list.update(cx, |list, cx| list.load(cx));
                self.lacks.list = Some((list, watch));
            }
        }
    }

    /// 「安装插件…」「启用插件」。
    pub(super) fn mend(&mut self, way: &HostWay, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lack) = self.lack(way, cx) else {
            return;
        };
        match (lack.action.as_str(), &self.lacks.list) {
            ("install", _) => fr_ui::hooks::plugin_intro(&self.home, &way.missing, window, cx),
            ("enable", Some((list, _))) => {
                let name = way.missing.clone();
                (list.clone()).update(cx, |list, cx| list.enable_dialog(&name, window, cx))
            }
            _ => {}
        }
    }
}
