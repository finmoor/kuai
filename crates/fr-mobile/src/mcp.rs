//! 主机页的「MCP」（同电脑版「管理此主机」的那一页，写的字、规则都在 [`fr_front::mcp`]）。
//!
//! 界面拿着主机回的那一份（[`fr_core::mcp::Board`] 的 JSON）：看的几样是照它算的函数，不联网，边填边算；改动的几样是
//! [`Core`] 的方法，回改完以后的那一份。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_core::callback::{self, Listening, Stop};
use fr_core::i18n::tr;
use fr_core::mcp::{
    Adopt, Adopted, Agree, Board, Check, Entry, Logging, Login, LoginEnd, Mend, Range, Save,
    Switch, method,
};
use fr_core::oauth;
use fr_core::protocol::{CAP_MCP, CAP_MCP_LOGIN};
use fr_core::store::now_ms;
use fr_front::mcp::{
    self as front, McpAdd, McpAdopt, McpAllow, McpAsk, McpCheck, McpChosen, McpDraft, McpElse,
    McpHost, McpLogin, McpOne, McpPage, McpPick, McpPlace, McpRange, McpSide, McpSteps, McpTook,
};
use fr_front::pick::{self, PickOffer};
use fr_front::sync::Clock;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 接管、从配置中移除以后：新的那一份，和逐条的结果。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct McpAdopted {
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

/// 另一台主机 `host` 上的：只有那台能用的，和它的程序自行配置的。
#[uniffi::export]
pub fn mcp_there(board: String, host: String, checking: Vec<String>) -> McpPage {
    front::there(&read(&board), &host, &checking)
}

/// 一台主机和它的清单（[`McpPlace`]）；没读到的是 None。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct McpSpot {
    pub name: String,
    pub board: Option<String>,
    pub checking: Vec<String>,
    /// 没连着时写什么，连着的是空的
    pub note: String,
}

/// 一个服务在各台主机上：「主机」的各行、依次登录第几台、哪几台还没检查过。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct McpHosts {
    pub list: Vec<McpHost>,
    pub logins: Vec<u32>,
    pub unchecked: Vec<bool>,
}

/// 各台的清单交给 `tell`。
fn placed<T>(spots: &[McpSpot], tell: impl FnOnce(&[McpPlace]) -> T) -> T {
    let boards: Vec<Option<Board>> = (spots.iter())
        .map(|spot| spot.board.as_deref().map(read))
        .collect();
    let places: Vec<McpPlace> = (spots.iter().zip(&boards))
        .map(|(spot, board)| McpPlace {
            name: &spot.name,
            board: board.as_ref(),
            checking: &spot.checking,
            note: &spot.note,
        })
        .collect();
    tell(&places)
}

#[uniffi::export]
pub fn mcp_hosts(id: String, spots: Vec<McpSpot>) -> McpHosts {
    placed(&spots, |places| McpHosts {
        list: front::hosts(&id, places),
        logins: front::logins(&id, places),
        unchecked: (places.iter())
            .map(|place| front::unchecked(&id, place))
            .collect(),
    })
}

/// 清单的各行，别的主机上的事（[`front::elsewhere`]），先后同 [`mcp_page`] 的。
#[uniffi::export]
pub fn mcp_elsewhere(board: String, spots: Vec<McpSpot>) -> Vec<McpElse> {
    let rows = front::page(&read(&board), &[]).rows;
    placed(&spots, |places| {
        (rows.iter())
            .map(|row| front::elsewhere(row, places))
            .collect()
    })
}

