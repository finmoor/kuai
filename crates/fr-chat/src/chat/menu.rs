//! 输入框里打 `/`、`$`、`@` 弹的菜单（第六版 `.pop.slash`）：对话页、新建会话页共用。
//!
//! 光标前面那个词是 `/`（只在最前面）、`$`、`@` 开头就在输入框旁弹出命令、技能、文件，
//! 上下键选，回车或 Tab 换进去，Esc 收起。

use std::sync::Arc;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::agent::{Command, FilesAsk};
use fr_core::i18n::tr;
use fr_ui::{fonts, ui};
use gpui_kit::component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, TextareaState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::picker;

/// 最多列这么多
const MENU_MAX: usize = 50;
/// 打字停下这么久再去找文件
const FILES_DELAY: Duration = Duration::from_millis(90);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuKind {
    Command,
    Skill,
    File,
}

#[derive(Clone)]
struct MenuItem {
    /// 换进输入框的字（不带后面的空格）
    insert: String,
    label: String,
    detail: String,
}

/// 弹着的菜单。
struct Open {
    kind: MenuKind,
    /// 触发的那个字在输入框里的位置（字节）
    start: usize,
    query: String,
    items: Vec<MenuItem>,
    selected: usize,
}

/// 菜单的状态，放在用它的那一页里。
#[derive(Default)]
pub struct TokenMenu {
    open: Option<Open>,
    /// 按 Esc 收起时的那个词：输入框里它没变就不再弹
    closed: Option<(usize, String)>,
    /// 找过的文件（按输入的字）
    files: Option<(String, Vec<String>)>,
    /// 正在找的
    files_task: Option<Task<()>>,
}

impl TokenMenu {
    /// 收起（话发出去了、换了程序）。
    pub fn hide(&mut self) {
        self.open = None;
    }

    /// 换了目录：收起，找过的文件不再算。
    pub fn reset_files(&mut self) {
        self.open = None;
        self.files = None;
        self.files_task = None;
    }
}

/// 用菜单的那一页。
pub trait MenuHost: Sized + 'static {
    fn token_menu(&mut self) -> &mut TokenMenu;
    fn menu_input(&self) -> &Entity<TextareaState>;
    /// 现在能不能弹（新建会话页开成终端时不弹）
    fn menu_enabled(&self, _cx: &App) -> bool {
        true
    }
    /// 能列的命令、技能
    fn menu_commands(&self, cx: &App) -> Vec<Command>;
    /// 在哪台主机的哪个目录里找文件；没有就不找
    fn menu_files(&self, cx: &App) -> Option<(Arc<Connection>, String)>;
    fn menu_focus(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

/// 输入框里的字变了：光标前面那个词是 `/`、`$`、`@` 开头的就弹菜单，不是就收起。
pub fn refresh<T: MenuHost>(this: &mut T, cx: &mut Context<T>) {
    let (text, cursor) = {
        let input = this.menu_input().read(cx);
        (input.value().to_string(), input.cursor())
    };
    let token = match this.menu_enabled(cx) {
        true => token(&text, cursor),
        false => None,
    };
    let Some((kind, start, query)) = token else {
        let menu = this.token_menu();
        menu.open = None;
        menu.closed = None;
        return;
    };
    let menu = this.token_menu();
    if menu
        .closed
        .as_ref()
        .is_some_and(|(at, closed)| *at == start && *closed == query)
    {
        return;
    }
    menu.closed = None;
    let items = match kind {
        MenuKind::Command | MenuKind::Skill => command_items(&this.menu_commands(cx), kind, &query),
        MenuKind::File => {
            find_files(this, &query, cx);
            let menu = this.token_menu();
            match &menu.files {
                Some((asked, paths)) if *asked == query => paths
                    .iter()
                    .take(MENU_MAX)
                    .map(|path| MenuItem {
                        insert: format!("@{path}"),
                        label: path.clone(),
                        detail: String::new(),
                    })
                    .collect(),
                // 还在找：先留着上一次的
                _ => match &menu.open {
                    Some(open) if open.kind == MenuKind::File => open.items.clone(),
                    _ => Vec::new(),
                },
            }
        }
    };
    let menu = this.token_menu();
    if items.is_empty() && kind != MenuKind::File {
        menu.open = None;
        return;
    }
    let selected = match &menu.open {
        Some(open) if open.kind == kind && open.start == start && open.query == query => {
            open.selected.min(items.len().saturating_sub(1))
        }
        _ => 0,
    };
    menu.open = Some(Open {
        kind,
        start,
        query,
        items,
        selected,
    });
}

/// 命令、技能里对得上的，开头对上的排前面。
fn command_items(commands: &[Command], kind: MenuKind, query: &str) -> Vec<MenuItem> {
    let skill = kind == MenuKind::Skill;
    let sigil = if skill { '$' } else { '/' };
    let mut list: Vec<(usize, MenuItem)> = commands
        .iter()
        .filter(|command| command.skill == skill)
        .filter_map(|command| {
            let rank = rank(&command.name, query)?;
            Some((
                rank,
                MenuItem {
                    insert: format!("{sigil}{}", command.name),
                    label: format!("{sigil}{}", command.name),
                    detail: command.detail.clone(),
                },
            ))
        })
        .collect();
    list.sort_by_key(|(rank, _)| *rank);
    list.into_iter()
        .map(|(_, item)| item)
        .take(MENU_MAX)
        .collect()
}

/// 去主机上找文件（打字停下一会儿再找；找过的同一个词不再找）。没有目录的算没找到。
fn find_files<T: MenuHost>(this: &mut T, query: &str, cx: &mut Context<T>) {
    if this
        .token_menu()
        .files
        .as_ref()
        .is_some_and(|(asked, _)| asked == query)
    {
        return;
    }
    let Some((conn, cwd)) = this.menu_files(cx) else {
        let menu = this.token_menu();
        menu.files_task = None;
        menu.files = Some((query.to_string(), Vec::new()));
        return;
    };
    let ask = FilesAsk {
        cwd,
        query: query.to_string(),
        limit: MENU_MAX,
    };
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(FILES_DELAY).await;
        let result = conn.agent_files(&ask).await;
        this.update(cx, |this, cx| {
            let paths = match result {
                Ok(files) => files.paths,
                Err(err) => {
                    log::info!("输入框菜单：找不到文件：{err:#}");
                    Vec::new()
                }
            };
            let menu = this.token_menu();
            menu.files_task = None;
            menu.files = Some((ask.query.clone(), paths));
            refresh(this, cx);
            cx.notify();
        })
        .ok();
    });
    this.token_menu().files_task = Some(task);
}

