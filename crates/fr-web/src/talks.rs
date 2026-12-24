//! 「搜索对话」页、「在此对话中搜索」：网页用的两个对象，规则在 [`fr_front::talks`]、[`fr_front::find`]。

use fr_front::find::TalkFind;
use fr_front::talks::TalkFinder;
use wasm_bindgen::prelude::*;

use crate::{Chat, Host, bad, json};

/// 「搜索对话」页。
#[wasm_bindgen]
#[derive(Default)]
pub struct TalkSearch {
    finder: TalkFinder,
}

#[wasm_bindgen]
impl TalkSearch {
    #[wasm_bindgen(constructor)]
    pub fn new() -> TalkSearch {
        TalkSearch::default()
    }

    /// 要搜的字、只搜哪一家（空的是全部）；和现在的一样是 `false`。
    pub fn set(&mut self, query: &str, program: &str) -> bool {
        self.finder.set(query, program)
    }

    pub fn query(&self) -> String {
        self.finder.query().to_string()
    }

    pub fn program(&self) -> String {
        self.finder.program().to_string()
    }

    /// 「重试」。
    pub fn again(&mut self) {
        self.finder.again();
    }

    /// 要去问的下一页（`{turn, ask}`，`ask` 是 `session.search` 的参数）；够 `want` 个对话了、正在问、搜完了
    /// 是 `undefined`。
    pub fn next(&mut self, want: usize) -> Option<String> {
        self.finder.next(want).map(|ask| json(&ask))
    }

    /// 问到的一页。
    pub fn came(&mut self, turn: u32, found: &str) -> Result<(), JsError> {
        let found = serde_json::from_str(found).map_err(bad)?;
        self.finder.came(turn, found);
        Ok(())
    }

    pub fn broke(&mut self, turn: u32, why: &str) {
        self.finder.broke(turn, why);
    }

    /// 离开了这一页：不等了，回来接着。
    pub fn pause(&mut self) {
        self.finder.pause();
    }

    /// 画什么（[`fr_front::talks::TalkPage`]）。
    pub fn page(&self, host: &Host) -> String {
        json(&self.finder.page(&host.board))
    }

    /// 卡片 `key` 那个外部对话（[`fr_front::talks::Outside`]），界面存着，打开、继续时用。
    pub fn outside(&self, key: &str) -> Option<String> {
        self.finder.outside(key).map(|talk| json(&talk))
    }
}

/// 一个对话的查找栏。
#[wasm_bindgen]
pub struct Finder {
    find: TalkFind,
}

#[wasm_bindgen]
impl Finder {
    /// `item`：从搜索结果来的停在哪一条；自己打开的是空的。
    #[wasm_bindgen(constructor)]
    pub fn new(query: &str, item: &str) -> Finder {
        Finder {
            find: TalkFind::at(query, item),
        }
    }

    pub fn set(&mut self, query: &str) {
        self.find.set(query);
    }

    /// 对话变了、改了字：重新数。`from` 是视野里头一条。
    pub fn sync(&mut self, chat: &Chat, from: &str) {
        self.find.sync(&chat.state.chat, from);
    }

    /// 更早的还没查完：去问的下一页（[`fr_front::find::FindNext`]，`chat.find` 另加 `id` 或 `ref`）。
    pub fn next(&mut self) -> Option<String> {
        self.find.next().map(|ask| json(&ask))
    }

    /// 问到了。`turn` 是 [`Finder::next`] 给的那个。
    pub fn came(&mut self, turn: u32, found: &str) -> Result<(), JsError> {
        let found = serde_json::from_str(found).map_err(bad)?;
        self.find.came(turn, found);
        Ok(())
    }

    pub fn broke(&mut self, turn: u32, why: &str) {
        self.find.broke(turn, why);
    }

    pub fn again(&mut self) {
        self.find.again();
    }

    pub fn step(&mut self, by: i32) {
        self.find.step(by);
    }

    /// 查找栏上画的（[`fr_front::find::FindLook`]）。
    pub fn look(&self) -> String {
        json(&self.find.look())
    }

    /// 手上有命中的各条。
    pub fn items(&self) -> Vec<String> {
        self.find.items()
    }

    /// 画出来的字 `text` 里的各处：从第几个 UTF-16 单位到第几个，一对一对排。
    pub fn marks(&self, text: &str) -> Vec<u32> {
        let mut at = (0, 0);
        let mut utf16 = |byte: usize| {
            at.1 += text[at.0..byte].encode_utf16().count() as u32;
            at.0 = byte;
            at.1
        };
        (self.find.marks(text).into_iter())
            .flat_map(|(start, end)| [utf16(start), utf16(end)])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 画出来的字里各处_照网页的数法() {
        let finder = Finder::new("重试", "");
        assert_eq!(finder.marks("🙂先重试，再重试"), [3, 5, 7, 9]);
        assert!(finder.marks("没有").is_empty());
    }
}
