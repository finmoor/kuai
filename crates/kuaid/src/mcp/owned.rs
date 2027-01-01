//! 动程序自己的配置文件：只认自己配置文件的（Antigravity）写进去，接管时「移到 Kuai」的从原来的配置里删掉。
//!
//! 只动自己的条目：写进去的命令是 `kuai mcp run`，认得出（[`ours`]）；用户在同一个文件里改了什么都留着。读了到写之间
//! 文件变了就重来；写不成标准 JSON 的（有注释）不动，写回去注释就丢了。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::mcp::{self as api, Adopt, Mend, Pick, Took};
use fr_core::program::Program;
use fr_core::protocol::ErrorCode;
use fr_core::tf;
use serde_json::{Map, Value, json};

use super::{Choice, Hub, Stays, launch, own, refuse};
use crate::native::carry::CarryBy;
use crate::sync::LockExt as _;

/// 读了到写之间文件变了，最多重来几次
const TRIES: usize = 5;
/// 一次只改一个：同步、界面会一起来，旁边的那份是同一个名字
static WRITING: Mutex<()> = Mutex::new(());

/// 配置里的一条是 Kuai 写进去的。
pub fn ours(value: &Value) -> bool {
    let command = value["command"].as_str().unwrap_or_default();
    let name = command.rsplit(['/', '\\']).next().unwrap_or_default();
    let args = |at: usize| value["args"][at].as_str().unwrap_or_default();
    matches!(name, "kuai" | "kuai.exe") && args(0) == "mcp" && args(1) == "run"
}

fn full(file: &str, home: &str) -> PathBuf {
    match file.strip_prefix("~/") {
        Some(rest) => Path::new(home).join(rest),
        None => PathBuf::from(file),
    }
}

/// 改一个文件：`change` 拿到现在的内容，回新的；不用改的回 None。写以前再看一眼，变了就重来。
fn rewrite(path: &Path, change: &dyn Fn(&str) -> Result<Option<String>>) -> Result<bool> {
    let read = || match std::fs::read_to_string(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        other => other
            .map(Some)
            .with_context(|| tf!("无法读取 {path}", path = path.display())),
    };
    let failed = || tf!("无法写入 {path}", path = path.display());
    let _one = WRITING.locked();
    for _ in 0..TRIES {
        let old = read()?;
        let Some(new) = change(old.as_deref().unwrap_or_default())? else {
            return Ok(false);
        };
        let dir = path.parent().with_context(failed)?;
        std::fs::create_dir_all(dir).with_context(failed)?;
        // 是链接的写到它指的那个文件里
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let temp = target.with_extension(format!("kuai-{}.tmp", std::process::id()));
        launch::private_file(&temp, &new).with_context(failed)?;
        #[cfg(unix)]
        if let Ok(meta) = target.metadata() {
            let _ = std::fs::set_permissions(&temp, meta.permissions());
        }
        if read()? != old {
            let _ = std::fs::remove_file(&temp);
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        return match std::fs::rename(&temp, &target) {
            Ok(()) => Ok(true),
            Err(err) => {
                let _ = std::fs::remove_file(&temp);
                Err(err).with_context(failed)
            }
        };
    }
    bail!(tf!("{path} 正在被其他程序修改", path = path.display()))
}

/// 标准的 JSON，顶层是对象；空文件当 `{}`。
fn object(text: &str) -> Result<Map<String, Value>> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => Ok(map),
        _ => bail!(tr("文件不是标准的 JSON")),
    }
}

fn pretty(map: Map<String, Value>) -> Result<String> {
    Ok(serde_json::to_string_pretty(&Value::Object(map))? + "\n")
}

