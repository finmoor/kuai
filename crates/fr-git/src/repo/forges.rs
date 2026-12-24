//! 合并请求和检查（同网页 `forge.ts`、`GitRequests.tsx`）：怎么配到分支和提交上、隔多久问、写什么由
//! [`ForgeBook`] 算，这里跟着仓库喂给它，该问的问主机，收到了交回去重画。顶栏分支名右边、左栏分支行尾、提交行上的
//! 小牌，点小牌弹出的卡片也在这里；「合并请求」页在 [`super::requests`]。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::forge::{RangeAsk, State};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, CAP_FORGES, ErrorCode};
use fr_core::repo::Remote;
use fr_core::tf;
use fr_core::write::{self, Write, WriteAsk};
use fr_front::forge::{
    CheckKind, CheckLine, ForgeBook, ForgeCard, ForgeMark, ForgeSpot, RequestKind, RequestLine,
    spots,
};
use fr_ui::forge_site::clock;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::base::{Align, POPUP_PRIORITY, Placement, Positioner};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::NotificationType;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::compare::End;
use super::{Mode, RepoView};

/// Git 页看得见时隔多久看一眼有没有该问的。
const BEAT: Duration = Duration::from_secs(10);

/// 弹着的卡片。
struct Card {
    /// 从哪处小牌点开的
    key: SharedString,
    /// 小牌在哪：卡片摆在它旁边
    at: Bounds<Pixels>,
    mark: ForgeMark,
    /// 没有合并请求时写哪个分支；空的照提交找
    branch: String,
}

pub(super) struct Forges {
    pub(super) book: ForgeBook,
    /// 配置里的远程，整份
    pub(super) remotes: Vec<(String, Remote)>,
    /// 引用、HEAD 的版本
    pub(super) version: String,
    /// 仓库刷新了几次
    pub(super) ticks: u64,
    /// 上次照着配小牌的引用、远程、平台
    matched: String,
    card: Option<Card>,
    /// 卡片的焦点（Esc 收起），收起后还给原来的
    focus: FocusHandle,
    back: Option<FocusHandle>,
    /// 这一帧各处小牌画在哪
    places: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    /// 详情看着哪个提交的检查；没开详情是空的
    pub(super) detail: String,
    /// 正看着的：卡片开着的先算它
    watched: String,
    /// 正在问从哪个提交比起
    range_task: Option<Task<()>>,
    _beat: Task<()>,
}

impl Forges {
    /// `picked`：上次选了看哪个远程的，没选过是空的。
    pub(super) fn new(repo: &str, picked: &str, cx: &mut Context<RepoView>) -> Self {
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let on = this.update(cx, |this, cx| this.pump_forges(cx));
                if on.is_err() {
                    break;
                }
            }
        });
        let mut book = ForgeBook::new(repo);
        book.pick(picked);
        Self {
            book,
            remotes: Vec::new(),
            version: String::new(),
            ticks: 0,
            matched: String::new(),
            card: None,
            focus: cx.focus_handle(),
            back: None,
            places: Rc::default(),
            detail: String::new(),
            watched: String::new(),
            range_task: None,
            _beat: beat,
        }
    }

    /// 不是仓库了：读到的都不算。
    pub(super) fn reset(&mut self, repo: &str) {
        self.book = ForgeBook::new(repo);
        self.remotes.clear();
        self.version.clear();
        self.matched.clear();
        self.card = None;
    }

    /// 配过一次了：没有托管平台的，说得出来。
    pub(super) fn known(&self) -> bool {
        !self.matched.is_empty()
    }

    /// 重新画之前：这一帧的小牌重新记。
    pub(super) fn begin_frame(&self) {
        self.places.borrow_mut().clear();
    }
}

/// 检查的图标；没有检查的没有。
pub(super) fn check_icon(kind: CheckKind, size: f32, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let (icon, color) = match kind {
        CheckKind::None => return None,
        CheckKind::Pass => (IconName::CircleCheck, theme.success),
        CheckKind::Fail => (IconName::CircleX, theme.danger),
        CheckKind::Skipped => (IconName::CircleMinus, ui::tones(cx).dim),
        CheckKind::Running => {
            return Some(
                Spinner::new()
                    .icon(IconName::LoaderCircle)
                    .with_size(px(size))
                    .color(theme.info)
                    .into_any_element(),
            );
        }
    };
    let icon = Icon::new(icon).size(px(size)).flex_none().text_color(color);
    Some(icon.into_any_element())
}

