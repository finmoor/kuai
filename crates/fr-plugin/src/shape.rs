//! 每个方法的参数、回答是什么样子：找写错的（读不成的、多出来的键）。开发模式的收发记录、
//! `kuai plugin call`、开发文档的核对都照这一张表。

use fr_core::agent::Caps;
use fr_core::export::Exported;
use fr_core::forge::Request;
use fr_core::i18n::tr;
use fr_core::plugins::{Options, Outcome, Secrets};
use fr_core::preview::Preview;
use fr_core::tf;
use fr_core::view;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::proto::*;
use crate::rpc;
use crate::unread::unread;

/// 一段 JSON 应该是什么样子。
#[derive(Clone, Copy)]
pub struct Shape {
    unread: fn(&Value) -> Result<Vec<String>, String>,
    written: fn(&Value) -> Result<Value, String>,
    faults: fn(&Value) -> Vec<String>,
}

/// 页面的几块：写坏的读得进去（当不认得的），另外查。
fn blocks(value: &Value) -> Vec<String> {
    view::faults(&value["blocks"])
}

fn block(value: &Value) -> Vec<String> {
    view::faults(&Value::from(vec![value.clone()]))
}

/// 没有别的要说的：`{}`，写成 `null` 也认。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Option<Empty>")]
pub struct Nothing {}

#[derive(Deserialize)]
struct Empty {}

impl From<Option<Empty>> for Nothing {
    fn from(_: Option<Empty>) -> Nothing {
        Nothing {}
    }
}

/// 列表、文字很长的，找多出来的键时只看前面这么多。
const ITEMS: usize = 20;
const CHARS: usize = 200;

impl Shape {
    pub const fn of<T: DeserializeOwned + Serialize + PartialEq>() -> Shape {
        Shape {
            unread: unread::<T>,
            written: |value| {
                let read: T = rpc::read(value.clone())?;
                serde_json::to_value(read).map_err(|err| err.to_string())
            },
            faults: |_| Vec::new(),
        }
    }

    /// 页面里的一块。
    pub const BLOCK: Shape = Shape::of::<view::Block>().also(block);

    const fn also(self, faults: fn(&Value) -> Vec<String>) -> Shape {
        Shape { faults, ..self }
    }

    /// 没人读的键；读不成的、有几块写坏了的回哪里不对。
    pub fn unread(&self, value: &Value) -> Result<Vec<String>, String> {
        let keys = (self.unread)(value)?;
        match (self.faults)(value) {
            faults if faults.is_empty() => Ok(keys),
            faults => Err(faults.join(tr("、"))),
        }
    }

    /// 读进来、照代码写出去的样子。
    pub fn written(&self, value: &Value) -> Result<Value, String> {
        (self.written)(value)
    }

    /// 写错的，给人看的一句；没有是 None。
    pub fn wrong(&self, value: &Value) -> Option<String> {
        match self.unread(&short(value)) {
            Ok(keys) if keys.is_empty() => None,
            Ok(keys) => Some(tf!("无法识别的项：{keys}", keys = keys.join(tr("、")))),
            Err(err) => Some(tf!("格式错误：{err}", err = err)),
        }
    }
}

/// 长的截短：找一个键要把整段读两遍。
fn short(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().take(ITEMS).map(short).collect(),
        Value::Object(map) => (map.iter())
            .map(|(key, value)| (key.clone(), short(value)))
            .collect(),
        Value::String(text) if text.len() > CHARS => {
            text.chars().take(CHARS).collect::<String>().into()
        }
        other => other.clone(),
    }
}

/// 一个方法：名字、参数、回答（通知没有）。
pub struct Method {
    pub name: &'static str,
    pub params: Shape,
    pub answer: Option<Shape>,
}

/// 方括号里的是读完另外查的。
macro_rules! methods {
    ($($name:literal $params:ty $([$faults:ident])? $(=> $answer:ty $([$more:ident])?)?;)*) => {
        &[$(Method {
            name: $name,
            params: Shape::of::<$params>()$(.also($faults))?,
            answer: methods!(@ $($answer $([$more])?)?),
        }),*]
    };
    (@ $answer:ty $([$more:ident])?) => { Some(Shape::of::<$answer>()$(.also($more))?) };
    (@) => { None };
}

