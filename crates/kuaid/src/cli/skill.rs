//! `kuai skill`：技能库（见 `crate::skills`）。会话里的 AI 也能用它添加，要人在 Kuai 中允许了才放给各家；改、删、开关只能人来。
//!
//! `install`、`uninstall` 只管 kuai 技能，装到五家 AI 程序以外的目录（见 `crate::skill`）。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{CAP_SKILL, CAP_SKILL_LIB, method as old};
use fr_core::skill::{InstallAsk, SkillDir, SkillList, SkillState, UninstallAsk};
use fr_core::skills::{
    Add, Adopt, BUILTIN, Fetch, Fetched, Finding, From, Own, Row, Seen, Shelf, Shown, Switch,
    Update, method as m,
};
use fr_core::source::What;
use fr_core::tf;
use serde_json::{Value, json};

use super::args::SkillCmd;
use super::client::{self, Client};
use super::out::{self, Ctx, Table};
use super::path::absolute;
use super::session::shown;

pub fn skill(ctx: &Ctx, cmd: SkillCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(match cmd {
        SkillCmd::Install { .. } | SkillCmd::Uninstall { .. } => CAP_SKILL,
        _ => CAP_SKILL_LIB,
    })?;
    match cmd {
        SkillCmd::List => {
            let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
            let all: SkillList = client.call_as(old::SKILL_LIST, json!({}))?;
            list(ctx, &shelf, &elsewhere(&shelf, all.items))
        }
        SkillCmd::Add {
            source,
            skill,
            all,
            anyway,
            copy,
        } => add(ctx, &mut client, source, skill, all, (anyway, copy)),
        SkillCmd::Adopt {
            names,
            moved,
            stay,
            auto,
        } => {
            let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
            let mut paths = Vec::new();
            for name in &names {
                let found = owned(&shelf, name);
                if found.is_empty() {
                    return Err(out::not_found(tr("技能"), name));
                }
                paths.extend(found.iter().map(|one| one.path.clone()));
            }
            let ask = Adopt {
                paths,
                stay: match (moved, stay) {
                    (true, _) => Some(false),
                    (_, true) => Some(true),
                    _ => None,
                },
                auto,
            };
            let after: Shelf = client.call_as(m::ADOPT, json!(ask))?;
            let name = names.join(tr("、"));
            done(ctx, &after, tf!("{name} 已由 Kuai 管理", name))
        }
        SkillCmd::Remove { name } => {
            let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
            let own = owned(&shelf, &name);
            if find(&shelf, &name).is_err() && !own.is_empty() {
                return drop_own(ctx, &mut client, &name, &own);
            }
            find(&shelf, &name)?;
            let impact = [tf!(
                "将从各程序的技能目录中移除 {name}。",
                name = name.as_str()
            )];
            out::confirm(ctx, &impact, tr("确认删除？"))?;
            let after: Shelf = client.call_as(m::REMOVE, json!({ "name": name }))?;
            done(ctx, &after, tf!("已删除技能 {name}", name = name.as_str()))
        }
        SkillCmd::On { name, program } => switch(ctx, &mut client, name, program, true),
        SkillCmd::Off { name, program } => switch(ctx, &mut client, name, program, false),
        SkillCmd::Update { names, anyway } => update(ctx, &mut client, names, anyway),
        SkillCmd::Search { words } => {
            let query = words.join(" ");
            let found = super::source::search(&mut client, What::Skill, &query)?;
            if ctx.json {
                let all: Vec<Value> = (found.iter())
                    .map(|(one, items)| json!({ "source": one.url, "skills": items.skills }))
                    .collect();
                return out::json(&all);
            }
            let list: Vec<_> = found.iter().flat_map(|(_, items)| &items.skills).collect();
            if ctx.quiet {
                return out::ids(list.iter().map(|one| one.name.as_str()));
            }
            if list.is_empty() {
                errln!("{}", tr("未找到"));
                return Ok(());
            }
            let mut table =
                Table::new(&[tr("名称"), tr("来源"), tr("安装次数"), tr("说明")]).cap(3, 60);
            for one in list {
                table.row(vec![
                    one.name.clone(),
                    one.source.clone(),
                    match one.installs {
                        0 => String::new(),
                        n => n.to_string(),
                    },
                    one.about.clone(),
                ]);
            }
            table.print()
        }
        SkillCmd::Show { name } => {
            let name = name.unwrap_or_else(|| BUILTIN.into());
            let got: Shown = client.call_as(m::READ, json!({ "name": name }))?;
            match ctx.json {
                true => out::json(&got),
                false => {
                    out!("{}", got.text);
                    Ok(())
                }
            }
        }
        SkillCmd::Install { dirs } => {
            let lang = fr_core::i18n::lang().bilingual_code().to_string();
            let mut made = Vec::new();
            for dir in out::targets(dirs)? {
                let ask = InstallAsk {
                    dir: path_arg(&dir),
                    lang: lang.clone(),
                    ..InstallAsk::default()
                };
                let item: SkillDir = client.call_as(old::SKILL_INSTALL, json!(ask))?;
                if !ctx.json && !ctx.quiet {
                    let target = format!("{}/{}", item.dir, fr_core::skill::NAME);
                    outln!(
                        "{}",
                        tf!("已安装到 {dir}", dir = shown(&target, &client.hello.home))
                    );
                }
                made.push(item);
            }
            match (ctx.json, ctx.quiet) {
                (true, _) => out::json(&json!({ "items": made })),
                (_, true) => out::ids(made.iter().map(|item| item.dir.as_str())),
                _ => Ok(()),
            }
        }
        SkillCmd::Uninstall { dirs } => {
            for dir in out::targets(dirs)? {
                let ask = UninstallAsk {
                    dir: path_arg(&dir),
                };
                let gone = client.call(old::SKILL_UNINSTALL, json!(ask))?;
                if !ctx.json && !ctx.quiet {
                    let dir = gone["dir"].as_str().unwrap_or(&ask.dir);
                    let target = format!("{dir}/{}", fr_core::skill::NAME);
                    outln!(
                        "{}",
                        tf!("已卸载 {dir}", dir = shown(&target, &client.hello.home))
                    );
                }
            }
            Ok(())
        }
    }
}

