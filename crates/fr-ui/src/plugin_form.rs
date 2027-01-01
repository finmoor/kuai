//! 插件要人填的几样（[`fr_core::form`]）画成表单：通知渠道、触发器的参数、插件的设置、插件的页面、插件途中问人的
//! 共用。字段由清单（或插件当场）声明，这里只照 [`FormCell`] 画。
//!
//! 用的人放一个 [`PluginForm`] 在对话框里，存的时候叫 [`PluginForm::typed`]（交给
//! [`fr_core::notice::Board::build`]）或 [`PluginForm::submit`]（直接收成值）。

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use fr_core::form::{self, Field, Values};
use fr_core::i18n::{lang, tr, trc};
use fr_core::plugins::{OptionItem, OptionsAsk};
use fr_core::secrets::SecretRef;
use fr_core::tf;
use fr_front::form::{FormCell, source_name};
use fr_front::view::ViewTab;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Confirm;
use gpui_kit::component::input::{
    Enter, Escape, InputEvent, InputState, MoveDown, MoveUp, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::ui;

/// 填的变了。
pub struct Changed;

/// 在一格里按了回车（从选项里选的不算）。
pub struct Entered;

/// 名字那一列的宽（[`Layout::Beside`]）
pub const LABEL: f32 = 146.;
/// 窗口宽过这么多才两格一行（[`PluginForm::paired`]，同网页）
const PAIRED: f32 = 760.;
/// 各台各填一格的，框左边写主机的那一列多宽
const HOST: f32 = 112.;
/// 打字停了这么久才去问选项
const TYPING: Duration = Duration::from_millis(250);

/// 名字放哪。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Layout {
    /// 左边一列（对话框）
    #[default]
    Beside,
    /// 框的上面，小字、小号的框（任务编辑）
    Above,
    /// 框的上面，框照常大小（插件途中问人的、会话详情里的面板）
    Stack,
    /// 占一页的（添加主机）：名字在左边（[`crate::lay::form_row`]）；数字格窄、接在前一格右边，短的选项排成一排，
    /// 开关是勾选
    Page,
}

/// 左边一列的排法（[`Layout::Beside`]）能调的几样。
#[derive(Clone, Copy)]
pub struct Fit {
    /// 名字那一列的宽
    pub label: f32,
    /// 数字的框多宽；None 是占满
    pub number: Option<f32>,
    /// 头一格写的是命令：等宽字
    pub code: bool,
}

impl Default for Fit {
    fn default() -> Self {
        Self {
            label: LABEL,
            number: None,
            code: false,
        }
    }
}

/// 选项由插件现给的格去问谁（`plugin.field.options`）。
#[derive(Clone, Default)]
pub struct Source {
    pub plugin: String,
    /// `种类/编号`；插件的设置是 `setting`
    pub of: String,
    /// 改的是存着的哪一份
    pub saved: String,
}

impl Source {
    /// 编号是 `插件/编号` 的一样（`kind`：notify、trigger…）。
    pub fn of(kind: &str, key: &str, saved: &str) -> Source {
        let (plugin, id) = key.split_once('/').unwrap_or((key, ""));
        Source {
            plugin: plugin.to_string(),
            of: format!("{kind}/{id}"),
            saved: saved.to_string(),
        }
    }
}

enum Control {
    /// 文字、数字，选项由插件给的
    Typed(Entity<InputState>),
    /// 能写几行的文字
    Long(Entity<TextareaState>),
    /// 开关、选项：现在的值
    Picked(String),
    Secret(Entity<InputState>, Own),
}

impl Control {
    /// 值换成 `text`。
    fn set(&mut self, text: &str, window: &mut Window, cx: &mut App) {
        let text = text.to_string();
        match self {
            Control::Picked(value) => *value = text,
            Control::Typed(input) | Control::Secret(input, _) => {
                input.update(cx, |state, cx| state.set_value(text, window, cx))
            }
            Control::Long(input) => input.update(cx, |state, cx| state.set_value(text, window, cx)),
        }
    }

    /// 占位文字换成 `text`。
    fn set_placeholder(&self, text: &str, window: &mut Window, cx: &mut App) {
        let text = text.to_string();
        match self {
            Control::Picked(_) => {}
            Control::Typed(input) | Control::Secret(input, _) => {
                input.update(cx, |state, cx| state.set_placeholder(text, window, cx))
            }
            Control::Long(input) => {
                input.update(cx, |state, cx| state.set_placeholder(text, window, cx))
            }
        }
    }

    /// 输入框的焦点；开关、选项没有。
    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        match self {
            Control::Picked(_) => None,
            Control::Typed(input) | Control::Secret(input, _) => Some(input.focus_handle(cx)),
            Control::Long(input) => Some(input.focus_handle(cx)),
        }
    }
}

/// 一格密码除了填着的字还改成了什么。
#[derive(Clone, PartialEq)]
enum Own {
    /// 照存着的
    Kept,
    /// 清掉存着的
    Cleared,
    /// 写成引用
    Ref(SecretRef),
}

/// 点开的那一格：插件给的选项。
struct Open {
    index: usize,
    found: Option<Result<Vec<OptionItem>, String>>,
    at: Option<usize>,
    scroll: ScrollHandle,
    /// 列表放在格子上面、最多多高：照上一帧量的，下面放不下时放到上面
    room: Rc<Cell<(bool, Pixels)>>,
    _asking: Task<()>,
}

/// 存着的密码读出来：格的编号 → 原文，或者读不到的原因。
pub type Reader = Rc<dyn Fn(&str, &mut App) -> Task<Result<String, String>>>;

