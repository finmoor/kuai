//! `session.mentions`：会话里写过、提到的文件和网址（手机会话顶栏的「文件和网址」）。认字的规则在
//! [`fr_core::mentions`]，这里取会话的条目、在主机上核对路径。
//!
//! - 对话会话：它的条目（最后 [`ITEMS`] 条）。
//! - 终端：休眠的照休眠计划、醒着的照休眠时的算法认出 AI 程序（Claude Code、Codex），读程序自己存的
//!   对话；认不出、读不到的从画面和往回翻的字里认。
//! - 路径照电脑版对话页的规则找（[`fr_core::term_link::alternatives`]、从程序的工作目录、会话的
//!   目录、仓库根算）；只留确实在的普通文件。同一个文件取最强的出现方式、最后的时刻，新的在前。
//! - 每个文件带上读取范围（[`MentionFile::root`]）：在会话的仓库里的是仓库根；仓库外的往上找 `.git`，
//!   找不到用它所在的目录。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use fr_core::agent::{HistoryAsk, Item};
use fr_core::i18n::tr;
use fr_core::mentions::{self, FILES_MAX, MentionFile, MentionUrl, Mentions, Raw, URLS_MAX};
use fr_core::program::Program;
use fr_core::protocol::{ApiError, CaptureArea, TermCapture};
use fr_core::term_link::{self, Place, Target};

use crate::conn::Shared;

/// 对话会话最多看最后这么多条
const ITEMS: usize = 1000;
/// 终端画面最多看最后这么多行
const LINES: usize = 3000;
/// 比这长的不当路径
const PATH_MAX: usize = 400;

/// 会话 `id` 里写过、提到的文件和网址。
pub fn session_mentions(shared: &Shared, id: &str) -> Result<Mentions> {
    let (raws, root, cwd) = gather(shared, id)?;
    Ok(resolve(&raws, &root, &cwd))
}

/// 会话的条目（或画面上的字）里认出来的，和它的仓库根（或会话的目录）、程序的工作目录。
fn gather(shared: &Shared, id: &str) -> Result<(Vec<Raw>, String, String)> {
    if let Some(session) = shared.agents.get(id) {
        let ask = HistoryAsk {
            id: id.to_string(),
            before: usize::MAX,
            limit: ITEMS,
        };
        let items = shared.agents.history(&ask)?.items;
        let info = session.info_now();
        let root = root_of(session.key());
        let cwd = match info.work.is_empty() {
            true => info.cwd,
            false => info.work,
        };
        return Ok((mentions::from_items(&items), root, cwd));
    }
    let session = (shared.terms.get(id))
        .ok_or_else(|| ApiError::not_found(tr("未找到终端会话（可能已结束）")))?;
    let root = root_of(&session.key);
    let (items, cwd) = term_items(shared, &session);
    let cwd = cwd.unwrap_or_else(|| session.cwd.clone());
    let raws = match items {
        Some(items) => mentions::from_items(&items),
        None => {
            let ask = TermCapture {
                term: id.to_string(),
                area: CaptureArea::All,
                tail: Some(LINES),
                ansi: false,
                join_wrapped: true,
            };
            mentions::from_text(&session.capture(&ask))
        }
    };
    Ok((raws, root, cwd))
}

/// 终端里 AI 程序的对话：休眠的照休眠计划，醒着的照休眠时的算法认（[`crate::doze::live_plan`]）。
/// 读不到是 None；第二个是程序的工作目录（知道的话）。
fn term_items(
    shared: &Shared,
    session: &crate::term::Session,
) -> (Option<Vec<Item>>, Option<String>) {
    let plan = match session.asleep() {
        Some(asleep) => Some(asleep.plan.clone()),
        None => crate::doze::live_plan(shared, session),
    };
    let Some(plan) = plan else {
        return (None, None);
    };
    let Some(agent) = Program::by_bin(&plan.program) else {
        return (None, plan.cwd);
    };
    let cwd = plan.cwd.clone().unwrap_or_else(|| session.cwd.clone());
    let items = (shared.agents)
        .program_items(agent, &plan.command, &cwd, &plan.resume)
        .ok();
    (items, Some(cwd))
}

