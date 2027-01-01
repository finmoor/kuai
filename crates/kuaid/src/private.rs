//! 只有自己能读的 JSON 文件（存着的密码、口令）：整份读，整份换。Linux 上权限 0600，Windows 上在用户
//! 自己的配置目录里。同一个文件的读写由用它的一方排队；一直拿在手上的用 [`Stored`]。

use std::path::{Path, PathBuf};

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
        // 落了盘再改名：不然断电后可能是改了名的空文件
        file.sync_all().with_context(failed)?;
    }
    std::fs::rename(&temp, path).with_context(failed)
}

/// 起来时读进来、改了就整份写回去的文件。读不了的（正被别的程序占着）用到时再读，读成之前不写，免得把
/// 原来的冲掉；内容坏了的改名留着（`.bad`），从空的开始。
#[derive(Default)]
pub struct Stored<T> {
    /// 没有的只在内存里（单元测试）
    path: Option<PathBuf>,
    value: T,
    /// 还没读成
    unread: bool,
    /// 上次改的没写成
    unsaved: bool,
}

impl<T: Serialize + DeserializeOwned + Default + Clone> Stored<T> {
    pub fn open(path: PathBuf) -> Stored<T> {
        let mut stored = Stored {
            path: Some(path),
            value: T::default(),
            unread: true,
            unsaved: false,
        };
        if let Err(err) = stored.ready() {
            crate::daemon::log(&format!("{err:#}"));
        }
        stored
    }

    /// 还没读成的再读一次。
    pub fn ready(&mut self) -> Result<()> {
        let Some(path) = self.path.as_ref().filter(|_| self.unread) else {
            return Ok(());
        };
        let failed = || tf!("无法读取 {path}", path = path.display());
        match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(value) => self.value = value,
                Err(err) => {
                    crate::daemon::log(&format!(
                        "{} is corrupt, kept a renamed copy: {err}",
                        path.display()
                    ));
                    std::fs::rename(path, path.with_extension("json.bad")).with_context(failed)?;
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).with_context(failed),
        }
        self.unread = false;
        Ok(())
    }

    /// 现在的；还没读成的是空的。
    pub fn get(&mut self) -> &T {
        let _ = self.ready();
        &self.value
    }

    /// 改了写回去：写成了才算数。
    pub fn change<R>(&mut self, change: impl FnOnce(&mut T) -> R) -> Result<R> {
        self.ready()?;
        let mut value = self.value.clone();
        let done = change(&mut value);
        if let Some(path) = &self.path {
            save(path, Some(&value))?;
        }
        (self.value, self.unsaved) = (value, false);
        Ok(done)
    }

    /// 改了写回去，写不成的也算数（下次改的时候一起写）；没变的不写。还没读成的不改。
    pub fn apply(&mut self, change: impl FnOnce(&mut T)) {
        if self.ready().is_err() {
            return;
        }
        let before = serde_json::to_vec(&self.value).unwrap_or_default();
        change(&mut self.value);
        let same = serde_json::to_vec(&self.value).is_ok_and(|now| now == before);
        if (same && !self.unsaved) || self.path.is_none() {
            return;
        }
        let saved = (self.path.as_ref()).map_or(Ok(()), |path| save(path, Some(&self.value)));
        self.unsaved = saved.is_err();
        if let Err(err) = saved {
            crate::daemon::log(&format!("{err:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 读不了的不冲掉_坏了的改名留着_写成了才算数() {
        let dir = std::env::temp_dir().join(format!("kuai-stored-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        let mut one = Stored::<Vec<u32>>::open(path.clone());
        one.change(|all| all.push(1)).unwrap();
        one.apply(|all| all.push(2));
        assert_eq!(Stored::<Vec<u32>>::open(path.clone()).get(), &[1, 2]);

        // 没变的不写；上次没写成的，没变也要写
        std::fs::remove_file(&path).unwrap();
        one.apply(|_| {});
        assert!(!path.exists());
        std::fs::create_dir(&path).unwrap();
        one.apply(|all| all.extend([7]));
        std::fs::remove_dir(&path).unwrap();
        one.apply(|_| {});
        one.apply(|all| all.truncate(2));
        assert_eq!(Stored::<Vec<u32>>::open(path.clone()).get(), &[1, 2]);

        // 读不了：不当成空的写回去，读得了以后照原来的接着用
        let away = dir.join("away");
        std::fs::rename(&path, &away).unwrap();
        std::fs::create_dir(&path).unwrap();
        let mut one = Stored::<Vec<u32>>::open(path.clone());
        assert!(one.get().is_empty() && one.change(|all| all.push(3)).is_err());
        one.apply(|all| all.push(3));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&away, &path).unwrap();
        one.change(|all| all.push(3)).unwrap();
        assert_eq!(one.get(), &[1, 2, 3]);

        // 写不成的不算数
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(path.join("x")).unwrap();
        assert!(one.change(|all| all.push(4)).is_err());
        assert_eq!(one.get(), &[1, 2, 3]);
        std::fs::remove_dir_all(&path).unwrap();

        std::fs::write(&path, "{").unwrap();
        let mut one = Stored::<Vec<u32>>::open(path.clone());
        one.change(|all| all.push(5)).unwrap();
        assert_eq!(one.get(), &[5]);
        assert_eq!(
            std::fs::read_to_string(dir.join("a.json.bad")).unwrap(),
            "{"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
