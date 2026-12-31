//! 看改动时，不能按行比的文件（Excel、数据库、Word……）两版各转一次预览再比（`fs.preview.diff`）：表格比
//! 格子，文字比行。认这种文件的插件不用另外做什么。比较在 kuaid 里，这里是给各端的形状。

use serde::{Deserialize, Serialize};

use crate::preview::{Format, Preview, column_name, widest};
use crate::repo::End;
use crate::tf;

/// 参数是 [`Ask`]，回 [`Compared`]。没有插件能转这种文件时报 `unsupported`，和 `fs.preview` 一样。
pub const METHOD: &str = "fs.preview.diff";

/// 比哪两版：两端的意思同 `repo.diff`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// 仓库的根，或仓库里的一个目录
    pub repo: String,
    /// 在 `repo` 里的路径
    pub path: String,
    /// 改名前的路径
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub old_path: String,
    /// 不给：`to` 是提交时是它的第一个父提交，是暂存区时是 HEAD，是工作区时是暂存区
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<End>,
    pub to: End,
    /// 两端都是提交时，从共同祖先比起
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge_base: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compared {
    pub old: Version,
    pub new: Version,
    /// 给了的内容没有差别：只改了样式、图片，或两版一样。这时没有 `sheets`、`patch`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same: bool,
    /// `same` 时怎么写：显示的没有差别，文件本身却不一样的（换了公式、样式，改在没给全的那部分）。空的是真的一样
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    /// 只有一版能看（新增、删除的文件，另一版转不了）：那一版原样，照看文件的画法画
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Preview>,
    /// 两版都是表格的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<SheetDiff>,
    /// 别的比文字：一份补丁（[`crate::patch::parse`] 读得了），行号是转出来的文字里的，不能拿去暂存
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patch: String,
}

/// 一版怎样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    #[serde(default)]
    pub state: State,
    /// 转不了的原因，给人看的一句
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default)]
    pub format: Format,
    /// 由谁转的：`插件/编号`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// 内容太多，没给全：没给的那一段没有比
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// 没给全的写在状态条上的（[`Preview::note`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// 转成了
    #[default]
    Shown,
    /// 这一版里没有这个文件
    Missing,
    /// 转不了，原因在 `why`
    Failed,
}

/// 一张表、一行怎样。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    #[default]
    Same,
    Changed,
    Added,
    Removed,
}

impl Change {
    fn is_same(&self) -> bool {
        *self == Change::Same
    }
}

/// 一张表的两版合在一起。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetDiff {
    #[serde(default)]
    pub name: String,
    /// 改名前叫什么；没改名的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub was: String,
    /// 整张新增、删除的，各行不再一行行标
    #[serde(default, skip_serializing_if = "Change::is_same")]
    pub state: Change,
    /// 头一行是列名：不算进行数
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head: bool,
    /// 各列在两版里是第几列；照新版的顺序，删掉的列留在原来的位置
    #[serde(default)]
    pub cols: Vec<Place>,
    #[serde(default)]
    pub rows: Vec<RowDiff>,
    /// 改了几格（新增、删除的行和列里的不算），新增、删除了几行、几列
    #[serde(default)]
    pub cells: u32,
    #[serde(default)]
    pub rows_added: u32,
    #[serde(default)]
    pub rows_removed: u32,
    #[serde(default)]
    pub cols_added: u32,
    #[serde(default)]
    pub cols_removed: u32,
    /// 两版后面没给的行数、右边没给的列数：没有比
    #[serde(default, skip_serializing_if = "Rest::is_none")]
    pub rest: Rest,
}

/// 在两版里各是第几（从 1 起）；那一版没有的不写。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowDiff {
    /// `changed`：两版都有的列里有格子改了
    #[serde(default, skip_serializing_if = "Change::is_same")]
    pub state: Change,
    /// 行号
    #[serde(flatten)]
    pub at: Place,
    /// 和 [`SheetDiff::cols`] 一格对一格；末尾空的不写
    pub cells: Vec<Cell>,
}

