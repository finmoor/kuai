//! 「查看改动」里插件能预览的文件（表格、Word……）：主机把两版各转一次预览再比（`fs.preview.diff`），这里排成
//! 手机的样子：表格逐行列出改了的（不画整张网格），转成文字的照普通改动画。

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::preview::{Format, Refusal, Sheet, column_name};
use fr_core::preview_diff::{Ask, Cell, Change, Compared, RowDiff, SheetDiff, State, Version};
use fr_core::repo::End;
use fr_core::textfile::{self, Class};
use fr_core::tf;

use crate::app::{Core, CoreError};
use crate::changes::{FileDiff, lines_of};
use crate::files::{PreviewView, SheetView, preview_view, sheet_view};
use crate::ssh::runtime;

/// 整行、整列新增、删除的，最多列这么多格
const CELLS_SHOWN: usize = 12;

/// 改动有两面：普通的改动，两版预览的对比。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiffFace {
    /// 后缀：切过的那一面照它记
    pub extension: String,
    /// 由谁转的：换了一个要重新比
    pub by: String,
    /// 没切过时先看预览
    pub first: bool,
    /// 多半是表格：切换的两个字照它写，比出来以后照 [`PreviewDiffView::grid`]
    pub grid: bool,
}

/// 两版预览的对比。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct PreviewDiffView {
    /// 比的是表格
    pub grid: bool,
    /// 顶上写的一句：新增的表格、旧版转不了的原因……
    pub said: String,
    /// `said` 是出错：红字，能重试
    pub bad: bool,
    /// 没给全的说明
    pub note: String,
    /// 没有别的可看：写的一句（没有差别）
    pub empty: String,
    pub sheets: Vec<SheetChanges>,
    /// 转成文字比的
    pub lines: Option<FileDiff>,
    /// 只有一版能看的：那一版
    pub only: Option<PreviewView>,
}

/// 一张工作表改了哪些。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SheetChanges {
    pub name: String,
    /// 标签上名字后面写的：改了几处，或「新增」「已删除」；没有改动是空的
    pub mark: String,
    /// 改了多少写成一句
    pub summary: String,
    /// 没比的说明（后面几行、右侧几列）
    pub note: String,
    pub rows: Vec<RowChange>,
    /// 整张新增、删除的：那一版的表
    pub whole: Option<SheetView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeTone {
    Changed,
    Added,
    Removed,
}

/// 改了的一行（或整列）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RowChange {
    /// 认得出是哪一行的：头两格有字的
    pub title: String,
    /// 右边写的：「第 5 行」「新增」「已删除」「新增的列」……
    pub mark: String,
    pub tone: ChangeTone,
    /// 整行、整列新增、删除的：别的格子
    pub text: String,
    pub cells: Vec<CellChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CellChange {
    /// 列名；表格没有列名的写列号
    pub column: String,
    pub old: String,
    pub new: String,
}

/// 一行里有字的格子，`skip` 是另外写了的列。
fn filled(row: &RowDiff, old: bool, skip: impl Fn(usize) -> bool) -> Vec<String> {
    (row.cells.iter().enumerate())
        .filter(|(col, _)| !skip(*col))
        .map(|(_, cell)| match (cell.both(), old) {
            ((was, _), true) => was.trim(),
            ((_, now), false) => now.trim(),
        })
        .filter(|text| !text.is_empty())
        .map(fr_core::preview::one_line)
        .collect()
}

/// 几格写成一句，多的不写。
fn joined(cells: &[String]) -> String {
    let mut text = cells[..cells.len().min(CELLS_SHOWN)].join(" · ");
    if cells.len() > CELLS_SHOWN {
        text.push_str(" …");
    }
    text
}

fn sheet_changes(sheet: SheetDiff) -> SheetChanges {
    let mark = match (sheet.state, sheet.count()) {
        (Change::Added, _) => tr("新增").to_string(),
        (Change::Removed, _) => tr("已删除").to_string(),
        (_, 0) => String::new(),
        (_, n) => n.to_string(),
    };
    let (summary, note) = (sheet.summary(), sheet.note());
    let mut rows = Vec::new();
    let mut whole = None;
    if sheet.is_whole() {
        whole = Some(sheet_view(one_side(&sheet)));
    } else {
        rows = changes_of(&sheet);
    }
    SheetChanges {
        name: sheet.name,
        mark,
        summary,
        note,
        rows,
        whole,
    }
}

