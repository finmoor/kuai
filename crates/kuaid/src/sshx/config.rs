//! 导入 `~/.ssh/config`（协议 27，`ssh_config`）：这台电脑的 ssh 设置里写的主机。`Include` 的文件
//! 一并读。

use std::path::{Path, PathBuf};

use fr_core::protocol::SshConfigHost;
use fr_core::ssh;

/// `Include` 最多套几层
const DEPTH: u8 = 4;
/// 一共最多读几个文件
const FILES: usize = 64;

/// 这台电脑的 `~/.ssh/config` 里写的主机。没有这个文件是空的。
pub fn hosts() -> Vec<SshConfigHost> {
    let dir = super::keys::dir();
    ssh::config_entries(&read(&dir.join("config"), &dir))
}

/// 读设置文件，`Include` 的那一行换成那些文件的内容（相对路径从 `dir` 算）。读不了的当它是空的。
fn read(path: &Path, dir: &Path) -> String {
    let (mut text, mut left) = (String::new(), FILES);
    flatten(path, dir, DEPTH, &mut left, &mut text);
    text
}

fn flatten(path: &Path, dir: &Path, depth: u8, left: &mut usize, out: &mut String) {
    if *left == 0 {
        return;
    }
    *left -= 1;
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for line in text.lines() {
        let Some(patterns) = ssh::config_include(line) else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        for file in patterns.iter().flat_map(|pattern| included(pattern, dir)) {
            if depth > 0 {
                flatten(&file, dir, depth - 1, left, out);
            }
        }
    }
}

/// `Include` 后面的一个路径是哪些文件：`~/` 开头的从主目录算，相对的从 `dir` 算；文件名里可以有
/// `*`、`?`（目录名里的不认），按名字排。
fn included(pattern: &str, dir: &Path) -> Vec<PathBuf> {
    let path = match pattern.strip_prefix("~/") {
        Some(rest) => PathBuf::from(fr_core::dir::home()).join(rest),
        None => dir.join(pattern),
    };
    let name = (path.file_name())
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = (std::fs::read_dir(parent).into_iter().flatten().flatten())
        .filter(|entry| ssh::wild(&name, &entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_的文件一并读() {
        let dir = std::env::temp_dir().join(format!("fr-ssh-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("conf.d")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write(
            "config",
            "Include conf.d/*.conf missing\nHost web\n  HostName 203.0.113.7\nHost *\n  User ops\n",
        );
        write("conf.d/b.conf", "Host db\n  Port 2222\n");
        // 相对路径从 `~/.ssh` 算，不从写它的那个文件算
        write("conf.d/a.conf", "Host cache\n  User redis\nInclude more\n");
        write("conf.d/skip.txt", "Host no\n");
        write("more", "Host deep\n");
        let hosts = ssh::config_entries(&read(&dir.join("config"), &dir));
        let brief: Vec<String> = (hosts.iter())
            .map(|host| {
                let user = host.user.as_deref().unwrap_or("-");
                let port = host.port.unwrap_or(22);
                format!("{} {user} {port}", host.alias)
            })
            .collect();
        assert_eq!(
            brief,
            ["cache redis 22", "deep ops 22", "db ops 2222", "web ops 22"]
        );
        // 自己套自己的不会一直读下去
        write("config", "Include config\nHost loop\n");
        assert_eq!(
            read(&dir.join("config"), &dir).matches("Host loop").count(),
            5
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
