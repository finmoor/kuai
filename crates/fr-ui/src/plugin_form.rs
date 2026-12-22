//! 插件要人填的几样（[`fr_core::form`]）画成表单：通知渠道、触发器的参数、插件的设置共用。字段由清单
//! 声明，这里只照 [`fr_core::form::Cell`] 画。
//!
//! 用的人放一个 [`PluginForm`] 在对话框里，存的时候叫 [`PluginForm::typed`]（交给
//! [`fr_core::notice::Board::build`]）或 [`PluginForm::submit`]（直接收成值）。

use std::collections::BTreeMap;

use fr_core::form::{self, Cell, Field, Kind, Values};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 填的变了。
pub struct Changed;

/// 名字那一列的宽（[`Layout::Beside`]）
pub const LABEL: f32 = 146.;

/// 名字放哪。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Layout {
    /// 左边一列（对话框）
    #[default]
    Beside,
    /// 框的上面，小字（任务编辑）
    Above,
}

enum Control {
    /// 文字、密码、数字
    Typed(Entity<InputState>),
    /// 开关、选项：现在的值
    Picked(String),
}

pub struct PluginForm {
    fields: Vec<Field>,
    set: Vec<String>,
    cells: Vec<(Cell, Control)>,
    layout: Layout,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Changed> for PluginForm {}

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
        let mut subscriptions = Vec::new();
        let cells = (form::cells(fields, values, set).into_iter())
            .map(|cell| {
                let control = match cell.kind {
                    Kind::Bool | Kind::Choice => Control::Picked(cell.text.clone()),
                    Kind::Text | Kind::Secret | Kind::Number => {
                        let input = cx.new(|cx| {
                            InputState::new(window, cx)
                                .placeholder(cell.placeholder.clone())
                                .masked(cell.kind == Kind::Secret)
                        });
                        if !cell.text.is_empty() {
                            let text = cell.text.clone();
                            input.update(cx, |state, cx| state.set_value(text, window, cx));
                        }
                        subscriptions.push(cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                            if matches!(event, InputEvent::Change) {
                                cx.emit(Changed);
                            }
                        }));
                        Control::Typed(input)
                    }
                };
                (cell, control)
            })
            .collect();
        Self {
            fields: fields.to_vec(),
            set: set.to_vec(),
            cells,
            layout,
            _subscriptions: subscriptions,
        }
    }

    /// 各格里写着的（编号 → 文字）。
    pub fn typed(&self, cx: &App) -> BTreeMap<String, String> {
        (self.cells.iter())
            .map(|(cell, control)| {
                let text = match control {
                    Control::Typed(input) => input.read(cx).value().to_string(),
                    Control::Picked(value) => value.clone(),
                };
                (cell.id.clone(), text)
            })
            .collect()
    }

    /// 收成值；没填对的说是哪一项。
    pub fn submit(&self, cx: &App) -> Result<Values, String> {
        form::submit(&self.fields, &self.typed(cx), &self.set)
    }

    /// 第 `index` 格的输入框；开关、选项没有。
    pub fn input(&self, index: usize) -> Option<&Entity<InputState>> {
        match &self.cells.get(index)?.1 {
            Control::Typed(input) => Some(input),
            Control::Picked(_) => None,
        }
    }

    fn pick(&mut self, index: usize, value: String, cx: &mut Context<Self>) {
        if let Some((_, control)) = self.cells.get_mut(index) {
            *control = Control::Picked(value);
            cx.emit(Changed);
            cx.notify();
        }
    }

    fn render_control(
        &self,
        index: usize,
        cell: &Cell,
        control: &Control,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = self.layout == Layout::Above;
        match control {
            Control::Typed(input) => div()
                .id(("plugin-field", index))
                .test_support()
                .child(
                    Input::new(input)
                        .when(cell.kind == Kind::Secret, |input| input.mask_toggle())
                        .when(small, |input| input.small()),
                )
                .into_any_element(),
            Control::Picked(value) if cell.kind == Kind::Bool => h_flex()
                .child(
                    Switch::new(("plugin-field", index))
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
                h_flex()
                    .child(
                        Button::new(("plugin-field", index))
                            .outline()
                            .when(small, |button| button.small())
                            .label(label.clone())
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
                            }),
                    )
                    .into_any_element()
            }
        }
    }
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

/// 对话框里的一行：左边名字，右边是框。「名称」这类不是插件声明的项也用它，和表单对齐。
pub fn row(label: &str, required: bool, control: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .items_start()
        .gap(px(12.))
        .text_sm()
        .child(
            name(label, required, cx)
                .w(px(LABEL))
                .flex_none()
                .min_h(px(32.)),
        )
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<Div> = Vec::new();
        for (index, (cell, control)) in self.cells.iter().enumerate() {
            let control = self.render_control(index, cell, control, cx);
            let hint = (!cell.hint.is_empty()).then(|| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child(cell.hint.clone())
            });
            let control = v_flex().gap(px(4.)).child(control).children(hint);
            rows.push(match self.layout {
                Layout::Beside => row(&cell.label, cell.required, control, cx),
                Layout::Above => v_flex()
                    .gap(px(4.))
                    .child(name(&cell.label, cell.required, cx).text_xs())
                    .child(control),
            });
        }
        let gap = match self.layout {
            Layout::Beside => px(10.),
            Layout::Above => px(8.),
        };
        v_flex().w_full().gap(gap).children(rows)
    }
}
