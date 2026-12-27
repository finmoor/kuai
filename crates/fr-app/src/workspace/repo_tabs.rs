//! 标题栏的第二行，只在 Git、文件页有（原型 `docs/design/visual-refresh/`，规则照 `docs/design/git-switcher/`
//! 方向 D）：最左工作区按钮（换工作区、新建、管理），和左栏一样宽；后面这一组的仓库一个仓库一个标签，
//! 最右「+」添加仓库。左栏收起时这一行照旧在。
//!
//! - 标签：名字（看着的是它的子仓库时后面带上），有几个改动（有冲突的写「冲突」，只有子仓库有改动的是一个
//!   点），正在做的是筷子，固定的前面带图钉；当前的垫一层浅底。当前标签有子仓库的带「⌄」：列出子仓库，
//!   也在这里把子仓库固定到标签行上。标签上没有关闭，移出工作区在「管理仓库」里；单独开着的（列表里没有的
//!   目录、工作树）右键能关。
//! - 先后（[`tab_list`]）：固定的在前，按固定的先后；后面没固定的，拖动排过的按排过的先后，没排过
//!   的照这一组里的先后。拖着排（[`move_tab`]），落进固定的那一段就固定，落进没固定的那一段就取消
//!   固定；右键也能固定、取消固定。各组各记各的，记在这台电脑上（`HostView::tabs`）。
//! - 放不下：照上一帧量到的各个标签的宽（[`fit_tabs`]），放得下的照常画，当前的一定在；其余的收进
//!   右边的下拉，按钮上写收起了几个。

use fr_core::repo_tabs;
use fr_ui::marks;
use fr_ui::settings::{TabOrder, WsPick};

use super::bar::Side;
use super::*;
use crate::manager::AddRepo;

/// 这一行的高度
const TABS_HEIGHT: f32 = 38.;
/// 一个标签的高度、最宽多宽
const TAB_HEIGHT: f32 = 28.;
const TAB_MAX: f32 = 220.;
/// 标签之间的空
const TAB_GAP: f32 = 3.;
/// 收起的标签的下拉按钮占的宽（按钮和左边的空）
const MORE_WIDTH: f32 = 54.;

/// 标签行上的一个标签：哪个仓库（固定的子仓库也是一个），固定了没有。
pub(super) type TabSpot = repo_tabs::TabSpot<RepoEntry>;

/// 放不下、收进「更多仓库」下拉的一个标签。
struct HiddenTab {
    entry: RepoEntry,
    /// 右边写什么：改动、待推送拉取
    said: String,
    pinned: bool,
    plain: bool,
    /// 固定的子仓库所在的仓库（名字前面带上它，同名的子仓库分得清）
    root: Option<RepoEntry>,
}

/// 标签行上的标签（先后见 [`repo_tabs::tab_list`]，网页同一套）。
pub(super) fn tab_list(repos: &[RepoEntry], order: &TabOrder) -> Vec<TabSpot> {
    repo_tabs::tab_list(repos, &order.pinned, &order.order)
}

/// 拖动排序（见 [`repo_tabs::move_tab`]），返回新的先后。
pub(super) fn move_tab(
    tabs: &[TabSpot],
    repos: &[RepoEntry],
    dragged: &RepoEntry,
    target: &RepoEntry,
    after: bool,
) -> Option<TabOrder> {
    repo_tabs::move_tab(tabs, repos, dragged, target, after).map(|order| TabOrder {
        pinned: order.pinned,
        order: order.order,
    })
}

pub(super) use repo_tabs::{active_index, fit_tabs, with_loose};

/// 标签行这一帧画的、上一帧量到的（见 [`fit_tabs`]）。
#[derive(Default)]
pub(super) struct TabFit {
    /// 这一帧画了哪些标签，按画的先后（量到的宽对得上）
    drawn: Vec<RepoEntry>,
    /// 量到的：放标签的那一块多宽
    room: f32,
    /// 这一帧画了下拉按钮
    more: bool,
    /// 照量到的放得下的那些，其余的进下拉；None 是都放得下（还没量过也是）
    shown: Option<Vec<RepoEntry>>,
}

/// 拖着标签排先后时鼠标正对着的标签：放下会排到它前面还是后面，固定与否会不会跟着变。
#[derive(Clone, PartialEq)]
pub(super) struct TabAim {
    target: RepoEntry,
    after: bool,
    /// 放下会改先后（落回原处的不算）：画位置线
    moves: bool,
    /// 放下以后固定（Some(true)）、取消固定（Some(false)）：跟着鼠标的那一块上写一句
    pin: Option<bool>,
    /// 目标在窗口里的范围：鼠标在同一个目标的同一边挪动时不用重算
    bounds: Bounds<Pixels>,
}

/// 拖着标签时跟着鼠标的那一块。
#[derive(Clone)]
struct DragTab {
    entry: RepoEntry,
    name: SharedString,
    pinned: bool,
    workspace: WeakEntity<Workspace>,
    /// 按下时鼠标在标签里的位置：这一块画在鼠标的下面，不挡着位置线
    grab: Point<Pixels>,
}

impl DragTab {
    fn start(&self, grab: Point<Pixels>, cx: &mut App) -> Entity<Self> {
        let mut drag = self.clone();
        drag.grab = grab;
        cx.new(|_| drag)
    }
}