/// 各家自有的里叫 `name` 的，或者链接到文件夹 `name` 里的。
fn owned(shelf: &Shelf, name: &str) -> Vec<Own> {
    let plain = |text: &str| text.replace('\\', "/").trim_end_matches('/').to_string();
    let folder = plain(&path_arg(name));
    let inside = |one: &&Own| {
        let link = plain(&one.link);
        one.name == name || (link.rsplit_once('/')).is_some_and(|(dir, _)| dir == folder)
    };
    shelf.own.iter().filter(inside).cloned().collect()
}

/// 去掉各家自有的：链接只删链接。
fn drop_own(ctx: &Ctx, client: &mut Client, name: &str, own: &[Own]) -> Result<()> {
    let impact: Vec<String> = (own.iter())
        .map(|one| match one.link.is_empty() {
            true => tf!("将删除 {path}，内容会先备份。", path = one.path.as_str()),
            false => tf!(
                "将移除链接 {path}，{target} 中的内容不受影响。",
                path = one.path.as_str(),
                target = one.link.as_str()
            ),
        })
        .collect();
    out::confirm(ctx, &impact, tr("确认删除？"))?;
    let paths: Vec<&str> = own.iter().map(|one| one.path.as_str()).collect();
    let after: Shelf = client.call_as(m::DROP, json!({ "paths": paths }))?;
    done(ctx, &after, tf!("已删除技能 {name}", name))
}

/// `install` 装到别处的。
fn elsewhere(shelf: &Shelf, all: Vec<SkillDir>) -> Vec<SkillDir> {
    let placed: Vec<&str> = (shelf.skills.iter())
        .filter(|row| row.skill.from == From::Builtin)
        .flat_map(|row| row.skill.placed.iter().map(|one| one.dir.as_str()))
        .collect();
    let same = |a: &str, b: &str| match cfg!(windows) {
        true => a
            .replace('\\', "/")
            .eq_ignore_ascii_case(&b.replace('\\', "/")),
        false => a == b,
    };
    (all.into_iter())
        .filter(|one| matches!(one.state, SkillState::Installed | SkillState::Outdated))
        .filter(|one| !placed.iter().any(|dir| same(dir, &one.dir)))
        .collect()
}

