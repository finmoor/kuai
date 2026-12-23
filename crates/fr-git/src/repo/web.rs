//! 托管平台的网页：在网页上看提交、分支、仓库，在网页上创建合并请求（右键菜单、「打开 ⌄」）。推送成功
//! 不弹通知（见 [`RepoView::pushed`]）。平台能在这里创建的开 [`super::request_new`] 的框。
//!
//! 网页地址从远程地址推出来（[`fr_core::hosting`]），在本机的浏览器里打开。主机名是哪种平台照仓库所在的主机上
//! 指定的，没指定的第一次用到时问（[`fr_ui::forge_site`]）。主机在内网、本机到不了托管平台的情况不处理。

use fr_core::hosting::{self, Forge, Web};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::forge::{self as front, ForgeSpot};
use fr_ui::forge_site::Which;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::RepoView;
use super::forges::is_open;

/// 要打开的网页。
#[derive(Clone, Debug)]
pub(super) enum Page {
    /// 仓库首页
    Repo,
    Commit(String),
    Branch(String),
    /// 从这个分支创建合并请求
    NewRequest(String),
}

/// 创建合并请求走哪条路。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Way {
    /// 在这里的框里
    Here,
    /// 打开网页
    Web,
}

/// 菜单里「创建合并请求…」点了做什么。
#[derive(Clone, Debug)]
pub(super) enum RequestGo {
    /// 已经有打开着的：看它
    View(String),
    /// 从这个本地分支创建
    Create(String),
    /// 从远程上的这个分支，在网页上创建
    Web(String, String),
}

/// 菜单里的「创建合并请求…」。
#[derive(Clone, Debug)]
pub(super) struct RequestItem {
    pub(super) label: String,
    pub(super) off: bool,
    pub(super) go: RequestGo,
}

impl RepoView {
    /// 一个远程的网页；地址不是托管平台的（本机路径）就没有。
    pub(super) fn web_of(&self, remote: &str) -> Option<Web> {
        self.remote_urls
            .iter()
            .find(|(name, _)| name == remote)
            .and_then(|(_, url)| hosting::web(url))
    }

    /// 仓库在哪台电脑上：能选哪几种平台、指定过哪些都照它的。
    pub(super) fn machine(&self) -> String {
        (self.channel.as_ref()).map_or(String::new(), |channel| channel.machine())
    }

    /// 这个主机名是哪种平台；主机上没指定过、认不出的是 None。
    pub(super) fn forge_of(&self, host: &str) -> Option<Forge> {
        hosting::forge_on(&self.machine(), host, None)
    }

    /// 一个远程的平台、能做什么；没有网页的没有。
    fn spot_of(&self, remote: &str) -> Option<ForgeSpot> {
        let mut remotes = self.forges.remotes.iter();
        let (_, info) = remotes.find(|(name, _)| name == remote)?;
        front::spot(remote, info.url.as_deref()?, &self.machine())
    }

    /// 一个远程分支的名字（`origin/feature/x`）拆成（远程，分支）。远程的名字里可以有 `/`：取配置里
    /// 最长的那个前缀；配置里没有的按第一个 `/` 拆。
    pub(super) fn split_remote_ref(&self, name: &str) -> Option<(String, String)> {
        self.remote_names
            .iter()
            .filter_map(|remote| {
                let rest = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
                Some((remote.clone(), rest.to_string()))
            })
            .max_by_key(|(remote, _)| remote.len())
            .or_else(|| {
                name.split_once('/')
                    .map(|(remote, branch)| (remote.to_string(), branch.to_string()))
            })
    }

    /// 看提交、建合并请求时用哪个远程：当前分支上游所在的，没有就是默认的那个。
    pub(super) fn web_remote(&self) -> String {
        self.upstream_remote()
            .unwrap_or_else(|| self.default_remote())
    }

