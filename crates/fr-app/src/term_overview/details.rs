//! 会话页右边的详情面板：环境（主机、目录、分支、指令、记忆）；MCP 服务；改动的文件；插件的面板；提供方；
//! 此仓库的会话（后两段平时收着）。一整块圆角的面。窗口宽时排在对话右边，顶栏的按钮收起、展开（记在
//! 设置里）；窄时默认收起，点按钮浮在对话上（不记）。程序的 mod 开着面板时顶上多一排标签，见 [`about`]。
//!
//! 分支从仓库读（和工作区页的子仓库总览同一套读法，[`summarize`]），改动的文件是
//! `git diff --numstat HEAD`；读过的过 [`STALE`] 再要才重读。
//!
//! [`summarize`]: fr_git::repo::summarize
//! [`about`]: super::about

use fr_ui::ui::Faces as _;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use fr_git::repo::Summary;

use super::*;

/// 读过的过这么久再要就重读
const STALE: Duration = Duration::from_secs(20);
/// 详情面板的宽度；看着程序的面板时宽一些，左右的空
const CARD_WIDTH: f32 = 312.;
const PANE_WIDTH: f32 = 376.;
const PAD: f32 = 20.;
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
            || self.begun().is_some()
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
        let conn = match &channel {
            Channel::Local => Connection::shared_local_ready(),
            Channel::Remote(conn) => Some(conn.clone()),
        };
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
                info.busy = false;
                // 读到一半断开的不算读不了：留着原来的，连上以后再读
                if summary.error.is_some() && conn.is_none_or(|conn| !conn.is_alive()) {
                    info.at = None;
                    return;
                }
                info.summary = Some(summary);
                info.files = files;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 能收起的一段，`key` 记在设置里；`+` 开头的平时收着，记着的是点开了的。收起了的（第二个是假）
    /// 只有标题，`end` 排在标题右边。
    fn folding(
        &self,
        key: &'static str,
        title: impl Into<SharedString>,
        end: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> (Div, bool) {
        let marked = (self.app.read(cx).settings.term_hub.shut_panels.iter()).any(|one| one == key);
        let open = marked == key.starts_with('+');
        let id = ElementId::Name(format!("details-fold-{}", key.trim_start_matches('+')).into());
        let head = crate::plugin_panels::fold_head(id, title, open, cx)
            .test_support()
            .on_click(cx.listener(move |this, _, _, cx| {
                crate::plugin_panels::fold(&this.app, key, cx);
                cx.notify();
            }));
        let head = h_flex()
            .gap(px(14.))
            .child(div().flex_1().min_w_0().child(head))
            .children(end);
        (v_flex().child(head), open)
    }

    /// 一段的标题，不能收起的。
    fn title(text: impl Into<SharedString>) -> Div {
        h_flex()
            .h(px(28.))
            .text_size(ui::text_px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text.into())
    }

    /// 能点的一行：悬停时底色比字宽出一点。
    fn line(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
        let hover = cx.theme().list_hover;
        Item::line(id).cursor_pointer().hover(|s| s.bg(hover))
    }

    /// 改动：一个文件一行，点了到 Git 页看它；标题右边「提交」到 Git 页。没提交过的仓库只有个数。
    fn files_part(&self, entry: &RepoEntry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let info = self.diffstat.repos.get(entry)?;
        let summary = info.summary.as_ref()?;
        let tones = ui::tones(cx);
        let files = info.files.as_deref().unwrap_or_default();
        let total = files.len().max(summary.changes);
        if total == 0 {
            return None;
        }
        let to_git = {
            let entry = entry.clone();
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(Go::Change(entry.clone(), String::new()))
            })
        };
        let commit = Button::new("details-commit")
            .secondary()
            .small()
            .label(tr("提交"))
            .on_click(to_git)
            .into_any_element();
        let title = format!("{} {total}", tr("改动"));
        let (part, open) = self.folding("files", title, Some(commit), cx);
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
                    .min_h(px(30.))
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
            let entry = entry.clone();
            h_flex().min_h(px(30.)).child(
                ui::link_text("details-files-rest", text, cx)
                    .text_size(ui::text_px(13.))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(Go::Change(entry.clone(), String::new()))
                    })),
            )
        });
        Some(part.children(rows).children(rest).into_any_element())
    }

    /// 「环境」：主机、会话在哪种环境里、目录（点开是打开它的几种办法）、分支、指令、记忆。
    fn place_part(
        &self,
        row: Option<&Row>,
        entry: &RepoEntry,
        git: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let host = Self::place(self.app.read(cx), entry);
        let runner = row.and_then(|row| self.runner_mark(row, cx)).map(|mark| {
            let tip = mark.tip.clone();
            Item::line("details-runner")
                .test_support()
                .aria_label(mark.tip.clone())
                .child(fr_ui::kinds::mark(&mark.mark, ICON, muted))
                .child(div().flex_none().child(mark.name.clone()))
                .child(div().flex_1())
                .child(Item::end(mark.label.clone(), cx).min_w_0().truncate())
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        });
        let about = row.filter(|row| row.talk.is_some());
        let about = about.and_then(|row| self.about_of(&row.id));
        let rules = about.filter(|about| !about.rules.is_empty()).map(|about| {
            let count = about.rules.iter().filter(|rule| rule.exists).count();
            let end = match count {
                0 => tr("未设置").to_string(),
                _ => count.to_string(),
            };
            Self::line("details-rules", cx)
                .test_support()
                .aria_label(tr("指令"))
                .child(Item::icon(IconName::StickyNote, cx))
                .child(div().flex_1().child(tr("指令")))
                .child(Item::end(end, cx))
                .on_click(cx.listener(|this, _, window, cx| this.open_rules(window, cx)))
        });
        let memory = row.filter(|_| about.is_some()).and_then(|row| {
            let end = self.memory_end(&row.id, cx)?;
            let line = Self::line("details-memory", cx)
                .test_support()
                .aria_label(format!("{} {end}", tr("记忆")))
                .child(Item::icon(IconName::Brain, cx))
                .child(div().flex_1().child(tr("记忆")))
                .child(Item::end(end, cx))
                .on_click(cx.listener(|this, _, window, cx| this.open_memory(window, cx)));
            Some(line)
        });
        v_flex()
            .child(Self::title(tr("环境")))
            .child(
                Item::line("details-host")
                    .test_support()
                    .aria_label(host.clone())
                    .child(Item::icon(IconName::Laptop, cx))
                    .child(ui::clipped("details-host-name", host).flex_1()),
            )
            .children(runner)
            .child(self.dir_item(entry, cx))
            .children(git.then(|| self.branch_item(entry, cx)).flatten())
            .children(rules)
            .children(memory)
            .into_any_element()
    }

    /// 分支，右边是没推送的个数；点了到 Git 页。
    fn branch_item(&self, entry: &RepoEntry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let summary = self.diffstat.repos.get(entry)?.summary.as_ref()?;
        let branch: SharedString = match summary.error.is_some() {
            true => tr("读取失败").into(),
            false => self.branch_name(entry)?,
        };
        let ahead = (summary.ahead > 0).then(|| {
            let tip = SharedString::from(tf!("{n} 个提交未推送", n = summary.ahead));
            Item::end(format!("↑{}", summary.ahead), cx)
                .id("details-ahead")
                .test_support()
                .aria_label(tip.clone())
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        });
        let entry = entry.clone();
        Some(
            Self::line("details-branch", cx)
                .test_support()
                .aria_label(branch.clone())
                .child(Item::icon(IconName::GitBranch, cx))
                .child(ui::clipped("details-branch-name", branch).flex_1())
                .children(ahead)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Go::Repo(entry.clone()))))
                .into_any_element(),
        )
    }

    /// 目录：名字和上一层，点开是菜单。
    fn dir_item(&self, entry: &RepoEntry, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let side = fr_ui::runner::on_host(app, machine_of(entry));
        let full = fr_core::dir::spell(&entry.path, &side.home, side.windows);
        let (up, name) = match full.trim_end_matches(['/', '\\']).rfind(['/', '\\']) {
            Some(at) => (full[..at.max(1)].to_string(), full[at + 1..].to_string()),
            None => (String::new(), full.clone()),
        };
        let server = (entry.server.as_deref())
            .and_then(|id| app.server(id))
            .cloned();
        let via = (entry.server.as_deref())
            .and_then(split_relay)
            .map(|(via, _)| app.machine_name(via));
        let (view, app) = (cx.entity().downgrade(), self.app.clone());
        let (entry, path) = (entry.clone(), full.clone());
        let item = Item {
            name: name.into(),
            more: up.into(),
            full: full.into(),
            open: false,
            style: StyleRefinement::default(),
            base: div().id("details-dir"),
        };
        item.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
            let to_files = {
                let (view, entry) = (view.clone(), entry.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    view.update(cx, |_, cx| {
                        cx.emit(Go::File {
                            entry: entry.clone(),
                            path: String::new(),
                            at: None,
                            dir: true,
                        })
                    })
                    .ok();
                }
            };
            let to_term = {
                let (view, entry) = (view.clone(), entry.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| {
                        this.new_terminal_in(entry.clone(), String::new(), None, window, cx)
                    })
                    .ok();
                }
            };
            let path = path.clone();
            let menu = menu
                .item(PopupMenuItem::new(tr("在文件页中打开")).on_click(to_files))
                .item(PopupMenuItem::new(tr("在此新建终端")).on_click(to_term))
                .item(
                    PopupMenuItem::new(tr("复制路径")).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                    }),
                )
                .separator();
            fr_git::repo::open_in_items(menu, &entry.path, &via, &server, &app, cx)
        })
        .into_any_element()
    }

    /// 会话的程序连着的 MCP 服务，点一行看它的状态。
    fn servers_part(&self, row: Option<&Row>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = row.filter(|row| row.talk.is_some())?;
        let about = self.about_of(&row.id)?;
        if about.servers.is_empty() {
            return None;
        }
        let (warning, muted) = (cx.theme().warning, cx.theme().muted_foreground);
        let late = about.late.then(|| self.late_strip(row, cx));
        let rows = about.servers.iter().enumerate().map(|(at, server)| {
            let name = server.name.clone();
            Self::line(("details-mcp", at), cx)
                .test_support()
                .aria_label(server.name.clone())
                .child(fr_ui::logo::tile(&server.mark, 18., cx).mx(px(-1.5)))
                .child(ui::clipped(("details-mcp-name", at), server.name.clone()).flex_shrink(1.))
                // 从哪来，放不下时先截它
                .child(
                    ui::clipped(("details-mcp-from", at), server.from.clone())
                        .flex_1()
                        .flex_shrink(4.)
                        .text_size(ui::text_px(12.))
                        .text_color(muted),
                )
                .child(match server.warn {
                    false => Item::end(server.state.clone(), cx).into_any_element(),
                    // 没带上的原因可能很长：最多占一半多，点开看全文
                    true => ui::clipped(("details-mcp-why", at), server.state.clone())
                        .test_support()
                        .aria_label(server.state.clone())
                        .flex_shrink(1.)
                        .max_w(relative(0.6))
                        .text_size(ui::text_px(12.5))
                        .text_color(warning)
                        .into_any_element(),
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.server_dialog(&name, window, cx)),
                )
        });
        let rows: Vec<_> = rows.collect();
        let part = v_flex()
            .child(Self::title(tr("MCP 服务")))
            .children(late)
            .children(rows);
        Some(part.into_any_element())
    }

    /// MCP 服务的清单改过，会话带着的还是旧的那份：重启会话后生效。正在干活的先不给按钮。
    fn late_strip(&self, row: &Row, cx: &mut Context<Self>) -> Div {
        let busy = row.talk.as_ref().is_some_and(|talk| talk.status.busy());
        let id = row.id.clone();
        let text = tr("更改在重启会话后生效");
        let restart = (!busy).then(|| {
            Button::new("details-restart")
                .secondary()
                .small()
                .flex_none()
                .label(tr("重启会话"))
                .loading(self.restarting(&id))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.restart_session(&id, window, cx)),
                )
        });
        h_flex()
            .w_full()
            .mb(px(6.))
            .min_h(px(38.))
            .pl(px(12.))
            .pr(px(6.))
            .py(px(5.))
            .gap(px(8.))
            .rounded(px(10.))
            .card_face(cx)
            .text_size(ui::text_px(12.5))
            .child(
                div()
                    .id("details-late")
                    .test_support()
                    .aria_label(text)
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(text),
            )
            .children(restart)
    }

    /// 存了指令、改了记忆以后右侧栏再问一次。
    fn when_changed(cx: &mut Context<Self>) -> crate::session_notes::Changed {
        let view = cx.entity().downgrade();
        Rc::new(move |cx| drop(view.update(cx, |this, cx| this.about_again(cx))))
    }

    fn open_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, conn)) = self.about_conn(cx) else {
            return;
        };
        let rows = self.about_of(&id).map(|about| about.rules.clone());
        let entry = (self.board.read(cx).row(&id)).map(|row| row.entry);
        let view = cx.entity().downgrade();
        let open: crate::session_notes::OpenFile = Rc::new(move |path, _, cx| {
            let Some(entry) = entry.clone() else { return };
            let go = Go::File {
                entry,
                path,
                at: None,
                dir: false,
            };
            view.update(cx, |_, cx| cx.emit(go)).ok();
        });
        let changed = Self::when_changed(cx);
        crate::session_notes::rules_dialog(
            conn,
            rows.unwrap_or_default(),
            open,
            changed,
            window,
            cx,
        );
    }

    /// 「记忆」右边写的；没有这回事的是 None。用着 Kuai 的记忆的写它有几条；没用的，程序自己有的写它的几条，没有的写
    /// 「未开启」「未在此项目中使用」。
    fn memory_end(&self, id: &TermId, cx: &App) -> Option<String> {
        let own = self.about_of(id)?.memories.map(|count| count.to_string());
        let conn = self.board.read(cx).conn(&id.machine)?;
        if !conn.can(fr_core::protocol::CAP_MEMORY) {
            return own;
        }
        match self.mind_of(id)? {
            Some(book) if book.place.on => Some(fr_front::memory::seat(book)),
            Some(book) => {
                (own.filter(|own| own != "0")).or_else(|| Some(fr_front::memory::seat(book)))
            }
            None => own,
        }
    }

    fn open_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::memory_page::{Host, from_session, put_to_use};
        let Some((id, conn)) = self.about_conn(cx) else {
            return;
        };
        let host = Host::new(self.app.clone(), &id.machine);
        let book = self.mind_of(&id).flatten().cloned();
        let own = self.about_of(&id).and_then(|about| about.memories);
        let book = match book {
            Some(book) if book.place.on => {
                let row = self.board.read(cx).row(&id);
                let title = row.map_or(String::new(), |row| row.label.to_string());
                let dir = book.place.dir.clone();
                return from_session(host, (id.term, title), &book.place, dir, window, cx);
            }
            Some(book) if own.is_none_or(|count| count == 0) => {
                return put_to_use(host, &book, window, cx);
            }
            book => book,
        };
        // 程序自己的记忆：照旧能看，能改用 Kuai 的
        let changed = Self::when_changed(cx);
        let on = book.map(|book| {
            let label = match book.main {
                true => tr("使用"),
                false => tr("开启…"),
            };
            let on: crate::session_notes::TurnOn =
                Rc::new(move |window, cx| put_to_use(host.clone(), &book, window, cx));
            (label, on)
        });
        crate::session_notes::memory_dialog(conn, id.term, changed, on, window, cx);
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
        let (part, open) = self.folding("+providers", tr("提供方"), None, cx);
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
        let (mut part, open) = self.folding("+sessions", title, None, cx);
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

    /// 顶上那一排：「详情」和开着的几个面板；看着面板时右边有 × 关掉它。
    fn side_tabs(
        &self,
        panes: &[fr_front::mods::PaneTab],
        on: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let (selected, act) = (theme.list_active, theme.link);
        let one =
            |at: usize, key: String, name: SharedString, picked: bool, cx: &mut Context<Self>| {
                h_flex()
                    .id(("side-tab", at))
                    .test_support()
                    .aria_label(name.clone())
                    .aria_selected(picked)
                    .h(px(28.))
                    .min_w_0()
                    .px(px(11.))
                    .rounded(px(8.))
                    .map(|tab| match picked {
                        true => tab.bg(selected).text_color(act),
                        false => (tab.text_color(muted).cursor_pointer()).hover(|s| s.bg(hover)),
                    })
                    .child(ui::clipped(("side-tab-name", at), name))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_pane(&key, cx)))
            };
        let mut tabs = vec![one(0, String::new(), tr("详情").into(), on.is_none(), cx).flex_none()];
        for (at, pane) in panes.iter().enumerate() {
            let picked = on == Some(pane.key.as_str());
            tabs.push(one(
                at + 1,
                pane.key.clone(),
                pane.title.clone().into(),
                picked,
                cx,
            ));
        }
        let close = on.map(|key| match self.closing_pane(key) {
            true => div()
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .child(fr_ui::marks::sticks(13.))
                .into_any_element(),
            false => {
                let key = key.to_string();
                ui::icon_button("side-pane-close", IconName::X, false, (26., 14.), cx)
                    .test_support()
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.close_pane(&key, window, cx)),
                    )
                    .into_any_element()
            }
        });
        h_flex()
            .flex_none()
            .gap(px(2.))
            .pt(px(10.))
            .pb(px(2.))
            .pl(px(12.))
            .pr(px(12.))
            .text_size(ui::text_px(13.))
            .child(h_flex().flex_1().min_w_0().gap(px(2.)).children(tabs))
            .children(close)
            .into_any_element()
    }

    /// 详情面板。`work` 是会话实际在改的工作树（[`Self::details_work`]）：目录、打开、分支、改动
    /// 看它，「此仓库的会话」照旧按会话所在的仓库。程序的 mod 开着面板时顶上有一排标签。
    pub(super) fn render_details(
        &self,
        hub: &[RepoGroup],
        home: &RepoEntry,
        work: Option<&RepoEntry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panes = self.side_panes(cx);
        let pane = self.side_pane(&panes);
        let tabs = (!panes.is_empty())
            .then(|| self.side_tabs(&panes, pane.as_ref().map(|pane| pane.key.as_str()), cx));
        let (width, parts) = match &pane {
            Some(_) => {
                let room = px(PANE_WIDTH - 2. * PAD);
                let tree =
                    (self.pane_tree()).map(|tree| fr_chat::chat::mods::panel(tree, room, cx));
                (PANE_WIDTH, tree.into_iter().collect())
            }
            None => (CARD_WIDTH, self.detail_parts(hub, home, work, cx)),
        };
        let border = cx.theme().border;
        let parts = (parts.into_iter().enumerate()).map(|(at, part)| {
            div()
                .when(at > 0, |el| {
                    el.mt(px(12.)).pt(px(12.)).border_t_1().border_color(border)
                })
                .child(part)
        });
        let parts: Vec<_> = parts.collect();
        let popover = cx.theme().popover;
        let float = !self.details_inline;
        let top = if tabs.is_some() { 8. } else { 14. };
        v_flex()
            .id("details-card")
            .w(px(width))
            .h_full()
            .flex_none()
            .rounded(px(14.))
            .map(|card| match float {
                true => card.bg(popover),
                false => card.sheet_face(cx),
            })
            .when(float, |card| {
                let mark = fr_ui::floating::mark(px(14.));
                card.relative().shadow_lg().occlude().child(mark)
            })
            .children(tabs)
            .child(
                v_flex()
                    .id("details-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(PAD))
                    .pt(px(top))
                    .pb(px(20.))
                    .children(parts),
            )
            .into_any_element()
    }

    /// 「详情」从上到下的几段：环境、MCP 服务、改动、插件的面板、提供方、此仓库的会话。
    fn detail_parts(
        &self,
        hub: &[RepoGroup],
        home: &RepoEntry,
        work: Option<&RepoEntry>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let entry = work.unwrap_or(home);
        let git = self.is_git_repo(home, cx);
        let shown = (self.shown.as_ref())
            .and_then(|slot| row_in(hub, slot))
            .cloned();
        let mut parts = vec![self.place_part(shown.as_ref(), entry, git, cx)];
        parts.extend(self.servers_part(shown.as_ref(), cx));
        if git {
            parts.extend(self.files_part(entry, cx));
        }
        if !self.panels.read(cx).is_empty() {
            parts.push(self.panels.clone().into_any_element());
        }
        parts.extend(self.providers_part(shown.as_ref(), cx));
        parts.extend(self.sessions_part(hub, home, git, cx));
        parts
    }
}