/// 会话名字里的目录（仓库根，或临时会话自己的目录）。
fn root_of(key: &str) -> String {
    fr_core::session_name::split_key(key).0.to_string()
}

/// 核对、去重、排序。
fn resolve(raws: &[Raw], root: &str, cwd: &str) -> Mentions {
    let home = crate::dirs::home();
    let home = Some(home.as_str()).filter(|home| !home.is_empty());
    // 同一个写法只核对一次
    let mut found: HashMap<String, Option<Found>> = HashMap::new();
    // 文件：按完整路径（Windows 上不分大小写）
    let mut files: HashMap<String, (MentionFile, usize)> = HashMap::new();
    let mut urls: HashMap<String, (MentionUrl, usize)> = HashMap::new();
    for (order, raw) in raws.iter().enumerate() {
        match &raw.target {
            Target::Url(url) => {
                let entry = urls.entry(url.clone()).or_insert_with(|| {
                    let url = MentionUrl {
                        url: url.clone(),
                        at: 0,
                    };
                    (url, order)
                });
                entry.0.at = entry.0.at.max(raw.at);
                entry.1 = order;
            }
            Target::Path { path, .. } => {
                // 网络路径（`\\主机\共享`）不碰：看它在不在会去连那台主机
                if path.len() > PATH_MAX || path.starts_with(r"\\") || path.starts_with("//") {
                    continue;
                }
                let hit = found
                    .entry(path.clone())
                    .or_insert_with(|| locate(path, root, cwd, home))
                    .clone();
                let Some(hit) = hit else {
                    continue;
                };
                let key = match cfg!(windows) {
                    true => hit.full.to_lowercase(),
                    false => hit.full.clone(),
                };
                let entry = files.entry(key).or_insert_with(|| {
                    let file = MentionFile {
                        root: hit.root.clone(),
                        path: hit.rel.clone(),
                        full: crate::dirs::shown(&hit.full),
                        act: raw.act,
                        at: 0,
                        size: hit.size,
                    };
                    (file, order)
                });
                entry.0.act = entry.0.act.max(raw.act);
                entry.0.at = entry.0.at.max(match raw.at {
                    0 => hit.mtime,
                    at => at,
                });
                entry.1 = order;
            }
        }
    }
    // 新的在前：时刻一样（都不知道）的后出现的在前
    let mut files: Vec<(MentionFile, usize)> = files.into_values().collect();
    files.sort_by_key(|(file, order)| std::cmp::Reverse((file.at, *order)));
    let mut urls: Vec<(MentionUrl, usize)> = urls.into_values().collect();
    urls.sort_by_key(|(url, order)| std::cmp::Reverse((url.at, *order)));
    Mentions {
        files: files
            .into_iter()
            .take(FILES_MAX)
            .map(|(file, _)| file)
            .collect(),
        urls: urls
            .into_iter()
            .take(URLS_MAX)
            .map(|(url, _)| url)
            .collect(),
    }
}

/// 核对到的一个文件。
#[derive(Debug, Clone)]
struct Found {
    full: String,
    root: String,
    rel: String,
    size: u64,
    mtime: u64,
}

/// 路径 `raw`（回复里的写法）指的文件：从程序的工作目录算、从仓库根算，`a/`、`b/` 开头的去掉再试（照
/// 电脑版对话页）；是普通文件才算。
fn locate(raw: &str, root: &str, cwd: &str, home: Option<&str>) -> Option<Found> {
    for path in term_link::alternatives(raw) {
        let places = [
            (!cwd.is_empty())
                .then(|| term_link::resolve_at(root, cwd, home, path))
                .flatten(),
            term_link::resolve(root, "", path),
        ];
        for place in places.into_iter().flatten() {
            let full = match &place {
                Place::Repo(rel) => join(root, rel),
                Place::Outside(path) => PathBuf::from(crate::dirs::real(path)),
            };
            let Ok(meta) = std::fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime = (meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_millis() as u64);
            let (scope, rel) = match place {
                Place::Repo(rel) => (root.to_string(), rel),
                Place::Outside(_) => scope_of(&full)?,
            };
            return Some(Found {
                full: full.to_string_lossy().into_owned(),
                root: scope,
                rel,
                size: meta.len(),
                mtime,
            });
        }
    }
    None
}

