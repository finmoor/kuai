//! 休眠的终端（原型 `docs/design/terminal-sleep/`）：画面照常显示存下的，上方一条和归档一样的横幅
//! （[`fr_ui::ui::banner`]）。休眠着写什么时候休眠、释放了多少，点「继续」接回原来的会话；恢复中
//! 写恢复中敲的字（kuaid 记着，就绪后交给程序，见 kuaid 的 `term::sleep`）；没接上写原因，「查看输出」
//! 展开程序报的，「重试」再接。休眠着时敲的字不送出：点「继续」才恢复。
//!
//! 会话页把横幅画在画面的框外面，和归档的横幅在同一个位置（[`TerminalView::banner_outside`]、
//! [`banner`]）；别处（并排、仓库的终端页）画在画面里的最上面。

use fr_core::i18n::tr;
use fr_core::protocol::{CAP_TERM_WAKE, SleepReason, TermSlept};
use fr_core::tf;
use fr_ui::kinds::Lacks;
use fr_ui::ui::Faces as _;
use fr_ui::{runner, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::TerminalView;

/// 会话页、任务的运行页里终端画面四周留的边。
pub const FRAME: Edges<Pixels> = Edges {
    top: px(0.),
    right: px(8.),
    bottom: px(8.),
    left: px(20.),
};

impl TerminalView {
    /// 这个终端休眠了：kuaid 随列表报的（[`crate::term_board::TermBoard::slept_of`]）。
    pub(super) fn slept(&self, cx: &App) -> Option<TermSlept> {
        let id = self.board_id()?;
        let board = &cx.try_global::<crate::term_board::BoardHandle>()?.0;
        board.read(cx).slept_of(&id).cloned()
    }

    /// 休眠着、还没在恢复：敲的字、发的文件都送不进去（见 `write`）。
    pub(super) fn asleep(&self, cx: &App) -> bool {
        self.slept(cx).is_some_and(|slept| !slept.waking)
    }

    /// 休眠着、要显示里面那个 AI 程序存的对话（`term.transcript`）：哪个终端、哪家程序、
    /// 什么时候休眠的。休眠不改变展示：`chat` 说这个终端选的是不是看对话；全屏的 AI 程序休眠后只剩
    /// 最后一屏、往回翻不了，也显示对话（[`TermSlept::transcript`]）。恢复中，选的是看对话的接着显示对话，
    /// 看终端的露出画面。对话页在 `fr-chat` 里，这里够不着，由外面那一层盖在画面上。
    pub fn asleep_transcript(
        &self,
        chat: impl FnOnce(&crate::term_board::TermId) -> bool,
        cx: &App,
    ) -> Option<(crate::term_board::TermId, fr_core::program::Program, u64)> {
        let slept = self.slept(cx)?;
        let id = self.board_id()?;
        let chat = chat(&id);
        let agent = slept.transcript(chat).filter(|_| chat || !slept.waking)?;
        Some((id, agent, slept.at))
    }

    /// 主机报着这个终端、没休眠：刚休眠着的就是恢复了。没连着的不知道，是 false。
    pub fn awake(&self, cx: &App) -> bool {
        let Some((id, board)) = self
            .board_id()
            .zip(cx.try_global::<crate::term_board::BoardHandle>())
        else {
            return false;
        };
        self.conn().is_some() && board.0.read(cx).awake(&id)
    }

    /// 休眠着、归档的画面上盖的东西：会话页读到了对话就把对话页交进来。终端照旧画在底下（焦点、大小都
    /// 不动，恢复时直接露出来），底栏的提示（敲了字提示点「继续」）露在它上面。画面四周外面那一层留了
    /// 边的，往外多盖出那些边：对话和恢复以后的对话页在同一个位置。
    pub fn set_cover(&mut self, cover: Option<(AnyView, Edges<Pixels>)>, cx: &mut Context<Self>) {
        self.cover = cover;
        cx.notify();
    }

    /// 盖着外面交进来的东西（界面测试核对用）。
    pub fn covered(&self) -> bool {
        self.cover.is_some()
    }

    /// 休眠的横幅由外面那一层画在画面上方（会话页），这里不画。
    pub fn banner_outside(&mut self) {
        self.banner_outside = true;
    }

    /// 「继续」「重试」：请 kuaid 接回原来的会话。没有 `term.wake` 的旧版 kuaid 照它的规矩输入：
    /// 空的粘贴开始恢复，没接上的按回车重试。
    fn wake(&mut self, retry: bool, cx: &mut Context<Self>) {
        let (Some(conn), Some(term)) = (self.conn(), self.term_id()) else {
            return;
        };
        // 敲了字时提示的「点击继续」不用再留着
        self.flash = None;
        if !conn.can(CAP_TERM_WAKE) {
            let keys: &'static [u8] = match retry {
                true => b"\r",
                false => b"\x1b[200~\x1b[201~",
            };
            if let Some(session) = &self.session {
                session.write(keys.into());
            }
            return;
        }
        let call = conn.term_wake(&term);
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |this, cx| {
                    this.flash = Some(tf!("恢复失败：{why}", why = format!("{err:#}")).into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 画面底下的横幅；没休眠、横幅画在外面时是 None。每帧画的时候调：顺带记下敲的字送不送出
    /// （[`Self::dormant`]），休眠着时敲了字的提示点「继续」。
    pub(super) fn render_asleep(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let slept = self.slept(cx);
        self.dormant
            .set(slept.as_ref().is_some_and(|slept| !slept.waking));
        if self.blocked.take() && slept.is_some() {
            self.flash = Some(tr("点击「继续」恢复会话").into());
        }
        let Some(slept) = slept else {
            self.asleep_output = false;
            return None;
        };
        if self.banner_outside {
            return None;
        }
        Some(floored(self.sleep_banner(&slept, cx)))
    }

    /// 它的运行环境不在了（插件停用、没装）：接不回去，写缺什么、怎么办。
    fn runner_gone(&mut self, cx: &mut Context<Self>) -> Option<runner::Gone> {
        let id = self.board_id()?;
        let board = cx.try_global::<crate::term_board::BoardHandle>()?.0.clone();
        let picked = (board.read(cx).start_of(&id))
            .and_then(|start| start.runner.clone())
            .filter(|picked| !picked.runner.is_empty())?;
        if self.lacks.is_none() {
            let app = fr_ui::presets::app(cx)?;
            let lacks = cx.new(|_| Lacks::new(app));
            let watch = cx.observe(&lacks, |_, _, cx| cx.notify());
            self.lacks = Some((lacks, watch));
        }
        let (lacks, _) = self.lacks.as_ref()?;
        runner::gone(&lacks.clone(), &id.machine, Some(&picked), cx)
    }

    /// 横幅：休眠着（「继续」）、恢复中、没接上（「查看输出」「重试」）。
    fn sleep_banner(&mut self, slept: &TermSlept, cx: &mut Context<Self>) -> AnyElement {
        let gone = match slept.waking {
            true => None,
            false => self.runner_gone(cx),
        };
        let (lost, mend) = match gone {
            Some(gone) => (gone.text, gone.mend),
            None => (String::new(), None),
        };
        let theme = cx.theme();
        let (fg, warning) = (theme.foreground, theme.warning);
        let icon = |name: IconName| Icon::new(name).size(px(14.));
        let first = |text: &str| text.lines().next().unwrap_or_default().to_string();
        match (slept.waking, slept.failed.clone()) {
            (true, _) => {
                // 恢复中敲的字：就绪后交给程序，按了回车的就绪后发送
                let typed = first(&slept.typed);
                let detail = match (typed.is_empty(), slept.enter) {
                    (true, _) => String::new(),
                    (false, true) => tf!("· 就绪后发送：{text}", text = typed),
                    (false, false) => tf!("· 就绪后交给程序：{text}", text = typed),
                };
                let sticks = fr_ui::marks::sticks(16.);
                ui::banner("asleep-detail", sticks, tr("正在恢复…"), detail, cx).into_any_element()
            }
            (false, Some(why)) => {
                let open = self.asleep_output;
                let alert = icon(IconName::TriangleAlert).text_color(warning);
                let detail = tf!("· {why}", why = first(&why));
                let banner = ui::banner("asleep-detail", alert, tr("恢复失败"), detail, cx)
                    .child(
                        Button::new("asleep-output")
                            .small()
                            .ghost()
                            .label(match open {
                                true => tr("收起"),
                                false => tr("查看输出"),
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.asleep_output = !this.asleep_output;
                                cx.notify();
                            })),
                    )
                    .children(mend)
                    .child(
                        Button::new("asleep-retry")
                            .small()
                            .primary()
                            .disabled(!lost.is_empty())
                            .when(!lost.is_empty(), |button| button.tooltip(lost.clone()))
                            .label(tr("重试"))
                            .on_click(cx.listener(|this, _, _, cx| this.wake(true, cx))),
                    );
                v_flex()
                    .flex_none()
                    .child(banner)
                    .when(open, |el| {
                        el.child(
                            div()
                                .id("asleep-why")
                                .mx(px(12.))
                                .mb(px(8.))
                                .px(px(14.))
                                .py(px(8.))
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .rounded(px(12.))
                                .sheet_face(cx)
                                .font_family(fr_ui::fonts::mono())
                                .text_size(ui::text_px(12.5))
                                .text_color(fg)
                                .whitespace_normal()
                                .child(why),
                        )
                    })
                    .into_any_element()
            }
            (false, None) => {
                let when = self.both_when(when_text(slept.at), slept.at as i64, cx);
                let detail = match (slept.reason, slept.freed) {
                    (SleepReason::Restart, _) => tf!("· {when} 重启时结束", when),
                    (_, Some(bytes)) => tf!(
                        "· {when} 休眠 · 释放 {size}",
                        when,
                        size = fr_core::files::human_size(bytes)
                    ),
                    (_, None) => tf!("· {when} 休眠", when),
                };
                let detail = match lost.is_empty() {
                    true => detail,
                    false => format!("· {lost} {detail}"),
                };
                let tip = match lost.is_empty() {
                    true => tr("恢复会话").to_string(),
                    false => lost.clone(),
                };
                ui::banner(
                    "asleep-detail",
                    icon(IconName::Moon),
                    tr("已休眠"),
                    detail,
                    cx,
                )
                .children(mend)
                .child(
                    Button::new("asleep-continue")
                        .small()
                        .primary()
                        .label(tr("继续"))
                        .disabled(!lost.is_empty())
                        .tooltip(tip)
                        .on_click(cx.listener(|this, _, _, cx| this.wake(false, cx))),
                )
                .into_any_element()
            }
        }
    }
}

/// 会话页画在画面的框外面的横幅（见 [`TerminalView::banner_outside`]）；没休眠是 None。
pub fn banner(view: &Entity<TerminalView>, cx: &mut App) -> Option<AnyElement> {
    view.update(cx, |view, cx| {
        let slept = view.slept(cx)?;
        let banner = view.sleep_banner(&slept, cx);
        Some(below(banner))
    })
}

/// 继续归档的对话、新开的会话还没接上时的横幅，和休眠恢复中的一样。
pub fn waking_banner(cx: &App) -> AnyElement {
    rising_banner(tr("正在恢复…"), cx)
}

/// 同上，写 `text`。
pub fn rising_banner(text: &'static str, cx: &App) -> AnyElement {
    let sticks = fr_ui::marks::sticks(16.);
    below(ui::banner("asleep-detail", sticks, text, "", cx))
}

/// 横幅排在画面下面，和对话页的输入框一样宽。
fn below(banner: impl IntoElement) -> AnyElement {
    let column = div().w_full().max_w(px(760.)).child(floored(banner));
    let row = h_flex().flex_none().justify_center().px(px(12.)).pt(px(4.));
    row.child(column).into_any_element()
}

/// 右下角的提示让到横幅上面，不盖住「继续」「重试」。
fn floored(banner: impl IntoElement) -> AnyElement {
    let floor = fr_ui::plugin_work::floor();
    let cell = div().relative().flex_none().child(floor).child(banner);
    cell.into_any_element()
}

impl TerminalView {
    /// `text` 是 `secs` 那一刻按我的时区写的；开它的主机的钟不一样时附上。
    pub(super) fn both_when(&self, text: String, secs: i64, cx: &App) -> String {
        let machine = self.machine.as_deref().unwrap_or_default();
        fr_ui::clock::of(machine, cx).within(text, secs)
    }
}

/// 休眠的时刻写成「12-10 15:23」（和归档的横幅一样）。
fn when_text(secs: u64) -> String {
    fr_ui::clock::at(secs as i64)
        .map(|at| at.format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
