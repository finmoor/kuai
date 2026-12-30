//! 会话归档在会话页里的样子（`docs/design/session-archive/`，2026-12-13 选的方向 C）：左栏顶上
//! 「已归档」和条数，点了右边换成归档页：全部归档按仓库（目录）分组，最近归档的在前，临时会话合成一组
//! 放最后；可搜索；一行是程序图标、名称、结束时间。左栏只列有会话的仓库，归档不再挂在各自仓库下面。
//!
//! 归档页右边够宽时（[`WIDE_MIN`]）分两栏：左边列表，右边是选着的那条：名称、哪个程序、哪个仓库、为什么
//! 归档，「继续对话」「导出…」「删除…」，下面是存下的画面，读得出程序的对话的盖上对话（只读）。窄了先列表，
//! 点一条整页看它，顶栏的「‹」、标题栏的后退、Esc 回到列表。「继续」在原目录新开会话接着对话，会话回到
//! 左栏它的仓库下；「删除」不留。仓库行右键「查看归档」到归档页、露出它那一组。
//!
//! 右键「归档」、点 AI 会话那一行上的 × 时请 kuaid 存下再结束（`session.archive`）；程序自己退出、
//! kuaid 停下时 kuaid 自己存（见 kuaid 的 `archive.rs`）。

use chrono::Datelike as _;
use fr_core::protocol::Archived;

use super::*;

/// 归档页里的一组：一个仓库（目录）的，或者全部临时会话的。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Place {
    Repo(RepoEntry),
    Temp,
}

impl Place {
    /// 是不是同一组。仓库按 [`RepoEntry::same_repo`] 比：Windows 上同一个目录有几种写法。
    fn same(&self, other: &Place) -> bool {
        match (self, other) {
            (Place::Temp, Place::Temp) => true,
            (Place::Repo(one), Place::Repo(other)) => one.same_repo(other),
            _ => false,
        }
    }
}

/// 一条归档。
#[derive(Clone)]
pub(super) struct SideArchive {
    pub machine: String,
    /// 它是哪个仓库（目录）的：「继续」开在这里
    pub entry: RepoEntry,
    pub info: Archived,
}

/// 归档页开着时记的。
pub(super) struct Browse {
    search: Entity<InputState>,
    /// 收起的组（不记的都展开着）
    shut: HashSet<Place>,
    scroll: ScrollHandle,
    /// 方向键选着的那一条：主机、归档的编号
    cursor: Option<(String, String)>,
    /// 「查看归档」刚露出来的那一组：标题底色亮一下
    lit: Option<Place>,
    _lit: Option<Task<()>>,
    _events: Subscription,
}

/// 归档页里列着的一组：是哪一组、显示的名字、组里的归档和各自显示的名字。
type Listed = (Place, SharedString, Vec<(SideArchive, SharedString)>);

/// 「查看归档」露出来的那一组亮多久
const LIT_FOR: Duration = Duration::from_millis(1500);
/// 归档页一行的高度
const PAGE_ROW: f32 = 34.;
/// 归档页一组的小标题的高度
const GROUP_HEAD: f32 = 30.;
/// 归档页两组之间的空
const GROUP_GAP: f32 = 10.;
/// 分两栏时列表的宽
const LIST_WIDTH: f32 = 320.;
/// 方向键选着的那条离滚动区上下边至少这么远
const FOLLOW_GAP: f32 = 8.;
/// 右边至少这么宽，归档页才分两栏：窄了列表和内容各占整页
pub(super) const WIDE_MIN: f32 = 740.;

/// 归档按仓库（目录）分组。`list` 最近结束的在前，组按各自最近的那条排；不绑仓库的会话的归档合成
/// 一组放最后（和左栏的「临时会话」一样）。
pub(super) fn grouped(list: Vec<SideArchive>) -> Vec<(Place, Vec<SideArchive>)> {
    let mut groups: Vec<(Place, Vec<SideArchive>)> = Vec::new();
    let mut temp = Vec::new();
    for item in list {
        if fr_core::protocol::is_session_dir(&item.entry.path) {
            temp.push(item);
            continue;
        }
        let place = Place::Repo(item.entry.clone());
        match groups.iter().position(|(other, _)| other.same(&place)) {
            Some(at) => groups[at].1.push(item),
            None => groups.push((place, vec![item])),
        }
    }
    if !temp.is_empty() {
        groups.push((Place::Temp, temp));
    }
    groups
}

/// 搜索：`query` 按空白分成几个词，每个词都要在 `texts` 的某一段里出现（不分大小写）。空的都算。
pub(super) fn matches(query: &str, texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
    query
        .split_whitespace()
        .all(|word| texts.iter().any(|text| text.contains(&word.to_lowercase())))
}

/// 右边显示着的归档。
pub(super) struct ArchivePeek {
    machine: String,
    id: String,
    entry: RepoEntry,
    /// 存下的终端画面
    view: Entity<TerminalView>,
    /// 选的是看对话、全屏的 AI 程序（存下的只有最后一屏）：盖上它自己存的对话（见 [`super::cover`]）
    pub(super) cover: Option<Cover>,
}

/// 归档 `id` 当终端编号（读它的对话、记它选的展示用）。
fn archive_term(machine: &str, id: &str) -> TermId {
    TermId {
        machine: machine.to_string(),
        term: format!("{}{id}", fr_core::protocol::ARCHIVE_TERM),
    }
}

/// 结束的时刻：今天的写时分，昨天的写「昨天 时分」，别的写月日，不是今年的带年份。
pub(super) fn short_when(secs: u64) -> String {
    let Some(at) = fr_ui::clock::at(secs as i64) else {
        return String::new();
    };
    let today = fr_ui::clock::now().date_naive();
    match today.signed_duration_since(at.date_naive()).num_days() {
        0 => at.format("%H:%M").to_string(),
        1 => tf!("昨天 {time}", time = at.format("%H:%M").to_string()),
        _ if at.year() == today.year() => at.format("%m-%d").to_string(),
        _ => at.format("%Y-%m-%d").to_string(),
    }
}

pub(super) fn full_when(secs: u64) -> String {
    let Some(at) = fr_ui::clock::at(secs as i64) else {
        return String::new();
    };
    let form = match at.year() == fr_ui::clock::now().year() {
        true => "%m-%d %H:%M",
        false => "%Y-%m-%d %H:%M",
    };
    at.format(form).to_string()
}

