//! 操作失败的通知，各页共用：标题写哪件事没做成，正文一句原因，下面一个小块放原文（太长只留末尾，
//! 块里可以滚动），「复制全部」把标题加完整的原文放进剪贴板。通知不会自己消失。Git 页的报错先用
//! 中文说认得出的原因，见 fr-git 的 `ops.rs`。

use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 原文最多放几行；完整的内容点「复制全部」拿。
const SHOWN_LINES: usize = 30;
/// 原文那一块最高这么高，再多就在块里滚动：通知不能把下面的东西都盖住。
const DETAIL_HEIGHT: f32 = 96.;
/// 一行原因超过这么多字就只放进原文块，正文截短
const SHORT: usize = 120;

/// 点了打开输出的按钮（Git 页的「查看输出」）。
pub type OpenOutput = Rc<dyn Fn(&mut Window, &mut App)>;

/// `title`（「重命名失败」）没做成，原因是 `err`：短的一行直接写在正文里，长的、好几行的正文写第一行，
/// 下面放原文。都带「复制全部」。
pub fn failed(title: impl Into<SharedString>, err: &str) -> Notification {
    note(Some(title.into()), err)
}

/// 已经写成「重命名失败：原因」的一句（各处 `tf!("…失败：{err}")` 的）：冒号前面当标题、后面当原因
/// （见 [`failed`]）；没有冒号的整句当原因。
pub fn from_text(text: &str) -> Notification {
    let (title, err) = split_title(text);
    note(title.map(|title| title.to_string().into()), err)
}

/// 「标题：原因」拆成两段；第一行里没有冒号的不拆。
fn split_title(text: &str) -> (Option<&str>, &str) {
    let split = text.split_once('：').or_else(|| text.split_once(": "));
    match split {
        Some((title, err)) if !title.trim().is_empty() && !title.contains('\n') => {
            (Some(title.trim()), err)
        }
        _ => (None, text),
    }
}

fn note(title: Option<SharedString>, err: &str) -> Notification {
    let err = err.trim();
    let first = err.lines().next().unwrap_or_default();
    let long = err.lines().nth(1).is_some() || first.chars().count() > SHORT;
    let hint: SharedString = match long {
        true if first.chars().count() > SHORT => {
            let cut: String = first.chars().take(SHORT).collect();
            format!("{cut}…").into()
        }
        _ => first.to_string().into(),
    };
    let mut note = Notification::error(hint).autohide(false);
    if let Some(title) = &title {
        note = note.title(title.clone());
    }
    let title = title.unwrap_or_default();
    with_detail_and(note, &title, long.then_some(err), err, None)
}

/// 给通知加上原文块（`shown`，None 是不放块）和「复制全部」（复制标题加 `full`）；给了 `open` 时
/// 旁边多一个「查看输出」，点了收起这条通知。
pub fn with_detail_and(
    note: Notification,
    title: &str,
    shown: Option<&str>,
    full: &str,
    open: Option<OpenOutput>,
) -> Notification {
    let shown = shown.map(|text| SharedString::from(tail(text, SHOWN_LINES)));
    let full = match title.is_empty() {
        true => full.to_string(),
        false => format!("{title}\n{full}"),
    };
    note.content(move |_, _, cx| {
        let theme = cx.theme();
        let full = full.clone();
        let me = cx.entity().downgrade();
        let open = open.clone();
        v_flex()
            .mt_2()
            .gap_2()
            .children(shown.clone().map(|shown| {
                div()
                    .id("error-detail")
                    .max_h(px(DETAIL_HEIGHT))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(shown)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("copy-error")
                            .secondary()
                            .xsmall()
                            .label(tr("复制全部"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(full.clone()));
                            }),
                    )
                    .when_some(open, |row, open| {
                        row.child(
                            Button::new("view-output")
                                .secondary()
                                .xsmall()
                                .label(tr("查看输出"))
                                .on_click(move |_, window, cx| {
                                    open(window, cx);
                                    me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                }),
                        )
                    }),
            )
            .into_any_element()
    })
}

/// 最后 `n` 行；前面有省略时在开头注明省了多少行。
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= n {
        return lines.join("\n");
    }
    tf!(
        "…（省略前 {n} 行）\n{n2}",
        n = lines.len() - n,
        n2 = lines[lines.len() - n..].join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::split_title;

    #[test]
    fn 失败的一句拆成标题和原因() {
        assert_eq!(
            split_title("重命名失败：权限不足"),
            (Some("重命名失败"), "权限不足")
        );
        assert_eq!(
            split_title("Rename failed: access denied: C:\\x"),
            (Some("Rename failed"), "access denied: C:\\x")
        );
        assert_eq!(
            split_title("终端未连接，无法上传"),
            (None, "终端未连接，无法上传")
        );
        assert_eq!(
            split_title("第一行\n第二行：x"),
            (None, "第一行\n第二行：x")
        );
    }
}
