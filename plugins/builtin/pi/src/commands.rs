//! 「/」菜单里列的：pi 自己的几个命令、提示词模板、技能。只看文件，不起 pi 问：那会带起扩展和 MCP。
//!
//! - 提示词模板：`prompts/*.md`，文件名是命令名。在配置目录里、工作目录的 `.pi/` 里。
//! - 技能：带 `SKILL.md` 的目录，敲 `/skill:名字` 用。在配置目录的 `skills/`、`~/.agents/skills/` 里，工作目录的
//!   `.pi/skills/`、从工作目录往上到仓库根的各个 `.agents/skills/` 里。放着单个 `.md` 的也算，要写着 `description`。
//!
//! 同名的照先后留头一个：项目里的在前。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use fr_core::agent::Command;
use fr_core::worktree::same_path;
use fr_plugin::proto::Ctx;
use serde_json::Value;

use crate::sessions::{agent_dir, home};

/// pi 自己的：在对话里用得上的几个，说明是程序自己写的
const OWN: [(&str, &str, &str); 4] = [
    (
        "compact",
        "Manually compact the session context",
        "[instructions]",
    ),
    ("name", "Set session display name", "[name]"),
    ("new", "Start a new session", ""),
    (
        "reload",
        "Reload keybindings, extensions, skills, prompts, themes, and context files",
        "",
    ),
];
/// 技能最多往下找这么多层：目录联接可能绕成一圈
const DEEP: usize = 8;
/// 模板没写说明的，取正文第一行的这么多字
const FIRST: usize = 60;

/// 要算上里面的命令的工作目录。主目录不算（不知道在哪个目录里时给的是它），说过不信任的 pi 不读里面的。
pub fn project(ctx: &Ctx) -> Option<&Path> {
    let cwd = Some(&*ctx.cwd).filter(|cwd| !cwd.is_empty() && !same_path(cwd, &home(ctx)))?;
    let text = std::fs::read(agent_dir(ctx).join("trust.json")).unwrap_or_default();
    let known: Value = serde_json::from_slice(&text).unwrap_or_default();
    let known = known.as_object().cloned().unwrap_or_default();
    // 照最近的一层说的
    let told = Path::new(cwd).ancestors().find_map(|dir| {
        let same = |path: &str| same_path(path, &dir.to_string_lossy());
        (known.iter()).find_map(|(path, told)| told.as_bool().filter(|_| same(path)))
    });
    (told != Some(false)).then_some(Path::new(cwd))
}

/// `project` 是工作目录；`skills`：技能能当命令敲。
pub fn all(ctx: &Ctx, project: Option<&Path>, skills: bool) -> Vec<Command> {
    let own = OWN.map(|(name, detail, hint)| Command {
        name: name.into(),
        detail: detail.into(),
        hint: hint.into(),
        skill: false,
    });
    let config = agent_dir(ctx);
    let inside = project.map(|dir| dir.join(".pi"));
    let mut found: Vec<Command> = own.into();
    for dir in inside.iter().chain([&config]) {
        found.extend(templates(&dir.join("prompts")));
    }
    if skills {
        // 直接放着的 `.md`，pi 自己的目录里算，`.agents` 里要在下一层才算
        let mut look = |dir: &Path, own: bool| gather(&dir.join("skills"), own, own, 0, &mut found);
        inside.iter().for_each(|dir| look(dir, true));
        let above = || project.into_iter().flat_map(Path::ancestors);
        let root = above().find(|dir| dir.join(".git").exists());
        // 不在仓库里的一直到最上面
        above()
            .take_while(|dir| root.is_none_or(|root| dir.starts_with(root)))
            .for_each(|dir| look(&dir.join(".agents"), false));
        look(&config, true);
        look(&Path::new(&home(ctx)).join(".agents"), false);
    }
    let mut seen = HashSet::new();
    found.retain(|one| seen.insert(one.name.clone()));
    found
}