pub(super) fn request_icon(kind: RequestKind, size: f32, cx: &App) -> Icon {
    let theme = cx.theme();
    let (icon, color) = match kind {
        RequestKind::Open => (IconName::GitPullRequest, theme.green),
        RequestKind::Draft => (IconName::GitPullRequest, theme.muted_foreground),
        RequestKind::Merged => (IconName::GitMerge, theme.magenta),
        RequestKind::Closed => (IconName::GitPullRequestClosed, theme.danger),
    };
    Icon::new(icon).size(px(size)).flex_none().text_color(color)
}

/// 评审那几个字。
pub(super) fn review(text: &str, tone: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(ui::text_px(12.5))
        .text_color(match tone {
            "ok" => theme.success,
            "warn" => theme.warning,
            _ => theme.muted_foreground,
        })
        .child(text.to_string())
}

/// 打开着的（草稿也算）。
pub(super) fn is_open(line: &RequestLine) -> bool {
    matches!(line.kind, RequestKind::Open | RequestKind::Draft)
}

/// 提交行上的小牌占多宽：引用的牌子让出来。
pub(super) fn commit_mark_width(mark: &ForgeMark) -> f32 {
    match &mark.request {
        Some(request) => 44. + request.id.chars().count() as f32 * 7.,
        None => 26.,
    }
}

/// 没有检查可列时写的。
pub(super) fn no_checks(card: &ForgeCard) -> String {
    match (card.known, card.trouble.is_empty()) {
        (false, false) => card.trouble.clone(),
        (true, _) => tr("暂无检查").to_string(),
        (false, true) => tr("正在读取…").to_string(),
    }
}

pub(super) fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// 主机、平台说的原因；断开的是空的（重新连上再读）。
fn said(err: &anyhow::Error) -> String {
    match ApiError::code_of(err) {
        Some(_) => format!("{err:#}"),
        None => String::new(),
    }
}

impl RepoView {
    /// 仓库所在主机的连接：没连着、不认得托管平台的没有。
    pub(super) fn forge_conn(&self, cx: &App) -> Option<Arc<Connection>> {
        let key = fr_ui::machines::machine_of(&self.entry);
        (self.app.read(cx).live_conn(key)).filter(|conn| conn.can(CAP_FORGES))
    }

    /// 看的是哪个远程的。
    pub(super) fn forge_spot(&self) -> Option<&ForgeSpot> {
        self.forges.book.spot()
    }

    /// 引用、远程、指定的平台变了：小牌重新配，看看有没有该问的。
    pub(super) fn sync_forges(&mut self, cx: &mut Context<Self>) {
        if self.status.is_none() || self.forge_conn(cx).is_none() {
            return;
        }
        let machine = self.machine();
        let status = self.status.as_ref();
        let branch = status.and_then(|s| s.branch.as_deref());
        let upstream = status.and_then(|s| s.upstream.as_deref());
        let spots = spots(&self.forges.remotes, &machine);
        let seen = format!("{:?}", (&self.forges.version, branch, upstream, spots));
        if seen != self.forges.matched {
            self.forges.matched = seen;
            (self.forges.book).sync(
                &self.refs,
                &self.forges.remotes,
                upstream,
                &machine,
                clock().now,
            );
            // 换了平台的从头读：看着的那一栏也要读
            if self.mode == Mode::Requests {
                self.forges.book.show(self.requests.tab, clock().now);
            }
            cx.notify();
        }
        self.pump_forges(cx);
    }

    /// 该问的都问主机；切走了、不在这一页时等看得见了再问。
    pub(super) fn pump_forges(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.on_files() {
            return;
        }
        let Some(conn) = self.forge_conn(cx) else {
            return;
        };
        let asks = self.forges.book.asks(clock().now);
        if asks.is_empty() {
            return;
        }
        for ask in asks {
            let params = serde_json::from_str(&ask.params).unwrap_or_default();
            let got = conn.forge_ask(&ask.method, params);
            cx.spawn(async move |this, cx| {
                let got = got.await;
                this.update(cx, |this, cx| {
                    let (book, now) = (&mut this.forges.book, clock().now);
                    match got {
                        Ok(value) => book.got(ask.id, &value.to_string(), now),
                        Err(err) => book.failed(ask.id, &said(&err), now),
                    }
                    cx.notify();
                    this.pump_forges(cx);
                })
                .ok();
            })
            .detach();
        }
        // 「正在读取…」画得出来
        cx.notify();
    }