    /// 本地分支 `branch` 推到了哪个远程的哪个分支（远程名，远程上的分支名）；没推送过、那个远程没有网页是
    /// None。各处入口都用它，分支名才一致。
    pub(super) fn request_source(&self, branch: &str) -> Option<(String, String)> {
        let branch = self.refs.branches.iter().find(|one| one.name == branch)?;
        let to = front::pushed(branch, &self.refs, &self.forges.remotes)?;
        let gone = to.tip.is_empty() || self.web_of(&to.remote).is_none();
        (!gone).then_some((to.remote, to.branch))
    }

    /// 有网页可开的远程：（远程名，网页）。
    pub(super) fn web_remotes(&self) -> Vec<(String, Web)> {
        self.remote_urls
            .iter()
            .filter_map(|(name, url)| Some((name.clone(), hosting::web(url)?)))
            .collect()
    }

    /// 「合并请求」在这个仓库的平台上的叫法（还不知道是哪种平台时叫合并请求）。
    pub(super) fn request_name(&self) -> String {
        if let Some(spot) = self.forge_spot() {
            return spot.request.clone();
        }
        (self.spot_of(&self.web_remote()))
            .map_or_else(|| Forge::other().request().to_string(), |spot| spot.request)
    }

    /// 在这里的框里创建，还是打开网页；没推送过又只能打开网页的是 None。复刻来的仓库在网页上创建。
    pub(super) fn create_way(&self, branch: &str, cx: &App) -> Option<Way> {
        let source = self.request_source(branch);
        let remote = (source.as_ref()).map_or_else(|| self.default_remote(), |to| to.0.clone());
        let at = self.spot_of(&remote)?;
        let home = self.forge_spot().unwrap_or(&at);
        match at.create && home.web == at.web && self.forge_conn(cx).is_some() {
            true => Some(Way::Here),
            false => source.map(|_| Way::Web),
        }
    }

    /// 从本地分支 `branch`（空的是当前分支）创建合并请求。
    pub(super) fn create_request(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = match branch.is_empty() {
            true => (self.status.as_ref())
                .and_then(|s| s.branch.clone())
                .unwrap_or_default(),
            false => branch.to_string(),
        };
        let source = self.request_source(&branch);
        let remote = (source.as_ref()).map_or_else(|| self.default_remote(), |to| to.0.clone());
        let Some(at) = self.spot_of(&remote) else {
            return not_web(&remote, window, cx);
        };
        let here = self.create_way(&branch, cx) == Some(Way::Here);
        if at.forge.is_empty() && self.forge_conn(cx).is_some() {
            // 先问是哪种平台，再看它能不能在这里创建
            return self.open_site(
                Which::Ask,
                &at.host,
                window,
                cx,
                move |this, settled, window, cx| {
                    let kind = settled.board.kind(&settled.forge);
                    let here =
                        kind.is_some_and(|kind| kind.features.iter().any(|one| one == "create"));
                    let forge = this.known_forge(&settled.forge);
                    match (&source, forge) {
                        (Some((remote, on)), Some(forge)) if !here => {
                            let page = Page::NewRequest(on.clone());
                            if let Some(web) = this.web_of(remote) {
                                this.open_web_as(remote.clone(), web, forge, page, window, cx)
                            }
                        }
                        _ => this.go_create(here, &remote, &branch, source.clone(), window, cx),
                    }
                },
            );
        }
        self.go_create(here, &remote, &branch, source, window, cx);
    }

    fn go_create(
        &mut self,
        here: bool,
        remote: &str,
        branch: &str,
        source: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match source {
            _ if here => self.open_create(remote.into(), branch.into(), window, cx),
            Some((remote, on)) => self.open_web(remote, Page::NewRequest(on), window, cx),
            None => {
                let note = fr_ui::failure::from_text(tr("当前分支尚未推送"));
                window.push_notification(note, cx);
            }
        }
    }

    /// 刚在主机上指定的平台。
    fn known_forge(&self, key: &str) -> Option<Forge> {
        (!key.is_empty()).then(|| hosting::find_on(&self.machine(), key))
    }

