//! 输入框里打 `/`、`$`、`@` 弹的菜单（第六版 `.pop.slash`）：对话页、新建会话页共用。
//!
//! 光标前面那个词是 `/`（只在最前面）、`$`、`@` 开头就在输入框旁弹出命令、技能、文件，
//! 上下键选，回车或 Tab 换进去，Esc 收起。插件的接在后面：`/` 里是它的命令，`@` 里一种候选一段（提交、
//! 分支）。怎么认、怎么列在 [`fr_front::tokens`]，几端一样。

use std::sync::Arc;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::agent::{Command, FilesAsk};
use fr_core::i18n::tr;
use fr_core::plugins::MentionAsk;
use fr_core::protocol::{CAP_MAIL, CAP_SHELLS};
use fr_front::tokens::{self, MENTIONS_EACH, MOST, Token, TokenItem, TokenKind, TokenSection};
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, TextareaState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::picker;

/// 打字停下这么久再去找文件、问插件
const FILES_DELAY: Duration = Duration::from_millis(90);

/// 弹着的菜单。
struct Open {
    kind: TokenKind,
    /// 触发的那个字在输入框里的位置（字节）
    start: usize,
    query: String,
    sections: Vec<TokenSection>,
    /// 各段连起来数的第几条
    selected: usize,
    /// 列着的还是上一个词的：这个词的没找回来，先不让选
    stale: bool,
}

impl Open {
    fn items(&self) -> impl Iterator<Item = &TokenItem> {
        self.sections.iter().flat_map(|section| &section.items)
    }

    fn count(&self) -> usize {
        self.sections.iter().map(|one| one.items.len()).sum()
    }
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
    /// 插件给的候选（按输入的字）
    mentions: Option<(String, Vec<TokenSection>)>,
    /// 正在问的：字、那一问。丢掉就是取消
    mentions_task: Option<(String, Task<()>)>,
    /// 这一次打 `@` 叫插件先起来了
    warmed: bool,
}

impl TokenMenu {
    /// 收起（话发出去了、换了程序）。
    pub fn hide(&mut self) {
        self.open = None;
    }

    /// 换了目录：收起，找过的文件、插件的候选不再算。
    pub fn reset_files(&mut self) {
        self.open = None;
        self.files = None;
        self.files_task = None;
        self.drop_mentions();
    }

    /// 不在打 `@` 了：插件的候选不要了，正在问的取消。
    fn drop_mentions(&mut self) {
        self.mentions = None;
        self.mentions_task = None;
        self.warmed = false;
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
    /// 哪台主机：插件的命令、候选是它的
    fn menu_conn(&self, cx: &App) -> Option<Arc<Connection>>;
    /// 在哪个目录里找文件；没有就不找
    fn menu_files(&self, cx: &App) -> Option<String>;
    /// 已经开着的会话（编号）；新建会话页没有
    fn menu_session(&self) -> String {
        String::new()
    }
    /// 列不列插件的命令：要有会话；等着回答确认、提问时，打的字是给它的
    fn menu_plugins(&self) -> bool {
        false
    }
    fn menu_focus(&mut self, window: &mut Window, cx: &mut Context<Self>);
    /// 刚从菜单里换进去一个：要马上做什么的在这里做
    fn menu_picked(&mut self, _: &mut Window, _: &mut Context<Self>) {}
}

/// 输入框左下角的「+」：图片或文件（`pick` 去选），打 `@`、`$` 列出仓库里的文件、技能。只能附文件时
/// 直接去选。
pub fn add_button<T: MenuHost>(
    id: &'static str,
    this: &T,
    pick: fn(&mut T, &mut Context<T>),
    cx: &mut Context<T>,
) -> AnyElement {
    let on = this.menu_enabled(cx);
    let files = on && this.menu_files(cx).is_some();
    let skills = on && (this.menu_commands(cx).iter()).any(|command| command.skill);
    if !files && !skills {
        return ui::head_button(id, IconName::Plus, false, cx)
            .test_support()
            .tooltip(|window, cx| ui::tip(tr("添加图片或文件"), window, cx))
            .on_click(cx.listener(move |this, _, _, cx| pick(this, cx)))
            .into_any_element();
    }
    let view = cx.entity().downgrade();
    ui::tool_menu(
        id,
        IconName::Plus,
        tr("添加"),
        Anchor::BottomLeft,
        move |menu, _, cx| {
            let put = |mark: &'static str| {
                let view = view.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| type_mark(this, mark, window, cx))
                        .ok();
                }
            };
            let item = |text: &'static str, icon: IconName| {
                PopupMenuItem::new(text).icon(ui::menu_icon(icon, cx.theme().muted_foreground))
            };
            let view = view.clone();
            menu.min_w(px(200.))
                .item(
                    item(tr("图片或文件…"), IconName::Image).on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| pick(this, cx)).ok();
                    }),
                )
                .when(files, |menu| {
                    menu.item(item(tr("仓库中的文件"), IconName::Files).on_click(put("@")))
                })
                .when(skills, |menu| {
                    menu.item(item(tr("技能"), IconName::Sparkles).on_click(put("$")))
                })
        },
    )
    .into_any_element()
}

