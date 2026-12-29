//! 会话页记在盘上的「离开的时刻」：重开 Kuai、断线重连以后，离开期间有过新输出的终端才认得出来
//! （`docs/design/sessions-status/` 第 3 节）。
//!
//! 每台主机记最后一次还在收它的终端列表的时刻（`until`）。各个终端看没看过不在这里：主机的 kuaid 记
//! （[`fr_core::protocol::TermInfo::seen_ms`]），换台电脑看到的是同一份。时刻是这台电脑的钟（Unix
//! 毫秒）：「多久没有输出了」是 kuaid 按它自己的钟算好的一段时长，收到时换成这边的时刻，和这边记的比
//! 先后。
//!
//! 存在设置文件旁边单独一个文件里（不进设置：几秒就可能变一次，也不是用户的配置），有变化时隔
//! 一会儿写一次、退出时写一次。读坏了就当没有。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    #[serde(default)]
    pub machines: BTreeMap<String, MachineMemo>,
}

/// 一台主机（键同 `machines`：本机是空串）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineMemo {
    /// 最后一次还在收这台的终端列表的时刻（Unix 毫秒）
    pub until: u64,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 设置文件旁边的那个文件：`settings.json` 旁边叫 `settings.terms.json`（测试时 FR_SETTINGS 指到哪，
/// 它就在哪，几个测试实例互不相干）。
fn file() -> PathBuf {
    let settings = crate::settings::file();
    let stem = settings
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings".to_string());
    settings.with_file_name(format!("{stem}.terms.json"))
}

pub fn load() -> Memory {
    std::fs::read(file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// 写进去（先写临时文件再改名，写到一半退出也不会坏）。失败只记日志：丢了也只是少提醒几个。
pub fn save(memory: &Memory) {
    let path = file();
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let written = serde_json::to_vec(memory)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        log::warn!("Could not save terminal read state: {err}");
    }
}