pub struct PluginForm {
    cells: Vec<(FormCell, Control)>,
    fields: Vec<Field>,
    set: Vec<String>,
    layout: Layout,
    fit: Fit,
    /// 在哪台主机上：问选项、挑密钥都问它
    host: Option<(Entity<AppState>, String)>,
    source: Option<Source>,
    /// 密码能写成引用
    refs: bool,
    /// 密码清掉以后框里的字
    gone: SharedString,
    /// 存着的密码点「显示」时怎么读，见 [`Self::reads`]
    reader: Option<Reader>,
    /// 正在读的那一格
    reading: Option<(String, Task<()>)>,
    /// 读出来写进格子的：格的编号 → 原文，没再改的不算填过
    seen: BTreeMap<String, String>,
    /// 点了「显示」的几格
    bare: BTreeSet<String>,
    /// 字段的编号 → 哪里不对
    errors: BTreeMap<String, String>,
    /// 「高级选项」展开着
    spread: bool,
    /// 高级选项不在这里画（[`Self::more`]）
    apart: bool,
    /// 头一格不在这里画（[`Self::lead`]）
    led: bool,
    /// 两格一行（[`Self::paired`]）
    paired: bool,
    /// 改过的：内容更新了也不冲掉
    touched: BTreeSet<String>,
    open: Option<Open>,
    /// 单选的下拉展开着
    dropped: bool,
    /// 从选项里选的那一项叫什么（格的编号 → 值、名字）：存的是值，名字写在框下面
    named: BTreeMap<String, (String, String)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Changed> for PluginForm {}
impl EventEmitter<Entered> for PluginForm {}

/// 选项列表最高多高
const OPTIONS: Pixels = px(212.);

/// 格子在 `field`、窗口高 `height` 时，选项列表放不放到上面，最多多高。
fn options_room(field: Bounds<Pixels>, height: Pixels) -> (bool, Pixels) {
    let gap = px(12.);
    let (above, below) = (field.top() - gap, height - field.bottom() - gap);
    let up = below < OPTIONS && above > below;
    let room = if up { above } else { below };
    (up, room.clamp(px(60.), OPTIONS))
}

impl PluginForm {
    /// `values`、`set` 是存着的值和已经填了的密码类（见 [`form::public`]）；新填的给空的。
    pub fn new(
        fields: &[Field],
        values: &Values,
        set: &[String],
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cells = form::cells(fields, values, set);
        let cells = cells.into_iter().map(FormCell::from).collect();
        let mut this = Self::of_cells(cells, layout, window, cx);
        this.fields = fields.to_vec();
        this.set = set.to_vec();
        this
    }

    /// 各格已经算好的（插件页面里的表单）：收成值由算的那边做。
    pub fn of_cells(
        cells: Vec<FormCell>,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            cells: Vec::new(),
            fields: Vec::new(),
            set: Vec::new(),
            layout,
            fit: Fit::default(),
            host: None,
            source: None,
            refs: false,
            gone: SharedString::default(),
            reader: None,
            reading: None,
            seen: BTreeMap::new(),
            bare: BTreeSet::new(),
            errors: BTreeMap::new(),
            spread: false,
            apart: false,
            led: false,
            paired: false,
            touched: BTreeSet::new(),
            open: None,
            dropped: false,
            named: BTreeMap::new(),
            _subscriptions: Vec::new(),
        };
        this.build(cells, window, cx);
        this
    }

    /// 在主机 `key` 上：选项向 `source` 要；`refs` 是密码能写成引用。
    pub fn on_host(
        mut self,
        app: &Entity<AppState>,
        key: &str,
        source: Option<Source>,
        refs: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        self.host = Some((app.clone(), key.to_string()));
        self.source = source;
        self.refs = refs;
        // 一开始就有值的问一次，写出它叫什么
        for index in 0..self.cells.len() {
            if self.asks(index) && !self.text(index, cx).is_empty() {
                self.name_now(index, cx);
            }
        }
        self
    }

    pub fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// 密码清掉以后框里写 `text`。
    pub fn gone(mut self, text: impl Into<SharedString>) -> Self {
        self.gone = text.into();
        self
    }

    /// 存着的密码点「显示」时用 `reader` 读；不给的只看得到这次填的。
    pub fn reads(&mut self, reader: Reader) {
        self.reader = Some(reader);
    }

    /// 编号是 `id` 的格写着的 `text` 就是读出来的那个，没有改过。
    pub fn is_seen(&self, id: &str, text: &str) -> bool {
        self.seen.get(id).is_some_and(|seen| seen == text)
    }

    /// 高级选项那几格由用它的那边放进自己的「高级选项」里。
    pub fn apart(mut self) -> Self {
        self.apart = true;
        self
    }

    /// 高级选项那几格（见 [`Self::apart`]）。
    pub fn more(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let list: Vec<usize> = (0..self.cells.len())
            .filter(|index| self.cells[*index].0.advanced)
            .collect();
        self.render_page(&list, cx)
    }

    /// 头一格（不算高级选项）由用它的那边放在别处。
    pub fn led(mut self) -> Self {
        self.led = true;
        self
    }

    /// 头一格（见 [`Self::led`]）。
    pub fn lead(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = (self.cells.iter()).position(|(cell, _)| !cell.advanced)?;
        Some(self.render_cell(index, true, cx).into_any_element())
    }

    /// 两格一行；窗口窄时一格一行。
    pub fn paired(mut self) -> Self {
        self.paired = true;
        self
    }

    /// 除了头一格还有没有要画的（见 [`Self::led`]）。
    pub fn has_rest(&self) -> bool {
        let lead = (self.cells.iter()).any(|(cell, _)| !cell.advanced);
        self.cells.len() > usize::from(lead)
    }