/// 一格：没改的是字，改了的是 `[旧, 新]`。新增的列里是 `["", 新]`，删掉的列里是 `[旧, ""]`；新增、
/// 删除的行里都只有字。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    Same(String),
    Changed(String, String),
}

impl Default for Cell {
    fn default() -> Self {
        Cell::Same(String::new())
    }
}

impl Cell {
    /// 旧值、新值；没改的两样都是那个字。
    pub fn both(&self) -> (&str, &str) {
        match self {
            Cell::Same(text) => (text, text),
            Cell::Changed(old, new) => (old, new),
        }
    }
}

/// 一列怎么画：列号，照它量列宽的字。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffColumn {
    /// 在两版里各是哪一列（A、B……）；那一版没有的是空的
    pub old: String,
    pub new: String,
    #[serde(default, skip_serializing_if = "Change::is_same")]
    pub state: Change,
    /// 两版各画一边时，最宽的那格
    pub widest: String,
    /// 合在一起画时，旧值、新值写在一格里最宽的那格；没有改了的格子时是空的
    pub pair: (String, String),
}

/// 「仅改动」时要画的一段，[`SheetDiff::rows`] 里从第几行到第几行（不含）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Band {
    pub from: usize,
    pub to: usize,
    /// 没有改动，折成一行
    pub fold: bool,
}

/// 「仅改动」时改了的行上下各留几行
pub const AROUND: usize = 1;

/// 没给的有多少。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rest {
    #[serde(default)]
    pub old_rows: u32,
    #[serde(default)]
    pub new_rows: u32,
    #[serde(default)]
    pub old_cols: u32,
    #[serde(default)]
    pub new_cols: u32,
}

impl Rest {
    pub fn is_none(&self) -> bool {
        *self == Rest::default()
    }
}

impl DiffColumn {
    /// 合在一起画时写的列号：新版里的；删掉的列是旧版里的。
    pub fn name(&self) -> &str {
        match self.new.is_empty() {
            true => &self.old,
            false => &self.new,
        }
    }
}

impl SheetDiff {
    /// 整张新增、删除的：只有一版，没有哪一处改动可走。
    pub fn is_whole(&self) -> bool {
        matches!(self.state, Change::Added | Change::Removed)
    }

    /// 各列的列号，和照它量列宽的字。
    pub fn columns(&self) -> Vec<DiffColumn> {
        let cell = |row: &RowDiff, col: usize| row.cells.get(col).cloned().unwrap_or_default();
        (self.cols.iter().enumerate())
            .map(|(col, place)| {
                let cells: Vec<Cell> = self.rows.iter().map(|row| cell(row, col)).collect();
                let sides = cells.iter().flat_map(|cell| {
                    let (old, new) = cell.both();
                    [old, new]
                });
                let pairs = (cells.iter()).filter_map(|cell| match cell {
                    Cell::Changed(old, new) if !old.is_empty() && !new.is_empty() => {
                        Some((old, new))
                    }
                    _ => None,
                });
                let long = pairs.max_by_key(|(old, new)| old.len() + new.len());
                let name = |at: Option<u32>| {
                    at.map_or_else(String::new, |at| column_name(at.max(1) as usize - 1))
                };
                DiffColumn {
                    old: name(place.old),
                    new: name(place.new),
                    state: match (place.old, place.new) {
                        _ if self.is_whole() => Change::Same,
                        (None, _) => Change::Added,
                        (_, None) => Change::Removed,
                        _ => Change::Same,
                    },
                    widest: widest(sides),
                    pair: long.map_or_else(Default::default, |(old, new)| {
                        (widest([old.as_str()]), widest([new.as_str()]))
                    }),
                }
            })
            .collect()
    }