    /// 改了读到的（换远程、刷新、打开一栏）以后：重画，该问的马上问。
    pub(super) fn forges_moved(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.pump_forges(cx);
    }

    /// 用户点的刷新、重试。
    pub(super) fn refresh_requests(&mut self, cx: &mut Context<Self>) {
        self.forges.book.refresh();
        self.forges_moved(cx);
    }

    /// 改看远程 `remote` 的，按仓库记着。
    pub(super) fn pick_forge_remote(&mut self, remote: String, cx: &mut Context<Self>) {
        self.forges.book.pick(&remote);
        self.forges.matched.clear();
        let entry = self.entry.clone();
        self.app.update(cx, |app, cx| {
            app.edit_memo(&entry, cx, |memo| memo.forge_remote = remote)
        });
        self.sync_forges(cx);
    }

    /// 正看着哪个提交的检查变了：先问它的。
    pub(super) fn watch_checks(&mut self, cx: &mut Context<Self>) {
        let card = self.forges.card.as_ref().map(|card| &card.mark.commit);
        let commit = card.unwrap_or(&self.forges.detail);
        if *commit != self.forges.watched {
            self.forges.watched = commit.clone();
            self.forges.book.focus(&self.forges.watched);
            self.pump_forges(cx);
        }
        cx.notify();
    }

    fn refresh_checks(&mut self, commit: &str, cx: &mut Context<Self>) {
        self.forges.book.refresh_checks(commit);
        self.forges_moved(cx);
    }

    // ---- 小牌 ----

