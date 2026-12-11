//! 给 AI 程序的 kuai 技能：一份 `SKILL.md`，写进程序读技能的目录（`~/.claude/skills` 这样的）下的
//! `kuai/`，程序照它使用 `kuai` 命令。内容随 kuaid 一起发（kuaid 的 `skill`），这里是接口的形状、
//! 装在哪的记录和标记，kuaid 和卸载程序共用。
//!
//! 只动自己装的：`kuai/` 里有 [`MARKER`] 才算 Kuai 装的；别人放的同名目录不覆盖、不删。装在哪些
//! 目录记在 [`path`]（和任务文件同一个目录），kuaid 启动时把记着的换成这一版的内容；Windows 上卸载
//! Kuai 时照它删掉（[`remove_all`]）。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tf;

/// 技能的名字，也是装在技能目录下的子目录名。
pub const NAME: &str = "kuai";
/// 技能的正文。
pub const FILE: &str = "SKILL.md";
/// 标记：这个 `kuai/` 是 Kuai 装的。内容是 [`Marker`]
pub const MARKER: &str = ".kuai-skill";
/// 记录的文件名，和仓库列表（`workspaces.json`）放在同一个目录里。
const RECORDS: &str = "skills.json";

/// 平时用的记录文件。
pub fn path() -> PathBuf {
    crate::store::dir().join(RECORDS)
}

/// 装在哪些技能目录（[`path`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Records {
    #[serde(default)]
    pub dirs: Vec<Record>,
}

/// 装过的一个技能目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// 技能目录（`kuai/` 的上一级），绝对路径
    pub dir: String,
    /// 装的是哪种语言（`zh`、`en`）：更新时照旧
    #[serde(default)]
    pub lang: String,
}

impl Records {
    /// 读记录；没有文件是空的，读不了、格式不对报错。
    pub fn load(path: &Path) -> Result<Records> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Records::default()),
            Err(err) => {
                return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
            }
        };
        serde_json::from_str(&text).with_context(|| tf!("无法读取 {path}", path = path.display()))
    }

    /// 写记录：先写临时文件再换上去。
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context(tr("状态文件的路径无效"))?;
        std::fs::create_dir_all(dir)
            .with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_string_pretty(self)?)
            .with_context(|| tf!("无法写入 {path}", path = temp.display()))?;
        std::fs::rename(&temp, path).with_context(|| tf!("无法写入 {path}", path = path.display()))
    }

    /// 记下（同一个目录只记一条，语言换成新的）。
    pub fn put(&mut self, dir: &str, lang: &str) {
        let key = dir_key(Path::new(dir));
        self.dirs
            .retain(|record| dir_key(Path::new(&record.dir)) != key);
        self.dirs.push(Record {
            dir: dir.to_string(),
            lang: lang.to_string(),
        });
    }

    /// 去掉这个目录的记录。
    pub fn forget(&mut self, dir: &str) {
        let key = dir_key(Path::new(dir));
        self.dirs
            .retain(|record| dir_key(Path::new(&record.dir)) != key);
    }

    pub fn find(&self, dir: &str) -> Option<&Record> {
        let key = dir_key(Path::new(dir));
        (self.dirs.iter()).find(|record| dir_key(Path::new(&record.dir)) == key)
    }
}

/// 标记文件里写的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    /// 装的是哪一版（kuaid 的版本）
    pub version: String,
    #[serde(default)]
    pub lang: String,
}

/// 技能目录下的 `kuai/` 现在怎么样。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    /// 没有
    #[default]
    Absent,
    /// Kuai 装的，内容是这一版的
    Installed,
    /// Kuai 装的，内容不是这一版的（更新失败、别的 kuaid 装的）
    Outdated,
    /// 有别人放的 `kuai`：不覆盖、不删
    Foreign,
    /// 更新的 kuaid 加的
    #[serde(other)]
    Other,
}

