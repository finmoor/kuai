//! 各台主机是什么系统：主机前面的标志照它画（[`fr_front::os`]）。连上时问一次，开着主机列表时跟着更新，存在
//! [`FILE`] 里：没连上的也认得。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use fr_front::os::{MARKS, OsView, os_view};

use crate::hosts::write_file;

/// 一个系统标志的颜色（`0xRRGGBB`）；图在安卓的资源里。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OsMark {
    pub id: String,
    pub back: u32,
    pub tint: u32,
}

/// 全部系统标志（[`MARKS`]）。
#[uniffi::export]
pub fn os_marks() -> Vec<OsMark> {
    let one = |mark: &fr_front::os::Mark| OsMark {
        id: mark.id.to_string(),
        back: mark.back,
        tint: mark.tint,
    };
    MARKS.iter().map(one).collect()
}

const FILE: &str = "systems.json";

#[derive(Default)]
pub(crate) struct Systems {
    /// 主机的编号 → 它报的系统名
    known: BTreeMap<String, String>,
    /// 这次运行里问过的电脑（标识）：重连不再问
    asked: HashSet<String>,
}

impl Systems {
    pub fn load(dir: &Path) -> Systems {
        let known = std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Systems {
            known,
            asked: HashSet::new(),
        }
    }

    fn save(&self, dir: &Path) {
        let bytes = serde_json::to_vec(&self.known).unwrap_or_default();
        if let Err(err) = write_file(&dir.join(FILE), &bytes) {
            log::warn!("Could not save host OS: {err:#}");
        }
    }

    pub fn view(&self, id: &str) -> OsView {
        self.known.get(id).map(|os| os_view(os)).unwrap_or_default()
    }

    /// 量到了 `id` 的系统名。和知道的不一样的存下来，返回 true。
    pub fn learn(&mut self, id: &str, os: &str, dir: &Path) -> bool {
        if os.is_empty() || self.known.get(id).is_some_and(|known| known == os) {
            return false;
        }
        self.known.insert(id.to_string(), os.to_string());
        self.save(dir);
        true
    }

    /// 连上了 `id`：`kind` 是它的 kuaid 编给哪种系统的（`windows`、`linux`、`macos`）。还不知道、换成了另一种的先按
    /// 它画，变了的返回 true。
    pub fn meet(&mut self, id: &str, kind: &str, dir: &Path) -> bool {
        let group = |os: &str| match os_view(os).mark.as_str() {
            mark @ ("windows" | "apple" | "") => mark.to_string(),
            _ => "linux".to_string(),
        };
        let known = self.known.get(id).map(|os| group(os));
        match known.is_some_and(|known| known == group(kind)) {
            true => false,
            false => self.learn(id, kind, dir),
        }
    }

    /// 这次运行里头一次问这台电脑。
    pub fn first(&mut self, machine: &str) -> bool {
        self.asked.insert(machine.to_string())
    }

    /// 移除了电脑：主机都不在了。
    pub fn clear(&mut self, dir: &Path) {
        if !self.known.is_empty() {
            self.known.clear();
            self.save(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Systems;

    #[test]
    fn 先按哪种系统画_量到了换成具体的_重开还认得() {
        let dir = std::env::temp_dir().join(format!("kuai-systems-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.as_path();
        let mark = |systems: &Systems| systems.view("nas").mark;
        let mut systems = Systems::load(dir);
        assert_eq!(mark(&systems), "");
        assert!(systems.meet("nas", "linux", dir));
        assert_eq!(mark(&systems), "linux");
        assert!(systems.learn("nas", "Debian GNU/Linux 13 (trixie)", dir));
        assert!(!systems.learn("nas", "Debian GNU/Linux 13 (trixie)", dir));
        // 重连、重开：还是量到的那个
        let mut systems = Systems::load(dir);
        assert!(!systems.meet("nas", "linux", dir));
        assert_eq!(systems.view("nas").name, "Debian 13");
        // 换成了 Windows
        assert!(systems.meet("nas", "windows", dir));
        assert_eq!(mark(&systems), "windows");
        systems.clear(dir);
        assert_eq!(mark(&Systems::load(dir)), "");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