    /// 「仅改动」时画哪几段：改了的行和上下各 `around` 行，中间折起来；列名那一行总在。只有一行的不折。
    pub fn bands(&self, around: usize) -> Vec<Band> {
        let touched = |row: &RowDiff| {
            row.state != Change::Same
                || (row.cells.iter()).any(|cell| {
                    let (old, new) = cell.both();
                    old != new
                })
        };
        let mut keep = vec![false; self.rows.len()];
        for (at, row) in self.rows.iter().enumerate() {
            let around = match touched(row) {
                true => around,
                // 列名没改的，下面那行不用陪着
                false if at == 0 && self.head => 0,
                false => continue,
            };
            let to = (at + around + 1).min(self.rows.len());
            keep[at.saturating_sub(around)..to].fill(true);
        }
        let mut bands: Vec<Band> = Vec::new();
        let mut at = 0;
        while at < keep.len() {
            let to = (at..keep.len())
                .find(|&i| keep[i] != keep[at])
                .unwrap_or(keep.len());
            let fold = !keep[at] && to - at > 1;
            match bands.last_mut() {
                Some(last) if !fold && !last.fold => last.to = to,
                _ => bands.push(Band { from: at, to, fold }),
            }
            at = to;
        }
        bands
    }

    /// 两版后面、右边没给的，写成一句；都给全了是空的。
    pub fn note(&self) -> String {
        let Rest {
            old_rows,
            new_rows,
            old_cols,
            new_cols,
        } = self.rest;
        let mut parts = Vec::new();
        if old_rows.max(new_rows) > 0 {
            parts.push(tf!("后面 {n} 行未比较", n = old_rows.max(new_rows)));
        }
        if old_cols.max(new_cols) > 0 {
            parts.push(tf!("右侧 {n} 列未比较", n = old_cols.max(new_cols)));
        }
        parts.join(" · ")
    }

    /// 改了几处（标签上的数）：一格、一整行、一整列各算一处。
    pub fn count(&self) -> u32 {
        self.cells + self.rows_added + self.rows_removed + self.cols_added + self.cols_removed
    }

