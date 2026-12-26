//! Git 页的顶栏（`docs/design/visual-refresh/`）：左边分支 ⌄，紧挨着获取、拉取、推送（带数字）、贮藏，
//! 最右新建会话和「⋯」。窄了先藏起按钮上的字。
//!
//! 获取、拉取、推送、贮藏是分体按钮：左边做主操作，右边 ⌄ 和右键是同一份菜单。正在做写操作时这几个
//! 按钮换成「正在…」和取消（只有联网的那一步能取消），点它看完整输出。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::menus::MenuFn;
use super::sidebar::{DraggedRef, SideSection};
use super::{RepoEvent, RepoView, ops};

/// 顶栏的高度（同会话页）
pub(super) const HEAD_HEIGHT: f32 = 48.;
/// 写操作做了这么久才把按钮换成「正在…」：一闪而过的不换
pub(super) const BUSY_AFTER: std::time::Duration = std::time::Duration::from_millis(250);
/// 顶栏右边的区域窄于这么多时，获取、拉取、推送、贮藏只留图标（和数字）
const LABELS_MIN: f32 = 760.;
/// 右边窄于这么多时，合并请求的小牌只留图标。
const MARK_MIN: f32 = 480.;
/// 分支下拉里最多列这么多个，再多的在左栏看
const BRANCH_MENU_MAX: usize = 100;

/// 顶栏上的一个分体按钮。
struct Act {
    id: &'static str,
    icon: IconName,
    label: &'static str,
    /// 按钮上的数字（待拉取、待推送）
    num: u32,
    /// 后台正在自动获取
    running: bool,
    enabled: bool,
    /// 提示：第一行、第二行（第二行可空）
    tip: (SharedString, SharedString),
    /// 图标右上角的点（上次获取失败、过期）
    dot: Option<Hsla>,
}

/// 面包屑那一行（Git、文件两页共用）：放不下时缩它，字号同顶栏。
pub(super) fn crumb_row() -> Div {
    h_flex()
        .min_w_0()
        .flex_shrink(1.)
        .gap(px(8.))
        .text_size(ui::text_px(14.))
}

