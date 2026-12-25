//! 看 Windows 的注册表，只读。

/// `HKEY_CURRENT_USER` 下的 `key` 有几个子键；没有这个键的、不是 Windows 的是 0。
#[cfg(windows)]
pub fn children(key: &str) -> u32 {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryInfoKeyW,
    };
    let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let (mut open, mut count): (HKEY, u32) = (null_mut(), 0);
    // SAFETY: 名字以 0 结尾；开成了的才问、才关，不要的几样给空
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut open) != 0 {
            return 0;
        }
        RegQueryInfoKeyW(
            open,
            null_mut(),
            null_mut(),
            null(),
            &mut count,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        RegCloseKey(open);
    }
    count
}

#[cfg(not(windows))]
pub fn children(_: &str) -> u32 {
    0
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn 有几个子键() {
        assert!(super::children("Software") > 0);
        assert_eq!(super::children(r"Software\no-such-key"), 0);
    }
}
