//! 两版表格比一比：先对上工作表，再对上列，最后对上行，一格一格比。中间插进、删掉一行一列时，后面的
//! 照样对得上。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::time::{Duration, Instant};

use fr_core::preview::{Preview, Sheet};
use fr_core::preview_diff::{Cell, Change, Place, Rest, RowDiff, SheetDiff};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

/// 一段对不上的行两两比，最多比这么多格；再多的先照编号那一列分开
const PAIR_MAX: usize = 8_000_000;
/// 找相同的行最多用这么久，到了时间剩下的算改了
const BUDGET: Duration = Duration::from_secs(2);
/// 像到这个程度才算同一行、同一列（改了名的）、同一张表（改了名的）
const ALIKE: f32 = 0.5;
/// 认得出编号的，编号一样就宽一些
const ALIKE_KEYED: f32 = 0.34;

/// 两边对上的各是第几个（从 0 起），只有一边的另一边是 None。
pub(super) type Pair = (Option<usize>, Option<usize>);

pub fn compare(old: &Preview, new: &Preview) -> Vec<SheetDiff> {
    let pairs = tables(&old.sheets, &new.sheets);
    (pairs.into_iter())
        .filter_map(|pair| match pair {
            (Some(a), Some(b)) => Some(both(&old.sheets[a], &new.sheets[b])),
            // 另一版没给全的，不知道是不是真的没有
            (Some(_), None) if new.more_sheets > 0 => None,
            (None, Some(_)) if old.more_sheets > 0 => None,
            (Some(a), None) => Some(whole(&old.sheets[a], Change::Removed)),
            (None, Some(b)) => Some(whole(&new.sheets[b], Change::Added)),
            (None, None) => None,
        })
        .collect()
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn cell(sheet: &Sheet, row: usize, col: usize) -> &str {
    sheet.rows[row].get(col).map_or("", String::as_str)
}

fn count(n: usize) -> u32 {
    n.min(u32::MAX as usize) as u32
}

/// 整张新增、删除的。
fn whole(sheet: &Sheet, state: Change) -> SheetDiff {
    let place = |at: usize| match state {
        Change::Removed => Place {
            old: Some(count(at + 1)),
            new: None,
        },
        _ => Place {
            old: None,
            new: Some(count(at + 1)),
        },
    };
    let rest = match state {
        Change::Removed => Rest {
            old_rows: sheet.more,
            old_cols: sheet.more_cols,
            ..Rest::default()
        },
        _ => Rest {
            new_rows: sheet.more,
            new_cols: sheet.more_cols,
            ..Rest::default()
        },
    };
    SheetDiff {
        name: sheet.name.clone(),
        state,
        head: sheet.head,
        cols: (0..sheet.width()).map(place).collect(),
        rows: (sheet.rows.iter().enumerate())
            .map(|(at, row)| RowDiff {
                state: Change::Same,
                at: place(at),
                cells: row.iter().cloned().map(Cell::Same).collect(),
            })
            .collect(),
        rest,
        ..SheetDiff::default()
    }
}

// ---------- 对上 ----------

/// 依次对上两列东西：`alike` 是第几个和第几个有多像，0 是不能对上。总的最像的那种对法；中间没对上的，旧的
/// 在前、新的在后。
fn align(n: usize, m: usize, alike: impl Fn(usize, usize) -> f32) -> Vec<Pair> {
    #[derive(Clone, Copy)]
    enum Step {
        Both,
        Old,
        New,
    }
    let width = m + 1;
    let mut best = vec![0f32; width];
    let mut steps = vec![Step::New; (n + 1) * width];
    for i in 1..=n {
        // 左上那一格
        let mut corner = best[0];
        steps[i * width] = Step::Old;
        for j in 1..=m {
            let up = best[j];
            let (mut top, mut step) = match best[j - 1] >= up {
                true => (best[j - 1], Step::New),
                false => (up, Step::Old),
            };
            let score = alike(i - 1, j - 1);
            if score > 0.0 && corner + score >= top {
                (top, step) = (corner + score, Step::Both);
            }
            corner = up;
            best[j] = top;
            steps[i * width + j] = step;
        }
    }
    let (mut i, mut j) = (n, m);
    let mut pairs = Vec::with_capacity(n.max(m));
    while i > 0 || j > 0 {
        match steps[i * width + j] {
            Step::Both if i > 0 && j > 0 => {
                (i, j) = (i - 1, j - 1);
                pairs.push((Some(i), Some(j)));
            }
            Step::Old if i > 0 => {
                i -= 1;
                pairs.push((Some(i), None));
            }
            _ if j > 0 => {
                j -= 1;
                pairs.push((None, Some(j)));
            }
            _ => {
                i -= 1;
                pairs.push((Some(i), None));
            }
        }
    }
    pairs.reverse();
    old_first(&mut pairs);
    pairs
}

/// 两边都有的之间：旧的在前，新的在后。
fn old_first(pairs: &mut [Pair]) {
    for part in pairs.split_mut(|pair| matches!(pair, (Some(_), Some(_)))) {
        part.sort_by_key(|pair| pair.0.is_none());
    }
}

/// 照新版的顺序排，只有旧版有的放回它原来前面那一个的后面。`to[i]` 是旧的第几个对上新的哪一个。
fn merge(to: &[Option<usize>], new: usize) -> Vec<Pair> {
    let mut from = vec![None; new];
    // 排在新的第几个后面（0 是最前面）的只有旧版有的
    let mut lost: Vec<Vec<usize>> = vec![Vec::new(); new + 1];
    let mut after = 0;
    for (i, at) in to.iter().enumerate() {
        match at {
            Some(j) => {
                from[*j] = Some(i);
                after = j + 1;
            }
            None => lost[after].push(i),
        }
    }
    let gone = |list: &[usize]| list.iter().map(|&i| (Some(i), None)).collect::<Vec<Pair>>();
    let mut pairs = gone(&lost[0]);
    for (j, i) in from.into_iter().enumerate() {
        pairs.push((i, Some(j)));
        pairs.extend(gone(&lost[j + 1]));
    }
    pairs
}

/// 名字一样的对上：同名的几个依次对。空的名字不算（`blank` 时算）。
fn by_name<'a>(
    old: impl Iterator<Item = &'a str>,
    new: impl Iterator<Item = &'a str>,
    blank: bool,
) -> Vec<Option<usize>> {
    let mut named: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, name) in new
        .enumerate()
        .filter(|(_, name)| blank || !name.is_empty())
    {
        named.entry(name).or_default().push(j);
    }
    named.values_mut().for_each(|list| list.reverse());
    old.map(|name| named.get_mut(name).and_then(Vec::pop))
        .collect()
}

