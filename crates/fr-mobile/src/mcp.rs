//! 主机页的「MCP」（同电脑版「管理此主机」的那一页，写的字、规则都在 [`fr_front::mcp`]）。
//!
//! 界面拿着主机回的那一份（[`fr_core::mcp::Board`] 的 JSON）：看的几样是照它算的函数，不联网，边填边算；改动的几样是
//! [`Core`] 的方法，回改完以后的那一份。

use fr_core::mcp::{Agree, Board, Check, Entry, Import, Imported, Range, Save, Switch, method};
use fr_core::protocol::CAP_MCP;
use fr_core::store::now_ms;
use fr_front::mcp::{
    self as front, McpAdd, McpAllow, McpAsk, McpCheck, McpChosen, McpDraft, McpImport, McpOne,
    McpPage, McpPick, McpRange, McpSide, McpTook,
};
use fr_front::sync::Clock;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 导入以后：新的那一份，和逐条的结果。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct McpImported {
    pub board: String,
    pub done: Vec<McpTook>,
}

fn read(board: &str) -> Board {
    serde_json::from_str(board).unwrap_or_default()
}

/// 要加的那一条：粘贴的第 `index` 条，或者常用的 `common`。
fn wanted(text: &str, index: u32, common: &str) -> Option<Entry> {
    match common.is_empty() {
        true => front::pasted(text, index),
        false => front::common(common),
    }
}

/// 清单；`checking` 是正在检查的几个的编号。
#[uniffi::export]
pub fn mcp_page(board: String, checking: Vec<String>) -> McpPage {
    front::page(&read(&board), &checking)
}

/// 主机页那一行写的：几个、要人处理的。
#[uniffi::export]
pub fn mcp_side(board: String) -> McpSide {
    front::side(&read(&board))
}

/// 要检查的几个。
#[uniffi::export]
pub fn mcp_checkable(board: String) -> Vec<String> {
    front::checkable(&read(&board))
}

/// `after` 里新来的：接着检查这几个。
#[uniffi::export]
pub fn mcp_added(before: String, after: String) -> Vec<String> {
    front::added(&read(&before), &read(&after))
}

/// 单个服务；没有的是 None。`offset` 是手机所在时区比 UTC 快几分钟。
#[uniffi::export]
pub fn mcp_one(board: String, id: String, checking: Vec<String>, offset: i32) -> Option<McpOne> {
    let clock = Clock {
        now: now_ms(),
        offset,
    };
    front::one(&read(&board), &id, &checking, clock)
}

/// 使用范围：`only` 是选着的几个项目，所有项目的是 None。
#[uniffi::export]
pub fn mcp_range(board: String, only: Option<Vec<String>>) -> McpRange {
    front::range(&read(&board), only.as_deref())
}

/// 添加页，照输入框里的字。
#[uniffi::export]
pub fn mcp_add(board: String, text: String) -> McpAdd {
    front::add(&read(&board), &text)
}

/// 添加的那一页要填的。
#[uniffi::export]
pub fn mcp_draft_new(text: String, index: u32, common: String) -> Option<McpDraft> {
    wanted(&text, index, &common).map(|entry| front::draft_new(&entry))
}

/// 编辑；没有的、由插件提供的是 None。
#[uniffi::export]
pub fn mcp_draft_edit(board: String, id: String) -> Option<McpDraft> {
    front::draft_edit(&read(&board), &id)
}

/// 跟着填的变的几样。
#[uniffi::export]
pub fn mcp_check(board: String, draft: McpDraft) -> McpCheck {
    front::check(&read(&board), &draft)
}

/// 导入：能导入的、选着的，`take` 是移到 Kuai。
#[uniffi::export]
pub fn mcp_import(board: String, chosen: Vec<McpChosen>, take: bool) -> McpImport {
    front::import(&read(&board), &chosen, take)
}

/// 把程序自己配的同名服务移到 Kuai 的确认；移不了的是 None。
#[uniffi::export]
pub fn mcp_takeover(board: String, id: String, program: String) -> Option<McpAsk> {
    front::takeover(&read(&board), &id, &program)
}

/// 开始、停止往一家程序的配置文件里写的确认。
#[uniffi::export]
pub fn mcp_agree(board: String, program: String, on: bool) -> Option<McpAsk> {
    front::agree(&read(&board), &program, on)
}

/// 确认 AI 加的。
#[uniffi::export]
pub fn mcp_allow(board: String, id: String) -> Option<McpAllow> {
    front::allow(&read(&board), &id)
}

