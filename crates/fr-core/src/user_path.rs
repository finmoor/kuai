//! 把一个目录登记进用户的 PATH（Windows：注册表 `HKCU\Environment` 的 `Path`），之后新开的终端
//! 找得到里面的程序：kuaid 启动时加上命令行入口所在的目录，卸载时去掉。只动这一项，别的原样留着。

#[cfg(windows)]
pub use imp::{add, remove};

/// `Path` 的原值加上 `dir`（加在最后）；已经有了是 None。
pub fn with_dir(value: &str, dir: &str, expand: &dyn Fn(&str) -> String) -> Option<String> {
    if value.split(';').any(|entry| same(entry, dir, expand)) {
        return None;
    }
    Some(match value {
        "" => dir.to_string(),
        _ if value.ends_with(';') => format!("{value}{dir}"),
        _ => format!("{value};{dir}"),
    })
}

/// `Path` 的原值去掉 `dir`；本来没有是 None。
pub fn without_dir(value: &str, dir: &str, expand: &dyn Fn(&str) -> String) -> Option<String> {
    let entries: Vec<&str> = value.split(';').collect();
    let kept: Vec<&str> = (entries.iter().copied())
        .filter(|entry| !same(entry, dir, expand))
        .collect();
    (kept.len() < entries.len()).then(|| kept.join(";"))
}

