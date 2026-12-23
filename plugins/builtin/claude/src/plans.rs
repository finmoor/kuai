//! 计划存在哪个文件。确认计划时提示行上写着它，窗口窄的时候只剩一截，照看得见的去找。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// `shown` 是屏幕上写的：`~/.claude/plans/x.md`；放不下的中间、开头写成「…」（`~\AppData\Loc…\x.md`、
/// `…ing-owl.md`），到存计划的目录里找名字对得上的，不止一个的取最近改过的。`dir` 是配置目录，`cwd` 是
/// 会话的目录。
pub fn find(shown: &str, dir: &Path, cwd: &Path) -> Option<PathBuf> {
    let Some((_, tail)) = shown.rsplit_once('…') else {
        let path = match shown
            .strip_prefix(['~'])
            .map(|rest| rest.strip_prefix(['/', '\\']))
        {
            Some(Some(rest)) => PathBuf::from(fr_core::dir::home()).join(rest),
            _ => cwd.join(shown),
        };
        return path.is_file().then_some(path);
    };
    // 名字前面还看得见分隔的，名字是全的
    let whole = tail.contains(['/', '\\']);
    let name = tail.rsplit(['/', '\\']).next()?;
    if name.strip_suffix(".md").is_none_or(str::is_empty) {
        return None;
    }
    let mut found: Option<(SystemTime, PathBuf)> = None;
    for entry in (folders(dir, cwd).iter())
        .flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten())
    {
        let Ok(entry) = entry else { continue };
        let file = entry.file_name().to_string_lossy().into_owned();
        let same = match whole {
            true => file == name,
            false => file.ends_with(name),
        };
        let Some(at) = same
            .then(|| entry.metadata().ok()?.modified().ok())
            .flatten()
        else {
            continue;
        };
        if found.as_ref().is_none_or(|(before, _)| at > *before) {
            found = Some((at, entry.path()));
        }
    }
    found.map(|(_, path)| path)
}

/// 存计划的目录：设置里的 `plansDirectory`（相对会话的目录），和默认的 `plans`。
fn folders(dir: &Path, cwd: &Path) -> Vec<PathBuf> {
    let settings = [
        cwd.join(".claude/settings.local.json"),
        cwd.join(".claude/settings.json"),
        dir.join("settings.json"),
    ];
    let set = settings.iter().find_map(|file| {
        let text = std::fs::read_to_string(file).ok()?;
        let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(settings["plansDirectory"].as_str()?.to_string())
    });
    let mut out: Vec<PathBuf> = set.map(|set| cwd.join(set)).into_iter().collect();
    out.push(dir.join("plans"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 照屏幕上写的找计划的文件() {
        let base = std::env::temp_dir().join(format!("kuai-plans-{}", std::process::id()));
        let (dir, cwd) = (base.join("config"), base.join("work"));
        for folder in ["config/plans", "work/.claude", "work/design"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        let write = |path: &Path| std::fs::write(path, "# Plan").unwrap();
        let (owl, other) = (
            dir.join("plans/sleepy-owl.md"),
            dir.join("plans/wise-owl.md"),
        );
        write(&owl);
        let find = |shown: &str| find(shown, &dir, &cwd);

        // 写全了的、相对会话目录的
        assert_eq!(find(&owl.to_string_lossy()), Some(owl.clone()));
        write(&cwd.join("design/a.md"));
        assert_eq!(find("design/a.md"), Some(cwd.join("design/a.md")));
        // 中间省略的名字是全的，开头省略的只剩结尾
        assert_eq!(find(r"~\AppData\Loc…\sleepy-owl.md"), Some(owl.clone()));
        assert_eq!(find("…eepy-owl.md"), Some(owl.clone()));
        assert_eq!(find("~/…/py-owl.md"), None);
        assert_eq!(find("….md"), None);
        // 几个都对得上：最近改过的
        write(&other);
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(find("…-owl.md"), Some(other));
        // 设置里另指了目录
        std::fs::write(
            cwd.join(".claude/settings.json"),
            r#"{"plansDirectory":"./design"}"#,
        )
        .unwrap();
        assert_eq!(find("…/a.md"), Some(cwd.join("./design").join("a.md")));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
