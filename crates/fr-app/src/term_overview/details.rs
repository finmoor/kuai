//! 会话页右边的详情面板（第五版 `.card`）：主机和目录、用编辑器打开；分支、提交、改动（没有改动时
//! 是未推送的提交）；此仓库的会话。窗口宽时排在对话右边，顶栏的按钮收起、展开（记在设置里）；
//! 窄时默认收起，点按钮浮在对话上（不记）。
//!
//! 分支和改动的文件数从仓库读（和工作区页的子仓库总览同一套读法，[`summarize`]），加上
//! `git diff --numstat HEAD` 的增删行数；读过的过 [`STALE`] 再要才重读。
//!
//! [`summarize`]: fr_git::repo::summarize

use std::collections::HashMap;
use std::time::{Duration, Instant};

use fr_git::repo::Summary;

use super::*;

/// 读过的过这么久再要就重读
const STALE: Duration = Duration::from_secs(20);
/// 详情面板的宽度
const CARD_WIDTH: f32 = 280.;
/// 右边至少这么宽，详情面板才排在对话旁边；不够就默认收起，点开时浮在上面
pub(super) const INLINE_MIN: f32 = 900.;

/// 各仓库读到的分支、改动。
#[derive(Default)]
pub(super) struct DiffStats {
    repos: HashMap<RepoEntry, Info>,
}

#[derive(Default)]
struct Info {
    summary: Option<Summary>,
    /// 改动的增、删行数；还没提交过的仓库、读不了是 None
    lines: Option<(u64, u64)>,
    /// 最近一次开始读的时候
    at: Option<Instant>,
    busy: bool,
}

/// 改了的文件加起来：增、删几行（二进制文件没有行数，不算）。
fn numstat(files: &[fr_core::repo::ChangedFile]) -> (u64, u64) {
    files.iter().fold((0, 0), |(add, del), file| {
        let count = |lines: Option<u32>| u64::from(lines.unwrap_or(0));
        (add + count(file.added), del + count(file.removed))
    })
}

impl TermOverview {
    /// 仓库现在在哪个分支（详情面板读过的话；分离头指针写提交号的前 8 位）。新建会话页用。
    pub(crate) fn branch_name(&self, entry: &RepoEntry) -> Option<SharedString> {
        let summary = self.diffstat.repos.get(entry)?.summary.as_ref()?;
        if summary.error.is_some() {
            return None;
        }
        match (&summary.branch, &summary.head) {
            (Some(branch), _) => Some(branch.clone().into()),
            (None, Some(head)) => Some(head.chars().take(8).collect::<String>().into()),
            (None, None) => None,
        }
    }
}

impl TermOverview {
    /// 详情面板讲的是哪个仓库（目录）：显示着的会话所在的，没有就是选中的。并排、归档、定时任务、
    /// 新建会话页时没有。
    pub(super) fn details_entry(&self, hub: &[RepoGroup], _: &App) -> Option<RepoEntry> {
        if self.split.is_some()
            || self.archive.is_some()
            || self.archive_page.is_some()
            || self.searching
            || self.aside.is_some()
            || self.composer.is_some()
        {
            return None;
        }
        let shown = (self.shown.as_ref())
            .and_then(|slot| row_in(hub, slot))
            .map(|row| row.entry.clone());
        shown.or_else(|| self.repo.clone())
    }

    /// 显示着的会话实际在改的工作树：对话报的（[`fr_core::agent::Info::work`]），没有的看会话开在哪个
    /// 工作树里。面板上的目录、分支、改动看它。就在仓库的主目录里时是 None。
    pub(super) fn details_work(&self, hub: &[RepoGroup]) -> Option<RepoEntry> {
        let row = (self.shown.as_ref()).and_then(|slot| row_in(hub, slot))?;
        let work = (row.talk.as_ref().map(|talk| &talk.work))
            .filter(|work| !work.is_empty())
            .unwrap_or(&row.tree);
        (!work.is_empty()).then(|| RepoEntry {
            server: row.entry.server.clone(),
            path: work.clone(),
        })
    }

