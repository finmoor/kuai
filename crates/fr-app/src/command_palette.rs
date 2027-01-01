//! 命令面板（Ctrl+P）：一个框里搜仓库、命令、分支和标签、文件，按组列出。
//!
//! 不输入时是最近的仓库和常用的命令；输入几个字就在四组里一起找，每组先列几个，「另有 N 项」展开。
//! 输入 `>`、`@`、`/` 开头（或点上面的范围）只看命令、分支和标签、文件。上下键选，回车做默认的那
//! 件事：仓库是打开或切过去，命令是执行，本地分支是切换、远程分支是检出为本地分支、标签是在提交图
//! 里定位，文件是看它的历史。选中分支、标签、文件时按 Tab 列出对它能做的别的事。最后一项是「在对话中搜索」
//! 输入的字（主机能搜索对话时）。
//!
//! 面板只是快路：每条命令在界面上另有鼠标能找到的地方。命令从三处来：快捷键登记表（`keymap.rs`）、
//! 当前仓库页（`repo/palette.rs`）、主窗口（`workspace.rs`，连同插件的页面、放在这里的命令）；现在用不了的灰着，
//! 行尾写原因。
//! 选中以后的事由主窗口做（订阅 [`Chosen`]）。

use std::collections::HashSet;

use fr_core::i18n::tr;
use fr_core::palette::{self, Group, parse, score, tokens};
use fr_core::tf;
use fr_git::repo::{FileAction, PaletteRef, RefAction, RefKind, RepoView};
use fr_ui::app_state::AppState;
use fr_ui::lay::Look;
use fr_ui::settings::RepoEntry;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 面板里选中了什么。
#[derive(Clone)]
pub enum Chosen {
    Repo(RepoEntry),
    /// 一条命令（按 id 认，主窗口知道怎么做）
    Command(String),
    Ref(PaletteRef, RefAction),
    File(String, FileAction),
    /// 在对话中搜索这几个字
    Talks(SharedString),
}

impl EventEmitter<Chosen> for Palette {}

/// 面板里列的一条命令。
#[derive(Clone)]
pub struct CommandRow {
    pub id: String,
    pub name: SharedString,
    /// 哪一类（「Git」「页面」「设置」……）
    pub group: SharedString,
    /// 还能搜到它的字，不显示
    pub also: &'static str,
    /// 快捷键，写成 `Ctrl+Shift+F`；没有是空的
    pub keys: SharedString,
    /// 现在用不了的原因
    pub why_not: Option<SharedString>,
    /// 插件的：它的图标（SVG，没给的是空的）；Kuai 自己的是 None
    pub mark: Option<SharedString>,
    /// 没输入字时不列，用过的除外
    pub quiet: bool,
}

/// 只看哪一组；None 是全部。
type Scope = Option<Group>;

/// 文件清单读到哪了。
enum Files {
    /// 还没读（输入了字、或者只看文件时才读）
    Idle,
    Loading,
    /// 第二项：文件太多，只读了前面的（[`palette::FILES_MAX`]）
    Ready(Vec<SharedString>, bool),
    Failed(SharedString),
}

/// 列表里的一行。
#[derive(Clone)]
enum Item {
    Repo {
        entry: RepoEntry,
        title: SharedString,
        mark: Option<SharedString>,
    },
    /// 命令在 [`Palette::commands`] 里的下标
    Command(usize),
    Ref(PaletteRef),
    File(SharedString),
    /// 「另有 N 项」
    More(Group, usize),
    /// 在对话中搜索输入的字
    Talks(SharedString),
}

/// 画出来的一行：组的标题，或者能选的一项。
enum Line {
    Header(Group, usize),
    /// 「对话」那一组的标题
    Talks,
    Item(Item),
}

/// 对一个分支、标签、文件能做的事（按了 Tab）。
struct Sub {
    title: SharedString,
    actions: Vec<(SharedString, Chosen)>,
    selected: usize,
}