/// 同 [`full_when`]，主机 `machine` 的钟不一样时附上。
pub(super) fn both_when(machine: &str, secs: u64, cx: &App) -> String {
    fr_ui::clock::of(machine, cx).within(full_when(secs), secs as i64)
}

/// 从归档新开的、从休眠恢复的会话还没连上对话（见 [`TermOverview::raising`]）。
pub(super) struct Raising {
    /// 哪个会话；还没开出来的是 None
    pub(super) slot: Option<TermSlot>,
    /// 归档、休眠时的那份对话
    pub(super) view: Entity<fr_chat::chat::ChatView>,
    at: std::time::Instant,
}

/// 连上对话最多等这么久，过了照实显示终端（程序没起来、不认它的画面）。
pub(super) const RAISE: std::time::Duration = std::time::Duration::from_secs(8);

/// 能「继续」：认得出程序、有会话号（见 [`resume_start`]）。
fn can_continue(machine: &str, info: &Archived, cx: &App) -> bool {
    resume_start(machine, info, cx).is_some()
}

/// 「继续」在 shell 里输入的命令：照开它的预设（见 [`Archived::resume_start`]），带上会话号。认不出
/// 程序、没有会话号的是 None。
fn resume_start(machine: &str, info: &Archived, cx: &App) -> Option<presets::Start> {
    let id = info
        .resume
        .as_deref()
        .filter(|id| fr_core::claude_code::valid_session(id))?;
    let host = presets::machine_id(machine, cx);
    let mut start = info.resume_start(&host, &presets::all(machine, cx))?;
    start.command = resume_command(&host, &info.program, &start.command, id)?;
    Some(start)
}

/// 见 [`fr_core::preset::resume_command`]。定时任务的「继续对话」也用。
pub(crate) use fr_core::preset::resume_command;

/// 路径比较前统一写法：Windows 路径（带盘符）的反斜杠当分隔符换成 `/`，Linux 路径里的反斜杠是
/// 名字里的普通字符，原样留着。
fn norm_path(path: &str, windows: bool) -> String {
    let path = match windows {
        true => path.replace('\\', "/"),
        false => path.to_string(),
    };
    path.trim_end_matches('/').to_string()
}

/// 重开会话（重启、继续归档）时开在哪里，给 [`fr_term::terminal::terminal_launch`]：仓库里的子目录
/// 相对仓库根；仓库外的（已有的工作树）给完整路径，不退回仓库根；就是仓库根、不知道的是空的。
pub(super) fn launch_dir(root: &str, cwd: &str) -> String {
    let windows = root.as_bytes().get(1) == Some(&b':');
    let (r, c) = (norm_path(root, windows), norm_path(cwd, windows));
    let same = match windows {
        true => c.eq_ignore_ascii_case(&r),
        false => c == r,
    };
    if c.is_empty() || same {
        return String::new();
    }
    match sub_dir(root, cwd) {
        sub if !sub.is_empty() => sub,
        _ => cwd.to_string(),
    }
}

/// 会话开在仓库里的哪个子目录（相对仓库根；就是仓库根、不在仓库里的是空的）。
fn sub_dir(root: &str, cwd: &str) -> String {
    let windows = root.as_bytes().get(1) == Some(&b':');
    let (root, cwd) = (norm_path(root, windows), norm_path(cwd, windows));
    let len = root.len();
    let inside = cwd.len() > len
        && cwd.is_char_boundary(len)
        && cwd[len..].starts_with('/')
        && match windows {
            true => cwd[..len].eq_ignore_ascii_case(&root),
            false => cwd[..len] == root,
        };
    match inside {
        true => cwd[len + 1..].to_string(),
        false => String::new(),
    }
}

impl TermOverview {
    /// 这台主机上的归档（经它连的主机上的也算），最近结束的在前。
    pub(super) fn side_archives(&self, cx: &App) -> Vec<SideArchive> {
        let mut list: Vec<SideArchive> = (self.board.read(cx).archive_list())
            .filter(|(_, entry, _)| on_machine(&self.host, entry))
            .map(|(machine, entry, info)| SideArchive {
                machine: machine.to_string(),
                entry: entry.clone(),
                info: info.clone(),
            })
            .collect();
        list.sort_by_key(|item| std::cmp::Reverse(item.info.ended));
        list
    }

    /// 归档的会话叫什么：起过的名字，程序的标题、预设的名字，都没有是「终端 N」。
    pub(super) fn archive_label(machine: &str, info: &Archived, cx: &App) -> SharedString {
        if !info.name.is_empty() {
            return info.name.clone().into();
        }
        // 同在线的会话行：从预设开的叫预设名，不然叫里面那个 AI 程序的预设名
        let start = info.start.clone().or_else(|| {
            (!info.program.is_empty())
                .then(|| presets::start_named(machine, std::slice::from_ref(&info.program), cx))
                .flatten()
        });
        // 和在线的会话行一样：Codex 写在标题末尾的「 | 目录名」和仓库同名时去掉
        let folder = fr_ui::settings::base_name(terminal::split_session_key(&info.key).0);
        let title = (!info.title.is_empty()).then(|| presets::without_folder(&info.title, folder));
        presets::display_name(title, start.as_ref()).unwrap_or_else(|| {
            let number = terminal::split_session_key(&info.key).1;
            tf!("终端 {n}", n = number.to_string()).into()
        })
    }

    /// 程序的图标（和会话行的一样大，第五版 `.ag`）。
    fn archive_icon(machine: &str, info: &Archived, cx: &App) -> Div {
        let slot = h_flex().flex_none().size(px(15.)).justify_center();
        let icon = (!info.program.is_empty())
            .then(|| presets::program_icon(machine, std::slice::from_ref(&info.program), cx))
            .flatten();
        match icon {
            Some(icon) => {
                let color = presets::color(&icon, None, cx);
                slot.child(presets::icon(&icon).size(px(13.)).text_color(color))
            }
            None => slot.child(
                Icon::new(IconName::Terminal)
                    .size(px(13.))
                    .text_color(cx.theme().muted_foreground),
            ),
        }
    }

    /// 这台主机上有几条归档（左栏「已归档」后面写的）。
    pub(super) fn archive_count(&self, cx: &App) -> usize {
        (self.board.read(cx).archive_list())
            .filter(|(_, entry, _)| on_machine(&self.host, entry))
            .count()
    }