    fn build(&mut self, cells: Vec<FormCell>, window: &mut Window, cx: &mut Context<Self>) {
        self._subscriptions.clear();
        self.touched.clear();
        self.seen.clear();
        self.bare.clear();
        self.reading = None;
        self.open = None;
        self.cells = (cells.into_iter().enumerate())
            .map(|(index, cell)| {
                let mut control = match cell.kind.as_str() {
                    "bool" | "choice" => Control::Picked(String::new()),
                    _ if cell.multiline => {
                        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 12));
                        let heard = cx.subscribe(&input, move |this, _, event, cx| {
                            if matches!(event, InputEvent::Change) {
                                this.changed(index, cx);
                            }
                        });
                        self._subscriptions.push(heard);
                        Control::Long(input)
                    }
                    kind => {
                        let secret = kind == "secret";
                        let input = cx.new(|cx| InputState::new(window, cx).masked(secret));
                        let heard = cx.subscribe_in(
                            &input,
                            window,
                            move |this, _, event, _, cx| match event {
                                InputEvent::Change => {
                                    this.changed(index, cx);
                                    if this.asks(index) {
                                        this.ask(index, true, cx);
                                    }
                                }
                                InputEvent::PressEnter { .. } => cx.emit(Entered),
                                _ => {}
                            },
                        );
                        self._subscriptions.push(heard);
                        match secret {
                            true => Control::Secret(input, Own::Kept),
                            false => Control::Typed(input),
                        }
                    }
                };
                control.set_placeholder(&cell.placeholder, window, cx);
                if !cell.text.is_empty() {
                    control.set(&cell.text, window, cx);
                }
                (cell, control)
            })
            .collect();
    }

    /// 插件更新了内容：没改过的几格换成新的，改过的留着。换了哪几格的重建。
    pub fn refill(&mut self, cells: Vec<FormCell>, window: &mut Window, cx: &mut Context<Self>) {
        let same = cells.len() == self.cells.len()
            && (cells.iter().zip(&self.cells)).all(|(new, (old, _))| {
                (&new.id, &new.kind, new.multiline) == (&old.id, &old.kind, old.multiline)
            });
        if !same {
            return self.build(cells, window, cx);
        }
        for (index, new) in cells.into_iter().enumerate() {
            let (old, control) = &mut self.cells[index];
            if *old == new {
                continue;
            }
            if !self.touched.contains(&new.id) && old.text != new.text {
                control.set(&new.text, window, cx);
            }
            control.set_placeholder(&new.placeholder, window, cx);
            *old = new;
        }
        cx.notify();
    }

    /// 改过的都清掉，回到打开时的。
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cells = std::mem::take(&mut self.cells);
        self.errors.clear();
        self.build(
            cells.into_iter().map(|(cell, _)| cell).collect(),
            window,
            cx,
        );
        cx.notify();
    }

    /// 交成了：交出去的几格（`typed`）回到插件给的，交着的时候又改过的留着。
    pub fn sent(
        &mut self,
        typed: &BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors.clear();
        for index in 0..self.cells.len() {
            let id = self.cells[index].0.id.clone();
            if !self.touched.contains(&id) || typed.get(&id) != Some(&self.text(index, cx)) {
                continue;
            }
            self.touched.remove(&id);
            self.named.remove(&id);
            let (cell, control) = &mut self.cells[index];
            if let Control::Secret(_, own) = control {
                *own = Own::Kept;
            }
            control.set(&cell.text, window, cx);
        }
        cx.notify();
    }

    /// 改过的几格写着什么，不含密码：页面关掉以后再开，用 [`Self::keep`] 放回来。
    pub fn drafts(&self, cx: &App) -> BTreeMap<String, String> {
        (self.cells.iter().enumerate())
            .filter(|(_, (cell, control))| {
                self.touched.contains(&cell.id) && !matches!(control, Control::Secret(..))
            })
            .map(|(index, (cell, _))| (cell.id.clone(), self.text(index, cx)))
            .filter(|(id, text)| {
                (self.cells.iter()).any(|(cell, _)| cell.id == *id && cell.text != *text)
            })
            .collect()
    }

    /// 放回 [`Self::drafts`] 记下的：算改过的，内容更新了也不冲掉。
    pub fn keep(
        &mut self,
        drafts: &BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fill(drafts, window, cx);
        (self.touched).extend(
            (self.cells.iter())
                .map(|(cell, _)| cell.id.clone())
                .filter(|id| drafts.contains_key(id)),
        );
    }

    fn text(&self, index: usize, cx: &App) -> String {
        match &self.cells[index].1 {
            Control::Typed(input) => input.read(cx).value().to_string(),
            Control::Long(input) => input.read(cx).value().to_string(),
            Control::Picked(value) => value.clone(),
            Control::Secret(input, own) => {
                let typed = input.read(cx).value().to_string();
                match own {
                    Own::Ref(one) => one.text(),
                    // 清掉以后又填、又删空：还是清掉
                    Own::Cleared if typed.is_empty() => form::CLEARED.to_string(),
                    _ => typed,
                }
            }
        }
    }

    /// 各格里写着的（编号 → 文字）。
    pub fn typed(&self, cx: &App) -> BTreeMap<String, String> {
        (0..self.cells.len())
            .map(|index| (self.cells[index].0.id.clone(), self.text(index, cx)))
            .collect()
    }

    /// 有哪一格改得和原来不一样了。
    pub fn edited(&self, cx: &App) -> bool {
        (self.cells.iter().enumerate()).any(|(index, (cell, _))| {
            self.touched.contains(&cell.id) && self.text(index, cx) != cell.text
        })
    }

    /// 写进去（同一件事里又问一遍时，上次填的留着）；密码类的不写。
    pub fn fill(
        &mut self,
        typed: &BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (cell, control) in &mut self.cells {
            if let Some(text) = typed.get(&cell.id)
                && !matches!(control, Control::Secret(..))
            {
                control.set(text, window, cx);
            }
        }
    }

    /// 收成值；没填对的说是哪一项。
    pub fn submit(&self, cx: &App) -> Result<Values, String> {
        form::submit(&self.fields, &self.typed(cx), &self.set)
    }

    /// 头一个输入框的焦点：对话框打开时给它。
    pub fn first_focus(&self, cx: &App) -> Option<FocusHandle> {
        (self.cells.iter()).find_map(|(_, control)| control.focus(cx))
    }

    /// 光标放进 `id` 那一格。
    pub fn focus_of(&self, id: &str, cx: &App) -> Option<FocusHandle> {
        let cell = self.cells.iter().find(|(cell, _)| cell.id == id);
        cell.and_then(|(_, control)| control.focus(cx))
    }

    /// 展开着选项：列表会伸到外面，装着它的弹层这时点外面不收。
    pub fn spreads(&self) -> bool {
        self.open.is_some() || self.dropped
    }

    /// 有这一格。
    pub fn has(&self, id: &str) -> bool {
        self.cells.iter().any(|(cell, _)| cell.id == id)
    }

    pub fn errors(&self) -> &BTreeMap<String, String> {
        &self.errors
    }

    /// 哪几格不对：写在那一格下面，改了那一格就收掉。
    pub fn set_errors(&mut self, errors: BTreeMap<String, String>, cx: &mut Context<Self>) {
        self.errors = errors;
        cx.notify();
    }

    fn changed(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.cells[index].0.id.clone();
        self.errors.remove(&id);
        self.touched.insert(id);
        cx.emit(Changed);
        cx.notify();
    }

    fn pick(&mut self, index: usize, value: String, cx: &mut Context<Self>) {
        if let Some((_, control)) = self.cells.get_mut(index) {
            *control = Control::Picked(value);
            self.changed(index, cx);
        }
    }

    // ---- 选项由插件现给的 ----

    /// 这一格的选项问插件要。
    fn asks(&self, index: usize) -> bool {
        self.source.is_some() && self.host.is_some() && self.cells[index].0.source
    }

    /// 问第 `index` 格有哪些选项；`query` 是已经打的字。
    fn options(
        &self,
        index: usize,
        query: String,
        cx: &App,
    ) -> impl Future<Output = Result<Vec<OptionItem>, String>> + use<> {
        let source = self.source.clone().unwrap_or_default();
        let ask = OptionsAsk {
            plugin: source.plugin,
            of: source.of,
            field: self.cells[index].0.id.clone(),
            values: self.filled_in(index, cx),
            query,
            saved: source.saved,
        };
        let conn = (self.host.as_ref()).and_then(|(app, key)| app.read(cx).live_conn(key));
        let asking = conn.map(|conn| conn.plugin_field_options(&ask));
        async move {
            match asking {
                None => Err(tr("主机未连接").to_string()),
                Some(asking) => (asking.await)
                    .map(|found| found.options)
                    .map_err(|err| format!("{err:#}")),
            }
        }
    }

    /// 别的格现在填着的，问选项时带上：空着的不带。
    fn filled_in(&self, but: usize, cx: &App) -> Values {
        (self.cells.iter().enumerate())
            .filter(|(index, _)| *index != but)
            .filter_map(|(index, (cell, _))| {
                let text = self.text(index, cx);
                let text = text.trim();
                if text.is_empty() || text == form::CLEARED {
                    return None;
                }
                let value = match cell.kind.as_str() {
                    "bool" => (text == "true").into(),
                    "number" => match text.parse::<i64>() {
                        Ok(whole) => whole.into(),
                        Err(_) => text.parse::<f64>().ok()?.into(),
                    },
                    "secret" => SecretRef::read(text).map_or(text.into(), |one| one.value()),
                    _ => text.into(),
                };
                Some((cell.id.clone(), value))
            })
            .collect()
    }

    /// 展开第 `index` 格的选项，去问一遍；`typing` 是打着字：等停一下，照打的字筛。
    fn ask(&mut self, index: usize, typing: bool, cx: &mut Context<Self>) {
        let query = match typing {
            true => self.text(index, cx),
            false => String::new(),
        };
        let asking = cx.spawn(async move |this, cx| {
            if typing {
                cx.background_executor().timer(TYPING).await;
            }
            let Ok(asking) = this.update(cx, |this, cx| this.options(index, query, cx)) else {
                return;
            };
            let found = asking.await;
            this.update(cx, |this, cx| {
                if let Some(open) = this.open.as_mut().filter(|open| open.index == index) {
                    open.found = Some(found);
                    open.at = None;
                    cx.notify();
                }
            })
            .ok();
        });
        // 换字的时候留着上次的，新的来了再换；上次出错的不留
        let kept = (self.open.take())
            .filter(|open| typing && open.index == index)
            .and_then(|open| open.found)
            .filter(|found| found.is_ok());
        self.open = Some(Open {
            index,
            found: kept,
            at: None,
            scroll: ScrollHandle::new(),
            room: Rc::new(Cell::new((false, OPTIONS))),
            _asking: asking,
        });
        cx.notify();
    }

    /// 存着的值在选项里叫什么。
    fn name_now(&mut self, index: usize, cx: &mut Context<Self>) {
        let value = self.text(index, cx);
        let asking = self.options(index, String::new(), cx);
        let id = self.cells[index].0.id.clone();
        cx.spawn(async move |this, cx| {
            let found = asking.await.unwrap_or_default();
            let Some(one) = found.into_iter().find(|one| one.value == value) else {
                return;
            };
            this.update(cx, |this, cx| {
                this.named.entry(id).or_insert((one.value, one.text));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose(
        &mut self,
        index: usize,
        one: &OptionItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.cells[index].0.id.clone();
        if let Control::Typed(input) = &self.cells[index].1 {
            let value = one.value.clone();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        (self.named).insert(id, (one.value.clone(), one.text.clone()));
        self.open = None;
        self.changed(index, cx);
    }

    /// 上下键在选项里移动；没展开的先展开。
    fn step(&mut self, index: usize, by: isize, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut().filter(|open| open.index == index) else {
            return self.ask(index, false, cx);
        };
        if let Some(Ok(items)) = &open.found
            && !items.is_empty()
        {
            let count = items.len() as isize;
            let at = open.at.map_or(-1, |at| at as isize);
            let at = ((at + by + count) % count) as usize;
            open.at = Some(at);
            open.scroll.scroll_to_item(at);
            cx.notify();
        }
    }

    fn render_combo(
        &self,
        index: usize,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = self.layout == Layout::Above;
        let muted = cx.theme().muted_foreground;
        let open = self.open.as_ref().filter(|open| open.index == index);
        let value = input.read(cx).value().to_string();
        let name = (self.named.get(&self.cells[index].0.id))
            .filter(|(of, name)| *of == value && !name.is_empty() && *name != value)
            .map(|(_, name)| name.clone());
        let shown = open.is_some();
        let field = div()
            .id(("plugin-field", index))
            .test_support()
            .relative()
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                this.step(index, -1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                this.step(index, 1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(move |this, _: &Enter, window, cx| {
                let picked = this.open.as_ref().and_then(|open| match &open.found {
                    Some(Ok(items)) => items.get(open.at?).cloned(),
                    _ => None,
                });
                if let Some(one) = picked {
                    this.choose(index, &one, window, cx);
                    cx.stop_propagation();
                }
            }))
            // 这一下只收起列表，不关对话框
            .capture_action(cx.listener(move |this, _: &Escape, _, cx| {
                if this.open.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                ui::input(input, cx)
                    .when(small, |input| input.small())
                    .suffix(
                        Button::new(("plugin-field-open", index))
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronDown)
                            .tab_stop(false)
                            .tooltip(tr("选择"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match this.open.take_if(|open| open.index == index) {
                                    Some(_) => cx.notify(),
                                    None => this.ask(index, false, cx),
                                }
                            })),
                    ),
            )
            .when(shown, |field| field.child(self.render_options(index, cx)));
        v_flex()
            .gap(px(4.))
            .child(field)
            .children(name.map(|name| {
                ui::clipped(("plugin-field-name", index), name)
                    .text_xs()
                    .text_color(muted)
            }))
            .into_any_element()
    }

    fn render_options(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, warning) = (theme.muted_foreground, theme.list_hover, theme.warning);
        let (popover, tones) = (theme.popover, ui::tones(cx));
        let tint = ui::pick_tint(cx);
        let value = self.text(index, cx);
        let message = || {
            h_flex()
                .gap(px(8.))
                .min_h(px(40.))
                .px(px(9.))
                .py(px(4.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
        };
        let open = self.open.as_ref();
        let body: Vec<AnyElement> = match open.and_then(|open| open.found.as_ref()) {
            None => vec![
                message()
                    .child(crate::marks::sticks(15.))
                    .child(tr("正在读取…"))
                    .into_any_element(),
            ],
            Some(Err(err)) => vec![
                message()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(14.))
                            .flex_none()
                            .text_color(warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(tf!("读取失败：{err}", err = err.as_str())),
                    )
                    .child(
                        Button::new("plugin-options-again")
                            .secondary()
                            .xsmall()
                            .label(tr("重试"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open = None;
                                this.ask(index, false, cx)
                            })),
                    )
                    .into_any_element(),
            ],
            Some(Ok(items)) if items.is_empty() => {
                vec![message().child(tr("没有匹配的选项")).into_any_element()]
            }
            Some(Ok(items)) => {
                let at = open.and_then(|open| open.at);
                (items.iter().enumerate())
                    .map(|(ix, one)| {
                        let name = match one.text.is_empty() {
                            true => one.value.clone(),
                            false => one.text.clone(),
                        };
                        let tip = match one.detail.is_empty() {
                            true => name.clone(),
                            false => format!("{name} · {}", one.detail),
                        };
                        let chosen = one.value == value;
                        let on = at.map_or(chosen, |at| at == ix);
                        let picked = one.clone();
                        h_flex()
                            .id(("plugin-option", ix))
                            .test_support()
                            .w_full()
                            .min_h(px(32.))
                            .px(px(9.))
                            .gap(px(8.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .text_size(ui::text_px(13.5))
                            .when(on, |row| row.bg(tint.picked))
                            .hover(|s| s.bg(if on { tint.picked_hover } else { hover }))
                            .child(
                                ui::clipped_with_tip(("plugin-option-name", ix), name, tip.clone())
                                    .flex_shrink(1.),
                            )
                            .when(!one.detail.is_empty(), |row| {
                                row.child(
                                    ui::clipped_with_tip(
                                        ("plugin-option-detail", ix),
                                        one.detail.clone(),
                                        tip,
                                    )
                                    .flex_1()
                                    .text_size(ui::text_px(12.))
                                    .text_color(muted),
                                )
                            })
                            .when(chosen, |row| {
                                row.child(
                                    div()
                                        .ml_auto()
                                        .flex_none()
                                        .text_color(tint.mark)
                                        .child(Icon::new(IconName::Check).size(px(13.))),
                                )
                            })
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose(index, &picked, window, cx)
                            }))
                            .into_any_element()
                    })
                    .collect()
            }
        };
        let room = open.map(|open| open.room.clone()).unwrap_or_default();
        let (up, tall) = room.get();
        let view = cx.entity_id();
        let list = deferred(
            v_flex()
                .id("plugin-options")
                .test_support()
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .map(|list| match up {
                    true => list.bottom(relative(1.)).mb(px(4.)),
                    false => list.top(relative(1.)).mt(px(4.)),
                })
                .max_h(tall)
                .overflow_y_scroll()
                .when_some(open.map(|open| &open.scroll), |list, scroll| {
                    list.track_scroll(scroll)
                })
                .occlude()
                .p(px(4.))
                .rounded(px(10.))
                .border_1()
                .border_color(tones.line_strong)
                .bg(popover)
                .shadow_lg()
                .children(body)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    if this.open.take().is_some() {
                        cx.notify();
                    }
                })),
        )
        // 表单多半在弹层、对话框里：低了就画在它们后面
        .with_priority(gpui_kit::base::POPUP_PRIORITY + 1);
        let measure = canvas(
            move |field, window, cx| {
                let now = options_room(field, window.viewport_size().height);
                if room.replace(now) != now {
                    window.defer(cx, move |_, cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        );
        div()
            .absolute()
            .inset_0()
            .child(measure.absolute().inset_0())
            .child(list)
            .into_any_element()
    }

    // ---- 密码 ----

    /// 这一格写成了哪条引用。
    fn reference(&self, index: usize, cx: &App) -> Option<SecretRef> {
        let (cell, Control::Secret(input, own)) = &self.cells[index] else {
            return None;
        };
        match own {
            Own::Ref(one) => Some(one.clone()),
            Own::Kept if input.read(cx).value().is_empty() => {
                cell.from.as_ref().map(|from| SecretRef {
                    from: from.from.clone(),
                    name: from.name.clone(),
                })
            }
            _ => None,
        }
    }

    fn set_own(&mut self, index: usize, own: Own, window: &mut Window, cx: &mut Context<Self>) {
        let (cell, Control::Secret(input, now)) = &mut self.cells[index] else {
            return;
        };
        let hint = match own {
            Own::Kept => cell.placeholder.clone(),
            _ => self.gone.to_string(),
        };
        *now = own;
        let bare = self.bare.remove(&cell.id);
        self.seen.remove(&cell.id);
        input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.set_placeholder(hint, window, cx);
            if bare {
                state.set_masked(true, window, cx);
            }
        });
        self.changed(index, cx);
    }

    /// 「显示」「隐藏」：存着、格子空着的先读出来写进格子。
    fn toggle_bare(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (cell, Control::Secret(input, own)) = &self.cells[index] else {
            return;
        };
        let (id, input) = (cell.id.clone(), input.clone());
        let show = !self.bare.contains(&id);
        let stored = cell.stored && *own == Own::Kept && input.read(cx).value().is_empty();
        let Some(read) = self.reader.clone().filter(|_| show && stored) else {
            return self.set_bare(id, &input, show, window, cx);
        };
        self.errors.remove(&id);
        let asking = read(&id, cx);
        let of = id.clone();
        let reading = cx.spawn_in(window, async move |this, cx| {
            let got = asking.await;
            this.update_in(cx, |this, window, cx| {
                this.reading = None;
                match got {
                    Ok(text) => {
                        // 读着的时候填了的不盖
                        if input.read(cx).value().is_empty() {
                            this.seen.insert(id.clone(), text.clone());
                            input.update(cx, |state, cx| state.set_value(text, window, cx));
                        }
                        this.set_bare(id, &input, true, window, cx);
                    }
                    Err(err) => {
                        this.errors.insert(id, err);
                        cx.notify();
                    }
                }
            })
            .ok();
        });
        self.reading = Some((of, reading));
        cx.notify();
    }

    fn set_bare(
        &mut self,
        id: String,
        input: &Entity<InputState>,
        bare: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |state, cx| state.set_masked(!bare, window, cx));
        match bare {
            true => self.bare.insert(id),
            false => self.bare.remove(&id),
        };
        cx.notify();
    }

    /// 这台主机上的密钥来源。
    fn sources(&self, cx: &App) -> (String, Vec<ViewTab>) {
        let Some((app, key)) = self.host.as_ref().filter(|_| self.refs) else {
            return Default::default();
        };
        let Some(conn) = app.read(cx).live_conn(key) else {
            return Default::default();
        };
        let machine = conn.hello.machine.clone();
        let tabs = fr_front::view::tabs(&machine, "secret");
        (machine, tabs)
    }

    fn pick_secret(
        &mut self,
        index: usize,
        source: ViewTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((app, key)) = self.host.clone() else {
            return;
        };
        let chosen = (self.reference(index, cx))
            .filter(|one| one.from == source.key)
            .map(|one| one.name)
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let from = source.key.clone();
        crate::secret_pick::open(
            &app,
            &key,
            source,
            chosen,
            window,
            cx,
            move |name, window, cx| {
                let one = SecretRef {
                    from: from.clone(),
                    name,
                };
                this.update(cx, |this, cx| {
                    this.set_own(index, Own::Ref(one), window, cx)
                })
                .ok();
            },
        );
    }

    fn render_secret(&self, index: usize, cx: &mut Context<Self>) -> (AnyElement, Vec<AnyElement>) {
        let (cell, Control::Secret(input, own)) = &self.cells[index] else {
            return (Empty.into_any_element(), Vec::new());
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let small = self.layout == Layout::Above;
        let (machine, sources) = self.sources(cx);
        let reference = self.reference(index, cx);
        let empty = input.read(cx).value().is_empty();
        // 点「显示」读出来、没再改的，和没填过一样
        let kept = empty || self.is_seen(&cell.id, &input.read(cx).value());
        let only = match (&reference, sources.len()) {
            (Some(one), _) => sources.iter().find(|tab| tab.key == one.from).cloned(),
            (None, 1) => sources.first().cloned(),
            _ => None,
        }
        .or_else(|| (sources.len() == 1).then(|| sources[0].clone()));
        let mut links: Vec<AnyElement> = Vec::new();
        let clearable =
            reference.is_some() || (cell.stored && !cell.required && kept && *own == Own::Kept);
        if clearable {
            let stored = cell.stored;
            links.push(
                link(("plugin-secret-clear", index), tr("清除"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let own = match stored {
                            true => Own::Cleared,
                            false => Own::Kept,
                        };
                        this.set_own(index, own, window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if reference.is_none() && !sources.is_empty() && kept {
            let text = match &only {
                Some(one) => tf!("从 {name} 获取…", name = one.name.as_str()),
                None => tr("从密钥来源获取…").to_string(),
            };
            links.push(self.source_picker(
                index,
                link(("plugin-secret-pick", index), text),
                only.clone(),
                sources.clone(),
                cx,
            ));
        }
        let field = match reference {
            None => {
                let bare = self.bare.contains(&cell.id);
                let reading = (self.reading.as_ref()).is_some_and(|(id, _)| *id == cell.id);
                let (icon, tip) = match bare {
                    true => (IconName::EyeOff, trc("按钮", "隐藏")),
                    false => (IconName::Eye, tr("显示")),
                };
                let eye = crate::ui::busy(
                    Button::new(("plugin-secret-eye", index)).secondary(),
                    icon,
                    "",
                    reading,
                )
                .accessibility_label(tip)
                .xsmall()
                .text()
                .tab_stop(false)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_bare(index, window, cx);
                }));
                div()
                    .id(("plugin-field", index))
                    .test_support()
                    .child(
                        ui::input(input, cx)
                            .suffix(eye)
                            .when(small, |input| input.small()),
                    )
                    .into_any_element()
            }
            Some(one) => {
                let source = source_name(&machine, &one.from);
                let row = ui::field_button(Button::new(("plugin-secret-ref", index)), cx)
                    .w_full()
                    .justify_start()
                    .when(small, |button| button.small())
                    .disabled(sources.is_empty())
                    .child(
                        h_flex()
                            .size_full()
                            .min_w_0()
                            .gap(px(8.))
                            .child(
                                Icon::new(IconName::KeyRound)
                                    .size(px(14.))
                                    .flex_none()
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.45))
                                    .truncate()
                                    .text_color(muted)
                                    .child(source),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(one.name),
                            ),
                    );
                self.source_picker(index, row, only, sources, cx)
            }
        };
        (field, links)
    }

    /// 点了去挑一条：知道是哪个来源的直接挑，有几个的先选。
    fn source_picker(
        &self,
        index: usize,
        button: Button,
        only: Option<ViewTab>,
        sources: Vec<ViewTab>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(only) = only {
            return button
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_secret(index, only.clone(), window, cx)
                }))
                .into_any_element();
        }
        let this = cx.entity().downgrade();
        button
            .dropdown_menu(move |mut menu, _, _| {
                for one in &sources {
                    let (this, one) = (this.clone(), one.clone());
                    menu = menu.item(PopupMenuItem::new(one.name.clone()).on_click(
                        move |_, window, cx| {
                            this.update(cx, |this, cx| {
                                this.pick_secret(index, one.clone(), window, cx)
                            })
                            .ok();
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    // ---- 画 ----

    fn render_control(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let small = self.layout == Layout::Above;
        let page = self.layout == Layout::Page;
        let (cell, control) = &self.cells[index];
        let element = match control {
            Control::Secret(..) => return self.render_secret(index, cx),
            Control::Typed(input) if self.asks(index) => self.render_combo(index, input, cx),
            Control::Typed(input) => div()
                .id(("plugin-field", index))
                .test_support()
                .child(
                    ui::input(input, cx)
                        .aria_label(cell.label.clone())
                        .when(small, |input| input.small()),
                )
                .into_any_element(),
            Control::Long(input) => div()
                .id(("plugin-field", index))
                .test_support()
                // 回车是换行；Ctrl+回车同「保存」
                .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                    if action.secondary {
                        cx.stop_propagation();
                        match this.layout {
                            Layout::Page => cx.emit(Entered),
                            _ => window.dispatch_action(Box::new(Confirm { secondary: false }), cx),
                        }
                    }
                }))
                .child(ui::textarea(input, cx).when(small, |input| input.small()))
                .into_any_element(),
            Control::Picked(value) if page && cell.kind == "bool" => {
                Checkbox::new(("plugin-field", index))
                    .label(cell.label.clone())
                    .checked(value == "true")
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.pick(index, on.to_string(), cx)
                    }))
                    .into_any_element()
            }
            Control::Picked(value) if page && inline(cell) => {
                self.render_segments(index, cell, value, cx)
            }
            Control::Picked(value) if cell.kind == "bool" => h_flex()
                .child(
                    Switch::new(("plugin-field", index))
                        .small()
                        .checked(value == "true")
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            this.pick(index, on.to_string(), cx)
                        })),
                )
                .into_any_element(),
            Control::Picked(value) => {
                let label = (cell.options.iter())
                    .find(|one| one.value == *value)
                    .map_or(&cell.placeholder, |one| &one.label);
                let (options, value) = (cell.options.clone(), value.clone());
                let this = cx.entity().downgrade();
                let dropped = this.clone();
                h_flex()
                    .child(
                        ui::field_button(Button::new(("plugin-field", index)), cx)
                            .when(small, |button| button.small())
                            .map(|button| match page {
                                true => (button.w_full()).child(
                                    h_flex()
                                        .min_w_0()
                                        .child(div().truncate().child(label.clone())),
                                ),
                                false => button.label(label.clone()),
                            })
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu, _, _| {
                                for option in &options {
                                    let (this, picked) = (this.clone(), option.value.clone());
                                    menu = menu.item(
                                        PopupMenuItem::new(option.label.clone())
                                            .checked(option.value == value)
                                            .on_click(move |_, _, cx| {
                                                this.update(cx, |this, cx| {
                                                    this.pick(index, picked.clone(), cx)
                                                })
                                                .ok();
                                            }),
                                    );
                                }
                                menu
                            })
                            .on_open_change(move |open, _, cx| {
                                let open = *open;
                                dropped
                                    .update(cx, |this, cx| {
                                        this.dropped = open;
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    )
                    .into_any_element()
            }
        };
        (element, Vec::new())
    }

    /// 一格下面的话：哪里不对、说明。`named`：前面写上这一格的名字。
    fn render_says(&self, index: usize, named: bool, cx: &App) -> Vec<AnyElement> {
        let cell = &self.cells[index].0;
        let theme = cx.theme();
        let says = |what: &str| match named {
            true => tf!("{name}：{what}", name = cell.label.as_str(), what),
            false => what.to_string(),
        };
        let small = |text: String, color: Hsla| {
            div()
                .text_xs()
                .text_color(color)
                .whitespace_normal()
                .child(text)
        };
        let error = (self.errors.get(&cell.id)).map(|text| {
            small(says(text), theme.danger)
                .id(("plugin-field-error", index))
                .test_support()
                .aria_label(text.clone())
                .into_any_element()
        });
        let hint = (!cell.hint.is_empty())
            .then(|| small(says(&cell.hint), theme.muted_foreground).into_any_element());
        error.into_iter().chain(hint).collect()
    }

    /// 选项少、字短的排成一排。
    fn render_segments(
        &self,
        index: usize,
        cell: &FormCell,
        value: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = cell.options.iter().enumerate().map(|(at, one)| {
            let (on, picked) = (one.value == value, one.value.clone());
            ui::seg(
                ("plugin-segment", index * 100 + at),
                one.label.clone(),
                on,
                cx,
            )
            .test_support()
            .aria_label(one.label.clone())
            .on_click(cx.listener(move |this, _, _, cx| this.pick(index, picked.clone(), cx)))
        });
        h_flex()
            .min_h(px(32.))
            .child(ui::segs(cx).children(options))
            .into_any_element()
    }

    /// 占一页的：数字的那格窄，接在前一格右边，前面写它的名字，它的话写在两格下面。
    fn render_page(&self, list: &[usize], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let kind = |at: usize| list.get(at).map(|index| self.cells[*index].0.kind.as_str());
        let wide = |at: usize| kind(at).is_some_and(|kind| kind != "number" && kind != "bool");
        let narrow = if lang().is_chinese() {
            px(96.)
        } else {
            px(112.)
        };
        let mut rows = Vec::new();
        for (at, &index) in list.iter().enumerate() {
            if kind(at) == Some("number") && at > 0 && wide(at - 1) {
                continue;
            }
            if !wide(at) || kind(at + 1) != Some("number") {
                rows.push(self.render_cell(index, true, cx).into_any_element());
                continue;
            }
            let side = list[at + 1];
            let (label, side_label) = (self.cell_name(index, cx), self.cell_name(side, cx));
            let body = v_flex()
                .gap(px(6.))
                .child(
                    h_flex()
                        .items_start()
                        .gap(px(10.))
                        .child(self.render_field(index, true, cx).flex_1().min_w_0())
                        .child(
                            side_label
                                .flex_none()
                                .h(px(32.))
                                .text_size(ui::text_px(13.)),
                        )
                        .child(self.render_field(side, false, cx).flex_none().w(narrow)),
                )
                .children(self.render_says(side, true, cx));
            rows.push(crate::lay::form_row(label, body, cx).into_any_element());
        }
        rows
    }

    /// 一格填的地方，没有名字；`says`：下面的话也写。
    fn render_field(&self, index: usize, says: bool, cx: &mut Context<Self>) -> Div {
        self.render_parts(index, says, cx).0
    }

    /// 一格填的地方，和名字在上面时排在名字右边的小按钮。
    fn render_parts(&self, index: usize, says: bool, cx: &mut Context<Self>) -> (Div, Option<Div>) {
        let (control, links) = self.render_control(index, cx);
        let cell = &self.cells[index].0;
        let says = match says {
            true => self.render_says(index, false, cx),
            false => Vec::new(),
        };
        let links = (!links.is_empty()).then(|| h_flex().flex_wrap().gap(px(14.)).children(links));
        let beside = matches!(self.layout, Layout::Beside | Layout::Page);
        let (under, right) = match beside {
            true => (links, None),
            false => (None, links),
        };
        let width = self.fit.number.filter(|_| cell.kind == "number");
        let field = div()
            .when_some(width, |field, width| field.w(px(width)))
            .when(self.fit.code && index == 0, |field| {
                field.font_family(crate::fonts::mono())
            })
            .child(control);
        let control = v_flex()
            .gap(px(4.))
            .child(field)
            .children(under)
            .children(says);
        (control, right)
    }

    /// 一格的名字；各台分别填写的，不止一台主机时后面写「仅此主机」。
    fn cell_name(&self, index: usize, cx: &mut App) -> Div {
        let cell = &self.cells[index].0;
        let own = cell.local
            && (self.host.as_ref()).is_some_and(|(app, key)| crate::sync::shared(app, key, cx));
        name(&cell.label, cell.required, cx).when(own, |name| {
            name.flex_wrap().child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(11.5))
                    .child(tr("仅此主机")),
            )
        })
    }

    /// `says`：下面的话也写。
    fn render_cell(&self, index: usize, says: bool, cx: &mut Context<Self>) -> Div {
        let (mut control, right) = self.render_parts(index, says, cx);
        let cell = &self.cells[index].0;
        if !cell.host.is_empty() {
            let host = ui::clipped(("plugin-field-host", index), cell.host.clone())
                .aria_label(cell.host.clone())
                .test_support()
                .flex_none()
                .w(px(HOST))
                .line_height(px(32.))
                .text_size(ui::text_px(12.5))
                .text_color(cx.theme().muted_foreground);
            control = h_flex()
                .items_start()
                .gap(px(10.))
                .child(host)
                .child(control.flex_1().min_w_0().min_h(px(32.)).justify_center());
        }
        // 同一项换了一台：名字不再写，挨近一些
        if cell.again {
            return match self.layout {
                Layout::Beside => row_in(self.fit.label, h_flex(), control).mt(px(-4.)),
                Layout::Page => crate::lay::form_row(Empty, control, cx).mt(px(-8.)),
                Layout::Above | Layout::Stack => control.mt(px(-4.)),
            };
        }
        // 勾选的，名字就在它右边
        if self.layout == Layout::Page && cell.kind == "bool" {
            return crate::lay::form_row(Empty, control.pt(px(6.)), cx);
        }
        let label = self.cell_name(index, cx);
        match self.layout {
            Layout::Beside => row_in(self.fit.label, label, control),
            Layout::Above => v_flex()
                .gap(px(4.))
                .child(titled(label.text_xs(), right))
                .child(control),
            // 排在主对话框的字段里：和旁边的字段名一样
            Layout::Stack if self.led => v_flex()
                .gap(px(4.))
                .child(titled(
                    label.text_sm().text_color(cx.theme().foreground),
                    right,
                ))
                .child(control),
            Layout::Stack => v_flex()
                .gap(px(6.))
                .child(titled(label.text_size(ui::text_px(13.)), right))
                .child(control),
            Layout::Page => crate::lay::form_row(label, control, cx),
        }
    }
}