/// 看技能目录 `dir` 下的 `kuai/`：是不是 Kuai 装的、是不是这一版的内容。`current` 按语言给出这一版的
/// 正文（标记里写的语言）。是 Kuai 装的还回标记。链接（目录联接、符号链接）不跟过去，算别人的；
/// 标记、正文换成了链接（链到用户自己维护的文件）的也算别人的：写、删都不跟过去；空目录算没有。
pub fn look(dir: &Path, current: impl Fn(&str) -> String) -> (SkillState, Option<Marker>) {
    let target = dir.join(NAME);
    let Ok(meta) = std::fs::symlink_metadata(&target) else {
        return (SkillState::Absent, None);
    };
    if meta.file_type().is_symlink() || !meta.is_dir() || is_link(&target) {
        return (SkillState::Foreign, None);
    }
    let (marker_path, file) = (target.join(MARKER), target.join(FILE));
    if [&marker_path, &file]
        .iter()
        .any(|path| plain_file(path) == Some(false))
    {
        return (SkillState::Foreign, None);
    }
    let marker = std::fs::read_to_string(&marker_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Marker>(&text).ok());
    let Some(marker) = marker else {
        let empty = std::fs::read_dir(&target).is_ok_and(|mut list| list.next().is_none());
        return match empty {
            true => (SkillState::Absent, None),
            false => (SkillState::Foreign, None),
        };
    };
    let written = std::fs::read_to_string(&file).unwrap_or_default();
    let state = match written == current(&marker.lang) {
        true => SkillState::Installed,
        false => SkillState::Outdated,
    };
    (state, Some(marker))
}

/// Windows 的目录联接：`symlink_metadata` 不当它是符号链接。
#[cfg(windows)]
fn is_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    // FILE_ATTRIBUTE_REPARSE_POINT
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_attributes() & 0x400 != 0)
}

#[cfg(not(windows))]
fn is_link(_: &Path) -> bool {
    false
}

/// 是普通文件（不是链接、目录）；不存在是 None。
fn plain_file(path: &Path) -> Option<bool> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some(meta.is_file() && !meta.file_type().is_symlink() && !is_link(path))
}

/// 写进技能目录 `dir`：`kuai/` 下的正文 `text` 和标记。别人放的 `kuai` 报错，不覆盖；目录没有就建。
/// 先写标记再写正文：中途失败的下次还认得是自己装的，照样更新。
pub fn write(dir: &Path, text: &str, marker: &Marker) -> Result<()> {
    if look(dir, |_| String::new()).0 == SkillState::Foreign {
        anyhow::bail!(
            "{}",
            tf!(
                "{dir} 中已有其他 kuai 技能，未覆盖",
                dir = dir.join(NAME).display()
            )
        );
    }
    let target = dir.join(NAME);
    std::fs::create_dir_all(&target)
        .with_context(|| tf!("无法创建 {path}", path = target.display()))?;
    let marker_path = target.join(MARKER);
    std::fs::write(&marker_path, serde_json::to_string_pretty(marker)?)
        .with_context(|| tf!("无法写入 {path}", path = marker_path.display()))?;
    let file = target.join(FILE);
    std::fs::write(&file, text).with_context(|| tf!("无法写入 {path}", path = file.display()))
}

/// 从技能目录 `dir` 删掉 Kuai 装的 `kuai/`：只删自己写的正文和标记，用户后来放进去的文件留着，
/// `kuai/` 空了才删。没有的不算错；别人放的报错，不删。
pub fn remove(dir: &Path) -> Result<()> {
    match look(dir, |_| String::new()).0 {
        SkillState::Absent => Ok(()),
        SkillState::Foreign | SkillState::Other => anyhow::bail!(
            "{}",
            tf!(
                "{dir} 不是 Kuai 安装的，未删除",
                dir = dir.join(NAME).display()
            )
        ),
        SkillState::Installed | SkillState::Outdated => {
            let target = dir.join(NAME);
            // 先删正文再删标记：中途失败的下次还认得是自己装的
            for name in [FILE, MARKER] {
                let path = target.join(name);
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(err)
                            .with_context(|| tf!("无法删除 {path}", path = path.display()));
                    }
                }
            }
            let empty = std::fs::read_dir(&target).is_ok_and(|mut list| list.next().is_none());
            if empty {
                std::fs::remove_dir(&target)
                    .with_context(|| tf!("无法删除 {path}", path = target.display()))?;
            }
            Ok(())
        }
    }
}

