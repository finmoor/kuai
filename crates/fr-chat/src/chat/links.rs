//! 回复里的路径、网址：行内代码整段是一个路径或网址的、正文里写的路径，问过主机确实在才变成链接
//! （不在的不算，认字的规则和终端里一样，见 `fr_core::term_link`）。单击（按不按 Ctrl 都一样）打开，
//! 右键出菜单，菜单各项和终端里的是同一份（[`fr_ui::link_open::items`]）。
//!
//! 界面库的 Markdown 组件只认 Markdown 写法的链接（左键、右键松开时都报是哪个链接），所以画之前把
//! 认出来的那几处在源里改写成链接（[`rewrite`]），指向 `kuai:` 开头的地址（[`dest`]）；选中复制出来的
//! 是画出来的字，不带这个地址。
//!
//! 插件加的（工单号、`#12`，见 `fr_core::link_rule`）停在上面写是哪个插件的；没写网址的点了交给插件。文件、
//! 网址的菜单最下面是插件的命令；用户的话、回答上右键也有（[`ChatView::message_menu`]）。
//!
//! - 相对路径从会话开在的目录算，再试仓库根；`a/`、`b/` 开头的（git 改动里的写法）去掉再试。
//! - 正在写的那一条回复先不问：路径可能才写了一半。一轮结束时把问过不在的忘掉（这一轮新建的文件）。
//! - 网络路径（`\\主机\共享`）不主动问，见 [`fr_ui::link_open::network_path`]。

use std::collections::{HashMap, HashSet};

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::link_rule::Rules;
use fr_core::md_link::{Spot, clicked, rewrite, rewrite_plain, scan, scan_text};
use fr_core::plugins::Target as CommandTarget;
use fr_core::protocol::{ARCHIVE_TERM, RUN_TERM};
use fr_core::term_link::{self, Place, Target};
use fr_core::tf;
use fr_ui::link_open::{self, LinkAction, Open};
use fr_ui::menu_at::MenuAt;
use fr_ui::plugin_links::{self, LinkAt, PluginLinks};
use fr_ui::{open_with, plugin_commands};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::{ChatEvent, ChatView};

/// 一条回复里最多问这么多个路径
const PER_ITEM: usize = 40;
/// 比这长的不当路径问
const PATH_MAX: usize = 400;
/// 菜单顶上那一行最多显示这么多个字
const SHOWN_MAX: usize = 60;

/// 点了链接要做什么。
#[derive(Clone, Copy)]
enum Want {
    Open,
    /// 右键：在这里弹菜单
    Menu(Point<Pixels>),
}

/// 点的时候那个路径还没问过：问到了再做。
struct Pending {
    path: String,
    at: Option<(u32, u32)>,
    shown: String,
    want: Want,
    window: AnyWindowHandle,
}

/// 链接这一块的状态（[`ChatView`] 里的 `links`）。
#[derive(Default)]
pub(super) struct Links {
    /// 问过的路径（回复里的写法）：在哪、是不是目录；不在的是 None
    checked: HashMap<String, Option<(Place, bool)>>,
    asking: HashSet<String>,
    /// 攒着要问的（连同点了以后才问的网络路径）、正在问的那一批
    queue: Vec<(String, bool)>,
    task: Option<Task<()>>,
    /// 改写好的回复（按行的 key）：原文多长、改写成什么。问到新结果时清掉
    cache: HashMap<String, (usize, SharedString)>,
    pending: Option<Pending>,
    /// 插件加的链接照哪些规则认：每次画以前换成现在的
    plugins: PluginLinks,
    rules: Rules,
    /// 链接、消息的菜单
    menu: MenuAt,
}

impl Links {
    /// 菜单正开着（这时链接不提示）。
    pub(super) fn menu_open(&self) -> bool {
        self.menu.is_open()
    }
}

impl ChatView {
    /// 程序换了工作树（[`fr_core::agent::Info::work`]）：问过的路径照原来的算的，全部重问。
    pub(super) fn rebase_links(&mut self, cx: &mut Context<Self>) {
        self.links.checked.clear();
        self.drop_link_asks(cx);
    }