impl RepoView {
    /// Git 页的顶栏。
    pub(super) fn render_head(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // 读状态失败时主区域是带「重试」的说明，顶栏的操作也先停用
        let ready = self.channel.is_some() && self.status.is_some() && self.error.is_none();
        let room = f32::from(self.viewport.width) - self.sizes(cx).sidebar;
        let busy = (self.op.clone()).filter(|_| {
            self.op_since
                .is_none_or(|since| since.elapsed() >= BUSY_AFTER)
        });
        let acts: Vec<AnyElement> = match busy {
            Some(op) => vec![self.render_busy(op, cx)],
            None if self.plain => Vec::new(),
            None => self.render_acts(ready, room >= LABELS_MIN, cx),
        };
        let more = super::more_tools("repo-more", self.head_menu(cx));
        let notes = self.render_notes_chip(cx);
        h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(4.))
            .child(self.render_crumb(cx))
            .children(self.head_mark(room < MARK_MIN, cx))
            .children(acts)
            .child(div().flex_1().min_w(px(12.)))
            .children(notes)
            .child(
                ui::head_button("repo-new-session", IconName::SquarePen, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("在此仓库中新建会话"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(RepoEvent::NewSession(this.entry.clone()))
                    })),
            )
            .child(more)
    }

    /// 获取、拉取、推送、贮藏。
    fn render_acts(&self, ready: bool, labels: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (ahead, behind) = self.ahead_behind();
        let has_changes = (self.status.as_ref()).is_some_and(|st| !st.entries.is_empty());
        let key = |id: &str| fr_ui::keymap::label(id, cx).unwrap_or_default();
        let plain = |id: &str| (SharedString::from(key(id)), SharedString::default());
        let fetch = self.fetch_brief(cx);
        let fetch_tip = match &fetch {
            Some(brief) => (
                with_key(brief.title.clone(), &key("git.fetch")),
                brief.body.clone(),
            ),
            None => plain("git.fetch"),
        };
        let fetch = Act {
            id: "fetch",
            icon: IconName::RefreshCw,
            label: tr("获取"),
            num: 0,
            running: self.auto_fetching(),
            enabled: ready,
            tip: fetch_tip,
            dot: fetch.and_then(|brief| brief.dot),
        };
        let pull = Act {
            id: "pull",
            icon: IconName::ArrowDownToLine,
            label: tr("拉取"),
            num: behind,
            running: false,
            enabled: ready,
            tip: plain("git.pull"),
            dot: None,
        };
        let push = Act {
            id: "push",
            icon: IconName::ArrowUpFromLine,
            label: tr("推送"),
            num: ahead,
            running: false,
            enabled: ready,
            tip: plain("git.push"),
            dot: None,
        };
        let stash = Act {
            id: "stash",
            icon: IconName::Layers2,
            label: tr("贮藏"),
            num: 0,
            running: false,
            enabled: ready && has_changes,
            tip: match has_changes {
                true => plain("git.stash"),
                false => (tr("没有可贮藏的改动").into(), SharedString::default()),
            },
            dot: None,
        };
        let menus = |this: &Self, cx: &mut Context<Self>| {
            [
                this.fetch_menu(cx),
                this.pull_menu(cx),
                this.push_menu(cx),
                this.stash_menu(cx),
            ]
        };
        let [m1, m2, m3, m4] = menus(self, cx);
        let [c1, c2, c3, c4] = menus(self, cx);
        vec![
            self.render_act(
                fetch,
                labels,
                (m1, c1),
                |this, window, cx| this.fetch(window, cx),
                cx,
            ),
            self.render_act(
                pull,
                labels,
                (m2, c2),
                |this, window, cx| this.pull(ops::PullMode::Default, window, cx),
                cx,
            ),
            self.render_act(
                push,
                labels,
                (m3, c3),
                |this, window, cx| this.push(window, cx),
                cx,
            ),
            self.render_act(
                stash,
                labels,
                (m4, c4),
                |this, window, cx| this.stash_dialog(window, cx),
                cx,
            ),
        ]
    }

    /// 面包屑：分支 ⌄（仓库名在窗口的标签行上）。
    fn render_crumb(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // 不是仓库的目录没有分支
        crumb_row().children((!self.plain).then(|| self.render_branch_button(cx)))
    }

    /// 面包屑最后的分支：点开切换分支、新建分支；左栏的分支拖到这里是合并或变基。
    fn render_branch_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, warning, target) = (theme.muted_foreground, theme.warning, theme.drop_target);
        // 当前分支；没有分支（分离的 HEAD、空仓库）时写清楚是哪种情况
        let (branch, detached): (SharedString, bool) = match &self.status {
            Some(st) => match (&st.branch, &st.head) {
                (Some(branch), _) => (branch.clone().into(), false),
                (None, Some(head)) => (
                    tf!("分离的 HEAD（{head}）", head = &head[..head.len().min(8)]).into(),
                    true,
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
            menu = ui::long_menu(
                menu.min_w(px(260.)),
                branches.len().min(BRANCH_MENU_MAX) + 2,
                480.,
            );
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
            menu.separator()
                .item(
                    PopupMenuItem::new(tr("新建分支…")).on_click(move |_, window, cx| {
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
            .max_w(px(260.))
            .ml(px(-10.))
            .mr(px(6.))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(
                Button::new("head-branch")
                    .ghost()
                    .h(px(30.))
                    .px(px(10.))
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
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui::text_px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(detached, |el| el.text_color(warning))
                                    .child(branch),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(12.))
                                    .flex_none()
                                    .text_color(muted),
                            ),
                    )
                    .drag_over::<DraggedRef>(move |style, _, _, _| style.bg(target))
                    .on_drop(cx.listener(|this, dragged: &DraggedRef, window, cx| {
                        this.drop_ref(dragged.clone(), window, cx)
                    }))
                    .dropdown_menu(menu),
            )
    }

    /// 顶栏上的分体按钮（原型 `.spl`）。`menu` 是 ⌄ 和右键的两份（同一份菜单建两遍）。
    fn render_act(
        &self,
        act: Act,
        labels: bool,
        (menu, context): (MenuFn, MenuFn),
        run: fn(&mut RepoView, &mut Window, &mut Context<RepoView>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover, active) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.list_active,
        );
        let dim = ui::tones(cx).dim;
        let group = SharedString::from(format!("{}-act", act.id));
        let glyph = match act.running {
            true => fr_ui::marks::sticks(15.).into_any_element(),
            false => div()
                .relative()
                .flex_none()
                .child(Icon::new(act.icon).size(px(16.)))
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
        let tip = match labels {
            true => act.tip,
            false => (with_key(act.label.into(), &act.tip.0), act.tip.1),
        };
        let open = self.channel.is_some() && !self.plain;
        let main = div()
            .id(act.id)
            .test_support()
            .aria_label(act.label)
            .h(px(30.))
            .pl(px(10.))
            .pr(px(3.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded_l(px(8.))
            .whitespace_nowrap()
            .text_size(ui::text_px(13.))
            .text_color(muted)
            .child(glyph)
            .when(labels, |row| row.child(act.label))
            .when(act.num > 0, |row| {
                row.child(
                    div()
                        .flex_none()
                        .min_w(px(17.))
                        .h(px(17.))
                        .px(px(5.))
                        .rounded(px(9.))
                        .bg(active)
                        .text_color(fg)
                        .text_size(ui::text_px(11.5))
                        .line_height(px(17.))
                        .text_center()
                        .child(act.num.to_string()),
                )
            })
            .when(!tip.0.is_empty(), |el| {
                el.tooltip(move |window, cx| match tip.1.is_empty() {
                    true => ui::tip(tip.0.clone(), window, cx),
                    false => ui::two_line_tip(tip.0.clone(), tip.1.clone(), window, cx),
                })
            })
            .map(|el| match act.enabled {
                true => (el.cursor_pointer())
                    .group_hover(group.clone(), |s| s.text_color(fg))
                    .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))),
                false => el.opacity(0.5),
            });
        let more = Button::new(SharedString::from(format!("{}-more", act.id)))
            .ghost()
            .w(px(20.))
            .h(px(30.))
            .px(px(0.))
            .rounded(px(8.))
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(11.))
                    .text_color(dim),
            )
            .disabled(!open)
            .dropdown_menu_with_anchor(Anchor::TopRight, menu);
        let act = h_flex()
            .id(group.clone())
            .group(group)
            .flex_none()
            .h(px(30.))
            .rounded(px(8.))
            .hover(|s| s.bg(hover))
            .child(main)
            .child(more);
        match open {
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

    /// 正在做的写操作：筷子、「正在…」，点了看完整输出；联网的那一步带取消。
    fn render_busy(&self, op: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let text: SharedString = tf!("正在{op}…", op = op).into();
        let tip = self.op_said().unwrap_or_else(|| text.clone());
        h_flex()
            .min_w_0()
            .h(px(30.))
            .ml(px(6.))
            .gap(px(9.))
            .child(
                h_flex()
                    .id("op-progress")
                    .min_w_0()
                    .gap(px(9.))
                    .cursor_pointer()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .hover(|s| s.text_color(fg))
                    .tooltip(move |window, cx| {
                        ui::two_line_tip(tip.clone(), tr("查看完整输出").into(), window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_output(cx)))
                    .child(fr_ui::marks::sticks(15.))
                    .child(div().min_w_0().truncate().child(text)),
            )
            // 只有联网的操作能取消：中途结束改暂存区的 git 会留下锁文件
            .when(self.op_progress.is_some(), |row| {
                row.child(
                    ui::note_button(Button::new("cancel-op").ghost(), tr("取消"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_op(cx))),
                )
            })
            .into_any_element()
    }

    /// 顶栏的「⋯」：刷新、仓库详情；在别处打开；补丁、整理、清理、作者；活动、新窗口、路径、改名、映射。
    fn head_menu(&self, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let entry = self.entry.clone();
        let app = self.app.clone();
        let plain = self.plain;
        let unlisted = self.sub_of.is_some() || self.plain;
        let running = self.activity_running();
        let dir = self.entry.path.clone();
        let server = (self.entry.server.as_deref())
            .and_then(|id| self.app.read(cx).server(id))
            .cloned();
        // 经别的主机连的（A>B）：本机连不到它，外部终端和 VS Code 都用不了
        let via = (self.entry.server.as_deref())
            .and_then(fr_ui::machines::split_relay)
            .map(|(via, _)| self.app.read(cx).machine_name(via));
        let web = self.web_menu(cx).map(std::rc::Rc::new);
        let refresh_key = fr_ui::keymap::label("refresh", cx);
        // 和命令面板里的是同几条
        let commands: std::rc::Rc<Vec<super::palette::RepoCommand>> =
            std::rc::Rc::new(super::palette::commands(Some(self), cx));
        Box::new(move |menu, window, cx| {
            let muted = cx.theme().muted_foreground;
            // 名称，行尾一段弱化的字（快捷键、个数）
            let item =
                |icon: IconName,
                 label: &'static str,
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
                    .icon(ui::menu_icon(icon, muted))
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| run(this, window, cx)).ok();
                    })
                };
            let command = {
                let (view, commands) = (view.clone(), commands.clone());
                move |id: &str| {
                    let command = commands.iter().find(|command| command.id == id)?;
                    let (view, run) = (view.clone(), command.run);
                    let item = PopupMenuItem::new(command.name.clone())
                        .disabled(command.why_not.is_some())
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| run(this, window, cx)).ok();
                        });
                    Some(item)
                }
            };
            let menu = menu
                .item(item(
                    IconName::RefreshCw,
                    tr("刷新"),
                    refresh_key.clone(),
                    |this, _, cx| this.refresh_now(cx),
                ))
                .item(item(
                    IconName::Info,
                    tr("仓库详情"),
                    None,
                    |this, _, cx| this.toggle_details(cx),
                ))
                .separator()
                .item(item(
                    IconName::SquareTerminal,
                    tr("在此新建终端"),
                    None,
                    |this, window, cx| this.new_terminal(window, cx),
                ));
            let (dir, via, server, app_open, web) = (
                dir.clone(),
                via.clone(),
                server.clone(),
                app.clone(),
                web.clone(),
            );
            let menu = menu
                .submenu_with_icon(
                    Some(ui::menu_icon(IconName::SquareArrowOutUpRight, muted)),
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
            let menu = match plain {
                true => menu,
                false => {
                    let patch = command.clone();
                    let menu = menu.submenu_with_icon(
                        Some(ui::menu_icon(IconName::FilePlusCorner, muted)),
                        tr("应用补丁"),
                        window,
                        cx,
                        move |sub, _, _| {
                            ["git.patch.apply", "git.patch.clipboard"]
                                .into_iter()
                                .filter_map(&patch)
                                .fold(sub, |sub, item| sub.item(item))
                        },
                    );
                    [
                        ("git.file_history", IconName::FileClock),
                        ("git.curate", IconName::ListOrdered),
                        ("git.sweep", IconName::BrushCleaning),
                        ("git.author", IconName::Pencil),
                    ]
                    .into_iter()
                    .filter_map(|(id, icon)| Some(command(id)?.icon(ui::menu_icon(icon, muted))))
                    .fold(menu, |menu, item| menu.item(item))
                    .separator()
                }
            };
            let (window_view, window_entry) = (view.clone(), entry.clone());
            let path = entry.path.clone();
            let menu = menu
                .item(item(
                    IconName::Activity,
                    tr("活动"),
                    (running > 0).then(|| running.to_string()),
                    |this, window, cx| this.show_activity(window, cx),
                ))
                .item(
                    PopupMenuItem::new(tr("在新窗口打开"))
                        .icon(ui::menu_icon(IconName::ExternalLink, muted))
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
                        .icon(ui::menu_icon(IconName::Copy, muted))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                        }),
                );
            // 子仓库、不是仓库的目录不在仓库列表里，没有可改的显示名称
            let menu = match unlisted {
                true => menu,
                false => {
                    let (view, entry) = (view.clone(), entry.clone());
                    let item = PopupMenuItem::new(tr("重命名…"))
                        .icon(ui::menu_icon(IconName::PencilLine, muted));
                    menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |_, cx| cx.emit(RepoEvent::Rename(entry.clone())))
                            .ok();
                    }))
                }
            };
            fr_ui::mapping::entry_items_aligned(menu, &app, &entry, cx)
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
