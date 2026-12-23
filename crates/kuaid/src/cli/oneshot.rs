//! `kuai oneshot`：一次性问答用哪家程序；`kuai repo message`：照要提交的改动写提交说明。

use anyhow::Result;
use fr_core::i18n::tr;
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
        OneshotCmd::Set { program, model } => {
            let choice = Choice {
                program,
                model: model.unwrap_or_default(),
            };
            client.call_as(api::SET, json!(choice))?
        }
        OneshotCmd::Clear => client.call_as(api::SET, json!(Choice::default()))?,
    };
    if ctx.json {
        return out::json(&setting);
    }
    if ctx.quiet {
        return out::ids(setting.programs.iter().map(|one| one.program.as_str()));
    }
    if setting.programs.is_empty() {
        errln!("{}", tr("没有可用的程序"));
        return Ok(());
    }
    let mut table = Table::new(&[tr("程序"), tr("名称"), tr("状态"), tr("模型")]);
    for one in &setting.programs {
        let using = (setting.using.as_ref()).filter(|using| using.program == one.program);
        let state = match (using, one.installed) {
            (_, false) => tr("未安装"),
            (Some(_), _) if setting.chosen.is_some() => tr("使用中"),
            (Some(_), _) => tr("使用中（自动）"),
            (None, _) => "",
        };
        table.row(vec![
            one.program.clone(),
            name_of(&one.program),
            state.into(),
            using.map_or(String::new(), |using| match using.model.as_str() {
                "" => tr("默认").to_string(),
                model => model.to_string(),
            }),
        ]);
    }
    table.print()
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
            let program = setting.using.map(|using| using.program);
            Some(Choice {
                program: program.unwrap_or_default(),
                model,
            })
            .filter(|using| !using.program.is_empty())
        }
        (Some(program), model) => Some(Choice {
            program,
            model: model.unwrap_or_default(),
        }),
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
