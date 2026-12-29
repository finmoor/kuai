//! 工作表里和画法无关的算法（网页的 `sheetMath.ts` 同一套）：各行各列在哪、哪些格子被合并的盖住、选中哪一块、
//! 复制成什么。

use std::ops::Range;

use fr_core::preview::Merge;

/// 一格：第几行、第几列，都从 0 起。
pub(super) type At = (usize, usize);

/// 各行（列）从哪开始，最后一个是总长。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Edges(Vec<f64>);

impl Edges {
    pub(super) fn new(sizes: impl IntoIterator<Item = f64>) -> Self {
        let mut end = 0.;
        let mut edges = vec![0.];
        edges.extend(sizes.into_iter().map(|size| {
            end += size;
            end
        }));
        Self(edges)
    }

    pub(super) fn count(&self) -> usize {
        self.0.len().saturating_sub(1)
    }

    pub(super) fn total(&self) -> f64 {
        self.0.last().copied().unwrap_or(0.)
    }

    /// 第 `at` 个从哪开始；过了头的是总长。
    pub(super) fn start(&self, at: usize) -> f64 {
        self.0.get(at).copied().unwrap_or_else(|| self.total())
    }

    pub(super) fn size(&self, at: usize) -> f64 {
        self.start(at + 1) - self.start(at)
    }

    /// 隐藏的（没有长度）。
    pub(super) fn hidden(&self, at: usize) -> bool {
        self.size(at) <= 0.
    }

    /// `pos` 落在第几个；隐藏的不会是它，过了头的是最后一个。
    pub(super) fn at(&self, pos: f64) -> usize {
        let mut at = self.0[..self.count()]
            .partition_point(|edge| *edge <= pos)
            .saturating_sub(1);
        while at > 0 && self.hidden(at) {
            at -= 1;
        }
        at
    }

    /// `from..to` 这一段里看得见哪几个。
    pub(super) fn span(&self, from: f64, to: f64) -> Range<usize> {
        match self.count() == 0 || to <= from {
            true => 0..0,
            false => self.at(from)..(self.at(to) + 1).min(self.count()),
        }
    }

    /// 从 `from` 往前（`by` 为负）、往后走 `by` 个，跳过隐藏的，到头为止。
    pub(super) fn step(&self, from: usize, by: isize) -> usize {
        let last = self.count().saturating_sub(1);
        let to = from.saturating_add_signed(by).min(last);
        let seen = |at: &usize| !self.hidden(*at);
        let (ahead, back) = match by.signum() {
            1 => ((to..=last).find(seen), (from..=to).rev().find(seen)),
            -1 => ((0..=to).rev().find(seen), (to..=from).find(seen)),
            _ => return to,
        };
        ahead.or(back).unwrap_or(from)
    }
}

/// 一块格子，两头都算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) top: usize,
    pub(super) left: usize,
    pub(super) bottom: usize,
    pub(super) right: usize,
}

impl Block {
    fn of(merge: &Merge) -> Self {
        let (top, left) = (merge.row as usize, merge.col as usize);
        Self {
            top,
            left,
            bottom: top + merge.rows.max(1) as usize - 1,
            right: left + merge.cols.max(1) as usize - 1,
        }
    }

    pub(super) fn crosses(&self, other: &Block) -> bool {
        self.top <= other.bottom
            && self.bottom >= other.top
            && self.left <= other.right
            && self.right >= other.left
    }

    pub(super) fn contains(&self, (row, col): At) -> bool {
        (self.top..=self.bottom).contains(&row) && (self.left..=self.right).contains(&col)
    }

    /// 从 `from` 拖到 `to` 选中的一块：碰到合并的格子就整块算进来。
    pub(super) fn between(from: At, to: At, merges: &[Merge]) -> Self {
        let mut out = Self {
            top: from.0.min(to.0),
            left: from.1.min(to.1),
            bottom: from.0.max(to.0),
            right: from.1.max(to.1),
        };
        loop {
            let before = out;
            for one in merges.iter().map(Block::of) {
                if out.crosses(&one) {
                    out = Self {
                        top: out.top.min(one.top),
                        left: out.left.min(one.left),
                        bottom: out.bottom.max(one.bottom),
                        right: out.right.max(one.right),
                    };
                }
            }
            if out == before {
                return out;
            }
        }
    }
}

/// 每一格归哪一块合并的格子。没有合并的不占地方。
#[derive(Default)]
pub(super) struct Owners {
    cols: usize,
    /// 第几块加一，0 是没合并
    of: Vec<u32>,
    blocks: Vec<Block>,
}