/// 工作表：同名的，再是改了名、内容大半一样的。
fn tables(old: &[Sheet], new: &[Sheet]) -> Vec<Pair> {
    let mut to = by_name(
        old.iter().map(|sheet| sheet.name.as_str()),
        new.iter().map(|sheet| sheet.name.as_str()),
        true,
    );
    let mut free: Vec<usize> = (0..new.len()).filter(|j| !to.contains(&Some(*j))).collect();
    let rows = |sheet: &Sheet| -> Vec<u64> {
        let mut rows: Vec<u64> = sheet
            .rows
            .iter()
            .map(|row| hash(&row.join("\u{1f}")))
            .collect();
        rows.sort_unstable();
        rows
    };
    // 都只有一张的不用看像不像
    let only = old.len() == 1 && new.len() == 1;
    for (i, sheet) in old.iter().enumerate() {
        if to[i].is_some() {
            continue;
        }
        let mine = rows(sheet);
        let same = |j: usize| only || shared(&mine, &rows(&new[j])) >= ALIKE;
        if let Some(at) = free.iter().position(|&j| same(j)) {
            to[i] = Some(free.remove(at));
        }
    }
    merge(&to, new.len())
}

/// 两份排好的里有多少是一样的，0～1。
fn shared(a: &[u64], b: &[u64]) -> f32 {
    let (mut i, mut j, mut same) = (0, 0, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => (i, j, same) = (i + 1, j + 1, same + 1),
        }
    }
    match a.len() + b.len() {
        0 => 0.0,
        total => 2.0 * same as f32 / total as f32,
    }
}

