//! 新建会话页的上半页：顶栏正中间的工作区、转台（`session_belt.rs`）底下的名称和目录，和选仓库的弹层。
//! 工作区和转台、弹层联动。还有位置、运行环境共用的单选行。

use std::collections::HashMap;
use std::rc::Rc;

use fr_chat::chat::picker;
use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::belt;
use fr_front::board::{RepoView, SpaceView};
use fr_front::pick::LOOSE;
use fr_ui::dropper::face;
use fr_ui::machines::LOCAL;
use fr_ui::repo_pick::{self, RepoEvent, RepoGive, RepoPick};
use fr_ui::settings::{RepoEntry, WsPick};
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::belt::{BeltEvent, BeltView, color};
use super::{NewSession, NewSessionEvent, restore_entry};
use crate::workspace::scope;

/// 仓库现在的分支、几个文件改动了（会话页读过的话）。
pub type LookOf = Rc<dyn Fn(&RepoEntry, &App) -> Option<RepoLook>>;

pub struct RepoLook {
    pub branch: SharedString,
    pub changes: usize,
}

/// 一节的小标题。
pub(super) fn head(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .mt(px(14.))
        .mb(px(8.))
        .text_size(fonts::chat_px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// 单选的一行：圆圈、名字，下面一行小字。
pub(super) fn choice(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    small: impl Into<SharedString>,
    (on, enabled): (bool, bool),
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (muted, hover, active) = (theme.muted_foreground, theme.list_hover, theme.list_active);
    let (name, small) = (name.into(), small.into());
    h_flex()
        .id(id)
        .w_full()
        .min_h(px(34.))
        .px(px(10.))
        .py(px(6.))
        .gap(px(10.))
        .items_start()
        .rounded(px(9.))
        .text_size(fonts::chat_px(13.))
        .line_height(px(20.))
        .when(on, |el| el.bg(active))
        .when(enabled, |el| el.cursor_pointer())
        .when(enabled && !on, |el| el.hover(|s| s.bg(hover)))
        .when(!enabled, |el| el.opacity(0.45))
        .child(div().mt(px(2.)).child(picker::mark(on, false, cx)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(name))
                .when(!small.is_empty(), |el| {
                    el.child(
                        div()
                            .truncate()
                            .text_size(fonts::chat_px(12.5))
                            .line_height(px(18.))
                            .text_color(muted)
                            .child(small),
                    )
                }),
        )
}

/// 单选行排成几列，窗口窄了折下去。
pub(super) fn choices(rows: Vec<AnyElement>) -> Div {
    let cell = |row| {
        div()
            .w(relative(1. / 3.))
            .min_w(px(190.))
            .p(px(2.))
            .child(row)
    };
    div()
        .flex()
        .flex_wrap()
        .m(px(-2.))
        .children(rows.into_iter().map(cell))
}

/// 选的那一组：弹层、转台里的编号（[`fr_front::pick::groups`]）和存着的互换。
fn group_key(pick: &WsPick) -> String {
    match pick {
        WsPick::Workspace(id) => id.clone(),
        WsPick::Unbound => LOOSE.to_string(),
        WsPick::All | WsPick::Auto => String::new(),
    }
}

fn group_of_key(key: &str) -> WsPick {
    match key {
        "" => WsPick::All,
        LOOSE => WsPick::Unbound,
        id => WsPick::Workspace(id.to_string()),
    }
}

/// [`repo_pick::id_of`] 反过来；临时会话（空的）是 None。
fn entry_of(key: &str) -> Option<RepoEntry> {
    let (machine, path) = key.split_once('\0')?;
    Some(RepoEntry {
        server: (!machine.is_empty()).then(|| machine.to_string()),
        path: path.to_string(),
    })
}

/// 转台、弹层要列的：这台主机的仓库，用过的别的目录。编号都是 [`repo_pick::id_of`]。
struct Line {
    repos: Vec<RepoView>,
    /// 最近用过的，近的在前
    recent: Vec<String>,
    /// 名单外、总在里面的目录（「其他目录…」选的、带着进来的）
    more: Vec<String>,
    /// 各个悬停写的：名称和目录
    tips: HashMap<String, SharedString>,
}

impl NewSession {
    /// 选着的仓库（会话页照它读分支、改动）。
    pub fn repos(&self, _: &App) -> Vec<RepoEntry> {
        self.repo.iter().cloned().collect()
    }

    fn line(&self, cx: &App) -> Line {
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        let form = app.host_view(&self.host).form;
        let mut tips = HashMap::new();
        let mut view = |entry: &RepoEntry, listed: bool| {
            let key = repo_pick::id_of(entry);
            let name = app.repo_name(entry).to_string();
            tips.insert(key.clone(), format!("{name}\n{}", entry.path).into());
            let mut spaces = repo_pick::spaces_of(app, &self.host, entry);
            if spaces.is_empty() {
                spaces.push(LOOSE.to_string());
            }
            // 经这台连的别的主机上的不在它的项目里
            let stand = (entry.server.as_deref().unwrap_or(LOCAL) == self.host)
                .then(|| app.stand(&self.host, &entry.path));
            RepoView {
                path: key,
                name,
                spaces,
                listed,
                stand: stand.unwrap_or_default(),
            }
        };
        let mut repos: Vec<RepoView> = known.iter().map(|entry| view(entry, true)).collect();
        let mut recent = Vec::new();
        let used =
            (form.recent_repos.iter()).filter_map(|entry| restore_entry(entry, &known, &form));
        for entry in used {
            let key = repo_pick::id_of(&entry);
            if recent.contains(&key) {
                continue;
            }
            if !repos.iter().any(|one| one.path == key) {
                repos.push(view(&entry, false));
            }
            recent.push(key);
        }
        let mut more: Vec<String> = Vec::new();
        for entry in [self.picked.as_ref(), self.repo.as_ref()]
            .into_iter()
            .flatten()
        {
            let key = repo_pick::id_of(entry);
            if !more.contains(&key) && !repos.iter().any(|one| one.path == key) {
                tips.insert(
                    key.clone(),
                    format!("{}\n{}", app.repo_name(entry), entry.path).into(),
                );
                more.push(key);
            }
        }
        Line {
            repos,
            recent,
            more,
            tips,
        }
    }

    /// 顶栏那一排：全部、有仓库的各个工作区、未加入工作区；一个工作区都没有的是空的。
    fn spaces(&self, cx: &App) -> Vec<SpaceView> {
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        let (named, items) = repo_pick::of_repos(app, &self.host, &known);
        fr_front::pick::groups(&named, &items)
    }

    /// 打开这一页时照哪一组：上次选的，选着的仓库不在里面的换成它在的那一组。
    pub(super) fn first_space(&self, cx: &App) -> String {
        let app = self.app.read(cx);
        let last = app.host_view(&self.host).form.space;
        group_key(&scope::space_for(
            app,
            &self.host,
            self.repo.as_ref(),
            &last,
        ))
    }

    /// 仓库在不在工作区 `space` 里。
    fn in_space(&self, entry: &RepoEntry, space: &str, cx: &App) -> bool {
        let spaces = || repo_pick::spaces_of(self.app.read(cx), &self.host, entry);
        match space {
            "" => true,
            LOOSE => spaces().is_empty(),
            id => spaces().iter().any(|one| one == id),
        }
    }

    fn save_space(&mut self, space: String, cx: &mut Context<Self>) {
        self.space = space;
        let (host, pick) = (self.host.clone(), group_of_key(&self.space));
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| view.form.space = pick)
        });
    }

    /// 选了别的工作区的仓库：顶栏跟着换过去。
    pub(super) fn follow_space(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.repo.clone() else {
            return;
        };
        if self.in_space(&entry, &self.space, cx) {
            return;
        }
        let first = repo_pick::spaces_of(self.app.read(cx), &self.host, &entry)
            .into_iter()
            .next();
        self.save_space(first.unwrap_or_else(|| LOOSE.to_string()), cx);
    }

    /// 点了顶栏的工作区：选着的仓库不在里面就换成里面头一个（最近用过的），弹层开着的跟着换。
    fn set_space(&mut self, space: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.space == space {
            return;
        }
        self.save_space(space, cx);
        let out = (self.repo.as_ref()).is_some_and(|entry| !self.in_space(entry, &self.space, cx));
        if out {
            let line = self.line(cx);
            let listed = line.repos.iter().map(|repo| &repo.path);
            let first = (line.recent.iter().chain(listed))
                .filter_map(|key| entry_of(key))
                .find(|entry| self.in_space(entry, &self.space, cx));
            if let Some(entry) = first {
                self.choose_repo(entry, cx);
            }
        }
        let open = self.repos.read(cx).is_open();
        if open {
            self.repos.update(cx, |pick, cx| {
                pick.regrouped(window, cx);
                pick.focus_query(window, cx);
            });
        }
        cx.notify();
    }

    /// 顶栏正中间的工作区一排；放不下的横着滑。
    pub(super) fn render_spaces(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let spaces = self.spaces(cx);
        if spaces.is_empty() {
            return None;
        }
        let chips: Vec<_> = (spaces.into_iter().enumerate())
            .map(|(at, one)| {
                let on = one.key == self.space;
                let count = Some(one.count as usize);
                ui::pick_chip(("new-space", at), one.name, count, on, cx)
                    .test_support()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_space(one.key.clone(), window, cx)
                    }))
            })
            .collect();
        let at = self.chips.clone();
        let measure = canvas(move |bounds, _, _| at.set(bounds), |_, _, _, _| {});
        let row = h_flex()
            .relative()
            .flex_none()
            .mx_auto()
            .gap(px(3.))
            .children(chips)
            .child(measure.absolute().inset_0());
        Some(
            div()
                .id("new-spaces")
                .flex()
                .w_full()
                .overflow_x_scroll()
                .child(row)
                .into_any_element(),
        )
    }

    /// 转台照现在的名单、选着的交进去。
    pub(super) fn give_belt(&mut self, compact: bool, cx: &mut Context<Self>) {
        let line = self.line(cx);
        let on = self.repo.as_ref().map(repo_pick::id_of).unwrap_or_default();
        let tiles = belt::tiles(&line.repos, &line.recent, &self.space, &on, &line.more);
        let batch = format!("{}\n{}", self.host, self.space);
        self.belt.update(cx, |belt, cx| {
            belt.give(batch, tiles, line.tips, &on, compact, cx)
        });
    }

    pub(super) fn belt_event(
        &mut self,
        _: &Entity<BeltView>,
        event: &BeltEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let BeltEvent::Pick { key, keyed } = event;
        match entry_of(key) {
            Some(entry) => self.choose_repo(entry, cx),
            None => self.choose_repo(
                RepoEntry {
                    server: None,
                    path: String::new(),
                },
                cx,
            ),
        }
        if !keyed {
            self.focus_input(window, cx);
        }
        cx.notify();
    }

    /// 选仓库的弹层里点了什么。
    pub(super) fn repo_event(
        &mut self,
        _: &Entity<RepoPick>,
        event: &RepoEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RepoEvent::Set(chosen) => {
                let path = String::new();
                let entry = match chosen.first() {
                    Some(key) => entry_of(key),
                    None => Some(RepoEntry { server: None, path }),
                };
                if let Some(entry) = entry {
                    self.set_repo(entry, cx);
                }
                // 弹层关掉时焦点回到原来的地方；选完总回首条消息
                let view = cx.entity().downgrade();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |this, cx| this.focus_input(window, cx))
                        .ok();
                });
            }
            RepoEvent::More => cx.emit(NewSessionEvent::PickDir),
            RepoEvent::Open(_) | RepoEvent::Group(_) => {}
        }
        cx.notify();
    }

    /// 仓库现在的分支、改动；没读过的、读不了的是 None。
    pub(super) fn look(&self, entry: &RepoEntry, cx: &App) -> Option<RepoLook> {
        (self.look_of.as_ref())
            .and_then(|look_of| look_of(entry, cx))
            .filter(|look| !look.branch.is_empty())
    }

    /// 名称按钮（点了列全部仓库）和它下面写开在哪的一行。
    pub(super) fn render_name(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let name: SharedString = match &self.repo {
            Some(entry) => self.app.read(cx).repo_name(entry),
            None => tr("临时会话").into(),
        };
        let button = h_flex()
            .id("new-repo")
            .test_support()
            .aria_label(name.clone())
            .h(px(34.))
            .max_w(px(560.))
            .pl(px(13.))
            .pr(px(9.))
            .gap(px(5.))
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .text_size(ui::text_px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().min_w_0().truncate().child(name))
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(15.))
                    .flex_none()
                    .text_color(muted),
            );
        let trigger = face(button, |el, cx| el.bg(cx.theme().list_hover));
        let give = self.give_repos(cx);
        self.repos.update(cx, |pick, _| pick.give(give));
        let chips = self.chips.clone();
        let drop = RepoPick::popover(
            &self.repos,
            trigger,
            |drop| drop.center().keep(chips),
            window,
            cx,
        );
        v_flex()
            .flex_none()
            .w_full()
            .px(px(24.))
            .mt(px(6.))
            .items_center()
            .child(drop)
            .child(self.render_where(cx))
            .into_any_element()
    }

    /// 名称下面那一行：目录、分支、改动；选了新工作树的写新目录。悬停看全路径。
    fn render_where(&self, cx: &mut Context<Self>) -> AnyElement {
        let (first, more, full): (SharedString, Vec<SharedString>, Option<SharedString>) =
            match (&self.repo, self.new_tree_path(cx)) {
                (None, _) => (tr("在临时目录中打开").into(), Vec::new(), None),
                (Some(_), Some(path)) => (path.clone().into(), Vec::new(), Some(path.into())),
                (Some(entry), None) => {
                    let mut more = Vec::new();
                    if let Some(look) = self.look(entry, cx) {
                        more.push(look.branch);
                        more.push(match look.changes {
                            0 => tr("无改动").into(),
                            n => tf!("{n} 个改动", n = n.to_string()).into(),
                        });
                    }
                    let path: SharedString = entry.path.clone().into();
                    (path.clone(), more, Some(path))
                }
            };
        let said = std::iter::once(&first).chain(&more);
        let said: Vec<&str> = said.map(SharedString::as_ref).collect();
        let dot = || div().flex_none().mx(px(6.)).child("·");
        h_flex()
            .id("new-where")
            .test_support()
            .aria_label(said.join(" · "))
            .max_w(px(640.))
            .min_w_0()
            .mt(px(1.))
            .text_size(ui::text_px(12.5))
            .line_height(px(20.))
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(first))
            .children((more.into_iter()).flat_map(|text| [dot(), div().flex_none().child(text)]))
            .when_some(full, |el, full| {
                el.tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
            })
            .into_any_element()
    }

    /// 弹层里列哪些仓库；没开着的不算。
    fn give_repos(&self, cx: &App) -> RepoGive {
        let more = Some((IconName::FolderOpen, tr("其他目录…").into()));
        let chosen = self.repo.iter().map(repo_pick::id_of).collect();
        let mut give = RepoGive {
            chosen,
            one: true,
            none: Some(tr("临时会话").into()),
            more,
            within: Some(self.space.clone()),
            ..RepoGive::default()
        };
        if !self.repos.read(cx).is_open() {
            return give;
        }
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        (give.named, give.items) = repo_pick::of_repos(app, &self.host, &known);
        // 名称前面的小方块和转台同色
        let line = self.line(cx);
        let faces: HashMap<String, belt::Tile> = (belt::faces(&line.repos, &line.more).into_iter())
            .map(|tile| (tile.path.clone(), tile))
            .collect();
        give.pic = Some(Rc::new(move |key: &str, cx: &App| chip(faces.get(key), cx)));
        give
    }
}

/// 列表里名称前面的小方块；没有的是临时会话的。
fn chip(tile: Option<&belt::Tile>, cx: &App) -> AnyElement {
    let base = div()
        .flex_none()
        .size(px(22.))
        .rounded(px(6.5))
        .flex()
        .items_center()
        .justify_center();
    let Some(tile) = tile else {
        let glyph = Icon::new(IconName::MessageCircle).size(px(13.));
        return base
            .border_1()
            .border_color(cx.theme().foreground.opacity(0.22))
            .text_color(cx.theme().link)
            .child(glyph)
            .into_any_element();
    };
    base.bg(linear_gradient(
        160.,
        linear_color_stop(color(&tile.top), 0.),
        linear_color_stop(color(&tile.bottom), 1.),
    ))
    .text_color(white())
    .text_size(px(9.5))
    .line_height(px(12.))
    .font_weight(FontWeight::SEMIBOLD)
    .child(SharedString::from(tile.mono.clone()))
    .into_any_element()
}
