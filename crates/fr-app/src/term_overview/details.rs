//! 会话页右边的详情面板：改动的文件；运行环境（程序、目录、分支、主机，用编辑器打开）；插件的面板；
//! 提供方；此仓库的会话。一整块圆角的面，几段之间不画线。窗口宽时排在对话右边，顶栏的按钮收起、展开
//! （记在设置里）；窄时默认收起，点按钮浮在对话上（不记）。
//!
//! 分支从仓库读（和工作区页的子仓库总览同一套读法，[`summarize`]），改动的文件是
//! `git diff --numstat HEAD`；读过的过 [`STALE`] 再要才重读。
//!
//! [`summarize`]: fr_git::repo::summarize

use fr_ui::ui::Faces as _;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use fr_git::repo::Summary;

use super::*;

/// 读过的过这么久再要就重读
const STALE: Duration = Duration::from_secs(20);
/// 详情面板的宽度
const CARD_WIDTH: f32 = 292.;
/// 改动的文件最多列几个，其余的到 Git 页看
const FILES_MAX: usize = 30;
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
    /// 改动的文件；还没提交过的仓库、读不了是 None
    files: Option<Vec<fr_core::repo::ChangedFile>>,
    /// 最近一次开始读的时候
    at: Option<Instant>,
    busy: bool,
}

impl TermOverview {
    /// 仓库现在的分支、几个文件改动了（读过的话）。新建会话页用。
    pub(super) fn repo_look(&self, entry: &RepoEntry) -> Option<crate::session_new::RepoLook> {
        let info = self.diffstat.repos.get(entry)?;
        let changed = info.files.as_ref().map_or(0, Vec::len);
        Some(crate::session_new::RepoLook {
            branch: self.branch_name(entry)?,
            changes: changed.max(info.summary.as_ref()?.changes),
        })
    }