/// 列：有列名的照列名对（换了位置也认得），剩下的内容大半一样是改了名；没有列名的照内容依次对。
fn columns(old: &Sheet, new: &Sheet, head: bool) -> Vec<Pair> {
    let (n, m) = (old.width(), new.width());
    let values = |sheet: &Sheet, col: usize| -> Vec<u64> {
        let mut values: Vec<u64> = (head as usize..sheet.rows.len())
            .map(|row| cell(sheet, row, col))
            .filter(|cell| !cell.is_empty())
            .map(hash)
            .collect();
        values.sort_unstable();
        values
    };
    if !head {
        let olds: Vec<Vec<u64>> = (0..n).map(|col| values(old, col)).collect();
        let news: Vec<Vec<u64>> = (0..m).map(|col| values(new, col)).collect();
        // 一样多、各自像各自的，不用找
        if n == m
            && (0..n).all(|col| olds[col] == news[col] || shared(&olds[col], &news[col]) >= ALIKE)
        {
            return (0..n).map(|col| (Some(col), Some(col))).collect();
        }
        // 都不像的也依次对上：一列里的字全改了还是那一列
        return align(n, m, |i, j| shared(&olds[i], &news[j]) + 0.01);
    }
    let names = |sheet: &Sheet, width: usize| -> Vec<String> {
        (0..width)
            .map(|col| cell(sheet, 0, col).trim().to_string())
            .collect()
    };
    let (olds, news) = (names(old, n), names(new, m));
    let mut to = by_name(
        olds.iter().map(String::as_str),
        news.iter().map(String::as_str),
        false,
    );
    let left: Vec<usize> = (0..n).filter(|&i| to[i].is_none()).collect();
    let free: Vec<usize> = (0..m).filter(|j| !to.contains(&Some(*j))).collect();
    let (lefts, frees): (Vec<_>, Vec<_>) = (
        left.iter().map(|&i| values(old, i)).collect(),
        free.iter().map(|&j| values(new, j)).collect(),
    );
    let renamed = align(left.len(), free.len(), |i, j| {
        match shared(&lefts[i], &frees[j]) {
            score if score >= ALIKE => score,
            _ => 0.0,
        }
    });
    for pair in renamed {
        if let (Some(i), Some(j)) = pair {
            to[left[i]] = Some(free[j]);
        }
    }
    merge(&to, m)
}

// ---------- 行 ----------

/// 两张表只看对上了的列，每格一个数。
struct Grid {
    /// 对上了几列
    width: usize,
    old: Vec<Vec<u64>>,
    new: Vec<Vec<u64>>,
    /// 哪一列是编号（两版里都几乎不重复的头一列），每个编号在两版里各出现几次
    key: Option<(usize, HashMap<u64, (u32, u32)>)>,
    /// 空格子
    blank: u64,
}

impl Grid {
    fn new(old: &Sheet, new: &Sheet, cols: &[(usize, usize)]) -> Grid {
        let side = |sheet: &Sheet, pick: fn(&(usize, usize)) -> usize| -> Vec<Vec<u64>> {
            (0..sheet.rows.len())
                .map(|row| {
                    (cols.iter())
                        .map(|col| hash(cell(sheet, row, pick(col))))
                        .collect()
                })
                .collect()
        };
        let (olds, news) = (side(old, |col| col.0), side(new, |col| col.1));
        let blank = hash("");
        let key = (0..cols.len()).find_map(|col| {
            let mut seen: HashMap<u64, (u32, u32)> = HashMap::new();
            olds.iter()
                .for_each(|row| seen.entry(row[col]).or_default().0 += 1);
            news.iter()
                .for_each(|row| seen.entry(row[col]).or_default().1 += 1);
            seen.remove(&blank);
            let distinct = |pick: fn(&(u32, u32)) -> u32, total: usize| {
                let once = seen.values().filter(|both| pick(both) == 1).count();
                once > 0 && once * 10 >= total * 9
            };
            (distinct(|both| both.0, olds.len()) && distinct(|both| both.1, news.len()))
                .then_some((col, seen))
        });
        Grid {
            width: cols.len(),
            old: olds,
            new: news,
            key: key.filter(|_| cols.len() > 1),
            blank,
        }
    }

    /// 这个值是一个编号：两版里都只有一行是它。
    fn keyed(&self, i: usize, j: usize) -> bool {
        let Some((col, seen)) = &self.key else {
            return false;
        };
        let value = self.old[i][*col];
        value == self.new[j][*col] && seen.get(&value) == Some(&(1, 1))
    }

    /// 旧的第 `i` 行和新的第 `j` 行像不像同一行，不像的是 0。
    fn alike(&self, i: usize, j: usize) -> f32 {
        let (mut total, mut same) = (0u32, 0u32);
        for (a, b) in self.old[i].iter().zip(&self.new[j]) {
            if *a != self.blank || *b != self.blank {
                total += 1;
                same += (a == b) as u32;
            }
        }
        let keyed = self.keyed(i, j);
        let (score, enough) = match (&self.key, keyed) {
            // 编号一样的再加两格的分
            (Some(_), true) => ((same + 2) as f32 / (total + 2) as f32, ALIKE_KEYED),
            (Some(_), false) => (same as f32 / (total + 2) as f32, ALIKE_KEYED),
            (None, _) => (same as f32 / total.max(1) as f32, ALIKE),
        };
        match score >= enough {
            true => score,
            false => 0.0,
        }
    }