fn join(root: &str, rel: &str) -> PathBuf {
    let mut full = PathBuf::from(crate::dirs::real(root));
    for part in rel.split('/').filter(|part| !part.is_empty()) {
        full.push(part);
    }
    full
}

/// 仓库外的文件的读取范围：往上找到有 `.git` 的目录（所在仓库的根），找不到用它所在的目录。返回
/// （范围，相对它的路径）。
fn scope_of(full: &Path) -> Option<(String, String)> {
    let parent = full.parent()?;
    let top = parent
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(parent);
    let rel = full.strip_prefix(top).ok()?;
    Some((
        top.to_string_lossy().into_owned(),
        rel.to_string_lossy().replace('\\', "/"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::mentions::Act;

    fn raw(path: &str, act: Act, at: u64) -> Raw {
        Raw {
            target: Target::Path {
                path: path.into(),
                line: None,
                col: None,
            },
            act,
            at,
        }
    }

    #[test]
    fn 核对_去重_新的在前_读取范围() {
        let dir = crate::files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("docs/design")).unwrap();
        std::fs::write(repo.join("docs/design/a.html"), "<p>a</p>").unwrap();
        std::fs::write(repo.join("docs/spec.md"), "# s").unwrap();
        // 仓库外：另一个仓库里的、不在仓库里的
        let other = dir.0.join("other");
        std::fs::create_dir_all(other.join(".git")).unwrap();
        std::fs::create_dir_all(other.join("shots")).unwrap();
        std::fs::write(other.join("shots/x.png"), [0u8; 4]).unwrap();
        let loose = dir.0.join("loose");
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::write(loose.join("notes.txt"), "n").unwrap();

        let root = repo.to_string_lossy().into_owned();
        let full = |path: &Path| path.to_string_lossy().into_owned();
        let raws = vec![
            raw(&full(&repo.join("docs/design/a.html")), Act::Write, 10),
            raw("docs/spec.md", Act::Edit, 11),
            raw("design/a.html", Act::Mention, 12),
            raw("missing.md", Act::Mention, 13),
            raw("docs", Act::Mention, 14),
            raw(&full(&other.join("shots/x.png")), Act::Mention, 15),
            raw(&full(&loose.join("notes.txt")), Act::Mention, 16),
            Raw {
                target: Target::Url("http://localhost:5173/".into()),
                act: Act::Mention,
                at: 9,
            },
            Raw {
                target: Target::Url("http://localhost:5173/".into()),
                act: Act::Mention,
                at: 17,
            },
        ];
        // 程序在 docs 里：`design/a.html` 从这里算
        let cwd = full(&repo.join("docs"));
        let got = resolve(&raws, &root, &cwd);
        let files: Vec<(String, String, Act, u64)> = got
            .files
            .iter()
            .map(|f| (f.root.clone(), f.path.clone(), f.act, f.at))
            .collect();
        assert_eq!(
            files,
            vec![
                (full(&loose), "notes.txt".into(), Act::Mention, 16),
                (full(&other), "shots/x.png".into(), Act::Mention, 15),
                // 写入过又提到：算写入，时刻取最后一次
                (root.clone(), "docs/design/a.html".into(), Act::Write, 12),
                (root.clone(), "docs/spec.md".into(), Act::Edit, 11),
            ]
        );
        assert_eq!(
            got.urls,
            vec![MentionUrl {
                url: "http://localhost:5173/".into(),
                at: 17
            }]
        );
    }
}