/// 选项少、字短的排成一排（占一页的表单上）。
fn inline(cell: &FormCell) -> bool {
    let chars = cell.options.iter().map(|one| one.label.chars().count());
    cell.kind == "choice" && cell.options.len() <= 4 && chars.sum::<usize>() <= 28
}

/// 名字在上面时的那一行：右边是小按钮。
fn titled(label: Div, right: Option<Div>) -> Div {
    h_flex()
        .justify_between()
        .gap(px(12.))
        .child(label.min_w_0())
        .children(right.map(|right| right.flex_none()))
}

/// 框旁边的小按钮：字是主色的。
fn link(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Button {
    Button::new(id).link().xsmall().p_0().h_auto().label(text)
}

/// 一项的名字：必填的后面一个红色的星号。
fn name(label: &str, required: bool, cx: &App) -> Div {
    h_flex()
        .gap(px(3.))
        .text_color(cx.theme().muted_foreground)
        .child(div().min_w_0().whitespace_normal().child(label.to_string()))
        .when(required, |name| {
            name.child(div().flex_none().text_color(cx.theme().danger).child("*"))
        })
}

/// 名字在上面的一格（[`Layout::Stack`]）：「网址」这类不是插件声明的项也用它，和表单对齐。
pub fn stacked(label: &str, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap(px(6.))
        .child(name(label, false, cx).text_size(ui::text_px(13.)))
        .child(control)
}

/// 对话框里的一行：左边名字，右边是框。「名称」这类不是插件声明的项也用它，和表单对齐。
pub fn row(label: &str, required: bool, control: impl IntoElement, cx: &App) -> Div {
    row_in(LABEL, name(label, required, cx), control)
}

/// 同 [`row`]，名字那一列宽 `width`。
fn row_in(width: f32, name: Div, control: impl IntoElement) -> Div {
    h_flex()
        .items_start()
        .gap(px(12.))
        .text_sm()
        .child(name.w(px(width)).flex_none().min_h(px(32.)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h(px(32.))
                .justify_center()
                .child(control),
        )
}

impl Render for PluginForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pairs = self.paired && window.viewport_size().width > px(PAIRED);
        let (mut more, mut plain): (Vec<usize>, Vec<usize>) =
            (0..self.cells.len()).partition(|index| self.cells[*index].0.advanced);
        if self.led && !plain.is_empty() {
            plain.remove(0);
        }
        if self.apart {
            more.clear();
        }
        // 收着的那几格有不对的：展开给他看
        let spread = self.spread
            || (more.iter()).any(|index| self.errors.contains_key(&self.cells[*index].0.id));
        let page = self.layout == Layout::Page;
        let some = |list: Vec<usize>, cx: &mut Context<Self>| -> Vec<AnyElement> {
            match page {
                true => self.render_page(&list, cx),
                false if pairs && list.len() > 1 => (list.chunks(2))
                    .map(|pair| {
                        let cells = (pair.iter())
                            .map(|index| self.render_cell(*index, true, cx).flex_1().min_w_0());
                        h_flex()
                            .items_start()
                            .gap(px(16.))
                            .children(cells)
                            // 单着的那一格也只占一半
                            .when(pair.len() < 2, |row| row.child(div().flex_1()))
                            .into_any_element()
                    })
                    .collect(),
                false => (list.into_iter())
                    .map(|index| self.render_cell(index, true, cx).into_any_element())
                    .collect(),
            }
        };
        let mut rows = some(plain, cx);
        if !more.is_empty() {
            let theme = cx.theme();
            let (muted, fg) = (theme.muted_foreground, theme.foreground);
            rows.push(
                h_flex()
                    .id("plugin-form-more")
                    .test_support()
                    .self_start()
                    .h(px(24.))
                    .gap(px(6.))
                    .cursor_pointer()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .hover(|s| s.text_color(fg))
                    .child(
                        Icon::new(match spread {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        })
                        .size(px(13.)),
                    )
                    .child(tr("高级选项"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.spread = !spread;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if spread && !more.is_empty() {
            rows.extend(some(more, cx));
        }
        let gap = match self.layout {
            Layout::Beside => px(10.),
            Layout::Above => px(8.),
            Layout::Stack => px(12.),
            Layout::Page => px(14.),
        };
        v_flex().w_full().gap(gap).children(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, OPTIONS, options_room, point, px, size};

    #[test]
    fn 选项下面放不下时放到上面() {
        let at = |top: f32| Bounds::new(point(px(100.), px(top)), size(px(300.), px(24.)));
        assert_eq!(options_room(at(200.), px(800.)), (false, OPTIONS));
        assert_eq!(options_room(at(700.), px(800.)), (true, OPTIONS));
        // 两边都不够：用大的那边
        assert_eq!(options_room(at(150.), px(350.)), (false, px(164.)));
        assert_eq!(options_room(at(180.), px(350.)), (true, px(168.)));
    }
}
