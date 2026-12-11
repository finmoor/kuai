//! 只有自己能读的 JSON 文件（存着的密码、口令）：整份读，整份换。Linux 上权限 0600，Windows 上在用户
//! 自己的配置目录里。同一个文件的读写由用它的一方排队。

use std::path::Path;

use anyhow::{Context as _, Result};
use fr_core::i18n::tr;
use fr_core::tf;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// 文件里的内容，只读：没有文件、读不了、内容坏了都是空的。要整份写回的用 [`read`]。
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    read(path).unwrap_or_default()
}

/// 文件里的内容：没有文件是空的；读不了、内容认不出是 Err（原因）。改一条再整份写回之前用它：
/// 把读不出来的当成空的写回去，会把别的主机存着的一起冲掉。
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(err) => {
            return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
        }
    };
    serde_json::from_str(&text).with_context(|| tf!("{path} 格式错误", path = path.display()))
}

/// 整份换成 `value`；None：没有内容了，文件也不留。
pub fn save<T: Serialize>(path: &Path, value: Option<&T>) -> Result<()> {
    let Some(value) = value else {
        return match std::fs::remove_file(path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Err(err).with_context(|| tf!("无法删除 {path}", path = path.display()))
            }
            _ => Ok(()),
        };
    };
    let dir = path.parent().context(tr("密码文件的路径无效"))?;
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let temp = path.with_extension("json.tmp");
    let failed = || tf!("无法写入 {path}", path = path.display());
    {
        use std::io::Write as _;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            // 建的时候就只有自己能读，不留先建好再改权限的空档
            options.mode(0o600);
        }
        let _ = std::fs::remove_file(&temp);
        let mut file = options.open(&temp).with_context(failed)?;
        file.write_all(serde_json::to_string(value)?.as_bytes())
            .with_context(failed)?;
    }
    std::fs::rename(&temp, path).with_context(failed)
}
