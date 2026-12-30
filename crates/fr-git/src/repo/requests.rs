//! 「合并请求」页（同网页 `GitRequests.tsx` 的 `RequestsPane`）：打开、已合并、已关闭三栏，点一个在旁边看它的
//! 检查、评审和改动。读到的在 [`super::forges`]。

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use fr_core::diff::Status;
use fr_core::forge::State;
use fr_core::i18n::tr;
use fr_core::repo::{ChangedFile, DiffAsk, End as RepoEnd};
use fr_core::tf;
use fr_front::forge::{
    CheckKind, ForgeFix, ForgeNotice, ForgeSpot, RequestKind, RequestLine, tab_name,
};
use fr_ui::forge_site::{self, Which, clock};
use fr_ui::hooks::{self, PluginPlace};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::file_tree;
use super::forges::{is_open, missing, no_checks, open_url, review, state_of, turning};
use super::history::{Look, format_time, small_row};
use super::lay;
use super::menus::MenuFn;
use super::sidebar::SideItem;
use super::{Mode, RepoView};

/// 右边窄过它：不画远程的名字。
const NARROW_BELOW: f32 = 760.;
/// 详情里最多列这么多个文件，再多的去「比较」里看。
const FILES_MAX: usize = 200;
/// 用键盘一路往下翻时不逐个去读改动。
const SETTLE: Duration = Duration::from_millis(120);

/// 一个合并请求改了哪些文件。
#[derive(Default)]
struct Files {
    /// 是哪一个的
    key: String,
    /// 连着没有、仓库刷新了几次：没读成的照它再试
    round: (bool, u64),
    items: Option<Rc<Vec<ChangedFile>>>,
    error: String,
    /// 提交还没获取到本地
    missing: bool,
    task: Option<Task<()>>,
}

pub(super) struct Requests {
    /// 看的是哪一栏
    pub(super) tab: State,
    filter: Entity<InputState>,
    /// 过滤框里写的叫法
    called: String,
    /// 选着哪一个；空的照当前分支的
    picked: String,
    /// 从别处点进来的，还没翻到它在的那一栏
    landing: bool,
    /// 哪一栏里看着哪一个
    shown: (State, String),
    files: Files,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    detail_scroll: ScrollHandle,
}

impl Requests {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RepoView>) -> (Self, Subscription) {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let top = ScrollStrategy::Top;
                this.requests.scroll.scroll_to_item(0, top);
                cx.notify();
            }
        });
        let requests = Self {
            tab: State::Open,
            filter,
            called: String::new(),
            picked: String::new(),
            landing: false,
            shown: Default::default(),
            files: Files::default(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
        };
        (requests, subscription)
    }

    /// 过滤框，Ctrl+F 到它。
    pub(super) fn filter(&self) -> &Entity<InputState> {
        &self.filter
    }
}

/// 能切到来源分支：打开着的，在这个仓库里，不是当前分支。
fn switchable(line: &RequestLine) -> bool {
    is_open(line) && !line.fork && !line.current
}