/// kuaid 发给插件的。
pub const FROM_KUAID: &[Method] = methods! {
    "initialize" Initialize => Initialized;
    "session.open" SessionOpen => Nothing;
    "session.close" SessionClose;
    "bind.set" BindSet;
    "config.resolve" ConfigAsk => ConfigResolved;
    "launch" LaunchAsk => Plan;
    "resume" LaunchAsk => Plan;
    "locate" LocateAsk => Located;
    "records.read" RecordsAsk => Records;
    "records.image" ImageAsk => ImageData;
    "sessions.list" SessionsAsk => Sessions;
    "sessions.search" SearchAsk => Searched;
    "handoff.path" HandoffAsk => HandoffPath;
    "carry.apply" CarryAsk => CarryPlan;
    "carry.sync" CarrySync => CarrySynced;
    "carry.own" Ctx => CarryOwned;
    "service.sync" ServiceSync => ServiceSynced;
    "caps" CapsQuery => Caps;
    "oneshot" OneshotAsk => Oneshot;
    "quota" QuotaQuery => QuotaRead;
    "quota.reset" QuotaResetAsk => fr_core::quota::Reset;
    "view" ViewAsk => View;
    "act.send" ActSend => Nothing;
    "act.interrupt" ActInterrupt => Nothing;
    "act.push" ActPush => Nothing;
    "act.answer" ActAnswer => Nothing;
    "act.aside" ActAside => Asided;
    "option.set" OptionSet => Nothing;
    "preview.open" PreviewAsk => Preview;
    "hosts.list" HostsAsk => HostsListed;
    "reach.command" ReachAsk => ReachCommand;
    "connect.test" ConnectTest => Tested;
    "connect.open" ConnectOpen => ConnectOpened;
    "connect.close" ConnectClose;
    "files.open" FilesOpen => FilesOpened;
    "files.list" FilesAt => FilesListed;
    "files.stat" FilesAt => FileEntry;
    "files.get" FilesGet => Nothing;
    "files.put" FilesPut => Nothing;
    "files.mkdir" FilesAt => Nothing;
    "files.rename" FilesRename => Nothing;
    "files.chmod" FilesChmod => Nothing;
    "files.remove" FilesRemove => Nothing;
    "files.close" FilesClose;
    "notify.send" NotifySend => Nothing;
    "events.push" EventsPush => Nothing;
    "trigger.watch" TriggerWatch => Nothing;
    "trigger.unwatch" TriggerUnwatch => Nothing;
    "job.plan" JobAsk => JobPlan;
    "step.run" StepAsk => StepDone;
    "runner.wrap" RunnerAsk => RunnerPlan;
    "runner.done" RunnerDone => Nothing;
    "export.render" ExportRender => Exported;
    "command.run" CommandRun => Outcome;
    "link.open" LinkOpen => Outcome;
    "mention.list" MentionList => MentionsListed;
    "catalog.search" CatalogSearch => CatalogFound;
    "context.open" ContextOpen => ContextText;
    "forge.requests" ForgeRequests => RequestsListed;
    "forge.checks" ForgeChecks => ChecksListed;
    "forge.test" ForgeTest => Tested;
    "forge.create" ForgeCreate => Request;
    "view.open" ViewOpen => ViewContent [blocks];
    "view.select" ViewSelect => ViewContent [blocks];
    "view.action" ViewAction => Outcome;
    "view.close" ViewClose;
    "secret.list" SecretList => Secrets;
    "secret.get" SecretGet => SecretGot;
    "field.options" FieldAsk => Options;
    "share.changed" ShareChanged;
    "ping" Value;
    "cancel" Cancel;
};

/// 插件发给 kuaid 的。
pub const FROM_PLUGIN: &[Method] = methods! {
    "pong" Value;
    "host.sessions" Nothing => HostSessions;
    "host.mcp.list" Nothing => HostServers;
    "host.skill.list" Nothing => HostSkills;
    "host.notice" HostNotice => HostNoticed;
    "host.memory.projects" Nothing => HostProjects;
    "host.memory.search" HostMemory => HostNotes;
    "host.memory.read" HostMemory => HostNote;
    "host.memory.save" HostMemory => HostNote;
    "host.memory.archive" HostMemory => Nothing;
    "host.ask" HostAsk => HostAnswer;
    "host.progress" HostProgress;
    "host.keep.get" HostKeep => HostKept;
    "host.keep.set" HostKeep => Nothing;
    "host.keep.delete" HostKeep => Nothing;
    "host.share.list" Nothing => HostShared;
    "host.share.set" HostShare => Nothing;
    "host.share.delete" HostShare => Nothing;
    "host.log" HostLog;
    "records.dirty" RecordsDirty;
    "carry.lost" CarryLost;
    "trigger.fired" TriggerFired;
    "trigger.state" TriggerState;
    "step.output" StepSaid;
    "oneshot.output" OneshotSaid;
    "connect.state" ConnectState;
    "view.changed" ViewChanged [blocks];
};

pub fn from_kuaid(name: &str) -> Option<&'static Method> {
    FROM_KUAID.iter().find(|one| one.name == name)
}

pub fn from_plugin(name: &str) -> Option<&'static Method> {
    FROM_PLUGIN.iter().find(|one| one.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 写错的说得出是哪一格() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let run = from_kuaid("command.run").unwrap().answer.unwrap();
        assert_eq!(run.wrong(&json!({ "message": "好了" })), None);
        assert_eq!(
            run.wrong(&json!({ "mesage": "好了" })).unwrap(),
            "无法识别的项：mesage"
        );
        let wrong = run.wrong(&json!({ "message": 3 })).unwrap();
        assert!(wrong.starts_with("格式错误：message: "), "{wrong}");
        // 列表里的写明是第几个
        let list = from_kuaid("hosts.list").unwrap().answer.unwrap();
        let wrong = list.wrong(&json!({ "hosts": [{ "id": "a" }, { "id": 1 }] }));
        assert!(wrong.unwrap().contains("hosts[1].id: "));
        assert!(from_plugin("host.progres").is_none());
        // 写坏的一块读得进去，照样说
        let page = from_kuaid("view.open").unwrap().answer.unwrap();
        let good = json!({ "blocks": [{ "kind": "text", "text": "好" }] });
        assert_eq!(page.wrong(&good), None);
        let bad = json!({ "blocks": [{ "kind": "text", "text": "好" }, { "kind": "code" }] });
        assert!(page.wrong(&bad).unwrap().contains("blocks[1]（code）"));
    }

    #[test]
    fn 很长的只看前面() {
        let items: Vec<Value> = (0..5000)
            .map(|n| json!({ "id": n, "x": "字".repeat(999) }))
            .collect();
        let short = short(&json!({ "items": items }));
        assert_eq!(short["items"].as_array().unwrap().len(), ITEMS);
        assert_eq!(
            short["items"][0]["x"].as_str().unwrap().chars().count(),
            CHARS
        );
    }
}
