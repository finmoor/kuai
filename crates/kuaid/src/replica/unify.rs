//! 升级成各台共用一份设置（以前各类内容各有开关，还能单独不参与）。
//!
//! - **备份**：常驻进程起来、还没改什么以前，把这台的设置整份写到 `~/.kuai/backup/settings-<时刻>.json`
//!   （[`prepare`]）。密码、令牌不在里面，它们不会因为合并丢掉。
//! - **原来没同步的**（关着的几类、不参与的几条）当作这台原来就有的，照头一次同步那样合并（[`Ledger::reopen`]）。
//! - **预设、插件用在哪几台**：各台写上自己原来用没用着（[`Span::before`]），凑齐了合并前后各台能用的一样
//!   （[`spread`]）。
//!
//! [`Ledger::reopen`]: fr_core::ledger::Ledger::reopen

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use fr_core::ledger::Class;
use fr_core::preset;
use fr_core::span::Span;
use fr_core::store::{Op, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::conn::Shared;
use crate::private;

/// 要升级的，备份好了还没升级完：放在状态文件旁边。
pub const MARK: &str = "upgrading.json";
/// 备份里不放的：密码和密钥、和设置无关的大文件
const SKIP: [&str; 7] = ["secret", "key", "login", "caps", "models", "names", "terms"];
/// 大过这个的不是设置
const MOST: u64 = 4 * 1024 * 1024;

/// 升级以前没同步的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Old {
    /// 关着同步的几类
    pub off: BTreeSet<Class>,
    /// 单独不参与的几条
    pub alone: BTreeSet<String>,
}

fn json_of(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// 状态文件是 `state`、别的设置在 `root`（`~/.kuai`）的这台要不要升级；要的先备份，记下原来没同步的有哪些。
pub fn prepare(state: &Path, root: &Path) {
    // 很早的版本还没有这份账；状态文件也没有的是新装的
    let Some(sync) = json_of(&state.with_file_name("sync.json"))
        .or_else(|| state.exists().then_some(Value::Null))
    else {
        return;
    };
    let mark = state.with_file_name(MARK);
    // 上次升级到一半的，照那时备份的来
    if sync["one"] == true || mark.exists() {
        return;
    }
    let name = fr_core::files::local_time_now().replace([':', ' '], "-");
    let backup = root.join("backup").join(format!("settings-{name}.json"));
    let mut files = Map::new();
    for dir in [state.parent(), Some(root)].into_iter().flatten() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let name = name.to_string_lossy();
            let small = entry.metadata().is_ok_and(|meta| meta.len() <= MOST);
            let ours = name.ends_with(".json") && !SKIP.iter().any(|skip| name.contains(skip));
            if ours
                && small
                && let Some(value) = json_of(&path)
            {
                files.insert(path.to_string_lossy().into_owned(), value);
            }
        }
    }
    let whole = json!({ "at": now_ms(), "files": files });
    let old = old_of(state, &sync);
    crate::daemon::log(&match private::save(&backup, Some(&whole)) {
        Ok(()) => format!("Settings backed up to {}", backup.display()),
        Err(err) => format!("Could not back up settings: {err:#}"),
    });
    // 备份没存成也要记下：不然原来没同步的会当成同步着的，被别的主机的换掉
    if let Err(err) = private::save(&mark, Some(&old)) {
        crate::daemon::log(&format!("Could not note previous sync settings: {err:#}"));
    }
}

fn old_of(state: &Path, sync: &Value) -> Old {
    let store = json_of(state).unwrap_or_default();
    let me = std::fs::read_to_string(state.with_file_name(fr_core::store::MACHINE_FILE));
    let me = me.unwrap_or_default();
    let replica = &store["replica"];
    let own = &replica["members"][me.trim()]["switches"];
    let off = |class: &Class| {
        let is = |switches: &Value| switches[class.id()]["off"] == true;
        is(&replica["classes"]) || is(own)
    };
    let alone = sync["ledger"]["alone"].as_array().into_iter().flatten();
    Old {
        off: Class::ALL.into_iter().filter(off).collect(),
        alone: alone
            .filter_map(|key| Some(key.as_str()?.to_string()))
            .collect(),
    }
}

/// 升级以前没同步的有哪些（[`prepare`] 记下的）。
pub fn old(shared: &Shared) -> Old {
    private::load(&shared.workspaces.path().with_file_name(MARK))
}

/// 升级完了。
pub fn done(shared: &Shared) {
    let mark = shared.workspaces.path().with_file_name(MARK);
    if let Err(err) = private::save::<Old>(&mark, None) {
        crate::daemon::log(&format!("{err:#}"));
    }
}

/// 预设、插件写上这台（`me`）原来用没用着，额度和休眠记进共用的里面；名单外、不再用的旧主机从账上去掉。
pub fn spread(shared: &Shared, me: &str) -> Result<()> {
    let store = shared.workspaces.get();
    let mut presets = preset::kept(&store);
    for preset in presets.iter_mut().filter(|preset| preset.span.is_default()) {
        // 原来只在右键菜单里的，照旧
        preset.menu_only = !preset.shown && !preset.places.is_empty();
        let on = preset.shown || preset.menu_only;
        preset.put_span(Span::before(me, on), me);
    }
    let op = Op::SetPresets {
        presets: Some(presets),
        default: store.preset_default.clone(),
    };
    shared.workspaces.change(|store| {
        store.apply(&[op], cfg!(windows))?;
        store.note_power();
        let listed: BTreeSet<&str> = (store.servers.iter())
            .filter_map(|server| server.machine.as_deref())
            .collect();
        let gone: Vec<String> = (store.replica.members.keys())
            .filter(|machine| *machine != me && !listed.contains(machine.as_str()))
            .cloned()
            .collect();
        for machine in &gone {
            store.replica.forget(machine, me, now_ms());
        }
        Ok((true, ()))
    })?;
    (shared.native.plugins()).spread_before(me);
    Ok(())
}