/// 上下键在菜单里挪；没弹菜单返回 false（交给输入框）。
pub(crate) fn step<T: MenuHost>(this: &mut T, delta: i32, cx: &mut Context<T>) -> bool {
    let Some(open) = &mut this.token_menu().open else {
        return false;
    };
    let count = open.items.len();
    if count == 0 {
        return false;
    }
    open.selected = (open.selected as i32 + delta).rem_euclid(count as i32) as usize;
    cx.notify();
    true
}

/// 回车、Tab：把菜单里选着的换进输入框；没弹菜单返回 false。
pub(crate) fn pick<T: MenuHost>(this: &mut T, window: &mut Window, cx: &mut Context<T>) -> bool {
    let Some(open) = &this.token_menu().open else {
        return false;
    };
    let Some(item) = open.items.get(open.selected).cloned() else {
        return false;
    };
    let start = open.start;
    insert(this, start, &item, window, cx);
    true
}

fn insert<T: MenuHost>(
    this: &mut T,
    start: usize,
    item: &MenuItem,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let input = this.menu_input().clone();
    let cursor = input.read(cx).cursor();
    input.update(cx, |input, cx| {
        input.set_selected_range(start..cursor.max(start), cx);
        input.replace(format!("{} ", item.insert), window, cx);
    });
    this.token_menu().open = None;
    this.menu_focus(window, cx);
    cx.notify();
}

/// Esc：收起菜单（输入框里那个词没变就不再弹）；没弹菜单返回 false。
pub(crate) fn close<T: MenuHost>(this: &mut T, cx: &mut Context<T>) -> bool {
    let menu = this.token_menu();
    let Some(open) = menu.open.take() else {
        return false;
    };
    menu.closed = Some((open.start, open.query));
    cx.notify();
    true
}

