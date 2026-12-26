//! 名字落在哪种颜色上、头像里写什么：电脑版、网页、手机同一套。

/// 预设的图标有几种颜色。
pub const HUES: usize = 6;

/// 名字落在第几个颜色上。
pub fn name_slot(name: &str, slots: usize) -> usize {
    // FNV-1a：同一个名字每次、每台电脑上算出来都一样
    let mut hash: u32 = 0x811c9dc5;
    for byte in name.trim().to_lowercase().bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x01000193);
    }
    hash as usize % slots.max(1)
}

/// 头像里的字：英文名取首字母（大写），中文名取第一个字。
pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 头像取名字的首字() {
        assert_eq!(initial("frank"), "F");
        assert_eq!(initial("  张三"), "张");
        assert_eq!(initial("<bot>"), "B");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn 同一个名字颜色不变() {
        assert_eq!(name_slot("Alice", 6), name_slot("alice ", 6));
        assert!(name_slot("别人", 6) < 6);
        assert_eq!(name_slot("x", 0), 0);
    }
}