/// 卸载 Kuai 时：删掉记录里各目录下 Kuai 装的技能，再删记录。返回删了几个；删不了的跳过。
pub fn remove_all(records: &Path) -> usize {
    let Ok(list) = Records::load(records) else {
        return 0;
    };
    let removed = (list.dirs.iter())
        .filter(|record| {
            let dir = Path::new(&record.dir);
            look(dir, |_| String::new()).1.is_some() && remove(dir).is_ok()
        })
        .count();
    let _ = std::fs::remove_file(records);
    removed
}

/// 比较两个技能目录是不是同一个用的键：解析到真实的目录（链接跟过去；不存在的部分照写），Windows 上
/// 不分大小写、斜杠统一成 `/`；别的系统上反斜杠是名字里的字，照原样。几个预设读的目录经链接是同一个
/// 时只列一行（`~/.agents/skills` 链到 `~/.claude/skills`）。
pub fn dir_key(path: &Path) -> String {
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    while std::fs::symlink_metadata(&existing).is_err() {
        match existing.file_name() {
            Some(name) => rest.push(name.to_os_string()),
            None => break,
        }
        if !existing.pop() {
            break;
        }
    }
    let mut real = std::fs::canonicalize(&existing).unwrap_or(existing);
    for name in rest.iter().rev() {
        real.push(name);
    }
    let text = real.to_string_lossy();
    if !cfg!(windows) {
        let trimmed = text.trim_end_matches('/');
        return match trimmed.is_empty() {
            true => "/".to_string(),
            false => trimmed.to_string(),
        };
    }
    let text = text.replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    text.trim_end_matches('/').to_lowercase()
}

/// `skill.list` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillList {
    /// 这一版技能的版本（常驻进程的版本）
    pub version: String,
    pub items: Vec<SkillDir>,
}

/// 一个技能目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDir {
    /// 技能目录（装在它下面的 `kuai/`），绝对路径，Windows 上用 `/`。推不出来时是空的，原因在
    /// `error`
    pub dir: String,
    /// 读这个目录的预设（名称），按预设的先后；空的是手动添加的
    #[serde(default)]
    pub presets: Vec<String>,
    #[serde(default)]
    pub state: SkillState,
    /// 装着的是哪一版（Kuai 装的才有）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// 装的是哪种语言（Kuai 装的才有）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lang: String,
    /// 推不出目录的原因（预设命令里的 `CLAUDE_CONFIG_DIR` 展开不了）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// `skill.install` 的参数：`dir`、`preset` 给一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallAsk {
    /// 技能目录：绝对路径，或以 `~` 开头（这台主机的主目录）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 预设的编号或名称：装到它的命令读的目录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset: String,
    /// `zh`、`en`；空着按这次连接的语言
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lang: String,
}

/// `skill.uninstall` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallAsk {
    pub dir: String,
}