impl Hub {
    /// 只认自己配置文件的几家：同意了的写上现在该有的，没同意、不要了的去掉。
    pub(super) fn write_files(&self) {
        for program in Program::all() {
            let CarryBy::Def(def) = self.native.carrier(program.id).by else {
                continue;
            };
            if def.file.is_empty() {
                continue;
            }
            let agreed = self.kept.locked().get().agreed.contains(program.id);
            let mut wanted = BTreeMap::new();
            if agreed {
                let taken = own::everywhere(self, program.id);
                for one in self.all() {
                    let name = launch::pinned_name(&one);
                    let own =
                        (taken.iter()).any(|own| !own.off && api::same_name(own.name(), &name));
                    let off = one.server.off.contains(program.id);
                    if one.usable() && !off && !own {
                        wanted.insert(name, launch::pinned(&one.server.id));
                    }
                }
                if (self.around.memory)(None, program.id) {
                    use fr_core::memory::{SERVICE, WIRE};
                    wanted.insert(WIRE.to_string(), launch::pinned(SERVICE));
                }
                if self.native.has_background() {
                    use crate::context::{SERVICE, WIRE};
                    wanted.insert(WIRE.to_string(), launch::pinned(SERVICE));
                }
            }
            let at = match def.at.is_empty() {
                true => "mcpServers",
                false => &def.at,
            };
            let done = rewrite(&full(&def.file, &self.around.home), &|old| {
                pinned(old, at, &wanted)
            });
            if let Err(err) = done {
                crate::daemon::log(&format!("MCP servers for {}: {err:#}", program.id));
            }
        }
    }

    /// 逐条对上现在的配置再做：看过以后又变了的不动。
    fn each(
        &self,
        ask: &Adopt,
        act: &mut dyn FnMut(&Pick, &own::Found, &mut Took) -> Result<()>,
    ) -> Vec<Took> {
        let mut done = Vec::new();
        for pick in &ask.items {
            // 前一条可能刚改过同一个文件
            let list = own::everywhere(self, &pick.program);
            let same = |one: &&own::Found| {
                one.name() == pick.name
                    && one.digest() == pick.digest
                    && own::shown(self, &one.path) == pick.path
            };
            let mut took = Took {
                pick: pick.clone(),
                ..Took::default()
            };
            match list.iter().find(same) {
                None => took.why = tr("配置已变化，请刷新后重试").to_string(),
                Some(one) => {
                    if let Err(err) = act(pick, one, &mut took) {
                        took.why = format!("{err:#}");
                    }
                }
            }
            done.push(took);
        }
        done
    }

    /// 各程序自己配的由 Kuai 接着管：留在原处的只记在哪，移过来的进清单、从原来的配置里删掉。留着的也能再移过来，
    /// Kuai 里已有同名的并过去。
    pub(super) fn adopt(&self, ask: &Adopt) -> Result<Vec<Took>> {
        let done = self.each(ask, &mut |pick, one, took| {
            let at = api::Stay {
                program: pick.program.clone(),
                name: pick.name.clone(),
                path: pick.path.clone(),
                ..api::Stay::default()
            };
            let place = |at: &api::Stay| (at.program.clone(), at.name.clone(), at.path.clone());
            let stays = self.kept.locked().get().stays.clone();
            let stayed = stays.iter().find(|one| place(&one.at) == place(&at));
            let kind = &one.entry.server.kind;
            if pick.stay.unwrap_or_else(|| api::advise(kind).is_some()) {
                if stayed.is_none() {
                    self.stay(at)?;
                }
                took.added = true;
                return Ok(());
            }
            let known = |name: &str| {
                let all = self.all();
                (all.into_iter()).find(|one| api::same_name(&one.server.name, name))
            };
            // 原来留在原处、现在移过来的：开关、范围照旧
            if let Some(stayed) = stayed {
                let id = stayed.id.clone();
                (self.kept.locked()).change(|kept| kept.stays.retain(|one| one.id != id))?;
            }
            // Kuai 里已有同名的，明说了移的就是并过来：用 Kuai 里的
            if pick.stay != Some(false) || known(&pick.name).is_none() {
                let save = api::Save {
                    server: one.entry.server.clone(),
                    secrets: one.entry.secrets.clone(),
                };
                if let Err(err) = self.save(save, None) {
                    if let Some(stayed) = stayed.cloned() {
                        self.kept.locked().change(|kept| kept.stays.push(stayed))?;
                    }
                    return Err(err);
                }
            }
            took.added = true;
            if let Some(made) = known(&pick.name) {
                self.kept.locked().change(|kept| {
                    let id = made.server.id;
                    let now = kept.servers.iter_mut().find(|one| one.server.id == id);
                    if let (Some(now), Some(stayed)) = (now, stayed) {
                        now.server.off = stayed.choice.off.clone();
                        now.server.only = stayed.choice.only.clone();
                    }
                    kept.came.insert(id, at);
                })?;
            }
            took.backup = self.take(&pick.name, &one.path)?;
            Ok(())
        });
        self.changed();
        Ok(done)
    }

