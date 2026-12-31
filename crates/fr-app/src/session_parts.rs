//! 新建会话页上直接摆着选的几节：小标题、仓库或目录，和位置、运行环境共用的单选行。

use std::rc::Rc;

use fr_chat::chat::picker;
use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::dropper::face;
use fr_ui::repo_pick::{self, RepoEvent, RepoGive, RepoPick};
use fr_ui::settings::{RepoEntry, SessionForm, WsPick};
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{NewSession, NewSessionEvent, restore_entry};
use crate::workspace::scope;

/// 仓库卡片下面写的：现在的分支、几个文件改动了（会话页读过的话）。
pub type LookOf = Rc<dyn Fn(&RepoEntry, &App) -> Option<RepoLook>>;

pub struct RepoLook {
    pub branch: SharedString,
    pub changes: usize,
}

/// 一节的小标题。
pub(super) fn head(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .mt(px(22.))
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

/// 先摆几个
const FIRST: usize = 4;

/// 摆着的仓库、目录：最近用过的，不够的拿列表里的补。
fn cards(known: &[RepoEntry], form: &SessionForm) -> Vec<RepoEntry> {
    let mut list: Vec<RepoEntry> = Vec::new();
    let recent = (form.recent_repos.iter()).filter_map(|entry| restore_entry(entry, known, form));
    for entry in recent.chain(known.iter().cloned()) {
        if list.len() == FIRST {
            break;
        }
        if !list.iter().any(|one| one.same_repo(&entry)) {
            list.push(entry);
        }
    }
    list
}

/// 选的那一组：弹层里的编号（[`fr_front::pick::groups`]）和存着的互换。
fn group_key(pick: &WsPick) -> String {
    match pick {
        WsPick::Workspace(id) => id.clone(),
        WsPick::Unbound => fr_front::pick::LOOSE.to_string(),
        WsPick::All | WsPick::Auto => String::new(),
    }
}

fn group_of_key(key: &str) -> WsPick {
    match key {
        "" => WsPick::All,
        fr_front::pick::LOOSE => WsPick::Unbound,
        id => WsPick::Workspace(id.to_string()),
    }
}

/// `picked`（在「其他…」里选的）、`now`（选着的）总在里面。
fn with_picked(
    mut list: Vec<RepoEntry>,
    picked: Option<&RepoEntry>,
    now: Option<&RepoEntry>,
) -> Vec<RepoEntry> {
    for entry in [picked, now].into_iter().flatten() {
        if !list.iter().any(|one| one.same_repo(entry)) {
            list.push(entry.clone());
        }
    }
    list
}

impl NewSession {
    /// 摆着的仓库、目录（会话页照它读分支、改动）。
    pub fn repos(&self, cx: &App) -> Vec<RepoEntry> {
        with_picked(self.listed(cx), self.picked.as_ref(), self.repo.as_ref())
    }

    /// 先摆出来的几个。
    fn listed(&self, cx: &App) -> Vec<RepoEntry> {
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        cards(&known, &app.host_view(&self.host).form)
    }

    /// 选仓库的弹层里点了什么。
    pub(super) fn repo_event(
        &mut self,
        pick: Entity<RepoPick>,
        event: &RepoEvent,
        cx: &mut Context<Self>,
    ) {
        let host = self.host.clone();
        match event {
            RepoEvent::Open(true) => {
                let app = self.app.read(cx);
                let last = app.host_view(&host).form.space;
                let space = scope::space_for(app, &host, self.repo.as_ref(), &last);
                pick.update(cx, |pick, _| pick.set_group(group_key(&space)));
            }
            RepoEvent::Open(false) => {}
            RepoEvent::Group(key) => {
                let space = group_of_key(key);
                self.app.update(cx, |app, cx| {
                    app.edit_host_view(&host, cx, |view| view.form.space = space)
                });
            }
            RepoEvent::Set(chosen) => {
                let all = scope::candidates(self.app.read(cx), &host);
                let one = (all.into_iter())
                    .find(|entry| chosen.first() == Some(&repo_pick::id_of(entry)));
                if let Some(entry) = one {
                    self.set_repo(entry, cx);
                }
            }
            RepoEvent::More => cx.emit(NewSessionEvent::PickDir),
        }
        cx.notify();
    }

    /// 仓库现在的分支、改动；没读过的、读不了的是 None。
    pub(super) fn look(&self, entry: &RepoEntry, cx: &App) -> Option<RepoLook> {
        (self.look_of.as_ref())
            .and_then(|look_of| look_of(entry, cx))
            .filter(|look| !look.branch.is_empty())
    }

    /// 仓库或目录：最近用过的、临时会话，别的在「其他…」里找。
    pub(super) fn render_repos(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, act) = (theme.muted_foreground, theme.link);
        let card_hover = ui::tones(cx).card_hover;
        let card = |id: ElementId, name: SharedString, small: SharedString, on: bool| {
            v_flex()
                .id(id)
                .test_support()
                .aria_label(name.clone())
                .aria_selected(on)
                .w_full()
                .px(px(13.5))
                .py(px(10.5))
                .rounded(px(12.))
                .cursor_pointer()
                .map(|el| match on {
                    true => el.picked_face(cx),
                    false => el.field_face(cx).hover(|s| s.bg(card_hover)),
                })
                .text_size(fonts::chat_px(13.5))
                .line_height(px(20.))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .when(on, |el| el.text_color(act))
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(fonts::chat_px(12.))
                        .line_height(px(18.))
                        .text_color(muted)
                        .child(small),
                )
        };
        let cell = |card: AnyElement| {
            div()
                .w(relative(0.25))
                .min_w(px(150.))
                .p(px(4.))
                .child(card)
        };
        let app = self.app.read(cx);
        let all = scope::candidates(app, &self.host).len();
        let rows: Vec<(RepoEntry, SharedString, SharedString)> = (self.repos(cx).into_iter())
            .map(|entry| {
                let small = match self.look(&entry, cx) {
                    Some(look) => {
                        let changes = match look.changes {
                            0 => tr("无改动").to_string(),
                            n => tf!("{n} 个改动", n = n.to_string()),
                        };
                        format!("{} · {changes}", look.branch)
                    }
                    None => entry.path.clone(),
                };
                let name = app.repo_name(&entry);
                (entry, name, small.into())
            })
            .collect();
        let view = cx.entity().downgrade();
        let pick = |entry: RepoEntry| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.choose_repo(entry.clone(), cx);
                    this.focus_input(window, cx);
                })
                .ok();
            }
        };
        let mut list = div().flex().flex_wrap().m(px(-4.));
        for (index, (entry, name, small)) in rows.into_iter().enumerate() {
            let on = self.repo.as_ref() == Some(&entry);
            let path = entry.path.clone();
            list = list.child(cell(
                card(("new-repo-card", index).into(), name, small, on)
                    .tooltip(move |window, cx| ui::tip(path.clone(), window, cx))
                    .on_click(pick(entry))
                    .into_any_element(),
            ));
        }
        let none = RepoEntry {
            server: None,
            path: String::new(),
        };
        let total = match all {
            0 => tr("选择目录").to_string(),
            n => tf!("共 {n} 个仓库", n = n.to_string()),
        };
        let other = card("new-repo".into(), tr("其他…").into(), total.into(), false);
        let list = list.child(cell(
            card(
                "new-repo-temp".into(),
                tr("临时会话").into(),
                tr("在临时目录中打开").into(),
                self.repo.is_none(),
            )
            .on_click(pick(none))
            .into_any_element(),
        ));
        let give = self.give_repos(cx);
        self.repos.update(cx, |pick, _| pick.give(give));
        let trigger = face(other, |el, cx| el.field_face_on(cx));
        let drop = RepoPick::popover(&self.repos, trigger, |drop| drop.fill(), window, cx);
        list.child(cell(drop.into_any_element())).into_any_element()
    }

    /// 弹层里列哪些仓库；没开着的不算。
    fn give_repos(&self, cx: &App) -> RepoGive {
        let more = Some((IconName::FolderOpen, tr("其他目录…").into()));
        let chosen = self.repo.iter().map(repo_pick::id_of).collect();
        let (named, items) = match self.repos.read(cx).is_open() {
            true => {
                let app = self.app.read(cx);
                repo_pick::of_repos(app, &self.host, &scope::candidates(app, &self.host))
            }
            false => Default::default(),
        };
        RepoGive {
            items,
            named,
            chosen,
            one: true,
            more,
            ..RepoGive::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use fr_ui::settings::{RepoEntry, SessionForm};

    use super::{cards, with_picked};

    #[test]
    fn 仓库卡片_最近的在前_不够的拿列表里的补_选着的总在里面() {
        let one = |path: &str| RepoEntry {
            server: None,
            path: path.to_string(),
        };
        let known: Vec<RepoEntry> = ["/a", "/b", "/c", "/d", "/e"].map(one).to_vec();
        let form = SessionForm {
            recent_repos: vec![one("/d"), one("/gone"), one("/b"), one("/tmp/x")],
            dirs: vec!["/tmp/x".to_string()],
            ..SessionForm::default()
        };
        let paths = |list: Vec<RepoEntry>| -> Vec<String> {
            list.into_iter().map(|entry| entry.path).collect()
        };
        assert_eq!(paths(cards(&known, &form)), ["/d", "/b", "/tmp/x", "/a"]);
        let (picked, now) = (one("/e"), one("/b"));
        let shown = cards(&known, &form);
        assert_eq!(
            paths(with_picked(shown, Some(&picked), Some(&now))),
            ["/d", "/b", "/tmp/x", "/a", "/e"]
        );
        assert!(cards(&[], &SessionForm::default()).is_empty());
    }
}
