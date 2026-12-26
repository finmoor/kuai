//! 列表加详情的几页（合并请求、工作树、子仓库）：画法是各页共用的 [`fr_ui::lay`]，这里是仓库的状态怎么写。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::*;

pub(super) use fr_ui::lay::*;

use super::history::format_time;
use super::subs::Summary;

/// 在哪个分支：分离的写提交。
pub(super) fn branch_of(branch: Option<&str>, head: Option<&str>) -> String {
    match (branch, head) {
        (Some(branch), _) => branch.to_string(),
        (None, Some(head)) => {
            tf!("分离的 HEAD（{head}）", head = &head[..head.len().min(8)])
        }
        (None, None) => tr("暂无提交").to_string(),
    }
}

/// 和上游差几个：「↑2 ↓1」「已同步」「无上游」。
fn sync(s: &Summary) -> String {
    let far = |arrow: &str, n: u64| (n > 0).then(|| format!("{arrow}{n}"));
    let parts: Vec<String> = [far("↑", s.ahead as u64), far("↓", s.behind as u64)]
        .into_iter()
        .flatten()
        .collect();
    match (parts.is_empty(), s.upstream) {
        (false, _) => parts.join(" "),
        (true, true) => tr("已同步").to_string(),
        (true, false) => tr("无上游").to_string(),
    }
}

/// 工作树、子仓库一行右边的两格：几个改动、和上游差几个。
pub(super) fn state_cells(summary: Option<&Summary>, look: Look) -> Vec<Div> {
    let Some(s) = summary else {
        return Vec::new();
    };
    if s.error.is_some() {
        return vec![cell(look).text_color(look.danger).child(tr("读取失败"))];
    }
    let changes = (s.changes > 0).then(|| cell(look).child(tf!("{n} 个改动", n = s.changes)));
    let sync = cell(look).min_w(px(50.)).justify_end().child(sync(s));
    changes.into_iter().chain([sync]).collect()
}

/// 详情里的几行：改动、同步、最近提交。
pub(super) fn state_facts(
    summary: Option<&Summary>,
    look: Look,
) -> Vec<(&'static str, AnyElement)> {
    let Some(s) = summary else {
        let reading = div().text_color(look.muted).child(tr("正在读取…"));
        return vec![(tr("改动"), reading.into_any_element())];
    };
    if let Some(error) = &s.error {
        let error = div().text_color(look.danger).child(error.clone());
        return vec![(tr("改动"), error.into_any_element())];
    }
    let changes = match s.changes {
        0 => tr("无").to_string(),
        n => n.to_string(),
    };
    let mut rows = vec![
        (tr("改动"), changes.into_any_element()),
        (tr("同步"), sync(s).into_any_element()),
    ];
    if s.time != 0 {
        let last = v_flex().child(s.subject.clone()).child(
            div()
                .text_size(ui::text_px(12.))
                .text_color(look.muted)
                .child(format_time(s.time)),
        );
        rows.push((tr("最近提交"), last.into_any_element()));
    }
    rows
}