    /// 本地分支的「创建合并请求…」：已经有打开着的改成查看它，开不了的灰着。
    pub(super) fn request_item(&self, branch: &str, cx: &App) -> RequestItem {
        let request = self.request_name();
        let mine = self.forges.book.marks().branches.get(branch);
        if let Some(line) = mine.and_then(|mark| mark.request.as_ref())
            && is_open(line)
        {
            return RequestItem {
                label: tf!("查看{request} {id}", request, id = line.id.as_str()),
                off: false,
                go: RequestGo::View(line.id.clone()),
            };
        }
        let way = self.create_way(branch, cx);
        RequestItem {
            label: match way {
                Some(_) => tf!("创建{request}…", request),
                None => tf!("创建{request}（尚未推送）", request),
            },
            off: way.is_none(),
            go: RequestGo::Create(branch.to_string()),
        }
    }

    /// 远程分支 `name`（`origin/x`，在 `remote` 上叫 `on`）的「创建合并请求…」：在网页上创建。
    pub(super) fn remote_request_item(&self, name: &str, remote: &str, on: &str) -> RequestItem {
        let request = self.request_name();
        let mine = self.forges.book.marks().remotes.get(name);
        match mine.and_then(|mark| mark.request.as_ref()) {
            Some(line) if is_open(line) => RequestItem {
                label: tf!("查看{request} {id}", request, id = line.id.as_str()),
                off: false,
                go: RequestGo::View(line.id.clone()),
            },
            _ => RequestItem {
                label: tf!("创建{request}…", request),
                off: false,
                go: RequestGo::Web(remote.to_string(), on.to_string()),
            },
        }
    }

    pub(super) fn go_request(
        &mut self,
        go: RequestGo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match go {
            RequestGo::View(id) => self.show_requests(Some(&id), window, cx),
            RequestGo::Create(branch) => self.create_request(&branch, window, cx),
            RequestGo::Web(remote, on) => self.open_web(remote, Page::NewRequest(on), window, cx),
        }
    }

    /// 打开 `remote` 上的一个网页。不知道这个主机是哪种平台时先问（仓库首页不用问）。
    pub(super) fn open_web(
        &mut self,
        remote: String,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(web) = self.web_of(&remote) else {
            return not_web(&remote, window, cx);
        };
        if matches!(page, Page::Repo) {
            return open(&web.base, window, cx);
        }
        if let Some(forge) = self.forge_of(&web.host) {
            return self.open_web_as(remote, web, forge, page, window, cx);
        }
        // 问这个主机是哪种托管平台，接着打开刚才要开的网页
        let host = web.host.clone();
        self.open_site(
            Which::Ask,
            &host,
            window,
            cx,
            move |this, settled, window, cx| {
                if let Some(forge) = this.known_forge(&settled.forge) {
                    let (remote, web, page) = (remote.clone(), web.clone(), page.clone());
                    this.open_web_as(remote, web, forge, page, window, cx);
                }
            },
        );
    }

    fn open_web_as(
        &mut self,
        remote: String,
        web: Web,
        forge: Forge,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = match &page {
            Page::Repo => Some(web.base.clone()),
            Page::Commit(id) => web.commit(&forge, id),
            Page::Branch(branch) => web.branch(&forge, branch),
            Page::NewRequest(branch) => {
                return self.open_new_request(remote, web, forge, branch.clone(), window, cx);
            }
        };
        match url {
            Some(url) => open(&url, window, cx),
            // 认不出的平台：只能开首页
            None => open(&web.base, window, cx),
        }
    }

    /// 创建合并请求的页面：合并到远程的默认分支。
    fn open_new_request(
        &mut self,
        remote: String,
        web: Web,
        forge: Forge,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = front::default_branch(&remote, &self.refs, &self.forges.remotes);
        let target = target.filter(|target| *target != branch);
        match web.new_request(&forge, &branch, target.as_deref()) {
            Some(url) => open(&url, window, cx),
            None => {
                open(&web.base, window, cx);
                let text = tr("无法打开合并请求创建页，已打开仓库首页。");
                window.push_notification(Notification::info(text), cx);
            }
        }
    }

