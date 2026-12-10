//! Git 页的顶栏（`docs/design/git-files/`，同会话页第五版 `.mh`）：左边面包屑「仓库 / 分支 ⌄」，
//! 右边获取、拉取、推送（带数字）、贮藏，最右详情面板和「⋯」。窄了先藏起按钮上的字。
//!
//! 获取、拉取、推送、贮藏是分体按钮：左边做主操作，右边 ⌄ 和右键是同一份菜单；正在做时左边转圈、
//! 写「正在…」，点了看完整输出，右边换成取消（只有联网的那一步能取消）。别的写操作（提交、切换、
//! 合并……）在面包屑后面显示进度。

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::menus::MenuFn;
use super::sidebar::{DraggedRef, SideSection};
use super::{RepoEvent, RepoView, ops};
use crate::ui;

/// 顶栏的高度（同会话页）
pub(super) const HEAD_HEIGHT: f32 = 48.;
/// 顶栏右边的区域窄于这么多时，获取、拉取、推送、贮藏只留图标（和数字）
const LABELS_MIN: f32 = 760.;
/// 分支下拉里最多列这么多个，再多的在左栏看
const BRANCH_MENU_MAX: usize = 100;

/// 顶栏上的一个分体按钮。
struct Act {
    id: &'static str,
    icon: IconName,
    label: &'static str,
    /// 按钮上的数字（待拉取、待推送）
    num: Option<String>,
    /// 正在做这一项
    running: bool,
    enabled: bool,
    /// 提示：第一行、第二行（第二行可空）
    tip: (SharedString, SharedString),
    /// 图标右上角的点（上次获取失败、过期）
    dot: Option<Hsla>,
}

impl RepoView {
    /// Git 页的顶栏。
    pub(super) fn render_head(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = ui::tones(cx);
        // 读状态失败时主区域是带「重试」的说明，顶栏的操作也先停用
        let ready = self.channel.is_some() && self.status.is_some() && self.error.is_none();
        let idle = ready && self.op.is_none();
        let running = |label: &str| self.op.as_deref() == Some(label);
        let (ahead, behind) = self.ahead_behind();
        let has_changes = self
            .status
            .as_ref()
            .is_some_and(|st| !st.entries.is_empty());
        let labels = f32::from(self.viewport.width) - self.sizes(cx).sidebar >= LABELS_MIN;
        let key = |id: &str| crate::keymap::label(id, cx).unwrap_or_default();
        let fetching = running(tr("获取")) || self.auto_fetching();
        let fetch = self.fetch_brief(cx);
        let fetch_tip = match &fetch {
            Some(brief) => (
                with_key(brief.title.clone(), &key("git.fetch")),
                brief.body.clone(),
            ),
            None => (key("git.fetch").into(), SharedString::default()),
        };
        let acts = [
            Act {
                id: "fetch",
                icon: IconName::ArrowDownToDot,
                label: tr("获取"),
                num: None,
                running: fetching,
                enabled: idle,
                tip: fetch_tip,
                dot: fetch.and_then(|brief| brief.dot),
            },
            Act {
                id: "pull",
                icon: IconName::ArrowDownToLine,
                label: tr("拉取"),
                num: (behind > 0).then(|| format!("↓{behind}")),
                running: running(tr("拉取")),
                enabled: idle,
                tip: (key("git.pull").into(), SharedString::default()),
                dot: None,
            },
            Act {
                id: "push",
                icon: IconName::ArrowUpFromLine,
                label: tr("推送"),
                num: (ahead > 0).then(|| format!("↑{ahead}")),
                running: running(tr("推送")),
                enabled: idle,
                tip: (key("git.push").into(), SharedString::default()),
                dot: None,
            },
            Act {
                id: "stash",
                icon: IconName::Archive,
                label: tr("贮藏"),
                num: None,
                running: running(tr("贮藏")) || running(tr("弹出贮藏")),
                enabled: idle && has_changes,
                tip: match has_changes {
                    true => (key("git.stash").into(), SharedString::default()),
                    false => (tr("没有可贮藏的改动").into(), SharedString::default()),
                },
                dot: None,
            },
        ];
        // 不归这几个按钮的写操作：面包屑后面写进度
        let shown_op = acts.iter().any(|act| act.running);
        let pill = self
            .op
            .clone()
            .filter(|_| !shown_op)
            .map(|op| self.render_op_pill(op, cx));
        let [fetch, pull, push, stash] = acts;
        let vsep = || {
            div()
                .flex_none()
                .w(px(1.))
                .h(px(18.))
                .mx(px(6.))
                .bg(tones.line_strong)
        };
        let menus = (
            self.fetch_menu(cx),
            self.pull_menu(cx),
            self.push_menu(cx),
            self.stash_menu(cx),
        );
        let context = (
            self.fetch_menu(cx),
            self.pull_menu(cx),
            self.push_menu(cx),
            self.stash_menu(cx),
        );
        let more = super::more_tools("repo-more", self.head_menu(cx));
        let notes = self.render_notes_chip(cx);
        h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(4.))
            .child(self.render_crumb(cx))
            .children(pill)
            .child(div().flex_1().min_w(px(12.)))
            .children(notes.map(|chip| div().flex_none().mr(px(6.)).child(chip)))
            .child(self.render_act(
                fetch,
                labels,
                menus.0,
                context.0,
                |this, window, cx| this.fetch(window, cx),
                cx,
            ))
            .child(self.render_act(
                pull,
                labels,
                menus.1,
                context.1,
                |this, window, cx| this.pull(ops::PullMode::Default, window, cx),
                cx,
            ))
            .child(self.render_act(
                push,
                labels,
                menus.2,
                context.2,
                |this, window, cx| this.push(window, cx),
                cx,
            ))
            .child(vsep())
            .child(self.render_act(
                stash,
                labels,
                menus.3,
                context.3,
                |this, window, cx| this.stash_dialog(window, cx),
                cx,
            ))
            .child(vsep())
            .child(
                ui::head_button("repo-details", IconName::PanelRight, self.details_open, cx)
                    .tooltip(|window, cx| ui::tip(tr("详情面板"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_details(cx))),
            )
            .child(more)
    }

