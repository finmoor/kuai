//! Kuai 自己的版本号怎么比先后：正式版 `2.25.0`，预览版 `2.25.0-preview.3`。

/// 比先后用：预览版排在同号的正式版前面，几个预览版照后面的数字排。认不出的数字当 0。
pub fn order(version: &str) -> [u64; 4] {
    let (number, preview) = match version.split_once('-') {
        Some((number, tag)) => (number, tag.rsplit('.').next()),
        None => (version, None),
    };
    let mut parts = number.split('.').map(|part| part.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let number = [next(), next(), next()];
    let preview = preview.map_or(u64::MAX, |tag| tag.parse().unwrap_or(0));
    [number[0], number[1], number[2], preview]
}

/// `~/.kuai/` 下各版 kuaid 的目录名（`<版本>-<哈希>`）里的版本号。
pub fn of_build(build: &str) -> &str {
    match build.rsplit_once('-') {
        Some((version, hash)) if !hash.contains('.') => version,
        _ => build,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 预览版在同号的正式版前面_照数字排() {
        let sorted = [
            "2.9.0",
            "2.24.1",
            "2.25.0-preview.2",
            "2.25.0-preview.10",
            "2.25.0",
            "2.25.1-preview.1",
            "2.25.1",
        ];
        assert!(sorted.is_sorted_by(|a, b| order(a) < order(b)));
    }

    #[test]
    fn 目录名里的版本号() {
        assert_eq!(of_build("2.24.0-0123456789ab"), "2.24.0");
        assert_eq!(
            of_build("2.25.0-preview.3-0123456789ab"),
            "2.25.0-preview.3"
        );
        assert_eq!(of_build("2.25.0-preview.3"), "2.25.0-preview.3");
        assert_eq!(of_build(""), "");
    }
}