    /// 这个仓库（目录）有几条归档（仓库行右键「查看归档」后面写的）。
    pub(super) fn archived_in(&self, entry: &RepoEntry, cx: &App) -> usize {
        (self.board.read(cx).archive_list())
            .filter(|(_, other, _)| on_machine(&self.host, other) && other.same_repo(entry))
            .count()
    }

    /// 临时会话一共有几条归档。
    pub(super) fn archived_temp(&self, cx: &App) -> usize {
        (self.board.read(cx).archive_list())
            .filter(|(_, entry, _)| {
                on_machine(&self.host, entry) && fr_core::protocol::is_session_dir(&entry.path)
            })
            .count()
    }

    /// 归档页开着（右边是归档页，或者从它点开的一条归档）。
    pub(super) fn archives_shown(&self) -> bool {
        self.archive_page.is_some()
    }

    /// 左栏的「已归档」、仓库行右键的「查看归档」：右边换成归档页。`reveal` 是要露出来的那一组：
    /// 展开它、滚到它、标题亮一下。
    pub(super) fn show_archives(
        &mut self,
        reveal: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 右边显示着定时任务、新建会话页：换回会话这一边
        self.close_composer(cx);
        self.leave_search(cx);
        if self.aside.is_some() {
            cx.emit(Go::Sessions);
        }
        self.archive = None;
        if self.archive_page.is_none() {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索归档")));
            let events = cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(browse) = &mut this.archive_page {
                            browse.cursor = None;
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.open_archive_cursor(window, cx),
                    _ => {}
                },
            );
            log::info!("Sessions: opened archives");
            self.archive_page = Some(Browse {
                search,
                shut: HashSet::new(),
                scroll: ScrollHandle::new(),
                cursor: None,
                lit: None,
                _lit: None,
                _events: events,
            });
        }
        if let Some(place) = reveal {
            self.reveal_archives(place, window, cx);
        }
        self.focus_archive_search(window, cx);
        cx.notify();
    }

    /// 归档页露出 `place` 那一组：搜索清掉（不然它可能被筛掉），展开，滚到它，标题亮一下。
    fn reveal_archives(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        // 组记的是它第一条归档的目录写法，和左栏那一行的可能不一样（Windows 上不分大小写、斜杠）
        let groups = grouped(self.side_archives(cx));
        let at = groups.iter().position(|(other, _)| other.same(&place));
        let place = at.map_or(place, |at| groups[at].0.clone());
        let Some(browse) = &mut self.archive_page else {
            return;
        };
        browse
            .search
            .update(cx, |state, cx| state.set_value("", window, cx));
        browse.shut.remove(&place);
        browse.cursor = None;
        // 滚到它：位置自己按高度算。页面刚建、还没画过时 GPUI 的 `scroll_to_top_of_item` 不知道滚动区
        // 在窗口的哪里，会多滚出滚动区离窗口顶的那一段，第一组被滚出去
        if let Some(at) = at {
            let top = self.archive_group_top(at, cx);
            if let Some(browse) = &self.archive_page {
                let mut offset = browse.scroll.offset();
                offset.y = px(-top);
                browse.scroll.set_offset(offset);
            }
        }
        let Some(browse) = &mut self.archive_page else {
            return;
        };
        browse.lit = Some(place);
        browse._lit = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LIT_FOR).await;
            this.update(cx, |this, cx| {
                if let Some(browse) = &mut this.archive_page {
                    browse.lit = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// 归档页里第 `at` 组的顶在滚动内容里的位置（按高度算，同 [`Self::follow_archive_cursor`]）。
    fn archive_group_top(&self, at: usize, cx: &App) -> f32 {
        let Some(browse) = &self.archive_page else {
            return 0.;
        };
        let searching = !browse.search.read(cx).value().trim().is_empty();
        (self.listed_archives(cx).iter().take(at))
            .map(|(place, _, items)| {
                let rows = match searching || !browse.shut.contains(place) {
                    true => items.len(),
                    false => 0,
                };
                GROUP_HEAD + PAGE_ROW * rows as f32 + GROUP_GAP
            })
            .sum()
    }

    /// 光标进归档页的搜索框：打字就筛，↑↓ 选一条，Enter 查看。
    pub(super) fn focus_archive_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(browse) = &self.archive_page {
            browse
                .search
                .update(cx, |state, cx| state.focus(window, cx));
        }
    }

    /// 归档页分两栏：列表和选着的那条都看得到。
    fn two_panes(&self) -> bool {
        self.archive_page.is_some() && self.archive_wide
    }

    /// 后退一步（标题栏的 ←、Esc、顶栏的「‹」）：整页看着一条归档时回到列表，在归档页时回到会话。没在看
    /// 归档是 false。
    pub(super) fn back_from_archive(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.from_search = false;
        let whole = !self.two_panes();
        if self.archive.take().is_some() && self.archive_page.is_some() && whole {
            self.focus_archive_search(window, cx);
            cx.notify();
            return true;
        }
        if self.archive_page.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
            return true;
        }
        false
    }

    /// 后退会回到哪（标题栏后退按钮的提示）：整页看着一条归档时是归档页，在归档页时是会话。
    pub(super) fn archive_back_label(&self) -> Option<SharedString> {
        match (&self.archive, &self.archive_page) {
            (Some(_), Some(_)) if !self.two_panes() => Some(tr("已归档").into()),
            (_, Some(_)) => Some(fr_core::i18n::trc("页面", "会话").into()),
            _ => None,
        }
    }

    /// 归档页里现在列着的：按组，搜索筛过的；每条带它显示的名字。没筛出东西的组不列。
    fn listed_archives(&self, cx: &App) -> Vec<Listed> {
        let query = (self.archive_page.as_ref())
            .map(|browse| browse.search.read(cx).value().to_string())
            .unwrap_or_default();
        let app = self.app.read(cx);
        grouped(self.side_archives(cx))
            .into_iter()
            .filter_map(|(place, items)| {
                let name: SharedString = match &place {
                    Place::Repo(entry) => app.repo_name(entry),
                    Place::Temp => tr("临时会话").into(),
                };
                let items: Vec<(SideArchive, SharedString)> = items
                    .into_iter()
                    .map(|item| {
                        let label = Self::archive_label(&item.machine, &item.info, cx);
                        (item, label)
                    })
                    .filter(|(item, label)| matches(&query, &[label, &item.info.last, &name]))
                    .collect();
                (!items.is_empty()).then_some((place, name, items))
            })
            .collect()
    }

    /// 归档页里从上到下能选的归档：收起的组里的不算，搜索时组都展开着。
    fn archive_picks(&self, cx: &App) -> Vec<SideArchive> {
        let Some(browse) = &self.archive_page else {
            return Vec::new();
        };
        let searching = !browse.search.read(cx).value().trim().is_empty();
        self.listed_archives(cx)
            .into_iter()
            .filter(|(place, ..)| searching || !browse.shut.contains(place))
            .flat_map(|(_, _, items)| items.into_iter().map(|(item, _)| item))
            .collect()
    }

    /// 归档页上的 ↑↓：选上一条、下一条；分两栏时右边跟着换。
    fn step_archive(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picks = self.archive_picks(cx);
        let Some(browse) = &mut self.archive_page else {
            return;
        };
        let at = (browse.cursor.as_ref()).and_then(|(machine, id)| {
            picks
                .iter()
                .position(|item| item.machine == *machine && item.info.id == *id)
        });
        let next = match (at, down) {
            (Some(at), true) => (at + 1).min(picks.len().saturating_sub(1)),
            (Some(at), false) => at.saturating_sub(1),
            (None, _) => 0,
        };
        let next = picks.get(next);
        browse.cursor = next.map(|item| (item.machine.clone(), item.info.id.clone()));
        self.follow_archive_cursor(cx);
        if let Some(item) = next.filter(|_| self.two_panes()) {
            self.peek_archive(item, window, cx);
        }
        cx.notify();
    }

    /// 选着的那条滚进视野，离上下边留一点空；它是组里第一条时连组的头一起露出来。滚动的那一层只认得
    /// 它的子元素（一组一块），行的位置按高度自己算。
    fn follow_archive_cursor(&self, cx: &App) {
        let Some(browse) = &self.archive_page else {
            return;
        };
        let Some((machine, id)) = &browse.cursor else {
            return;
        };
        let searching = !browse.search.read(cx).value().trim().is_empty();
        let (mut y, mut found) = (0., None);
        for (place, _, items) in self.listed_archives(cx) {
            let head = y;
            y += GROUP_HEAD;
            if searching || !browse.shut.contains(&place) {
                for (at, (item, _)) in items.iter().enumerate() {
                    if item.machine == *machine && item.info.id == *id {
                        found = Some((if at == 0 { head } else { y }, y + PAGE_ROW));
                    }
                    y += PAGE_ROW;
                }
            }
            if found.is_some() {
                break;
            }
            y += GROUP_GAP;
        }
        let height = f32::from(browse.scroll.bounds().size.height);
        let Some((top, bottom)) = found.filter(|_| height > PAGE_ROW * 3.) else {
            return;
        };
        let (top, bottom) = ((top - FOLLOW_GAP).max(0.), bottom + FOLLOW_GAP);
        let mut offset = browse.scroll.offset();
        let scrolled = -f32::from(offset.y);
        if top < scrolled {
            offset.y = px(-top);
        } else if bottom > scrolled + height {
            offset.y = px(height - bottom);
        } else {
            return;
        }
        browse.scroll.set_offset(offset);
    }

    /// 归档页上、光标不在搜索框里时的键：↑↓ 选一条，Enter 查看（和在搜索框里一样）。认了是 true。
    pub(super) fn archive_page_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.archive_page.is_none() || (self.archive.is_some() && !self.two_panes()) {
            return false;
        }
        match key {
            "down" => self.step_archive(true, window, cx),
            "up" => self.step_archive(false, window, cx),
            "enter" => self.open_archive_cursor(window, cx),
            _ => return false,
        }
        true
    }

    /// 右边是归档、搜索页、外部对话时的 Esc：后退一步（[`Self::back_step`]）。都不是的是 false。
    pub(super) fn archive_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.archive.is_none() && self.archive_page.is_none() && !self.searching {
            return false;
        }
        self.back_step(window, cx)
    }

    /// 归档页上的 Enter：查看选着的那条，没选就是第一条。
    fn open_archive_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picks = self.archive_picks(cx);
        let cursor = (self.archive_page.as_ref()).and_then(|browse| browse.cursor.clone());
        let item = match cursor {
            Some((machine, id)) => picks
                .iter()
                .find(|item| item.machine == machine && item.info.id == id),
            None => picks.first(),
        };
        if let Some(item) = item.cloned() {
            self.open_archive(&item, window, cx);
        }
    }

    /// 归档页上抢先看的键：↑↓ 选一条（搜索框是单行的，不用这两个键），Esc 先清搜索、再回到会话。
    fn on_archive_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.step_archive(true, window, cx),
            "up" => self.step_archive(false, window, cx),
            "escape" => {
                let search = (self.archive_page.as_ref()).map(|browse| browse.search.clone());
                match search.filter(|search| !search.read(cx).value().is_empty()) {
                    Some(search) => search.update(cx, |state, cx| state.set_value("", window, cx)),
                    None => drop(self.back_from_archive(window, cx)),
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn toggle_archive_group(&mut self, place: &Place, cx: &mut Context<Self>) {
        if let Some(browse) = &mut self.archive_page {
            if !browse.shut.remove(place) {
                browse.shut.insert(place.clone());
            }
            browse.cursor = None;
            cx.notify();
        }
    }

    /// 归档页（右边整页）：顶栏是标题、条数和搜索框，下面是列表；够宽时右边是选着的那条。
    pub(super) fn render_archive_page(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let browse = self.archive_page.as_ref()?;
        let theme = cx.theme();
        let (bg, border, muted) = (theme.background, theme.border, theme.muted_foreground);
        let total = self.archive_count(cx);
        let searching = !browse.search.read(cx).value().trim().is_empty();
        let groups = self.listed_archives(cx);
        let mut index = 0;
        let mut list: Vec<AnyElement> = Vec::new();
        for (at, (place, name, items)) in groups.iter().enumerate() {
            let open = searching || !browse.shut.contains(place);
            list.push(self.render_archive_group(at, place, name, items, open, &mut index, cx));
        }
        let empty = list.is_empty().then(|| {
            div()
                .py(px(48.))
                .text_center()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(match total {
                    0 => tr("暂无归档"),
                    _ => tr("没有匹配的归档"),
                })
        });
        let header = h_flex()
            .flex_none()
            .h(px(HEAD_HEIGHT))
            .pl(px(24.))
            .pr(px(14.))
            .gap(px(14.))
            .capture_key_down(cx.listener(Self::on_archive_key))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(ui::text_px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("已归档")),
                    )
                    .child(
                        div()
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(tf!("{n} 个会话", n = total)),
                    ),
            )
            .child(ui::search_field(&browse.search, cx).flex_none().w(px(220.)));
        let detail = self
            .archive_wide
            .then(|| self.archive_detail(false, window, cx));
        let list = v_flex()
            .id("archive-groups")
            .min_h_0()
            .capture_key_down(cx.listener(Self::on_archive_key))
            .overflow_y_scroll()
            .track_scroll(&browse.scroll)
            .px(px(8.))
            .pb(px(20.))
            .gap(px(GROUP_GAP))
            .children(list)
            .children(empty)
            .map(|list| match detail.is_some() {
                true => list.flex_none().w(px(LIST_WIDTH)).h_full(),
                false => list.flex_1().min_w_0().h_full(),
            })
            .test_support();
        let detail = detail.map(|detail| {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .border_l_1()
                .border_color(border)
                .children(detail)
        });
        Some(
            v_flex()
                .id("archive-page")
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(bg)
                .child(header)
                .child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_stretch()
                        .child(list)
                        .children(detail),
                )
                .into_any_element(),
        )
    }

    /// 归档页里的一组：小标题是仓库名、条数，点一下收起、展开；下面一条一行。
    #[allow(clippy::too_many_arguments)]
    fn render_archive_group(
        &self,
        at: usize,
        place: &Place,
        name: &SharedString,
        items: &[(SideArchive, SharedString)],
        open: bool,
        index: &mut usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, active) = (theme.muted_foreground, theme.foreground, theme.list_active);
        let dim = ui::tones(cx).dim;
        let lit = (self.archive_page.as_ref()).is_some_and(|page| page.lit.as_ref() == Some(place));
        let tip = match place {
            Place::Temp => name.to_string(),
            Place::Repo(entry) => match entry.server.is_some() {
                true => tf!(
                    "{path}（{place}）",
                    path = &entry.path,
                    place = Self::place(self.app.read(cx), entry)
                ),
                false => entry.path.clone(),
            },
        };
        let for_click = place.clone();
        let head = h_flex()
            .id(("archive-group", at))
            .test_support()
            .flex_none()
            .h(px(GROUP_HEAD))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .when(lit, |el| el.bg(active).text_color(fg))
            .when(!lit, |el| el.hover(|s| s.text_color(fg)))
            .child(
                ui::clipped_with_tip(("archive-group-name", at), name.clone(), tip).flex_shrink(1.),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(dim)
                    .child(items.len().to_string()),
            )
            .when(!open, |el| {
                el.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.))
                        .flex_none()
                        .text_color(dim),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_archive_group(&for_click, cx)));
        let mut rows: Vec<AnyElement> = Vec::new();
        if open {
            for (item, label) in items {
                rows.push(self.render_archive_row(*index, item, label.clone(), cx));
                *index += 1;
            }
        }
        v_flex()
            .flex_none()
            .child(head)
            .children(rows)
            .into_any_element()
    }

    /// 归档页里的一行：程序图标、名称、结束的时刻；别的在它的详情里。
    fn render_archive_row(
        &self,
        index: usize,
        item: &SideArchive,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (hover, selected, muted) =
            (theme.list_hover, theme.list_active, theme.muted_foreground);
        let is = |machine: &str, id: &str| machine == item.machine && id == item.info.id;
        let shown = (self.archive.as_ref()).filter(|_| self.two_panes());
        let on = match shown {
            Some(peek) => is(&peek.machine, &peek.id),
            None => (self.archive_page.as_ref())
                .and_then(|page| page.cursor.as_ref())
                .is_some_and(|(machine, id)| is(machine, id)),
        };
        let ended = both_when(&item.machine, item.info.ended, cx);
        let ended = tf!("{when} 结束", when = ended);
        let (for_open, for_menu) = (item.clone(), item.clone());
        let view = cx.entity().downgrade();
        h_flex()
            .id(("archive-row", index))
            .test_support()
            .flex_none()
            .h(px(PAGE_ROW))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(ui::text_px(13.5))
            .when(on, |el| el.bg(selected).font_weight(FontWeight::MEDIUM))
            .when(!on, |el| el.hover(|s| s.bg(hover)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_archive(&for_open, window, cx);
            }))
            .child(Self::archive_icon(&item.machine, &item.info, cx))
            .child(ui::clipped(("archive-row-name", index), label).flex_1())
            .child(
                div()
                    .id(("archive-row-when", index))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(ui::text_px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(muted)
                    .tooltip(move |window, cx| ui::tip(ended.clone(), window, cx))
                    .child(short_when(item.info.ended)),
            )
            .context_menu(move |menu, _, cx| {
                let resume = can_continue(&for_menu.machine, &for_menu.info, cx);
                let (go, del, export) = (view.clone(), view.clone(), view.clone());
                let exports = for_menu.info.talk().map(|_| for_menu.clone());
                let (open, delete) = (for_menu.clone(), for_menu.clone());
                menu.when(resume, |menu| {
                    menu.item(
                        PopupMenuItem::new(tr("继续对话")).on_click(move |_, window, cx| {
                            go.update(cx, |this, cx| {
                                this.open_archive(&open, window, cx);
                                this.continue_archive(window, cx);
                            })
                            .ok();
                        }),
                    )
                })
                .when_some(exports, |menu, item| {
                    menu.item(
                        PopupMenuItem::new(tr("导出对话…")).on_click(move |_, window, cx| {
                            export
                                .update(cx, |this, cx| {
                                    this.export_archive(&item.machine, &item.info, window, cx)
                                })
                                .ok();
                        }),
                    )
                })
                .item(
                    PopupMenuItem::new(tr("删除")).on_click(move |_, window, cx| {
                        del.update(cx, |this, cx| {
                            this.delete_archive(&delete.machine, &delete.info.id, window, cx)
                        })
                        .ok();
                    }),
                )
            })
            .into_any_element()
    }

    /// 看一条归档，焦点放到会话页上：搜索框不画了，Esc、F6 这些键才有人接。
    pub(super) fn open_archive(
        &mut self,
        item: &SideArchive,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.peek_archive(item, window, cx);
        self.focus.focus(window, cx);
    }

    /// 右边显示一条归档存下的画面。
    fn peek_archive(&mut self, item: &SideArchive, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(browse) = &mut self.archive_page {
            browse.cursor = Some((item.machine.clone(), item.info.id.clone()));
        }
        if self
            .archive
            .as_ref()
            .is_some_and(|peek| peek.id == item.info.id && peek.machine == item.machine)
        {
            return;
        }
        let Some(conn) = self.board.read(cx).archive_conn(&item.machine) else {
            let host = self.app.read(cx).machine_name(&item.machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        let (id, cols, rows) = (item.info.id.clone(), item.info.cols, item.info.rows);
        let view = cx.new(|cx| TerminalView::archived(&conn, &id, cols, rows, window, cx));
        let (entry, owner) = (item.entry.clone(), view.clone());
        let cover = self.archive_cover(&item.machine, &item.info, entry, owner, window, cx);
        log::info!("Sessions: viewing archive {id}");
        self.archive = Some(ArchivePeek {
            machine: item.machine.clone(),
            id,
            entry: item.entry.clone(),
            view,
            cover,
        });
        cx.notify();
    }

    /// 归档 `info` 存下的画面（`owner`）上盖的对话：归档不改变展示，选的是看对话就盖；全屏的 AI 程序
    /// 只剩最后一屏，也盖（[`Archived::transcript`]）。
    fn archive_cover(
        &self,
        machine: &str,
        info: &Archived,
        entry: RepoEntry,
        owner: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Cover> {
        let term = archive_term(machine, &info.id);
        let agent = info.transcript(self.wants_talk(&term, info.chat_first(), cx))?;
        let conn = self.board.read(cx).archive_conn(machine)?;
        Some(Self::cover(
            conn,
            (term, 0),
            agent,
            entry,
            owner,
            FRAME,
            window,
            cx,
        ))
    }

    /// 顶栏的切换：显示着的归档在存下的画面和程序存的对话之间换。
    fn toggle_archive_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(info), Some(peek)) = (self.shown_archive(cx), self.archive.as_mut()) else {
            return;
        };
        let (machine, entry, owner) = (peek.machine.clone(), peek.entry.clone(), peek.view.clone());
        if let Some(cover) = peek.cover.take() {
            cover.lift(cx);
        }
        let term = archive_term(&machine, &info.id);
        let chat = !self.wants_talk(&term, info.chat_first(), cx);
        self.talk_show.insert(term, chat);
        let cover = self.archive_cover(&machine, &info, entry, owner, window, cx);
        if let Some(peek) = self.archive.as_mut() {
            peek.cover = cover;
        }
        cx.notify();
    }

    /// 显示着的归档是哪一条、存下的画面上盖没盖着对话（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn shown_archive_cover(&self, cx: &App) -> Option<(String, bool)> {
        let peek = self.archive.as_ref()?;
        Some((peek.id.clone(), peek.view.read(cx).covered()))
    }

    /// 不再显示归档（左边选了别的、新建会话、会话接上了）：显示着的那一条和归档页一起关掉。
    pub(super) fn close_archive(&mut self, cx: &mut Context<Self>) {
        self.leave_search(cx);
        let peeking = self.archive.take().is_some();
        if self.archive_page.take().is_some() || peeking {
            cx.notify();
        }
    }

    /// 显示着的那条归档现在的样子；已经不在了（删了、超出条数被删了）是 None。
    fn shown_archive(&self, cx: &App) -> Option<Archived> {
        let peek = self.archive.as_ref()?;
        self.board
            .read(cx)
            .archive(&peek.machine, &peek.id)
            .cloned()
    }

    /// 画之前：显示着的归档已经不在了（删了、超出条数被删了）就不显示。分两栏时右边不空着：没选的显示
    /// 选到过的那条，不然是第一条。
    pub(super) fn sync_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.archive.is_some() && self.shown_archive(cx).is_none() {
            self.archive = None;
        }
        if !self.two_panes() || self.archive.is_some() || self.aside.is_some() {
            return;
        }
        let picks = self.archive_picks(cx);
        let cursor = (self.archive_page.as_ref()).and_then(|browse| browse.cursor.clone());
        let item = picks
            .iter()
            .find(|item| {
                (cursor.as_ref())
                    .is_some_and(|(machine, id)| *machine == item.machine && *id == item.info.id)
            })
            .or_else(|| picks.first());
        let live = |item: &&SideArchive| self.board.read(cx).archive_conn(&item.machine).is_some();
        if let Some(item) = item.filter(live).cloned() {
            self.peek_archive(&item, window, cx);
        }
    }

    /// 「继续」：在原目录新开一个会话，接着这次对话；这条归档不再留着（新开的结束时会再归档）。
    pub(super) fn continue_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.shown_archive(cx) else {
            return;
        };
        let machine = self
            .archive
            .as_ref()
            .map(|peek| peek.machine.clone())
            .unwrap_or_default();
        let Some(start) = resume_start(&machine, &info, cx) else {
            return;
        };
        let Some(peek) = self.archive.take() else {
            return;
        };
        log::info!("Sessions: resuming archive {} ({})", peek.id, info.program);
        let term = archive_term(&machine, &info.id);
        self.raising = None;
        let talk = (peek.cover.as_ref()).filter(|_| self.wants_talk(&term, info.chat_first(), cx));
        if let Some(cover) = talk {
            self.raise(None, cover.view().clone(), cx);
        }
        let conn = self.board.read(cx).archive_conn(&peek.machine);
        // 主机认得的：程序接上了 kuaid 再删归档（会话号接不上时归档还在）；旧版的照原来马上删
        let later = (conn.as_ref()).is_some_and(|conn| conn.can(fr_core::protocol::CAP_TERM_SLEEP));
        let continued = later.then(|| peek.id.clone());
        let (dir, tree) = match info.made.clone() {
            // 为它新建的工作树：开在那里，删了的由 kuaid 照分支建回来
            Some(made) => (made.path.clone(), Some(super::Tree::Again(made))),
            None => (launch_dir(&peek.entry.path, &info.cwd), None),
        };
        let entry = peek.entry.clone();
        self.new_terminal_first(entry, dir, Some(start), None, tree, continued, window, cx);
        if let Some(conn) = conn.filter(|_| !later) {
            let delete = conn.archive_delete(&peek.id);
            cx.background_executor()
                .spawn(async move {
                    if let Err(err) = delete.await {
                        log::warn!("Could not delete resumed archive: {err:#}");
                    }
                })
                .detach();
        }
        cx.notify();
    }

    /// 会话 `slot`（正在开的是 None）连上对话之前，右边接着显示 `view`。
    pub(super) fn raise(
        &mut self,
        slot: Option<TermSlot>,
        view: Entity<fr_chat::chat::ChatView>,
        cx: &mut Context<Self>,
    ) {
        self.raising = Some(Raising {
            slot,
            view,
            at: std::time::Instant::now(),
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RAISE).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// 右边接着显示的原来那份对话：等过头了、换到了别的会话的没有。
    pub(super) fn raising(&self) -> Option<&Raising> {
        let raising = (self.raising.as_ref()).filter(|raising| raising.at.elapsed() < RAISE)?;
        let here = |slot: &TermSlot| self.shown.as_ref() == Some(slot);
        (raising.slot.as_ref().is_none_or(here)).then_some(raising)
    }

    /// 删除一条归档（先问一句）。
    pub(super) fn delete_archive(
        &mut self,
        machine: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 归档页上一行一个「删除」：问的时候写出是哪一条
        let Some(info) = self.board.read(cx).archive(machine, id).cloned() else {
            return;
        };
        let name = Self::archive_label(machine, &info, cx);
        let view = cx.entity().downgrade();
        let (machine, id) = (machine.to_string(), id.to_string());
        fr_ui::ui::confirm_in(
            tf!("删除归档「{name}」？", name),
            tr("删除后无法恢复。").to_string(),
            tr("删除"),
            true,
            window,
            cx,
            move |window, cx| {
                view.update(cx, |this, cx| this.delete_now(&machine, &id, window, cx))
                    .ok();
            },
        );
    }

    fn delete_now(&mut self, machine: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.board.read(cx).archive_conn(machine) else {
            let host = self.app.read(cx).machine_name(machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        if self
            .archive
            .as_ref()
            .is_some_and(|peek| peek.id == id && peek.machine == machine)
        {
            // 删的是显示着的那条：分两栏时接着看它下面的（没有就上面的），不然回到列表
            let picks = self.archive_picks(cx);
            let at = (picks.iter()).position(|one| one.info.id == id && one.machine == machine);
            let next = at.and_then(|at| picks.get(at + 1).or(picks.get(at.checked_sub(1)?)));
            if let Some(browse) = &mut self.archive_page {
                browse.cursor = next.map(|one| (one.machine.clone(), one.info.id.clone()));
            }
            self.archive = None;
            match self.archive_page.is_some() {
                true => self.focus_archive_search(window, cx),
                false => self.focus.focus(window, cx),
            }
        }
        let delete = conn.archive_delete(id);
        cx.spawn_in(window, async move |_, cx| {
            if let Err(err) = delete.await {
                cx.update(|window, cx| {
                    let text = tf!("无法删除归档：{err}", err = format!("{err:#}"));
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// 连着主机：能归档。
    pub(super) fn can_archive(&self, row: &Row, cx: &App) -> bool {
        self.board.read(cx).conn(&row.id.machine).is_some()
    }

    /// 右键「归档」：请 kuaid 存下再结束。
    pub(super) fn archive_term(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.find(slot, cx) else {
            return;
        };
        if !self.can_archive(&row, cx) {
            return self.end(slot, window, cx);
        }
        log::info!("Sessions: archiving {}", row.id.term);
        self.finish_term(slot, &row.id, true, window, cx);
    }

    /// 整页看着一条归档时画的：分两栏时它在归档页里（[`Self::render_archive_page`]）。
    pub(super) fn render_archive(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.two_panes() {
            true => None,
            false => self.archive_detail(true, window, cx),
        }
    }

    /// 选着的那条归档：名称（`whole` 整页看时在顶栏里，前面能后退），哪个程序、哪个仓库、为什么归档，几个
    /// 操作，下面是存下的画面或对话。
    fn archive_detail(
        &self,
        whole: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let peek = self.archive.as_ref()?;
        let info = self.shown_archive(cx)?;
        let picked = info.start.as_ref().and_then(|start| start.runner.clone());
        let mark = runner::mark_on(self.app.read(cx), &peek.machine, picked.as_ref());
        let resume = can_continue(&peek.machine, &info, cx);
        // 开着它的插件不在了：继续不了，写明
        let gone = match resume {
            true => runner::gone(&self.lacks, &peek.machine, picked.as_ref(), cx),
            false => None,
        };
        let (lost, mend) = match gone {
            Some(gone) => (gone.text, gone.mend),
            None => (String::new(), None),
        };
        let theme = cx.theme();
        let (bg, muted, warning, danger) = (
            theme.background,
            theme.muted_foreground,
            theme.warning,
            theme.danger,
        );
        let label = Self::archive_label(&peek.machine, &info, cx);
        let tag = (mark.as_ref()).map(|mark| runner::tag("archive-in", mark, window, cx));
        let title = ui::clipped("archive-title", label.clone())
            .test_support()
            .aria_label(label)
            .flex_shrink(1.)
            .font_weight(FontWeight::SEMIBOLD);
        let bar = |id: &'static str| h_flex().id(id).flex_none().gap(px(10.));
        let head = match whole {
            true => bar("archive-head")
                .h(px(HEAD_HEIGHT))
                .pl(px(14.))
                .pr(px(14.))
                .child(
                    ui::head_button("archive-back", IconName::ChevronLeft, false, cx)
                        .test_support()
                        .tooltip(|window, cx| ui::tip(tr("后退"), window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.back_step(window, cx);
                        })),
                )
                .child(title.text_size(ui::text_px(15.)))
                .children(tag),
            false => bar("archive-head")
                .px(px(24.))
                .pt(px(12.))
                .child(title.text_size(ui::text_px(17.)))
                .children(tag),
        };
        let place = match fr_core::protocol::is_session_dir(&peek.entry.path) {
            true => tr("临时会话").to_string(),
            false => self.app.read(cx).repo_name(&peek.entry).to_string(),
        };
        let program = fr_core::program::Program::by_bin(&info.program);
        let detail = [
            program.map(|program| program.name.to_string()),
            Some(place),
            info.reason_text().map(|reason| reason.to_string()),
            Some(tf!(
                "{when} 结束",
                when = both_when(&peek.machine, info.ended, cx)
            )),
        ];
        let detail = detail.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let detail = ui::clipped("archive-detail", detail.clone())
            .test_support()
            .aria_label(detail)
            .text_size(ui::text_px(12.5))
            .text_color(muted);
        let lack = (!lost.is_empty()).then(|| {
            h_flex()
                .mt(px(6.))
                .gap(px(7.))
                .text_size(ui::text_px(12.5))
                .child(
                    ui::icon_small(IconName::TriangleAlert)
                        .flex_none()
                        .text_color(warning),
                )
                .child(
                    ui::clipped("archive-lost", lost.clone())
                        .test_support()
                        .aria_label(lost.clone()),
                )
        });
        let go_tip = match (&mark, lost.is_empty()) {
            (_, false) => lost.clone(),
            (Some(mark), _) => tf!("在「{place}」中新建会话并继续对话", place = mark.tip),
            (None, _) => tr("在原目录新建会话并继续对话").to_string(),
        };
        // 存下的画面和程序存的对话能切换着看
        let talk = info.switches().then(|| {
            let term = archive_term(&peek.machine, &info.id);
            let text = match self.wants_talk(&term, info.chat_first(), cx) {
                true => tr("切换到终端"),
                false => tr("切换到对话"),
            };
            ui::page_button(Button::new("archive-talk").secondary(), text)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_archive_talk(window, cx)))
        });
        let export = info.talk().map(|_| {
            let (machine, info) = (peek.machine.clone(), info.clone());
            ui::page_button(Button::new("archive-export").secondary(), tr("导出…")).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.export_archive(&machine, &info, window, cx)
                }),
            )
        });
        let (machine, archive_id) = (peek.machine.clone(), peek.id.clone());
        let acts = h_flex()
            .flex_wrap()
            .mt(px(12.))
            .gap(px(6.))
            .when(resume, |acts| {
                acts.child(
                    ui::page_button(Button::new("archive-continue").primary(), tr("继续对话"))
                        .disabled(!lost.is_empty())
                        .tooltip(go_tip)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.continue_archive(window, cx)),
                        ),
                )
            })
            .children(mend)
            .children(talk)
            .children(export)
            .child(
                ui::page_button(Button::new("archive-delete").ghost(), tr("删除…"))
                    .text_color(danger)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.delete_archive(&machine, &archive_id, window, cx)
                    })),
            );
        Some(
            v_flex()
                .flex_1()
                .min_w_0()
                .size_full()
                .bg(bg)
                .child(head)
                .child(
                    v_flex()
                        .flex_none()
                        .px(px(24.))
                        .pb(px(12.))
                        .child(detail)
                        .children(lack)
                        .child(acts),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .pl(FRAME.left)
                        .pr(FRAME.right)
                        .pb(FRAME.bottom)
                        .overflow_hidden()
                        .child(peek.view.clone()),
                )
                .into_any_element(),
        )
    }
}