impl Core {
    fn mcp(&self, host: &str, method: &str, params: Value) -> Result<String, CoreError> {
        let conn = self.live(host)?;
        let board: Board = runtime().block_on(conn.mcp(method, params))?;
        Ok(json!(board).to_string())
    }

    fn mcp_take(&self, host: &str, ask: Import) -> Result<McpImported, CoreError> {
        let conn = self.live(host)?;
        let done: Imported = runtime().block_on(conn.mcp(method::IMPORT, json!(ask)))?;
        Ok(McpImported {
            done: front::took(&done, ask.take),
            board: json!(done.board).to_string(),
        })
    }

    fn mcp_put(&self, host: &str, save: Save) -> Result<String, CoreError> {
        self.mcp(host, method::SAVE, json!(save))
    }
}

#[uniffi::export]
impl Core {
    /// 主机页有没有「MCP」一行：连着、主机有这项功能。
    pub fn can_mcp(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_MCP))
    }

    pub fn mcp_list(&self, host: String) -> Result<String, CoreError> {
        self.mcp(&host, method::LIST, json!({}))
    }

    /// 不用填的直接加（[`mcp_draft_new`] 说的那一条）。
    pub fn mcp_save_new(
        &self,
        host: String,
        text: String,
        index: u32,
        common: String,
    ) -> Result<String, CoreError> {
        let entry = wanted(&text, index, &common)
            .ok_or_else(|| anyhow::anyhow!("nothing to add at {index}"))?;
        self.mcp_put(&host, front::save_entry(&entry))
    }

    /// 存下填好的；没填对的是错误（说是哪一项）。
    pub fn mcp_save(
        &self,
        host: String,
        board: String,
        draft: McpDraft,
    ) -> Result<String, CoreError> {
        let save = front::save(&read(&board), &draft).map_err(|err| anyhow::anyhow!(err))?;
        self.mcp_put(&host, save)
    }

    pub fn mcp_switch(
        &self,
        host: String,
        id: String,
        program: String,
        on: bool,
    ) -> Result<String, CoreError> {
        self.mcp(&host, method::SWITCH, json!(Switch { id, program, on }))
    }

    /// 改使用范围；所有项目的 `only` 是 None。
    pub fn mcp_set_range(
        &self,
        host: String,
        id: String,
        only: Option<Vec<String>>,
    ) -> Result<String, CoreError> {
        self.mcp(&host, method::RANGE, json!(Range { id, only }))
    }

    /// 允许看到的那一版。
    pub fn mcp_permit(&self, host: String, ask: McpAllow) -> Result<String, CoreError> {
        self.mcp(&host, method::ALLOW, json!(front::allowed(&ask)))
    }

    /// 删除的确认，别的主机跟着删的也写上。
    pub fn mcp_removal(&self, host: String, board: String, id: String) -> Option<McpAsk> {
        let also = self.sync_also_gone(host, front::sync_key(&id));
        front::removal(&read(&board), &id, &also)
    }

    pub fn mcp_remove(&self, host: String, id: String) -> Result<String, CoreError> {
        self.mcp(&host, method::REMOVE, json!({ "id": id }))
    }

    /// 连一次看通不通，等到检查完。
    pub fn mcp_probe(&self, host: String, ids: Vec<String>) -> Result<String, CoreError> {
        self.mcp(&host, method::CHECK, json!(Check { ids }))
    }

    pub fn mcp_set_agree(
        &self,
        host: String,
        program: String,
        on: bool,
    ) -> Result<String, CoreError> {
        self.mcp(&host, method::AGREE, json!(Agree { program, on }))
    }

    /// 导入选着的几个。
    pub fn mcp_import_picked(
        &self,
        host: String,
        board: String,
        chosen: Vec<McpChosen>,
        take: bool,
    ) -> Result<McpImported, CoreError> {
        self.mcp_take(&host, front::import_items(&read(&board), &chosen, take))
    }

    /// 没成的一条再来一次。
    pub fn mcp_import_retry(
        &self,
        host: String,
        pick: McpPick,
        take: bool,
    ) -> Result<McpImported, CoreError> {
        self.mcp_take(&host, front::retry(&pick, take))
    }

    /// 把程序 `program` 自己配的同名服务移到 Kuai。
    pub fn mcp_take_over(
        &self,
        host: String,
        board: String,
        id: String,
        program: String,
    ) -> Result<McpImported, CoreError> {
        let ask = front::takeover_items(&read(&board), &id, &program);
        self.mcp_take(&host, ask)
    }
}
