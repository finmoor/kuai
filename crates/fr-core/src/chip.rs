//! 名字落在哪种颜色上、色块里写什么：电脑版、网页、手机同一套，同一个名字各处颜色一样。

/// 工作区颜色有几种。
pub const HUES: usize = 6;

/// 依次给一串工作区名字分颜色（第几种）：按名字分到的那一种用得最少就用它，不然从它往后找用得最少
/// 的。所以前六个各是各的颜色，往后加的不改前面的。
pub fn hue_slots<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut used = [0usize; HUES];
    names
        .into_iter()
        .map(|name| {
            let base = name_slot(name, HUES);
            let least = used.iter().copied().min().unwrap_or(0);
            let slot = (0..HUES)
                .map(|step| (base + step) % HUES)
                .find(|slot| used[*slot] == least)
                .unwrap_or(base);
            used[slot] += 1;
            slot
        })
        .collect()
}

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

/// 仓库色块有几种颜色。
pub const REPO_HUES: usize = 8;

/// 仓库名的缩写：按 -、_、.、空格和大小写分段，两段以上取前两段的首字母，一段取前两个字母；
/// 中文等取第一个字。
pub fn initials(name: &str) -> String {
    let name = name.trim();
    match name.chars().find(|c| c.is_alphanumeric()) {
        None => return "?".into(),
        Some(c) if !c.is_ascii() => return c.to_string(),
        Some(_) => {}
    }
    let mut parts: Vec<String> = Vec::new();
    let mut last_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            last_lower = false;
            parts.push(String::new());
            continue;
        }
        if c.is_uppercase() && last_lower {
            parts.push(String::new());
        }
        last_lower = c.is_lowercase();
        match parts.last_mut() {
            Some(part) => part.push(c),
            None => parts.push(c.to_string()),
        }
    }
    parts.retain(|part| !part.is_empty());
    let text: String = match parts.as_slice() {
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
        [] => "?".into(),
    };
    text.to_uppercase()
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
    fn 仓库色块的缩写() {
        assert_eq!(initials("mochi"), "MO");
        assert_eq!(initials("shop-api"), "SA");
        assert_eq!(initials("kuai_docs"), "KD");
        assert_eq!(initials("dotFiles"), "DF");
        assert_eq!(initials("x"), "X");
        assert_eq!(initials(".config"), "CO");
        assert_eq!(initials("家庭拓扑"), "家");
        assert_eq!(initials("--"), "?");
    }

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

    #[test]
    fn 工作区颜色_前六个各不相同_后加的不改前面的() {
        let names = ["alpha", "beta", "gamma", "delta", "kuai", "notes", "extra"];
        let slots = hue_slots(names);
        let mut first: Vec<usize> = slots[..HUES].to_vec();
        first.sort();
        first.dedup();
        assert_eq!(first.len(), HUES, "{slots:?}");
        // 后面加一个，前面的不变
        assert_eq!(hue_slots(names[..3].iter().copied()), slots[..3]);
        // 没撞的就是按名字分到的那一种
        assert_eq!(slots[0], name_slot("alpha", HUES));
        // 撞了的从名字分到的那一种往后找
        let same = hue_slots(["a", "a"]);
        assert_eq!(same[1], (same[0] + 1) % HUES);
    }
}
