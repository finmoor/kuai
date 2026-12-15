//! CSV：`名称,主机地址,端口,用户名,分组`，分组多级的用 `/` 隔开。读的时候按表头认列（中英文都认），
//! 没有表头的按这个顺序。

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::ssh_import::{Batch, Candidate, target_of};

/// 表头（各列的名称，照界面语言）。
pub fn header() -> [&'static str; 5] {
    [
        tr("名称"),
        tr("主机地址"),
        tr("端口"),
        tr("用户名"),
        tr("分组"),
    ]
}

/// 一列是哪一项：0 名称、1 地址、2 端口、3 用户名、4 分组。
fn column(name: &str) -> Option<usize> {
    let name = name.trim().to_lowercase();
    let known: [&[&str]; 5] = [
        &["名称", "name", "label", "title"],
        &["主机地址", "地址", "主机", "host", "hostname", "address"],
        &["端口", "port"],
        &["用户名", "用户", "user", "username"],
        &["分组", "group", "folder"],
    ];
    known
        .iter()
        .position(|names| names.contains(&name.as_str()))
}

pub fn parse(text: &str) -> Result<Batch> {
    let rows = rows(text);
    let Some(first) = rows.first() else {
        bail!(tr("文件为空"));
    };
    let named: Vec<Option<usize>> = first.iter().map(|cell| column(cell)).collect();
    let has_header = named.contains(&Some(1));
    let order: Vec<Option<usize>> = match has_header {
        true => named,
        false => (0..5).map(Some).collect(),
    };
    let mut batch = Batch::default();
    for row in rows.iter().skip(has_header as usize) {
        let cell = |what: usize| {
            (order.iter().position(|at| *at == Some(what)))
                .and_then(|at| row.get(at))
                .map(|cell| cell.trim())
                .unwrap_or_default()
        };
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let Some(destination) = target_of(cell(1), cell(3), cell(2).parse().ok()) else {
            batch.skipped += 1;
            continue;
        };
        let groups = (cell(4).split('/'))
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        batch.items.push(Candidate {
            name: Some(cell(0))
                .filter(|name| !name.is_empty())
                .unwrap_or(cell(1))
                .to_string(),
            destination,
            groups,
            on: true,
            ..Candidate::default()
        });
    }
    if batch.items.is_empty() && !has_header && batch.skipped > 0 {
        bail!(tr("所选文件不是主机列表"));
    }
    Ok(batch)
}

/// 拆成各行各格：引号里的逗号、换行、`""` 照写的算。
fn rows(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (mut rows, mut row, mut cell) = (Vec::new(), Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

/// 一格：有逗号、引号、换行的加引号。
pub fn cell(text: &str) -> String {
    match text.contains([',', '"', '\n', '\r']) {
        true => format!("\"{}\"", text.replace('"', "\"\"")),
        false => text.to_string(),
    }
}
