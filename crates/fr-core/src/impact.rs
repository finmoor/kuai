//! 确认框里「会怎样」的几句话（电脑版、网页共用）。

use crate::i18n::tr;
use crate::tf;

/// 一段提交：「N 个提交」，有推送过的写「其中 M 个已推送」。
pub fn count_text(total: usize, pushed: usize) -> String {
    match pushed {
        0 => tf!("{total} 个提交", total),
        _ => tf!("{total} 个提交 · {pushed} 个已推送", total, pushed),
    }
}

/// 预判的结果写成确认框里的一句话。
pub fn predict_text(conflicts: &[String]) -> String {
    const SHOWN: usize = 3;
    if conflicts.is_empty() {
        return tr("预计无冲突。").to_string();
    }
    let mut names: Vec<&str> = conflicts.iter().take(SHOWN).map(String::as_str).collect();
    let more = conflicts.len().saturating_sub(SHOWN);
    let rest = tf!("等 {n} 个", n = conflicts.len());
    if more > 0 {
        names.push(&rest);
    }
    tf!(
        "预计 {n} 个文件有冲突：{names}。合并将暂停。",
        n = conflicts.len(),
        names = names.join(tr("、"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一段提交的个数() {
        assert_eq!(count_text(4, 1), "4 个提交 · 1 个已推送");
        assert_eq!(count_text(1, 0), "1 个提交");
    }

    #[test]
    fn 预判写成一句话() {
        assert_eq!(predict_text(&[]), "预计无冲突。");
        let two = ["a.rs".to_string(), "b.rs".to_string()];
        assert!(predict_text(&two).contains("预计 2 个文件有冲突：a.rs、b.rs。"));
        let five: Vec<String> = (1..=5).map(|n| format!("f{n}")).collect();
        assert!(predict_text(&five).contains("f1、f2、f3、等 5 个。"));
    }
}