impl Render for DragTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 放下以后固定与否会变：写在这一块上
        let pin = self.workspace.upgrade().and_then(|workspace| {
            let aim = workspace.read(cx).tab_aim.as_ref()?;
            aim.pin.filter(|_| aim.moves)
        });
        let theme = cx.theme();
        let card = h_flex()
            .h(px(TAB_HEIGHT))
            .max_w(px(320.))
            .pl(px(10.))
            .pr(px(if pin.is_some() { 4. } else { 10. }))
            .gap(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_md()
            .text_size(ui::text_px(13.))
            .text_color(theme.foreground)
            .children(self.pinned.then(|| pin_mark(cx)))
            .child(div().min_w_0().truncate().child(self.name.clone()))
            .children(pin.map(|pin| {
                h_flex()
                    .flex_none()
                    .h(px(22.))
                    .px(px(7.))
                    .gap(px(4.))
                    .rounded(px(6.))
                    .bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .text_size(ui::text_px(12.))
                    .child(Icon::new(IconName::Pin).size(px(11.)))
                    .child(match pin {
                        true => tr("放下后固定"),
                        false => tr("放下后取消固定"),
                    })
            }));
        div()
            .pl((self.grab.x - px(12.)).max(px(0.)))
            .pt(self.grab.y + px(20.))
            .child(card)
    }
}

/// 一个仓库在标签上的情况。
#[derive(Default)]
struct Brief {
    /// 有改动的文件数
    changes: usize,
    /// 有没解决的冲突（打开过的才知道）
    conflict: bool,
    /// 子仓库里有改动
    sub_changes: bool,
    ahead: u32,
    behind: u32,
    /// 正在做写操作
    busy: bool,
}

