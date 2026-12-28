//! Claude Code 的 mod 在它界面里画的横条、面板，和上下文的明细（形状见 [`fr_core::mods`]）。
//!
//! 屏幕上看得到横条，可分不清哪几行是谁画的、一块块怎么排，所以请 Claude Code 自己说：起它时带上 Kuai 的
//! 小 mod（`claude_mod/`，`--plugin-dir`，见 [`crate::hooks`]），它把别的 mod 画的树和 `/context` 的数照原样
//! 写进 `~/.kuai/mods/<会话>.<哪一份>.json`，这里读。它只看不改，不发请求，不进对话。
//!
//! 版本旧、被用户或组织停用了 mod 的，文件一直没有，对话页就没有这几样。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fr_core::agent::Context;
use fr_core::mods::{self, Node, Pane, PaneView, Usage};
use serde_json::Value;

use crate::about::Told;

/// 小 mod 的三个文件
const FILES: [(&str, &str); 3] = [
    (
        ".claude-plugin/plugin.json",
        include_str!("claude_mod/.claude-plugin/plugin.json"),
    ),
    (
        "hooks/hooks.json",
        include_str!("claude_mod/hooks/hooks.json"),
    ),
    (
        "hooks/register.js",
        include_str!("claude_mod/hooks/register.js"),
    ),
];
/// 一份文件最多读这么多
const MOST: u64 = 2 * 1024 * 1024;
/// 横条写成 JSON 最多这么长：它跟着会话的状态一起发，变一次发一次
const BAND: usize = 24 * 1024;
/// 这么久没变的文件是早就结束的会话留下的
const STALE: Duration = Duration::from_secs(7 * 24 * 3600);

/// 会话的三份文件写在哪。小 mod 照自己的位置找它（`<kuai>/hooks/claude-mod` 的上两层）。
fn folder() -> PathBuf {
    crate::dirs::kuai_root().join("mods")
}

/// 把小 mod 放好（`hooks` 是 `~/.kuai/hooks`），返回它的目录；写不了的是 None，不带它。
pub fn install(hooks: &Path) -> Option<PathBuf> {
    let dir = hooks.join("claude-mod");
    for (name, text) in FILES {
        let path = dir.join(name);
        let text = text.replace("\r\n", "\n");
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            continue;
        }
        std::fs::create_dir_all(path.parent()?).ok()?;
        std::fs::write(&path, text).ok()?;
    }
    let folder = hooks.parent()?.join("mods");
    std::fs::create_dir_all(&folder).ok()?;
    sweep(&folder);
    Some(dir)
}

/// 删掉早就结束的会话留下的。
fn sweep(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = (file.metadata().and_then(|meta| meta.modified()).ok())
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|gone| gone > STALE);
        if old {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// 一个会话的那几份：看着文件，变了就读。
#[derive(Default)]
pub struct Drawn {
    /// 三份文件；不看的（不是 Claude Code、没有会话编号）是空的
    paths: Vec<PathBuf>,
    /// 程序是什么时候起的：比它早的是上一次运行留下的
    since: Option<SystemTime>,
    stamps: [Option<SystemTime>; 3],
    band: Vec<Node>,
    panes: Vec<(Pane, Vec<Node>)>,
    usage: Option<Usage>,
    told: Told,
}

impl Drawn {
    /// `started`：程序是什么时候起的（1970 年以来的毫秒数，不知道是 0）。
    pub fn of(term: &str, program: &str, started: u64) -> Drawn {
        Drawn::at(&folder(), term, program, started)
    }

    fn at(folder: &Path, term: &str, program: &str, started: u64) -> Drawn {
        let named =
            !term.is_empty() && term.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let paths = match program == "claude" && named {
            true => (["band", "panes", "context"].iter())
                .map(|name| folder.join(format!("{term}.{name}.json")))
                .collect(),
            false => Vec::new(),
        };
        Drawn {
            paths,
            since: (started > 0).then(|| UNIX_EPOCH + Duration::from_millis(started)),
            ..Drawn::default()
        }
    }

    /// 哪一份变了就读哪一份。
    pub fn look(&mut self) {
        for at in 0..self.paths.len() {
            let path = &self.paths[at];
            let stamp = (std::fs::metadata(path).ok())
                .filter(|meta| meta.len() <= MOST)
                .and_then(|meta| meta.modified().ok())
                .filter(|at| self.since.is_none_or(|since| *at >= since));
            if stamp == self.stamps[at] {
                continue;
            }
            let read = match stamp {
                None => Value::Null,
                // 正好在换、写坏了的：下一次再读
                Some(_) => match (std::fs::read(path).ok())
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                {
                    Some(read) => read,
                    None => continue,
                },
            };
            self.stamps[at] = stamp;
            match at {
                0 => {
                    let band = mods::read_all(&read);
                    let size = serde_json::to_string(&band).map_or(0, |text| text.len());
                    self.band = match size <= BAND {
                        true => band,
                        false => Vec::new(),
                    };
                }
                1 => self.panes = panes(&read),
                _ => {
                    self.usage = Usage::read(&read);
                    self.told = told(&read);
                }
            }
        }
    }

    pub fn band(&self) -> Vec<Node> {
        self.band.clone()
    }

    pub fn panes(&self) -> Vec<Pane> {
        self.panes.iter().map(|(pane, _)| pane.clone()).collect()
    }

    pub fn pane(&self, key: &str) -> Option<PaneView> {
        let (pane, tree) = self.panes.iter().find(|(pane, _)| pane.key == key)?;
        Some(PaneView {
            rev: pane.rev,
            tree: tree.clone(),
        })
    }

    pub fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref()
    }

    /// 明细里顺带知道的：连着哪些 MCP 服务，记忆在哪。
    pub fn told(&self) -> &Told {
        &self.told
    }
}