    /// 对上全部的行。
    fn rows(&self, skip: usize) -> Vec<Pair> {
        let mut out: Vec<Pair> = (0..skip).map(|row| (Some(row), Some(row))).collect();
        let sum = |row: &Vec<u64>| {
            let mut hasher = DefaultHasher::new();
            row.hash(&mut hasher);
            hasher.finish()
        };
        let olds: Vec<u64> = self.old[skip..].iter().map(sum).collect();
        let news: Vec<u64> = self.new[skip..].iter().map(sum).collect();
        let end = Instant::now() + BUDGET;
        let ops = capture_diff_slices_deadline(Algorithm::Patience, &olds, &news, Some(end));
        // 连着的几段不一样的合在一起对
        let (mut gap_old, mut gap_new) = (Vec::new(), Vec::new());
        for op in ops {
            match op {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    self.gap(&mut gap_old, &mut gap_new, true, &mut out);
                    out.extend(
                        (0..len)
                            .map(|at| (Some(skip + old_index + at), Some(skip + new_index + at))),
                    );
                }
                _ => {
                    gap_old.extend(op.old_range().map(|at| skip + at));
                    gap_new.extend(op.new_range().map(|at| skip + at));
                }
            }
        }
        self.gap(&mut gap_old, &mut gap_new, true, &mut out);
        out
    }

    /// 一段不一样的：哪几行是改了的，哪几行是新增、删除的。
    fn gap(&self, old: &mut Vec<usize>, new: &mut Vec<usize>, split: bool, out: &mut Vec<Pair>) {
        let (old, new) = (std::mem::take(old), std::mem::take(new));
        let start = out.len();
        if old.is_empty() || new.is_empty() {
            out.extend(old.into_iter().map(|i| (Some(i), None)));
            out.extend(new.into_iter().map(|j| (None, Some(j))));
            return;
        }
        // 只有一列的没有别的格子可以看：一样多就依次是改了的
        if self.width <= 1 {
            let pair = old.len() == new.len() && self.width == 1;
            match pair {
                true => out.extend(old.into_iter().zip(new).map(|(i, j)| (Some(i), Some(j)))),
                false => {
                    out.extend(old.into_iter().map(|i| (Some(i), None)));
                    out.extend(new.into_iter().map(|j| (None, Some(j))));
                }
            }
            return;
        }
        if old
            .len()
            .saturating_mul(new.len())
            .saturating_mul(self.width)
            <= PAIR_MAX
        {
            let found = align(old.len(), new.len(), |i, j| self.alike(old[i], new[j]));
            out.extend((found.into_iter()).map(|(i, j)| (i.map(|i| old[i]), j.map(|j| new[j]))));
            return;
        }
        // 太多了：编号一样的先对上，中间的再各自对
        if let Some((col, _)) = self.key.as_ref().filter(|_| split) {
            let keys = |side: &[Vec<u64>], rows: &[usize]| -> Vec<u64> {
                rows.iter().map(|&row| side[row][*col]).collect()
            };
            let (olds, news) = (keys(&self.old, &old), keys(&self.new, &new));
            let end = Instant::now() + BUDGET;
            let ops = capture_diff_slices_deadline(Algorithm::Patience, &olds, &news, Some(end));
            let (mut gap_old, mut gap_new) = (Vec::new(), Vec::new());
            for op in ops {
                if let DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } = op
                {
                    self.gap(&mut gap_old, &mut gap_new, false, out);
                    out.extend(
                        (0..len).map(|at| (Some(old[old_index + at]), Some(new[new_index + at]))),
                    );
                } else {
                    gap_old.extend(op.old_range().map(|at| old[at]));
                    gap_new.extend(op.new_range().map(|at| new[at]));
                }
            }
            self.gap(&mut gap_old, &mut gap_new, false, out);
            return;
        }
        // 还是太多：照位置一个个看
        let longest = old.len().max(new.len());
        for at in 0..longest {
            match (old.get(at), new.get(at)) {
                (Some(&i), Some(&j)) if self.alike(i, j) > 0.0 => out.push((Some(i), Some(j))),
                (i, j) => {
                    out.extend(i.map(|&i| (Some(i), None)));
                    out.extend(j.map(|&j| (None, Some(j))));
                }
            }
        }
        old_first(&mut out[start..]);
    }
}