impl Brief {
    /// 标签上名字后面的：几个改动、「冲突」、子仓库有改动的点。
    fn mark(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let said = |text: String, color: Hsla| {
            (div().flex_none())
                .text_size(ui::text_px(12.))
                .font_weight(FontWeight::NORMAL)
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        match (self.conflict, self.changes, self.sub_changes) {
            (true, ..) => Some(said(tr("冲突").into(), theme.warning)),
            (false, 1.., _) => Some(said(self.changes.to_string(), theme.muted_foreground)),
            (false, 0, true) => Some(
                (div().flex_none().size(px(5.)).rounded_full())
                    .bg(theme.muted_foreground)
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    /// 提示里路径后面的：改动、待推送拉取
    fn summary(&self) -> Vec<String> {
        let mut parts: Vec<String> = Vec::new();
        if self.changes > 0 {
            parts.push(tf!("{n} 个改动", n = self.changes));
        } else if self.sub_changes {
            parts.push(tr("子仓库有改动").to_string());
        }
        if self.ahead > 0 {
            parts.push(tf!("{n} 个提交待推送", n = self.ahead));
        }
        if self.behind > 0 {
            parts.push(tf!("{n} 个提交待拉取", n = self.behind));
        }
        parts
    }
}

/// 工作区的图标。
fn ws_icon(cx: &App) -> Icon {
    Icon::new(IconName::Layers)
        .size(px(15.))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
}

/// 固定着的图钉。
fn pin_mark(cx: &App) -> Icon {
    Icon::new(IconName::Pin)
        .size(px(12.))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
}

/// 不是仓库的目录：标签前面画文件夹。
fn plain_mark(cx: &App) -> Icon {
    Icon::new(IconName::Folder)
        .size(px(14.))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
}

/// 标签右键菜单里跟着标签的情况变的。
#[derive(Clone)]
struct TabKind {
    pinned: bool,
    /// 不是仓库，按普通目录打开的：没有工作区、重命名
    plain: bool,
    /// 不在这台主机的仓库列表里、单独开着的（普通目录、工作树）：能关掉
    loose: bool,
    /// 看着的是它的哪个子仓库
    inner: Option<RepoEntry>,
}

impl Workspace {
    /// 一个仓库在标签上的情况：打开过的照它的页面（实时），没打开过的照扫到的（`scan`）。
    fn brief(&self, repo: &RepoEntry, cx: &App) -> Brief {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.entry.same_repo(repo)) {
            let view = tab.view.read(cx);
            let (ahead, behind) = view.ahead_behind();
            return Brief {
                changes: view.change_count(),
                conflict: view.conflicted(),
                sub_changes: view.change_count_with_subs() > view.change_count(),
                ahead,
                behind,
                busy: view.busy_with_subs(cx).is_some(),
            };
        }
        let Some(scanned) = self.scan.read(cx).get(repo) else {
            return Brief::default();
        };
        let own = scanned.own();
        Brief {
            changes: own.map_or(0, |own| own.changes),
            conflict: false,
            sub_changes: scanned
                .states
                .iter()
                .any(|(key, state)| !key.is_empty() && state.changes > 0),
            ahead: own.map_or(0, |own| own.ahead),
            behind: own.map_or(0, |own| own.behind),
            busy: false,
        }
    }

    /// 这一组记在这台电脑上的先后。
    fn tab_order(&self, cx: &App) -> TabOrder {
        let app = self.app.read(cx);
        let pick = scope::resolve(app, &self.host, &self.group);
        let view = app.host_view(&self.host);
        view.tabs
            .get(&scope::last_key(&pick))
            .cloned()
            .unwrap_or_default()
    }

    /// 标签行上的标签（Ctrl+Tab 也照这个先后）：这一组的，再加上单独开着的（见 [`with_loose`]）。
    pub(super) fn tab_spots(&self, cx: &App) -> Vec<TabSpot> {
        let app = self.app.read(cx);
        let repos = scope::repos_of(app, &self.host, &self.group);
        let open: Vec<RepoEntry> = (self.tabs.iter())
            .map(|tab| tab.entry.clone())
            .filter(|entry| scope::on_host(&self.host, entry))
            .collect();
        let known = scope::candidates(app, &self.host);
        with_loose(tab_list(&repos, &self.tab_order(cx)), &open, &known)
    }

    /// 打开着、按普通目录打开的（不是仓库）。
    fn opened_plain(&self, entry: &RepoEntry, cx: &App) -> bool {
        (self.tabs.iter())
            .find(|tab| tab.entry.same_repo(entry))
            .is_some_and(|tab| tab.view.read(cx).is_plain())
    }

    /// 在这台主机的仓库列表里（子仓库跟着它所在的仓库算）。
    fn listed(&self, entry: &RepoEntry, cx: &App) -> bool {
        scope::candidates(self.app.read(cx), &self.host)
            .iter()
            .any(|repo| repo.same_repo(entry) || repo.contains(entry))
    }

    /// 关掉单独开着的一个标签（列表里没有它，不关就一直在）。正看着它的话换到这一行的下一个，没有别的
    /// 回会话页。有没保存的文件、正在做操作时先问。
    fn close_loose(&mut self, entry: &RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.entry.same_repo(entry)) else {
            return;
        };
        let view = tab.view.read(cx);
        let unsaved = view.unsaved_with_subs(cx);
        let busy = usize::from(view.busy_with_subs(cx).is_some());
        if unsaved + busy > 0 {
            let title = tf!(
                "关闭「{name}」？",
                name = self.app.read(cx).repo_name(entry)
            );
            let (this, entry) = (cx.entity().downgrade(), entry.clone());
            return self.confirm_discard(title, unsaved, busy, window, cx, move |window, cx| {
                this.update(cx, |this, cx| this.close_loose_now(&entry, window, cx))
                    .ok();
            });
        }
        self.close_loose_now(entry, window, cx);
    }

    fn close_loose_now(&mut self, entry: &RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        let front = self.front_repo().is_some_and(|now| now.same_repo(entry));
        let next = front
            .then(|| {
                let tabs = self.tab_spots(cx);
                let at = tabs.iter().position(|tab| tab.entry.same_repo(entry))?;
                let before = || at.checked_sub(1).and_then(|at| tabs.get(at));
                let beside = tabs.get(at + 1).or_else(before);
                beside.map(|tab| tab.entry.clone())
            })
            .flatten();
        self.drop_repo_tabs(entry, window, cx);
        if let Some(next) = next {
            self.open_in_side(next, window, cx);
        }
    }

    /// 改这一组的先后，记在这台电脑上。
    fn edit_tab_order(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut TabOrder)) {
        let host = self.host.clone();
        let key = scope::last_key(&scope::resolve(self.app.read(cx), &host, &self.group));
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| {
                let order = view.tabs.entry(key.clone()).or_default();
                edit(order);
                if order.is_empty() {
                    view.tabs.remove(&key);
                }
            })
        });
        cx.notify();
    }

    /// 固定、取消固定一个标签（子仓库固定了才有标签）。
    fn toggle_tab_pin(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        self.edit_tab_order(cx, |order| {
            match order
                .pinned
                .iter()
                .position(|pinned| pinned.same_repo(&entry))
            {
                Some(at) => drop(order.pinned.remove(at)),
                None => order.pinned.push(entry),
            }
        });
    }

    /// 拖着标签经过 `target`：鼠标在它上面就记下放下会排到它前面还是后面，画位置线；移开了就不记。
    fn aim_tab(
        &mut self,
        target: &RepoEntry,
        event: &DragMoveEvent<DragTab>,
        cx: &mut Context<Self>,
    ) {
        let at = event.event.position;
        let here = |aim: &TabAim| aim.target.same_repo(target);
        if !event.bounds.contains(&at) {
            if self.tab_aim.as_ref().is_some_and(here) {
                self.tab_aim = None;
                cx.notify();
            }
            return;
        }
        let after = at.x > event.bounds.center().x;
        let same = |aim: &TabAim| here(aim) && aim.after == after && aim.bounds == event.bounds;
        if self.tab_aim.as_ref().is_some_and(same) {
            return;
        }
        let dragged = event.drag(cx).entry.clone();
        let tabs = self.tab_spots(cx);
        let repos = scope::repos_of(self.app.read(cx), &self.host, &self.group);
        let plan = move_tab(&tabs, &repos, &dragged, target, after);
        let was = tabs
            .iter()
            .any(|tab| tab.pinned && tab.entry.same_repo(&dragged));
        let pin = plan
            .as_ref()
            .map(|order| order.pinned.iter().any(|pinned| pinned.same_repo(&dragged)))
            .filter(|now| *now != was);
        self.tab_aim = Some(TabAim {
            target: target.clone(),
            after,
            moves: plan.is_some(),
            pin,
            bounds: event.bounds,
        });
        cx.notify();
    }

    /// 拖着的标签在 `target` 上放下：按刚才记下的前后排进去（见 [`move_tab`]）。
    fn drop_on_tab(
        &mut self,
        target: &RepoEntry,
        drag: &DragTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        ui::cancel_pending_tip(window, cx);
        let after = self
            .tab_aim
            .take()
            .filter(|aim| aim.target.same_repo(target))
            .is_some_and(|aim| aim.after);
        let tabs = self.tab_spots(cx);
        let repos = scope::repos_of(self.app.read(cx), &self.host, &self.group);
        if let Some(order) = move_tab(&tabs, &repos, &drag.entry, target, after) {
            self.edit_tab_order(cx, |current| *current = order);
        }
        cx.notify();
    }

    /// 标题栏的第二行：工作区按钮、标签、收起的标签的下拉、「+」。
    pub(super) fn render_repo_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = self.tab_spots(cx);
        // 进着子仓库、工作树时按里面那个选中（固定了的子仓库的标签亮，不是它所在的仓库的）
        let current = self.shown_repo(cx);
        let active = active_index(&tabs, current.as_ref());
        let briefs: Vec<Brief> = tabs.iter().map(|tab| self.brief(&tab.entry, cx)).collect();
        let (pick, repos) = {
            let app = self.app.read(cx);
            let pick = scope::resolve(app, &self.host, &self.group);
            let repos = scope::repos_of(app, &self.host, &pick);
            (pick, repos)
        };
        let home = match &pick {
            WsPick::Workspace(id) => Some(WorkspaceKey::new(&self.host, id)),
            _ => None,
        };
        // 各个标签上的改动点、子仓库要扫过才知道：刚启动时仓库列表、连接还没好，换仓库时（`note_repo`）
        // 要的是空的，这里接着要（读过的、正在读的、没连上的 `want` 都跳过，每次画都要也不费事）
        self.scan.update(cx, |scan, cx| scan.want(&repos, cx));
        // 画哪些：上一帧量过、放不下的收起，其余的照常画（当前的、刚出现还没量过的也画）；收起的
        // 照样排在后面量宽，但不显示
        let fit = self.tab_fit.clone();
        let folded = |entry: &RepoEntry| {
            let fit = fit.borrow();
            let measured = fit.drawn.iter().any(|drawn| drawn.same_repo(entry));
            let fits = (fit.shown.as_ref())
                .is_none_or(|shown| shown.iter().any(|shown| shown.same_repo(entry)));
            measured && !fits
        };
        let visible: Vec<usize> = (0..tabs.len())
            .filter(|ix| Some(*ix) == active || !folded(&tabs[*ix].entry))
            .collect();
        let hidden: Vec<usize> = (0..tabs.len()).filter(|ix| !visible.contains(ix)).collect();
        let more = !hidden.is_empty();
        {
            let mut fit = fit.borrow_mut();
            fit.drawn = (visible.iter().chain(&hidden))
                .map(|ix| tabs[*ix].entry.clone())
                .collect();
            fit.more = more;
        }
        let mut drawn: Vec<AnyElement> = Vec::new();
        for ix in &visible {
            let (tab, brief) = (&tabs[*ix], &briefs[*ix]);
            let root = (!tab.pinned || repos.iter().all(|repo| !repo.same_repo(&tab.entry)))
                .then(|| repos.iter().find(|repo| repo.contains(&tab.entry)))
                .flatten();
            drawn.push(self.render_repo_tab(
                *ix,
                tab,
                brief,
                Some(*ix) == active,
                root,
                current.as_ref(),
                &home,
                cx,
            ));
        }
        for ix in &hidden {
            let tab =
                self.render_repo_tab(*ix, &tabs[*ix], &briefs[*ix], false, None, None, &home, cx);
            drawn.push(div().flex_none().invisible().child(tab).into_any_element());
        }
        // 量：放标签的那一块多宽（`canvas`），各个标签多宽（`on_children_prepainted`）；放得下的变了，
        // 等这一帧画完再画一次
        let room = {
            let fit = fit.clone();
            canvas(
                move |bounds, _, _| fit.borrow_mut().room = f32::from(bounds.size.width),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let measure = {
            let fit = fit.clone();
            let workspace = cx.entity().downgrade();
            let order: Vec<RepoEntry> = tabs.iter().map(|tab| tab.entry.clone()).collect();
            move |bounds: Vec<Bounds<Pixels>>, window: &mut Window, cx: &mut App| {
                let mut fit = fit.borrow_mut();
                let width_of = |entry: &RepoEntry| {
                    (fit.drawn.iter().zip(&bounds))
                        .find(|(drawn, _)| drawn.same_repo(entry))
                        .map_or(0., |(_, bounds)| f32::from(bounds.size.width))
                };
                let widths: Vec<f32> = order.iter().map(width_of).collect();
                let room = fit.room + if fit.more { MORE_WIDTH } else { 0. };
                let fits = fit_tabs(&widths, active, room, MORE_WIDTH, TAB_GAP);
                let next = (fits.len() < order.len())
                    .then(|| fits.iter().map(|ix| order[*ix].clone()).collect());
                if fit.shown != next {
                    fit.shown = next;
                    drop(fit);
                    let workspace = workspace.clone();
                    window.defer(cx, move |_, cx| {
                        workspace.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            }
        };
        let strip = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .child(room)
            .child(
                h_flex()
                    .h_full()
                    .gap(px(TAB_GAP))
                    .on_children_prepainted(measure)
                    .children(drawn),
            );
        // 收起的：连同固定没有、固定的子仓库所在的仓库（同标签上的写法，见 `render_repo_tab`）
        let hidden_tabs: Vec<HiddenTab> = hidden
            .iter()
            .map(|ix| {
                let tab = &tabs[*ix];
                let root = (!tab.pinned || repos.iter().all(|repo| !repo.same_repo(&tab.entry)))
                    .then(|| repos.iter().find(|repo| repo.contains(&tab.entry)))
                    .flatten()
                    .cloned();
                HiddenTab {
                    entry: tab.entry.clone(),
                    said: briefs[*ix].summary().join(" · "),
                    pinned: tab.pinned,
                    plain: self.opened_plain(&tab.entry, cx),
                    root,
                }
            })
            .collect();
        // 左边这一段和左栏一样宽；没有左栏时后面画一道竖线隔开
        let edge = self.side_edge(window, cx);
        let line = cx.theme().border;
        let button = self.render_ws_button(&pick, cx);
        let head = match edge {
            Some(edge) => (h_flex().flex_none())
                .w(px(edge - BAR_LEFT + 9.))
                .child(button),
            None => h_flex().flex_none().child(button).child(
                div()
                    .flex_none()
                    .w(px(1.))
                    .h(px(16.))
                    .ml(px(6.))
                    .mr(px(5.))
                    .bg(line),
            ),
        };
        h_flex()
            .flex_none()
            .h(px(TABS_HEIGHT))
            .pl(px(BAR_LEFT))
            .pr(px(12.))
            .gap(px(TAB_GAP))
            .child(head)
            .child(strip)
            .when(more, |row| {
                row.child(self.render_tabs_more(hidden_tabs, cx))
            })
            .child(self.render_add_button(home.clone(), cx))
            .into_any_element()
    }

    /// 最左边的工作区按钮：点开换工作区（全部仓库、各个工作区、未加入工作区）、新建、管理。
    fn render_ws_button(&self, pick: &WsPick, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let host = self.host.clone();
        let groups = scope::groups(app, &host);
        // 菜单里的各项：哪一组、名字、有几个仓库
        let mut choices: Vec<(WsPick, SharedString, usize)> = vec![(
            WsPick::All,
            tr("全部仓库").into(),
            scope::candidates(app, &host).len(),
        )];
        for (key, name) in &groups {
            choices.push((
                WsPick::Workspace(key.id.clone()),
                name.clone().into(),
                app.members(key).len(),
            ));
        }
        let unbound = scope::unbound(app, &host).len();
        if unbound > 0 || *pick == WsPick::Unbound {
            choices.push((WsPick::Unbound, tr("未加入工作区").into(), unbound));
        }
        let name = (choices.iter())
            .find(|(choice, ..)| choice == pick)
            .map_or_else(|| tr("未加入工作区").into(), |(_, name, _)| name.clone());
        let muted = cx.theme().muted_foreground;
        let this = cx.entity().downgrade();
        let current = pick.clone();
        let menu = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            menu = menu.min_w(px(236.));
            for (choice, name, count) in choices.iter() {
                let (this, choice, name, count) =
                    (this.clone(), choice.clone(), name.clone(), *count);
                let on = choice == current;
                menu = menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        let muted = cx.theme().muted_foreground;
                        h_flex()
                            .w_full()
                            .gap(px(9.))
                            .child(ws_icon(cx))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(ui::text_px(12.))
                                    .text_color(muted)
                                    .child(count.to_string()),
                            )
                    })
                    .checked(on)
                    .on_click(move |_, window, cx| {
                        let choice = choice.clone();
                        this.update(cx, |this, cx| this.pick_group(choice, window, cx))
                            .ok();
                    }),
                );
            }
            let (create, manage) = (this.clone(), this.clone());
            menu.separator()
                .item(
                    PopupMenuItem::new(tr("新建工作区…")).on_click(move |_, window, cx| {
                        create
                            .update(cx, |this, cx| this.new_group(window, cx))
                            .ok();
                    }),
                )
                .item(
                    PopupMenuItem::new(tr("管理仓库…")).on_click(move |_, window, cx| {
                        manage
                            .update(cx, |this, cx| this.manage_workspaces(window, cx))
                            .ok();
                    }),
                )
        };
        Button::new("tabs-ws")
            .ghost()
            .flex_none()
            .max_w(px(170.))
            .h(px(TAB_HEIGHT))
            .pl(px(8.))
            .pr(px(7.))
            .rounded(px(8.))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .child(ws_icon(cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(ui::text_px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(12.))
                            .flex_none()
                            .text_color(muted),
                    ),
            )
            .tooltip(tr("切换工作区"))
            .dropdown_menu(menu)
    }

    /// 最右边的「+」：添加仓库。
    fn render_add_button(
        &self,
        home: Option<WorkspaceKey>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let add_local = self.host == LOCAL;
        let muted = cx.theme().muted_foreground;
        div().flex_none().ml(px(3.)).child(
            Button::new("tabs-add")
                .ghost()
                .small()
                .w(px(28.))
                .h(px(28.))
                .rounded(px(7.))
                .icon(Icon::new(IconName::Plus).size(px(16.)).text_color(muted))
                .tooltip(tr("添加仓库"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                    // 看着的是工作区：加的仓库也放进来，成为一个标签
                    let item = |label: &'static str, icon: IconName, what: AddRepo| {
                        let (this, into) = (this.clone(), home.clone());
                        PopupMenuItem::new(label)
                            .icon(ui::menu_icon(icon, cx.theme().muted_foreground))
                            .on_click(move |_, window, cx| {
                                let into = into.clone();
                                this.update(cx, |this, cx| {
                                    this.manager.update(cx, |manager, cx| {
                                        manager.add_repo(what, into, window, cx)
                                    })
                                })
                                .ok();
                            })
                    };
                    let menu = match home.clone() {
                        Some(key) => {
                            let this = this.clone();
                            menu.item(
                                PopupMenuItem::new(tr("此主机上的仓库…"))
                                    .icon(ui::menu_icon(
                                        IconName::FolderGit2,
                                        cx.theme().muted_foreground,
                                    ))
                                    .on_click(move |_, window, cx| {
                                        let key = key.clone();
                                        this.update(cx, |this, cx| this.pick_into(key, window, cx))
                                            .ok();
                                    }),
                            )
                            .separator()
                        }
                        None => menu,
                    };
                    menu.item(item(
                        match add_local {
                            true => tr("添加本机仓库…"),
                            false => tr("打开仓库…"),
                        },
                        IconName::FolderSearch,
                        AddRepo::Open,
                    ))
                    .item(item(tr("克隆…"), IconName::Download, AddRepo::Clone))
                    .item(item(
                        tr("新建项目…"),
                        IconName::FolderPlus,
                        AddRepo::New,
                    ))
                }),
        )
    }

    /// 「+」里的「此主机上的仓库…」：选这台主机上还不在工作区 `key` 里的仓库，放进来并打开。
    pub(super) fn pick_into(
        &mut self,
        key: WorkspaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, host) = (self.app.clone(), self.host.clone());
        let name = app.read(cx).workspace_name(&key);
        let into = key.clone();
        let picker = cx.new(|cx| QuickOpen::new(app, host, window, cx).adding_to(into));
        cx.subscribe_in(
            &picker,
            window,
            move |this, _, event: &Picked, window, cx| {
                window.close_dialog(cx);
                let entry = event.0.clone();
                this.app.update(cx, |app, cx| {
                    app.add_to_workspace(&key, &entry, cx);
                });
                this.open_in_side(entry, window, cx);
            },
        )
        .detach();
        show_picker(picker, tf!("添加到「{name}」", name).into(), window, cx);
    }

    /// 放不下的标签收进的下拉：按钮上写收起了几个，点开列出来，点了打开。和标签上一样写出固定的子
    /// 仓库所在的仓库、带图钉；最下面「取消固定」不用先切过去。
    fn render_tabs_more(&self, hidden: Vec<HiddenTab>, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let rows: Vec<(RepoEntry, SharedString, SharedString, bool, bool)> = hidden
            .into_iter()
            .map(|tab| {
                let name = app.repo_name(&tab.entry);
                let name: SharedString = match &tab.root {
                    Some(root) => format!("{} / {name}", app.repo_name(root)).into(),
                    None => name,
                };
                (tab.entry, name, tab.said.into(), tab.pinned, tab.plain)
            })
            .collect();
        let count = rows.len();
        let this = cx.entity().downgrade();
        div().flex_none().w(px(MORE_WIDTH)).pl(px(6.)).child(
            Button::new("tabs-more")
                .ghost()
                .small()
                .w_full()
                .h(px(TAB_HEIGHT))
                .rounded(px(8.))
                .child(
                    h_flex()
                        .gap(px(3.))
                        .text_size(ui::text_px(12.5))
                        .child(format!("+{count}"))
                        .child(Icon::new(IconName::ChevronDown).size(px(12.))),
                )
                .tooltip(tr("更多仓库"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, window, cx| {
                    menu = ui::long_menu(menu.min_w(px(240.)), rows.len(), 480.);
                    for (entry, name, said, pinned, plain) in rows.iter() {
                        let (this, entry, name) = (this.clone(), entry.clone(), name.clone());
                        let (said, pinned, plain) = (said.clone(), *pinned, *plain);
                        menu = menu.item(
                            PopupMenuItem::element(move |_, cx| {
                                let muted = cx.theme().muted_foreground;
                                h_flex()
                                    .w_full()
                                    .gap(px(9.))
                                    .child(match (pinned, plain) {
                                        (true, _) => pin_mark(cx),
                                        (false, true) => plain_mark(cx),
                                        (false, false) => Icon::new(IconName::FolderGit2)
                                            .size(px(14.))
                                            .flex_none()
                                            .text_color(muted),
                                    })
                                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(ui::text_px(12.))
                                            .text_color(muted)
                                            .child(said.clone()),
                                    )
                            })
                            .on_click(move |_, window, cx| {
                                let entry = entry.clone();
                                this.update(cx, |this, cx| this.open_in_side(entry, window, cx))
                                    .ok();
                            }),
                        );
                    }
                    let pinned: Vec<(RepoEntry, SharedString)> = (rows.iter())
                        .filter(|row| row.3)
                        .map(|row| (row.0.clone(), row.1.clone()))
                        .collect();
                    if pinned.is_empty() {
                        return menu;
                    }
                    let unpin = this.clone();
                    menu.separator().submenu(
                        tr("取消固定"),
                        window,
                        cx,
                        move |mut menu, _, _| {
                            for (entry, name) in &pinned {
                                let (this, entry) = (unpin.clone(), entry.clone());
                                menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                    move |_, _, cx| {
                                        let entry = entry.clone();
                                        this.update(cx, |this, cx| this.toggle_tab_pin(entry, cx))
                                            .ok();
                                    },
                                ));
                            }
                            menu
                        },
                    )
                }),
        )
    }

    /// 一个标签：固定的图钉、名字（看着的是它的子仓库时后面带上）、有几个改动，正在做的是筷子；当前的是主色的
    /// 淡底和字，有子仓库时带「⌄」。点了打开它，右键固定、取消固定和仓库的那些操作，能拖着排。
    /// `root`：固定的子仓库所在的仓库（名字前面带上它）。
    #[allow(clippy::too_many_arguments)]
    fn render_repo_tab(
        &self,
        ix: usize,
        tab: &TabSpot,
        brief: &Brief,
        on: bool,
        root: Option<&RepoEntry>,
        current: Option<&RepoEntry>,
        home: &Option<WorkspaceKey>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let theme = cx.theme();
        let (fg, muted, hover, current_bg, act, primary) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.sidebar_accent,
            theme.link,
            theme.primary,
        );
        let repo = &tab.entry;
        let name = app.repo_name(repo);
        let root_name = root.map(|root| app.repo_name(root));
        let open_tab = self.tabs.iter().find(|open| open.entry.same_repo(repo));
        // 看着的是它的子仓库（单独打开的，或者在它里面进去的）：名字后面带上，右键可以把它固定上来
        let (inner, inner_entry): (Option<SharedString>, Option<RepoEntry>) = match (on, current) {
            (true, Some(current)) if !repo.same_repo(current) => {
                (Some(app.repo_name(current)), Some(current.clone()))
            }
            (true, _) => match open_tab {
                Some(open) => {
                    let shown = open.shown(cx);
                    let entry = shown.read(cx).entry().clone();
                    let title = open.view.read(cx).sub_title(cx);
                    (title, (!entry.same_repo(repo)).then_some(entry))
                }
                None => (None, None),
            },
            _ => (None, None),
        };
        let subs: Vec<String> = match on {
            true => self
                .scan
                .read(cx)
                .get(repo)
                .and_then(|scanned| scanned.subs.clone())
                .unwrap_or_default(),
            false => Vec::new(),
        };
        let tip_title = app.repo_tip(repo);
        let tip_body: SharedString = std::iter::once(repo.path.clone())
            .chain(brief.summary())
            .collect::<Vec<_>>()
            .join(" · ")
            .into();
        let aim_line = self
            .tab_aim
            .as_ref()
            .filter(|aim| aim.moves && aim.target.same_repo(repo) && cx.has_active_drag())
            .map(|aim| {
                let line = div()
                    .absolute()
                    .top(px(5.))
                    .bottom(px(5.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(primary);
                match aim.after {
                    true => line.right(px(-2.5)),
                    false => line.left(px(-2.5)),
                }
            });
        let label = h_flex()
            .flex_shrink(1.)
            .min_w_0()
            .gap(px(4.))
            .when_some(root_name, |label, root| {
                label.child(
                    div()
                        .flex_shrink(2.)
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(format!("{root} /")),
                )
            })
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .when(on, |name| name.font_weight(FontWeight::MEDIUM))
                    .child(name.clone()),
            )
            .when_some(inner, |label, inner| {
                label.child(
                    div()
                        .flex_shrink(2.)
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(format!("› {inner}")),
                )
            });
        let subs_button = (!subs.is_empty()).then(|| {
            let pinned = self.tab_order(cx).pinned;
            self.render_tab_subs(ix, repo, &name, subs, current, pinned, cx)
        });
        let has_subs = subs_button.is_some();
        let drag = DragTab {
            entry: repo.clone(),
            name: name.clone(),
            pinned: tab.pinned,
            workspace: cx.entity().downgrade(),
            grab: Point::default(),
        };
        let (open, aim_target, drop_target) = (repo.clone(), repo.clone(), repo.clone());
        let plain = self.opened_plain(repo, cx);
        let kind = TabKind {
            pinned: tab.pinned,
            plain,
            loose: open_tab.is_some() && !self.listed(repo, cx),
            inner: inner_entry,
        };
        let (menu_entry, menu_home) = (repo.clone(), home.clone());
        let (menu_app, menu_this) = (self.app.clone(), cx.entity().downgrade());
        h_flex()
            .id(("repo-tab", ix))
            .relative()
            .flex_none()
            .max_w(px(TAB_MAX))
            .h(px(TAB_HEIGHT))
            .pl(px(10.))
            .pr(px(if has_subs { 3. } else { 10. }))
            .gap(px(7.))
            .rounded(px(8.))
            .text_size(ui::text_px(13.))
            .cursor_pointer()
            .when(on, |tab| tab.bg(current_bg).text_color(act))
            .when(!on, |tab| {
                tab.text_color(muted).hover(|s| s.bg(hover).text_color(fg))
            })
            .children(tab.pinned.then(|| pin_mark(cx).ml(px(-2.))))
            .children(plain.then(|| plain_mark(cx).ml(px(-2.))))
            .child(label)
            .children(brief.mark(cx))
            .children(brief.busy.then(|| marks::sticks(14.)))
            .children(subs_button)
            .children(aim_line)
            .tooltip(move |window, cx| {
                ui::two_line_tip(tip_title.clone(), tip_body.clone(), window, cx)
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_in_side(open.clone(), window, cx)),
            )
            .on_drag(drag, |drag, grab, _, cx| drag.start(grab, cx))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DragTab>, _, cx| {
                    this.aim_tab(&aim_target, event, cx)
                }),
            )
            .on_drop(cx.listener(move |this, drag: &DragTab, window, cx| {
                this.drop_on_tab(&drop_target, drag, window, cx)
            }))
            .context_menu(move |menu, window, cx| {
                tab_menu(
                    menu,
                    menu_entry.clone(),
                    kind.clone(),
                    menu_home.as_ref(),
                    &menu_app,
                    &menu_this,
                    window,
                    cx,
                )
            })
            .into_any_element()
    }

    /// 当前标签上的「⌄」：它自己和它的子仓库，点了打开；最下面把子仓库固定到标签行上。
    #[allow(clippy::too_many_arguments)]
    fn render_tab_subs(
        &self,
        ix: usize,
        repo: &RepoEntry,
        name: &SharedString,
        subs: Vec<String>,
        current: Option<&RepoEntry>,
        pinned: Vec<RepoEntry>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (root, root_name, current) = (repo.clone(), name.clone(), current.cloned());
        let this = cx.entity().downgrade();
        // 标签自己点了是打开、按住是拖：在「⌄」上按下的不往上传
        div()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(("repo-tab-subs", ix))
                    .ghost()
                    .xsmall()
                    .icon(ui::icon_small(IconName::ChevronDown))
                    .tooltip(tf!("子仓库（{n}）", n = subs.len().to_string()))
                    .dropdown_menu(move |mut menu, window, cx| {
                        menu = ui::long_menu(menu.min_w(px(260.)), subs.len() + 2, 520.);
                        let at_root = current
                            .as_ref()
                            .is_some_and(|current| root.same_repo(current));
                        let (go, to) = (this.clone(), root.clone());
                        menu = menu
                            .item(
                                PopupMenuItem::new(root_name.clone())
                                    .checked(at_root)
                                    .on_click(move |_, window, cx| {
                                        let to = to.clone();
                                        go.update(cx, |this, cx| {
                                            this.open_root_in_side(to, window, cx)
                                        })
                                        .ok();
                                    }),
                            )
                            .separator();
                        let entries: Vec<(RepoEntry, SharedString, SharedString)> = subs
                            .iter()
                            .map(|relative| {
                                (
                                    fr_git::repo_scan::sub_entry(&root, relative),
                                    SharedString::from(
                                        fr_git::repo_scan::sub_name(relative).to_string(),
                                    ),
                                    SharedString::from(relative.clone()),
                                )
                            })
                            .collect();
                        for (entry, name, path) in &entries {
                            let (entry, name, path) = (entry.clone(), name.clone(), path.clone());
                            let on = current
                                .as_ref()
                                .is_some_and(|current| entry.same_repo(current));
                            let go = this.clone();
                            menu = menu.item(
                                PopupMenuItem::element(move |_, cx| sub_row(&name, &path, cx))
                                    .checked(on)
                                    .on_click(move |_, window, cx| {
                                        let entry = entry.clone();
                                        go.update(cx, |this, cx| {
                                            this.open_in_side(entry, window, cx)
                                        })
                                        .ok();
                                    }),
                            );
                        }
                        // 固定到标签行上：勾着的是固定了的，点一下固定、取消固定
                        let (pin_this, pinned) = (this.clone(), pinned.clone());
                        menu.separator().submenu(
                            tr("固定到标签栏"),
                            window,
                            cx,
                            move |mut menu, _, _| {
                                for (entry, name, path) in &entries {
                                    let (entry, name, path) =
                                        (entry.clone(), name.clone(), path.clone());
                                    let held = pinned.iter().any(|pin| pin.same_repo(&entry));
                                    let toggle = pin_this.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::element(move |_, cx| {
                                                sub_row(&name, &path, cx)
                                            })
                                            .checked(held)
                                            .on_click(move |_, _, cx| {
                                                let entry = entry.clone();
                                                toggle
                                                    .update(cx, |this, cx| {
                                                        this.toggle_tab_pin(entry, cx)
                                                    })
                                                    .ok();
                                            }),
                                        );
                                }
                                menu
                            },
                        )
                    }),
            )
    }
}

