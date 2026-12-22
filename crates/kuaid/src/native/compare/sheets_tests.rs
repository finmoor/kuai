use super::*;

fn sheet(head: bool, rows: &[&[&str]]) -> Sheet {
    Sheet {
        rows: (rows.iter())
            .map(|row| row.iter().map(|cell| cell.to_string()).collect())
            .collect(),
        head,
        ..Sheet::default()
    }
}

/// 写成一行行看：`=`、`~`、`+`、`-`，后面是各格，改了的是 `旧>新`。
fn show(diff: &SheetDiff) -> Vec<String> {
    let mark = |state| match state {
        Change::Same => '=',
        Change::Changed => '~',
        Change::Added => '+',
        Change::Removed => '-',
    };
    (diff.rows.iter())
        .map(|row| {
            let cells: Vec<String> = (row.cells.iter())
                .map(|cell| match cell {
                    Cell::Same(text) => text.clone(),
                    Cell::Changed(old, new) => format!("{old}>{new}"),
                })
                .collect();
            format!("{}{}", mark(row.state), cells.join("|"))
        })
        .collect()
}

fn numbers(diff: &SheetDiff) -> [u32; 5] {
    [
        diff.cells,
        diff.rows_added,
        diff.rows_removed,
        diff.cols_added,
        diff.cols_removed,
    ]
}

#[test]
fn 改了的格_插进和删掉的行() {
    let old = sheet(
        true,
        &[
            &["编号", "商品", "单价", "库存", "日期"],
            &["P-1", "键盘", "399", "52", "11-02"],
            &["P-2", "鼠标垫", "128", "210", "10-18"],
            &["P-3", "支架", "329", "37", "11-20"],
            &["P-4", "网线", "19", "0", "08-14"],
            &["P-5", "网线", "29", "340", "09-30"],
        ],
    );
    let new = sheet(
        true,
        &[
            &["编号", "商品", "单价", "库存", "日期"],
            &["P-0", "台灯", "269", "58", "10-27"],
            &["P-1", "键盘", "399", "52", "11-02"],
            &["P-2", "鼠标垫", "149", "210", "12-22"],
            &["P-3", "支架", "329", "37", "11-20"],
            &["P-5", "网线", "29", "340", "09-30"],
            &["P-6", "升降桌", "1599", "12", "12-22"],
        ],
    );
    let diff = both(&old, &new);
    assert_eq!(
        show(&diff),
        [
            "=编号|商品|单价|库存|日期",
            "+P-0|台灯|269|58|10-27",
            "=P-1|键盘|399|52|11-02",
            "~P-2|鼠标垫|128>149|210|10-18>12-22",
            "=P-3|支架|329|37|11-20",
            "-P-4|网线|19|0|08-14",
            "=P-5|网线|29|340|09-30",
            "+P-6|升降桌|1599|12|12-22",
        ]
    );
    assert_eq!(numbers(&diff), [2, 2, 1, 0, 0]);
    let at = |row: usize| (diff.rows[row].at.old, diff.rows[row].at.new);
    assert_eq!((at(1), at(3)), ((None, Some(2)), (Some(3), Some(4))));
    assert_eq!((at(5), at(6)), ((Some(5), None), (Some(6), Some(6))));
    assert_eq!(diff.state, Change::Changed);
    assert_eq!(both(&old, &old).state, Change::Same);
}

#[test]
fn 插进_删掉_换位置_改名的列() {
    let old = sheet(
        true,
        &[
            &["仓库", "商品", "数量", "备注"],
            &["一号", "键盘", "30", "a"],
            &["一号", "鼠标垫", "140", "b"],
            &["二号", "键盘", "22", "c"],
        ],
    );
    // 「数量」挪到前面，删了「备注」，加了「安全库存」，「商品」改叫「品名」
    let new = sheet(
        true,
        &[
            &["数量", "仓库", "品名", "安全库存"],
            &["30", "一号", "键盘", "10"],
            &["141", "一号", "鼠标垫", "40"],
            &["22", "二号", "键盘", "10"],
        ],
    );
    let diff = both(&old, &new);
    let cols: Vec<_> = diff.cols.iter().map(|col| (col.old, col.new)).collect();
    assert_eq!(
        cols,
        [
            (Some(3), Some(1)),
            (Some(4), None),
            (Some(1), Some(2)),
            (Some(2), Some(3)),
            (None, Some(4))
        ]
    );
    assert_eq!(
        show(&diff),
        [
            "~数量|备注>|仓库|商品>品名|>安全库存",
            "=30|a>|一号|键盘|>10",
            "~140>141|b>|一号|鼠标垫|>40",
            "=22|c>|二号|键盘|>10",
        ]
    );
    assert_eq!(numbers(&diff), [2, 0, 0, 1, 1]);
}

