//! 传整个目录时，传不了的那几项：记下来接着传别的，最后一起说。常驻进程自己传（`sftp.copy`）和电脑版在两台之间
//! 传用同一份。

use std::collections::HashSet;

use anyhow::{Result, bail};

use crate::i18n::tr;
use crate::protocol::sftp_name_ok;
use crate::tf;

/// 最后的话里最多写出这么多项
const NAMED: usize = 10;

/// 往一个目录里传时没传成的。路径都是相对那个目录的。
#[derive(Debug, Default)]
pub struct Unsent {
    /// 目标在 Windows 上：有的名字用不了，只差大小写的是同一个文件
    windows: bool,
    /// 写过的文件，小写的
    written: HashSet<String>,
    /// 没建成的目录：里面的不再试
    closed: Vec<String>,
    count: usize,
    named: Vec<String>,
}

impl Unsent {
    /// `to`：目标目录的完整路径（`C:/…`，SSH 主机上的是 `/C:/…`）。
    pub fn new(to: &str) -> Unsent {
        let drive = to.strip_prefix('/').unwrap_or(to).as_bytes();
        Unsent {
            windows: drive.len() >= 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':',
            ..Unsent::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// 名字能不能用在目标那里；不能的记下，返回 false。`path` 的末尾是 `name`。
    pub fn name_ok(&mut self, path: &str, name: &str) -> bool {
        let reason = if !sftp_name_ok(name) {
            tr("名称含有不支持的字符")
        } else if self.windows
            && (crate::files::windows_reserved(name)
                || name.contains(['<', '>', '"', '|', '?', '*']))
        {
            tr("Windows 不支持此名称")
        } else {
            return true;
        };
        self.add(path, reason);
        false
    }

    /// 要写文件 `path` 了：它所在的目录建成了、没有和别的只差大小写。不能写的记下，返回 false。
    pub fn begin(&mut self, path: &str) -> bool {
        if self.within_closed(path) {
            self.add(path, tr("所在目录未创建"));
            return false;
        }
        if self.windows && !self.written.insert(path.to_lowercase()) {
            self.add(path, tr("名称与另一个文件仅大小写不同"));
            return false;
        }
        true
    }

    /// `path` 在没建成的目录里。
    pub fn within_closed(&self, path: &str) -> bool {
        (self.closed.iter())
            .any(|dir| (path.strip_prefix(&**dir)).is_some_and(|rest| rest.starts_with('/')))
    }

    /// 目录 `path` 没建成。
    pub fn close(&mut self, path: &str, reason: &str) {
        self.closed.push(path.to_string());
        self.add(path, reason);
    }

    /// `path` 没传成。
    pub fn add(&mut self, path: &str, reason: &str) {
        // 不是 UTF-8 的名字换过字了，照它找不到原来那个
        let reason = match path.contains(char::REPLACEMENT_CHARACTER) {
            true => tr("名称不是 UTF-8 编码"),
            false => reason,
        };
        self.count += 1;
        if self.named.len() < NAMED {
            self.named.push(tf!("{path}（{reason}）", path, reason));
        }
    }

    /// 传完了：有没传成的就是出错，写明是哪几项。
    pub fn outcome(self, files: u32, bytes: u64) -> Result<(u32, u64)> {
        if self.is_empty() {
            return Ok((files, bytes));
        }
        let mut list = self.named.join(tr("、"));
        if self.count > self.named.len() {
            list.push('…');
        }
        bail!(
            "{}",
            tf!(
                "{count} 项未传输，其余 {files} 个文件已传输：{list}",
                count = self.count,
                files,
                list
            )
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 没传成的写明是哪几项_为什么() {
        let mut left = Unsent::new("/home/u/dst");
        assert!(left.name_ok("a:b", "a:b") && left.begin("README") && left.begin("readme"));
        assert!(Unsent::new("/srv").outcome(3, 9).is_ok());
        assert!(!left.name_ok("d/a\\b", "a\\b"));
        left.close("d2", "权限不足");
        assert!(!left.begin("d2/x") && left.begin("d2x"));
        left.add("旧\u{FFFD}", "文件或目录不存在");
        let said = left.outcome(3, 9).unwrap_err().to_string();
        assert_eq!(
            said,
            "4 项未传输，其余 3 个文件已传输：d/a\\b（名称含有不支持的字符）、d2（权限不足）、d2/x（所在目录未创建）、\
             旧\u{FFFD}（名称不是 UTF-8 编码）"
        );
    }

    #[test]
    fn 目标在_windows_上_用不了的名字_只差大小写的不传() {
        for to in ["C:/dst", "/D:/dst"] {
            let mut left = Unsent::new(to);
            for bad in ["app-10:30.log", "what?", "NUL", "con.txt", "dot."] {
                assert!(!left.name_ok(bad, bad), "{bad}");
            }
            assert!(left.name_ok("README", "README"));
            assert!(left.begin("d/README") && !left.begin("D/readme"));
            assert_eq!(left.count, 6);
        }
    }

    #[test]
    fn 太多了只写前几项() {
        let mut left = Unsent::default();
        (0..12).for_each(|n| left.add(&n.to_string(), "x"));
        let said = left.outcome(0, 0).unwrap_err().to_string();
        assert!(
            said.starts_with("12 项") && said.ends_with("9（x）…"),
            "{said}"
        );
    }
}
