//! 设置页、「管理此主机」里的设置项：一组是一块淡底的圆角，里面一项一行，左边名称和一句说明，右边控件。
//!
//! 设置页照数据写：[`SettingPage`] 里几个 [`SettingGroup`]，组里几个 [`SettingItem`]，控件由
//! [`SettingField`] 说怎么读、怎么改。「管理此主机」的各项自己画，用 [`card`]、[`line`]、[`heading`]。

use std::rc::Rc;

use fr_core::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui::{self, Faces as _};

type Read<T> = Rc<dyn Fn(&App) -> T>;
type Write<T> = Rc<dyn Fn(T, &mut App)>;
type Draw = Rc<dyn Fn(&RenderOptions, &mut Window, &mut App) -> AnyElement>;
type Aside = Rc<dyn Fn(&mut App) -> Option<AnyElement>>;

/// 选项一共这么宽（汉字算 2）以内、不超过三个的并排成分段控件，不用下拉。
const SEGS: usize = 18;

/// 控件画多大。
pub struct RenderOptions;

impl RenderOptions {
    pub fn size(&self) -> Size {
        Size::Small
    }
}

#[derive(Clone, Copy)]
pub struct NumberFieldOptions {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

/// 默认值；和现在的不同时页头有「恢复默认」。
#[derive(Clone, PartialEq)]
pub enum Value {
    Switch(bool),
    Number(f64),
    Text(SharedString),
}

impl From<bool> for Value {
    fn from(on: bool) -> Self {
        Value::Switch(on)
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Value::Number(n)
    }
}

impl From<SharedString> for Value {
    fn from(text: SharedString) -> Self {
        Value::Text(text)
    }
}

impl From<&'static str> for Value {
    fn from(text: &'static str) -> Self {
        Value::Text(text.into())
    }
}

#[derive(Clone)]
enum Control {
    Switch(Read<bool>, Write<bool>),
    Choice(
        Vec<(SharedString, SharedString)>,
        Read<SharedString>,
        Write<SharedString>,
    ),
    Number(NumberFieldOptions, Read<f64>, Write<f64>),
    Text(Read<SharedString>, Write<SharedString>),
    Own(Draw),
}

#[derive(Clone)]
struct Reset {
    dirty: Read<bool>,
    reset: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// 一项的控件：怎么读、怎么改。
#[derive(Clone)]
pub struct SettingField {
    control: Control,
    reset: Option<Reset>,
}

impl SettingField {
    fn of(control: Control) -> Self {
        Self {
            control,
            reset: None,
        }
    }

    pub fn switch(
        read: impl Fn(&App) -> bool + 'static,
        write: impl Fn(bool, &mut App) + 'static,
    ) -> Self {
        Self::of(Control::Switch(Rc::new(read), Rc::new(write)))
    }

    /// 选一个：选项是（值, 写什么）。
    pub fn dropdown(
        options: Vec<(SharedString, SharedString)>,
        read: impl Fn(&App) -> SharedString + 'static,
        write: impl Fn(SharedString, &mut App) + 'static,
    ) -> Self {
        Self::of(Control::Choice(options, Rc::new(read), Rc::new(write)))
    }

    /// 数：左右两个按钮加减，到头了按不动。
    pub fn number_input(
        options: NumberFieldOptions,
        read: impl Fn(&App) -> f64 + 'static,
        write: impl Fn(f64, &mut App) + 'static,
    ) -> Self {
        Self::of(Control::Number(options, Rc::new(read), Rc::new(write)))
    }

    /// 写一行命令：占一整行，等宽字。
    pub fn input(
        read: impl Fn(&App) -> SharedString + 'static,
        write: impl Fn(SharedString, &mut App) + 'static,
    ) -> Self {
        Self::of(Control::Text(Rc::new(read), Rc::new(write)))
    }