    /// 重新连上了：断线时没问到的记成了不在，再问。
    pub(super) fn renew_links(&mut self, cx: &mut Context<Self>) {
        self.links.checked.retain(|_, found| found.is_some());
        self.drop_link_asks(cx);
    }

    /// 正在问的那一批不要了：答的是原来的工作树、断了的连接。画到的再问，点了在等的现在就问。
    fn drop_link_asks(&mut self, cx: &mut Context<Self>) {
        self.links.task = None;
        self.links.queue.clear();
        self.links.asking.clear();
        self.links.cache.clear();
        if let Some(path) = self.links.pending.as_ref().map(|one| one.path.clone()) {
            self.links.asking.insert(path.clone());
            self.links.queue.push((path, false));
            self.ask_links(cx);
        }
    }

    /// 插件管得到的会话的编号：归档、外部对话、只看的一次运行没有。
    pub(super) fn plugged_session(&self) -> Option<&str> {
        let id = self.id.term.as_str();
        let live = !self.archived || self.transcript.is_some() || self.follows();
        let live = live && self.talk.is_none();
        let kept = id.starts_with(ARCHIVE_TERM) || id.starts_with(RUN_TERM);
        (live && !kept).then_some(id)
    }

    /// 在哪个会话、哪个目录里（插件打开链接、插件的命令对着它）。
    fn link_place(&self) -> LinkAt {
        let session = self.plugged_session().unwrap_or_default().to_string();
        LinkAt {
            machine: self.id.machine.clone(),
            cwd: match session.is_empty() {
                true => self.entry.path.clone(),
                false => String::new(),
            },
            session,
        }
    }

    /// 插件加的链接换成现在的规则；变了的话改写好的全部重来。
    pub(super) fn refresh_rules(&mut self, cx: &mut Context<Self>) {
        let at = self.link_place();
        let program = self.state.info.agent.spec().id;
        let rules = self.links.plugins.rules(&at, program, cx);
        if !rules.same(&self.links.rules) {
            self.links.rules = rules;
            self.links.cache.clear();
        }
    }

    /// 仓库通道：问路径在不在、读主机上的文件。
    fn link_channel(&self) -> Channel {
        match self.local() {
            true => Channel::Local,
            false => Channel::Remote(self.conn.clone()),
        }
    }

