//! 新建会话页上直接摆着选的几节：小标题、预设、仓库或目录，和位置、运行环境共用的单选行。

use std::rc::Rc;

use fr_chat::chat::picker;
use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::fit_row::fit_row;
use fr_ui::presets::{self, Preset, program_name};
use fr_ui::settings::{RepoEntry, SessionForm, WsPick};
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, hooks, runner, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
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

/// 全部仓库里先摆几个，一个工作区里的先摆几个
const FIRST: usize = 4;
const FIRST_INSIDE: usize = 8;
/// 工作区那一行：多高、「+3」占多宽
const SPACE_HIGH: f32 = 24.;
const SPACE_MORE: f32 = 48.;

/// 摆着的仓库、目录：这一组（`inside`，全部是 None）里最近用过的，不够的拿列表里的补。
fn cards(known: &[RepoEntry], inside: Option<&[RepoEntry]>, form: &SessionForm) -> Vec<RepoEntry> {
    let most = inside.map_or(FIRST, |_| FIRST_INSIDE);
    let mut list: Vec<RepoEntry> = Vec::new();
    let recent = (form.recent_repos.iter())
        .filter_map(|entry| restore_entry(entry, known, form))
        .filter(|entry| inside.is_none_or(|all| all.iter().any(|one| one.same_repo(entry))));
    let rest = inside.unwrap_or(known).iter().cloned();
    for entry in recent.chain(rest) {
        if list.len() == most {
            break;
        }
        if !list.iter().any(|one| one.same_repo(&entry)) {
            list.push(entry);
        }
    }
    list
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

    /// 这一组仓库里先摆出来的几个。
    pub(super) fn listed(&self, cx: &App) -> Vec<RepoEntry> {
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        let form = app.host_view(&self.host).form;
        let inside =
            (self.space != WsPick::All).then(|| scope::repos_of(app, &self.host, &self.space));
        cards(&known, inside.as_deref(), &form)
    }

    /// 「仓库或目录」和同一行右边的各组仓库：全部、各个工作区、未加入工作区。放不下的收进末尾的「+3」。
    pub(super) fn repos_head(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = head(tr("仓库或目录"), cx);
        let spaces = scope::spaces(self.app.read(cx), &self.host);
        if spaces.is_empty() {
            return title.into_any_element();
        }
        let theme = cx.theme();
        let (muted, dim, act) = (theme.muted_foreground, ui::tones(cx).dim, theme.link);
        let (hover, active) = (theme.list_hover, theme.list_active);
        let on = spaces.iter().position(|(pick, ..)| *pick == self.space);
        let view = cx.entity().downgrade();
        let choose = move |pick: WsPick| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.choose_space(pick.clone(), cx);
                    this.focus_input(window, cx);
                })
                .ok();
            }
        };
        let tab = |id: ElementId| {
            h_flex()
                .id(id)
                .test_support()
                .flex_none()
                .h(px(SPACE_HIGH))
                .px(px(10.))
                .gap(px(5.))
                .rounded(px(7.))
                .text_size(fonts::chat_px(12.5))
                .cursor_pointer()
        };
        let tabs: Vec<AnyElement> = (spaces.iter().enumerate())
            .map(|(at, (pick, name, count))| {
                let on = on == Some(at);
                tab(("new-space", at).into())
                    .aria_label(name.clone())
                    .map(|el| match on {
                        true => el.bg(active).text_color(act),
                        false => el.text_color(muted).hover(|s| s.bg(hover)),
                    })
                    .child(div().max_w(px(160.)).truncate().child(name.clone()))
                    .child(div().text_color(dim).child(count.to_string()))
                    .when(!on, |el| el.on_click(choose(pick.clone())))
                    .into_any_element()
            })
            .collect();
        let more = move |hidden: Vec<usize>, _: &mut Window, _: &mut App| {
            let rows: Vec<(WsPick, String, usize)> =
                hidden.iter().map(|at| spaces[*at].clone()).collect();
            Button::new("new-space-more")
                .ghost()
                .h(px(SPACE_HIGH))
                .w(px(SPACE_MORE))
                .rounded(px(7.))
                .child(
                    h_flex()
                        .gap(px(3.))
                        .text_size(fonts::chat_px(12.5))
                        .text_color(muted)
                        .child(format!("+{}", rows.len()))
                        .child(Icon::new(IconName::ChevronDown).size(px(12.))),
                )
                .tooltip(tr("更多工作区"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let menu = ui::long_menu(menu.min_w(px(200.)), rows.len(), 420.);
                    (rows.iter()).fold(menu, |menu, (pick, name, count)| {
                        let (name, count) = (name.clone(), count.to_string());
                        menu.item(
                            PopupMenuItem::element(move |_, cx| {
                                h_flex()
                                    .id("new-space-row")
                                    .test_support()
                                    .aria_label(name.clone())
                                    .w_full()
                                    .gap(px(20.))
                                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(ui::text_px(12.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(count.clone()),
                                    )
                            })
                            .on_click(choose(pick.clone())),
                        )
                    })
                })
                .into_any_element()
        };
        h_flex()
            .mt(px(18.))
            .mb(px(6.))
            .gap(px(14.))
            .child(title.mt(px(0.)).mb(px(0.)).flex_none())
            .child(div().flex_1().min_w_0().child(fit_row(
                tabs,
                on,
                (SPACE_HIGH, 2., SPACE_MORE),
                more,
            )))
            .into_any_element()
    }

    /// 仓库现在的分支、改动；没读过的、读不了的是 None。
    pub(super) fn look(&self, entry: &RepoEntry, cx: &App) -> Option<RepoLook> {
        (self.look_of.as_ref())
            .and_then(|look_of| look_of(entry, cx))
            .filter(|look| !look.branch.is_empty())
    }

    /// 预设：点了就换成它。选着运行环境时，命令放不进去的灰着。
    pub(super) fn render_presets(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, act) = (theme.foreground, theme.muted_foreground, theme.link);
        let card_hover = ui::tones(cx).card_hover;
        let chip = |id: ElementId, on: bool, enabled: bool| {
            h_flex()
                .id(id)
                .max_w_full()
                .h(px(30.))
                .px(px(12.))
                .gap(px(7.))
                .rounded(px(15.))
                .map(|el| match on {
                    true => el.picked_face(cx).text_color(act),
                    false => el.field_face(cx).text_color(muted),
                })
                .when(enabled && !on, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(card_hover).text_color(fg))
                })
                .when(!enabled, |el| el.opacity(0.45))
        };
        let view = cx.entity().downgrade();
        let pick = |id: Option<String>| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.pick_preset(id.clone(), cx);
                    this.focus_input(window, cx);
                })
                .ok();
            }
        };
        let now = self.preset.clone();
        let chat_on = self.chat_on(cx);
        let marks = runner::on_host(self.app.read(cx), &self.target()).runners;
        let list: Vec<Preset> = presets::all(&self.target(), cx)
            .into_iter()
            .filter(|preset| preset.shown || Some(&preset.id) == now.as_ref())
            .collect();
        let mut row = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .text_size(fonts::chat_px(13.));
        for (index, preset) in list.iter().enumerate() {
            let on = now.as_ref() == Some(&preset.id);
            let bound = self.bound(preset, cx);
            let name = program_name(preset, chat_on);
            let color = presets::color(&preset.icon, preset.hue, cx);
            let inside = marks.mark(preset.runner.as_ref());
            // 悬停：命令放不进去的写原因，不然写运行的命令
            let tip: SharedString = (bound.clone()).unwrap_or_else(|| preset.run().into());
            row = row.child(
                chip(("new-preset", index).into(), on, bound.is_none())
                    .test_support()
                    .aria_label(name.clone())
                    .child(
                        presets::icon(&preset.icon)
                            .size(px(15.))
                            .flex_none()
                            .text_color(color),
                    )
                    .child(div().min_w_0().truncate().child(name))
                    .children(
                        inside.map(|mark| runner::icon(("new-preset-runner", index), &mark, cx)),
                    )
                    .when(!tip.is_empty(), |el| {
                        el.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    })
                    .when(bound.is_none() && !on, |el| {
                        el.on_click(pick(Some(preset.id.clone())))
                    }),
            );
        }
        let shell = now.is_none();
        row.child(
            chip("new-preset-shell".into(), shell, true)
                .test_support()
                .child(Icon::new(IconName::SquareTerminal).size(px(15.)))
                .child(tr("终端"))
                .when(!shell, |el| el.on_click(pick(None))),
        )
        .child(
            h_flex()
                .id("new-preset-edit")
                .h(px(30.))
                .px(px(12.))
                .text_color(act)
                .cursor_pointer()
                .child(tr("编辑预设…"))
                .on_click(|_, _, cx| hooks::host_page(hooks::HostPage::Presets, cx)),
        )
        .into_any_element()
    }

    /// 仓库或目录：最近用过的、临时会话，别的在「其他…」里找。
    pub(super) fn render_repos(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, act) = (theme.muted_foreground, theme.link);
        let card_hover = ui::tones(cx).card_hover;
        let card = |id: ElementId, name: SharedString, small: SharedString, on: bool| {
            v_flex()
                .id(id)
                .test_support()
                .aria_label(name.clone())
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
        list.child(cell(
            card(
                "new-repo-temp".into(),
                tr("临时会话").into(),
                tr("在临时目录中打开").into(),
                self.repo.is_none(),
            )
            .on_click(pick(none))
            .into_any_element(),
        ))
        .child(cell(
            card("new-repo".into(), tr("其他…").into(), total.into(), false)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(NewSessionEvent::PickRepo)))
                .into_any_element(),
        ))
        .into_any_element()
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
        assert_eq!(
            paths(cards(&known, None, &form)),
            ["/d", "/b", "/tmp/x", "/a"]
        );
        // 一个工作区里的：只有它的，用过的在前
        let mine = ["/a", "/b", "/e"].map(one);
        assert_eq!(paths(cards(&known, Some(&mine), &form)), ["/b", "/a", "/e"]);
        let (picked, now) = (one("/e"), one("/b"));
        let shown = cards(&known, None, &form);
        assert_eq!(
            paths(with_picked(shown, Some(&picked), Some(&now))),
            ["/d", "/b", "/tmp/x", "/a", "/e"]
        );
        assert!(cards(&[], None, &SessionForm::default()).is_empty());
    }
}
