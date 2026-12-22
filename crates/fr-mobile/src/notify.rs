//! 主机页的「通知」（同电脑版「管理此主机」的那一页，见 [`fr_core::notice`]）：通知渠道的列表，添加、编辑、
//! 停用、删除、发测试通知。任务详情里写的触发器也在这里（手机上只看）。

use std::collections::HashMap;

use fr_core::notice::{Board, Destination, Filled, method};
use fr_core::protocol::CAP_NOTIFY;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::form::FormCell;
use crate::ssh::runtime;

/// 「通知」页的一个渠道。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NotifyLine {
    pub id: String,
    pub name: String,
    /// 「Webhook · 飞书」
    pub channel: String,
    /// 要哪几类（「、」连着）
    pub kinds: String,
    pub state: String,
    /// 状态的颜色：`ok`、`warn`、`bad`；空的不上色
    pub tone: String,
    /// 没发出去、不能用的原因
    pub note: String,
    pub enabled: bool,
    /// 提供它的插件在：能测试、编辑、停用。不在的只能删除
    pub usable: bool,
}

/// 添加、编辑一个（[`fr_core::notice::Draft`]）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NotifyDraft {
    /// 改的是哪个；新加的是空的
    pub id: String,
    pub name: String,
    /// 选着的那种渠道
    pub channel: String,
    pub channels: Vec<NotifyChannel>,
    pub kinds: Vec<NotifyKind>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NotifyChannel {
    pub key: String,
    pub name: String,
    /// 名称空着时框里的字
    pub unnamed: String,
    pub cells: Vec<FormCell>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NotifyKind {
    pub id: String,
    pub name: String,
    /// 另装的插件带来的：哪个插件
    pub plugin: String,
    pub on: bool,
}

/// 填好的，交回来存、测试。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NotifyFilled {
    pub id: String,
    pub name: String,
    pub channel: String,
    /// 各格的编号 → 写着的
    pub typed: HashMap<String, String>,
    /// 勾着的类型
    pub kinds: Vec<String>,
}

/// 任务详情里写的触发器（[`fr_core::tasks::TriggerLook`]）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TriggerInfo {
    /// 「文件有改动 · ~/app/src」
    pub text: String,
    /// 没生效的原因；生效着的是空的
    pub error: String,
}

fn lines(board: &Board) -> Vec<NotifyLine> {
    (board.view().into_iter())
        .map(|row| NotifyLine {
            id: row.id,
            name: row.name,
            channel: row.channel,
            kinds: row.kinds,
            state: row.state,
            tone: row.tone.to_string(),
            note: row.note,
            enabled: row.enabled,
            usable: row.usable,
        })
        .collect()
}

fn draft_of(board: &Board, id: &str) -> NotifyDraft {
    let draft = board.draft(id);
    NotifyDraft {
        id: draft.id,
        name: draft.name,
        channel: draft.channel,
        channels: (draft.channels.into_iter())
            .map(|one| NotifyChannel {
                key: one.key,
                name: one.name,
                unnamed: one.unnamed,
                cells: one.cells.into_iter().map(FormCell::from).collect(),
            })
            .collect(),
        kinds: (draft.kinds.into_iter())
            .map(|one| NotifyKind {
                id: one.id,
                name: one.name,
                plugin: one.plugin,
                on: one.on,
            })
            .collect(),
    }
}

impl Core {
    fn notify(&self, host: &str, method: &str, params: Value) -> Result<Board, CoreError> {
        let conn = self.live(host)?;
        Ok(runtime().block_on(conn.notify(method, params))?)
    }

    fn notify_built(&self, host: &str, filled: NotifyFilled) -> Result<Destination, CoreError> {
        let board = self.notify(host, method::LIST, json!({}))?;
        let filled = Filled {
            id: filled.id,
            name: filled.name,
            channel: filled.channel,
            typed: filled.typed.into_iter().collect(),
            kinds: filled.kinds,
        };
        (board.build(&filled)).map_err(|err| anyhow::anyhow!(err).into())
    }
}

#[uniffi::export]
impl Core {
    /// 主机页有没有「通知」一行、任务有没有触发器：连着、主机有这项功能。
    pub fn can_notify(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_NOTIFY))
    }

    /// 各个通知渠道。
    pub fn notify_list(&self, host: String) -> Result<Vec<NotifyLine>, CoreError> {
        Ok(lines(&self.notify(&host, method::LIST, json!({}))?))
    }

    /// 添加（`id` 空着）、编辑一个：能选哪几种渠道、各要填什么。
    pub fn notify_draft(&self, host: String, id: String) -> Result<NotifyDraft, CoreError> {
        let board = self.notify(&host, method::LIST, json!({}))?;
        Ok(draft_of(&board, &id))
    }

    /// 存下填好的；没填对的是错误（说是哪一项）。
    pub fn notify_save(
        &self,
        host: String,
        filled: NotifyFilled,
    ) -> Result<Vec<NotifyLine>, CoreError> {
        let wanted = self.notify_built(&host, filled)?;
        Ok(lines(&self.notify(&host, method::SET, json!(wanted))?))
    }

    /// 照填着的发一条测试通知，不存；没发出去的是错误（原因）。
    pub fn notify_try(&self, host: String, filled: NotifyFilled) -> Result<(), CoreError> {
        let wanted = self.notify_built(&host, filled)?;
        self.notify(&host, method::TEST, json!({ "destination": wanted }))?;
        Ok(())
    }

    /// 往存着的一个发一条测试通知。没发出去的是错误，原因也记在它那一行。
    pub fn notify_test(&self, host: String, id: String) -> Result<Vec<NotifyLine>, CoreError> {
        let board = self.notify(&host, method::TEST, json!({ "id": id }))?;
        Ok(lines(&board))
    }

    /// 停用、启用。
    pub fn notify_toggle(&self, host: String, id: String) -> Result<Vec<NotifyLine>, CoreError> {
        let board = self.notify(&host, method::LIST, json!({}))?;
        match board.toggled(&id) {
            Some(wanted) => Ok(lines(&self.notify(&host, method::SET, json!(wanted))?)),
            None => Ok(lines(&board)),
        }
    }

    pub fn notify_remove(&self, host: String, id: String) -> Result<Vec<NotifyLine>, CoreError> {
        let board = self.notify(&host, method::REMOVE, json!({ "id": id }))?;
        Ok(lines(&board))
    }

    /// 任务 `task` 挂着的触发器：写成的一句、没生效的原因。没挂的、主机不认得的是空的。
    pub fn task_trigger(
        &self,
        host: String,
        task: String,
    ) -> Result<Option<TriggerInfo>, CoreError> {
        let conn = self.live(&host)?;
        let found = (self.inner)
            .read_board(&host, |board| board.task_def(&task).cloned())
            .flatten()
            .filter(|task| task.on.is_some() && conn.can(CAP_NOTIFY));
        let Some(task) = found else {
            return Ok(None);
        };
        let got = runtime().block_on(conn.task_triggers())?;
        Ok(got.look(&task).map(|look| TriggerInfo {
            text: look.text,
            error: look.error,
        }))
    }
}