/// 在输入框的光标处打上 `@`、`$`，列表自己打开。
fn type_mark<T: MenuHost>(this: &mut T, mark: &str, window: &mut Window, cx: &mut Context<T>) {
    this.menu_input().clone().update(cx, |input, cx| {
        let before = input.value()[..input.cursor()].chars().next_back();
        let text = match before.is_some_and(|c| !c.is_whitespace()) {
            true => format!(" {mark}"),
            false => mark.to_string(),
        };
        input.insert(text, window, cx);
    });
    this.menu_focus(window, cx);
}

/// 输入框里的字变了：光标前面那个词是 `/`、`$`、`@` 开头的就弹菜单，不是就收起。
pub fn refresh<T: MenuHost>(this: &mut T, cx: &mut Context<T>) {
    let (text, cursor) = {
        let input = this.menu_input().read(cx);
        (input.value().to_string(), input.cursor())
    };
    let before = text.get(..cursor).unwrap_or_default();
    let token = match this.menu_enabled(cx) {
        true => tokens::token(before),
        false => None,
    };
    let Some(token) = token else {
        let menu = this.token_menu();
        menu.open = None;
        menu.closed = None;
        menu.drop_mentions();
        return;
    };
    let start = start_of(before, &token);
    let menu = this.token_menu();
    if (menu.closed.as_ref()).is_some_and(|(at, closed)| *at == start && *closed == token.query) {
        return;
    }
    menu.closed = None;
    let conn = this.menu_conn(cx);
    let host = conn.as_ref().map(|conn| conn.hello.machine.clone());
    let host = host.as_deref().unwrap_or_default();
    let mut stale = false;
    let sections = match token.kind {
        TokenKind::File => {
            find_files(this, &token.query, cx);
            find_mentions(this, &token.query, cx);
            let menu = this.token_menu();
            let mentioned = match &menu.mentions {
                Some((asked, sections)) if asked.is_empty() == token.query.is_empty() => {
                    sections.as_slice()
                }
                _ => &[],
            };
            match &menu.files {
                Some((asked, paths)) if *asked == token.query => tokens::files(paths, mentioned),
                // 文件还在找：先留着上一次的，免得插件的先到、文件再插到前面
                _ => match &menu.open {
                    Some(open) if open.kind == TokenKind::File => {
                        stale = true;
                        open.sections.clone()
                    }
                    _ => Vec::new(),
                },
            }
        }
        _ => {
            let (own, plugins) = (this.menu_commands(cx), this.menu_plugins());
            this.token_menu().drop_mentions();
            tokens::commands(host, &token, &own, plugins)
        }
    };
    let menu = this.token_menu();
    if sections.is_empty() && token.kind != TokenKind::File {
        menu.open = None;
        return;
    }
    let mut open = Open {
        kind: token.kind,
        start,
        query: token.query,
        sections,
        selected: 0,
        stale,
    };
    let count = open.count();
    let kept = menu
        .open
        .as_ref()
        .filter(|old| old.kind == open.kind && old.start == open.start && old.query == open.query);
    if let Some(old) = kept {
        open.selected = old.selected.min(count.saturating_sub(1));
    }
    menu.open = Some(open);
}

/// 记号在输入框里的位置（字节）。`before` 是光标前面的字，记号后面的字一直到光标。
fn start_of(before: &str, token: &Token) -> usize {
    let word = before.len() - token.query.len();
    let mark = before[..word].chars().next_back();
    word - mark.map_or(0, char::len_utf8)
}