/// 一个目录下的各项，照名字排；隐藏的不看。
fn listed(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut paths: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
    paths.retain(|path| {
        !path
            .file_name()
            .is_some_and(|name| name.as_encoded_bytes()[0] == b'.')
    });
    paths.sort();
    paths
}

fn markdown(path: &Path) -> bool {
    path.extension().is_some_and(|end| end == "md") && path.is_file()
}

fn templates(dir: &Path) -> Vec<Command> {
    let files = listed(dir).into_iter().filter(|path| markdown(path));
    files
        .filter_map(|path| {
            let (mut told, body) = front(&std::fs::read_to_string(&path).ok()?);
            let first = || {
                let line = body.lines().find(|line| !line.trim().is_empty());
                let line = line.unwrap_or_default();
                let short: String = line.chars().take(FIRST).collect();
                match short.len() < line.len() {
                    true => format!("{short}..."),
                    false => short,
                }
            };
            Some(Command {
                name: path.file_stem()?.to_string_lossy().into(),
                detail: told.remove("description").unwrap_or_else(first),
                hint: told.remove("argument-hint").unwrap_or_default(),
                skill: false,
            })
        })
        .collect()
}

/// `dir` 下的技能放进 `found`。`loose`：直接放着的 `.md` 也算，下一层的照 `!own`。
fn gather(dir: &Path, own: bool, loose: bool, deep: usize, found: &mut Vec<Command>) {
    let declared = dir.join("SKILL.md");
    if declared.is_file() {
        return found.extend(skill(&declared));
    }
    for path in listed(dir) {
        if loose && markdown(&path) {
            found.extend(skill(&path));
        } else if deep < DEEP && path.is_dir() && !path.ends_with("node_modules") {
            gather(&path, own, !own, deep + 1, found);
        }
    }
}

/// 没写说明的 pi 不收。
fn skill(file: &Path) -> Option<Command> {
    let (mut told, _) = front(&std::fs::read_to_string(file).ok()?);
    let detail = told.remove("description")?;
    let name = told.remove("name").or_else(|| {
        let dir = file.parent()?.file_name()?;
        Some(dir.to_string_lossy().into())
    })?;
    // 在 pi 里是 `/` 打头的命令，不进 `$` 菜单
    Some(Command {
        name: format!("skill:{name}"),
        detail,
        ..Command::default()
    })
}

/// 开头两行 `---` 之间写的（YAML）和后面的正文。只要一层的 `键: 字`：引号、`>`、`|`、折行的认得；空的不要。
fn front(text: &str) -> (HashMap<String, String>, String) {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let parts = text.strip_prefix("---\n");
    let Some((head, body)) = parts.and_then(|rest| rest.split_once("\n---")) else {
        return (HashMap::new(), text);
    };
    let mut told: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in head.lines() {
        match line.split_once(':') {
            Some((key, value)) if !line.starts_with([' ', '\t', '#', '-']) => {
                told.push((key.trim(), vec![value.trim()]));
            }
            _ => {
                if let Some((_, more)) = told.last_mut() {
                    more.push(line.trim());
                }
            }
        }
    }
    let told = told.into_iter().filter_map(|(key, lines)| {
        let value = match lines[0].chars().next() {
            Some('|') => lines[1..].join("\n"),
            Some('>') => lines[1..].join(" "),
            _ => plain(&lines.join(" ")),
        };
        let value = value.trim();
        (!value.is_empty()).then(|| (key.to_string(), value.to_string()))
    });
    (told.collect(), body.to_string())
}