fn told(read: &Value) -> Told {
    let list = |key: &str| read[key].as_array().map(Vec::as_slice);
    let tools = list("tools").map(|tools| {
        let mut servers: Vec<(String, usize)> = Vec::new();
        for name in tools.iter().filter_map(|tool| tool["server"].as_str()) {
            match servers.iter_mut().find(|(one, _)| one == name) {
                Some((_, count)) => *count += 1,
                None => servers.push((name.to_string(), 1)),
            }
        }
        servers
    });
    let memory = (list("files").unwrap_or_default().iter())
        .filter_map(|file| file["name"].as_str())
        .map(PathBuf::from)
        .find(|path| path.ends_with("memory/MEMORY.md"));
    Told { tools, memory }
}

fn panes(read: &Value) -> Vec<(Pane, Vec<Node>)> {
    (read.as_array().into_iter().flatten())
        .filter_map(|one| {
            let key = one["key"].as_str()?.to_string();
            let title = one["title"].as_str().unwrap_or_default().trim();
            let tree: Vec<Node> = mods::read(&one["tree"]).into_iter().collect();
            let pane = Pane {
                title: match title.is_empty() {
                    true => key.split('/').next().unwrap_or_default().to_string(),
                    false => title.to_string(),
                },
                rev: crate::hooks::fnv(&serde_json::to_vec(&tree).ok()?) >> 11,
                key,
            };
            Some((pane, tree))
        })
        .collect()
}

/// 会话的上下文用量：记录里没写上限的（Claude Code）照明细里的，还没答过话的整个照明细。
pub fn context(recorded: Option<Context>, usage: Option<&Usage>) -> Option<Context> {
    let shown = usage.map(|usage| Context {
        used: usage.used,
        max: usage.max,
    });
    match (recorded, shown) {
        (Some(recorded), Some(shown)) if recorded.max == 0 => Some(Context {
            max: shown.max,
            ..recorded
        }),
        (recorded, shown) => recorded.or(shown),
    }
}