fn list(ctx: &Ctx, shelf: &Shelf, elsewhere: &[SkillDir]) -> Result<()> {
    if ctx.json {
        let mut all = json!(shelf);
        all["dirs"] = json!(elsewhere);
        return out::json(&all);
    }
    if ctx.quiet {
        return out::ids(shelf.skills.iter().map(|row| row.skill.name.as_str()));
    }
    let mut table = Table::new(&[tr("名称"), tr("来源"), tr("程序"), tr("状态")])
        .cap(1, 40)
        .cap(3, 60);
    for row in &shelf.skills {
        let on: Vec<&str> = (row.seen.iter())
            .filter(|(_, seen)| matches!(seen, Seen::On | Seen::Shared { .. } | Seen::Fixed))
            .map(|(id, _)| id.as_str())
            .collect();
        table.row(vec![
            row.skill.name.clone(),
            source(&row.skill.from),
            on.join(" "),
            state(row),
        ]);
    }
    // 各家目录里、不归 Kuai 管的
    for own in &shelf.own {
        table.row(vec![
            own.name.clone(),
            match own.link.is_empty() {
                true => own.path.clone(),
                false => format!("{} -> {}", own.path, own.link),
            },
            own.programs.join(" "),
            match own.dead {
                true => tr("链接失效").into(),
                false => tr("不由 Kuai 管理").into(),
            },
        ]);
    }
    for one in elsewhere {
        table.row(vec![
            fr_core::skill::NAME.into(),
            one.dir.clone(),
            String::new(),
            tr("已安装").into(),
        ]);
    }
    table.print()
}

fn source(from: &From) -> String {
    match from {
        From::Builtin => tr("内置").into(),
        From::Git { url, .. } => url.trim_start_matches("https://github.com/").to_string(),
        From::Site { url, .. } => url.clone(),
        From::Dir { path } | From::Stay { path, .. } => path.clone(),
        From::Plugin { plugin, .. } => tf!("插件 {name}", name = plugin.as_str()),
    }
}

fn state(row: &Row) -> String {
    if row.skill.asked.is_some() {
        return tr("需在 Kuai 中允许后才会生效。").into();
    }
    if !row.error.is_empty() {
        return row.error.clone();
    }
    let lost = |seen: &Seen| matches!(seen, Seen::Gone | Seen::Moved);
    let lost: Vec<&str> = (row.seen.iter().filter(|(_, seen)| lost(seen)))
        .map(|(id, _)| id.as_str())
        .collect();
    if !lost.is_empty() {
        return tf!("{program} 中的链接已被改动", program = lost.join(" "));
    }
    if !row.blocked.is_empty() {
        return tf!("目录中已有同名技能：{path}", path = row.blocked.join(" "));
    }
    if !row.skill.newer.is_empty() {
        return tr("有更新").into();
    }
    match row.changed.is_empty() {
        true => String::new(),
        false => tf!("本地已修改：{path}", path = row.changed.join(" ")),
    }
}

fn find<'a>(shelf: &'a Shelf, name: &str) -> Result<&'a Row> {
    (shelf.skills.iter())
        .find(|row| row.skill.name == name)
        .ok_or_else(|| out::not_found(tr("技能"), name))
}

fn done(ctx: &Ctx, after: &Shelf, said: String) -> Result<()> {
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json(after),
        (_, true) => Ok(()),
        _ => {
            outln!("{said}");
            Ok(())
        }
    }
}

/// 要留意的几处写在标准错误上。
fn tell(name: &str, findings: &[Finding]) {
    for one in findings {
        errln!(
            "{name} {}:{} {}: {}",
            one.file,
            one.line,
            one.risk.said(),
            one.text
        );
    }
}