/// 一个字的写法：去掉引号、注释。
fn plain(text: &str) -> String {
    let text = text.trim();
    match text.chars().next() {
        Some('"') => serde_json::from_str(text).unwrap_or_else(|_| text.trim_matches('"').into()),
        Some('\'') => text.trim_matches('\'').replace("''", "'"),
        _ => text.split(" #").next().unwrap_or_default().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::temp;

    fn put(dir: &Path, path: &str, text: &str) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn names(commands: &[Command]) -> Vec<&str> {
        commands[OWN.len()..].iter().map(|one| &*one.name).collect()
    }

    #[test]
    fn 模板_技能_各处的都列_同名的项目里的在前() {
        let home = temp("commands");
        let config = home.join(".pi/agent");
        put(
            &config,
            "prompts/review.md",
            "---\ndescription: Review staged git changes\nargument-hint: \"[focus]\"\n---\nReview.",
        );
        put(&config, "prompts/plain.md", "\nLook at it\nmore");
        put(&config, "prompts/deep/no.md", "不看下一层");
        put(
            &config,
            "skills/pdf/SKILL.md",
            "---\nname: pdf-tools\ndescription: >\n  Read\n  PDFs.\n---\n# x",
        );
        put(
            &config,
            "skills/note.md",
            "---\nname: note\ndescription: 'It''s a note' \n---\n",
        );
        put(&config, "skills/README.md", "没有说明的不是");
        put(
            &home,
            ".agents/skills/mine/SKILL.md",
            "---\ndescription: Mine # 注释\n---\n",
        );
        put(
            &home,
            ".agents/skills/none/SKILL.md",
            "---\nname: none\n---\n",
        );
        put(
            &home,
            ".agents/skills/loose.md",
            "---\ndescription: x\n---\n",
        );
        let ctx = |cwd: &Path| Ctx {
            home: home.to_string_lossy().into(),
            cwd: cwd.to_string_lossy().into(),
            // 不照跑测试的人设的
            env: [(
                "PI_CODING_AGENT_DIR".into(),
                config.to_string_lossy().into(),
            )]
            .into(),
            ..Ctx::default()
        };
        // 在主目录里：不知道是哪个项目
        assert_eq!(project(&ctx(&home)), None);
        let got = all(&ctx(&home), None, true);
        assert_eq!(
            names(&got),
            [
                "plain",
                "review",
                "skill:note",
                "skill:pdf-tools",
                "skill:mine"
            ]
        );
        let own = &got[OWN.len()..];
        assert_eq!(own[0].detail, "Look at it");
        assert_eq!(
            (&*own[1].detail, &*own[1].hint),
            ("Review staged git changes", "[focus]")
        );
        assert_eq!(own[2].detail, "It's a note");
        assert_eq!(own[3].detail, "Read PDFs.");
        assert_eq!(own[4].detail, "Mine");
        assert!(got.iter().all(|one| !one.skill));
        // 设置里关了技能命令
        assert_eq!(names(&all(&ctx(&home), None, false)), ["plain", "review"]);

        let repo = home.join("work/demo");
        let deep = repo.join("src");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        put(
            &deep,
            ".pi/prompts/review.md",
            "---\ndescription: 这个项目的\n---\n",
        );
        put(
            &deep,
            ".pi/skills/own/SKILL.md",
            "---\ndescription: own\n---\n",
        );
        put(
            &repo,
            ".agents/skills/team/SKILL.md",
            "---\ndescription: team\n---\n",
        );
        // 仓库外面的不算
        put(
            &home,
            "work/.agents/skills/out/SKILL.md",
            "---\ndescription: out\n---\n",
        );
        let there = ctx(&deep);
        assert_eq!(project(&there), Some(&*deep));
        let got = all(&there, project(&there), true);
        let want = [
            "review",
            "plain",
            "skill:own",
            "skill:team",
            "skill:note",
            "skill:pdf-tools",
            "skill:mine",
        ];
        assert_eq!(names(&got), want);
        assert_eq!(got[OWN.len()].detail, "这个项目的");
        // 说过不信任的（照最近的一层）
        let trust = |dir: &Path, told: bool| {
            let told = serde_json::json!({ (dir.to_string_lossy()): told });
            put(&config, "trust.json", &told.to_string());
        };
        trust(&repo, false);
        assert_eq!(project(&there), None);
        trust(&repo, true);
        assert!(project(&there).is_some());
    }
}