/// `skill.show` 的参数：哪种语言的正文；空着按这次连接的语言。回 `{text}`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowAsk {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lang: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fr-skill-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn marker(version: &str) -> Marker {
        Marker {
            version: version.into(),
            lang: "zh".into(),
        }
    }

    #[test]
    fn 装上_认得是这一版_换了内容算旧版() {
        let dir = temp("install");
        assert_eq!(look(&dir, |_| "a".into()).0, SkillState::Absent);
        write(&dir, "a", &marker("1.0.0")).unwrap();
        let (state, found) = look(&dir, |_| "a".into());
        assert_eq!(state, SkillState::Installed);
        assert_eq!(found.unwrap().version, "1.0.0");
        assert_eq!(look(&dir, |_| "b".into()).0, SkillState::Outdated);
        // 再装一次是更新
        write(&dir, "b", &marker("1.1.0")).unwrap();
        assert_eq!(look(&dir, |_| "b".into()).0, SkillState::Installed);
        remove(&dir).unwrap();
        assert!(!dir.join(NAME).exists());
        assert!(dir.exists(), "技能目录本身留着");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 别人放的_kuai_不覆盖不删() {
        let dir = temp("foreign");
        std::fs::create_dir_all(dir.join(NAME)).unwrap();
        // 空目录算没有，可以装
        assert_eq!(look(&dir, |_| "a".into()).0, SkillState::Absent);
        std::fs::write(dir.join(NAME).join(FILE), "别人的").unwrap();
        assert_eq!(look(&dir, |_| "a".into()).0, SkillState::Foreign);
        assert!(write(&dir, "a", &marker("1.0.0")).is_err());
        assert!(remove(&dir).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join(NAME).join(FILE)).unwrap(),
            "别人的"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 记录_同一个目录只记一条() {
        let dir = temp("records");
        let path = dir.join("skills.json");
        let mut records = Records::load(&path).unwrap();
        assert!(records.dirs.is_empty());
        let skills = dir.join("skills");
        let text = skills.to_string_lossy().into_owned();
        records.put(&text, "zh");
        records.put(&format!("{text}/"), "en");
        assert_eq!(records.dirs.len(), 1);
        assert_eq!(records.dirs[0].lang, "en");
        records.save(&path).unwrap();
        let loaded = Records::load(&path).unwrap();
        assert_eq!(loaded, records);
        assert!(loaded.find(&text).is_some());
        let mut loaded = loaded;
        loaded.forget(&text);
        assert!(loaded.dirs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 卸载时只删自己装的() {
        let dir = temp("remove-all");
        let (mine, theirs, gone) = (dir.join("a"), dir.join("b"), dir.join("c"));
        write(&mine, "a", &marker("1.0.0")).unwrap();
        std::fs::create_dir_all(theirs.join(NAME)).unwrap();
        std::fs::write(theirs.join(NAME).join(FILE), "别人的").unwrap();
        let path = dir.join("skills.json");
        let mut records = Records::default();
        for skills in [&mine, &theirs, &gone] {
            records.put(&skills.to_string_lossy(), "zh");
        }
        records.save(&path).unwrap();
        assert_eq!(remove_all(&path), 1);
        assert!(!mine.join(NAME).exists());
        assert!(theirs.join(NAME).join(FILE).exists());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 目录的键_不存在的部分照写() {
        let dir = temp("key");
        let a = dir.join("x").join("skills");
        assert!(dir_key(&a).ends_with("/x/skills"));
        assert_eq!(dir_key(&a), dir_key(&dir.join("x").join("skills").join("")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 卸载只删自己写的_用户放进去的留着() {
        let dir = temp("keep-own");
        write(&dir, "a", &marker("1.0.0")).unwrap();
        std::fs::write(dir.join(NAME).join("notes.md"), "用户的").unwrap();
        remove(&dir).unwrap();
        let target = dir.join(NAME);
        assert!(!target.join(FILE).exists());
        assert!(!target.join(MARKER).exists());
        assert_eq!(
            std::fs::read_to_string(target.join("notes.md")).unwrap(),
            "用户的"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn 正文换成链接的算别人的_不写不删() {
        let dir = temp("linked-file");
        write(&dir, "a", &marker("1.0.0")).unwrap();
        let source = dir.join("my-skill.md");
        std::fs::write(&source, "用户维护的").unwrap();
        let file = dir.join(NAME).join(FILE);
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&source, &file).unwrap();
        assert_eq!(look(&dir, |_| "a".into()).0, SkillState::Foreign);
        assert!(write(&dir, "b", &marker("1.1.0")).is_err());
        assert!(remove(&dir).is_err());
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "用户维护的");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn 目录的键_反斜杠是名字里的字() {
        let dir = temp("backslash");
        let one = dir.join(r"a\b");
        let two = dir.join("a").join("b");
        assert_ne!(dir_key(&one), dir_key(&two));
        assert!(dir_key(&one).ends_with(r"/a\b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn 目录的键_链接到同一个目录算一个() {
        let dir = temp("link");
        let real = dir.join("claude").join("skills");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("agents")).unwrap();
        assert_eq!(dir_key(&dir.join("agents")), dir_key(&real));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
