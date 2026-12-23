//! 合并请求和检查（[`fr_front::forge`]）给网页的样子：读到哪、小牌、列表、卡片，「托管平台」页的各行。

use fr_core::forge::{Board, Draft, Kind, Request, State};
use fr_front::forge::{self, Clock, ForgeBook};
use wasm_bindgen::prelude::*;

use crate::{Repo, bad, json};

fn state(id: &str) -> State {
    (State::ALL.into_iter())
        .find(|one| one.id() == id)
        .unwrap_or_default()
}

/// 一个仓库的合并请求和检查，见 [`ForgeBook`]。时刻都是毫秒。
#[wasm_bindgen]
pub struct Forges {
    book: ForgeBook,
}

#[wasm_bindgen]
impl Forges {
    /// `path`：工作树的根。
    #[wasm_bindgen(constructor)]
    pub fn new(path: &str) -> Forges {
        Forges {
            book: ForgeBook::new(path),
        }
    }

    /// 仓库、主机上的平台变了。`machine`：仓库在哪台主机上。
    pub fn sync(&mut self, repo: &Repo, machine: &str, now: f64) {
        let snapshot = repo.state.snapshot();
        self.book.sync(
            &snapshot.refs,
            &snapshot.remotes,
            snapshot.head.upstream.as_deref(),
            machine,
            now as u64,
        );
    }

    /// 要发的请求：`[{id, method, params}]`，`params` 是 JSON 文字。
    pub fn asks(&mut self, now: f64) -> String {
        json(&self.book.asks(now as u64))
    }

    pub fn got(&mut self, id: f64, text: &str, now: f64) {
        self.book.got(id as u64, text, now as u64);
    }

    /// `message` 空的是断线了。
    pub fn failed(&mut self, id: f64, message: &str, now: f64) {
        self.book.failed(id as u64, message, now as u64);
    }

    /// 看的是哪个远程的（[`forge::ForgeSpot`]）；没有托管平台是 `null`。
    pub fn spot(&self) -> String {
        json(&self.book.spot())
    }

    pub fn spots(&self) -> String {
        json(&self.book.spots())
    }

    pub fn pick(&mut self, remote: &str) {
        self.book.pick(remote);
    }

    pub fn marks(&self) -> String {
        json(self.book.marks())
    }

    pub fn count(&self) -> String {
        self.book.count()
    }

    pub fn blocked(&self) -> bool {
        self.book.blocked()
    }

    /// 一栏：`which` 是 `open`、`merged`、`closed`。`zone`：比世界时早几分钟。
    pub fn list(&self, which: &str, filter: &str, now: f64, zone: i32) -> String {
        let clock = Clock {
            now: now as u64,
            zone,
        };
        json(&self.book.list(state(which), filter, clock))
    }

    pub fn show(&mut self, which: &str, now: f64) {
        self.book.show(state(which), now as u64);
    }

    pub fn more(&mut self, which: &str) {
        self.book.more(state(which));
    }

    pub fn refresh(&mut self) {
        self.book.refresh();
    }

    pub fn request(&self, id: &str) -> String {
        json(&self.book.request(id))
    }

    pub fn card(&self, commit: &str, request: &str) -> String {
        json(&self.book.card(commit, request))
    }

    pub fn focus(&mut self, commit: &str) {
        self.book.focus(commit);
    }

    pub fn refresh_checks(&mut self, commit: &str) {
        self.book.refresh_checks(commit);
    }

    /// 从 `source`（远程上的名字）到 `target` 打开着的那一个；没有是 `null`。
    pub fn open(&self, source: &str, target: &str) -> String {
        json(&self.book.open(source, target))
    }

    /// 刚创建的（[`Request`]）。
    pub fn created(&mut self, request: &str, now: f64) -> Result<(), JsError> {
        let request: Request = serde_json::from_str(request).map_err(bad)?;
        self.book.created(request, now as u64);
        Ok(())
    }
}

/// 创建的框里两个分支下面那一行、按钮（[`forge::DraftLook`]）。`draft`：`plugin.forge.draft` 回的。
#[wasm_bindgen]
pub fn forge_draft(draft: &str) -> Result<String, JsError> {
    let draft: Draft = serde_json::from_str(draft).map_err(bad)?;
    Ok(json(&forge::draft(&draft)))
}

/// 「托管平台」页的各行（[`forge::SiteLine`]）。`board`：`plugin.forge.list` 回的。
#[wasm_bindgen]
pub fn forge_sites(board: &str, now: f64) -> Result<String, JsError> {
    let board: Board = serde_json::from_str(board).map_err(bad)?;
    Ok(json(&forge::sites(&board, now as u64)))
}

/// 没指定过的主机名先选着哪种平台（编号）。`kinds`：[`Board::kinds`]。
#[wasm_bindgen]
pub fn forge_guess(host: &str, kinds: &str) -> Result<String, JsError> {
    let kinds: Vec<Kind> = serde_json::from_str(kinds).map_err(bad)?;
    Ok(forge::guess(host, &kinds))
}
