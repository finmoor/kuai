//! 休眠的终端底下的一条（原型 `docs/design/terminal-sleep/`）：休眠了写释放了多少、输入即恢复；恢复中
//! 写打的字；没接上写原因（「查看输出」展开程序报的），打的字留着，回车重试。画面照常显示存下的，
//! 打的字由 kuaid 记着（kuaid 的 `term::sleep`），这里照它推来的显示。

use fr_core::i18n::tr;
use fr_core::protocol::{SleepReason, TermSlept};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::TerminalView;

/// 一行的高度
const LINE: f32 = 32.;

impl TerminalView {
    /// 这个终端休眠了：kuaid 随列表报的（[`crate::term_board::TermBoard::slept_of`]）。
    fn slept(&self, cx: &App) -> Option<TermSlept> {
        let id = self.board_id()?;
        let board = &cx.try_global::<crate::term_board::BoardHandle>()?.0;
        board.read(cx).slept_of(&id).cloned()
    }

    /// 底下那一条；没休眠是 None。
    pub(super) fn render_asleep(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(slept) = self.slept(cx) else {
            self.asleep_output = false;
            return None;
        };
        let theme = cx.theme();
        let (bar, fg, muted, border, warning, link) = (
            theme.secondary,
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.warning,
            theme.link,
        );
        let mono = crate::fonts::mono();
        let line = || {
            h_flex()
                .h(px(LINE))
                .px(px(14.))
                .gap(px(8.))
                .items_center()
                .whitespace_nowrap()
        };
        let icon = |name: IconName| Icon::new(name).size(px(13.)).flex_none();
        let spacer = || div().flex_1().min_w_0();
        // 打的字：› 后面照原样（多行的只显示第一行），按了回车的后面一个 ↵
        let typed = |slept: &TermSlept| {
            let first = slept.typed.lines().next().unwrap_or_default().to_string();
            h_flex()
                .min_w_0()
                .flex_shrink(1.)
                .gap(px(6.))
                .font_family(mono)
                .text_color(fg)
                .child(div().min_w_0().truncate().child(format!("› {first}")))
                .when(slept.enter, |el| {
                    el.child(div().text_color(muted).child("↵"))
                })
        };
        let strip = v_flex()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(border)
            .bg(bar)
            .text_size(px(12.5))
            .text_color(muted);
        let strip = match (slept.waking, slept.failed.clone()) {
            (true, _) => strip.child(
                line()
                    .child(icon(IconName::LoaderCircle))
                    .child(div().flex_none().child(tr("正在恢复…")))
                    .when(!slept.typed.is_empty(), |el| el.child(typed(&slept)))
                    .child(spacer())
                    .when(!slept.typed.is_empty(), |el| {
                        el.child(div().flex_none().child(match slept.enter {
                            true => tr("就绪后发送"),
                            false => tr("就绪后交给程序"),
                        }))
                    }),
            ),
            (false, Some(why)) => {
                let first = why.lines().next().unwrap_or_default().to_string();
                let open = self.asleep_output;
                let toggle = div()
                    .id("asleep-output")
                    .flex_none()
                    .text_color(link)
                    .cursor_pointer()
                    .child(match open {
                        true => tr("收起"),
                        false => tr("查看输出"),
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.asleep_output = !this.asleep_output;
                        cx.notify();
                    }));
                strip
                    .child(
                        line()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_shrink(1.)
                                    .gap(px(8.))
                                    .text_color(warning)
                                    .child(icon(IconName::TriangleAlert))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(tf!("恢复失败：{why}", why = first)),
                                    ),
                            )
                            .child(spacer())
                            .child(toggle),
                    )
                    .when(open, |el| {
                        el.child(
                            div()
                                .px(px(14.))
                                .py(px(8.))
                                .border_t_1()
                                .border_color(border)
                                .font_family(mono)
                                .text_color(fg)
                                .whitespace_normal()
                                .child(why),
                        )
                    })
                    .child(
                        line()
                            .border_t_1()
                            .border_color(border)
                            .when(!slept.typed.is_empty(), |el| el.child(typed(&slept)))
                            .child(spacer())
                            .child(div().flex_none().child(tr("回车重试"))),
                    )
            }
            (false, None) => {
                let text = match (slept.reason, slept.freed) {
                    (SleepReason::Restart, _) => tr("重启时结束").to_string(),
                    (_, Some(bytes)) => tf!(
                        "已休眠，释放 {size}",
                        size = fr_core::files::human_size(bytes)
                    ),
                    (_, None) => tr("已休眠").to_string(),
                };
                strip.child(
                    line()
                        .child(icon(IconName::Moon))
                        .child(div().min_w_0().truncate().child(text))
                        .child(spacer())
                        .child(div().flex_none().child(tr("输入即恢复"))),
                )
            }
        };
        Some(strip.into_any_element())
    }
}