/// 登录的那一页写的字、列的几台（[`front::steps`]）。
#[uniffi::export]
pub fn mcp_steps(text: String, names: Vec<String>, at: u32, opened: bool) -> McpSteps {
    front::steps(&text, &names, at, opened)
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

/// 由 Kuai 接管：`only` 是只接管这一行（`McpOwn` 的 `key`），空着是全部。
#[uniffi::export]
pub fn mcp_adopting(board: String, only: String, chosen: Vec<McpChosen>) -> McpAdopt {
    front::adopting(&read(&board), &only, &chosen)
}

/// 从各程序自己的配置里去掉一行的确认；没有的是 None。
#[uniffi::export]
pub fn mcp_dropping(board: String, key: String) -> Option<McpAsk> {
    front::dropping(&read(&board), &key)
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

/// 换成目录里的新版。
#[uniffi::export]
pub fn mcp_renew(board: String, id: String) -> Option<McpAllow> {
    front::renew(&read(&board), &id)
}

/// 登录的窗口：`started` 是 [`Core::mcp_login`] 回的，`heard` 是手机上在收回调（[`McpCallback`]）。
#[uniffi::export]
pub fn mcp_login_view(name: String, started: String, heard: bool) -> McpLogin {
    let started: Logging = serde_json::from_str(&started).unwrap_or_default();
    front::login(&name, &started, heard)
}

/// 没能在手机上收回调时交给 [`Core::mcp_login`] 的地址。
#[uniffi::export]
pub fn mcp_redirect() -> String {
    oauth::redirect(oauth::PORT)
}

/// 在手机上收浏览器跳回来的那一下。用完、不等了都要 [`McpCallback::stop`]。
#[derive(uniffi::Object)]
pub struct McpCallback {
    listening: Mutex<Option<Listening>>,
    redirect: String,
    stop: Stop,
}

#[uniffi::export]
impl McpCallback {
    #[uniffi::constructor]
    pub fn open() -> Result<Arc<McpCallback>, CoreError> {
        let listening = callback::listen().map_err(anyhow::Error::from)?;
        Ok(Arc::new(McpCallback {
            redirect: listening.redirect(),
            stop: listening.stopper(),
            listening: Mutex::new(Some(listening)),
        }))
    }

    pub fn redirect(&self) -> String {
        self.redirect.clone()
    }

    /// 等到了回那个网址；叫停了、等了十分钟的是 None。占着调用的线程。
    pub fn wait(&self) -> Option<String> {
        let taken = self.listening.lock().ok()?.take();
        taken?.wait(Duration::from_secs(600))
    }

    pub fn stop(&self) {
        self.stop.stop();
        if let Ok(mut listening) = self.listening.lock() {
            listening.take();
        }
    }
}

impl Core {
    fn mcp(&self, host: &str, method: &str, params: Value) -> Result<String, CoreError> {
        let conn = self.live(host)?;
        let board: Board = runtime().block_on(conn.mcp(method, params))?;
        Ok(json!(board).to_string())
    }

    fn mcp_take(&self, host: &str, method: &str, ask: Adopt) -> Result<McpAdopted, CoreError> {
        let conn = self.live(host)?;
        let done: Adopted = runtime().block_on(conn.mcp(method, json!(ask)))?;
        Ok(McpAdopted {
            done: front::took(&done),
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

    /// 使用范围选的项目，按工作区分。`board`：主机回的那一份；`chosen`：选着的。
    pub fn mcp_projects(&self, host: String, board: String, chosen: Vec<String>) -> PickOffer {
        let shelf = read(&board);
        (self.inner)
            .read_board(&host, |board| pick::projects(board, &shelf, &chosen))
            .unwrap_or_default()
    }

    /// 能在 Kuai 里登录。
    pub fn can_mcp_login(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_MCP_LOGIN))
    }

    /// 开始登录：回 [`Logging`] 的 JSON，交给 [`mcp_login_view`]，打开里面的 `url`。
    pub fn mcp_login(
        &self,
        host: String,
        id: String,
        redirect: String,
    ) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let ask = Login { id, redirect };
        let started: Logging = runtime().block_on(conn.mcp(method::LOGIN, json!(ask)))?;
        Ok(json!(started).to_string())
    }

    /// 浏览器跳回来的、用户粘贴的网址交回去。
    pub fn mcp_login_finish(
        &self,
        host: String,
        started: String,
        url: String,
    ) -> Result<String, CoreError> {
        let started: Logging = serde_json::from_str(&started).map_err(anyhow::Error::from)?;
        let end = LoginEnd {
            login: started.login,
            url,
        };
        self.mcp(&host, method::LOGIN_DONE, json!(end))
    }

    pub fn mcp_logout(&self, host: String, id: String) -> Result<String, CoreError> {
        self.mcp(&host, method::LOGOUT, json!({ "id": id }))
    }

    /// 存下登记好的客户端。
    pub fn mcp_login_client(
        &self,
        host: String,
        board: String,
        id: String,
        client: String,
        secret: String,
    ) -> Result<String, CoreError> {
        let save = front::login_client(&read(&board), &id, &client, &secret)
            .ok_or_else(|| anyhow::anyhow!(tr("此服务由插件提供，无法填写客户端")))?;
        self.mcp_put(&host, save)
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

    /// 允许、换成看到的那一版。
    pub fn mcp_permit(&self, host: String, ask: McpAllow) -> Result<String, CoreError> {
        let (method, ask) = front::allowed(&ask);
        self.mcp(&host, method, ask)
    }

    /// 删除的确认，别的主机跟着删的也写上。
    pub fn mcp_removal(&self, host: String, board: String, id: String) -> Option<McpAsk> {
        let also = self.also_gone(&host);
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

    /// 接管选着的几个（[`mcp_adopting`]）。
    pub fn mcp_adopt(
        &self,
        host: String,
        board: String,
        only: String,
        chosen: Vec<McpChosen>,
    ) -> Result<McpAdopted, CoreError> {
        let ask = front::adopt_items(&read(&board), &only, &chosen);
        self.mcp_take(&host, method::ADOPT, ask)
    }

    /// 没成的一条再来一次。
    pub fn mcp_adopt_retry(&self, host: String, pick: McpPick) -> Result<McpAdopted, CoreError> {
        self.mcp_take(&host, method::ADOPT, front::retry(&pick))
    }

    /// 从各程序自己的配置里去掉一行（[`mcp_dropping`]）。
    pub fn mcp_drop(
        &self,
        host: String,
        board: String,
        key: String,
    ) -> Result<McpAdopted, CoreError> {
        let ask = front::drop_items(&read(&board), &key);
        self.mcp_take(&host, method::DROP, ask)
    }

    /// 移走以后又写回原来的配置的：`stay` 是改为留在原处，不然再移除一次。
    pub fn mcp_mend(&self, host: String, id: String, stay: bool) -> Result<String, CoreError> {
        self.mcp(&host, method::MEND, json!(Mend { id, stay }))
    }

    /// 把程序 `program` 自己配的同名服务并过来。
    pub fn mcp_take_over(
        &self,
        host: String,
        board: String,
        id: String,
        program: String,
    ) -> Result<McpAdopted, CoreError> {
        let ask = front::takeover_items(&read(&board), &id, &program);
        self.mcp_take(&host, method::ADOPT, ask)
    }
}