/// 子仓库菜单里的一行：图标、名字，路径和名字不一样时后面淡淡地写上路径。
fn sub_row(name: &SharedString, path: &SharedString, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .gap(px(8.))
        .child(ui::icon(IconName::FolderTree).flex_none())
        .child(
            div()
                .flex_shrink(1.)
                .min_w_0()
                .truncate()
                .child(name.clone()),
        )
        .when(path != name, |row| {
            row.child(
                div()
                    .flex_shrink(4.)
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(path.clone()),
            )
        })
}

/// 一个标签的右键菜单：固定、取消固定（看着它的子仓库时还能把子仓库固定上来），然后是仓库的那些
/// 操作。
#[allow(clippy::too_many_arguments)]
fn tab_menu(
    menu: PopupMenu,
    entry: RepoEntry,
    kind: TabKind,
    home: Option<&WorkspaceKey>,
    app: &Entity<AppState>,
    this: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (pin, pin_entry) = (this.clone(), entry.clone());
    let mut menu = menu.item(
        PopupMenuItem::new(match kind.pinned {
            true => tr("取消固定"),
            false => tr("固定"),
        })
        .on_click(move |_, _, cx| {
            let entry = pin_entry.clone();
            pin.update(cx, |this, cx| this.toggle_tab_pin(entry, cx))
                .ok();
        }),
    );
    if let Some(inner) = kind.inner {
        let name = app.read(cx).repo_name(&inner);
        let pin = this.clone();
        menu = menu.item(PopupMenuItem::new(tf!("固定「{name}」", name)).on_click(
            move |_, _, cx| {
                let entry = inner.clone();
                pin.update(cx, |this, cx| this.toggle_tab_pin(entry, cx))
                    .ok();
            },
        ));
    }
    if kind.loose {
        let (close, entry) = (this.clone(), entry.clone());
        menu = menu.item(
            PopupMenuItem::new(tr("关闭")).on_click(move |_, window, cx| {
                close
                    .update(cx, |this, cx| this.close_loose(&entry, window, cx))
                    .ok();
            }),
        );
    }
    repo_menu(
        menu.separator(),
        entry,
        kind.plain,
        home,
        app,
        this,
        window,
        cx,
    )
}

