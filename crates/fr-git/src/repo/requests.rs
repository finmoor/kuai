//! 「合并请求」页（同网页 `GitRequests.tsx` 的 `RequestsPane`）：打开、已合并、已关闭三栏，点一个在下面看它的
//! 检查和改动。读到的在 [`super::forges`]。

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use fr_core::diff::Status;
use fr_core::forge::State;
use fr_core::i18n::{Lang, lang, tr};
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
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::forges::{
    check_icon, commit_code, is_open, missing, no_checks, nothing, open_url, request_icon, review,
    state_of, tag, turning,
};
use super::history::format_time;
use super::menus::MenuFn;
use super::sidebar::SideItem;
use super::{Mode, RepoView};

/// 一行多高：标题一行，「编号 · 来源 → 目标」一行。
const ROW: f32 = 46.;
/// 下面的详情多高。
const DETAIL: f32 = 292.;
/// 窗口窄过它：不画作者一列和远程的名字（同网页）。
const NARROW_BELOW: f32 = 1000.;
/// 用键盘一路往下翻时不逐个去读改动。
const SETTLE: Duration = Duration::from_millis(120);

/// 详情右边看的是什么。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Checks,
    Files,
}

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
    part: Part,
    files: Files,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    file_scroll: UniformListScrollHandle,
    check_scroll: ScrollHandle,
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
            part: Part::Checks,
            files: Files::default(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            file_scroll: UniformListScrollHandle::new(),
            check_scroll: ScrollHandle::new(),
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

/// 分段按钮外面那一圈。
fn segments(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .p(px(2.))
        .rounded(px(8.))
        .bg(cx.theme().list_hover)
}

/// 其中一格。
fn segment(id: impl Into<ElementId>, label: String, on: bool, cx: &App) -> Stateful<Div> {
    let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
    let (lift, border) = (ui::tones(cx).lift, cx.theme().border);
    div()
        .id(id)
        .h(px(24.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .whitespace_nowrap()
        .text_size(ui::text_px(13.))
        .text_color(if on { fg } else { muted })
        .border_color(if on { border } else { transparent_black() })
        .when(on, |seg| seg.bg(lift))
        .when(!on, |seg| seg.cursor_pointer().hover(|s| s.text_color(fg)))
        .child(label)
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
        .child(icon.size(px(34.)).text_color(muted))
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

/// 详情左边的一行：名称、值。
fn fact(name: &'static str, value: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .min_h(px(24.))
        .gap(px(8.))
        .text_size(ui::text_px(12.5))
        .child(
            div()
                .flex_none()
                .w(px(48.))
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(value)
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

    /// 下面的详情看着哪一个（没有的是离开了这一页）：先问它的检查，读它改了哪些文件。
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
            let top = ScrollStrategy::Top;
            self.requests.file_scroll.scroll_to_item(0, top);
            self.requests.check_scroll.set_offset(Point::default());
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
        let narrow = window.viewport_size().width.as_f32() <= NARROW_BELOW;
        let page = v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(self.requests_bar(&spot, tab, list.busy, narrow, cx));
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
                .outline()
                .icon(ui::icon(IconName::Plus))
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| this.create_request("", window, cx)));
            let icon = Icon::new(IconName::GitPullRequest);
            return page
                .child(hero(icon, list.empty, String::new(), vec![create], cx))
                .into_any_element();
        }
        let table = self.requests_table(&spot, line.as_ref(), list, narrow, cx);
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
        page.child(table).children(detail).into_any_element()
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
        let (border, muted, fg) = (theme.border, theme.muted_foreground, theme.foreground);
        let count = self.forges.book.count();
        let tabs = State::ALL.map(|one| {
            let label = match one {
                State::Open => format!("{} {count}", tab_name(one)),
                _ => tab_name(one).to_string(),
            };
            segment(one.id(), label.trim_end().to_string(), one == tab, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.show_request_tab(one, cx)))
                .test_support()
        });
        let others: Vec<(String, String)> = (self.forges.book.spots().iter())
            .map(|one| (one.remote.clone(), one.shown.clone()))
            .collect();
        let shown = spot.shown.clone();
        let place = match others.len() > 1 {
            false => ui::clipped("requests-remote", shown)
                .flex_1()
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
        let filter = ui::filter_field(&self.requests.filter, cx).h(px(28.));
        h_flex()
            .flex_none()
            .h(px(44.))
            .pl(px(18.))
            .pr(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(spot.heading.clone()),
            )
            .child(segments(cx).children(tabs))
            .when(!narrow, |bar| bar.child(place))
            .child(match narrow {
                true => filter.flex_1().min_w(px(100.)),
                false => filter.w(px(220.)).flex_none(),
            })
            .child(turning(
                "requests-refresh",
                busy,
                off,
                (28., 14.),
                cx,
                cx.listener(|this, _, _, cx| this.refresh_requests(cx)),
            ))
            .child(
                Button::new("requests-create")
                    .ghost()
                    .small()
                    .flex_none()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("创建…"))
                    .on_click(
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
        .mt(px(8.))
        .mb(px(4.))
        .ml(px(18.))
        .mr(px(12.))
        .when(!notice.button.is_empty(), |banner| {
            banner.child(
                Button::new("requests-fix")
                    .outline()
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
                .outline()
                .label(tr("在浏览器中打开"))
                .on_click(move |_, window, cx| open_url(&web, window, cx));
            buttons.push(open);
        }
        let icon = notice_icon(&notice.icon);
        hero(icon, notice.title.clone(), notice.text.clone(), buttons, cx)
    }

    fn requests_table(
        &self,
        spot: &ForgeSpot,
        line: Option<&RequestLine>,
        list: fr_front::forge::ForgeList,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let head = |label: SharedString| {
            div()
                .text_size(ui::text_px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .whitespace_nowrap()
                .child(label)
        };
        let cols = Cols {
            author: !narrow,
            checks: spot.checks,
            english: lang() == Lang::En,
        };
        let header = h_flex()
            .flex_none()
            .h(px(28.))
            .pl(px(18.))
            .pr(px(14.))
            .gap(px(12.))
            .border_b_1()
            .border_color(border)
            .child(head(spot.heading.clone().into()).flex_1().min_w_0())
            .when(cols.author, |row| {
                row.child(cols.author().child(head(tr("作者").into())))
            })
            .when(cols.checks, |row| {
                row.child(cols.checks().child(head(tr("检查").into())))
            })
            .child(cols.review().child(head(tr("评审").into())))
            .child(cols.updated().child(head(tr("更新时间").into())));
        let table = v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .track_focus(&self.requests.focus);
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
                    .text_size(ui::text_px(14.))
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
                                Some(one) => this.request_row(ix, one, one.id == picked, cols, cx),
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
            .h(px(ROW))
            .w_full()
            .justify_center()
            .gap(px(8.))
            .text_size(ui::text_px(12.5))
            .text_color(muted);
        match paging {
            true => row
                .child(Spinner::new().with_size(px(12.)))
                .child(tr("正在读取…"))
                .into_any_element(),
            false => row
                .child(
                    Button::new("requests-more")
                        .outline()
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
        cols: Cols,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, hover, active) = (
            theme.border,
            theme.muted_foreground,
            theme.list_hover,
            theme.list_active,
        );
        let way = format!("{} · {} → {}", one.id, one.source, one.target);
        let name = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(request_icon(one.kind, 15., cx))
                    .child(
                        ui::clipped(("request-title", ix), one.title.clone())
                            .flex_shrink(1.)
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .when(one.kind == RequestKind::Draft, |row| {
                        row.child(tag(&one.state, 16., 10.5, active, muted))
                    })
                    .when(one.current, |row| {
                        row.child(tag(tr("当前分支"), 16., 10.5, active, muted))
                    }),
            )
            .child(
                ui::clipped(("request-way", ix), way)
                    .pl(px(21.))
                    .mt(px(1.))
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .text_color(muted),
            );
        let small = |cell: Div| {
            cell.min_w_0()
                .gap(px(6.))
                .whitespace_nowrap()
                .text_size(ui::text_px(12.5))
        };
        let checks = match one.checks {
            CheckKind::None => small(cols.checks()).text_color(muted).child("—"),
            kind => small(cols.checks())
                .children(check_icon(kind, 14., cx))
                .child(div().min_w_0().truncate().child(one.checked.clone())),
        };
        let (id, pick) = (one.id.clone(), one.id.clone());
        let row = h_flex()
            .id(("request", ix))
            .aria_label(one.id.clone())
            .test_support()
            .w_full()
            .h(px(ROW))
            .pl(px(18.))
            .pr(px(14.))
            .gap(px(12.))
            .border_b_1()
            .border_color(border.opacity(0.5))
            .cursor_pointer()
            .text_size(ui::text_px(14.))
            .when(on, |row| row.bg(active))
            .when(!on, |row| row.hover(|s| s.bg(hover)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.requests.focus.focus(window, cx);
                this.pick_request(&id, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.pick_request(&pick, cx)),
            )
            .child(name)
            .when(cols.author, |row| {
                row.child(
                    small(cols.author())
                        .child(ui::avatar(&one.author, 18., cx))
                        .child(
                            ui::clipped(("request-author", ix), one.author.clone()).flex_shrink(1.),
                        ),
                )
            })
            .when(cols.checks, |row| row.child(checks))
            .child(small(cols.review()).child(review(&one.review, &one.review_tone, cx)))
            .child(
                small(cols.updated())
                    .text_color(muted)
                    .child(format_time(one.updated as i64 / 1000)),
            );
        row.context_menu(self.request_menu(one, cx))
            .into_any_element()
    }

    // ---- 详情 ----

    fn request_detail(
        &self,
        spot: &ForgeSpot,
        line: &RequestLine,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let value = |id: &'static str, text: &str| {
            ui::clipped(id, text.to_string())
                .flex_1()
                .font_family(fr_ui::fonts::mono())
        };
        let state = h_flex()
            .gap(px(6.))
            .child(request_icon(line.kind, 14., cx))
            .child(line.state.clone());
        let (to, url) = (line.clone(), line.url.clone());
        let buttons = h_flex()
            .flex_wrap()
            .gap(px(8.))
            .mt(px(10.))
            .when(switchable(line), |row| {
                row.child(
                    Button::new("request-switch")
                        .outline()
                        .small()
                        .label(tr("切换到此分支"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_to_request(&to, window, cx)
                        })),
                )
            })
            .when(!url.is_empty(), |row| {
                row.child(
                    Button::new("request-web")
                        .outline()
                        .small()
                        .icon(ui::icon_small(IconName::ExternalLink))
                        .label(tr("在网页上查看"))
                        .on_click(move |_, window, cx| open_url(&url, window, cx)),
                )
            });
        let facts = v_flex()
            .mt(px(8.))
            .child(fact(tr("编号"), value("request-id", &line.id), cx))
            .child(fact(tr("状态"), state, cx))
            .child(fact(tr("来源"), value("request-source", &line.source), cx))
            .child(fact(tr("目标"), value("request-target", &line.target), cx))
            .when(!line.review.is_empty(), |facts| {
                let said = review(&line.review, &line.review_tone, cx);
                facts.child(fact(tr("评审"), said, cx))
            });
        let info = v_flex()
            .id("request-info")
            .flex_none()
            .w(px(290.))
            .h_full()
            .px(px(12.))
            .py(px(6.))
            .overflow_y_scroll()
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(10.))
                    .child(ui::avatar(&line.author, 30., cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                ui::clipped("request-by", line.author.clone())
                                    .text_size(ui::text_px(14.))
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(
                                div()
                                    .text_size(ui::text_px(12.))
                                    .text_color(muted)
                                    .child(format_time(line.updated as i64 / 1000)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .my(px(10.))
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_normal()
                    .child(line.title.clone()),
            )
            .child(div().flex_none().h(px(1.)).bg(border))
            .child(facts)
            .child(buttons);
        h_flex()
            .id("request-detail")
            .test_support()
            .flex_none()
            .h(px(DETAIL))
            .items_stretch()
            .gap(px(8.))
            .pt(px(8.))
            .pr(px(12.))
            .pb(px(12.))
            .pl(px(6.))
            .border_t_1()
            .border_color(border)
            .child(info)
            .child(self.request_parts(spot, line, cx))
            .into_any_element()
    }

    /// 详情右边：检查、改动。
    fn request_parts(&self, spot: &ForgeSpot, line: &RequestLine, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (border, muted, green, red) = (
            theme.border,
            theme.muted_foreground,
            theme.success,
            theme.danger,
        );
        let part = match spot.checks {
            true => self.requests.part,
            false => Part::Files,
        };
        let got = self.forges.book.card(&line.head, &line.id);
        let key = format!("{}:{}:{}:{:?}", line.id, line.head, line.target, line.kind);
        // 换了一个、还没去读：不拿上一个的来画
        let blank = Files::default();
        let files = match self.requests.files.key == key {
            true => &self.requests.files,
            false => &blank,
        };
        let count = files.items.as_ref().map(|items| items.len().to_string());
        let tab = |id: &'static str, label: &str, count: &str, one: Part| {
            segment(
                id,
                format!("{label} {count}").trim_end().into(),
                part == one,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.requests.part = one;
                cx.notify();
            }))
        };
        let tabs = segments(cx)
            .when(spot.checks, |tabs| {
                let tab = tab(
                    "request-checks",
                    tr("检查"),
                    &got.checks.count,
                    Part::Checks,
                );
                tabs.child(tab.test_support())
            })
            .child(
                tab(
                    "request-files",
                    tr("改动"),
                    count.as_deref().unwrap_or_default(),
                    Part::Files,
                )
                .test_support(),
            );
        let bar = h_flex()
            .flex_none()
            .h(px(42.))
            .gap(px(8.))
            .pl(px(10.))
            .pr(px(6.))
            .border_b_1()
            .border_color(border)
            .child(tabs)
            .child(div().flex_1());
        let bar = match (part, &files.items) {
            (Part::Checks, _) => bar
                .child(commit_code(&line.head, muted))
                .child(self.checks_refresh(&got, (28., 14.), cx)),
            (Part::Files, Some(items)) => {
                let sum = |of: fn(&ChangedFile) -> Option<u32>| -> u64 {
                    items.iter().filter_map(of).map(u64::from).sum()
                };
                let (added, removed) = (sum(|one| one.added), sum(|one| one.removed));
                let to = line.clone();
                let count = |text: String, color: Hsla| {
                    div()
                        .flex_none()
                        .font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.))
                        .text_color(color)
                        .child(text)
                };
                bar.child(count(format!("+{added}"), green))
                    .child(count(format!("−{removed}"), red))
                    .child(
                        ui::icon_button(
                            "request-compare",
                            IconName::GitCompare,
                            false,
                            (28., 14.),
                            cx,
                        )
                        .tooltip(|window, cx| ui::tip(tr("在「比较」中打开"), window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.compare_request(to.clone(), None, window, cx)
                        }))
                        .test_support(),
                    )
            }
            _ => bar,
        };
        let body = match (part, &files.items) {
            (Part::Checks, _) => {
                let rows = match got.checks.items.is_empty() {
                    true => nothing(no_checks(&got), muted),
                    false => self.check_rows(&got.checks.items, cx),
                };
                div()
                    .id("request-check-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.requests.check_scroll)
                    .p(px(6.))
                    .child(rows)
                    .into_any_element()
            }
            (Part::Files, Some(items)) => {
                let (items, line) = (items.clone(), line.clone());
                uniform_list(
                    "request-file-list",
                    items.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| Some(this.request_file(ix, items.get(ix)?, &line, cx)))
                            .collect()
                    }),
                )
                .track_scroll(&self.requests.file_scroll)
                .flex_1()
                .min_h_0()
                .p(px(6.))
                .into_any_element()
            }
            (Part::Files, None) => {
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
                    (false, false) => Some(
                        Button::new("request-again")
                            .label(tr("重试"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.requests.files.error.clear();
                                this.read_request_files(&to, cx);
                                cx.notify();
                            })),
                    ),
                    (false, true) => None,
                };
                div()
                    .flex_1()
                    .p(px(6.))
                    .child(
                        nothing(text, muted)
                            .children(button.map(|button| button.outline().small())),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .rounded(px(14.))
            .border_1()
            .border_color(border)
            .bg(ui::tones(cx).card)
            .child(bar)
            .child(body)
    }

    fn request_file(
        &self,
        ix: usize,
        file: &ChangedFile,
        line: &RequestLine,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let (letter, color) = match file.status {
            Status::Added => ("A", theme.success),
            Status::Deleted => ("D", theme.danger),
            Status::Renamed => ("R", theme.warning),
            Status::Copied => ("C", theme.warning),
            Status::TypeChanged => ("T", theme.warning),
            Status::Unmerged => ("U", theme.warning),
            Status::Modified => ("M", theme.warning),
        };
        let full: SharedString = match &file.old_path {
            Some(old) => format!("{old} → {}", file.path).into(),
            None => file.path.clone().into(),
        };
        let (path, line) = (file.path.clone(), line.clone());
        h_flex()
            .id(("request-file", ix))
            .aria_label(file.path.clone())
            .test_support()
            .w_full()
            .h(px(22.))
            .px(px(4.))
            .gap(px(8.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(ui::text_px(12.))
            .hover(|s| s.bg(hover))
            .child(
                div()
                    .flex_none()
                    .w(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color)
                    .child(letter),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .child(ui::one_line(file.path.clone())),
            )
            .children(file.added.map(|added| {
                let removed = file.removed.unwrap_or_default();
                div()
                    .flex_none()
                    .text_color(muted)
                    .child(format!("+{added} −{removed}"))
            }))
            .tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.compare_request(line.clone(), Some(path.clone()), window, cx)
            }))
            .into_any_element()
    }
}

/// 表格画哪几列、各多宽。
#[derive(Clone, Copy)]
struct Cols {
    author: bool,
    checks: bool,
    english: bool,
}

impl Cols {
    fn cell(width: f32) -> Div {
        h_flex().flex_none().w(px(width))
    }

    fn author(self) -> Div {
        Self::cell(84.)
    }

    fn checks(self) -> Div {
        Self::cell(if self.english { 88. } else { 74. })
    }

    fn review(self) -> Div {
        Self::cell(if self.english { 116. } else { 68. })
    }

    fn updated(self) -> Div {
        Self::cell(124.)
    }
}