    /// 详情面板现在开着没有。
    pub(super) fn details_shown(&self, cx: &App) -> bool {
        match self.details_inline {
            true => self.app.read(cx).settings.layout.details_shown,
            false => self.details_float,
        }
    }

    /// 插件的面板跟着显示着的会话；详情面板没开着的不开。
    pub(super) fn sync_panels(
        &mut self,
        hub: &[RepoGroup],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.details_shown(cx) && self.details_entry(hub, cx).is_some();
        let row = (self.shown.as_ref()).filter(|_| shown);
        let at = (row.and_then(|slot| row_in(hub, slot)))
            .map(|row| (row.id.machine.clone(), row.id.term.clone()));
        (self.panels).update(cx, |panels, cx| panels.show(at, window, cx));
    }

    /// 顶栏的按钮：收起、展开详情面板。窗口宽时记在设置里，窄时只是这一次。
    pub(super) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        match self.details_inline {
            true => self.app.update(cx, |app, cx| {
                app.edit_layout(cx, |layout| layout.details_shown = !layout.details_shown)
            }),
            false => self.details_float = !self.details_float,
        }
        cx.notify();
    }

    /// 读这个仓库用的通道：本机的直接给；主机上的要连着。
    fn details_channel(&self, entry: &RepoEntry, cx: &App) -> Option<Channel> {
        match entry.server.is_none() {
            true => Some(Channel::Local),
            false => (self.board.read(cx).conn(machine_of(entry))).map(Channel::Remote),
        }
    }

    /// 详情面板要看这个仓库：没读过、读过有一会儿了的去读（画的时候调）。
    pub(super) fn want_details(&mut self, entry: &RepoEntry, cx: &mut Context<Self>) {
        let now = Instant::now();
        let info = self.diffstat.repos.entry(entry.clone()).or_default();
        let fresh = (info.at).is_some_and(|at| now.saturating_duration_since(at) < STALE);
        if fresh || info.busy {
            return;
        }
        let Some(channel) = self.details_channel(entry, cx) else {
            return;
        };
        let info = self.diffstat.repos.entry(entry.clone()).or_default();
        info.busy = true;
        info.at = Some(now);
        let entry = entry.clone();
        cx.spawn(async move |this, cx| {
            let path = entry.path.clone();
            let summary = fr_git::repo::summarize(channel.clone(), path.clone()).await;
            // 工作区相对 HEAD（已暂存的、没暂存的都算）
            let ask = fr_core::repo::DiffAsk {
                from: Some(fr_core::repo::End::Commit("HEAD".into())),
                ..fr_core::repo::DiffAsk::new(path.clone(), fr_core::repo::End::Worktree)
            };
            let lines = (channel.repo_diff_files(&ask).await)
                .ok()
                .map(|files| numstat(&files));
            this.update(cx, |this, cx| {
                let info = this.diffstat.repos.entry(entry).or_default();
                info.summary = Some(summary);
                info.lines = lines;
                info.busy = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 面板里的一行（第五版 `.cr`），里面的东西由各行放。
    fn card_row_bare(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        let hover = cx.theme().list_hover;
        h_flex()
            .id(id)
            .w_full()
            .h(px(36.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .hover(|s| s.bg(hover))
    }

    /// 「此仓库的会话」的一行：正在看的用选中底色（同左栏）、不能点。
    fn session_row(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (hover, selected) = (theme.list_hover, theme.sidebar_accent);
        h_flex()
            .id(id)
            .w_full()
            .h(px(36.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(ROW_RADIUS))
            .when(on, |row| row.bg(selected))
            .when(!on, |row| row.cursor_pointer().hover(|s| s.bg(hover)))
    }

    /// 面板里的一行：前面一个图标。
    fn card_row(id: impl Into<ElementId>, icon: IconName, cx: &App) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        Self::card_row_bare(id, cx)
            .child(Icon::new(icon).size(px(16.)).flex_none().text_color(muted))
    }

    /// 会话在哪种运行环境里：哪种、哪一个。
    fn place_row(mark: &RunnerMark, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let tip = mark.tip.clone();
        Self::card_row_bare("details-runner", cx)
            .cursor_default()
            .test_support()
            .aria_label(mark.tip.clone())
            .child(fr_ui::kinds::mark(&mark.mark, 16., muted))
            .child(
                div()
                    .flex_none()
                    .max_w(px(150.))
                    .truncate()
                    .child(mark.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .text_color(ui::tones(cx).dim)
                    .child(mark.label.clone()),
            )
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .into_any_element()
    }

    /// 行尾的字（第五版 `.cr .end`）。
    fn card_end(cx: &App) -> Div {
        h_flex()
            .ml_auto()
            .flex_none()
            .gap(px(6.))
            .text_size(ui::text_px(12.5))
            .text_color(cx.theme().muted_foreground)
    }

    /// 详情面板。`work` 是会话实际在改的工作树（[`Self::details_work`]）：目录、打开、分支、改动
    /// 看它，「此仓库的会话」照旧按会话所在的仓库。
    pub(super) fn render_details(
        &self,
        hub: &[RepoGroup],
        home: &RepoEntry,
        work: Option<&RepoEntry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = work.unwrap_or(home);
        let theme = cx.theme();
        let (border, muted, fg, hover, success, danger) = (
            theme.border,
            theme.muted_foreground,
            theme.foreground,
            theme.secondary_hover,
            theme.success,
            theme.danger,
        );
        let shadow_float = !self.details_inline;
        let tones = ui::tones(cx);
        let git = self.is_git_repo(home, cx);
        let temp = fr_core::protocol::is_session_dir(&home.path);
        let app = self.app.read(cx);
        let host = Self::place(app, entry);
        let server = (entry.server.as_deref())
            .and_then(|id| app.server(id))
            .cloned();
        let via = (entry.server.as_deref())
            .and_then(split_relay)
            .map(|(via, _)| app.machine_name(via));
        let section = || v_flex().p(px(6.));
        // 主机和目录，「在文件页打开」
        // 在别的工作树里时只写它的目录名（整条路径开头和会话的目录一样，截断后分不出来）
        let path: SharedString = match work {
            Some(work) => {
                let trimmed = work.path.trim_end_matches('/');
                trimmed
                    .rsplit('/')
                    .next()
                    .unwrap_or(trimmed)
                    .to_string()
                    .into()
            }
            None => entry.path.clone().into(),
        };
        let files = {
            let entry = entry.clone();
            div()
                .id("details-files")
                .flex_none()
                .size(px(26.))
                .mr(px(-6.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .hover(|s| s.bg(hover).text_color(fg))
                .child(Icon::new(IconName::Folder).size(px(14.)))
                .tooltip(|window, cx| ui::tip(tr("在文件页中打开"), window, cx))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(Go::File {
                        entry: entry.clone(),
                        path: String::new(),
                        at: None,
                        dir: true,
                    });
                }))
        };
        let shown_row = (self.shown.as_ref())
            .and_then(|slot| row_in(hub, slot))
            .cloned();
        let place = shown_row.as_ref().and_then(|row| self.runner_mark(row, cx));
        let host_row = Self::card_row("details-host", IconName::Monitor, cx)
            .cursor_default()
            .child(div().flex_none().max_w(px(110.)).truncate().child(host))
            .child(
                ui::clipped("details-path", path)
                    .flex_1()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .text_color(tones.dim),
            )
            .child(files);
        // 用 VS Code 打开；箭头是别的打开方式（外部终端、资源管理器）
        let code_row = {
            let dir = entry.path.clone();
            let (open_dir, menu_dir) = (dir.clone(), dir.clone());
            let (open_server, menu_server, menu_via) =
                (server.clone(), server.clone(), via.clone());
            let app = self.app.clone();
            let disabled = via.is_some();
            let label = match &server {
                Some(_) => tr("在 VS Code 中打开（Remote-SSH）"),
                None => tr("在 VS Code 中打开"),
            };
            Self::card_row("details-code", IconName::ExternalLink, cx)
                .when(disabled, |row| row.opacity(0.5).cursor_default())
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(
                    Self::card_end(cx).child(
                        Button::new("details-open-in")
                            .ghost()
                            .xsmall()
                            .icon(ui::icon_small(IconName::ChevronDown))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                                fr_git::repo::open_in_items(
                                    menu,
                                    &menu_dir,
                                    &menu_via,
                                    &menu_server,
                                    &app,
                                    cx,
                                )
                            }),
                    ),
                )
                .when_some(via.clone(), |row, via| {
                    let tip = tf!("经由 {via} 连接的仓库不支持以上两项。", via = via);
                    row.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .when(!disabled, |row| {
                    row.on_click(move |_, window, cx| {
                        let result = match &open_server {
                            Some(server) => {
                                fr_ui::shell::open_vscode_remote(&server.destination, &open_dir)
                            }
                            None => fr_ui::shell::open_vscode(&open_dir),
                        };
                        fr_ui::shell::report(result, window, cx);
                    })
                })
        };
        // 分支、提交、改动（仓库才有）
        let git_rows = git.then(|| {
            let info = self.diffstat.repos.get(entry);
            let summary = info.and_then(|info| info.summary.as_ref());
            let lines = info.and_then(|info| info.lines);
            let go = |id: &'static str, icon: IconName, cx: &mut Context<Self>| {
                let entry = entry.clone();
                Self::card_row(id, icon, cx)
                    .tooltip(|window, cx| ui::tip(tr("在 Git 页查看"), window, cx))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Go::Repo(entry.clone()))))
            };
            let branch: SharedString = match summary {
                Some(summary) if summary.error.is_some() => tr("读取失败").into(),
                Some(summary) => match (&summary.branch, &summary.head) {
                    (Some(branch), _) => branch.clone().into(),
                    (None, Some(head)) => head.chars().take(8).collect::<String>().into(),
                    (None, None) => SharedString::default(),
                },
                None => SharedString::default(),
            };
            let changes = summary.map_or(0, |summary| summary.changes);
            let ahead = summary.map_or(0, |summary| summary.ahead);
            let (label, end): (&'static str, AnyElement) = match (summary, lines) {
                (None, _) => (tr("改动"), div().into_any_element()),
                (Some(_), Some((add, del))) if changes > 0 && add + del > 0 => (
                    tr("改动"),
                    h_flex()
                        .gap(px(6.))
                        .font_family(fr_ui::fonts::mono())
                        .child(div().text_color(success).child(format!("+{add}")))
                        .child(div().text_color(danger).child(format!("−{del}")))
                        .into_any_element(),
                ),
                (Some(_), _) if changes > 0 => (
                    tr("改动"),
                    div()
                        .child(tf!("{n} 个文件", n = changes.to_string()))
                        .into_any_element(),
                ),
                (Some(_), _) if ahead > 0 => (
                    tr("未推送"),
                    div()
                        .child(tf!("{n} 个提交", n = ahead.to_string()))
                        .into_any_element(),
                ),
                (Some(_), _) => (
                    tr("改动"),
                    div()
                        .text_color(tones.dim)
                        .child(tr("无"))
                        .into_any_element(),
                ),
            };
            section()
                .border_t_1()
                .border_color(border)
                .child(
                    (go("details-branch", IconName::GitBranch, cx).test_support())
                        .aria_label(branch.clone())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(fr_ui::fonts::mono())
                                .text_size(ui::text_px(13.))
                                .child(branch),
                        ),
                )
                .child(go("details-commit", IconName::GitCommitHorizontal, cx).child(tr("提交")))
                .child(
                    go("details-changes", IconName::FileDiff, cx)
                        .child(label)
                        .child(Self::card_end(cx).child(end)),
                )
        });
        // 显示着的会话各组由谁提供（连着对话的才有），运行环境由哪个插件提供
        let mut by: Vec<(String, String, String)> = (shown_row.as_ref())
            .and_then(|row| row.talk.as_ref())
            .map(|talk| talk.by.clone())
            .unwrap_or_default()
            .iter()
            .map(|one| {
                let (group, who) = one.shown();
                let version = match one.builtin {
                    true => String::new(),
                    false => one.version.clone(),
                };
                (group, who, version)
            })
            .collect();
        if let (Some(row), Some(mark)) = (&shown_row, &place) {
            let version = self.lacks.update(cx, |lacks, cx| {
                lacks.version(&row.id.machine, &mark.plugin, cx)
            });
            by.push((
                trc("字段", "运行环境").to_string(),
                mark.plugin.clone(),
                version,
            ));
        }
        let by = Some(by).filter(|by| !by.is_empty());
        let providers = by.map(|by| {
            section()
                .border_t_1()
                .border_color(border)
                .child(
                    h_flex()
                        .h(px(30.))
                        .px(px(10.))
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(tr("提供方")),
                )
                .children(
                    by.into_iter()
                        .enumerate()
                        .map(|(at, (group, who, version))| {
                            h_flex()
                                .id(("details-provider", at))
                                .h(px(28.))
                                .px(px(10.))
                                .gap(px(10.))
                                .child(div().flex_none().child(group))
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .justify_end()
                                        .gap(px(6.))
                                        .text_size(ui::text_px(12.5))
                                        .text_color(muted)
                                        .child(ui::clipped(("details-by", at), who))
                                        .when(!version.is_empty(), |row| {
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .font_family(fr_ui::fonts::mono())
                                                    .text_size(ui::text_px(12.))
                                                    .text_color(tones.dim)
                                                    .child(version),
                                            )
                                        }),
                                )
                        }),
                )
        });
        // 此仓库的会话（临时会话各在各的目录里，没有「此仓库」）：连正在看的这个一起、照左栏的先后
        // 列，切换会话时各行不挪；正在看的用选中底色，点了不动。只有它自己时不列
        let rows: Vec<Row> = match temp {
            true => Vec::new(),
            false => repo_in(hub, home)
                .map(|(_, rows)| {
                    // 和左栏一样：固定的在前，再按拖过的先后
                    let pins = &self.app.read(cx).settings.term_hub;
                    let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
                    pinned.into_iter().chain(own).collect()
                })
                .unwrap_or_default(),
        };
        let looking = |row: &Row| self.shown.as_ref() == Some(&row.slot());
        let sessions = rows.iter().any(|row| !looking(row)).then(|| {
            let n = rows.len().to_string();
            let head = match git {
                true => tf!("此仓库的会话 · {n}", n),
                false => tf!("此目录的会话 · {n}", n),
            };
            let mut list = section().border_t_1().border_color(border).child(
                h_flex()
                    .h(px(30.))
                    .px(px(10.))
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(head),
            );
            for (at, row) in rows.iter().enumerate() {
                let (slot, on) = (row.slot(), looking(row));
                list = list.child(
                    Self::session_row(("details-session", at), on, cx)
                        .child(fr_term::term_look::agent_icon(row, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(fr_term::term_look::term_name(row, cx)),
                        )
                        .child(self.status_badge(row, cx).ml_auto())
                        .when(!on, |el| {
                            el.on_click(cx.listener(move |this, _, window, cx| {
                                this.select_term(slot.clone(), window, cx);
                                this.type_in(window, cx);
                            }))
                        }),
                );
            }
            list
        });
        v_flex()
            .id("details-card")
            .w(px(CARD_WIDTH))
            .flex_none()
            .rounded(px(16.))
            .border_1()
            .border_color(border)
            .bg(tones.card)
            .max_h_full()
            .overflow_y_scroll()
            .text_size(ui::text_px(13.5))
            .when(shadow_float, |card| {
                let mark = fr_ui::floating::mark(px(16.)).inset(px(-1.));
                card.relative().shadow_lg().occlude().child(mark)
            })
            .child(
                section()
                    .child(host_row)
                    .children(place.map(|mark| Self::place_row(&mark, cx)))
                    .child(code_row),
            )
            .children(git_rows)
            .children((!self.panels.read(cx).is_empty()).then(|| self.panels.clone()))
            .children(providers)
            .children(sessions)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::numstat;
    use fr_core::repo::ChangedFile;

    #[test]
    fn 改动的增删行数() {
        assert_eq!(numstat(&[]), (0, 0));
        let file = |added, removed| ChangedFile {
            added,
            removed,
            ..Default::default()
        };
        let files = [
            file(Some(3), Some(1)),
            file(Some(10), Some(0)),
            file(None, None),
        ];
        assert_eq!(numstat(&files), (13, 1));
    }
}