/// 图标的大小
const ICON: f32 = 15.;

/// 「环境」里点开菜单的一行（目录）：图标、名字、后面淡一些的上一层。
#[derive(IntoElement)]
struct Item {
    name: SharedString,
    more: SharedString,
    full: SharedString,
    open: bool,
    style: StyleRefinement,
    base: Stateful<Div>,
}

impl Item {
    /// 一行的样子，不能点的。
    fn line(id: impl Into<ElementId>) -> Stateful<Div> {
        h_flex()
            .id(id)
            .min_h(px(34.))
            .mx(px(-8.))
            .px(px(8.))
            .gap(px(11.))
            .rounded(px(8.))
            .text_size(ui::text_px(13.))
    }

    fn icon(name: IconName, cx: &App) -> Icon {
        Icon::new(name)
            .size(px(ICON))
            .flex_none()
            .text_color(cx.theme().muted_foreground)
    }

    /// 右边淡一些的字。
    fn end(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .flex_none()
            .text_size(ui::text_px(12.5))
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }
}

impl Styled for Item {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl InteractiveElement for Item {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl gpui_kit::component::Selectable for Item {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl gpui_kit::component::menu::DropdownMenu for Item {}

impl RenderOnce for Item {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let (open, full) = (self.open, self.full.clone());
        Item::line("details-dir")
            .test_support()
            .aria_label(self.full)
            .cursor_pointer()
            .map(|line| match open {
                true => line.bg(hover),
                false => line.hover(|s| s.bg(hover)),
            })
            .child(Item::icon(IconName::Folder, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().flex_none().max_w_full().truncate().child(self.name))
                    .when(!self.more.is_empty(), |text| {
                        text.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui::text_px(12.5))
                                .text_color(muted)
                                .child(format!(" · {}", self.more)),
                        )
                    }),
            )
            .when(!open, |line| {
                line.tooltip(move |window, cx| ui::full_text_tip(full.clone(), window, cx))
            })
    }
}