    /// 面包屑：仓库，「/」，分支 ⌄。
    fn render_crumb(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dim = ui::tones(cx).dim;
        self.render_repo_crumb(cx)
            .child(div().flex_none().text_color(dim).child("/"))
            .child(self.render_branch_button(cx))
    }

    /// 面包屑前半（Git、文件两页共用）：仓库色块、仓库名（子仓库的页面前面是根仓库，点了返回）。
    pub(super) fn render_repo_crumb(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let dim = ui::tones(cx).dim;
        let app = self.app.read(cx);
        let name = app.repo_name(&self.entry);
        let root = self.sub_of.as_ref().map(|of| of.name.clone());
        let place = format!("{}\n{}", self.place_label(cx), self.entry.path);
        let slash = || div().flex_none().text_color(dim).child("/");
        h_flex()
            .min_w_0()
            .flex_shrink(1.)
            .gap(px(8.))
            .text_size(ui::text_px(14.))
            .child(ui::repo_chip(root.as_ref().unwrap_or(&name), 17., cx))
            .when_some(root, |crumb, root| {
                crumb
                    .child(
                        div()
                            .id("head-root")
                            .flex_shrink(2.)
                            .min_w_0()
                            .max_w(px(160.))
                            .truncate()
                            .text_color(muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(fg))
                            .child(root.clone())
                            .tooltip(move |window, cx| {
                                ui::tip(tf!("返回 {name}", name = root.clone()), window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.leave_to_root(window, cx)),
                            ),
                    )
                    .child(slash())
            })
            .child(
                ui::clipped_with_tip("head-repo", name, place)
                    .flex_shrink(2.)
                    .max_w(px(240.))
                    .text_color(muted),
            )
    }

    /// 面包屑最后的分支：点开切换分支、新建分支；左栏的分支拖到这里是合并或变基。
    fn render_branch_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, accent, green) = (theme.muted_foreground, theme.primary, theme.green);
        // 当前分支；没有分支（分离的 HEAD、空仓库）时写清楚是哪种情况
        let (branch, on_branch): (SharedString, bool) = match &self.status {
            Some(st) => match (&st.branch, &st.head) {
                (Some(branch), _) => (branch.clone().into(), true),
                (None, Some(head)) => (
                    tf!("分离的 HEAD（{head}）", head = &head[..head.len().min(8)]).into(),
                    false,
                ),
                (None, None) => (tr("暂无提交").into(), false),
            },
            None => ("…".into(), false),
        };
        let branches: Vec<(String, bool)> = self
            .refs
            .branches
            .iter()
            .map(|branch| (branch.name.clone(), branch.current))
            .collect();
        let view = cx.entity().downgrade();
        let menu = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            menu = menu.min_w(px(260.)).max_h(px(480.)).scrollable(true);
            if branches.is_empty() {
                menu = menu.item(PopupMenuItem::new(tr("暂无分支")).disabled(true));
            }
            for (name, current) in branches.iter().take(BRANCH_MENU_MAX) {
                let (view, to) = (view.clone(), name.clone());
                menu = menu.item(PopupMenuItem::new(name.clone()).checked(*current).on_click(
                    move |_, window, cx| {
                        view.update(cx, |this, cx| this.checkout_branch(&to, window, cx))
                            .ok();
                    },
                ));
            }
            if branches.len() > BRANCH_MENU_MAX {
                let view = view.clone();
                let label = tf!("全部 {n} 个分支…", n = branches.len());
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.reveal_section(SideSection::Branches, window, cx)
                    })
                    .ok();
                }));
            }
            let view = view.clone();
            menu.separator().item(
                PopupMenuItem::new(tr("新建分支…"))
                    .icon(ui::icon(IconName::GitBranchPlus))
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.new_branch_dialog(window, cx))
                            .ok();
                    }),
            )
        };
        let tip = branch.clone();
        div()
            .id("head-branch-tip")
            .min_w_0()
            .flex_shrink(1.)
            .ml(px(-8.))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(
                Button::new("head-branch")
                    .ghost()
                    .h(px(30.))
                    .px(px(8.))
                    .min_w_0()
                    .flex_shrink(1.)
                    .rounded(px(8.))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(7.))
                            .child(
                                Icon::new(IconName::GitBranch)
                                    .size(px(15.))
                                    .flex_none()
                                    .text_color(if on_branch { green } else { muted }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(crate::fonts::mono())
                                    .text_size(ui::text_px(13.))
                                    .child(branch),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(12.))
                                    .flex_none()
                                    .text_color(muted),
                            ),
                    )
                    .drag_over::<DraggedRef>(move |style, _, _, _| style.bg(accent.opacity(0.22)))
                    .on_drop(cx.listener(|this, dragged: &DraggedRef, window, cx| {
                        this.drop_ref(dragged.clone(), window, cx)
                    }))
                    .dropdown_menu(menu),
            )
    }

    /// 顶栏上的分体按钮（第五版 `.act`）。
    fn render_act(
        &self,
        act: Act,
        labels: bool,
        menu: MenuFn,
        context: MenuFn,
        run: fn(&mut RepoView, &mut Window, &mut Context<RepoView>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, blue) = (theme.muted_foreground, theme.list_hover, theme.blue);
        let dim = ui::tones(cx).dim;
        let cancel = act.running && self.op_progress.is_some();
        let glyph = match act.running {
            true => Spinner::new()
                .with_size(px(15.))
                .color(blue)
                .into_any_element(),
            false => div()
                .relative()
                .flex_none()
                .child(Icon::new(act.icon).size(px(15.)).text_color(muted))
                .children(act.dot.map(|dot| {
                    div()
                        .absolute()
                        .top(px(-2.))
                        .right(px(-3.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(dot)
                }))
                .into_any_element(),
        };
        let text: SharedString = match act.running {
            true => tf!("正在{op}…", op = act.label).into(),
            false => act.label.into(),
        };
        // 正在做时提示里是进度，点了看完整输出
        let tip = match act.running {
            true => (
                self.op_said().unwrap_or_else(|| text.clone()),
                tr("查看完整输出").into(),
            ),
            false if labels => act.tip.clone(),
            false => (with_key(act.label.into(), &act.tip.0), act.tip.1.clone()),
        };
        let main = Button::new(act.id)
            .ghost()
            .h(px(30.))
            .px(px(10.))
            .rounded(px(8.))
            .disabled(!act.enabled && !act.running)
            .child(
                h_flex()
                    .gap(px(7.))
                    .text_size(ui::text_px(13.5))
                    .child(glyph)
                    .when(labels || act.running, |row| row.child(text))
                    .when_some(act.num.filter(|_| !act.running), |row, num| {
                        row.child(
                            div()
                                .text_size(ui::text_px(12.5))
                                .text_color(blue)
                                .child(num),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| match act.running {
                true => this.toggle_output(cx),
                false => run(this, window, cx),
            }));
        let main = div()
            .id(SharedString::from(format!("{}-tip", act.id)))
            .when(!tip.0.is_empty(), |el| {
                el.tooltip(move |window, cx| match tip.1.is_empty() {
                    true => ui::tip(tip.0.clone(), window, cx),
                    false => ui::two_line_tip(tip.0.clone(), tip.1.clone(), window, cx),
                })
            })
            .child(main);
        let more: Option<AnyElement> = match (act.running, cancel) {
            (true, true) => Some(
                Button::new(SharedString::from(format!("{}-cancel", act.id)))
                    .ghost()
                    .w(px(20.))
                    .h(px(30.))
                    .px(px(0.))
                    .rounded(px(8.))
                    .icon(Icon::new(IconName::X).size(px(12.)).text_color(muted))
                    .tooltip(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_op(cx)))
                    .into_any_element(),
            ),
            (true, false) => None,
            (false, _) => Some(
                Button::new(SharedString::from(format!("{}-more", act.id)))
                    .ghost()
                    .w(px(20.))
                    .h(px(30.))
                    .px(px(0.))
                    .rounded(px(8.))
                    .icon(
                        Icon::new(IconName::ChevronDown)
                            .size(px(12.))
                            .text_color(dim),
                    )
                    .disabled(!self.op.is_none() || self.channel.is_none())
                    .dropdown_menu_with_anchor(Anchor::TopRight, menu)
                    .into_any_element(),
            ),
        };
        let idle = self.op.is_none() && self.channel.is_some();
        let act = h_flex()
            .id(SharedString::from(format!("{}-act", act.id)))
            .flex_none()
            .h(px(30.))
            .rounded(px(8.))
            .hover(|s| s.bg(hover))
            .child(main)
            .children(more);
        match idle {
            true => act.context_menu(context).into_any_element(),
            false => act.into_any_element(),
        }
    }

    /// 正在做的写操作说的最后一句：联网的是 git 报的进度，提交时是钩子说的最后一行。
    fn op_said(&self) -> Option<SharedString> {
        let op = self.op.as_ref()?;
        let said = (self.op_progress.clone())
            .filter(|progress| !progress.is_empty())
            .or(self.op_live.clone().filter(|live| !live.is_empty()))?;
        Some(tf!("正在{op}：{progress}", op = op, progress = said).into())
    }

    /// 不归顶栏按钮的写操作（提交、切换、合并……）：转圈和「正在…」，点了看完整输出；联网的那一步
    /// 带取消。
    fn render_op_pill(&self, op: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, chip, hover, blue) = (
            theme.muted_foreground,
            theme.secondary,
            theme.list_hover,
            theme.blue,
        );
        let text: SharedString = tf!("正在{op}…", op = op).into();
        let tip = self.op_said().unwrap_or_else(|| text.clone());
        h_flex()
            .id("op-progress")
            .flex_none()
            .max_w(px(280.))
            .h(px(28.))
            .ml(px(8.))
            .pl(px(10.))
            .pr(px(if self.op_progress.is_some() { 3. } else { 10. }))
            .gap(px(6.))
            .rounded(px(14.))
            .bg(chip)
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .tooltip(move |window, cx| {
                ui::two_line_tip(tip.clone(), tr("查看完整输出").into(), window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_output(cx)))
            .child(Spinner::new().with_size(px(12.)).color(blue))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(text),
            )
            // 只有联网的操作能取消：中途结束改暂存区的 git 会留下锁文件
            .when(self.op_progress.is_some(), |pill| {
                pill.child(
                    Button::new("cancel-op")
                        .xsmall()
                        .label(tr("取消"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.cancel_op(cx)
                        })),
                )
            })
            .into_any_element()
    }

    /// 顶栏的「⋯」：刷新、活动、打开 ▸；在新窗口打开、复制仓库路径、重命名，映射（主机上的仓库）。
    fn head_menu(&self, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let entry = self.entry.clone();
        let app = self.app.clone();
        let is_sub = self.sub_of.is_some();
        let running = self.activity_running();
        let dir = self.entry.path.clone();
        let server = (self.entry.server.as_deref())
            .and_then(|id| self.app.read(cx).server(id))
            .cloned();
        // 经别的主机连的（A>B）：本机连不到它，外部终端和 VS Code 都用不了
        let via = (self.entry.server.as_deref())
            .and_then(crate::machines::split_relay)
            .map(|(via, _)| self.app.read(cx).machine_name(via));
        let web = self.web_menu(cx).map(std::rc::Rc::new);
        let refresh_key = crate::keymap::label("refresh", cx);
        Box::new(move |menu, window, cx| {
            // 名称，行尾一段弱化的字（快捷键、个数）
            let item =
                |label: &'static str,
                 trail: Option<String>,
                 run: fn(&mut RepoView, &mut Window, &mut Context<RepoView>)| {
                    let view = view.clone();
                    PopupMenuItem::element(move |_, cx| {
                        let muted = cx.theme().muted_foreground;
                        h_flex()
                            .w_full()
                            .gap(px(12.))
                            .child(div().flex_1().child(label))
                            .children(
                                trail
                                    .clone()
                                    .map(|trail| div().text_xs().text_color(muted).child(trail)),
                            )
                    })
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| run(this, window, cx)).ok();
                    })
                };
            let (dir, via, server, app_open, web) = (
                dir.clone(),
                via.clone(),
                server.clone(),
                app.clone(),
                web.clone(),
            );
            let menu = menu
                .item(
                    item(tr("刷新"), refresh_key.clone(), |this, _, cx| {
                        this.refresh_now(cx)
                    })
                    .icon(ui::icon(IconName::RotateCw)),
                )
                .item(
                    item(
                        tr("活动"),
                        (running > 0).then(|| running.to_string()),
                        |this, window, cx| this.show_activity(window, cx),
                    )
                    .icon(ui::icon(IconName::Activity)),
                )
                .submenu_with_icon(
                    Some(ui::icon(IconName::SquareArrowOutUpRight)),
                    tr("打开"),
                    window,
                    cx,
                    move |sub, window, cx| {
                        let sub = super::open_in_items(sub, &dir, &via, &server, &app_open, cx);
                        match &web {
                            Some(web) => web(sub, window, cx),
                            None => sub,
                        }
                    },
                )
                .separator();
            let (window_view, window_entry) = (view.clone(), entry.clone());
            let path = entry.path.clone();
            let menu = menu
                .item(
                    PopupMenuItem::new(tr("在新窗口打开"))
                        .icon(ui::icon(IconName::ExternalLink))
                        .on_click(move |_, _, cx| {
                            window_view
                                .update(cx, |_, cx| {
                                    cx.emit(RepoEvent::Window(window_entry.clone()))
                                })
                                .ok();
                        }),
                )
                .item(
                    PopupMenuItem::new(tr("复制仓库路径"))
                        .icon(ui::icon(IconName::Copy))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                        }),
                );
            // 子仓库不在仓库列表里，没有可改的显示名称
            let menu = match is_sub {
                true => menu,
                false => {
                    let (view, entry) = (view.clone(), entry.clone());
                    menu.item(PopupMenuItem::new(tr("重命名…")).on_click(move |_, _, cx| {
                        view.update(cx, |_, cx| cx.emit(RepoEvent::Rename(entry.clone())))
                            .ok();
                    }))
                }
            };
            crate::mapping::entry_items(menu, &app, &entry, cx)
        })
    }
}

/// 提示后面接上快捷键（有的话）：「上次获取：12:03（Ctrl+Shift+F）」。
fn with_key(text: SharedString, key: &str) -> SharedString {
    match (text.is_empty(), key.is_empty()) {
        (_, true) => text,
        (true, false) => key.to_string().into(),
        (false, false) => format!("{text}（{key}）").into(),
    }
}