    /// 自己画。
    pub fn render<E: IntoElement>(
        draw: impl Fn(&RenderOptions, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        let draw: Draw =
            Rc::new(move |options, window, cx| draw(options, window, cx).into_any_element());
        Self::of(Control::Own(draw))
    }

    pub fn default_value(mut self, value: impl Into<Value>) -> Self {
        let value = value.into();
        let reset = match (&self.control, value) {
            (Control::Switch(read, write), Value::Switch(on)) => {
                let (read, write) = (read.clone(), write.clone());
                Reset {
                    dirty: Rc::new(move |cx| read(cx) != on),
                    reset: Rc::new(move |_, cx| write(on, cx)),
                }
            }
            (Control::Number(_, read, write), Value::Number(n)) => {
                let (read, write) = (read.clone(), write.clone());
                Reset {
                    dirty: Rc::new(move |cx| read(cx) != n),
                    reset: Rc::new(move |_, cx| write(n, cx)),
                }
            }
            (Control::Choice(_, read, write) | Control::Text(read, write), Value::Text(text)) => {
                let (read, write, same) = (read.clone(), write.clone(), text.clone());
                Reset {
                    dirty: Rc::new(move |cx| read(cx) != same),
                    reset: Rc::new(move |_, cx| write(text.clone(), cx)),
                }
            }
            _ => return self,
        };
        self.reset = Some(reset);
        self
    }

    /// 自己画的怎么恢复默认：改过没有，恢复。
    pub fn on_reset(
        mut self,
        dirty: impl Fn(&App) -> bool + 'static,
        reset: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.reset = Some(Reset {
            dirty: Rc::new(dirty),
            reset: Rc::new(reset),
        });
        self
    }
}

/// 一项。
#[derive(Clone)]
pub struct SettingItem {
    /// 名称；空的是整行自己画
    title: SharedString,
    note: Option<SharedString>,
    field: SettingField,
    /// 比上面的缩进一截：它管的是上面那一项
    sub: bool,
    /// 灰着，不能改
    off: Option<Read<bool>>,
    /// 用不上的时候不列出来
    shown: Option<Read<bool>>,
}

impl SettingItem {
    pub fn new(title: impl Into<SharedString>, field: SettingField) -> Self {
        Self {
            title: title.into(),
            note: None,
            field,
            sub: false,
            off: None,
            shown: None,
        }
    }

    /// 整行自己画。
    pub fn render<E: IntoElement>(
        draw: impl Fn(&RenderOptions, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self::new("", SettingField::render(draw))
    }

    pub fn description(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn sub(mut self) -> Self {
        self.sub = true;
        self
    }

    pub fn off_when(mut self, off: impl Fn(&App) -> bool + 'static) -> Self {
        self.off = Some(Rc::new(off));
        self
    }

    pub fn shown_when(mut self, shown: impl Fn(&App) -> bool + 'static) -> Self {
        self.shown = Some(Rc::new(shown));
        self
    }

    fn draw(self, group: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        if self.title.is_empty() {
            return match self.field.control {
                Control::Own(draw) => draw(&RenderOptions, window, cx),
                _ => div().into_any_element(),
            };
        }
        let off = self.off.is_some_and(|off| off(cx));
        let wide = matches!(self.field.control, Control::Text(..));
        let control = self.field.draw(&self.title, group, off, window, cx);
        let row = match wide {
            true => below(self.title, self.note, control, cx),
            false => line(self.title, self.note, control, cx),
        };
        row.when(self.sub, |row| row.pl(px(32.)))
            .when(off, |row| row.opacity(0.45))
            .into_any_element()
    }
}

/// 一组：标题，下面一块淡底的圆角，一项一行。
#[derive(Clone, Default)]
pub struct SettingGroup {
    title: Option<SharedString>,
    items: Vec<SettingItem>,
    /// 不要那块底，里面整块自己画
    plain: bool,
}

impl SettingGroup {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn item(mut self, item: SettingItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = SettingItem>) -> Self {
        self.items.extend(items);
        self
    }

    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    fn draw(self, ix: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        // 有同名的一行时亮那一行
        let title = self.title.map(|title| {
            let own = self.items.iter().all(|item| item.title != title);
            let lit = own.then(|| crate::lit::on(&title, cx)).flatten();
            div().w_full().children(lit).child(heading(title, cx))
        });
        let rows: Vec<AnyElement> = (self.items.into_iter())
            .filter(|item| item.shown.as_ref().is_none_or(|shown| shown(cx)))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|item| item.draw(ix, window, cx))
            .collect();
        let body = match self.plain {
            true => v_flex().children(rows),
            false => card(rows, cx),
        };
        v_flex()
            .w_full()
            .flex_none()
            .mb(px(18.))
            .children(title)
            .child(body)
            .into_any_element()
    }
}

/// 一页。
#[derive(Clone)]
pub struct SettingPage {
    pub title: SharedString,
    pub icon: IconName,
    /// 页头标题后面的一句
    pub note: SharedString,
    /// 页头右边、「恢复默认」前面
    aside: Option<Aside>,
    /// 内容宽一档（键盘图）
    pub wide: bool,
    /// 内容占满剩下的高度、自己滚（快捷键：键盘图不动，列表滚）
    fill: bool,
    groups: Vec<SettingGroup>,
}

impl SettingPage {
    pub fn new(title: impl Into<SharedString>, icon: IconName) -> Self {
        Self {
            title: title.into(),
            icon,
            note: SharedString::default(),
            aside: None,
            wide: false,
            fill: false,
            groups: Vec::new(),
        }
    }

