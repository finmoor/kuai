//! 读当前用户的注册表（PuTTY、WinSCP、MobaXterm 把会话存在这里）。

use std::ptr::null_mut;

use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
    RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
};

/// 值：文字、数。别的类型不要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Number(u32),
}

impl Value {
    pub fn text(&self) -> String {
        match self {
            Value::Text(text) => text.clone(),
            Value::Number(n) => n.to_string(),
        }
    }
}

/// 打开的一个键。
pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: 是 RegOpenKeyExW 打开的，只关这一次
        unsafe { RegCloseKey(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

impl Key {
    /// `HKEY_CURRENT_USER` 下的 `path`；没有是 None。
    pub fn user(path: &str) -> Option<Key> {
        open(HKEY_CURRENT_USER, path)
    }

    pub fn sub(&self, name: &str) -> Option<Key> {
        open(self.0, name)
    }

    /// 子键的名字。
    pub fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            // SAFETY: 缓冲区和它的长度（字数）如实给了
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if status != 0 {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        names
    }

    /// 各个值（名字、值）。
    pub fn values(&self) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 1024];
            let mut name_len = name.len() as u32;
            let mut data = vec![0u8; 64 * 1024];
            let mut data_len = data.len() as u32;
            let mut kind = 0u32;
            // SAFETY: 两个缓冲区和它们的长度如实给了
            let status = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut data_len,
                )
            };
            // 太长的值（ERROR_MORE_DATA）跳过，别的错误到头
            if status == 234 {
                continue;
            }
            if status != 0 {
                break;
            }
            data.truncate(data_len as usize);
            let value = match kind {
                REG_SZ | REG_EXPAND_SZ => {
                    let units: Vec<u16> = (data.chunks_exact(2))
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                        .take_while(|unit| *unit != 0)
                        .collect();
                    Value::Text(String::from_utf16_lossy(&units))
                }
                REG_DWORD if data.len() >= 4 => {
                    Value::Number(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
                }
                _ => continue,
            };
            out.push((String::from_utf16_lossy(&name[..name_len as usize]), value));
        }
        out
    }
}

fn open(parent: HKEY, path: &str) -> Option<Key> {
    let path = wide(path);
    let mut key: HKEY = null_mut();
    // SAFETY: 路径以 0 结尾；打开的键由 Key 关
    let status = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &mut key) };
    (status == 0).then_some(Key(key))
}