pub struct Palette {
    app: Entity<AppState>,
    /// 当前仓库页；不在仓库页时没有（分支、文件两组就没有）
    repo: Option<Entity<RepoView>>,
    input: Entity<InputState>,
    commands: Vec<CommandRow>,
    /// 最近用过的命令，新的在前
    recent: Vec<String>,
    refs: Vec<PaletteRef>,
    files: Files,
    /// 点上面的范围选的
    scope: Scope,
    /// 点过「另有 N 项」的组
    expanded: HashSet<Group>,
    /// 高亮的是能选的第几项
    selected: usize,
    sub: Option<Sub>,
    /// 回车选了一条用不了的命令时写在下面的原因
    hint: Option<SharedString>,
    scroll: ScrollHandle,
    files_task: Option<Task<()>>,
    /// 主机能搜索对话：末尾列「在对话中搜索」
    talks: bool,
    _subscription: Subscription,
}

/// 把面板弹出来（选中以后的事由订阅 [`Chosen`] 的主窗口做，记得关掉对话框）。
pub fn show(palette: Entity<Palette>, window: &mut Window, cx: &mut App) {
    ui::cancel_pending_tip(window, cx);
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        // 对话框打开的那一刻焦点会被它拿走，打开后再放到输入框
        if first_build.replace(false) {
            let input = palette.read(cx).input.clone();
            input.focus_handle(cx).focus(window, cx);
        }
        let on_enter = palette.clone();
        dialog
            .w(px(640.))
            .close_button(false)
            .p_0()
            .rounded(px(18.))
            // 回车选中高亮的那个
            .on_ok(move |_, window, cx| {
                on_enter.update(cx, |palette, cx| palette.pick_selected(window, cx));
                false
            })
            // Esc 先由对话框接住（不经过面板的按键处理）：列着「更多操作」时只收回去，面板不关
            .on_cancel({
                let palette = palette.clone();
                move |_, _, cx| palette.update(cx, |palette, cx| palette.cancel(cx))
            })
            .child(palette.clone())
    });
}