/// 是不是同一个目录：大小写、斜杠的方向、末尾的 `\`、引号、`%USERPROFILE%` 这样的写法不同也算。
fn same(entry: &str, dir: &str, expand: &dyn Fn(&str) -> String) -> bool {
    let plain = |path: &str| {
        let path = path.trim().trim_matches('"');
        let path = match path.contains('%') {
            true => expand(path),
            false => path.to_string(),
        };
        path.replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let entry = plain(entry);
    !entry.is_empty() && entry == plain(dir)
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_EXPAND_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegGetValueW, RegSetKeyValueW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    /// 用户的环境变量所在的键。
    const KEY: &str = "Environment";

    type Edit = fn(&str, &str, &dyn Fn(&str) -> String) -> Option<String>;

    /// 把 `dir` 加进用户的 PATH；已经有了不动。改了是 true。
    pub fn add(dir: &Path) -> io::Result<bool> {
        change(KEY, dir, super::with_dir)
    }

    /// 从用户的 PATH 里去掉 `dir`；本来没有不算错。改了是 true。
    pub fn remove(dir: &Path) -> io::Result<bool> {
        change(KEY, dir, super::without_dir)
    }

    fn change(key: &str, dir: &Path, edit: Edit) -> io::Result<bool> {
        let dir = (dir.to_str()).ok_or_else(|| io::Error::other("目录名不是有效的 Unicode"))?;
        let (value, kind) = read(key)?;
        let Some(value) = edit(&value, dir, &expand) else {
            return Ok(false);
        };
        write(key, &value, kind)?;
        if key == KEY {
            announce();
        }
        Ok(true)
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// `Path` 的原样（`%…%` 不展开）和类型；没有这一项是空的，按 REG_EXPAND_SZ 写。
    fn read(key: &str) -> io::Result<(String, u32)> {
        let (key, name) = (wide(key), wide("Path"));
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let (mut kind, mut size) = (0u32, 0u32);
        // SAFETY: 先只问大小（缓冲区为空），两个名字都以 0 结尾
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                &mut kind,
                null_mut(),
                &mut size,
            )
        };
        match status {
            0 => {}
            // 2：没有这一项，3：没有这个键
            2 | 3 => return Ok((String::new(), REG_EXPAND_SZ)),
            status => return Err(io::Error::from_raw_os_error(status as i32)),
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: 缓冲区和它的大小（字节）如实给了
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        buf.truncate(size as usize / 2);
        while buf.last() == Some(&0) {
            buf.pop();
        }
        // 不是正常的文字就不动它
        let value = String::from_utf16(&buf).map_err(io::Error::other)?;
        Ok((value, kind))
    }

    /// 写回去，类型照旧。
    fn write(key: &str, value: &str, kind: u32) -> io::Result<()> {
        let (key, name, data) = (wide(key), wide("Path"), wide(value));
        // SAFETY: 数据以 0 结尾，长度按字节如实给了；键不在时会建上
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                kind,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        match status {
            0 => Ok(()),
            status => Err(io::Error::from_raw_os_error(status as i32)),
        }
    }

    /// 展开 `%USERPROFILE%` 这样的写法；展不开的原样返回。
    fn expand(text: &str) -> String {
        let source = wide(text);
        // SAFETY: 先只问要多长（含结尾的 0）
        let need = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), null_mut(), 0) };
        if need == 0 {
            return text.to_string();
        }
        let mut buf = vec![0u16; need as usize];
        // SAFETY: 缓冲区和它的长度（字符）如实给了
        let got = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), buf.as_mut_ptr(), need) };
        match got {
            0 => text.to_string(),
            got if got > need => text.to_string(),
            got => String::from_utf16_lossy(&buf[..got as usize - 1]),
        }
    }

    /// 告诉各程序环境变量改了：资源管理器据此更新，之后从它打开的终端带上新的 PATH。卡住的窗口
    /// 跳过，其余的每个最多等 5 秒。
    fn announce() {
        let what = wide("Environment");
        // SAFETY: 字符串以 0 结尾，调用期间一直有效；不要结果
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                what.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                5000,
                null_mut(),
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::System::Registry::{REG_SZ, RegDeleteKeyW};

        /// 测试自己的键，测完（包括没测过）删掉。
        struct Scratch(String);

        impl Drop for Scratch {
            fn drop(&mut self) {
                let key = wide(&self.0);
                // SAFETY: 名字以 0 结尾；只删测试自己建的键（里面没有子键）
                unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) };
            }
        }

        /// 在测试自己的键里走一遍：读、加、去掉，类型照旧（不碰真的 `Environment`）。
        #[test]
        fn 注册表里加上去掉_类型照旧() {
            let scratch = Scratch(format!(
                r"Software\Kuai-test-user-path-{}",
                std::process::id()
            ));
            let key = scratch.0.clone();
            let dir = Path::new(r"C:\Users\测试\.kuai\bin");
            // 没有这一项：建上
            assert!(change(&key, dir, super::super::with_dir).unwrap());
            assert_eq!(
                read(&key).unwrap(),
                (dir.display().to_string(), REG_EXPAND_SZ)
            );
            assert!(!change(&key, dir, super::super::with_dir).unwrap());
            // 原来有别的、是 REG_SZ：加在后面，还是 REG_SZ
            write(&key, r"C:\a;C:\b", REG_SZ).unwrap();
            assert!(change(&key, dir, super::super::with_dir).unwrap());
            let added = format!(r"C:\a;C:\b;{}", dir.display());
            assert_eq!(read(&key).unwrap(), (added, REG_SZ));
            assert!(change(&key, dir, super::super::without_dir).unwrap());
            assert_eq!(read(&key).unwrap(), (r"C:\a;C:\b".to_string(), REG_SZ));
            assert!(!change(&key, dir, super::super::without_dir).unwrap());
        }

        #[test]
        fn 展开环境变量() {
            let profile = std::env::var("USERPROFILE").unwrap();
            assert_eq!(
                expand(r"%USERPROFILE%\.kuai\bin"),
                format!(r"{profile}\.kuai\bin")
            );
            assert_eq!(expand(r"C:\plain"), r"C:\plain");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(text: &str) -> String {
        text.replace("%USERPROFILE%", r"C:\Users\x")
    }

    const DIR: &str = r"C:\Users\x\.kuai\bin";

    #[test]
    fn 加在最后_已经有了不加() {
        assert_eq!(with_dir("", DIR, &expand).unwrap(), DIR);
        assert_eq!(
            with_dir(r"C:\a;C:\b", DIR, &expand).unwrap(),
            format!(r"C:\a;C:\b;{DIR}")
        );
        assert_eq!(
            with_dir(r"C:\a;", DIR, &expand).unwrap(),
            format!(r"C:\a;{DIR}")
        );
        for written in [
            DIR,
            r"c:\users\X\.KUAI\bin",
            r"C:\Users\x\.kuai\bin\",
            "C:/Users/x/.kuai/bin",
            r#""C:\Users\x\.kuai\bin""#,
            r"%USERPROFILE%\.kuai\bin",
        ] {
            let value = format!(r"C:\a;{written};C:\b");
            assert_eq!(with_dir(&value, DIR, &expand), None, "{written}");
        }
    }

    #[test]
    fn 去掉这一项_别的原样() {
        assert_eq!(
            without_dir(&format!(r"C:\a;{DIR};C:\b"), DIR, &expand).unwrap(),
            r"C:\a;C:\b"
        );
        assert_eq!(
            without_dir(r"C:\a;;C:\b;%USERPROFILE%\.kuai\bin\", DIR, &expand).unwrap(),
            r"C:\a;;C:\b"
        );
        assert_eq!(without_dir(DIR, DIR, &expand).unwrap(), "");
        assert_eq!(without_dir(r"C:\a;C:\b", DIR, &expand), None);
        assert_eq!(without_dir("", DIR, &expand), None);
    }
}