fn add(
    ctx: &Ctx,
    client: &mut Client,
    source: String,
    skill: Vec<String>,
    all: bool,
    (anyway, copy): (bool, bool),
) -> Result<()> {
    // 像路径的写成绝对的：常驻进程不知道在哪个目录里敲的
    let local =
        source.starts_with(['.', '/', '~', '\\']) || std::path::Path::new(&source).is_absolute();
    let ask = Fetch {
        source: match local {
            true => path_arg(&source),
            false => source,
        },
        ..Fetch::default()
    };
    let got: Fetched = client.call_as(m::FETCH, json!(ask))?;
    let names: Vec<String> = match (skill.is_empty(), all || got.list.len() == 1) {
        (false, _) => skill,
        (_, true) => (got.list.iter())
            .filter(|one| !(all && (one.has || !one.bad.is_empty())))
            .map(|one| one.name.clone())
            .collect(),
        // 有好几个：列出来让人挑
        _ => {
            if ctx.json {
                return out::json(&got);
            }
            let mut table = Table::new(&[tr("名称"), tr("说明"), tr("状态")]).cap(1, 80);
            for one in &got.list {
                let state = match (one.bad.is_empty(), one.has, one.findings.len()) {
                    (false, ..) => one.bad.clone(),
                    (_, true, _) => tr("已有同名技能").into(),
                    (.., 0) => String::new(),
                    (.., n) => tf!("{n} 处需要留意", n),
                };
                table.row(vec![one.name.clone(), one.about.clone(), state]);
            }
            table.print()?;
            errln!(
                "{}",
                tr("用 --skill <名称> 指定要安装的，或用 --all 全部安装")
            );
            return Ok(());
        }
    };
    if names.is_empty() {
        return Err(out::failed(tr("来源中没有可安装的新技能")));
    }
    let mut risky = false;
    for name in &names {
        let one = (got.list.iter()).find(|one| one.name == *name);
        let one = one.ok_or_else(|| out::not_found(tr("技能"), name))?;
        tell(name, &one.findings);
        risky |= !one.findings.is_empty();
    }
    if risky && !anyway {
        return Err(out::usage(tr(
            "有需要留意的内容，确认安全后加上 --anyway 安装",
        )));
    }
    let ask = Add {
        key: got.key,
        names: names.clone(),
        anyway,
        stay: local && !copy,
    };
    let after: Shelf = client.call_as(m::ADD, json!(ask))?;
    let asked = (after.skills.iter())
        .any(|row| names.contains(&row.skill.name) && row.skill.asked.is_some());
    done(
        ctx,
        &after,
        tf!("已安装技能 {name}", name = names.join(tr("、"))),
    )?;
    if asked && !ctx.json && !ctx.quiet {
        outln!("{}", tr("需在 Kuai 中允许后才会生效。"));
    }
    Ok(())
}

fn switch(ctx: &Ctx, client: &mut Client, name: String, program: String, on: bool) -> Result<()> {
    let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
    find(&shelf, &name)?;
    let ask = Switch {
        name: name.clone(),
        program: program.clone(),
        on,
    };
    let after: Shelf = client.call_as(m::SWITCH, json!(ask))?;
    let said = match (on, find(&after, &name)?.seen.get(&program)) {
        (true, _) => tf!(
            "已为 {program} 启用 {name}",
            program = program.as_str(),
            name = name.as_str()
        ),
        (false, Some(Seen::Shared { by })) => tf!(
            "已为 {program} 停用 {name}；它与 {by} 共用目录，仍会使用",
            program = program.as_str(),
            name = name.as_str(),
            by = by.as_str()
        ),
        (false, _) => tf!(
            "已为 {program} 停用 {name}",
            program = program.as_str(),
            name = name.as_str()
        ),
    };
    done(ctx, &after, said)
}

fn update(ctx: &Ctx, client: &mut Client, names: Vec<String>, anyway: bool) -> Result<()> {
    let mut shelf: Shelf = client.call_as(m::CHECK, json!({ "names": names }))?;
    for name in &names {
        find(&shelf, name)?;
    }
    let newer: Vec<String> = (shelf.skills.iter())
        .filter(|row| !row.skill.newer.is_empty())
        .map(|row| row.skill.name.clone())
        .filter(|name| names.is_empty() || names.contains(name))
        .collect();
    let mut held = false;
    let mut made = Vec::new();
    for name in newer {
        let ask = Update {
            name: name.clone(),
            anyway,
            ..Update::default()
        };
        let got: Value = client.call(m::UPDATE, json!(ask))?;
        let findings: Vec<Finding> = serde_json::from_value(got["findings"].clone())?;
        if !findings.is_empty() {
            tell(&name, &findings);
            held = true;
            continue;
        }
        shelf = serde_json::from_value(got["shelf"].clone())?;
        made.push(name);
    }
    match (ctx.json, ctx.quiet, made.is_empty()) {
        (true, ..) => out::json(&shelf)?,
        (_, true, _) => out::ids(made.iter().map(String::as_str))?,
        (_, _, true) if !held => outln!("{}", tr("没有可用的更新")),
        (_, _, true) => {}
        _ => outln!("{}", tf!("已更新技能 {name}", name = made.join(tr("、")))),
    }
    match held {
        true => Err(out::usage(tr(
            "有需要留意的内容，确认安全后加上 --anyway 安装",
        ))),
        false => Ok(()),
    }
}

/// 目录参数：`~` 开头的原样交给常驻进程（它知道主目录在哪），别的写成绝对路径。
pub fn path_arg(dir: &str) -> String {
    let home_relative = dir == "~" || dir.starts_with("~/") || dir.starts_with("~\\");
    match home_relative && client::remote().is_none() {
        true => dir.to_string(),
        false => absolute(dir),
    }
}
