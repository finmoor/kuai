//! 放到后台、还没跑完的命令（[`fr_plugin::proto::RecInfo::background`]）。
//!
//! 记录里的写法（2.1.353～2.1.358 上核对过）：
//!
//! - 放到后台的（一开始就放的、跑久了转过去的），结果那一行的 `toolUseResult` 写着 `backgroundTaskId`；
//! - 跑完了有一条 `<task-notification>`，写着起它的调用 `tool-use-id` 和 `status`。没写 `status` 的是中途说
//!   一声（像是在等输入），还在跑。上次退出时没跑完的，接着聊时几条合成一条，只写各自的 `task-id`；
//! - `TaskStop` 停掉的不另发通知，它的结果里写着 `task_id`；
//! - 压缩对话时每个任务写一行附件 `task_status`，写着现在的状态。
//!
//! 命令跑没跑和对话走到哪一支没关系：回退以后，起它、停它的那几行可能不在当前这一支上。所以每一行都看，不跟着
//! 当前那一支读。人在 Claude Code 的界面上停掉的，记录里什么都不写，会一直列到程序退出。

use fr_plugin::proto::RecBackground;
use serde_json::Value;

/// 没有这几串字的行不用展开。
const MARKS: [&[u8]; 4] = [
    b"\"backgroundTaskId\"",
    b"\"task_id\"",
    b"<task-notification>",
    b"\"task_status\"",
];

#[derive(Default)]
pub struct Jobs {
    /// 起它的调用、它自己，先起的在前
    going: Vec<(String, RecBackground)>,
}

impl Jobs {
    pub fn list(&self) -> Vec<RecBackground> {
        self.going.iter().map(|(_, job)| job.clone()).collect()
    }

    /// 读到一行（`user`、`attachment`）。变了是真。
    pub fn read(&mut self, line: &[u8]) -> bool {
        if !MARKS.iter().any(|mark| super::find(line, mark).is_some()) {
            return false;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return false;
        };
        let (blocks, detail) = (&value["message"]["content"], &value["toolUseResult"]);
        let mut moved = false;
        if let Some(id) = detail["backgroundTaskId"].as_str() {
            let call = (blocks.as_array().into_iter().flatten())
                .find_map(|block| block["tool_use_id"].as_str())
                .unwrap_or_default();
            self.over(|_, job| job == id);
            let job = RecBackground {
                id: id.to_string(),
                at: super::time_of(&value).unwrap_or(0),
            };
            self.going.push((call.to_string(), job));
            moved = true;
        }
        if let Some(id) = detail["task_id"].as_str() {
            moved |= self.over(|_, job| job == id);
        }
        let attachment = &value["attachment"];
        if attachment["type"] == "task_status"
            && attachment["status"] != "running"
            && let Some(id) = attachment["taskId"].as_str()
        {
            moved |= self.over(|_, job| job == id);
        }
        for text in texts(blocks).chain(texts(&attachment["prompt"])) {
            moved |= self.told(text);
        }
        moved
    }

    /// 通知，可能几条连在一起。
    fn told(&mut self, text: &str) -> bool {
        const HEAD: &str = "<task-notification>";
        if !text.trim_start().starts_with(HEAD) {
            return false;
        }
        let mut moved = false;
        for one in text.split(HEAD) {
            if super::tag(one, "status").is_none() {
                continue;
            }
            let by = super::tag(one, "tool-use-id");
            let named = |id: &str| one.contains(&format!("<task-id>{id}</task-id>"));
            moved |= self.over(|call, job| by == Some(call) || named(job));
        }
        moved
    }

    /// 跑完了、停了：`which` 照起它的调用、它的编号认。
    fn over(&mut self, which: impl Fn(&str, &str) -> bool) -> bool {
        let before = self.going.len();
        self.going.retain(|(call, job)| !which(call, &job.id));
        self.going.len() != before
    }
}

/// 一段内容里的文字：整段是字的，或者一组块里的文字块。
fn texts(content: &Value) -> impl Iterator<Item = &str> {
    let blocks = content.as_array().into_iter().flatten();
    (content.as_str().into_iter()).chain(blocks.filter_map(|block| block["text"].as_str()))
}
