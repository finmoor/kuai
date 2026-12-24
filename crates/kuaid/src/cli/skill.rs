//! `kuai skill`：给 AI 程序的 kuai 技能（见 `crate::skill`）。和「管理此主机 → 预设」里的「kuai
//! 技能」调同一套接口。

use anyhow::Result;
use fr_core::i18n::{Lang, tr};
use fr_core::protocol::{CAP_SKILL, method as m};
use fr_core::skill::{InstallAsk, SkillDir, SkillList, SkillState, UninstallAsk};
use fr_core::tf;
use serde_json::json;

use super::args::SkillCmd;
use super::client::{self, Client};
use super::out::{self, Ctx, Table};
use super::path::absolute;
use super::session::shown;

pub fn skill(ctx: &Ctx, cmd: SkillCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(CAP_SKILL)?;
    let home = client.hello.home.clone();
    match cmd {
        SkillCmd::List => {
            let list: SkillList = client.call_as(m::SKILL_LIST, json!({}))?;
            if ctx.json {
                return out::json(&list);
            }
            let dirs = list.items.iter().filter(|item| !item.dir.is_empty());
            if ctx.quiet {
                return out::ids(dirs.map(|item| item.dir.as_str()));
            }
            if list.items.is_empty() {
                errln!(
                    "{}",
                    tr("预设中没有读取技能的程序。可使用 kuai skill install <目录> 安装")
                );
                return Ok(());
            }
            let mut table = Table::new(&[tr("目录"), tr("程序"), tr("状态")]).cap(1, 40);
            for item in &list.items {
                let dir = match item.dir.is_empty() {
                    true => "—".to_string(),
                    false => shown(&item.dir, &home),
                };
                table.row(vec![dir, programs(item), state(item, &list.version)]);
            }
            table.print()
        }
        SkillCmd::Install { dirs, preset } => {
            let lang = code(fr_core::i18n::lang()).to_string();
            let asks: Vec<InstallAsk> = match preset {
                Some(query) => {
                    let store = client.store()?;
                    let preset =
                        super::session::find_preset(&client.hello.machine, &store, &query)?;
                    vec![InstallAsk {
                        preset: preset.id,
                        lang,
                        ..InstallAsk::default()
                    }]
                }
                None => (out::targets(dirs)?.iter())
                    .map(|dir| InstallAsk {
                        dir: path_arg(dir),
                        lang: lang.clone(),
                        ..InstallAsk::default()
                    })
                    .collect(),
            };
            let mut done = Vec::new();
            for ask in asks {
                let item: SkillDir = client.call_as(m::SKILL_INSTALL, json!(ask))?;
                if !ctx.json && !ctx.quiet {
                    let target = format!("{}/{}", item.dir, fr_core::skill::NAME);
                    outln!("{}", tf!("已安装到 {dir}", dir = shown(&target, &home)));
                }
                done.push(item);
            }
            match (ctx.json, ctx.quiet) {
                (true, _) => out::json(&json!({ "items": done })),
                (_, true) => out::ids(done.iter().map(|item| item.dir.as_str())),
                _ => Ok(()),
            }
        }
        SkillCmd::Uninstall { dirs } => {
            for dir in out::targets(dirs)? {
                let ask = UninstallAsk {
                    dir: path_arg(&dir),
                };
                let gone = client.call(m::SKILL_UNINSTALL, json!(ask))?;
                if !ctx.json && !ctx.quiet {
                    let dir = gone["dir"].as_str().unwrap_or(&ask.dir);
                    let target = format!("{dir}/{}", fr_core::skill::NAME);
                    outln!("{}", tf!("已卸载 {dir}", dir = shown(&target, &home)));
                }
            }
            Ok(())
        }
        SkillCmd::Show => {
            let lang = code(fr_core::i18n::lang());
            let shown = client.call(m::SKILL_SHOW, json!({ "lang": lang }))?;
            let text = shown["text"].as_str().unwrap_or_default();
            match ctx.json {
                true => out::json(&json!({ "text": text })),
                false => {
                    out!("{text}");
                    Ok(())
                }
            }
        }
    }
}

/// 语言代码，和记录里的一样。
fn code(lang: Lang) -> &'static str {
    match lang {
        Lang::Zh => "zh",
        Lang::En => "en",
    }
}

/// 目录参数：`~` 开头的原样交给常驻进程（它知道主目录在哪），别的写成绝对路径。
fn path_arg(dir: &str) -> String {
    let home_relative = dir == "~" || dir.starts_with("~/") || dir.starts_with("~\\");
    match home_relative && client::remote().is_none() {
        true => dir.to_string(),
        false => absolute(dir),
    }
}

/// 读这个目录的预设；不是从预设推出来的写「手动添加」。
fn programs(item: &SkillDir) -> String {
    match item.presets.is_empty() {
        true => tr("手动添加").into(),
        false => item.presets.join(tr("、")),
    }
}

/// 这一行的状态；`current` 是常驻进程的版本（同一版、内容不一样的是改动过）。
fn state(item: &SkillDir, current: &str) -> String {
    if !item.error.is_empty() {
        return item.error.clone();
    }
    match item.state {
        SkillState::Installed => tf!("已安装 · {version}", version = item.version.as_str()),
        SkillState::Outdated if item.version == current => tr("已改动").into(),
        SkillState::Outdated => tf!("旧版 · {version}", version = item.version.as_str()),
        SkillState::Foreign => tr("已有其他 kuai 技能").into(),
        SkillState::Absent | SkillState::Other => tr("未安装").into(),
    }
}