    /// 回复 `text` 里确实在的路径、行内代码里的网址改写成链接；没问过的路径去问，问到了重画。
    /// `key` 是这一行的 key。
    pub(super) fn linked(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> SharedString {
        if let Some((len, done)) = self.links.cache.get(key)
            && *len == text.len()
        {
            return done.clone();
        }
        let spots = scan(text, &self.links.rules);
        // 正在写的那一条：路径可能才写了一半，先不问
        let writing = self.running() && self.state.items.last().is_some_and(|last| last.id == key);
        if !writing {
            self.ask_spots(&spots, cx);
        }
        let checked = &self.links.checked;
        let done: SharedString = rewrite(text, &spots, |spot| match &spot.target {
            Target::Url(_) | Target::Rule { .. } => true,
            Target::Path { path, .. } => matches!(checked.get(path), Some(Some(_))),
        })
        .into();
        if !writing {
            self.links
                .cache
                .insert(key.to_string(), (text.len(), done.clone()));
        }
        done
    }

    /// 纯文字（卡片的标题、说明、程序的提问、提示）改写成交给 Markdown 组件的写法：确实在的路径、
    /// 网址变成链接，别的照原样显示（见 [`rewrite_plain`]）。`key` 每段不同。
    pub(super) fn linked_plain(
        &mut self,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> SharedString {
        if let Some((len, done)) = self.links.cache.get(key)
            && *len == text.len()
        {
            return done.clone();
        }
        let spots = scan_text(text, &self.links.rules);
        self.ask_spots(&spots, cx);
        let checked = &self.links.checked;
        let done: SharedString = rewrite_plain(text, &spots, |spot| match &spot.target {
            Target::Url(_) | Target::Rule { .. } => true,
            Target::Path { path, .. } => matches!(checked.get(path), Some(Some(_))),
        })
        .into();
        self.links
            .cache
            .insert(key.to_string(), (text.len(), done.clone()));
        done
    }

    /// 没问过的路径去问在不在（一段最多问 [`PER_ITEM`] 个），问到了重画。
    fn ask_spots(&mut self, spots: &[Spot], cx: &mut Context<Self>) {
        let mut asked = 0;
        for spot in spots {
            let Target::Path { path, .. } = &spot.target else {
                continue;
            };
            if asked >= PER_ITEM
                || path.len() > PATH_MAX
                || self.links.checked.contains_key(path)
                || !self.links.asking.insert(path.clone())
            {
                continue;
            }
            asked += 1;
            self.links.queue.push((path.clone(), true));
        }
        self.ask_links(cx);
    }

    /// 路径 `raw` 可能指的几处，挨个问：从会话开在的目录算、从仓库根算；程序切到了别的工作树
    /// （[`fr_core::agent::Info::work`]）的只从那个工作树算，不回落到原来的；`a/`、`b/` 开头的去掉
    /// 再试。`passive`：不是人点的，不碰网络路径。
    fn link_places(&self, raw: &str, passive: bool) -> Vec<Place> {
        let root = &self.entry.path;
        let home = Some(self.conn.hello.home.as_str()).filter(|home| !home.is_empty());
        let (cwd, work) = (&self.state.info.cwd, &self.state.info.work);
        let mut tries: Vec<Place> = Vec::new();
        let mut add = |place: Option<Place>| {
            if let Some(place) = place
                && !tries.contains(&place)
            {
                tries.push(place);
            }
        };
        for path in term_link::alternatives(raw) {
            if !work.is_empty() {
                add(term_link::resolve_at(root, work, home, path));
                continue;
            }
            if !cwd.is_empty() {
                add(term_link::resolve_at(root, cwd, home, path));
            }
            add(term_link::resolve(root, "", path));
        }
        if passive {
            tries.retain(
                |place| !matches!(place, Place::Outside(path) if link_open::network_path(path)),
            );
        }
        tries
    }

    /// 攒着的路径去问（一批一起问）；正在问时等这一批回来再问下一批。
    fn ask_links(&mut self, cx: &mut Context<Self>) {
        if self.links.task.is_some() || self.links.queue.is_empty() {
            return;
        }
        let batch: Vec<(String, Vec<Place>)> = std::mem::take(&mut self.links.queue)
            .into_iter()
            .map(|(path, passive)| {
                let places = self.link_places(&path, passive);
                (path, places)
            })
            .collect();
        let channel = self.link_channel();
        let (root, local) = (self.entry.path.clone(), self.local());
        self.links.task = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let found = futures::future::join_all(batch.into_iter().map(|(path, places)| {
                let (channel, root, executor) = (&channel, &root, &executor);
                async move {
                    for place in places {
                        let dir =
                            link_open::is_dir(Some(channel), root, local, &place, executor).await;
                        if let Some(dir) = dir {
                            return (path, Some((place, dir)));
                        }
                    }
                    (path, None)
                }
            }))
            .await;
            let clicked = this
                .update(cx, |this, cx| {
                    this.links.task = None;
                    for (path, found) in found {
                        this.links.asking.remove(&path);
                        this.links.checked.insert(path, found);
                    }
                    this.links.cache.clear();
                    this.ask_links(cx);
                    cx.notify();
                    this.links
                        .pending
                        .take_if(|pending| this.links.checked.contains_key(&pending.path))
                })
                .ok()
                .flatten();
            if let Some(pending) = clicked {
                cx.update_window(pending.window, |_, window, cx| {
                    this.update(cx, |this, cx| this.link_answered(pending, window, cx))
                        .ok();
                })
                .ok();
            }
        }));
    }

    /// 点的时候还没问过的路径问到了。
    fn link_answered(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        let Pending {
            path,
            at,
            shown,
            want,
            ..
        } = pending;
        match self.links.checked.get(&path).cloned().flatten() {
            Some(found) => self.link_do(want, shown, link_open::opening(found, at), window, cx),
            None => fr_ui::shell::report(Err(tf!("无法打开：{path}", path)), window, cx),
        }
    }

    /// 一轮结束：问过不在的忘掉（这一轮可能新建了），下次画到时再问。
    pub(super) fn forget_missing_links(&mut self) {
        let before = self.links.checked.len();
        self.links.checked.retain(|_, found| found.is_some());
        if self.links.checked.len() != before {
            self.links.cache.clear();
        }
    }

    /// 回复里的链接上松开了鼠标：左键打开，右键弹菜单。网址在浏览器里打开（主机上的本地地址先转发到
    /// 本机）；仓库里的文件到文件页打开，仓库外的用系统的程序打开（主机上的取一份副本）。
    pub(super) fn link_clicked(
        &mut self,
        url: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let want = match event {
            ClickEvent::Mouse(click) => match click.up.button {
                MouseButton::Left => Want::Open,
                MouseButton::Right => Want::Menu(click.up.position),
                _ => return,
            },
            _ => Want::Open,
        };
        self.link_want(url, want, window, cx);
    }

    /// 发来的文件的卡片上右键：同一个菜单。
    pub(super) fn link_right(
        &mut self,
        url: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.link_want(url, Want::Menu(position), window, cx);
    }

    fn link_want(&mut self, url: &str, want: Want, window: &mut Window, cx: &mut Context<Self>) {
        let Some((shown, target)) = clicked(url) else {
            // 别的协议（`mailto:`）：交给系统
            if matches!(want, Want::Open) {
                fr_ui::shell::report(fr_ui::shell::open_link(url.trim()), window, cx);
            }
            return;
        };
        let (path, at) = match target {
            Target::Url(url) | Target::Rule { url: Some(url), .. } => {
                return self.link_do(want, shown, Open::Url(url), window, cx);
            }
            Target::Rule {
                link,
                text,
                url: None,
            } => return self.link_do(want, shown, Open::Rule { link, text }, window, cx),
            Target::Path { path, line, col } => (path, line.map(|line| (line, col.unwrap_or(1)))),
        };
        if let Some(Some(found)) = self.links.checked.get(&path).cloned() {
            return self.link_do(want, shown, link_open::opening(found, at), window, cx);
        }
        // 没问过，或者问过不在（可能后来有了）：现在问，问到了再做
        if self.links.asking.insert(path.clone()) {
            self.links.queue.push((path.clone(), false));
        }
        self.links.pending = Some(Pending {
            path,
            at,
            shown,
            want,
            window: window.window_handle(),
        });
        self.ask_links(cx);
    }

    fn link_do(
        &mut self,
        want: Want,
        shown: String,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match want {
            Want::Menu(position) => self.link_menu(position, shown, open, window, cx),
            Want::Open => self.link_action(open.action(), window, cx),
        }
    }

    /// 在 `position` 弹出链接的菜单：顶上一行是认出来的写法，下面是它能做的事。
    fn link_menu(
        &mut self,
        position: Point<Pixels>,
        shown: String,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let (root, local, at) = (self.entry.path.clone(), self.local(), self.link_place());
        let back = self.input.focus_handle(cx);
        let menu = PopupMenu::build(window, cx, move |menu, _, cx| {
            let menu = menu
                .action_context(back)
                .label(link_open::middle_cut(&shown, SHOWN_MAX))
                .separator();
            let base = Some((root.as_str(), local));
            let muted = cx.theme().muted_foreground;
            let menu = link_open::items(menu, open.clone(), base, &|label, action, kind| {
                let view = view.clone();
                link_open::entry(label, kind, muted).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| this.link_action(action.clone(), window, cx))
                        .ok();
                })
            });
            link_open::plugin_items(menu, &open, base, &at, cx)
        });
        MenuAt::show(
            self,
            |this| &mut this.links.menu,
            position,
            menu,
            window,
            cx,
        );
    }

    /// 有没有插件对一条消息的命令。子任务的对话没有：条目的编号是它自己的，主机照编号只在主对话里找。
    pub(super) fn message_commands(&self) -> bool {
        let host = &self.conn.hello.machine;
        self.sub.is_empty()
            && self.plugged_session().is_some()
            && !fr_core::offers::commands(host, "message").is_empty()
    }

    /// 往菜单里加插件对消息 `item`（条目编号）的命令。先取好再建菜单：建的时候这一页正在改，读不了。
    pub(super) fn message_items(
        &self,
        item: &str,
        cx: &App,
    ) -> impl Fn(PopupMenu, &App) -> PopupMenu + use<> {
        let target = CommandTarget {
            kind: "message".to_string(),
            session: self.plugged_session().unwrap_or_default().to_string(),
            item: item.to_string(),
            ..CommandTarget::default()
        };
        let (app, machine) = (fr_ui::hooks::app(cx), self.id.machine.clone());
        move |menu, cx| match &app {
            Some(app) if !target.session.is_empty() => {
                plugin_commands::items(menu, app, &machine, target.clone(), cx)
            }
            _ => menu,
        }
    }

    /// 用户的话、回答、计划 `item`（条目编号）上右键：有插件的命令才出，「复制」加命令；选着字的不出。
    pub(super) fn message_menu(
        &mut self,
        item: &str,
        said: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.message_commands() || base::TextSelection::has_selection(window, cx) {
            return;
        }
        let back = self.input.focus_handle(cx);
        let commands = self.message_items(item, cx);
        let menu = PopupMenu::build(window, cx, move |menu, _, cx| {
            let copy = PopupMenuItem::new(tr("复制")).on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(said.clone()))
            });
            commands(menu.action_context(back).item(copy), cx)
        });
        MenuAt::show(
            self,
            |this| &mut this.links.menu,
            position,
            menu,
            window,
            cx,
        );
    }

    /// 开着的菜单（画在最上面一层）。
    pub(super) fn render_link_menu(&self) -> Option<AnyElement> {
        self.links.menu.render()
    }

    /// 链接菜单里点了一项（单击链接是其中的第一项）。
    fn link_action(&mut self, action: LinkAction, window: &mut Window, cx: &mut Context<Self>) {
        let unreachable = || Err(tr("主机未连接，无法读取此文件。").to_string());
        match action {
            LinkAction::Files { path, at, dir } => cx.emit(ChatEvent::OpenFile { path, at, dir }),
            LinkAction::Browser(path) => {
                let channel = Some(self.link_channel());
                open_with::open_in_browser(&self.entry, channel, &path, window, cx);
            }
            LinkAction::Default(path) if self.local() => {
                let full = open_with::full_path(&self.entry.path, false, &path);
                fr_ui::shell::open_file(&full, window, cx);
            }
            LinkAction::Default(path) => {
                open_with::open_copy(self.link_channel(), &self.entry.path, &path, window, cx)
            }
            LinkAction::Url(url) => match self.entry.server.clone() {
                Some(host) if fr_core::term_link::loopback(&url).is_some() => {
                    fr_ui::hooks::with_app(cx, move |app, window, cx| {
                        fr_ui::port_forward::open(app, host, url, window, cx);
                    });
                }
                _ => fr_ui::shell::report(fr_ui::shell::open_link(&url), window, cx),
            },
            LinkAction::Rule { link, text } => {
                plugin_links::open(&link, &text, &self.link_place(), window, cx)
            }
            LinkAction::OutsideFile(path) if self.local() => {
                fr_ui::shell::open_file(&path, window, cx)
            }
            // 主机上仓库外的文件：取一份副本用默认程序打开
            LinkAction::OutsideFile(path) => match link_open::remote_split(&path) {
                Some((root, rel)) => {
                    open_with::open_copy(self.link_channel(), &root, &rel, window, cx)
                }
                None => fr_ui::shell::report(unreachable(), window, cx),
            },
            LinkAction::OutsideDir(path) if self.local() => {
                fr_ui::shell::report(fr_ui::shell::open_folder(&path), window, cx)
            }
            LinkAction::OutsideDir(path) => {
                cx.write_to_clipboard(ClipboardItem::new_string(path));
                let text = tr("无法打开主机上的网络路径，已复制路径。");
                fr_ui::shell::report(Err(text.into()), window, cx);
            }
            LinkAction::Reveal(path) => {
                fr_ui::shell::report(fr_ui::shell::reveal_in_explorer(&path), window, cx)
            }
            LinkAction::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        }
    }
}