    /// 仓库现在在哪个分支（详情面板读过的话；分离头指针写提交号的前 8 位）。
    pub(super) fn branch_name(&self, entry: &RepoEntry) -> Option<SharedString> {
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
            let files = channel.repo_diff_files(&ask).await.ok();
            this.update(cx, |this, cx| {
                let info = this.diffstat.repos.entry(entry).or_default();
                info.summary = Some(summary);
                info.files = files;
                info.busy = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 面板里的一段：小标题，右边能放链接，下面是内容。
    fn part(title: impl Into<SharedString>, end: Option<AnyElement>, cx: &App) -> Div {
        v_flex().mt(px(14.)).child(
            h_flex()
                .mb(px(3.))
                .min_h(px(20.))
                .gap(px(8.))
                .text_size(ui::text_px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(div().flex_1().min_w_0().truncate().child(title.into()))
                .children(end),
        )
    }

    /// 能收起的一段，`key` 记在设置里。收起了的（第二个是假）只有标题。
    fn folding(
        &self,
        key: &'static str,
        title: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> (Div, bool) {
        let shut = &self.app.read(cx).settings.term_hub.shut_panels;
        let open = !shut.iter().any(|one| one == key);
        let id = ElementId::Name(format!("details-fold-{key}").into());
        let head = crate::plugin_panels::fold_head(id, title, open, cx)
            .test_support()
            .on_click(cx.listener(move |this, _, _, cx| {
                crate::plugin_panels::fold(&this.app, key, cx);
                cx.notify();
            }));
        (v_flex().mt(px(14.)).child(head), open)
    }

    /// 能点的一行：悬停时底色比字宽出一点。
    fn line(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        let hover = cx.theme().list_hover;
        h_flex()
            .id(id)
            .min_h(px(32.))
            .mx(px(-8.))
            .px(px(8.))
            .gap(px(10.))
            .rounded(px(7.))
            .text_size(ui::text_px(13.))
            .cursor_pointer()
            .hover(|s| s.bg(hover))
    }

    /// 「目录　~/code/web」这样的一行：左边是什么，右边是值，放不下折行。
    fn fact(id: &'static str, label: &'static str, value: impl IntoElement, cx: &App) -> Div {
        // 英文的名称长：窄了从单词中间折断
        let width = match fr_core::i18n::lang() {
            fr_core::i18n::Lang::Zh => 52.,
            fr_core::i18n::Lang::En => 76.,
        };
        h_flex()
            .items_start()
            .gap(px(12.))
            .py(px(3.))
            .text_size(ui::text_px(13.))
            .line_height(relative(1.54))
            .child(
                div()
                    .flex_none()
                    .w(px(width))
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .id(id)
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(value),
            )
    }

    /// 改动：一个文件一行，点了到 Git 页看它。没提交过的仓库只有个数。
    fn files_part(&self, entry: &RepoEntry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let info = self.diffstat.repos.get(entry)?;
        let summary = info.summary.as_ref()?;
        let (muted, tones) = (cx.theme().muted_foreground, ui::tones(cx));
        let files = info.files.as_deref().unwrap_or_default();
        let total = files.len().max(summary.changes);
        let to_git = {
            let entry = entry.clone();
            cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(Go::Repo(entry.clone())))
        };
        if total == 0 {
            return Some(
                Self::part(tr("改动"), None, cx)
                    .child(
                        div()
                            .text_size(ui::text_px(13.))
                            .text_color(muted)
                            .child(tr("暂无改动")),
                    )
                    .into_any_element(),
            );
        }
        let (part, open) = self.folding("files", format!("{} {total}", tr("改动")), cx);
        if !open {
            return Some(part.into_any_element());
        }
        let rows =
            files.iter().take(FILES_MAX).enumerate().map(|(at, file)| {
                let (entry, path) = (entry.clone(), file.path.clone());
                let count = |mark: &str, lines: Option<u32>, color: Hsla| {
                    lines.filter(|lines| *lines > 0).map(|lines| {
                        div()
                            .flex_none()
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.))
                            .text_color(color)
                            .child(format!("{mark}{lines}"))
                    })
                };
                Self::line(("details-file", at), cx)
                    .test_support()
                    .aria_label(file.path.clone())
                    .child(ui::path_text(("details-file-path", at), &file.path, cx))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(6.))
                            .children(count("+", file.added, tones.add_fg))
                            .children(count("−", file.removed, tones.del_fg)),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(Go::Change(entry.clone(), path.clone()))
                    }))
                    .into_any_element()
            });
        let shown = files.len().min(FILES_MAX);
        let rows: Vec<AnyElement> = rows.collect();
        let rest = (total > shown).then(|| {
            let text = match shown {
                0 => tf!("{n} 个文件", n = total),
                _ => tf!("其余 {n} 个文件", n = total - shown),
            };
            h_flex().min_h(px(30.)).child(
                ui::link_text("details-files-rest", text, cx)
                    .text_size(ui::text_px(13.))
                    .on_click(to_git),
            )
        });
        Some(part.children(rows).children(rest).into_any_element())
    }

    /// 运行环境：程序、目录、分支、没推送的提交、主机，会话在哪种环境里；底下是打开目录的几种办法。
    fn place_part(
        &self,
        row: Option<&Row>,
        entry: &RepoEntry,
        work: Option<&RepoEntry>,
        git: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let dim = ui::tones(cx).dim;
        let app = self.app.read(cx);
        let host = Self::place(app, entry);
        let server = (entry.server.as_deref())
            .and_then(|id| app.server(id))
            .cloned();
        let via = (entry.server.as_deref())
            .and_then(split_relay)
            .map(|(via, _)| app.machine_name(via));
        let summary = (self.diffstat.repos.get(entry)).and_then(|info| info.summary.as_ref());
        let branch: Option<SharedString> = summary.filter(|_| git).and_then(|summary| {
            match (&summary.error, &summary.branch, &summary.head) {
                (Some(_), ..) => Some(tr("读取失败").into()),
                (None, Some(branch), _) => Some(branch.clone().into()),
                (None, None, Some(head)) => Some(head.chars().take(8).collect::<String>().into()),
                (None, None, None) => None,
            }
        });
        let ahead = summary.filter(|_| git).map_or(0, |summary| summary.ahead);
        let program = row.and_then(|row| {
            let started = row.start.as_ref().map(|start| start.name.clone());
            started
                .filter(|name| !name.is_empty())
                .or_else(|| Some(row.talk.as_ref()?.agent.label().to_string()))
        });
        let mark = row.and_then(|row| self.runner_mark(row, cx));
        let to_git = git.then(|| {
            let entry = entry.clone();
            ui::link_text("details-git", tr("在 Git 页中查看"), cx)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Go::Repo(entry.clone()))))
                .into_any_element()
        });
        let files = {
            let entry = entry.clone();
            ui::link_text("details-files", tr("在文件页中打开"), cx).on_click(cx.listener(
                move |_, _, _, cx| {
                    cx.emit(Go::File {
                        entry: entry.clone(),
                        path: String::new(),
                        at: None,
                        dir: true,
                    });
                },
            ))
        };
        // 用 VS Code 打开；箭头是别的打开方式（外部终端、资源管理器）。经由别的主机连的都不行
        let code = {
            let dir = entry.path.clone();
            let (open_server, menu_dir) = (server.clone(), dir.clone());
            let (menu_server, menu_via, app) = (server.clone(), via.clone(), self.app.clone());
            let tip = match (&via, &server) {
                (Some(via), _) => tf!("经由 {via} 连接的仓库不支持以上两项。", via = via),
                (None, Some(_)) => tr("在 VS Code 中打开（Remote-SSH）").to_string(),
                (None, None) => tr("在 VS Code 中打开").to_string(),
            };
            h_flex()
                .flex_none()
                .gap(px(2.))
                .child(
                    ui::link_text("details-code", "VS Code", cx)
                        .when(via.is_some(), |link| link.opacity(0.5))
                        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                        .when(via.is_none(), |link| {
                            link.on_click(move |_, window, cx| {
                                let result = match &open_server {
                                    Some(server) => {
                                        fr_ui::shell::open_vscode_remote(&server.destination, &dir)
                                    }
                                    None => fr_ui::shell::open_vscode(&dir),
                                };
                                fr_ui::shell::report(result, window, cx);
                            })
                        }),
                )
                .child(
                    Button::new("details-open-in")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon_small(IconName::ChevronDown))
                        .accessibility_label(tr("打开方式"))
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
                )
        };
        // 在别的工作树里时只写它的目录名（整条路径开头和会话的目录一样），悬停看全
        let full = SharedString::from(entry.path.clone());
        let path: SharedString = match work {
            Some(work) => fr_ui::settings::base_name(&work.path).to_string().into(),
            None => full.clone(),
        };
        let path = div()
            .id("details-path")
            .child(path)
            .tooltip(move |window, cx| ui::full_text_tip(full.clone(), window, cx));
        Self::part(trc("标题", "运行环境"), to_git, cx)
            .children(program.map(|name| Self::fact("details-program", tr("程序"), name, cx)))
            .child(Self::fact("details-dir", tr("目录"), path, cx))
            .children(branch.map(|branch| {
                Self::fact(
                    "details-branch-row",
                    tr("分支"),
                    {
                        div()
                            .id("details-branch")
                            .test_support()
                            .aria_label(branch.clone())
                            .child(branch)
                    },
                    cx,
                )
            }))
            .when(ahead > 0, |part| {
                let n = tf!("{n} 个提交", n = ahead.to_string());
                part.child(Self::fact("details-ahead", tr("未推送"), n, cx))
            })
            .child(Self::fact("details-host", tr("主机"), host, cx))
            .children(mark.map(|mark| {
                let tip = mark.tip.clone();
                let value = h_flex()
                    .id("details-runner")
                    .test_support()
                    .aria_label(mark.tip.clone())
                    .gap(px(6.))
                    .child(fr_ui::kinds::mark(&mark.mark, 15., muted))
                    .child(div().flex_none().child(mark.name.clone()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(dim)
                            .child(mark.label.clone()),
                    )
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx));
                Self::fact("details-runner-row", tr("环境"), value, cx)
            }))
            .child(
                h_flex()
                    .mt(px(5.))
                    .gap(px(14.))
                    .text_size(ui::text_px(12.5))
                    .child(files)
                    .child(code),
            )
            .into_any_element()
    }

    /// 显示着的会话各组由谁提供（连着对话的才有），运行环境由哪个插件提供。
    fn providers_part(&self, row: Option<&Row>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = row?;
        let talk = row.talk.as_ref().map(|talk| talk.by.clone());
        let mut by: Vec<(String, String, String)> = (talk.unwrap_or_default().iter())
            .map(|one| {
                let (group, who) = one.shown();
                let version = match one.builtin {
                    true => String::new(),
                    false => one.version.clone(),
                };
                (group, who, version)
            })
            .collect();
        if let Some(mark) = self.runner_mark(row, cx) {
            let version = self.lacks.update(cx, |lacks, cx| {
                lacks.version(&row.id.machine, &mark.plugin, cx)
            });
            let name = trc("字段", "运行环境").to_string();
            by.push((name, mark.plugin.clone(), version));
        }
        if by.is_empty() {
            return None;
        }
        let (part, open) = self.folding("providers", tr("提供方"), cx);
        if !open {
            return Some(part.into_any_element());
        }
        let muted = cx.theme().muted_foreground;
        let rows = by
            .into_iter()
            .enumerate()
            .map(|(at, (group, who, version))| {
                h_flex()
                    .id(("details-provider", at))
                    .min_h(px(26.))
                    .gap(px(10.))
                    .text_size(ui::text_px(13.))
                    .child(div().flex_none().child(group))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .justify_end()
                            .gap(px(6.))
                            .text_color(muted)
                            .child(ui::clipped(("details-by", at), who))
                            .when(!version.is_empty(), |row| {
                                row.child(
                                    div().flex_none().text_size(ui::text_px(12.)).child(version),
                                )
                            }),
                    )
            });
        let rows: Vec<_> = rows.collect();
        Some(part.children(rows).into_any_element())
    }

    /// 此仓库的会话（临时会话各在各的目录里，没有「此仓库」）：连正在看的这个一起、照左栏的先后列，切换
    /// 会话时各行不挪；正在看的用选中底色，点了不动。只有它自己时不列。
    fn sessions_part(
        &self,
        hub: &[RepoGroup],
        home: &RepoEntry,
        git: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if fr_core::protocol::is_session_dir(&home.path) {
            return None;
        }
        let (_, rows) = repo_in(hub, home)?;
        let rows: Vec<Row> = {
            // 和左栏一样：固定的在前，再按拖过的先后
            let pins = &self.app.read(cx).settings.term_hub;
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            pinned.into_iter().chain(own).collect()
        };
        let looking = |row: &Row| self.shown.as_ref() == Some(&row.slot());
        if rows.iter().all(looking) {
            return None;
        }
        let selected = cx.theme().sidebar_accent;
        let title = match git {
            true => tr("此仓库的会话"),
            false => tr("此目录的会话"),
        };
        let (mut part, open) = self.folding("sessions", title, cx);
        if !open {
            return Some(part.into_any_element());
        }
        for (at, row) in rows.iter().enumerate() {
            let (slot, on) = (row.slot(), looking(row));
            part = part.child(
                Self::line(("details-session", at), cx)
                    .test_support()
                    .aria_label(fr_term::term_look::term_name(row, cx))
                    .child(fr_term::term_look::agent_icon(row, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(fr_term::term_look::term_name(row, cx)),
                    )
                    .children(fr_term::term_look::status_cell(row, cx))
                    .when(on, |el| el.bg(selected).cursor_default())
                    .when(!on, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            this.select_term(slot.clone(), window, cx);
                            this.type_in(window, cx);
                        }))
                    }),
            );
        }
        Some(part.into_any_element())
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
        let git = self.is_git_repo(home, cx);
        let shown = (self.shown.as_ref())
            .and_then(|slot| row_in(hub, slot))
            .cloned();
        let files = match git {
            true => self.files_part(entry, cx),
            false => None,
        };
        let place = self.place_part(shown.as_ref(), entry, work, git, cx);
        let panels = (!self.panels.read(cx).is_empty()).then(|| self.panels.clone());
        let providers = self.providers_part(shown.as_ref(), cx);
        let sessions = self.sessions_part(hub, home, git, cx);
        let popover = cx.theme().popover;
        let float = !self.details_inline;
        v_flex()
            .id("details-card")
            .w(px(CARD_WIDTH))
            .h_full()
            .flex_none()
            .rounded(px(14.))
            .map(|card| match float {
                true => card.bg(popover),
                false => card.sheet_face(cx),
            })
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(20.))
            .when(float, |card| {
                let mark = fr_ui::floating::mark(px(14.));
                card.relative().shadow_lg().occlude().child(mark)
            })
            .children(files)
            .child(place)
            .children(panels)
            .children(providers)
            .children(sessions)
            .into_any_element()
    }
}