    /// 一处小牌：点了弹卡片，再点收起；不算点了它所在的那一行。回的 `bool` 是弹着。
    fn mark_at(
        &self,
        key: impl Into<SharedString>,
        mark: &ForgeMark,
        branch: &str,
        cx: &Context<Self>,
    ) -> (Stateful<Div>, bool) {
        let key: SharedString = key.into();
        let on = (self.forges.card.as_ref()).is_some_and(|card| card.key == key);
        let (places, place) = (self.forges.places.clone(), key.clone());
        let tip: SharedString = mark.tip.clone().into();
        let (mark, branch) = (mark.clone(), branch.to_string());
        let chip = h_flex()
            .id(ElementId::Name(key.clone()))
            .flex_none()
            .relative()
            .cursor_pointer()
            .child(
                canvas(
                    move |bounds, _, _| {
                        places.borrow_mut().insert(place, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(!on && !tip.is_empty(), |chip| {
                chip.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let open = (this.forges.card.as_ref()).is_some_and(|card| card.key == key);
                match open {
                    true => this.close_forge_card(window, cx),
                    false => this.open_forge_card(&key, mark.clone(), &branch, window, cx),
                }
            }));
        (chip, on)
    }

    /// 顶栏分支名右边：当前分支的合并请求、检查。`bare`：地方不够，只画图标。
    pub(super) fn head_mark(&self, bare: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mark = self.forges.book.marks().head.as_ref()?;
        let branch = (self.status.as_ref()).and_then(|s| s.branch.clone());
        let (chip, on) = self.mark_at("forge-head", mark, &branch.unwrap_or_default(), cx);
        let theme = cx.theme();
        let (hover, accent, line) = (theme.list_hover, theme.primary, ui::tones(cx).line_strong);
        let chip = chip
            .h(px(26.))
            .ml(px(4.))
            .px(px(9.))
            .gap(px(6.))
            .rounded(px(13.))
            .border_1()
            .border_color(if on { accent } else { line })
            .bg(if on { hover } else { ui::tones(cx).card })
            .hover(|s| s.bg(hover))
            .whitespace_nowrap()
            .text_size(ui::text_px(12.5));
        let chip = match &mark.request {
            Some(request) => chip
                .child(request_icon(request.kind, 14., cx))
                .when(!bare, |chip| {
                    chip.child(
                        div()
                            .font_family(fr_ui::fonts::mono())
                            .font_weight(FontWeight::MEDIUM)
                            .child(request.id.clone()),
                    )
                })
                .when(request.marked, |chip| {
                    chip.children(check_icon(request.checks, 14., cx))
                }),
            None => chip
                .children(check_icon(mark.checks, 14., cx))
                .when(!bare, |chip| chip.child(tr("检查"))),
        };
        Some(chip.test_support().into_any_element())
    }

    /// 左栏分支行尾：有合并请求的才画。`remote`：远程分支（`origin/x`）。
    pub(super) fn side_mark(
        &self,
        branch: &str,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let marks = self.forges.book.marks();
        let (all, kind) = match remote {
            true => (&marks.remotes, "r"),
            false => (&marks.branches, "b"),
        };
        let mark = all.get(branch)?;
        let request = mark.request.as_ref()?;
        let key = format!("forge-side-{kind}:{branch}");
        let (chip, on) = self.mark_at(key, mark, branch, cx);
        let chip = small(chip, on, cx)
            .child(request_icon(request.kind, 13., cx))
            .when(request.marked, |chip| {
                chip.children(check_icon(request.checks, 13., cx))
            });
        Some(chip.test_support().into_any_element())
    }

    /// 提交行的引用牌子后面。
    pub(super) fn commit_mark(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mark = self.forges.book.marks().commits.get(id)?;
        let (chip, on) = self.mark_at(format!("forge-commit:{id}"), mark, "", cx);
        let Some(request) = &mark.request else {
            let chip = small(chip, on, cx).children(check_icon(mark.checks, 13., cx));
            return Some(chip.test_support().into_any_element());
        };
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let chip = chip
            .h(px(18.))
            .px(px(5.))
            .gap(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(muted.opacity(0.45))
            .bg(muted.opacity(0.12))
            .text_size(px(11.))
            .text_color(if on { fg } else { muted })
            .hover(|s| s.text_color(fg))
            .child(request_icon(request.kind, 11., cx))
            .child(request.id.clone())
            .when(request.marked, |chip| {
                chip.children(check_icon(request.checks, 11., cx))
            });
        Some(chip.test_support().into_any_element())
    }

    // ---- 卡片 ----

    fn open_forge_card(
        &mut self,
        key: &SharedString,
        mark: ForgeMark,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.forges.places.borrow().get(key).copied() else {
            return;
        };
        if self.forges.card.is_none() {
            self.forges.back = window.focused(cx);
        }
        self.forges.card = Some(Card {
            key: key.clone(),
            at,
            mark,
            branch: branch.to_string(),
        });
        self.forges.focus.focus(window, cx);
        self.watch_checks(cx);
    }

    fn close_forge_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.forges.card.take().is_none() {
            return;
        }
        if let Some(back) = self.forges.back.take()
            && self.forges.focus.is_focused(window)
        {
            back.focus(window, cx);
        }
        self.watch_checks(cx);
    }

    /// 停在提交 `id` 上的分支：本地的在前。回的是（名字，是不是本地的）。
    fn branch_at(&self, id: &str) -> Option<(String, bool)> {
        let find = |list: &[fr_core::refs::Branch]| {
            (list.iter())
                .find(|one| one.target == id)
                .map(|one| one.name.clone())
        };
        find(&self.refs.branches)
            .map(|name| (name, true))
            .or_else(|| find(&self.refs.remotes).map(|name| (name, false)))
    }

    /// 弹着的卡片（画在最上面一层，摆在小牌下面，放不下的在上面）。
    pub(super) fn render_forge_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.forges.card.as_ref()?;
        let commit = card.mark.commit.clone();
        let asked = (card.mark.request.as_ref()).map_or("", |request| request.id.as_str());
        let got = self.forges.book.card(&commit, asked);
        let request = got.request.clone().or_else(|| card.mark.request.clone());
        let here = match (&request, card.branch.as_str()) {
            (Some(_), _) => None,
            (None, "") => self.branch_at(&commit),
            (None, branch) => Some((branch.to_string(), true)),
        };
        let home = self.forge_spot().cloned();
        let called = home.as_ref().map_or("", |home| home.request.as_str());
        let theme = cx.theme();
        let (border, muted, fg, green, sel) = (
            theme.border,
            theme.muted_foreground,
            theme.foreground,
            theme.green,
            theme.list_active,
        );
        let mono = fr_ui::fonts::mono();
        let title = match (&request, &here) {
            (Some(request), _) => request.title.clone(),
            (None, Some((name, _))) => name.clone(),
            (None, None) => short(&commit),
        };
        let head = h_flex()
            .gap(px(8.))
            .px(px(14.))
            .pt(px(12.))
            .pb(px(2.))
            .child(match &request {
                Some(request) => request_icon(request.kind, 15., cx),
                None => Icon::new(IconName::GitBranch)
                    .size(px(15.))
                    .flex_none()
                    .text_color(green),
            })
            .child(
                ui::clipped("forge-card-title", title)
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(match &request {
                Some(request) => div()
                    .flex_none()
                    .font_family(mono)
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(request.id.clone()),
                None => review(&tf!("暂无{request}", request = called), "", cx),
            });
        let way = request.as_ref().map(|request| {
            let way = format!("{} → {}", request.source, request.target);
            h_flex()
                .gap(px(10.))
                .pl(px(37.))
                .pr(px(14.))
                .pb(px(10.))
                .text_color(muted)
                .child(
                    ui::clipped("forge-card-way", way)
                        .flex_1()
                        .font_family(mono)
                        .text_size(ui::text_px(12.)),
                )
                .child(match request.kind {
                    RequestKind::Draft => tag(&request.state, 18., 11.5, sel, muted),
                    RequestKind::Open => review(&request.review, &request.review_tone, cx),
                    _ => review(&request.state, "", cx),
                })
        });
        let checks = home.as_ref().is_some_and(|home| home.checks).then(|| {
            let list = match got.checks.items.is_empty() {
                true => nothing(no_checks(&got), muted).into_any_element(),
                false => self.check_rows(&got.checks.items, cx).into_any_element(),
            };
            v_flex()
                .when(request.is_none(), |part| part.mt(px(8.)))
                .child(
                    h_flex()
                        .h(px(34.))
                        .gap(px(8.))
                        .pl(px(14.))
                        .pr(px(6.))
                        .border_t_1()
                        .border_color(border)
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(tr("检查"))
                        .child(commit_code(&commit, ui::tones(cx).dim))
                        .child(div().flex_1().text_right().when(
                            !got.checks.count.is_empty(),
                            |cell| {
                                cell.child(tf!("{count} 通过", count = got.checks.count.as_str()))
                            },
                        ))
                        .child(self.checks_refresh(&got, (26., 13.), cx)),
                )
                .child(
                    div()
                        .id("forge-card-checks")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .px(px(6.))
                        .pb(px(6.))
                        .child(list),
                )
        });
        // 默认分支不用创建合并请求
        let main = home.as_ref().and_then(|home| {
            let mut remotes = self.forges.remotes.iter();
            remotes
                .find(|(name, _)| *name == home.remote)?
                .1
                .head
                .clone()
        });
        let mine = here.filter(|(name, local)| *local && Some(name) != main.as_ref());
        let button = |id: &'static str, label: String| {
            Button::new(id)
                .h(px(28.))
                .px(px(10.))
                .outline()
                .label(label)
        };
        let foot = h_flex()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(8.))
            .py(px(9.))
            .border_t_1()
            .border_color(border)
            .when(request.is_none() && checks.is_none(), |foot| {
                foot.mt(px(8.))
            });
        let foot =
            match (&request, mine) {
                (Some(request), _) => {
                    let (id, line) = (request.id.clone(), request.clone());
                    foot.child(button("forge-card-open", tr("查看详情").into()).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.close_forge_card(window, cx);
                            this.show_requests(Some(&id), window, cx);
                        }),
                    ))
                    .child(
                        button("forge-card-compare", tr("查看改动").into()).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.close_forge_card(window, cx);
                                this.compare_request(line.clone(), None, window, cx);
                            },
                        )),
                    )
                }
                (None, Some((branch, _))) => foot.child(
                    Button::new("forge-card-create")
                        .h(px(28.))
                        .px(px(10.))
                        .primary()
                        .label(tf!("创建{request}…", request = called))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_forge_card(window, cx);
                            this.create_request(&branch, window, cx);
                        })),
                ),
                (None, None) => foot,
            };
        let remote = home.map(|home| home.remote).unwrap_or_default();
        let url = request.map(|request| request.url);
        let page = commit.clone();
        let foot = foot.child(div().flex_1()).child(
            ui::icon_button(
                "forge-card-web",
                IconName::ExternalLink,
                false,
                (28., 14.),
                cx,
            )
            .tooltip(|window, cx| ui::tip(tr("在网页上查看"), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| match &url {
                Some(url) => open_url(url, window, cx),
                None => {
                    let page = super::web::Page::Commit(page.clone());
                    this.open_web(remote.clone(), page, window, cx)
                }
            }))
            .test_support(),
        );
        // 列表滚走了、窗口变了：小牌不在那里了，跟着收起
        let away = {
            let (places, key, was) = (self.forges.places.clone(), card.key.clone(), card.at);
            let view = cx.entity().downgrade();
            canvas(
                move |_, window, cx| {
                    let now = places.borrow().get(&key).copied();
                    if now.is_some_and(|now| !moved(was, now)) {
                        return;
                    }
                    window.defer(cx, move |window, cx| {
                        view.update(cx, |this, cx| this.close_forge_card(window, cx))
                            .ok();
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_0()
        };
        let mark = card.at;
        let theme = cx.theme();
        let body = v_flex()
            .id("forge-card")
            .test_support()
            .track_focus(&self.forges.focus)
            .relative()
            .w(px(372.))
            .occlude()
            .overflow_hidden()
            .rounded(px(10.))
            .border_1()
            .border_color(ui::tones(cx).line_strong)
            .bg(theme.popover)
            .text_color(fg)
            .text_size(ui::text_px(14.))
            .shadow_lg()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_forge_card(window, cx);
                }
            }))
            .on_mouse_down_out(
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // 点的是小牌自己：由它收起
                    if !mark.contains(&event.position) {
                        this.close_forge_card(window, cx);
                    }
                }),
            )
            .child(away)
            .child(head)
            .children(way)
            .children(checks)
            .child(foot);
        Some(
            deferred(
                Positioner::side(mark)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(px(6.))
                    .margin(px(8.))
                    .child(body),
            )
            .with_priority(POPUP_PRIORITY)
            .into_any_element(),
        )
    }

    // ---- 检查 ----

    /// 各项检查；点了在网页上看。
    pub(super) fn check_rows(&self, items: &[CheckLine], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, hover, dim) = (theme.muted_foreground, theme.list_hover, ui::tones(cx).dim);
        let rows: Vec<AnyElement> = (items.iter().enumerate())
            .map(|(ix, one)| {
                let group = SharedString::from(format!("forge-check-{ix}"));
                let (url, name) = (one.url.clone(), one.name.clone());
                let row = h_flex()
                    .id(("forge-check", ix))
                    .group(group.clone())
                    .w_full()
                    .h(px(32.))
                    .px(px(8.))
                    .gap(px(9.))
                    .rounded(px(7.))
                    .text_size(ui::text_px(13.))
                    .children(check_icon(one.kind, 14., cx))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(one.note.clone()),
                    );
                let row = match url.is_empty() {
                    true => row.tooltip(move |window, cx| ui::tip(name.clone(), window, cx)),
                    false => row
                        .cursor_pointer()
                        .hover(|s| s.bg(hover))
                        .child(
                            div()
                                .flex_none()
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .child(
                                    Icon::new(IconName::ExternalLink)
                                        .size(px(12.))
                                        .text_color(dim),
                                ),
                        )
                        .tooltip(move |window, cx| {
                            let text = tf!("在网页上查看 {name}", name = name.as_str());
                            ui::tip(text, window, cx)
                        })
                        .on_click(move |_, window, cx| open_url(&url, window, cx)),
                };
                row.test_support().into_any_element()
            })
            .collect();
        v_flex().w_full().children(rows)
    }

    /// 刷新一个提交的检查；`size` 是框和图标的大小。
    pub(super) fn checks_refresh(
        &self,
        card: &ForgeCard,
        size: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commit = card.commit.clone();
        let off = card.reading || self.forge_conn(cx).is_none();
        turning(
            "forge-checks-refresh",
            card.reading,
            off,
            size,
            cx,
            cx.listener(move |this, _, _, cx| this.refresh_checks(&commit, cx)),
        )
    }

    // ---- 改动 ----

    /// 从哪个提交比起要问主机的。
    pub(super) fn range_ask(&self, line: &RequestLine) -> RangeAsk {
        RangeAsk {
            repo: self.entry.path.clone(),
            remote: (self.forge_spot()).map_or(String::new(), |spot| spot.remote.clone()),
            target: line.target.clone(),
            head: line.head.clone(),
            state: state_of(line),
        }
    }

    /// 把它的提交获取到本地。别的仓库来的、来源分支多半已经删了的，只取那一个提交。
    pub(super) fn fetch_request(
        &mut self,
        line: &RequestLine,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let alone = line.fork || !is_open(line);
        let fetch = write::Fetch {
            remote: self.forge_spot().map(|spot| spot.remote.clone()),
            commit: alone.then(|| line.head.clone()),
            ..Default::default()
        };
        let ask = WriteAsk::new(&self.entry.path, Write::Fetch(fetch));
        self.run_write(tr("获取"), ask, window, cx, move |this, _, window, cx| {
            done(this, window, cx)
        });
    }

    /// 在「比较」中看它的改动；`file` 是选中哪个文件。
    pub(super) fn compare_request(
        &mut self,
        line: RequestLine,
        file: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.forge_conn(cx) else {
            let note = fr_ui::failure::from_text(tr("主机未连接"));
            return window.push_notification(note, cx);
        };
        let read = conn.forge_range(&self.range_ask(&line));
        let from = (self.page, self.mode);
        self.forges.range_task = Some(cx.spawn_in(window, async move |this, cx| {
            let got = read.await;
            this.update_in(cx, |this, window, cx| match got {
                // 等的时候去了别的页：不拉回来
                _ if (this.page, this.mode) != from => {}
                Ok(range) => this.compare_range(range.base, &line, file, window, cx),
                Err(err) => this.compare_failed(err, line, file, window, cx),
            })
            .ok();
        }));
    }

    fn compare_failed(
        &mut self,
        err: anyhow::Error,
        line: RequestLine,
        file: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("{err:#}");
        if !missing(&err) {
            return window.push_notification(fr_ui::failure::from_text(&text), cx);
        }
        // 提交还没获取到本地：取了再比
        let view = cx.entity().downgrade();
        let note = ui::action_note(NotificationType::Warning, text, move |_, _, cx| {
            let (view, line, file) = (view.clone(), line.clone(), file.clone());
            Button::new("forge-fetch")
                .primary()
                .label(tr("获取"))
                .on_click(cx.listener(move |note, _, window, cx| {
                    note.dismiss(window, cx);
                    let (again, file) = (line.clone(), file.clone());
                    view.update(cx, |this, cx| {
                        let from = (this.page, this.mode);
                        this.fetch_request(&line, window, cx, move |this, window, cx| {
                            if (this.page, this.mode) == from {
                                this.compare_request(again, file, window, cx)
                            }
                        })
                    })
                    .ok();
                }))
        });
        window.push_notification(note, cx);
    }

    /// 打开着的用分支的名字，从共同祖先比起；已经合并、关闭了的用两个提交。
    fn compare_range(
        &mut self,
        base: String,
        line: &RequestLine,
        file: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = (self.forge_spot()).map_or(String::new(), |spot| spot.remote.clone());
        let tip = |name: &str| {
            let mut all = self.refs.remotes.iter();
            all.find(|one| one.name == name)
                .map(|one| one.target.clone())
        };
        let head = End::Commit(line.head.clone());
        let target = format!("{remote}/{}", line.target);
        if !is_open(line) || tip(&target).is_none() {
            return self.compare_with(End::Commit(base), head, file, false, window, cx);
        }
        let source = format!("{remote}/{}", line.source);
        let other = match !line.fork && tip(&source).as_ref() == Some(&line.head) {
            true => End::Remote(source),
            false => head,
        };
        self.compare_with(End::Remote(target), other, file, true, window, cx);
    }

    /// 切到它的来源分支：本地有的切过去，没有的照远程上的新建一个。
    pub(super) fn switch_to_request(
        &mut self,
        line: &RequestLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refs.branches.iter().any(|one| one.name == line.source) {
            return self.checkout_branch(&line.source, window, cx);
        }
        let Some(spot) = self.forge_spot() else {
            return;
        };
        let far = format!("{}/{}", spot.remote, line.source);
        if self.refs.remotes.iter().any(|one| one.name == far) {
            return self.checkout_remote(&far, window, cx);
        }
        // 还没获取过
        self.fetch_request(line, window, cx, move |this, window, cx| {
            this.checkout_remote(&far, window, cx)
        });
    }
}

