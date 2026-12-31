//! `kuai oneshot`：一次性问答用哪家程序；`kuai repo message`：照要提交的改动写提交说明。

use anyhow::Result;
use fr_core::i18n::{tr, trc};
use fr_core::oneshot::{self as api, Choice, Message, MessageAsk, Setting};
use fr_core::program::Program;
use fr_core::protocol::ApiError;
use fr_core::tf;
use serde_json::json;

use super::args::OneshotCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};

pub fn oneshot(ctx: &Ctx, cmd: OneshotCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let setting: Setting = match cmd {
        OneshotCmd::Status => client.call_as(api::GET, json!({}))?,
        OneshotCmd::Set {
            program,
            model,
            effort,
            tier,
        } => {
            let setting: Setting = client.call_as(api::GET, json!({}))?;
            let choice = Choice {
                model: model.unwrap_or_default(),
                effort: effort.unwrap_or_default(),
                tier: tier.unwrap_or_default(),
                ..named(&setting, program)?
            };
            client.call_as(api::SET, json!(choice))?
        }
        OneshotCmd::Clear => client.call_as(api::SET, json!(Choice::default()))?,
    };
    if ctx.json {
        return out::json(&setting);
    }
    if ctx.quiet {
        return out::ids(
            setting
                .programs
                .iter()
                .map(|one| match one.preset.as_str() {
                    "" => one.program.as_str(),
                    preset => preset,
                }),
        );
    }
    if setting.programs.is_empty() {
        errln!("{}", tr("没有可用的程序"));
        return Ok(());
    }
    let mut table = Table::new(&[tr("程序"), tr("名称"), tr("状态"), tr("模型")]);
    let seat = setting.using.as_ref().and_then(|using| setting.seat(using));
    for one in &setting.programs {
        let using = (setting.using.as_ref()).filter(|_| seat == Some(one));
        let state = match (using, one.installed) {
            _ if !one.why.is_empty() => tr("不支持"),
            (_, false) => tr("未安装"),
            (Some(_), _) if setting.chosen.is_some() => tr("使用中"),
            (Some(_), _) => tr("使用中（自动）"),
            (None, _) => "",
        };
        table.row(vec![
            one.program.clone(),
            one.name.clone(),
            state.into(),
            using.map_or(String::new(), |using| {
                let model = match using.model.as_str() {
                    "" => tr("默认"),
                    model => model,
                };
                let effort = match using.effort.as_str() {
                    "" => api::EFFORT,
                    effort => effort,
                };
                format!("{model} · {}", fr_core::task_text::effort(effort))
            }),
        ]);
    }
    table.print()
}

/// 写的是哪一个：程序的编号，或者一个预设的编号、名称。认不出的照写的交给主机，由它说不支持。
fn named(setting: &Setting, query: String) -> Result<Choice> {
    if Program::by_id(&query).is_some_and(|program| program != Program::OTHER) {
        return Ok(Choice {
            program: query,
            ..Choice::default()
        });
    }
    let presets: Vec<_> = (setting.programs.iter())
        .filter(|one| !one.preset.is_empty())
        .collect();
    let one = out::resolve(&presets, &query, trc("对象", "预设"), |one| {
        (&one.preset, &one.name)
    })?;
    Ok(Choice {
        program: one.program.clone(),
        preset: one.preset.clone(),
        ..Choice::default()
    })
}

fn name_of(program: &str) -> String {
    Program::by_id(program).map_or(program.to_string(), |one| one.name.to_string())
}

pub fn message(
    ctx: &Ctx,
    client: &mut Client,
    repo: String,
    amend: bool,
    program: Option<String>,
    model: Option<String>,
) -> Result<()> {
    let using = match (program, model) {
        (None, None) => None,
        // 只写了模型：还是现在用的那家
        (None, Some(model)) => {
            let setting: Setting = client.call_as(api::GET, json!({}))?;
            setting.using.map(|using| Choice { model, ..using })
        }
        (Some(program), model) => {
            let setting: Setting = client.call_as(api::GET, json!({}))?;
            Some(Choice {
                model: model.unwrap_or_default(),
                ..named(&setting, program)?
            })
        }
    };
    let ask = MessageAsk { repo, amend, using };
    let made: Message = client
        .call_as(api::MESSAGE, json!(ask))
        .inspect_err(|err| {
            // 为什么没成：`{"why": "login"}`
            if ctx.json
                && let Some(ApiError { details, .. }) = err.downcast_ref()
                && !details.is_null()
            {
                let _ = out::json(details);
            }
        })?;
    if ctx.json {
        return out::json(&made);
    }
    outln!("{}", made.text);
    if made.cut && !ctx.quiet {
        let program = name_of(&made.using.program);
        errln!(
            "{}",
            tf!("改动较多，{program} 仅读取了其中一部分。", program)
        );
    }
    Ok(())
}
