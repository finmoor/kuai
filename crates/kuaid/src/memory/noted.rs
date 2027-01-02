//! 对话里写记忆的那一步：程序用 `memory_save`，或者 Claude Code 往 [`super::claude`] 那个目录里写，都换成一条「已写入
//! 记忆」（[`Body::Noted`]），界面上画成一行，点开看那一条。
//!
//! 点开时照写着的项目找，不照 AI 现在的目录：它 `cd` 进别的仓库（子模块、嵌套的仓库）以后，那里是另一个项目。Claude Code
//! 写的从路径看得出；别家的由界面照会话启动时的目录找，凭条就是照它定的。这里拿着会话的锁，不能去问 [`crate::projects`]。

use fr_core::agent::{Body, EditOp, FileEdit, Item, ItemStatus, ToolClass};
use fr_core::memory::{INDEX, Note, WIRE, is_name};
use serde_json::Value;

use super::Memory;

impl Memory {
    pub(super) fn noted(&self, item: &mut Item) {
        if item.status != ItemStatus::Done {
            return;
        }
        let found = match &item.body {
            Body::Tool {
                name,
                class: ToolClass::Mcp | ToolClass::Other,
                target,
                input,
                output,
                ..
            } => saved(&[name, target], input, output)
                .map(|(name, about)| (name, about, String::new())),
            // 一次只写一条
            Body::Edit { files, .. } if files.len() == 1 && files[0].op != EditOp::Delete => {
                self.wrote(&files[0])
            }
            _ => None,
        };
        if let Some((name, about, project)) = found {
            let about = match about.trim() {
                "" => name.clone(),
                about => about.to_string(),
            };
            item.body = Body::Noted {
                name,
                about,
                project,
            };
        }
    }

    /// Claude Code 写进它那份目录里的一条：名称、说明、哪个项目。索引、别处的文件不算。
    fn wrote(&self, file: &FileEdit) -> Option<(String, String, String)> {
        let plain = |text: &str| {
            let text = text.replace('\\', "/");
            match cfg!(windows) {
                true => text.to_lowercase(),
                false => text,
            }
        };
        let root = plain(&self.root.to_string_lossy());
        let path = plain(&file.path);
        let (id, rest) = (path.strip_prefix(&*root)?.strip_prefix('/')?).split_once('/')?;
        let stem = rest.strip_prefix("claude/")?.strip_suffix(".md")?;
        if stem.contains('/') || format!("{stem}.md").eq_ignore_ascii_case(INDEX) {
            return None;
        }
        // 写的时候说明就在文件头上；改一处的找正本
        let new = (file.hunks.iter().flat_map(|hunk| &hunk.lines))
            .filter_map(|line| line.strip_prefix('+'))
            .find_map(|line| line.strip_prefix("description:"));
        let name = fr_core::memory::named(stem);
        let note = || {
            let path = self.root.join(id).join("notes").join(format!("{name}.md"));
            let text = std::fs::read_to_string(path).ok()?;
            Some(Note::read(&name, &text).about)
        };
        let about = match new {
            Some(line) => line.trim().trim_matches(['"', '\'']).to_string(),
            None => note().unwrap_or_default(),
        };
        is_name(&name).then(|| (name, about, id.to_string()))
    }
}

/// 用的是记忆的 `memory_save`，写成了：名称在答的话里（「Saved deploy (rev …)」）。
fn saved(called: &[&String], input: &str, output: &str) -> Option<(String, String)> {
    if !(called.iter()).any(|name| name.contains(WIRE) && name.ends_with("memory_save")) {
        return None;
    }
    let (_, rest) = output.split_once("Saved ")?;
    let (name, _) = rest.split_once(" (rev ")?;
    let input: Value = serde_json::from_str(input).unwrap_or_default();
    Some((name.to_string(), word(&input, "description"))).filter(|(name, _)| is_name(name))
}

/// 参数里的 `key`：有的程序在外面再包一层。
fn word(input: &Value, key: &str) -> String {
    match input.get(key).and_then(Value::as_str) {
        Some(text) => text.to_string(),
        None => (input.as_object().into_iter().flatten())
            .map(|(_, inside)| match inside {
                Value::String(text) => word(&serde_json::from_str(text).unwrap_or_default(), key),
                inside => word(inside, key),
            })
            .find(|text| !text.is_empty())
            .unwrap_or_default(),
    }
}