    pub fn description(mut self, note: impl Into<SharedString>) -> Self {
        self.note = note.into();
        self
    }

    pub fn aside(mut self, draw: impl Fn(&mut App) -> Option<AnyElement> + 'static) -> Self {
        self.aside = Some(Rc::new(draw));
        self
    }

    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    pub fn group(mut self, group: SettingGroup) -> Self {
        self.groups.push(group);
        self
    }

    /// 改过的几项怎么恢复；都是默认的是空的。
    fn dirty(&self, cx: &App) -> Vec<Reset> {
        (self.groups.iter().flat_map(|group| &group.items))
            .filter_map(|item| item.field.reset.clone())
            .filter(|one| (one.dirty)(cx))
            .collect()
    }

    /// 页头和内容。
    pub fn draw(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let dirty = self.dirty(cx);
        let reset = (!dirty.is_empty()).then(|| {
            crate::lay::aside("settings-reset", tr("恢复默认")).on_click(move |_, window, cx| {
                for one in &dirty {
                    (one.reset)(window, cx);
                }
            })
        });
        let aside = self.aside.and_then(|draw| draw(cx));
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(aside)
            .children(reset);
        let head = crate::lay::page_head(self.title.clone(), self.note, buttons, cx);
        let wide = if self.wide { WIDE } else { NARROW };
        if self.fill {
            let items = self.groups.into_iter().flat_map(|group| group.items);
            let body: Vec<AnyElement> = items.map(|item| item.draw(0, window, cx)).collect();
            return v_flex()
                .size_full()
                .child(head)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(column(wide).h_full().pb(px(12.)).children(body)),
                )
                .into_any_element();
        }
        let groups: Vec<AnyElement> = (self.groups.into_iter().enumerate())
            .map(|(ix, group)| group.draw(ix, window, cx))
            .collect();
        let id = SharedString::from(format!("settings-{}", self.title));
        let kept = SharedString::from(format!("{id}-scroll"));
        let scroll = window.use_keyed_state(kept, cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx).clone();
        v_flex()
            .size_full()
            .child(head)
            .child(
                div()
                    .id(id)
                    .track_scroll(&scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(column(wide).children(groups))
                    .child(crate::lit::keeper(&scroll)),
            )
            .into_any_element()
    }
}

/// 内容最宽多少；[`WIDE`] 是要宽一档的几页（仓库、插件、快捷键）
pub const NARROW: f32 = 680.;
pub const WIDE: f32 = 920.;

/// 一页内容那一列：居中，最宽 `width`。
pub fn column(width: f32) -> Div {
    v_flex()
        .w_full()
        .max_w(px(width + 48.))
        .mx_auto()
        .px(px(24.))
        .pt(px(6.))
        .pb(px(40.))
}

/// 占一页的：页头不动，下面那一列自己滚。
pub fn page(
    id: impl Into<ElementId>,
    head: impl IntoElement,
    width: f32,
    scroll: Option<&ScrollHandle>,
    body: impl IntoIterator<Item = AnyElement>,
) -> Div {
    v_flex().size_full().child(head).child(
        div()
            .id(id)
            .when_some(scroll, |el, scroll| el.track_scroll(scroll))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(column(width).children(body))
            .children(scroll.map(crate::lit::keeper)),
    )
}

/// 一组的标题，右边带按钮、一句话。
pub fn heading_with(title: impl Into<SharedString>, side: impl IntoElement, cx: &App) -> Div {
    heading(title, cx)
        .mb(px(4.))
        .child(div().flex_1())
        .child(side)
}

/// 一组的标题。
pub fn heading(title: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .min_h(px(26.))
        .gap(px(6.))
        .text_size(ui::text_px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(title.into())
}

/// 标题加一块；和下一组隔开。
pub fn section(title: Option<SharedString>, body: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .w_full()
        .flex_none()
        .mb(px(18.))
        .children(title.map(|title| heading(title, cx)))
        .child(body)
}

/// 圆角的一块：几行，行之间一条细线。
pub fn card(rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let border = cx.theme().border;
    v_flex()
        .w_full()
        .flex_none()
        .rounded(px(14.))
        .card_face(cx)
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(ix, row)| {
            div()
                .w_full()
                .when(ix > 0, |el| el.border_t_1().border_color(border))
                .child(row)
        }))
}

/// 圆角的一块，里面是一张表：行之间不画线，指着的那行变色，见 [`list_row`]。
pub fn list(rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    v_flex()
        .w_full()
        .flex_none()
        .rounded(px(14.))
        .card_face(cx)
        .overflow_hidden()
        .children(rows)
}

/// 表里的一行：字用 [`crate::lay::words`]，右边的用 [`crate::lay::cell`]。
pub fn list_row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    h_flex()
        .id(id)
        .w_full()
        .flex_none()
        .min_h(px(48.))
        .px(px(16.))
        .py(px(6.))
        .gap(px(12.))
        // 和 [`list`] 一样圆：裁不出圆角，悬停的底色在头尾两行会漏出去
        .rounded(px(14.))
        .hover(move |s| s.bg(hover))
}

/// 一项的名称和说明。
pub fn name(title: SharedString, note: Option<SharedString>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .min_w_0()
        .child(
            div()
                .whitespace_normal()
                .text_size(ui::text_px(13.5))
                .line_height(px(20.))
                .child(title),
        )
        .children(note.filter(|note| !note.is_empty()).map(|note| {
            div()
                .max_w(px(480.))
                .whitespace_normal()
                .text_size(ui::text_px(12.5))
                .line_height(px(18.))
                .text_color(muted)
                .child(note)
        }))
}

/// 一行：左边名称和一句说明，右边控件。
pub fn line(
    title: impl Into<SharedString>,
    note: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let title = title.into();
    let lit = crate::lit::on(&title, cx);
    row_of(lit, name(title, note, cx), control)
}

/// 同上，左边自己画。
pub fn line_of(left: impl IntoElement, control: impl IntoElement) -> Div {
    row_of(None, left, control)
}

fn row_of(lit: Option<AnyElement>, left: impl IntoElement, control: impl IntoElement) -> Div {
    h_flex()
        .children(lit)
        .w_full()
        .min_h(px(50.))
        .pl(px(16.))
        .pr(px(14.))
        .py(px(8.))
        .gap(px(20.))
        .child(div().flex_1().min_w_0().child(left))
        .child(
            h_flex()
                .flex_shrink(1.)
                .min_w_0()
                .justify_end()
                .gap(px(8.))
                .child(control),
        )
}

/// 组里没有东西时写的一句。
pub fn nothing(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .px(px(16.))
        .py(px(12.))
        .text_size(ui::text_px(13.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}

/// 页首的一句说明。
pub fn lead(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_none()
        .mb(px(14.))
        .whitespace_normal()
        .text_size(ui::text_px(13.))
        .line_height(px(20.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// 一组下面的一排按钮。
pub fn acts() -> Div {
    h_flex()
        .flex_none()
        .mt(px(-6.))
        .mb(px(20.))
        .flex_wrap()
        .gap(px(6.))
}

/// 页面里的主按钮、次要按钮：28 高。
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).secondary().small().label(label)
}

/// 一行：控件在名称下面占满。
pub fn below(
    title: impl Into<SharedString>,
    note: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let title = title.into();
    v_flex()
        .children(crate::lit::on(&title, cx))
        .w_full()
        .pl(px(16.))
        .pr(px(14.))
        .pt(px(8.))
        .pb(px(12.))
        .gap(px(6.))
        .child(name(title, note, cx))
        .child(control)
}

/// 整行自己画的，四边让开和别的行一样多。
pub fn free(body: impl IntoElement) -> Div {
    div()
        .w_full()
        .pl(px(16.))
        .pr(px(14.))
        .py(px(12.))
        .child(body)
}

/// 汉字算 2 的字数。
fn wide(text: &str) -> usize {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

impl SettingField {
    fn draw(
        self,
        title: &SharedString,
        group: usize,
        off: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        // 按名称分：搜索时排在第几项会变，文本框记着的是哪一项不能跟着换
        let id = SharedString::from(format!("setting-{group}-{title}"));
        match self.control {
            Control::Own(draw) => draw(&RenderOptions, window, cx),
            Control::Switch(read, write) => Switch::new(id)
                .accessibility_label(title.clone())
                .small()
                .checked(read(cx))
                .disabled(off)
                .on_click(move |on, _, cx| write(*on, cx))
                .into_any_element(),
            Control::Choice(options, read, write) => {
                let now = read(cx);
                let long: usize = options.iter().map(|(_, label)| wide(label)).sum();
                match options.len() <= 3 && long <= SEGS && !off {
                    true => segs(id, options, now, write, cx),
                    false => drop(id, title, options, now, off, write, cx),
                }
            }
            Control::Number(range, read, write) => {
                stepper(id, title, range, read(cx), off, write, cx)
            }
            Control::Text(read, write) => text(id, title, read(cx), off, write, window, cx),
        }
    }
}

/// 并排选一个。
fn segs(
    id: SharedString,
    options: Vec<(SharedString, SharedString)>,
    now: SharedString,
    write: Write<SharedString>,
    cx: &App,
) -> AnyElement {
    ui::segs(cx)
        .children(options.into_iter().enumerate().map(|(ix, (key, label))| {
            let (on, write) = (key == now, write.clone());
            ui::seg((id.clone(), ix), label.clone(), on, cx)
                .test_support()
                .aria_label(label)
                .aria_selected(on)
                .on_click(move |_, _, cx| write(key.clone(), cx))
        }))
        .into_any_element()
}

/// 下拉选一个。
fn drop(
    id: SharedString,
    title: &SharedString,
    options: Vec<(SharedString, SharedString)>,
    now: SharedString,
    off: bool,
    write: Write<SharedString>,
    cx: &App,
) -> AnyElement {
    let label = (options.iter())
        .find(|(key, _)| *key == now)
        .map_or(now.clone(), |(_, label)| label.clone());
    ui::field_button(Button::new(id), cx)
        .small()
        .accessibility_label(title.clone())
        .label(label)
        .dropdown_caret(true)
        .disabled(off)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let menu = options.iter().fold(menu, |menu, (key, label)| {
                let (value, write) = (key.clone(), write.clone());
                menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(*key == now)
                        .on_click(move |_, _, cx| write(value.clone(), cx)),
                )
            });
            ui::long_menu(menu, options.len(), 320.)
        })
        .into_any_element()
}

/// 加减。
fn stepper(
    id: SharedString,
    title: &SharedString,
    range: NumberFieldOptions,
    now: f64,
    off: bool,
    write: Write<f64>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let step = |ix: usize, icon: IconName, name: &'static str, to: f64| {
        let live = !off && (range.min..=range.max).contains(&to);
        let write = write.clone();
        div()
            .id((id.clone(), ix))
            .test_support()
            .aria_label(format!("{title} {name}"))
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .text_color(muted)
            .child(Icon::new(icon).size(px(13.)))
            .when(!live, |button| button.opacity(0.35))
            .when(live, |button| {
                button
                    .cursor_pointer()
                    .hover(|s| s.text_color(fg))
                    .on_click(move |_, _, cx| write(to, cx))
            })
    };
    h_flex()
        .flex_none()
        .rounded(px(8.))
        .field_face(cx)
        .child(step(0, IconName::Minus, tr("减小"), now - range.step))
        .child(
            div()
                .min_w(px(26.))
                .text_center()
                .text_size(ui::text_px(13.))
                .child(format!("{now}")),
        )
        .child(step(1, IconName::Plus, tr("增大"), now + range.step))
        .into_any_element()
}

/// 输入框和设置里存着的字：外面改了设置时换掉框里的。
struct Typed {
    input: Entity<InputState>,
    /// 上次看到存着的
    known: SharedString,
    _heard: Subscription,
}

fn text(
    id: SharedString,
    title: &SharedString,
    now: SharedString,
    off: bool,
    write: Write<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let start = now.clone();
    let typed = window.use_keyed_state(id, cx, |window, cx| {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(start.clone()));
        let heard = cx.subscribe(&input, move |this: &mut Typed, input, event, cx| {
            if let InputEvent::Change = event {
                // 存的时候会去掉两头的空格：框里的照样留着，接着打
                let text = input.read(cx).value();
                if text.trim() != this.known.trim() {
                    this.known = text.trim().to_string().into();
                    write(text, cx);
                }
            }
        });
        Typed {
            input,
            known: start,
            _heard: heard,
        }
    });
    typed.update(cx, |typed, cx| {
        if typed.known != now {
            typed.known = now.clone();
            (typed.input).update(cx, |input, cx| input.set_value(now, window, cx));
        }
    });
    div()
        .w_full()
        .font_family(crate::fonts::mono())
        .child(
            ui::input(&typed.read(cx).input, cx)
                .small()
                .disabled(off)
                .aria_label(title.clone()),
        )
        .into_any_element()
}