    /// 改了多少写成一句；没有改动的是空的。
    pub fn summary(&self) -> String {
        let parts = [
            (
                !self.was.is_empty() as u32,
                tf!("原名「{name}」", name = self.was),
            ),
            (self.cells, tf!("修改 {n} 格", n = self.cells)),
            (self.rows_added, tf!("新增 {n} 行", n = self.rows_added)),
            (self.rows_removed, tf!("删除 {n} 行", n = self.rows_removed)),
            (self.cols_added, tf!("新增 {n} 列", n = self.cols_added)),
            (self.cols_removed, tf!("删除 {n} 列", n = self.cols_removed)),
        ];
        (parts.into_iter())
            .filter(|(n, _)| *n > 0)
            .map(|(_, said)| said)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// 每一处改动在 `rows`、`cols` 里的位置（从 0 起），一行一行往下，「下一处改动」照它走。整行的没有
    /// 列；整列的算在头一行，排在最前面。整张新增、删除的没有。
    pub fn spots(&self) -> Vec<(usize, Option<usize>)> {
        if self.is_whole() {
            return Vec::new();
        }
        let one_sided = |col: usize| {
            (self.cols.get(col)).is_none_or(|place| place.old.is_none() || place.new.is_none())
        };
        let mut spots: Vec<(usize, Option<usize>)> = (0..self.cols.len())
            .filter(|&col| one_sided(col))
            .map(|col| (0, Some(col)))
            .collect();
        for (at, row) in self.rows.iter().enumerate() {
            match row.state {
                Change::Same => {}
                Change::Added | Change::Removed => spots.push((at, None)),
                Change::Changed => spots.extend(
                    (row.cells.iter().enumerate())
                        .filter(|(col, cell)| matches!(cell, Cell::Changed(..)) && !one_sided(*col))
                        .map(|(col, _)| (at, Some(col))),
                ),
            }
        }
        spots
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 写成的样子和数() {
        let _lang = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let sheet: SheetDiff = serde_json::from_value(json!({
            "name": "价格", "state": "changed", "head": true,
            "cols": [{"old": 1, "new": 1}, {"old": 2, "new": 2}, {"new": 3}],
            "rows": [
                {"old": 1, "new": 1, "cells": ["编号", "单价", ["", "库存"]]},
                {"state": "changed", "old": 2, "new": 2, "cells": ["P-1", ["128", "149"], ["", "5"]]},
                {"state": "removed", "old": 3, "cells": ["P-2", "19"]},
            ],
            "cells": 1, "rows_removed": 1, "cols_added": 1,
        }))
        .unwrap();
        assert_eq!(sheet.summary(), "修改 1 格 · 删除 1 行 · 新增 1 列");
        assert_eq!(sheet.count(), 3);
        let renamed = SheetDiff {
            was: "旧价格".into(),
            state: Change::Changed,
            ..SheetDiff::default()
        };
        assert_eq!(
            (renamed.summary().as_str(), renamed.count()),
            ("原名「旧价格」", 0)
        );
        assert_eq!(sheet.spots(), [(0, Some(2)), (1, Some(1)), (2, None)]);
        let row = serde_json::to_value(&sheet.rows[1]).unwrap();
        assert_eq!(
            row,
            json!({"state": "changed", "old": 2, "new": 2, "cells": ["P-1", ["128", "149"], ["", "5"]]})
        );
    }

    #[test]
    fn 列号和量列宽的字() {
        let sheet: SheetDiff = serde_json::from_value(json!({
            "name": "价格", "state": "changed", "head": true,
            "cols": [{"old": 1, "new": 1}, {"old": 2}, {"old": 3, "new": 2}, {"new": 3}],
            "rows": [
                {"old": 1, "new": 1, "cells": ["编号", ["备注", ""], "单价", ["", "库存"]]},
                {"state": "changed", "old": 2, "new": 2, "cells": ["P-1", "", ["128", "1490"]]},
                {"old": 3, "new": 3, "cells": ["P-2"]},
            ],
        }))
        .unwrap();
        let columns = sheet.columns();
        let names: Vec<_> = (columns.iter())
            .map(|one| (one.name(), one.state))
            .collect();
        assert_eq!(
            names,
            [
                ("A", Change::Same),
                ("B", Change::Removed),
                ("B", Change::Same),
                ("C", Change::Added)
            ]
        );
        assert_eq!(columns[0].widest, "编号");
        assert_eq!(columns[2].pair, ("128".into(), "1490".into()));
        // 只有一边有字的不用留两份的宽
        assert_eq!(columns[3].pair, Default::default());
        assert_eq!(columns[3].widest, "库存");
    }

    #[test]
    fn 仅改动时折起没改的行() {
        let rows = |marks: &str| -> Vec<serde_json::Value> {
            (marks.chars().enumerate())
                .map(|(at, mark)| match mark {
                    '+' => json!({"state": "added", "new": at + 1, "cells": ["新"]}),
                    '*' => json!({"state": "changed", "old": at + 1, "new": at + 1, "cells": [["甲", "乙"]]}),
                    // 新增的列里有字
                    '|' => json!({"old": at + 1, "new": at + 1, "cells": ["甲", ["", "5"]]}),
                    _ => json!({"old": at + 1, "new": at + 1, "cells": ["甲"]}),
                })
                .collect()
        };
        let bands = |marks: &str, head: bool| -> String {
            let sheet: SheetDiff =
                serde_json::from_value(json!({"head": head, "rows": rows(marks)})).unwrap();
            (sheet.bands(AROUND).iter())
                .map(|band| match band.fold {
                    true => format!("({}-{})", band.from, band.to),
                    false => format!("{}-{}", band.from, band.to),
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        // 列名那一行总在；改了的上下各留一行
        assert_eq!(bands("......*......", true), "0-1 (1-5) 5-8 (8-13)");
        assert_eq!(bands("......*......", false), "(0-5) 5-8 (8-13)");
        // 中间只隔着一行的不折
        assert_eq!(bands("*...+", false), "0-5");
        assert_eq!(bands("*....+", false), "0-2 (2-4) 4-6");
        assert_eq!(bands("....|", true), "0-1 (1-3) 3-5");
        assert_eq!(bands("....", true), "0-1 (1-4)");
        assert_eq!(bands("", true), "");
    }

    #[test]
    fn 没比的写成一句() {
        let _lang = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let mut sheet = SheetDiff::default();
        assert_eq!(sheet.note(), "");
        sheet.rest = Rest {
            old_rows: 10,
            new_rows: 12,
            old_cols: 0,
            new_cols: 3,
        };
        assert_eq!(sheet.note(), "后面 12 行未比较 · 右侧 3 列未比较");
    }
}