    /// 推送成功：不提示（创建合并请求在右键菜单、「打开 ⌄」里）。已经推出去的不再提供撤销。
    pub(super) fn pushed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_notification::<super::undo::UndoNote>(cx);
    }

    /// 「打开 ⌄」菜单里的一组：各远程的网页、创建合并请求。没有能开网页的远程时不加。
    pub(super) fn web_menu(&self, cx: &mut Context<Self>) -> Option<super::menus::MenuFn> {
        let remotes = self.web_remotes();
        if remotes.is_empty() {
            return None;
        }
        let view = cx.entity().downgrade();
        let branch = self.status.as_ref().and_then(|s| s.branch.clone());
        let item = branch.map(|branch| self.request_item(&branch, cx));
        Some(Box::new(move |mut menu, _, _| {
            menu = menu.separator().label(tr("在浏览器中打开"));
            for (name, web) in &remotes {
                let (view, remote) = (view.clone(), name.clone());
                let shown = web
                    .base
                    .split_once("://")
                    .map_or(web.base.as_str(), |(_, rest)| rest);
                menu = menu.item(PopupMenuItem::new(format!("{name}  ·  {shown}")).on_click(
                    move |_, window, cx| {
                        let remote = remote.clone();
                        view.update(cx, |this, cx| this.open_web(remote, Page::Repo, window, cx))
                            .ok();
                    },
                ));
            }
            match &item {
                Some(item) => menu.item(request_menu_item(&view, item)),
                None => menu,
            }
        }))
    }
}

fn not_web(remote: &str, window: &mut Window, cx: &mut App) {
    let text = tf!("{remote} 不是托管平台的地址，无法打开网页。", remote);
    window.push_notification(Notification::warning(text), cx);
}

/// 菜单里的「创建合并请求…」「查看合并请求 !7」。
pub(super) fn request_menu_item(view: &WeakEntity<RepoView>, item: &RequestItem) -> PopupMenuItem {
    let (view, go) = (view.clone(), item.go.clone());
    PopupMenuItem::new(item.label.clone())
        .disabled(item.off)
        .on_click(move |_, window, cx| {
            let go = go.clone();
            view.update(cx, |this, cx| this.go_request(go, window, cx))
                .ok();
        })
}

/// 在本机的浏览器里打开。
fn open(url: &str, window: &mut Window, cx: &mut App) {
    fr_ui::shell::report(fr_ui::shell::open_link(url), window, cx);
}

/// 提交右键菜单里的两项：在网页上查看、复制链接。`web` 是（远程，网页，是哪种平台）；提交还没
/// 推送时两项灰着，写明原因。
pub(super) fn commit_items(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    remote: &str,
    web: &Web,
    forge: Option<Forge>,
    id: &str,
    unpushed: bool,
) -> PopupMenu {
    let link = forge.and_then(|forge| web.commit(&forge, id));
    let (view, remote, commit) = (view.clone(), remote.to_string(), id.to_string());
    let open = PopupMenuItem::new(match unpushed {
        true => tr("在网页查看提交（尚未推送）"),
        false => tr("在网页查看提交"),
    })
    .disabled(unpushed)
    .on_click(move |_, window, cx| {
        let (remote, commit) = (remote.clone(), commit.clone());
        view.update(cx, |this, cx| {
            this.open_web(remote, Page::Commit(commit), window, cx)
        })
        .ok();
    });
    let menu = menu.item(open);
    // 还不知道是哪种平台时拼不出链接：先点一次「在网页上查看」选了平台才有
    match link {
        Some(link) => menu.item(
            PopupMenuItem::new(tr("复制提交链接"))
                .disabled(unpushed)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                }),
        ),
        None => menu,
    }
}