#[test]
fn 没有列名的照内容对列() {
    let old = sheet(
        false,
        &[&["1", "a", "x"], &["2", "b", "y"], &["3", "c", "z"]],
    );
    // 中间插进一列
    let new = sheet(
        false,
        &[
            &["1", "7", "a", "x"],
            &["2", "8", "b", "Y"],
            &["3", "9", "c", "z"],
        ],
    );
    let diff = both(&old, &new);
    assert_eq!(show(&diff), ["=1|>7|a|x", "~2|>8|b|y>Y", "=3|>9|c|z"]);
    // 一整列的字全改了还是那一列
    let new = sheet(
        false,
        &[&["1", "甲", "x"], &["2", "乙", "y"], &["3", "丙", "z"]],
    );
    assert_eq!(numbers(&both(&old, &new)), [3, 0, 0, 0, 0]);
    // 只有一列的：一样多是改了，不一样多是增删
    let lines = |rows: &[&'static str]| {
        let rows: Vec<Vec<&str>> = rows.iter().map(|row| vec![*row]).collect();
        sheet(false, &rows.iter().map(Vec::as_slice).collect::<Vec<_>>())
    };
    let old = lines(&["说明", "含税", "每日更新"]);
    assert_eq!(
        show(&both(&old, &lines(&["说明", "不含税", "每日更新"]))),
        ["=说明", "~含税>不含税", "=每日更新"]
    );
    assert_eq!(
        show(&both(&old, &lines(&["说明", "每日更新", "x"]))),
        ["=说明", "-含税", "=每日更新", "+x"]
    );
}

#[test]
fn 同组的别的行不当成改了() {
    // 没有编号：一半以上的格子一样才是同一行
    let old = sheet(
        true,
        &[
            &["仓库", "商品", "数量"],
            &["一号", "键盘", "30"],
            &["一号", "鼠标", "8"],
        ],
    );
    let new = sheet(
        true,
        &[
            &["仓库", "商品", "数量"],
            &["一号", "键盘", "31"],
            &["一号", "耳机", "9"],
        ],
    );
    assert_eq!(
        show(&both(&old, &new))[1..],
        ["~一号|键盘|30>31", "-一号|鼠标|8", "+一号|耳机|9"]
    );
}

#[test]
fn 工作表按名字对_认得改名() {
    let price = sheet(false, &[&["a", "1"], &["b", "2"]]);
    let named = |name: &str, from: &Sheet| Sheet {
        name: name.to_string(),
        ..from.clone()
    };
    let other = sheet(false, &[&["x", "9"], &["y", "8"]]);
    let book = |sheets: Vec<Sheet>, more_sheets| Preview {
        sheets,
        more_sheets,
        ..Preview::default()
    };
    let old = book(vec![named("价格", &price), named("旧表", &other)], 0);
    let third = sheet(false, &[&["q", "7"]]);
    let new = book(vec![named("新表", &third), named("单价", &price)], 0);
    let got: Vec<(String, String, Change)> = (compare(&old, &new).into_iter())
        .map(|one| (one.was, one.name, one.state))
        .collect();
    let text = |text: &str| text.to_string();
    assert_eq!(
        got,
        [
            (text(""), text("新表"), Change::Added),
            (text("价格"), text("单价"), Change::Changed),
            (text(""), text("旧表"), Change::Removed),
        ]
    );
    // 新版没给全：不知道「旧表」是不是删了
    let new = book(vec![named("价格", &price)], 1);
    assert_eq!(compare(&old, &new).len(), 1);
    // 都只有一张的不用看名字
    let one = |name: &str, from: &Sheet| book(vec![named(name, from)], 0);
    assert_eq!(compare(&one("a", &price), &one("b", &other)).len(), 1);
}

#[test]
fn 没给全的末尾不算增删() {
    let row = |n: usize| vec![format!("P-{n}"), format!("商品{n}"), format!("{}", n * 3)];
    let table = |rows: Vec<Vec<String>>, more| Sheet {
        rows,
        more,
        ..Sheet::default()
    };
    // 前面插了一行，两版都只给 100 行：旧的第 100 行挤到新版没给的那一段里了
    let old = table((1..=100).map(row).collect(), 50);
    let new = table((0..100).map(row).collect(), 51);
    let diff = both(&old, &new);
    assert_eq!(numbers(&diff), [0, 1, 0, 0, 0]);
    assert_eq!((diff.rest.old_rows, diff.rest.new_rows), (51, 51));
    // 给全了的照算
    let diff = both(&table(old.rows, 0), &table(new.rows, 0));
    assert_eq!(numbers(&diff), [0, 1, 1, 0, 0]);
    // 一版给得少（字节到了上限）
    let diff = both(
        &table((1..=100).map(row).collect(), 50),
        &table((1..=80).map(row).collect(), 70),
    );
    assert_eq!((diff.state, diff.rest.old_rows), (Change::Same, 70));
    // 整个换了的照样是增删
    let diff = both(
        &table((1..=9).map(row).collect(), 9),
        &table((201..=209).map(row).collect(), 9),
    );
    assert_eq!(numbers(&diff), [0, 9, 9, 0, 0]);
}

#[test]
fn 几千行全改了也对得上() {
    let row = |n: usize, plus: usize| {
        let mut row = vec![format!("P-{n}"), format!("商品{n}")];
        row.extend((0..8).map(|col| format!("{}", n * 7 + col + plus)));
        row
    };
    let rows = |plus: usize, from: usize| -> Vec<Vec<String>> {
        (from..from + 2000).map(|n| row(n, plus)).collect()
    };
    let table = |rows| Sheet {
        rows,
        ..Sheet::default()
    };
    let start = std::time::Instant::now();
    // 每行都加了价（一列一列都不一样），前面少了五行、后面多了五行
    let mut news = rows(0, 5);
    news.iter_mut()
        .for_each(|row| row[2] = format!("新{}", row[2]));
    let diff = both(&table(rows(0, 0)), &table(news));
    assert_eq!(numbers(&diff), [1995, 5, 5, 0, 0]);
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}