impl Palette {
    pub fn new(
        app: Entity<AppState>,
        repo: Option<Entity<RepoView>>,
        commands: Vec<CommandRow>,
        recent: Vec<String>,
        talks: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索仓库、命令、分支、文件")));
        let subscription = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                // 要找的字变了：回到第一个
                this.selected = 0;
                this.sub = None;
                this.hint = None;
                this.expanded.clear();
                this.load_files_if_needed(cx);
                cx.notify();
            }
        });
        let refs = repo
            .as_ref()
            .map(|repo| repo.read(cx).palette_refs())
            .unwrap_or_default();
        Self {
            app,
            repo,
            input,
            commands,
            recent,
            refs,
            files: Files::Idle,
            scope: None,
            expanded: HashSet::new(),
            selected: 0,
            sub: None,
            hint: None,
            scroll: ScrollHandle::new(),
            files_task: None,
            talks,
            _subscription: subscription,
        }
    }

    fn query(&self, cx: &App) -> (Scope, String) {
        parse(self.input.read(cx).value().as_ref(), self.scope)
    }

    /// 要列文件了（输入了字，或者只看文件）还没读过清单：读。
    fn load_files_if_needed(&mut self, cx: &mut Context<Self>) {
        let (scope, query) = self.query(cx);
        let wanted = match scope {
            Some(Group::Files) => true,
            None => !query.is_empty(),
            _ => false,
        };
        let Some(repo) = self.repo.clone().filter(|_| wanted) else {
            return;
        };
        if !matches!(self.files, Files::Idle) {
            return;
        }
        self.files = Files::Loading;
        let read = repo.update(cx, |repo, cx| repo.palette_files(cx));
        self.files_task = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                this.files = match result {
                    Ok((files, more)) => Files::Ready(files, more),
                    Err(err) => Files::Failed(err.into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// 匹配的仓库：刚关掉的在最前，再是开着的，最后是其余的（和原来的快速打开一样）。
    fn repo_items(&self, tokens: &[String], cx: &App) -> Vec<Item> {
        let app = self.app.read(cx);
        let open = app.tabs().repos.clone();
        let closed: Vec<RepoEntry> = app
            .closed_tabs()
            .into_iter()
            .filter(|entry| !open.contains(entry))
            .collect();
        let rest: Vec<RepoEntry> = app
            .all_repos()
            .into_iter()
            .filter(|entry| !open.contains(entry) && !closed.contains(entry))
            .collect();
        let closed_mark: SharedString = tr("最近关闭").into();
        let open_mark: SharedString = tr("已打开").into();
        closed
            .into_iter()
            .map(|entry| (entry, Some(closed_mark.clone())))
            .chain(
                open.into_iter()
                    .map(|entry| (entry, Some(open_mark.clone()))),
            )
            .chain(rest.into_iter().map(|entry| (entry, None)))
            .filter_map(|(entry, mark)| {
                let title = app.repo_title(&entry);
                let text = format!("{title} {}", entry.path);
                score(&text, tokens)?;
                Some(Item::Repo { entry, title, mark })
            })
            .collect()
    }

    /// 匹配的命令。没输入字时：最近用过的在前，再是别的能用的。输入了字：能用的在前，按对得多准排。
    fn command_items(&self, tokens: &[String]) -> Vec<Item> {
        let groups: Vec<String> = (self.commands.iter())
            .map(|command| format!("{} {}", command.group, command.also))
            .collect();
        let keys: Vec<palette::CommandKey> = (self.commands.iter().zip(&groups))
            .map(|(command, group)| palette::CommandKey {
                name: &command.name,
                group,
                off: command.why_not.is_some(),
                recent: self.recent.iter().position(|recent| *recent == command.id),
                quiet: command.quiet,
            })
            .collect();
        (palette::rank_commands(&keys, tokens).into_iter())
            .map(Item::Command)
            .collect()
    }

    fn ref_items(&self, tokens: &[String]) -> Vec<Item> {
        let names: Vec<&str> = self.refs.iter().map(|r| r.name.as_str()).collect();
        (palette::rank_refs(&names, tokens).into_iter())
            .map(|ix| Item::Ref(self.refs[ix].clone()))
            .collect()
    }

    /// 匹配的文件：文件名里有的排在前面，其次是路径里有的。
    fn file_items(&self, tokens: &[String]) -> Vec<Item> {
        let Files::Ready(files, _) = &self.files else {
            return Vec::new();
        };
        (palette::rank_files(files, tokens).into_iter())
            .map(|ix| Item::File(files[ix].clone()))
            .collect()
    }

    /// 现在该画的行。
    fn lines(&self, cx: &App) -> Vec<Line> {
        let (scope, query) = self.query(cx);
        let tokens = tokens(&query);
        let expanded: Vec<Group> = self.expanded.iter().copied().collect();
        let mut lines: Vec<Line> =
            palette::layout(scope, !tokens.is_empty(), &expanded, |group| match group {
                Group::Repos => self.repo_items(&tokens, cx),
                Group::Commands => self.command_items(&tokens),
                Group::Refs => self.ref_items(&tokens),
                Group::Files => self.file_items(&tokens),
            })
            .into_iter()
            .map(|line| match line {
                palette::Line::Header { group, total } => Line::Header(group, total),
                palette::Line::Item { item, .. } => Line::Item(item),
                palette::Line::More { group, more } => Line::Item(Item::More(group, more)),
            })
            .collect();
        // 文件的清单读到了再列，不然刚输入时回车落在它上面
        let reading = self.repo.is_some() && matches!(self.files, Files::Idle | Files::Loading);
        if self.talks && scope.is_none() && !tokens.is_empty() && !reading {
            lines.push(Line::Talks);
            lines.push(Line::Item(Item::Talks(query.trim().to_string().into())));
        }
        lines
    }

    /// 能选的那些行。
    fn items(&self, cx: &App) -> Vec<Item> {
        self.lines(cx)
            .into_iter()
            .filter_map(|line| match line {
                Line::Item(item) => Some(item),
                Line::Header(..) | Line::Talks => None,
            })
            .collect()
    }

    /// 对这一项能做的事（分支、标签、文件才有）。
    fn sub_of(&self, item: &Item, cx: &App) -> Option<Sub> {
        let repo = self.repo.as_ref()?.read(cx);
        match item {
            Item::Ref(target) => Some(Sub {
                title: target.name.clone().into(),
                actions: repo
                    .palette_ref_actions(target, cx)
                    .into_iter()
                    .map(|(label, action)| (label, Chosen::Ref(target.clone(), action)))
                    .collect(),
                selected: 0,
            }),
            Item::File(path) => Some(Sub {
                title: path.clone(),
                actions: RepoView::palette_file_actions()
                    .into_iter()
                    .map(|(label, action)| (label, Chosen::File(path.to_string(), action)))
                    .collect(),
                selected: 0,
            }),
            _ => None,
        }
    }

    /// 选这一项：做默认的那件事。
    fn pick(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            Item::Repo { entry, .. } => cx.emit(Chosen::Repo(entry)),
            Item::Command(ix) => {
                let Some(command) = self.commands.get(ix) else {
                    return;
                };
                match &command.why_not {
                    // 用不了：不关面板，把原因写在下面
                    Some(why) => {
                        self.hint =
                            Some(tf!("「{name}」不可用：{why}", name = command.name, why).into());
                        cx.notify();
                    }
                    None => cx.emit(Chosen::Command(command.id.clone())),
                }
            }
            Item::Ref(_) | Item::File(_) => {
                // 默认的那件事就是能做的事里的第一项
                if let Some(chosen) = self
                    .sub_of(&item, cx)
                    .and_then(|sub| sub.actions.into_iter().next())
                {
                    cx.emit(chosen.1);
                }
            }
            Item::Talks(query) => cx.emit(Chosen::Talks(query)),
            Item::More(group, _) => {
                self.expanded.insert(group);
                self.input.focus_handle(cx).focus(window, cx);
                cx.notify();
            }
        }
    }

    /// 回车。
    fn pick_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sub) = &self.sub {
            if let Some((_, chosen)) = sub.actions.get(sub.selected) {
                cx.emit(chosen.clone());
            }
            return;
        }
        let items = self.items(cx);
        if let Some(item) = items.get(self.selected.min(items.len().saturating_sub(1))) {
            self.pick(item.clone(), window, cx);
        }
    }

    /// Tab：列出对选中的分支、标签、文件能做的别的事；已经列着就收回去。
    fn toggle_sub(&mut self, cx: &mut Context<Self>) {
        if self.sub.take().is_some() {
            cx.notify();
            return;
        }
        let items = self.items(cx);
        let Some(item) = items.get(self.selected.min(items.len().saturating_sub(1))) else {
            return;
        };
        match self.sub_of(item, cx) {
            Some(sub) => self.sub = Some(sub),
            None => self.hint = Some(tr("仅分支、标签和文件支持 Tab 查看更多操作。").into()),
        }
        cx.notify();
    }

    /// 按了 Esc（或点了外面）：列着「更多操作」时收回去、面板留着（返回 false），否则关掉。
    fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sub.take().is_some() {
            cx.notify();
            return false;
        }
        true
    }

    /// 上下键在能选的项里移动，到头绕回去；列着「更多操作」时 Esc 先收回去。
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if let Some(sub) = &mut self.sub {
            let count = sub.actions.len().max(1);
            match key {
                "down" => sub.selected = (sub.selected + 1) % count,
                "up" => sub.selected = (sub.selected + count - 1) % count,
                "escape" | "left" => self.sub = None,
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let count = self.items(cx).len();
        if count == 0 {
            return;
        }
        let at = self.selected.min(count - 1);
        self.selected = match key {
            "down" => (at + 1) % count,
            "up" => (at + count - 1) % count,
            _ => return,
        };
        self.hint = None;
        // 高亮的滚进看得见的地方：行高差不多，按第几行估
        self.scroll.scroll_to_item(self.selected + 1);
        cx.stop_propagation();
        cx.notify();
    }

    /// 上面那一排范围：全部、仓库、命令、分支和标签、文件。
    fn render_scopes(&self, current: Scope, cx: &mut Context<Self>) -> AnyElement {
        let look = look(cx);
        let has_repo = self.repo.is_some();
        let chips: [(Scope, SharedString, &'static str); 5] = [
            (None, tr("全部").into(), ""),
            (Some(Group::Repos), tr("仓库").into(), ""),
            (Some(Group::Commands), tr("命令").into(), ">"),
            (Some(Group::Refs), tr("分支和标签").into(), "@"),
            (Some(Group::Files), tr("文件").into(), "/"),
        ];
        let row = chips
            .into_iter()
            .enumerate()
            .map(|(ix, (scope, label, prefix))| {
                let on = scope == current;
                // 不在仓库页时没有分支、文件可找
                let usable = has_repo || !matches!(scope, Some(Group::Refs) | Some(Group::Files));
                h_flex()
                    .id(("palette-scope", ix))
                    .h(px(26.))
                    .px(px(10.))
                    .gap(px(7.))
                    .rounded(px(8.))
                    .text_size(ui::text_px(12.5))
                    .text_color(if on { look.act } else { look.muted })
                    .when(on, |chip| chip.bg(look.selected))
                    .when(!usable, |chip| chip.opacity(0.45))
                    .when(usable && !on, |chip| {
                        chip.hover(|s| s.text_color(look.fg)).cursor_pointer()
                    })
                    .child(label)
                    .when(!prefix.is_empty(), |chip| {
                        chip.child(
                            div()
                                .font_family(fr_ui::fonts::mono())
                                .text_size(ui::text_px(11.))
                                .text_color(look.muted)
                                .child(prefix),
                        )
                    })
                    .when(usable, |chip| {
                        chip.on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.set_scope(scope, window, cx)
                            }),
                        )
                    })
            });
        h_flex()
            .flex_none()
            .px(px(12.))
            .pb(px(8.))
            .gap(px(3.))
            .children(row)
            .into_any_element()
    }

    /// 点了上面的范围：记下来，输入框里开头的 `>`、`@`、`/` 去掉（不然它说了算）。
    fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        let (_, query) = parse(&raw, None);
        self.scope = scope;
        self.selected = 0;
        self.sub = None;
        self.hint = None;
        if query != raw {
            self.input
                .update(cx, |input, cx| input.set_value(query, window, cx));
        }
        self.input.focus_handle(cx).focus(window, cx);
        self.load_files_if_needed(cx);
        cx.notify();
    }

    fn render_item(
        &self,
        ix: usize,
        item: &Item,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = look(cx);
        let muted = look.muted;
        let row = pick_row(("palette-item", ix), selected, look)
            .test_support()
            .on_click(cx.listener({
                let item = item.clone();
                move |this, _, window, cx| this.pick(item.clone(), window, cx)
            }));
        let color = match selected {
            true => look.act,
            false => ui::tones(cx).icon,
        };
        let icon = |icon: IconName| Icon::new(icon).size(px(16.)).flex_none().text_color(color);
        // 名称，后面一句小字
        let words = |id: &'static str, name: SharedString, small: SharedString| {
            let below = ElementId::NamedInteger(format!("{id}-small").into(), ix as u64);
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(11.))
                .child(
                    ui::clipped((id, ix), name)
                        .flex_shrink(1.)
                        .text_size(ui::text_px(13.5)),
                )
                .when(!small.is_empty(), |line| {
                    line.child(
                        ui::clipped(below, small)
                            .flex_shrink(6.)
                            .text_size(ui::text_px(12.5))
                            .text_color(muted),
                    )
                })
        };
        let tail = |text: SharedString| {
            div()
                .flex_none()
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(text)
        };
        match item {
            Item::Repo { entry, title, mark } => row
                .child(icon(IconName::FolderGit2))
                .child(words(
                    "palette-title",
                    title.clone(),
                    entry.path.clone().into(),
                ))
                .children(mark.clone().map(tail))
                .into_any_element(),
            Item::Command(at) => {
                let Some(command) = self.commands.get(*at) else {
                    return div().into_any_element();
                };
                let off = command.why_not.is_some();
                let end = match &command.why_not {
                    Some(why) => why.clone(),
                    None => command.keys.clone(),
                };
                row.when(off, |row| row.opacity(0.55))
                    .child(match &command.mark {
                        Some(mark) => ui::plugin_mark(mark, 16., color),
                        None => icon(command_icon(&command.id)).into_any_element(),
                    })
                    .child(words(
                        "palette-command",
                        command.name.clone(),
                        command.group.clone(),
                    ))
                    .when(!end.is_empty(), |row| row.child(tail(end)))
                    .into_any_element()
            }
            Item::Ref(target) => {
                let (glyph, kind) = match target.kind {
                    RefKind::Branch if target.current => (IconName::GitBranch, tr("当前分支")),
                    RefKind::Branch => (IconName::GitBranch, tr("本地分支")),
                    RefKind::Remote => (IconName::Cloud, tr("远程分支")),
                    RefKind::Tag => (IconName::Tag, tr("标签")),
                };
                row.child(icon(glyph))
                    .child(words(
                        "palette-ref",
                        target.name.clone().into(),
                        kind.into(),
                    ))
                    .when(target.current, |row| {
                        row.child(icon(IconName::Check).text_color(look.act))
                    })
                    .into_any_element()
            }
            Item::File(path) => {
                let (dir, name) = match path.rsplit_once('/') {
                    Some((dir, name)) => (dir.to_string(), name.to_string()),
                    None => (String::new(), path.to_string()),
                };
                row.child(icon(IconName::File))
                    .child(words("palette-file", name.into(), dir.into()))
                    .into_any_element()
            }
            Item::Talks(query) => {
                let text = tf!("在对话中搜索「{word}」", word = query);
                row.child(icon(IconName::Search))
                    .child(
                        ui::clipped("palette-talks", text)
                            .test_support()
                            .flex_1()
                            .text_size(ui::text_px(13.5)),
                    )
                    .into_any_element()
            }
            Item::More(_, more) => row
                .child(div().flex_none().w(px(16.)))
                .child(
                    div()
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(tf!("另有 {more} 项…", more)),
                )
                .into_any_element(),
        }
    }

    /// 「更多操作」那一小列。
    fn render_sub(&self, sub: &Sub, cx: &mut Context<Self>) -> AnyElement {
        let look = look(cx);
        let rows = sub.actions.iter().enumerate().map(|(ix, (label, chosen))| {
            let chosen = chosen.clone();
            pick_row(("palette-sub", ix), ix == sub.selected, look)
                .text_size(ui::text_px(13.5))
                .child(label.clone())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(chosen.clone())))
        });
        v_flex()
            .px(px(8.))
            .pb(px(8.))
            .child(
                h_flex()
                    .px(px(11.))
                    .h(px(28.))
                    .gap(px(8.))
                    .text_size(ui::text_px(12.))
                    .text_color(look.muted)
                    .child(ui::clipped("palette-sub-title", sub.title.clone()).flex_1())
                    .child(div().flex_none().child(tr("Esc 返回"))),
            )
            .children(rows)
            .into_any_element()
    }
}

