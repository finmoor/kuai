//! Windows 上各终端的说明：`~/.kuai/run/pty/<shell 的进程号>.json`（[`Card`]），常驻进程写。
//!
//! 终端开在托管进程（`term::host`）里，常驻进程没了它们还在跑。端口、口令只在常驻进程的内存里的话，
//! 意外退出（崩溃、被结束）以后没人连得上；照着说明，新起来的常驻进程把终端一个个接回来
//! （[`collect`]）。Linux 上做同一件事的是 `term::keep`。
//!
//! - 会话开出来就写，结束时删；SSH 会话、插件页面里的终端不写。
//! - 说明在，托管进程没人连着时多等一阵（`host::ABANDONED`）；说明没了（没接成、目录删了）按老样子
//!   很快结束。
//!
//! 只加字段：可能是旧版本留下来的。

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// 一个终端的说明：新的常驻进程照它连上托管进程，把会话登记回去。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Card {
    /// 会话的编号（`t3`）
    pub id: String,
    /// 客户端起的名字（仓库路径）
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub cwd: String,
    /// 会话什么时候开的（1970 年以来的秒数）
    #[serde(default)]
    pub created: u64,
    /// shell 的进程号
    pub pid: u32,
    /// shell 的启动时刻：进程号被别的进程重用时认得出来；0 是不知道
    #[serde(default)]
    pub started: u64,
    /// 托管进程听的端口，连它要交的口令
    pub port: u16,
    #[serde(default)]
    pub token: String,
    /// 托管进程留着最近的输出，能从某个字节起补发（见 `host::wire::rewind`）；旧版本留下来的不能
    #[serde(default)]
    pub rewind: bool,
}

/// 放说明的目录。
pub fn dir() -> PathBuf {
    crate::dirs::kuai_root().join("run").join("pty")
}

pub fn path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("{pid}.json"))
}

/// 写下说明；`card.started` 这里填。
pub fn write(dir: &Path, mut card: Card) -> Result<()> {
    card.started = super::process_started(card.pid).unwrap_or_default();
    crate::private::save(&path(dir, card.pid), Some(&card))
}

/// 会话结束了：说明不要了。
pub fn forget(dir: &Path, pid: u32) {
    let _ = std::fs::remove_file(path(dir, pid));
}

/// 说明里的 shell 还在跑，或者刚退出、托管进程等着报退出码（它还拿着 shell 的句柄）。
fn alive(card: &Card) -> bool {
    super::process_started(card.pid)
        .is_some_and(|started| card.started == 0 || started == card.started)
}

/// 上一个常驻进程留下的：shell 还在跑的，按会话的编号排。读不了的、shell 已经没了的删掉。
pub fn collect(dir: &Path) -> Vec<Card> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        // 写到一半的临时文件
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let card = std::fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Card>(&text).ok());
        match card {
            Some(card) if alive(&card) => cards.push(card),
            Some(_) => {
                let _ = std::fs::remove_file(&path);
            }
            None => {
                crate::daemon::log(&format!(
                    "Removing unreadable terminal metadata: {}",
                    path.display()
                ));
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    cards.sort_by_key(|card| (number(&card.id), card.id.clone()));
    cards
}

/// 会话编号里的数字：`t12` 是 12。
pub fn number(id: &str) -> Option<u64> {
    id.strip_prefix('t')?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, pid: u32) -> Card {
        Card {
            id: id.into(),
            pid,
            port: 1,
            ..Default::default()
        }
    }

    #[test]
    fn 在跑的收回来_没了的和坏了的删掉() {
        let temp = crate::files::tests::TempDir::new();
        let dir = temp.0.join("pty");
        assert!(collect(&dir).is_empty(), "没有目录");
        let own = std::process::id();
        write(&dir, card("t3", own)).unwrap();
        let kept = collect(&dir);
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].id.as_str(), kept[0].pid), ("t3", own));
        assert_ne!(kept[0].started, 0);
        // 进程号被别的进程用了
        let stale = Card {
            started: kept[0].started + 1,
            ..kept[0].clone()
        };
        crate::private::save(&path(&dir, own), Some(&stale)).unwrap();
        std::fs::write(dir.join("7.json"), "{").unwrap();
        assert!(collect(&dir).is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn 缺字段的也读得了_编号按数字排() {
        let old: Card = serde_json::from_str(r#"{"id":"t1","pid":5,"port":9,"later":1}"#).unwrap();
        assert_eq!(
            (old.pid, old.port, old.started, old.rewind),
            (5, 9, 0, false)
        );
        assert!(number("t9") < number("t10"));
        assert_eq!(number("x"), None);
    }
}