/// 弹着菜单时：上下、回车、Tab、Esc 归菜单（在输入框自己处理之前截下）。
pub fn keys<T: MenuHost, E: InteractiveElement>(el: E, cx: &mut Context<T>) -> E {
    el.capture_action(cx.listener(|this: &mut T, _: &MoveUp, _, cx| {
        if step(this, -1, cx) {
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this: &mut T, _: &MoveDown, _, cx| {
        if step(this, 1, cx) {
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this: &mut T, action: &Enter, window, cx| {
        if !action.shift && !action.secondary && pick(this, window, cx) {
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this: &mut T, _: &IndentInline, window, cx| {
        if pick(this, window, cx) {
            cx.stop_propagation();
        }
    }))
    .capture_action(cx.listener(|this: &mut T, _: &Escape, _, cx| {
        if close(this, cx) {
            cx.stop_propagation();
        }
    }))
}

/// 弹在输入框哪一边：对话页的输入框在底下，弹在上面；新建会话页的在中间，上面放不下，弹在下面。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
}

/// 菜单。放在输入框所在的卡片里（卡片要 `relative`）。
pub fn render<T: MenuHost>(this: &mut T, side: Side, cx: &mut Context<T>) -> Option<AnyElement> {
    let menu = this.token_menu();
    let searching = menu.files_task.is_some();
    let open = menu.open.as_ref()?;
    let (kind, start, selected) = (open.kind, open.start, open.selected);
    let items = open.items.clone();
    let theme = cx.theme();
    let (muted, hover, popover) = (theme.muted_foreground, theme.list_hover, theme.popover);
    let tones = ui::tones(cx);
    let title = match kind {
        MenuKind::Command => tr("命令"),
        MenuKind::Skill => tr("技能"),
        MenuKind::File => tr("文件"),
    };
    let rows: Vec<AnyElement> = match items.is_empty() {
        true => vec![
            picker::empty(
                match searching {
                    true => tr("正在查找…"),
                    false => tr("无匹配结果"),
                },
                cx,
            )
            .into_any_element(),
        ],
        false => items
            .into_iter()
            .enumerate()
            .map(|(at, item)| {
                let mono = kind == MenuKind::File;
                let detail = item.detail.clone();
                h_flex()
                    .id(("chat-menu", at))
                    .w_full()
                    .min_h(px(32.))
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(at == selected, |el| el.bg(hover))
                    .hover(|s| s.bg(hover))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(if mono { 1. } else { 0.5 }))
                            .truncate()
                            .font_family(fonts::mono())
                            .text_size(fonts::chat_px(13.))
                            .child(item.label.clone()),
                    )
                    .when(!detail.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(fonts::chat_px(12.5))
                                .text_color(muted)
                                .child(detail),
                        )
                    })
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |this: &mut T, _, window, cx| {
                        insert(this, start, &item, window, cx)
                    }))
                    .into_any_element()
            })
            .collect(),
    };
    Some(
        deferred(
            v_flex()
                .id("chat-menu")
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .map(|el| match side {
                    Side::Above => el.bottom(relative(1.)).mb(px(6.)).max_h(px(320.)),
                    Side::Below => el.top(relative(1.)).mt(px(6.)).max_h(px(260.)),
                })
                .overflow_y_scroll()
                .p(px(6.))
                .rounded(px(12.))
                .border_1()
                .border_color(tones.line_strong)
                .bg(popover)
                .shadow_lg()
                .child(
                    div()
                        .px(px(10.))
                        .py(px(4.))
                        .text_size(fonts::chat_px(12.))
                        .text_color(tones.dim)
                        .child(title),
                )
                .children(rows)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        )
        .with_priority(1)
        .into_any_element(),
    )
}

/// 光标前面那个词是不是 `/` 命令（只在最前面）、`$` 技能、`@` 文件：给类别、它在哪、后面的字。
fn token(text: &str, cursor: usize) -> Option<(MenuKind, usize, String)> {
    let before = text.get(..cursor)?;
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8());
    let word = &before[start..];
    let mut chars = word.chars();
    let kind = match chars.next()? {
        '/' if start == 0 => MenuKind::Command,
        '$' => MenuKind::Skill,
        '@' => MenuKind::File,
        _ => return None,
    };
    Some((kind, start, chars.as_str().to_string()))
}

/// 名字对不对得上输入的字：开头对上的排前面，中间有的排后面，对不上是 None。
fn rank(name: &str, query: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(1);
    }
    let (name, query) = (name.to_lowercase(), query.to_lowercase());
    match name.find(&query) {
        Some(0) => Some(0),
        Some(_) => Some(1),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{MenuKind, command_items, rank, token};
    use fr_core::agent::Command;

    #[test]
    fn 光标前面的词() {
        assert!(matches!(token("/com", 4), Some((MenuKind::Command, 0, q)) if q == "com"));
        // `/` 只在最前面算命令
        assert_eq!(token("看看 /com", "看看 /com".len()), None);
        assert!(
            matches!(token("改 @src/ma", "改 @src/ma".len()), Some((MenuKind::File, at, q)) if at == "改 ".len() && q == "src/ma")
        );
        assert!(
            matches!(token("用 $rev", "用 $rev".len()), Some((MenuKind::Skill, _, q)) if q == "rev")
        );
        assert_eq!(token("hello", 5), None);
        assert_eq!(rank("compact", "com"), Some(0));
        assert_eq!(rank("init-compact", "com"), Some(1));
        assert_eq!(rank("review", "xyz"), None);
    }

    #[test]
    fn 命令和技能分开列() {
        let command = |name: &str, skill: bool| Command {
            name: name.into(),
            skill,
            ..Default::default()
        };
        let list = [
            command("init-compact", false),
            command("compact", false),
            command("commit-helper", true),
        ];
        let names = |kind, query| -> Vec<String> {
            command_items(&list, kind, query)
                .into_iter()
                .map(|item| item.insert)
                .collect()
        };
        assert_eq!(
            names(MenuKind::Command, "com"),
            ["/compact", "/init-compact"]
        );
        assert_eq!(names(MenuKind::Skill, ""), ["$commit-helper"]);
    }
}