/// 这个仓库里没用的最小序号：kuaid 现有的（它可能刚被拉起来，列表还没推过来）、
/// 列表里的、正在开的都算。
pub(super) async fn free_slot(
    this: &WeakEntity<TermOverview>,
    conn: &Connection,
    entry: &RepoEntry,
    cx: &mut AsyncWindowContext,
) -> Result<u32, String> {
    let terms = conn.term_list().await.map_err(|err| format!("{err:#}"))?;
    let mut used: Vec<u32> = terms
        .iter()
        .filter_map(|term| terminal::session_number(&entry.path, &term.key))
        .collect();
    this.update(cx, |this, cx| {
        if let Some((_, rows)) = repo_in(&this.hub(cx), entry) {
            used.extend(rows.iter().map(|row| row.number));
        }
        let opening = this.opening.iter().filter(|slot| slot.entry == *entry);
        used.extend(opening.map(|slot| slot.number));
    })
    .map_err(|err| err.to_string())?;
    Ok(free_number(&used))
}

#[cfg(test)]
mod tests {
    use super::{launch_dir, resume_command, sub_dir};

    #[test]
    fn 继续的命令_带上会话号和预设里的参数() {
        let id = "0f9c2a1e-1b2c-4d5e-8f90-123456789abc";
        assert_eq!(
            resume_command("", "claude", "claude --settings x.json", id).unwrap(),
            format!("claude --settings x.json --resume {id}")
        );
        assert_eq!(
            resume_command("", "codex", "codex --no-alt-screen", id).unwrap(),
            format!("codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("", "codex", "codex", id).unwrap(),
            format!("codex resume {id}")
        );
        assert_eq!(
            resume_command(
                "",
                "opencode",
                "opencode --standalone",
                "ses_e03a37fc7ffecvErZYYv2J"
            )
            .unwrap(),
            "opencode --standalone --session ses_e03a37fc7ffecvErZYYv2J"
        );
        assert_eq!(
            resume_command("", "agy", "agy", id).unwrap(),
            format!("agy --conversation {id}")
        );
        assert_eq!(resume_command("", "gemini", "gemini", id), None);
    }

    #[test]
    fn 会话开在仓库的哪个子目录() {
        assert_eq!(sub_dir("C:/repo", "c:\\Repo\\crates\\app"), "crates/app");
        assert_eq!(sub_dir("C:/repo", "C:/repo"), "");
        assert_eq!(sub_dir("C:/repo", "C:/repo2/x"), "");
        assert_eq!(sub_dir("/home/a/repo", "/home/a/repo/src/"), "src");
        assert_eq!(sub_dir("/home/a/repo", "/home/a/Repo/src"), "");
        // Linux 上反斜杠是名字里的字符，不当分隔符
        assert_eq!(sub_dir("/home/a/repo", "/home/a/repo/a\\b"), "a\\b");
    }

    #[test]
    fn 重开会话的目录_仓库外的工作树给完整路径_不退回仓库根() {
        assert_eq!(launch_dir("C:/repo", "C:\\repo\\src"), "src");
        assert_eq!(launch_dir("C:/repo", "c:\\Repo"), "", "就是仓库根");
        assert_eq!(launch_dir("C:/repo", ""), "", "不知道");
        assert_eq!(launch_dir("C:/repo", "D:/trees/fix"), "D:/trees/fix");
        assert_eq!(
            launch_dir("/home/a/repo", "/home/a/repo-fix"),
            "/home/a/repo-fix"
        );
        assert_eq!(launch_dir("/home/a/repo", "/home/a/repo/"), "");
    }
}