    /// 从各程序自己的配置里去掉。
    pub(super) fn drop_own(&self, ask: &Adopt) -> Vec<Took> {
        let done = self.each(ask, &mut |pick, one, took| {
            took.backup = self.take(&pick.name, &one.path)?;
            took.added = true;
            Ok(())
        });
        self.changed();
        done
    }

    /// 记下留在原处的一个。
    fn stay(&self, at: api::Stay) -> Result<()> {
        let all = self.all();
        if let Some(one) = (all.iter()).find(|one| api::same_name(&one.server.name, &at.name)) {
            let name = one.server.name.as_str();
            return Err(refuse(
                ErrorCode::Conflict,
                tf!("已有名为「{name}」的 MCP 服务", name),
            ));
        }
        let base = api::slug(&at.name, "server");
        let used = |id: &str| all.iter().any(|one| one.server.id == id);
        let id = (std::iter::once(base.clone()))
            .chain((2..).map(|n| format!("{base}-{n}")))
            .find(|id| !used(id))
            .unwrap_or(base);
        self.kept.locked().change(|kept| {
            kept.stays.push(Stays {
                id,
                at,
                choice: Choice::default(),
            });
        })
    }

    /// 移走以后又出现在原来的配置里：改为留在原处，或者再去掉一次。
    pub(super) fn mend(&self, ask: &Mend) -> Result<()> {
        let kept = self.kept.locked().get().clone();
        let came = kept.came.get(&ask.id).cloned().ok_or_else(super::gone)?;
        let list = own::everywhere(self, &came.program);
        let here =
            |one: &&own::Found| one.name() == came.name && own::shown(self, &one.path) == came.path;
        let one = (list.iter().find(here)).with_context(|| tr("配置已变化，请刷新后重试"))?;
        if !ask.stay {
            self.take(&came.name, &one.path)?;
            return Ok(());
        }
        let server = (kept.servers.iter()).find(|one| one.server.id == ask.id);
        let server = server
            .map(|one| one.server.clone())
            .ok_or_else(super::gone)?;
        self.remove(&ask.id)?;
        self.kept.locked().change(|kept| {
            kept.stays.push(Stays {
                id: server.id,
                at: came,
                choice: Choice {
                    off: server.off,
                    only: server.only,
                },
            });
        })?;
        self.changed();
        Ok(())
    }

    /// 从原来的配置里删掉一条，先备份。回备份在哪。
    fn take(&self, name: &str, path: &str) -> Result<String> {
        let (from, path) = (name, PathBuf::from(crate::dirs::real(path)));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let dir = self.root.join("backups").join("mcp");
        let backup = dir.join(format!("{}-{name}", fr_core::store::now_ms()));
        crate::private::save(&backup, None::<&Value>)?;
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(&path, &backup)
            .with_context(|| tf!("无法写入 {path}", path = backup.display()))?;
        let home = &self.around.home;
        rewrite(&path, &|old| without(old, &path, from, home))?;
        Ok(crate::dirs::shown(&backup.to_string_lossy()))
    }
}

