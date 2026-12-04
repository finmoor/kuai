//! `agent_files`：输入框 `@` 菜单找文件。仓库里用 `git ls-files`（含未跟踪、不含忽略的），别的目录
//! 自己往下找（跳过隐藏的、`node_modules` 这类）。读到的存一会儿，打字时不每次都重读。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use fr_core::agent::{Files, FilesAsk};
use fr_core::i18n::tr;

/// 读到的存多久
const KEPT: Duration = Duration::from_secs(20);
/// 不是仓库的目录最多找这么多项
const WALK_MAX: usize = 20_000;
/// 默认最多给几条
const LIMIT: usize = 50;

/// 各目录找到的文件和找的时刻
type Found = HashMap<PathBuf, (Instant, Vec<String>)>;

static CACHE: Mutex<Option<Found>> = Mutex::new(None);

pub fn files(ask: &FilesAsk) -> Result<Files> {
    let cwd = PathBuf::from(&ask.cwd);
    if !cwd.is_dir() {
        bail!(tr("目录不存在"));
    }
    let all = listed(&cwd);
    let limit = match ask.limit {
        0 => LIMIT,
        n => n.min(500),
    };
    Ok(Files {
        paths: rank(&all, &ask.query, limit),
    })
}

fn listed(cwd: &Path) -> Vec<String> {
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, list)) = cache.as_ref().and_then(|cache| cache.get(cwd))
            && at.elapsed() < KEPT
        {
            return list.clone();
        }
    }
    let list = git_files(cwd).unwrap_or_else(|| walk(cwd));
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_default();
    cache.retain(|_, (at, _)| at.elapsed() < KEPT);
    cache.insert(cwd.to_path_buf(), (Instant::now(), list.clone()));
    list
}

/// 仓库里的文件和它们所在的目录（目录以 `/` 结尾）。
fn git_files(cwd: &Path) -> Option<Vec<String>> {
    let out = fr_core::git::run(
        cwd,
        &["ls-files", "--cached", "--others", "--exclude-standard"],
    )
    .ok()?;
    let mut list: Vec<String> = String::from_utf8_lossy(&out)
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let mut dirs: Vec<String> = Vec::new();
    for path in &list {
        let mut rest = path.as_str();
        while let Some((dir, _)) = rest.rsplit_once('/') {
            dirs.push(format!("{dir}/"));
            rest = dir;
        }
    }
    dirs.sort();
    dirs.dedup();
    list.extend(dirs);
    Some(list)
}

fn walk(cwd: &Path) -> Vec<String> {
    const SKIP: [&str; 6] = [
        "node_modules",
        "target",
        "dist",
        "build",
        "__pycache__",
        "venv",
    ];
    let mut list = Vec::new();
    let mut stack = vec![(cwd.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if list.len() >= WALK_MAX {
                return list;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || SKIP.contains(&name.as_str()) {
                continue;
            }
            let path = format!("{prefix}{name}");
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    list.push(format!("{path}/"));
                    stack.push((entry.path(), format!("{path}/")));
                }
                Ok(_) => list.push(path),
                Err(_) => {}
            }
        }
    }
    list
}

/// 按输入的字挑、排：文件名以它开头的最前，其次文件名里有，再次路径里依次有这些字（不连着也算）。
/// 输入为空时按路径短的在前。
fn rank(all: &[String], query: &str, limit: usize) -> Vec<String> {
    let query = query.trim().to_lowercase();
    let mut scored: Vec<(u8, usize, &String)> = all
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            let score = if query.is_empty() {
                3
            } else if name.starts_with(&query) {
                0
            } else if name.contains(&query) {
                1
            } else if lower.contains(&query) {
                2
            } else if subsequence(&lower, &query) {
                4
            } else {
                return None;
            };
            Some((score, path.len(), path))
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, path)| path.clone())
        .collect()
}

fn subsequence(text: &str, query: &str) -> bool {
    let mut chars = text.chars();
    query.chars().all(|q| chars.any(|c| c == q))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 按文件名排在前面() {
        let all: Vec<String> = [
            "src/main.rs",
            "docs/main-notes.md",
            "src/",
            "src/domain.rs",
            "README.md",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            rank(&all, "main", 10),
            ["src/main.rs", "docs/main-notes.md", "src/domain.rs"]
        );
        assert_eq!(rank(&all, "smr", 10), ["src/main.rs", "src/domain.rs"]);
        assert_eq!(rank(&all, "", 2), ["src/", "README.md"]);
    }
}