/// 页面当中的一个大图标、一句话，下面是说明和按钮。
fn hero(icon: Icon, title: String, text: String, buttons: Vec<Button>, cx: &App) -> Div {
    let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .p(px(20.))
        .text_color(muted)
        .child(ui::empty_mark(icon.size(px(28.)), cx))
        .child(
            div()
                .text_center()
                .text_size(ui::text_px(15.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(title),
        )
        .when(!text.is_empty(), |page| {
            page.child(
                div()
                    .max_w(px(560.))
                    .text_center()
                    .text_size(ui::text_px(13.))
                    .child(text),
            )
        })
        .child(h_flex().gap(px(8.)).children(buttons))
}

fn notice_icon(name: &str) -> Icon {
    Icon::new(match name {
        "globe" => IconName::Globe,
        "package" => IconName::Package,
        "key-round" => IconName::KeyRound,
        "hourglass" => IconName::Hourglass,
        _ => IconName::TriangleAlert,
    })
}

impl RepoView {
    /// 打开「合并请求」页；`id` 是选中哪一个。
    pub(super) fn show_requests(
        &mut self,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_file_views(window, cx);
        self.sidebar.selected = SideItem::Requests;
        self.mode = Mode::Requests;
        if let Some(id) = id {
            self.requests.picked = id.to_string();
            self.requests.landing = true;
        }
        self.forges.book.show(self.requests.tab, clock().now);
        self.requests.focus.focus(window, cx);
        self.forges_moved(cx);
    }

    fn show_request_tab(&mut self, tab: State, cx: &mut Context<Self>) {
        self.requests.tab = tab;
        self.requests.landing = false;
        self.forges.book.show(tab, clock().now);
        let top = ScrollStrategy::Top;
        self.requests.scroll.scroll_to_item(0, top);
        self.forges_moved(cx);
    }

    fn pick_request(&mut self, id: &str, cx: &mut Context<Self>) {
        self.requests.picked = id.to_string();
        self.requests.landing = false;
        cx.notify();
    }

    /// 从别处点进来的：到它在的那一栏。
    fn land_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.forges.book.request(&self.requests.picked) else {
            return;
        };
        self.requests.landing = false;
        let tab = state_of(&line);
        if tab != self.requests.tab {
            self.requests.tab = tab;
            let filter = self.requests.filter.clone();
            filter.update(cx, |state, cx| state.set_value("", window, cx));
        }
        let filter = self.requests.filter.read(cx).value();
        let find = |filter: &str| {
            let rows = self.forges.book.list(tab, filter, clock()).rows;
            rows.iter().position(|one| one.id == line.id)
        };
        // 过滤掉了的：清掉过滤框，不然看到的是另一个
        let at = find(&filter).or_else(|| {
            let filter = self.requests.filter.clone();
            filter.update(cx, |state, cx| state.set_value("", window, cx));
            find("")
        });
        if let Some(at) = at {
            let near = ScrollStrategy::Nearest;
            self.requests.scroll.scroll_to_item(at, near);
        }
    }

    /// 详情看着哪一个（没有的是离开了这一页）：先问它的检查，读它改了哪些文件。
    fn look_at_request(&mut self, line: Option<&RequestLine>, cx: &mut Context<Self>) {
        let head = line.map_or(String::new(), |line| line.head.clone());
        if self.forges.detail != head {
            self.forges.detail = head;
            self.watch_checks(cx);
        }
        let Some(line) = line else {
            return;
        };
        let key = format!("{}:{}:{}:{:?}", line.id, line.head, line.target, line.kind);
        let files = &self.requests.files;
        let ticks = if files.missing { self.forges.ticks } else { 0 };
        let round = (self.forge_conn(cx).is_some(), ticks);
        if files.key != key {
            self.requests.detail_scroll.set_offset(Point::default());
            self.requests.files = Files {
                key,
                ..Files::default()
            };
        } else if files.round == round {
            return;
        }
        self.requests.files.round = round;
        self.read_request_files(line, cx);
    }

    fn read_request_files(&mut self, line: &RequestLine, cx: &mut Context<Self>) {
        let (Some(conn), Some(channel)) = (self.forge_conn(cx), self.channel.clone()) else {
            if self.requests.files.items.is_none() {
                self.requests.files.error = tr("主机未连接").into();
            }
            return;
        };
        let (ask, head) = (self.range_ask(line), line.head.clone());
        self.requests.files.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let read = async {
                let base = conn.forge_range(&ask).await?.base;
                let ends = DiffAsk {
                    from: Some(RepoEnd::Commit(base)),
                    ..DiffAsk::new(&ask.repo, RepoEnd::Commit(head))
                };
                channel.repo_diff_files(&ends).await
            };
            let got = read.await;
            this.update(cx, |this, cx| {
                let ticks = this.forges.ticks;
                let files = &mut this.requests.files;
                match got {
                    Ok(items) => {
                        files.items = Some(Rc::new(items));
                        (files.error, files.missing) = (String::new(), false);
                    }
                    Err(err) => {
                        files.missing = missing(&err);
                        files.items = None;
                        files.error = format!("{err:#}");
                        files.round.1 = if files.missing { ticks } else { 0 };
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 读不到时的按钮。
    fn fix_requests(&mut self, fix: ForgeFix, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spot) = self.forge_spot().cloned() else {
            return;
        };
        let key = fr_ui::machines::machine_of(&self.entry).to_string();
        match fix {
            ForgeFix::None => {}
            ForgeFix::Retry => self.refresh_requests(cx),
            ForgeFix::Plugins => {
                // 有插件的：没启用、没连上；没有的去插件库
                let place = match spot.page {
                    true => PluginPlace::Installed,
                    false => PluginPlace::Store,
                };
                window.defer(cx, move |window, cx| {
                    hooks::plugin_place(&key, place, window, cx)
                });
            }
            ForgeFix::Pick | ForgeFix::Token => {
                let which = match fix {
                    ForgeFix::Pick => Which::Ask,
                    _ => Which::Edit,
                };
                self.open_site(which, &spot.host, window, cx, |_, _, _, _| {});
            }
        }
    }

    /// 设一个主机名是哪种平台、令牌；设好了重读，`then` 是接着做的（设成了哪种）。
    pub(super) fn open_site(
        &mut self,
        which: Which,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, forge_site::Settled, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let key = fr_ui::machines::machine_of(&self.entry).to_string();
        let (app, view) = (self.app.clone(), cx.entity().downgrade());
        let host = host.to_string();
        // 开对话框时要读仓库页外面的东西，等这一页改完
        window.defer(cx, move |window, cx| {
            forge_site::open(
                &app,
                &key,
                which,
                &host,
                window,
                cx,
                move |settled, window, cx| {
                    view.update(cx, |this, cx| {
                        this.sync_forges(cx);
                        this.refresh_requests(cx);
                        then(this, settled, window, cx);
                    })
                    .ok();
                },
            );
        });
    }

    fn request_menu(&self, line: &RequestLine, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let line = line.clone();
        let far = format!(
            "{}/{}",
            self.forge_spot().map_or("", |spot| spot.remote.as_str()),
            line.source
        );
        let local = self.refs.branches.iter().any(|one| one.name == line.source);
        let known = local || self.refs.remotes.iter().any(|one| one.name == far);
        let switch = switchable(&line);
        let tree = switch
            && known
            && self.has_worktrees_item()
            && self.tree_holding(&line.source).is_none();
        Box::new(move |menu, _, _| {
            let item = |label: String,
                        run: fn(
                &mut RepoView,
                &RequestLine,
                &str,
                &mut Window,
                &mut Context<RepoView>,
            )| {
                let (view, line, far) = (view.clone(), line.clone(), far.clone());
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| run(this, &line, &far, window, cx))
                        .ok();
                })
            };
            let mut menu = menu.item(item(
                tr("查看改动").into(),
                |this, line, _, window, cx| this.compare_request(line.clone(), None, window, cx),
            ));
            if switch {
                let name = line.source.as_str();
                menu = menu.item(item(
                    tf!("切换到 {name}", name),
                    |this, line, _, window, cx| this.switch_to_request(line, window, cx),
                ));
            }
            if tree {
                menu = menu.item(match local {
                    true => item(
                        tr("在新工作树中检出…").into(),
                        |this, line, _, window, cx| {
                            this.new_worktree_dialog(Some(line.source.clone()), None, window, cx)
                        },
                    ),
                    // 本地没有的，照远程上的新建一个
                    false => item(
                        tr("在新工作树中检出…").into(),
                        |this, line, far, window, cx| {
                            let from = Some((line.source.clone(), far.to_string()));
                            this.new_worktree_dialog(None, from, window, cx)
                        },
                    ),
                });
            }
            let (url, copy) = (line.url.clone(), line.url.clone());
            menu.separator()
                .item(
                    PopupMenuItem::new(tr("在网页上查看"))
                        .disabled(url.is_empty())
                        .on_click(move |_, window, cx| open_url(&url, window, cx)),
                )
                .item(
                    PopupMenuItem::new(tr("复制链接"))
                        .disabled(copy.is_empty())
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        }),
                )
        })
    }

    // ---- 页面 ----

    pub(super) fn render_requests(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.requests.landing {
            self.land_request(window, cx);
        }
        let muted = cx.theme().muted_foreground;
        let Some(spot) = self.forge_spot().cloned() else {
            self.forget_request(window, cx);
            let known = self.forges.known();
            return h_flex()
                .size_full()
                .justify_center()
                .text_size(ui::text_px(14.))
                .text_color(muted)
                .child(match known {
                    true => tr("远程地址不属于托管平台"),
                    false => tr("正在读取…"),
                })
                .into_any_element();
        };
        if self.requests.called != spot.request {
            self.requests.called = spot.request.clone();
            let text = tf!("过滤{request}…", request = spot.request.as_str());
            let filter = self.requests.filter.clone();
            filter.update(cx, |state, cx| state.set_placeholder(text, window, cx));
        }
        let tab = self.requests.tab;
        let filter = self.requests.filter.read(cx).value();
        let filtered = !filter.trim().is_empty();
        let list = self.forges.book.list(tab, &filter, clock());
        // 没选的先看当前分支的那一个
        let picked = (list.rows.iter()).find(|one| one.id == self.requests.picked);
        let line = (picked.cloned())
            .or_else(|| self.left_request(&list.rows).filter(|_| !filtered))
            .or_else(|| {
                let current = list.rows.iter().find(|one| one.current);
                current.or(list.rows.first()).cloned()
            });
        self.requests.shown = (tab, line.as_ref().map_or_default(|line| line.id.clone()));
        let main = f32::from(self.viewport.width) - self.sizes(cx).sidebar;
        let page = v_flex().size_full().child(self.requests_bar(
            &spot,
            tab,
            list.busy,
            main < NARROW_BELOW,
            cx,
        ));
        let blank = list.notice.as_ref().is_some_and(|notice| !notice.banner);
        let none = tab == State::Open
            && !filtered
            && list.rows.is_empty()
            && !list.loading
            && line.is_none();
        if blank || none {
            self.forget_request(window, cx);
        }
        if let (true, Some(notice)) = (blank, &list.notice) {
            return page
                .child(self.requests_blocked(notice, &spot, cx))
                .into_any_element();
        }
        let page =
            page.children((list.notice.as_ref()).map(|notice| self.requests_banner(notice, cx)));
        if none {
            let label = tf!("创建{request}…", request = spot.request.as_str());
            let create = Button::new("requests-create-first")
                .secondary()
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| this.create_request("", window, cx)));
            let icon = Icon::new(IconName::GitPullRequest);
            return page
                .child(hero(icon, list.empty, String::new(), vec![create], cx))
                .into_any_element();
        }
        let table = self.request_list(line.as_ref(), list, cx);
        let detail = line.map(|line| {
            let view = cx.entity().downgrade();
            let seen = line.clone();
            // 换了一个：画完再去问，正在画的这一页改不得
            window.defer(cx, move |_, cx| {
                view.update(cx, |this, cx| {
                    if this.mode == Mode::Requests {
                        this.look_at_request(Some(&seen), cx)
                    }
                })
                .ok();
            });
            self.request_detail(&spot, &line, cx)
        });
        if detail.is_none() {
            self.forget_request(window, cx);
        }
        page.child(lay::panes(
            table,
            detail.unwrap_or_else(|| div().into_any_element()),
            main,
            cx,
        ))
        .into_any_element()
    }

    /// 正看着的刚合并、关闭，这一栏（`rows`）里没有它了：详情留着，选了别的才换。
    fn left_request(&self, rows: &[RequestLine]) -> Option<RequestLine> {
        let (tab, id) = &self.requests.shown;
        let picked = &self.requests.picked;
        let left = *tab == self.requests.tab
            && !id.is_empty()
            && (picked.is_empty() || picked == id)
            && rows.iter().all(|one| one.id != *id);
        left.then(|| self.forges.book.request(id)).flatten()
    }

    /// 没有详情可看了：不再先问它的检查。
    pub(super) fn forget_request(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.forges.detail.is_empty() {
            return;
        }
        let view = cx.entity().downgrade();
        window.defer(cx, move |_, cx| {
            view.update(cx, |this, cx| this.look_at_request(None, cx))
                .ok();
        });
    }

    fn requests_bar(
        &self,
        spot: &ForgeSpot,
        tab: State,
        busy: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let count = self.forges.book.count();
        let tabs = State::ALL.map(|one| {
            let label = match one {
                State::Open => format!("{} {count}", tab_name(one)),
                _ => tab_name(one).to_string(),
            };
            let on = one == tab;
            ui::seg(one.id(), label.trim_end().to_string(), on, cx)
                .when(!on, |seg| {
                    seg.on_click(cx.listener(move |this, _, _, cx| this.show_request_tab(one, cx)))
                })
                .test_support()
        });
        let others: Vec<(String, String)> = (self.forges.book.spots().iter())
            .map(|one| (one.remote.clone(), one.shown.clone()))
            .collect();
        let shown = spot.shown.clone();
        let place = match others.len() > 1 {
            false => ui::clipped("requests-remote", shown)
                .flex_1()
                .px(px(6.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .into_any_element(),
            // 有几个能看的：点开换一个
            true => {
                let (view, now) = (cx.entity().downgrade(), spot.remote.clone());
                let pick = Button::new("requests-remote")
                    .ghost()
                    .small()
                    .max_w_full()
                    .px(px(6.))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(4.))
                            .text_size(ui::text_px(12.))
                            .text_color(muted)
                            .hover(|s| s.text_color(fg))
                            .child(div().min_w_0().truncate().child(shown.clone()))
                            .child(Icon::new(IconName::ChevronDown).size(px(12.)).flex_none()),
                    )
                    .tooltip(shown)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (remote, shown) in &others {
                            let (view, to) = (view.clone(), remote.clone());
                            let label = format!("{remote}  ·  {shown}");
                            menu = menu.item(
                                PopupMenuItem::new(label).checked(*remote == now).on_click(
                                    move |_, _, cx| {
                                        let to = to.clone();
                                        view.update(cx, |this, cx| this.pick_forge_remote(to, cx))
                                            .ok();
                                    },
                                ),
                            );
                        }
                        menu
                    });
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().flex().max_w_full().child(pick))
                    .into_any_element()
            }
        };
        let off = busy || self.forge_conn(cx).is_none();
        let filter = ui::search_field(&self.requests.filter, cx);
        lay::top()
            .child(ui::segs(cx).children(tabs))
            .child(match narrow {
                true => filter.flex_1().min_w(px(100.)),
                false => filter.w(px(220.)).flex_none(),
            })
            .when(!narrow, |bar| bar.child(place))
            .child(turning(
                "requests-refresh",
                busy,
                off,
                (28., 15.),
                cx,
                cx.listener(|this, _, _, cx| this.refresh_requests(cx)),
            ))
            .child(
                lay::create("requests-create", tr("创建…")).on_click(
                    cx.listener(|this, _, window, cx| this.create_request("", window, cx)),
                ),
            )
    }

    /// 读不到、但有上次的：上面一条。
    fn requests_banner(&self, notice: &ForgeNotice, cx: &mut Context<Self>) -> Div {
        let icon = notice_icon(&notice.icon)
            .size(px(14.))
            .text_color(cx.theme().warning);
        let fix = notice.fix;
        ui::banner(
            "requests-notice",
            icon,
            notice.title.clone(),
            notice.text.clone(),
            cx,
        )
        .mb(px(8.))
        .ml(px(18.))
        .mr(px(12.))
        .when(!notice.button.is_empty(), |banner| {
            banner.child(
                Button::new("requests-fix")
                    .secondary()
                    .flex_none()
                    .h(px(28.))
                    .label(notice.button.clone())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.fix_requests(fix, window, cx)),
                    ),
            )
        })
    }

    /// 读不到，也没有上次的。
    fn requests_blocked(
        &self,
        notice: &ForgeNotice,
        spot: &ForgeSpot,
        cx: &mut Context<Self>,
    ) -> Div {
        let (fix, web) = (notice.fix, spot.web.clone());
        let mut buttons = Vec::new();
        if !notice.button.is_empty() {
            let go = Button::new("requests-fix")
                .primary()
                .label(notice.button.clone())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.fix_requests(fix, window, cx)),
                );
            buttons.push(go);
        }
        if fix != ForgeFix::Pick {
            let open = Button::new("requests-web")
                .secondary()
                .label(tr("在浏览器中打开"))
                .on_click(move |_, window, cx| open_url(&web, window, cx));
            buttons.push(open);
        }
        let icon = notice_icon(&notice.icon);
        hero(icon, notice.title.clone(), notice.text.clone(), buttons, cx)
    }

    fn request_list(
        &self,
        line: Option<&RequestLine>,
        list: fr_front::forge::ForgeList,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let table = v_flex().size_full().track_focus(&self.requests.focus);
        let more = list.more;
        if list.loading || list.rows.is_empty() {
            let text = match list.loading {
                true => tr("正在读取…").to_string(),
                false => list.empty,
            };
            let next = more.then(|| self.more_row(list.paging, cx));
            return table.child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(text)
                    .children(next),
            );
        }
        let picked = line.map_or(String::new(), |line| line.id.clone());
        let ids: Rc<Vec<String>> = Rc::new(list.rows.iter().map(|one| one.id.clone()).collect());
        let at = ids.iter().position(|id| *id == picked);
        let count = ids.len() + usize::from(more);
        let (rows, paging) = (Rc::new(list.rows), list.paging);
        table
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let next = match (event.keystroke.key.as_str(), at) {
                    ("down", at) => at.map_or(0, |at| at + 1),
                    ("up", Some(at)) if at > 0 => at - 1,
                    _ => return,
                };
                let Some(id) = ids.get(next) else {
                    return;
                };
                cx.stop_propagation();
                this.pick_request(id, cx);
                let near = ScrollStrategy::Nearest;
                this.requests.scroll.scroll_to_item(next, near);
            }))
            .child(
                uniform_list(
                    "request-rows",
                    count,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .map(|ix| match rows.get(ix) {
                                Some(one) => this.request_row(ix, one, one.id == picked, cx),
                                None => this.more_row(paging, cx),
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.requests.scroll)
                .flex_1()
                .min_h_0(),
            )
    }

    fn more_row(&self, paging: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let row = h_flex()
            .h(px(lay::ROW))
            .w_full()
            .justify_center()
            .gap(px(8.))
            .text_size(ui::text_px(12.5))
            .text_color(muted);
        match paging {
            true => row
                .child(fr_ui::marks::sticks(13.))
                .child(tr("正在读取…"))
                .into_any_element(),
            false => row
                .child(
                    Button::new("requests-more")
                        .secondary()
                        .small()
                        .label(tr("加载更多"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.forges.book.more(this.requests.tab);
                            this.forges_moved(cx);
                        })),
                )
                .into_any_element(),
        }
    }

    fn request_row(
        &self,
        ix: usize,
        one: &RequestLine,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let draft = one.kind == RequestKind::Draft;
        let small: Vec<&str> = [if draft { one.state.as_str() } else { "" }]
            .into_iter()
            .chain([one.id.as_str(), &one.author, &one.source])
            .filter(|part| !part.is_empty())
            .collect();
        // 右边一格：打开着的写检查，别的写状态
        let cell = lay::cell(look);
        let cell = match (is_open(one), one.checks) {
            (false, _) => cell.child(one.state.clone()),
            (true, CheckKind::None) => cell,
            (true, CheckKind::Running) => cell.child(fr_ui::marks::sticks(15.)),
            (true, CheckKind::Fail) => cell.text_color(look.danger).child(one.checked.clone()),
            (true, _) => cell.child(one.checked.clone()),
        };
        let (id, pick) = (one.id.clone(), one.id.clone());
        let row = lay::row(("request", ix), on, look)
            .aria_label(one.id.clone())
            .test_support()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.requests.focus.focus(window, cx);
                this.pick_request(&id, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.pick_request(&pick, cx)),
            )
            .child(lay::words(
                ("request-title", ix),
                one.title.clone(),
                small.join(" · "),
                look,
            ))
            .child(cell);
        lay::slot(row.context_menu(self.request_menu(one, cx)))
    }

    // ---- 详情 ----

    fn request_detail(
        &self,
        spot: &ForgeSpot,
        line: &RequestLine,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let way = format!("{} → {}", line.source, line.target);
        let meta = lay::meta(look)
            .child(line.state.clone())
            .child(line.id.clone())
            .when(!line.author.is_empty(), |meta| {
                meta.child(line.author.clone())
            })
            .child(fr_ui::clock::of(&self.machine(), cx).beside(
                format_time(line.updated as i64 / 1000).to_string(),
                line.updated as i64 / 1000,
            ))
            .child(
                div()
                    .min_w_0()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .child(way),
            );
        let (to, diff) = (line.clone(), line.clone());
        let soft = |id: &'static str, label: &'static str| {
            ui::note_button(Button::new(id).secondary(), label)
        };
        let acts = lay::acts()
            .when(switchable(line), |row| {
                row.child(soft("request-switch", tr("切换到此分支")).on_click(
                    cx.listener(move |this, _, window, cx| this.switch_to_request(&to, window, cx)),
                ))
            })
            .child(
                soft("request-compare", tr("查看改动")).on_click(cx.listener(
                    move |this, _, window, cx| this.compare_request(diff.clone(), None, window, cx),
                )),
            )
            .child(lay::more("request-more").dropdown_menu(self.request_menu(line, cx)));
        let got = self.forges.book.card(&line.head, &line.id);
        let checks = spot.checks.then(|| {
            let head = lay::head(tr("检查"), Some(got.checks.count.clone()), look)
                .child(div().flex_1())
                .child(self.checks_refresh(&got, (24., 13.), cx));
            let rows = match got.checks.items.is_empty() {
                true => lay::nt(no_checks(&got), look).into_any_element(),
                // 每行里面留了 8，字和标题对齐
                false => (self.check_rows(&got.checks.items, cx))
                    .mx(px(-8.))
                    .w_auto()
                    .into_any_element(),
            };
            v_flex().flex_none().child(head).child(rows)
        });
        let said = (!line.review.is_empty()).then(|| {
            v_flex()
                .flex_none()
                .child(lay::head(tr("评审"), None, look))
                .child(h_flex().child(review(&line.review, &line.review_tone, cx)))
        });
        lay::info("request-detail")
            .test_support()
            .track_scroll(&self.requests.detail_scroll)
            .child(lay::title("request-name", line.title.clone()))
            .child(meta)
            .child(acts)
            .children(checks)
            .children(said)
            .child(self.request_changes(line, look, cx))
            .into_any_element()
    }

    /// 详情里的「改动」：改了哪些文件，点一个去比较。
    fn request_changes(&self, line: &RequestLine, look: Look, cx: &mut Context<Self>) -> Div {
        let key = format!("{}:{}:{}:{:?}", line.id, line.head, line.target, line.kind);
        // 换了一个、还没去读：不拿上一个的来画
        let blank = Files::default();
        let files = match self.requests.files.key == key {
            true => &self.requests.files,
            false => &blank,
        };
        let part = v_flex().flex_none();
        if let Some(items) = &files.items {
            let sum = |of: fn(&ChangedFile) -> Option<u32>| -> usize {
                items.iter().filter_map(of).map(|n| n as usize).sum()
            };
            let head = lay::head(tr("改动"), Some(items.len().to_string()), look)
                .child(ui::plus_minus(sum(|one| one.added), sum(|one| one.removed), cx).ml(px(6.)));
            let rows: Vec<AnyElement> = (items.iter().take(FILES_MAX).enumerate())
                .map(|(ix, one)| self.request_file(ix, one, line, look, cx))
                .collect();
            let rest = items.len().saturating_sub(FILES_MAX);
            return part
                .child(head)
                .child(v_flex().mx(px(-12.)).children(rows))
                .when(rest > 0, |part| {
                    part.child(lay::nt(tf!("另有 {n} 个", n = rest), look).mt(px(6.)))
                });
        }
        let to = line.clone();
        let text = match files.error.is_empty() {
            true => tr("正在读取…").to_string(),
            false => files.error.clone(),
        };
        let fetching = self.op.as_ref().is_some_and(|op| op.as_ref() == tr("获取"));
        let button = match (files.missing, files.error.is_empty()) {
            (true, _) => Some(
                Button::new("request-fetch")
                    .label(tr("获取"))
                    .loading(fetching)
                    .disabled(self.op.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let again = to.clone();
                        this.fetch_request(&to, window, cx, move |this, _, cx| {
                            this.read_request_files(&again, cx)
                        })
                    })),
            ),
            (false, false) => Some(Button::new("request-again").label(tr("重试")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.requests.files.error.clear();
                    this.read_request_files(&to, cx);
                    cx.notify();
                }),
            )),
            (false, true) => None,
        };
        part.child(lay::head(tr("改动"), None, look))
            .child(lay::nt(text, look))
            .children(button.map(|button| {
                h_flex()
                    .mt(px(8.))
                    .child(button.secondary().small().h(px(26.)))
            }))
    }

    fn request_file(
        &self,
        ix: usize,
        file: &ChangedFile,
        line: &RequestLine,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let full = match &file.old_path {
            Some(old) => format!("{old} → {}", file.path),
            None => file.path.clone(),
        };
        let count = |n: Option<u32>| n.unwrap_or_default() as usize;
        let (path, line) = (file.path.clone(), line.clone());
        small_row(("request-file", ix), 0, false, look)
            .aria_label(file.path.clone())
            .test_support()
            .child(
                file_tree::file_name(("request-file-name", ix), &file.path, full, false, cx)
                    .flex_1(),
            )
            .child(ui::plus_minus(count(file.added), count(file.removed), cx))
            .child(file_tree::kind_mark(
                file.status.letter().to_string(),
                file.status == Status::Unmerged,
                cx,
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.compare_request(line.clone(), Some(path.clone()), window, cx)
            }))
            .into_any_element()
    }
}