/// 它在哪一栏。
pub(super) fn state_of(line: &RequestLine) -> State {
    match line.kind {
        RequestKind::Open | RequestKind::Draft => State::Open,
        RequestKind::Merged => State::Merged,
        RequestKind::Closed => State::Closed,
    }
}

/// 提交还没获取到本地。
pub(super) fn missing(err: &anyhow::Error) -> bool {
    ApiError::code_of(err) == Some(ErrorCode::NotFound)
}

/// 小牌挪了地方：滚动、换了位置。图标多了、少了的（宽度变了一边）不算。
fn moved(was: Bounds<Pixels>, now: Bounds<Pixels>) -> bool {
    let far = |a: Pixels, b: Pixels| (a - b).abs() > px(1.);
    far(was.top(), now.top()) || (far(was.left(), now.left()) && far(was.right(), now.right()))
}

/// 只有图标的小牌（左栏、提交行）。
fn small(chip: Stateful<Div>, on: bool, cx: &App) -> Stateful<Div> {
    let active = cx.theme().list_active;
    chip.h(px(20.))
        .px(px(3.))
        .gap(px(4.))
        .rounded(px(5.))
        .when(on, |chip| chip.bg(active))
        .hover(|s| s.bg(active))
}

/// 名字后面的小标签（「草稿」「当前分支」）。
pub(super) fn tag(text: &str, height: f32, size: f32, bg: Hsla, fg: Hsla) -> Div {
    div()
        .flex_none()
        .h(px(height))
        .px(px(if height > 16. { 6. } else { 5. }))
        .rounded(px(4.))
        .bg(bg)
        .text_color(fg)
        .text_size(ui::text_px(size))
        .line_height(px(height))
        .whitespace_nowrap()
        .child(text.to_string())
}