/// 一个仓库、目录（`plain`）的右键菜单（标签上的）。
#[allow(clippy::too_many_arguments)]
fn repo_menu(
    menu: PopupMenu,
    entry: RepoEntry,
    plain: bool,
    home: Option<&WorkspaceKey>,
    app: &Entity<AppState>,
    this: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (sessions, rename, split) = (this.clone(), this.clone(), this.clone());
    let path = entry.path.clone();
    let (for_sessions, for_rename, for_window) = (entry.clone(), entry.clone(), entry.clone());
    let menu = menu
        .item(
            PopupMenuItem::new(tr("查看会话")).on_click(move |_, window, cx| {
                sessions
                    .update(cx, |this, cx| {
                        this.show_terminals_of(&for_sessions, window, cx)
                    })
                    .ok();
            }),
        )
        .separator();
    let menu = match plain {
        true => menu,
        false => {
            let add = fr_ui::ws_links::plain_add(app);
            fr_ui::ws_links::context_items(menu, app, &entry, home, true, &add, window, cx)
                .separator()
        }
    };
    let menu = menu.item(
        PopupMenuItem::new(tr("在新窗口打开")).on_click(move |_, _, cx| {
            split
                .update(cx, |this, cx| {
                    let files = this.side(cx) == Some(Side::Files);
                    let host = this.host.clone();
                    this.open_window(host, Some((for_window.clone(), files)), cx);
                })
                .ok();
        }),
    );
    let menu = match plain {
        true => menu,
        false => menu.item(
            PopupMenuItem::new(tr("重命名…")).on_click(move |_, window, cx| {
                rename
                    .update(cx, |this, cx| {
                        this.rename_repo(for_rename.clone(), window, cx)
                    })
                    .ok();
            }),
        ),
    };
    let label = match plain {
        true => tr("复制路径"),
        false => tr("复制仓库路径"),
    };
    let menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
    }));
    let menu = fr_ui::mapping::entry_items(menu, app, &entry, cx);
    match plain {
        true => menu,
        false => fr_ui::plugin_commands::repo_items(menu, app, &entry, cx),
    }
}