/// 明细里的文件路径写短：在会话目录里的写相对的，在主目录里的写 `~/…`。
pub fn short(usage: &Usage, cwd: &str) -> Usage {
    let home = crate::dirs::home();
    let slashed = |path: &str| path.replace('\\', "/");
    let under = |path: &str, dir: &str| -> Option<String> {
        let dir = slashed(dir);
        let dir = dir.trim_end_matches('/');
        let head = path.get(..dir.len()).filter(|_| !dir.is_empty())?;
        let same = match cfg!(windows) {
            true => head.eq_ignore_ascii_case(dir),
            false => head == dir,
        };
        (path[dir.len()..].strip_prefix('/'))
            .filter(|_| same)
            .map(str::to_string)
    };
    let mut usage = usage.clone();
    for part in &mut usage.parts {
        if part.id != "memory_files" {
            continue;
        }
        for one in &mut part.more {
            let path = slashed(&one.name);
            one.name = under(&path, cwd)
                .or_else(|| under(&path, &home).map(|rest| format!("~/{rest}")))
                .unwrap_or(path);
        }
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuaid-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn 放好小_mod_改过的换回来() {
        let dir = scratch("install");
        let hooks = dir.join("hooks");
        let made = install(&hooks).unwrap();
        let module = made.join("hooks/register.js");
        let text = std::fs::read_to_string(&module).unwrap();
        assert!(text.contains("export const register") && !text.contains('\r'));
        // 文件写到哪：照它自己的位置往上两层找，要和这边读的是同一个目录
        assert!(text.contains("${$.plugin.root}/../../mods/"));
        assert_eq!(
            made.join("../../mods").canonicalize().unwrap(),
            dir.join("mods").canonicalize().unwrap()
        );
        std::fs::write(&module, "坏了").unwrap();
        install(&hooks).unwrap();
        assert_eq!(std::fs::read_to_string(&module).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 看着文件_变了才读_上一次运行留下的不算() {
        let dir = scratch("look");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let line = |text: &str| json!({ "type": "Text", "props": {}, "children": [text] });
        let write = |name: &str, value: &Value| {
            std::fs::write(dir.join(format!("t1.{name}.json")), value.to_string()).unwrap();
        };
        write("band", &json!([line("一行")]));
        // 程序是一小时以后才起的：这份是以前的
        let mut old = Drawn::at(&dir, "t1", "claude", now + 3_600_000);
        old.look();
        assert!(old.band().is_empty());

        let mut drawn = Drawn::at(&dir, "t1", "claude", now - 60_000);
        drawn.look();
        assert_eq!(drawn.band().len(), 1);
        assert!(drawn.panes().is_empty() && drawn.usage().is_none());
        write(
            "panes",
            &json!([{ "key": "dash/main", "title": "Dash", "tree": line("甲") }, { "key": "x/y", "title": "" , "tree": null }]),
        );
        drawn.look();
        let panes = drawn.panes();
        assert_eq!(
            (panes[0].title.as_str(), panes[1].title.as_str()),
            ("Dash", "x")
        );
        let first = drawn.pane("dash/main").unwrap();
        assert_eq!((first.rev, first.tree.len()), (panes[0].rev, 1));
        assert!(drawn.pane("没有").is_none());
        // 画面变了，版本跟着变；网页的数字放得下
        std::thread::sleep(Duration::from_millis(30));
        write(
            "panes",
            &json!([{ "key": "dash/main", "title": "Dash", "tree": line("乙") }]),
        );
        drawn.look();
        assert_ne!(drawn.panes()[0].rev, first.rev);
        assert!(drawn.panes()[0].rev < 1 << 53);
        // 写到一半的不要，手上的留着
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(dir.join("t1.panes.json"), "[{").unwrap();
        drawn.look();
        assert_eq!(drawn.panes().len(), 1);
        std::fs::remove_file(dir.join("t1.band.json")).unwrap();
        drawn.look();
        assert!(drawn.band().is_empty());

        // 别的程序、编号不对的不看
        assert!(Drawn::at(&dir, "t1", "codex", now).paths.is_empty());
        assert!(Drawn::at(&dir, "../t1", "claude", now).paths.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 记录里没写上限的照明细() {
        let of = |used, max| Context { used, max };
        let usage = Usage {
            used: 90,
            max: 600,
            ..Default::default()
        };
        assert_eq!(context(Some(of(100, 0)), Some(&usage)), Some(of(100, 600)));
        assert_eq!(
            context(Some(of(100, 200)), Some(&usage)),
            Some(of(100, 200))
        );
        assert_eq!(context(None, Some(&usage)), Some(of(90, 600)));
        assert_eq!(context(Some(of(100, 0)), None), Some(of(100, 0)));
    }

    #[test]
    fn 明细里的路径写短() {
        let home = crate::dirs::home();
        let detail = |name: String| mods::Detail { name, tokens: 1 };
        let usage = Usage {
            parts: vec![mods::Part {
                id: "memory_files".into(),
                more: vec![
                    detail(format!("{home}/work/app/CLAUDE.md")),
                    detail(format!("{home}/.claude/CLAUDE.md")),
                    detail("/etc/claude/CLAUDE.md".into()),
                    detail(format!("{home}/work/app2/CLAUDE.md")),
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let short = short(&usage, &format!("{home}/work/app"));
        let names: Vec<_> = (short.parts[0].more.iter())
            .map(|one| one.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "CLAUDE.md",
                "~/.claude/CLAUDE.md",
                "/etc/claude/CLAUDE.md",
                "~/work/app2/CLAUDE.md"
            ]
        );
    }
}