/// 检查的是哪个提交。
pub(super) fn commit_code(commit: &str, color: Hsla) -> Stateful<Div> {
    div()
        .id("forge-checked")
        .flex_none()
        .font_family(fr_ui::fonts::mono())
        .text_size(ui::text_px(12.))
        .text_color(color)
        .child(short(commit))
        .tooltip(|window, cx| ui::tip(tr("检查的提交"), window, cx))
}

/// 列表是空的、读不到时写一句。
pub(super) fn nothing(text: String, muted: Hsla) -> Div {
    h_flex()
        .flex_wrap()
        .gap(px(10.))
        .p(px(8.))
        .text_size(ui::text_px(13.))
        .text_color(muted)
        .child(div().whitespace_normal().child(text))
}

/// 刷新按钮：读着的时候图标转。
pub(super) fn turning(
    id: &'static str,
    turn: bool,
    off: bool,
    (size, glyph): (f32, f32),
    cx: &App,
    run: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    Button::new(id)
        .ghost()
        .size(px(size))
        .p_0()
        .rounded(px(7.))
        .disabled(off)
        .tooltip(tr("刷新"))
        .child(match turn {
            true => Spinner::new()
                .icon(IconName::RefreshCw)
                .with_size(px(glyph))
                .color(muted)
                .into_any_element(),
            false => Icon::new(IconName::RefreshCw)
                .size(px(glyph))
                .text_color(muted)
                .into_any_element(),
        })
        .on_click(run)
        .into_any_element()
}

/// 在本机的浏览器里打开。
pub(super) fn open_url(url: &str, window: &mut Window, cx: &mut App) {
    if !url.is_empty() {
        fr_ui::shell::report(fr_ui::shell::open_link(url), window, cx);
    }
}
