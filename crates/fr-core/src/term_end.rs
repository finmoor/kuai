//! 结束、重启终端前的确认框写什么（电脑版的 `fr-term::term_end`、网页共用；问不问由各端判断）。

use crate::i18n::tr;
use crate::tf;

/// 确认框里最多写几个程序的名字
const MAX_NAMES: usize = 3;

/// 确认框的标题、说明、按钮。`programs` 是写进说明里的程序名（[`names`]），不知道是 None；`repo` 空着的
/// （没选仓库的定时任务的运行）不写在哪个仓库。
pub fn texts(
    repo: &str,
    name: &str,
    restart: bool,
    programs: Option<String>,
) -> (&'static str, String, &'static str) {
    let (title, ok) = match restart {
        true => (tr("重启终端？"), tr("重启")),
        false => (tr("结束终端？"), tr("结束")),
    };
    let text = match (repo.is_empty(), programs) {
        (true, None) => tf!("将终止终端「{name}」中的程序。此操作无法撤销。", name),
        (true, Some(programs)) => tf!(
            "将终止终端「{name}」中的 {programs}。此操作无法撤销。",
            name,
            programs
        ),
        (false, None) => tf!(
            "将终止终端「{name}」（{repo}）中的程序。此操作无法撤销。",
            repo,
            name
        ),
        (false, Some(programs)) => tf!(
            "将终止终端「{name}」（{repo}）中的 {programs}。此操作无法撤销。",
            repo,
            name,
            programs
        ),
    };
    (title, text, ok)
}

/// 写进说明里的程序名：最多 [`MAX_NAMES`] 个，多了加「等」；一个名字都不知道是 None。
pub fn names(programs: &[String]) -> Option<String> {
    let known: Vec<&str> = programs
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    match known.len() {
        0 => None,
        n if n <= MAX_NAMES => Some(known.join(tr("、"))),
        _ => Some(tf!("{names} 等", names = known[..MAX_NAMES].join(tr("、")))),
    }
}

#[cfg(test)]
mod tests {
    use super::{names, texts, tr};

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn 程序名_空的不写_多了加等() {
        assert_eq!(names(&list(&[])), None);
        assert_eq!(names(&list(&["", " "])), None);
        assert_eq!(names(&list(&["claude"])).as_deref(), Some("claude"));
        assert_eq!(
            names(&list(&["claude", "", "node"])).as_deref(),
            Some(format!("claude{}node", tr("、")).as_str())
        );
        let many = names(&list(&["a", "b", "c", "d"])).unwrap();
        assert!(many.starts_with('a') && !many.contains('d'), "{many}");
    }

    #[test]
    fn 知道程序名时写进说明() {
        let (_, text, ok) = texts("web", "终端 1", false, Some("claude".into()));
        assert!(text.contains("claude") && text.contains("web"), "{text}");
        assert_eq!(ok, tr("结束"));
        let (_, text, ok) = texts("web", "终端 1", true, None);
        assert!(
            !text.contains("claude") && text.contains("终端 1"),
            "{text}"
        );
        assert_eq!(ok, tr("重启"));
    }

    #[test]
    fn 没有仓库的不写在哪个仓库() {
        for restart in [false, true] {
            for programs in [None, Some("claude".to_string())] {
                let (_, text, _) = texts("", "夜间自检", restart, programs);
                assert!(
                    text.contains("终端「夜间自检」") && !text.contains("  "),
                    "{text}"
                );
            }
        }
    }
}
