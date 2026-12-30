//! 编辑定时任务时它在别处变了：只把这次改过的几样套到最新的那份上。

use fr_core::i18n::tr;
use fr_core::tasks::Task;
use fr_core::tf;
use serde_json::{Map, Value};

/// 打开时是 `base`、填成了 `mine`，现在主机上的是 `now`：两边各改各的都留着，用 `now` 的修订号存。同一样
/// 两边改得不一样的回错，写明是哪几样。
pub fn merge(base: &Task, mine: &Task, now: &Task) -> Result<Task, String> {
    if base.rev == now.rev {
        return Ok(mine.clone());
    }
    let (was, ours, mut merged) = (fields(base), fields(mine), fields(now));
    let theirs = merged.clone();
    let keys = was.keys().chain(ours.keys()).chain(theirs.keys());
    let keys: std::collections::BTreeSet<&String> = keys.collect();
    let mut clash: Vec<&'static str> = Vec::new();
    for key in keys {
        // 编号、修订号照主机上的；启不启用跟着时间算；工作树、检查跟着步骤走
        if matches!(
            key.as_str(),
            "id" | "rev" | "enabled" | "worktree" | "check"
        ) {
            continue;
        }
        let (was, ours, theirs) = (was.get(key), ours.get(key), theirs.get(key));
        if ours == was || ours == theirs {
            continue;
        }
        if theirs != was {
            let name = label(key);
            if !clash.contains(&name) {
                clash.push(name);
            }
            continue;
        }
        match ours {
            Some(value) => drop(merged.insert(key.clone(), value.clone())),
            None => drop(merged.remove(key)),
        }
    }
    // 几点和按谁的时区是一回事：一边改了几点、另一边换了时区，拼在一起两边都不是
    let when = |task: &Task| (task.schedule.clone(), task.zone.clone());
    let (was, ours, theirs) = (when(base), when(mine), when(now));
    if ours != was && theirs != was && ours != theirs && !clash.contains(&label("schedule")) {
        clash.push(label("schedule"));
    }
    if !clash.is_empty() {
        let names: Vec<String> = clash.iter().map(|name| format!("「{name}」")).collect();
        return Err(tf!(
            "{items}已在别处修改，请关闭后重新打开",
            items = names.concat()
        ));
    }
    let merged = serde_json::from_value(Value::Object(merged));
    let mut merged: Task = merged.map_err(|err| err.to_string())?;
    merged.enabled = now.enabled_after(&merged.schedule, &merged.zone);
    merged.follow_steps();
    Ok(merged)
}

fn fields(task: &Task) -> Map<String, Value> {
    match serde_json::to_value(task) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// 编辑框里叫什么。
fn label(key: &str) -> &'static str {
    match key {
        "name" => tr("名称"),
        "prompt" => tr("提示词"),
        "repo" | "dir" => tr("仓库"),
        "preset" => tr("终端预设"),
        "model" => tr("模型"),
        "effort" => tr("思考深度"),
        "confirm" => tr("需要确认时"),
        "launch" | "custom" | "shell" => tr("将运行"),
        "schedule" | "zone" => tr("运行时间"),
        "missed" => tr("错过运行时间"),
        "overlap" => tr("上次运行尚未结束时"),
        "on" => tr("触发器"),
        "before" => tr("运行前"),
        "after" => tr("运行后"),
        "runner" => tr("运行环境"),
        "job" => tr("运行内容"),
        _ => tr("运行规则"),
    }
}

#[cfg(test)]
mod tests {
    use super::merge;
    use fr_core::schedule::{Date, Schedule, Time};
    use fr_core::steps::Step;
    use fr_core::tasks::Task;

    fn task() -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "t1", "name": "每日检查", "prompt": "看看", "repo": "/work/demo",
            "preset": {"id": "p1", "name": "一号", "command": "ai"},
            "launch": {"command": "ai", "prompt": "arg"},
            "schedule": once("2026-12-24"),
            "rev": 3,
        }))
        .unwrap()
    }

    fn once(date: &str) -> Schedule {
        Schedule::Once {
            date: Date::parse(date).unwrap(),
            time: Time::parse("09:00").unwrap(),
        }
    }

    #[test]
    fn 两边各改各的都留着_停用了的不重新启用() {
        let base = task();
        let mut mine = base.clone();
        mine.prompt = "仔细看看".into();
        mine.before = vec![Step::check("make ok")];
        mine.follow_steps();
        // 到点跑过：停用，修订号加一；别处又改了名称
        let mut now = base.clone();
        (now.rev, now.enabled, now.name) = (5, false, "早间检查".into());

        let got = merge(&base, &mine, &now).unwrap();
        assert_eq!((got.rev, got.enabled), (5, false));
        assert_eq!(
            (got.name.as_str(), got.prompt.as_str()),
            ("早间检查", "仔细看看")
        );
        assert_eq!((got.check.as_str(), got.before.len()), ("make ok", 1));

        // 改了时间的重新安排
        mine.schedule = once("2026-12-25");
        assert!(merge(&base, &mine, &now).unwrap().enabled);
    }

    #[test]
    fn 同一样改得不一样才拦_写明是哪一样() {
        let base = task();
        let (mut mine, mut now) = (base.clone(), base.clone());
        (mine.name, now.name) = ("甲".into(), "甲".into());
        (mine.model, now.model, now.rev) = ("大".into(), "小".into(), 4);
        assert_eq!(
            merge(&base, &mine, &now),
            Err("「模型」已在别处修改，请关闭后重新打开".into())
        );
        now.model = base.model.clone();
        assert_eq!(merge(&base, &mine, &now).unwrap().model, "大");
        // 没在别处变过：照填的存
        now.rev = base.rev;
        assert_eq!(merge(&base, &mine, &now).unwrap(), mine);
    }
}