/// 整张新增、删除的：它有的那一版。
fn one_side(sheet: &SheetDiff) -> Sheet {
    let rows = (sheet.rows.iter())
        .map(|row| {
            (row.cells.iter())
                .map(|cell| match (cell.both(), sheet.state) {
                    ((old, _), Change::Removed) => old.to_string(),
                    ((_, new), _) => new.to_string(),
                })
                .collect()
        })
        .collect();
    let rest = sheet.rest;
    Sheet {
        name: sheet.name.clone(),
        rows,
        head: sheet.head,
        more: rest.old_rows.max(rest.new_rows),
        more_cols: rest.old_cols.max(rest.new_cols),
        look: None,
    }
}

/// 一张表里的改动：整列新增、删除的在前，再一行一行往下。
fn changes_of(sheet: &SheetDiff) -> Vec<RowChange> {
    let head = sheet.rows.first().filter(|_| sheet.head);
    // 列名照新版的，新版没有的照旧版的；没有列名的写列号
    let column = |col: usize| {
        let (old, new) = (head.and_then(|row| row.cells.get(col)))
            .map(Cell::both)
            .unwrap_or_default();
        let name = match new.trim() {
            "" => old.trim(),
            new => new,
        };
        let place = sheet.cols.get(col).copied().unwrap_or_default();
        match (name, place.new.or(place.old)) {
            ("", Some(at)) => column_name(at.max(1) as usize - 1),
            (name, _) => fr_core::preview::one_line(name),
        }
    };
    let state = |col: usize| match sheet.cols.get(col) {
        Some(place) if place.old.is_none() => Change::Added,
        Some(place) if place.new.is_none() => Change::Removed,
        _ => Change::Same,
    };
    let mut out = Vec::new();
    for (at, removed, mark) in (0..sheet.cols.len()).filter_map(|col| match state(col) {
        Change::Added => Some((col, false, tr("新增的列"))),
        Change::Removed => Some((col, true, tr("删除的列"))),
        _ => None,
    }) {
        // 列名写在标题里了
        let cells: Vec<String> = (sheet.rows.iter().skip(sheet.head as usize))
            .filter_map(|row| row.cells.get(at))
            .map(|cell| match (cell.both(), removed) {
                ((old, _), true) => old.trim(),
                ((_, new), false) => new.trim(),
            })
            .filter(|text| !text.is_empty())
            .map(fr_core::preview::one_line)
            .collect();
        out.push(RowChange {
            title: column(at),
            mark: mark.to_string(),
            tone: match removed {
                true => ChangeTone::Removed,
                false => ChangeTone::Added,
            },
            text: joined(&cells),
            cells: Vec::new(),
        });
    }
    for row in &sheet.rows {
        let (tone, mark) = match row.state {
            Change::Same => continue,
            Change::Added => (ChangeTone::Added, tr("新增").to_string()),
            Change::Removed => (ChangeTone::Removed, tr("已删除").to_string()),
            Change::Changed => {
                let n = row.at.new.or(row.at.old).unwrap_or_default();
                (ChangeTone::Changed, tf!("第 {n} 行", n))
            }
        };
        let removed = tone == ChangeTone::Removed;
        // 整列新增、删除的上面写了
        let told = |col: usize| tone == ChangeTone::Changed && state(col) != Change::Same;
        let known = filled(row, removed, told);
        let (title, rest) = known.split_at(known.len().min(2));
        let cells = match tone {
            ChangeTone::Changed => (row.cells.iter().enumerate())
                .filter(|(col, _)| !told(*col))
                .filter_map(|(col, cell)| match cell {
                    Cell::Changed(old, new) => Some(CellChange {
                        column: column(col),
                        old: old.clone(),
                        new: new.clone(),
                    }),
                    Cell::Same(_) => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        out.push(RowChange {
            title: title.join("  "),
            mark,
            tone,
            text: match tone {
                ChangeTone::Changed => String::new(),
                _ => joined(rest),
            },
            cells,
        });
    }
    out
}

/// 几句去掉空的、重复的写成一句。
fn said(parts: [&str; 2]) -> String {
    match parts {
        [a, b] if a == b || b.is_empty() => a.to_string(),
        ["", b] => b.to_string(),
        [a, b] => format!("{a} · {b}"),
    }
}

fn view_of(done: Compared) -> PreviewDiffView {
    let Compared {
        old,
        new,
        same,
        said: unseen,
        only,
        sheets,
        patch,
    } = done;
    let shown = |version: &Version| version.state == State::Shown;
    let grid = match shown(&new) {
        true => new.format == Format::Sheets,
        false => shown(&old) && old.format == Format::Sheets,
    };
    let mut view = PreviewDiffView {
        grid,
        note: said([&old.note, &new.note]),
        ..Default::default()
    };
    if same {
        view.empty = match (unseen.is_empty(), grid) {
            (false, _) => unseen,
            (true, true) => tr("单元格内容无变化").to_string(),
            (true, false) => tr("文字内容无变化").to_string(),
        };
    } else if !sheets.is_empty() {
        view.sheets = sheets.into_iter().map(sheet_changes).collect();
    } else if let Some(only) = only {
        view.bad = old.state == State::Failed || new.state == State::Failed;
        view.said = match (old.state, new.state, grid) {
            (State::Failed, ..) => tf!("旧版无法转换：{why}", why = old.why),
            (_, State::Failed, _) => tf!("新版无法转换：{why}", why = new.why),
            (_, State::Missing, true) => tr("已删除的表格").to_string(),
            (_, State::Missing, false) => tr("已删除的文件").to_string(),
            (.., true) => tr("新增的表格").to_string(),
            (.., false) => tr("新增的文件").to_string(),
        };
        view.note = String::new();
        view.only = Some(preview_view(only));
    } else if !patch.is_empty() {
        view.lines = Some(lines_of(patch.as_bytes()));
    } else {
        view.bad = true;
        let reason = said([&old.why, &new.why]);
        view.said = tf!("无法预览此文件：{reason}", reason);
    }
    view
}

#[uniffi::export]
impl Core {
    /// 这个改动的文件能不能看两版预览的对比：有插件能预览（改了名的，旧名字也算），又不是手机上能看的图片。
    pub fn diff_face(
        &self,
        host: String,
        path: String,
        old_path: Option<String>,
    ) -> Option<DiffFace> {
        if matches!(textfile::classify(&path), Class::Image(_)) {
            return None;
        }
        self.inner.read_board(&host, |board| {
            let by = (std::iter::once(&path).chain(&old_path))
                .map(|path| fr_core::offers::opened_by(board.machine(), path))
                .find(|by| by.kind == "preview")?;
            Some(DiffFace {
                first: !matches!(by.extension.as_str(), "md" | "markdown" | "mdx"),
                grid: matches!(
                    by.extension.as_str(),
                    "csv" | "tsv" | "xlsx" | "xls" | "ods"
                ),
                extension: by.extension,
                by: by.key,
            })
        })?
    }

    /// 一个文件两版预览的对比，两版同 [`Core::file_diff`]。没有插件能转了是 None。要等一会儿：在后台线程上调。
    pub fn preview_diff(
        &self,
        host: String,
        dir: String,
        path: String,
        old_path: Option<String>,
        untracked: bool,
    ) -> Result<Option<PreviewDiffView>, CoreError> {
        let channel = Channel::Remote(self.live(&host)?);
        let done = runtime().block_on(async {
            // 改动的路径从仓库根算起
            let root = (channel.repo_locate(&dir).await.ok()).and_then(|found| found.root);
            let ask = Ask {
                repo: root.unwrap_or(dir),
                path,
                old_path: old_path.unwrap_or_default(),
                from: Some(match untracked {
                    true => End::Empty,
                    false => End::Commit("HEAD".into()),
                }),
                to: End::Worktree,
                merge_base: false,
            };
            channel.fs_preview_diff(&ask).await
        });
        match done {
            Ok(done) => Ok(Some(view_of(done))),
            Err(err) => match Refusal::of(&err) {
                Refusal::None => Ok(None),
                Refusal::Why(reason) => Ok(Some(PreviewDiffView {
                    bad: true,
                    said: tf!("无法预览此文件：{reason}", reason),
                    ..Default::default()
                })),
                Refusal::Failed(_) => Err(err.into()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn compared(data: serde_json::Value) -> PreviewDiffView {
        view_of(serde_json::from_value(data).unwrap())
    }

    #[test]
    fn 表格逐行列出改动() {
        let _lang = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let view = compared(json!({
            "old": {"format": "sheets"}, "new": {"format": "sheets"},
            "sheets": [{
                "name": "价格", "state": "changed", "head": true, "cells": 2,
                "rows_added": 1, "rows_removed": 1, "cols_added": 1,
                "cols": [{"old": 1, "new": 1}, {"old": 2, "new": 2}, {"new": 3}, {"old": 3, "new": 4}],
                "rows": [
                    {"old": 1, "new": 1, "cells": ["编号", "名称", ["", "库存"], "单价"]},
                    {"old": 2, "new": 2, "cells": ["P-1", "螺丝", ["", "5"], "3"]},
                    {"state": "changed", "old": 3, "new": 3, "cells": ["P-2", ["垫片", "垫圈"], ["", ""], ["1", "2"]]},
                    {"state": "removed", "old": 4, "cells": ["P-3", "螺母", "", "9"]},
                    {"state": "added", "new": 4, "cells": ["P-4", "", "8", "7"]}
                ]
            }, {
                "name": "说明", "cols": [{"old": 1, "new": 1}], "rows": [{"old": 1, "new": 1, "cells": ["字"]}]
            }]
        }));
        assert!(view.grid && view.empty.is_empty() && !view.bad);
        let sheet = &view.sheets[0];
        assert_eq!(sheet.mark, "5");
        assert_eq!(
            sheet.summary,
            "修改 2 格 · 新增 1 行 · 删除 1 行 · 新增 1 列"
        );
        let rows: Vec<(&str, &str, &str)> = (sheet.rows.iter())
            .map(|row| (row.title.as_str(), row.mark.as_str(), row.text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("库存", "新增的列", "5 · 8"),
                ("P-2  垫圈", "第 3 行", ""),
                ("P-3  螺母", "已删除", "9"),
                ("P-4  8", "新增", "7"),
            ]
        );
        let cell = |column: &str, old: &str, new: &str| CellChange {
            column: column.into(),
            old: old.into(),
            new: new.into(),
        };
        assert_eq!(
            sheet.rows[1].cells,
            [cell("名称", "垫片", "垫圈"), cell("单价", "1", "2")]
        );
        assert!(view.sheets[1].mark.is_empty() && view.sheets[1].rows.is_empty());
    }

    #[test]
    fn 没有列名的写列号() {
        let sheet: SheetDiff = serde_json::from_value(json!({
            "state": "changed", "cells": 1,
            "cols": [{"old": 1, "new": 1}, {"old": 2, "new": 2}],
            "rows": [{"state": "changed", "old": 7, "new": 9, "cells": ["", ["1", "2"]]}]
        }))
        .unwrap();
        let rows = changes_of(&sheet);
        assert_eq!(rows[0].cells[0].column, "B");
        assert_eq!(rows[0].title, "2");
    }

    #[test]
    fn 只有一版和转不了的() {
        let _lang = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let table = json!({"format": "sheets", "sheets": [{"name": "一", "rows": [["a"]]}]});
        let added = compared(json!({
            "old": {"state": "missing"}, "new": {"format": "sheets"}, "only": table
        }));
        assert_eq!(added.said, "新增的表格");
        assert!(added.grid && !added.bad && added.only.is_some());
        let broken = compared(json!({
            "old": {"state": "failed", "why": "文件已损坏"}, "new": {"format": "sheets"}, "only": table
        }));
        assert_eq!(broken.said, "旧版无法转换：文件已损坏");
        assert!(broken.bad && broken.only.is_some());
        let both = compared(json!({
            "old": {"state": "failed", "why": "文件已损坏"}, "new": {"state": "failed", "why": "文件已损坏"}
        }));
        assert_eq!(both.said, "无法预览此文件：文件已损坏");
        let same = compared(json!({"old": {}, "new": {}, "same": true}));
        assert_eq!(same.empty, "文字内容无变化");
        let text = compared(json!({
            "old": {"format": "markdown"}, "new": {"format": "markdown"},
            "patch": "--- a/a\n+++ b/a\n@@ -1 +1 @@\n-旧\n+新\n"
        }));
        assert_eq!(text.lines.unwrap().lines.len(), 3);
        // 整张删除的给旧版的那张
        let gone: SheetDiff = serde_json::from_value(json!({
            "name": "旧表", "state": "removed", "cols": [{"old": 1}],
            "rows": [{"state": "removed", "old": 1, "cells": [["甲", ""]]}], "rest": {"old_rows": 3}
        }))
        .unwrap();
        let gone = sheet_changes(gone);
        assert_eq!(gone.mark, "已删除");
        let whole = gone.whole.unwrap();
        assert_eq!(whole.rows, [["甲"]]);
        assert_eq!(whole.tail, "后面 3 行未显示");
    }
}