/// 文件里自己的条目换成 `wanted`；没有变的是 None。
fn pinned(old: &str, at: &str, wanted: &BTreeMap<String, Value>) -> Result<Option<String>> {
    let has = serde_json::from_str::<Value>(old)
        .ok()
        .and_then(|value| Some(value[at].as_object()?.values().any(ours)))
        .unwrap_or(false);
    if wanted.is_empty() && !has {
        return Ok(None);
    }
    let mut map = object(old)?;
    let servers = map.entry(at.to_string()).or_insert_with(|| json!({}));
    let Some(servers) = servers.as_object_mut() else {
        bail!(tr("文件不是标准的 JSON"));
    };
    let before = servers.clone();
    servers.retain(|name, one| !ours(one) || wanted.contains_key(name));
    for (name, value) in wanted {
        match servers.get_mut(name) {
            // 在程序里停用了的照留
            Some(one) if ours(one) => {
                one["command"] = value["command"].clone();
                one["args"] = value["args"].clone();
            }
            // 用户的，不动
            Some(_) => {}
            None => drop(servers.insert(name.clone(), value.clone())),
        }
    }
    match *servers == before {
        true => Ok(None),
        false => pretty(map).map(Some),
    }
}

/// 去掉配置里叫 `name` 的那一条：列出来的是真正生效的那条（[`own::everywhere`]）。
fn without(old: &str, path: &Path, name: &str, home: &str) -> Result<Option<String>> {
    let missing = || tr("配置已变化，请刷新后重试");
    if path.extension().is_some_and(|ext| ext == "toml") {
        let mut doc: toml_edit::DocumentMut = old.parse()?;
        let servers = (doc.get_mut("mcp_servers")).and_then(|one| one.as_table_like_mut());
        let gone = servers.and_then(|servers| servers.remove(name));
        gone.with_context(missing)?;
        return Ok(Some(doc.to_string()));
    }
    let mut map = object(old)?;
    // OpenCode 的在 `mcp.servers`、`mcp` 下，别家的在 `mcpServers` 下
    let gone = match map.get_mut("mcp").and_then(Value::as_object_mut) {
        Some(mcp) => match mcp.get_mut("servers").and_then(Value::as_object_mut) {
            Some(servers) => servers.shift_remove(name),
            None => mcp.shift_remove(name),
        },
        None => match of_home(&mut map, home).and_then(|servers| servers.shift_remove(name)) {
            Some(gone) => Some(gone),
            None => (map.get_mut("mcpServers").and_then(Value::as_object_mut))
                .and_then(|servers| servers.shift_remove(name)),
        },
    };
    gone.with_context(missing)?;
    pretty(map).map(Some)
}