/// 用的颜色：在弹层上，选中淡一档。
fn look(cx: &App) -> Look {
    Look {
        selected: ui::tones(cx).select_pop,
        ..Look::of(cx)
    }
}

/// 列表里能选的一行；`on` 是回车会选的。
fn pick_row(id: (&'static str, usize), on: bool, look: Look) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .w_full()
        .min_h(px(34.))
        .px(px(11.))
        .gap(px(12.))
        .rounded(px(9.))
        .cursor_pointer()
        .when(on, |row| row.bg(look.selected))
        .when(!on, |row| row.hover(|s| s.bg(look.hover)))
}

/// Kuai 自己的命令用哪个图标：照编号分类。
fn command_icon(id: &str) -> IconName {
    let has = |part: &str| id.contains(part);
    match id.split('.').next().unwrap_or_default() {
        "git" if has("fetch") => IconName::RefreshCw,
        "git" if has("pull") => IconName::ArrowDownToLine,
        "git" if has("push") => IconName::ArrowUpFromLine,
        "git" if has("stash") => IconName::Archive,
        "git" if has("tag") => IconName::Tag,
        "git" if has("compare") => IconName::GitCompare,
        "git" if has("request") => IconName::GitPullRequest,
        "git" if has("web") => IconName::ExternalLink,
        "git" => IconName::GitBranch,
        "new" => IconName::SquarePen,
        "term" => IconName::SquareTerminal,
        "file" => IconName::File,
        "settings" => IconName::Settings,
        "app" if has("hosts") => IconName::Server,
        "app" => IconName::FolderGit2,
        _ => IconName::ChevronRight,
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_height = (window.viewport_size().height - px(300.)).clamp(px(140.), px(420.));
        let (scope, query) = self.query(cx);
        let lines = self.lines(cx);
        let count = lines
            .iter()
            .filter(|line| matches!(line, Line::Item(_)))
            .count();
        self.selected = self.selected.min(count.saturating_sub(1));
        let selected = self.selected;
        let (muted, dim) = (cx.theme().muted_foreground, ui::tones(cx).dim);
        let border = cx.theme().border;
        let mut at = 0;
        let head = || {
            h_flex()
                .flex_none()
                .h(px(28.))
                .px(px(11.))
                .gap(px(6.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
        };
        // 「在对话中搜索」不算找到的
        let found =
            (lines.iter()).any(|line| !matches!(line, Line::Talks | Line::Item(Item::Talks(_))));
        let rows: Vec<AnyElement> = lines
            .iter()
            .map(|line| match line {
                Line::Talks => head().child(tr("对话")).into_any_element(),
                Line::Header(group, total) => head()
                    .child(group.title())
                    .child(total.to_string())
                    .into_any_element(),
                Line::Item(item) => {
                    let ix = at;
                    at += 1;
                    self.render_item(ix, item, ix == selected && self.sub.is_none(), cx)
                }
            })
            .collect();
        // 一行都没有时说为什么
        let empty: Option<SharedString> = match (!found, &self.files, scope) {
            (false, ..) => None,
            (true, Files::Loading, Some(Group::Files)) => Some(tr("正在读取文件列表…").into()),
            (true, Files::Failed(err), Some(Group::Files)) => Some(err.clone()),
            (true, Files::Ready(_, true), _) if !query.is_empty() => Some(
                tf!(
                    "没有匹配的结果。文件太多，只搜索了前 {n} 个，请输入更具体的路径。",
                    n = palette::FILES_MAX
                )
                .into(),
            ),
            (true, _, Some(Group::Refs) | Some(Group::Files)) if self.repo.is_none() => {
                Some(tr("请打开仓库页以搜索分支或文件。").into())
            }
            (true, ..) if query.is_empty() => Some(tr("暂无项目").into()),
            (true, ..) => Some(tr("没有匹配的结果").into()),
        };
        let sub = self.sub.as_ref().map(|sub| self.render_sub(sub, cx));
        let hint = self.hint.clone();
        let find = div()
            .flex_none()
            .h(px(52.))
            .px(px(8.))
            .flex()
            .items_center()
            .child(
                Input::new(&self.input)
                    .appearance(false)
                    .text_size(ui::text_px(16.))
                    .prefix(
                        Icon::new(IconName::Search)
                            .size(px(18.))
                            .mr(px(4.))
                            .text_color(muted),
                    ),
            );
        v_flex()
            // Tab 在这个上下文里绑成了「换一个」（见 `main.rs`）：这里是列出更多操作
            .key_context(crate::workspace::QUICK_OPEN_CONTEXT)
            .capture_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &fr_ui::NextProgram, _, cx| this.toggle_sub(cx)))
            .on_action(cx.listener(|this, _: &fr_ui::PrevProgram, _, cx| this.toggle_sub(cx)))
            .child(find)
            .child(self.render_scopes(scope, cx))
            .child(match sub {
                Some(sub) => sub,
                None => div()
                    .id("palette-list")
                    .max_h(list_height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(8.))
                    .pb(px(8.))
                    .children(empty.map(|text| {
                        div()
                            .px(px(11.))
                            .py(px(24.))
                            .text_center()
                            .text_size(ui::text_px(13.))
                            .text_color(muted)
                            .child(text)
                    }))
                    .child(v_flex().children(rows))
                    .into_any_element(),
            })
            .children(hint.map(|hint| {
                div()
                    .px(px(19.))
                    .pb(px(8.))
                    .text_size(ui::text_px(12.5))
                    .text_color(cx.theme().warning)
                    .whitespace_normal()
                    .child(hint)
            }))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(34.))
                    .px(px(19.))
                    .border_t_1()
                    .border_color(border)
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
                    .child(ui::clipped(
                        "palette-keys",
                        tr("↑↓ 选择 · Enter 确认 · Tab 更多操作"),
                    )),
            )
    }
}