/// 去主机上找文件（打字停下一会儿再找；找过的同一个词不再找）。没有目录的算没找到。
fn find_files<T: MenuHost>(this: &mut T, query: &str, cx: &mut Context<T>) {
    let menu = this.token_menu();
    if (menu.files.as_ref()).is_some_and(|(asked, _)| asked == query) {
        return;
    }
    let (Some(conn), Some(cwd)) = (this.menu_conn(cx), this.menu_files(cx)) else {
        let menu = this.token_menu();
        menu.files_task = None;
        menu.files = Some((query.to_string(), Vec::new()));
        return;
    };
    let ask = FilesAsk {
        cwd,
        query: query.to_string(),
        limit: MOST,
    };
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(FILES_DELAY).await;
        let result = conn.agent_files(&ask).await;
        this.update(cx, |this, cx| {
            let paths = match result {
                Ok(files) => files.paths,
                Err(err) => {
                    log::info!("Input menu: file lookup failed: {err:#}");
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

/// 问主机要候选（各主机的会话、插件给的）：字变了取消上一问，问着时留着上一次的。只打了 `@` 时列会话，插件的先
/// 叫起来；旧版主机没有会话的，这时不等。
fn find_mentions<T: MenuHost>(this: &mut T, query: &str, cx: &mut Context<T>) {
    let conn = this.menu_conn(cx).filter(|conn| {
        conn.can(CAP_MAIL)
            || conn.can(CAP_SHELLS)
                && !fr_core::offers::of(&conn.hello.machine, "mention").is_empty()
    });
    let Some(conn) = conn else {
        return this.token_menu().drop_mentions();
    };
    let sessions = conn.can(CAP_MAIL);
    let menu = this.token_menu();
    if query.is_empty() && menu.warmed && !sessions {
        menu.mentions = None;
        // 只叫它起来的那一问留着，找字的取消
        menu.mentions_task.take_if(|(asking, _)| !asking.is_empty());
        return;
    }
    let known = match (&menu.mentions_task, &menu.mentions) {
        (Some((asking, _)), _) if sessions || !asking.is_empty() => asking == query,
        (_, Some((asked, _))) => asked == query,
        _ => false,
    };
    if known {
        return;
    }
    menu.warmed = true;
    let ask = MentionAsk {
        query: query.to_string(),
        cwd: this.menu_files(cx).unwrap_or_default(),
        session: this.menu_session(),
        limit: MENTIONS_EACH,
    };
    let asking = query.to_string();
    let task = cx.spawn(async move |this, cx| {
        if !ask.query.is_empty() {
            cx.background_executor().timer(FILES_DELAY).await;
        }
        let result = conn.plugin_mention(&ask).await;
        this.update(cx, |this, cx| {
            let found = match result {
                Ok(found) => tokens::mentions(&conn.hello.machine, found),
                Err(err) => {
                    log::info!("Input menu: plugin suggestions failed: {err:#}");
                    Vec::new()
                }
            };
            let menu = this.token_menu();
            menu.mentions_task = None;
            if ask.query.is_empty() && !sessions {
                return;
            }
            menu.mentions = Some((ask.query.clone(), found));
            refresh(this, cx);
            cx.notify();
        })
        .ok();
    });
    this.token_menu().mentions_task = Some((asking, task));
}

/// 上下键在菜单里挪；没弹菜单返回 false（交给输入框）。
pub(crate) fn step<T: MenuHost>(this: &mut T, delta: i32, cx: &mut Context<T>) -> bool {
    let Some(open) = &mut this.token_menu().open else {
        return false;
    };
    let count = open.count();
    if count == 0 {
        return false;
    }
    open.selected = (open.selected as i32 + delta).rem_euclid(count as i32) as usize;
    cx.notify();
    true
}

/// 回车、Tab：把菜单里选着的换进输入框；没弹菜单返回 false。列着的还是上一个词的，这一下不算。
pub(crate) fn pick<T: MenuHost>(this: &mut T, window: &mut Window, cx: &mut Context<T>) -> bool {
    let Some(open) = &this.token_menu().open else {
        return false;
    };
    let Some(item) = open.items().nth(open.selected).cloned() else {
        return false;
    };
    if open.stale {
        return true;
    }
    let start = open.start;
    insert(this, start, &item, window, cx);
    true
}

fn insert<T: MenuHost>(
    this: &mut T,
    start: usize,
    item: &TokenItem,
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
    this.menu_picked(window, cx);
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
    let searching = menu.files_task.is_some()
        || (menu.mentions_task.as_ref()).is_some_and(|(asking, _)| !asking.is_empty());
    let open = menu.open.as_ref()?;
    let (kind, start, selected) = (open.kind, open.start, open.selected);
    let sections = open.sections.clone();
    let theme = cx.theme();
    let (muted, hover, popover) = (theme.muted_foreground, theme.list_hover, theme.popover);
    let tones = ui::tones(cx);
    // 一段的标题；插件给的前面是它的图标，右边写哪个插件
    let head = |section: &TokenSection, first: bool| {
        let plugged = !section.plugin.is_empty();
        h_flex()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .when(!first, |el| el.mt(px(4.)))
            .text_size(fonts::chat_px(12.))
            .text_color(tones.dim)
            .when(plugged, |el| {
                el.child(ui::plugin_mark(&section.icon, 13., tones.dim))
            })
            .child((div().flex_1().min_w_0().truncate()).child(section.title.clone()))
            .when(!section.by.is_empty(), |el| {
                el.child(div().flex_none().child(section.by.clone()))
            })
            .into_any_element()
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    if sections.is_empty() {
        let text = match searching {
            true => tr("正在查找…"),
            false => tr("无匹配结果"),
        };
        let files = TokenSection {
            title: tr("文件").to_string(),
            ..TokenSection::default()
        };
        rows.push(head(&files, true));
        rows.push(picker::empty(text, cx).into_any_element());
    }
    let mut at = 0;
    for (n, section) in sections.into_iter().enumerate() {
        rows.push(head(&section, n == 0));
        for item in section.items {
            let mine = at;
            at += 1;
            rows.push(row(
                mine,
                item,
                kind,
                mine == selected,
                muted,
                hover,
                start,
                cx,
            ));
        }
    }
    Some(
        deferred(
            v_flex()
                .id("chat-menu")
                .absolute()
                .left(px(8.))
                .right(px(8.))
                .map(|el| match side {
                    Side::Above => el.bottom(relative(1.)).mb(px(6.)).max_h(px(320.)),
                    Side::Below => el.top(relative(1.)).mt(px(6.)).max_h(px(260.)),
                })
                .overflow_y_scroll()
                .p(px(5.))
                .rounded(px(14.))
                .border_1()
                .border_color(tones.line_strong)
                .bg(popover)
                .shadow_lg()
                .children(rows)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        )
        .with_priority(1)
        .into_any_element(),
    )
}

/// 一条候选。
#[allow(clippy::too_many_arguments)]
fn row<T: MenuHost>(
    at: usize,
    item: TokenItem,
    kind: TokenKind,
    on: bool,
    muted: Hsla,
    hover: Hsla,
    start: usize,
    cx: &mut Context<T>,
) -> AnyElement {
    let (dim, picked) = (ui::tones(cx).dim, ui::tones(cx).select_pop);
    let (detail, trail) = (item.detail.clone(), item.trail.clone());
    // 文件独占一行；插件给的写它的名字，说明靠右，都放不下时先省说明
    let (wide, plain) = (kind == TokenKind::File && !item.plain, item.plain);
    let label = div()
        .truncate()
        .text_size(fonts::chat_px(13.))
        .child(item.label.clone())
        .map(|el| match plain {
            true => el.flex_shrink(1.).min_w_0(),
            false => el
                .flex_none()
                .max_w(relative(if wide { 1. } else { 0.5 }))
                .font_family(fonts::mono()),
        });
    h_flex()
        .id(("chat-menu", at))
        .test_support()
        .w_full()
        .min_h(px(30.))
        .px(px(10.))
        .gap(px(12.))
        .rounded(px(8.))
        .cursor_pointer()
        .map(|el| match on {
            true => el.bg(picked),
            false => el.hover(|s| s.bg(hover)),
        })
        .child(label)
        .when(!detail.is_empty(), |el| {
            let said = div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(detail);
            el.child(match plain {
                true => said.flex_auto().flex_shrink(1000.).text_right(),
                false => said,
            })
        })
        .when(!trail.is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .ml_auto()
                    .text_size(fonts::chat_px(12.))
                    .text_color(dim)
                    .child(trail),
            )
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(
            cx.listener(move |this: &mut T, _, window, cx| insert(this, start, &item, window, cx)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{start_of, tokens::token};

    #[test]
    fn 记号在输入框里的位置按字节算() {
        let at = |before: &str| start_of(before, &token(before).unwrap());
        assert_eq!(at("/com"), 0);
        assert_eq!(at("改 @src/ma"), "改 ".len());
        assert_eq!(at("看 ＠src"), "看 ".len());
        assert_eq!(at("😀\n$审"), "😀\n".len());
        assert_eq!(at("看 @"), "看 ".len());
    }
}