/// 末尾只有一边有的：照前面错开的行数算，它在另一边该在没给的那一段里的，不知道是不是真的没有，不算。
/// `shown` 是两边各给了几个，`cut` 是后面还有没有没给的。回去掉了几个旧的、几个新的。
pub(super) fn unsure(
    pairs: &mut Vec<Pair>,
    shown: (usize, usize),
    cut: (bool, bool),
) -> (u32, u32) {
    // 最后一对对上的后面，两边各从第几个起
    let (old, new) = (pairs.iter().rev())
        .find_map(|pair| Some((pair.0? + 1, pair.1? + 1)))
        .unwrap_or((0, 0));
    let mut gone = (0, 0);
    pairs.retain(|pair| match *pair {
        (Some(i), None) if cut.1 && i >= old && i - old + new >= shown.1 => {
            gone.0 += 1;
            false
        }
        (None, Some(j)) if cut.0 && j >= new && j - new + old >= shown.0 => {
            gone.1 += 1;
            false
        }
        _ => true,
    });
    gone
}

fn both(old: &Sheet, new: &Sheet) -> SheetDiff {
    let head = old.head && new.head && !old.rows.is_empty() && !new.rows.is_empty();
    let mut cols = columns(old, new, head);
    let cut = (old.more_cols > 0, new.more_cols > 0);
    let hidden_cols = unsure(&mut cols, (old.width(), new.width()), cut);
    let matched: Vec<(usize, usize)> = (cols.iter())
        .filter_map(|(a, b)| Some(((*a)?, (*b)?)))
        .collect();
    let mut rows = Grid::new(old, new, &matched).rows(head as usize);
    let cut = (old.more > 0, new.more > 0);
    let hidden_rows = unsure(&mut rows, (old.rows.len(), new.rows.len()), cut);

    let mut diff = SheetDiff {
        name: new.name.clone(),
        was: match old.name == new.name {
            true => String::new(),
            false => old.name.clone(),
        },
        head,
        rest: Rest {
            old_rows: old.more + hidden_rows.0,
            new_rows: new.more + hidden_rows.1,
            old_cols: old.more_cols + hidden_cols.0,
            new_cols: new.more_cols + hidden_cols.1,
        },
        ..SheetDiff::default()
    };
    for (a, b) in &rows {
        let state = match (a, b) {
            (Some(_), None) => Change::Removed,
            (None, _) => Change::Added,
            _ => Change::Same,
        };
        let mut row = RowDiff {
            state,
            at: place((*a, *b)),
            cells: Vec::with_capacity(cols.len()),
        };
        for (c, d) in &cols {
            let was = a.zip(*c).map(|(row, col)| cell(old, row, col));
            let now = b.zip(*d).map(|(row, col)| cell(new, row, col));
            row.cells
                .push(match (state, was.unwrap_or(""), now.unwrap_or("")) {
                    (Change::Removed, was, _) => Cell::Same(was.to_string()),
                    (Change::Added, _, now) => Cell::Same(now.to_string()),
                    (_, was, now) if was == now => Cell::Same(now.to_string()),
                    (_, was, now) => {
                        if c.is_some() && d.is_some() {
                            diff.cells += 1;
                            row.state = Change::Changed;
                        }
                        Cell::Changed(was.to_string(), now.to_string())
                    }
                });
        }
        while row
            .cells
            .last()
            .is_some_and(|cell| *cell == Cell::default())
        {
            row.cells.pop();
        }
        match row.state {
            Change::Added => diff.rows_added += 1,
            Change::Removed => diff.rows_removed += 1,
            _ => {}
        }
        diff.rows.push(row);
    }
    diff.cols_added = count(cols.iter().filter(|pair| pair.0.is_none()).count());
    diff.cols_removed = count(cols.iter().filter(|pair| pair.1.is_none()).count());
    diff.cols = cols.into_iter().map(place).collect();
    if diff.count() > 0 || !diff.was.is_empty() {
        diff.state = Change::Changed;
    }
    diff
}

fn place((old, new): Pair) -> Place {
    Place {
        old: old.map(|at| count(at + 1)),
        new: new.map(|at| count(at + 1)),
    }
}

#[cfg(test)]
#[path = "sheets_tests.rs"]
mod tests;