impl Owners {
    pub(super) fn new((rows, cols): (usize, usize), merges: &[Merge]) -> Self {
        if merges.is_empty() {
            return Self::default();
        }
        let mut of = vec![0; rows * cols];
        let blocks: Vec<Block> = (merges.iter().map(Block::of))
            .map(|one| Block {
                bottom: one.bottom.min(rows.saturating_sub(1)),
                right: one.right.min(cols.saturating_sub(1)),
                ..one
            })
            .collect();
        for (at, one) in blocks.iter().enumerate() {
            for row in one.top..=one.bottom {
                if let Some(cells) = of.get_mut(row * cols + one.left..=row * cols + one.right) {
                    cells.fill(at as u32 + 1);
                }
            }
        }
        Self { cols, of, blocks }
    }

    pub(super) fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// 这一格在哪一块合并的格子里。
    pub(super) fn of(&self, (row, col): At) -> Option<Block> {
        let at = *self.of.get(row * self.cols + col)?;
        self.blocks.get((at as usize).checked_sub(1)?).copied()
    }

    /// 这一格（或它所在的合并的那一块）。
    pub(super) fn whole(&self, at: At) -> Block {
        self.of(at).unwrap_or(Block {
            top: at.0,
            left: at.1,
            bottom: at.0,
            right: at.1,
        })
    }
}

/// 复制出去的：一格的就是它的字；几格的用制表符、换行分开，格子里有这些的加引号（表格程序都这样认）。
pub(super) fn copied<'a>(
    rows: impl Iterator<Item = usize>,
    cols: &[usize],
    text: impl Fn(At) -> &'a str,
) -> String {
    let quoted = |text: &str| match text.contains(['\t', '\r', '\n', '"']) {
        true => format!("\"{}\"", text.replace('"', "\"\"")),
        false => text.to_string(),
    };
    let lines: Vec<String> = rows
        .map(|row| {
            let cells: Vec<String> = cols.iter().map(|col| quoted(text((row, *col)))).collect();
            cells.join("\t")
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{Block, Edges, Merge, Owners, copied};

    fn merge(row: u32, col: u32, rows: u32, cols: u32) -> Merge {
        Merge {
            row,
            col,
            rows,
            cols,
        }
    }

    #[test]
    fn 位置和格子互相找_隐藏的跳过() {
        let edges = Edges::new([10., 0., 20., 0., 0., 5.]);
        assert_eq!((edges.count(), edges.total()), (6, 35.));
        let found = [0., 9.9, 10., 29., 30., 34., 99., -5.].map(|pos| edges.at(pos));
        assert_eq!(found, [0, 0, 2, 2, 5, 5, 5, 0]);
        assert_eq!(edges.span(5., 12.), 0..3);
        assert_eq!(edges.span(30., 30.), 0..0);
        assert_eq!(edges.step(0, 1), 2);
        assert_eq!(edges.step(5, -1), 2);
        assert_eq!((edges.step(5, 3), edges.step(0, -1)), (5, 0));
        // 末尾都藏着的：停在原处
        let tail = Edges::new([10., 0.]);
        assert_eq!((tail.step(0, 1), tail.at(10.)), (0, 0));
        let tail = Edges::new([10., 10., 0., 0.]);
        assert_eq!(tail.step(0, 9), 1, "一大步也停在看得见的上");
        assert_eq!(Edges::new([]).span(0., 9.), 0..0);
    }

    #[test]
    fn 选中一块_碰到合并的整块算进来() {
        let merges = [merge(1, 1, 2, 2), merge(2, 3, 3, 1)];
        let block = |top, left, bottom, right| Block {
            top,
            left,
            bottom,
            right,
        };
        assert_eq!(Block::between((0, 0), (0, 2), &merges), block(0, 0, 0, 2));
        // 碰到头一块，长大以后又碰到第二块
        assert_eq!(Block::between((3, 3), (2, 2), &merges), block(1, 1, 4, 3));
        let owners = Owners::new((5, 4), &merges);
        assert_eq!(owners.of((2, 2)), Some(block(1, 1, 2, 2)));
        assert_eq!(owners.of((0, 0)), None);
        assert_eq!(owners.whole((0, 3)), block(0, 3, 0, 3));
        // 写到表外面的截到表里
        let wild = Owners::new((2, 2), &[merge(1, 1, 9, 9)]);
        assert_eq!(wild.of((1, 1)), Some(block(1, 1, 1, 1)));
    }

    #[test]
    fn 复制成制表符分隔的() {
        let cells = [["a", "b\tc"], ["1", "say \"hi\""]];
        let text = |(row, col): (usize, usize)| cells[row][col];
        assert_eq!(
            copied(0..2, &[0, 1], text),
            "a\t\"b\tc\"\n1\t\"say \"\"hi\"\"\""
        );
        assert_eq!(copied(1..2, &[0], text), "1");
    }
}