/// `.claude.json` 里只在主目录里生效的那几个：在主目录里 `claude mcp add` 的，比所有项目的先生效。
fn of_home<'a>(map: &'a mut Map<String, Value>, home: &str) -> Option<&'a mut Map<String, Value>> {
    let projects = map.get_mut("projects")?.as_object_mut()?;
    let key = Path::new(home).ancestors().find_map(|dir| {
        let dir = fr_core::dir::show(dir);
        (projects.keys())
            .find(|path| fr_core::worktree::same_path(path, &dir))
            .cloned()
    })?;
    (projects.get_mut(&key)?.get_mut("mcpServers"))?.as_object_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只动自己的条目_停用着的照留() {
        let user = r#"{"theme": "x", "mcpServers": {"mine": {"command": "npx", "args": ["a"]}}}"#;
        let wanted = |names: &[&str]| -> BTreeMap<String, Value> {
            (names.iter())
                .map(|name| (name.to_string(), launch::pinned(name)))
                .collect()
        };
        let made = pinned(user, "mcpServers", &wanted(&["a", "b", "mine"]))
            .unwrap()
            .unwrap();
        let mut read: Value = serde_json::from_str(&made).unwrap();
        assert_eq!(read["theme"], "x");
        assert_eq!(read["mcpServers"]["mine"]["command"], "npx");
        assert!(ours(&read["mcpServers"]["a"]) && !ours(&read["mcpServers"]["mine"]));
        assert_eq!(
            pinned(&made, "mcpServers", &wanted(&["a", "b", "mine"])).unwrap(),
            None
        );
        read["mcpServers"]["a"]["disabled"] = json!(true);
        let made = pinned(&read.to_string(), "mcpServers", &wanted(&["a"]))
            .unwrap()
            .unwrap();
        let read: Value = serde_json::from_str(&made).unwrap();
        assert_eq!(read["mcpServers"]["a"]["disabled"], true);
        assert!(read["mcpServers"].get("b").is_none());
        let made = pinned(&made, "mcpServers", &wanted(&[])).unwrap().unwrap();
        let read: Value = serde_json::from_str(&made).unwrap();
        assert_eq!(read["mcpServers"].as_object().unwrap().len(), 1);
        // 没写过的不碰；有注释的不写
        assert_eq!(
            pinned("// x\n{}", "mcpServers", &wanted(&[])).unwrap(),
            None
        );
        assert!(pinned("// x\n{}", "mcpServers", &wanted(&["a"])).is_err());
    }

    #[test]
    fn 从各家的配置里去掉一条() {
        let toml =
            "# 注释\nmodel = \"x\"\n[mcp_servers.a]\nurl = \"u\"\n[mcp_servers.b]\nurl = \"v\"\n";
        let made = without(toml, Path::new("config.toml"), "a", "/home/a")
            .unwrap()
            .unwrap();
        assert!(made.starts_with("# 注释") && !made.contains(".a]") && made.contains(".b]"));
        let json = r#"{"z": 1, "mcpServers": {"a": {}, "b": {}}, "y": 2}"#;
        let without = |old: &str, path: &str, name: &str| {
            super::without(old, Path::new(path), name, "/home/a")
        };
        let made = without(json, "x.json", "a").unwrap().unwrap();
        assert!(made.find("\"z\"") < made.find("\"y\"") && !made.contains("\"a\""));
        let open = r#"{"mcp": {"servers": {"a": {}}}}"#;
        assert!(without(open, "opencode.json", "a").unwrap().is_some());
        assert!(without(json, "x.json", "none").is_err());
        // 在主目录里加的先生效：先去掉它，再来一次才是所有项目的那条
        let claude = r#"{"mcpServers": {"a": {}}, "projects": {"/home/b": {"mcpServers": {"a": {}}},
            "/home/a": {"mcpServers": {"a": {}, "b": {}}}}}"#;
        let once = without(claude, ".claude.json", "a").unwrap().unwrap();
        let read: Value = serde_json::from_str(&once).unwrap();
        assert!(read["mcpServers"]["a"].is_object());
        assert!(read["projects"]["/home/b"]["mcpServers"]["a"].is_object());
        assert_eq!(read["projects"]["/home/a"]["mcpServers"], json!({"b": {}}));
        let twice = without(&once, ".claude.json", "a").unwrap().unwrap();
        let read: Value = serde_json::from_str(&twice).unwrap();
        assert_eq!(read["mcpServers"], json!({}));
    }

    #[test]
    fn 写的时候文件变了就重来() {
        let path = std::env::temp_dir().join(format!("kuai-owned-{}.json", std::process::id()));
        std::fs::write(&path, "1").unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        let done = rewrite(&path, &|old| {
            seen.borrow_mut().push(old.to_string());
            if seen.borrow().len() == 1 {
                std::fs::write(&path, "2").unwrap();
            }
            Ok(Some(format!("{old}x")))
        });
        assert!(done.unwrap());
        assert_eq!(*seen.borrow(), ["1", "2"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2x");
        let _ = std::fs::remove_file(&path);
    }
}
