//! 对话页照官方的几样：mod 的横条和面板、上下文明细、右侧栏的指令、记忆、MCP 服务、「恢复会话」。规则在
//! [`fr_front::mods`]、[`fr_front::past`]，这里收进主机回的 JSON，给出界面画的 JSON。

use fr_core::program::Program;
use fr_front::asked;
use fr_front::mods::{self, ModTree};
use fr_front::past::{self, PastScope};
use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;
use wasm_bindgen::prelude::*;

use crate::board::now_ms;
use crate::{Host, bad, json};

/// 一个面板的画面，树拉平了。
#[derive(Serialize)]
struct Pane {
    rev: u64,
    tree: ModTree,
}

/// `chat.pane` 问到的。
#[wasm_bindgen]
pub fn mod_pane(view: &str) -> Result<String, JsError> {
    let view: fr_core::mods::PaneView = serde_json::from_str(view).map_err(bad)?;
    Ok(json(&Pane {
        rev: view.rev,
        tree: ModTree::of(&view.tree),
    }))
}

/// 颜色的名字是什么颜色（[`mods::color`]）；空的由界面定。
#[wasm_bindgen]
pub fn mod_color(name: &str, dark: bool) -> String {
    mods::color(name, dark)
}

/// 格子图里的一截字，界面交来的（`ModSpan` 里用得到的）。
#[derive(Deserialize)]
struct Cells {
    text: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    back: String,
}

/// 格子图里的一块：第几行、从第几格起、几格宽。`text` 空着的是方块，从 `top` 起、`high` 高（一行的千分之几）。
#[derive(Debug, PartialEq, Serialize)]
struct Piece {
    row: usize,
    from: usize,
    cells: usize,
    top: u32,
    high: u32,
    text: String,
    color: String,
}

/// 格子图拆成一块块：相邻同色的方块连成一块，别的字照字画（两格宽的各成一块，不越排越偏），底色先画。
fn pieces(rows: &[Vec<Cells>]) -> Vec<Piece> {
    let mut all: Vec<Piece> = Vec::new();
    for (row, spans) in rows.iter().enumerate() {
        let mut at = 0;
        for span in spans {
            let from = at;
            let mut own: Vec<Piece> = Vec::new();
            for glyph in span.text.chars() {
                let cells = glyph.width().unwrap_or(0);
                let (top, high, text) = match mods::block(glyph) {
                    Some((top, high)) => (top, high, String::new()),
                    None => (0, 1000, glyph.to_string()),
                };
                match own.last_mut() {
                    Some(last)
                        if last.text.is_empty() == text.is_empty()
                            && (last.top, last.high) == (top, high)
                            && (text.is_empty()
                                || (cells < 2 && last.cells <= last.text.chars().count())) =>
                    {
                        last.cells += cells;
                        last.text.push_str(&text);
                    }
                    _ => own.push(Piece {
                        row,
                        from: at,
                        cells,
                        top,
                        high,
                        text,
                        color: span.color.clone(),
                    }),
                }
                at += cells;
            }
            if !span.back.is_empty() && at > from {
                all.push(Piece {
                    row,
                    from,
                    cells: at - from,
                    top: 0,
                    high: 1000,
                    text: String::new(),
                    color: span.back.clone(),
                });
            }
            let blank = |piece: &Piece| !piece.text.is_empty() && piece.text.trim().is_empty();
            all.extend(own.into_iter().filter(|piece| !blank(piece)));
        }
    }
    all
}

/// 一张格子图（`ModNode::Raster` 的 `rows`）里要画的各块（[`Piece`]）。
#[wasm_bindgen]
pub fn mod_raster(rows: &str) -> Result<String, JsError> {
    let rows: Vec<Vec<Cells>> = serde_json::from_str(rows).map_err(bad)?;
    Ok(json(&pieces(&rows)))
}

/// `chat.context` 问到的（[`mods::ContextView`]）。
#[wasm_bindgen]
pub fn context_view(usage: &str) -> Result<String, JsError> {
    let usage = serde_json::from_str(usage).map_err(bad)?;
    Ok(json(&mods::context(&usage)))
}

/// `chat.about` 问到的（[`mods::AboutView`]）。
#[wasm_bindgen]
pub fn about_view(about: &str) -> Result<String, JsError> {
    let about = serde_json::from_str(about).map_err(bad)?;
    Ok(json(&mods::about(&about)))
}

/// `chat.memory` 问到的（[`mods::MemoryPage`]）。
#[wasm_bindgen]
pub fn memory_page(list: &str) -> Result<String, JsError> {
    let list = serde_json::from_str(list).map_err(bad)?;
    Ok(json(&mods::memories(&list)))
}

/// 要发的这句是不是程序 `program`（程序表里的编号）恢复会话的命令：是的回后面带的字。
#[wasm_bindgen]
pub fn past_command(program: &str, text: &str) -> Option<String> {
    past::command(Program::by_id(program)?, text)
}

/// 提问的答案（[`asked::said`]）；`picks` 是各题的 [`asked::AskPick`]。
#[wasm_bindgen]
pub fn ask_said(picks: &str, typed: &str, later: bool) -> Result<String, JsError> {
    let picks: Vec<asked::AskPick> = serde_json::from_str(picks).map_err(bad)?;
    Ok(json(&asked::said(&picks, typed, later)))
}

/// 「恢复会话」弹窗（[`past::PastFinder`]）。
#[wasm_bindgen]
pub struct PastSearch {
    finder: past::PastFinder,
}

#[wasm_bindgen]
impl PastSearch {
    /// 在会话 `session` 里打了命令：它的程序、目录、现在的对话，命令后面带的字。
    #[wasm_bindgen(constructor)]
    pub fn new(
        session: &str,
        program: &str,
        cwd: &str,
        conversation: &str,
        query: &str,
    ) -> PastSearch {
        PastSearch {
            finder: past::PastFinder::new(session, program, cwd, conversation, query),
        }
    }

    /// 要找的字、列哪里的（`all`、`folder`、`branch`）；和现在的一样是 `false`。
    pub fn set(&mut self, query: &str, scope: &str) -> bool {
        let scope = match scope {
            "all" => PastScope::All,
            "branch" => PastScope::Branch,
            _ => PastScope::Folder,
        };
        self.finder.set(query, scope)
    }

    /// 「重试」。
    pub fn again(&mut self) {
        self.finder.again();
    }

    /// 要去问的下一页（`{turn, ask}`，`ask` 是 `session.past` 的参数）；够 `want` 个了、正在问、读完了是
    /// `undefined`。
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

    /// 画什么（[`past::PastPage`]）。`zone`：当地比世界时早几秒。
    pub fn page(&self, host: &Host, zone: i32) -> String {
        json(&self.finder.page(&host.board, now_ms() / 1000, zone))
    }

    /// `key` 那一个（[`fr_front::talks::Outside`]）：预览、恢复时用。
    pub fn outside(&self, key: &str) -> Option<String> {
        self.finder.outside(key).map(|talk| json(&talk))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(spans: &[(&str, &str, &str)]) -> Vec<Cells> {
        (spans.iter())
            .map(|(text, color, back)| Cells {
                text: text.to_string(),
                color: color.to_string(),
                back: back.to_string(),
            })
            .collect()
    }

    #[test]
    fn 格子图_相邻的方块连成一块_空白不画() {
        let got = pieces(&[
            row(&[("  ██▄", "red", ""), ("a中", "", "blue")]),
            row(&[("▔▔", "", "")]),
        ]);
        let seen: Vec<_> = (got.iter())
            .map(|one| (one.row, one.from, one.cells, one.top, one.high, &*one.text))
            .collect();
        assert_eq!(
            seen,
            [
                (0, 2, 2, 0, 1000, ""),
                (0, 4, 1, 500, 500, ""),
                // 底色，一个中文两格
                (0, 5, 3, 0, 1000, ""),
                (0, 5, 1, 0, 1000, "a"),
                (0, 6, 2, 0, 1000, "中"),
                (1, 0, 2, 0, 125, ""),
            ]
        );
        assert_eq!((&*got[2].color, &*got[3].color), ("blue", ""));
    }

    #[test]
    fn 面板_树拉平成一列() {
        let view = r##"{"rev":7,"tree":[{"kind":"box","column":true,"kids":[
            {"kind":"text","spans":[{"text":"甲","color":"#3987e5"}]},
            {"kind":"bar","label":"乙","fill":30}]}]}"##;
        let got: serde_json::Value = serde_json::from_str(&mod_pane(view).unwrap()).unwrap();
        assert_eq!(got["rev"], 7);
        let root = &got["tree"]["nodes"][got["tree"]["roots"][0].as_u64().unwrap() as usize];
        assert_eq!(
            (&root["kind"], &root["style"]["column"]),
            (&"box".into(), &true.into())
        );
        let bar = &got["tree"]["nodes"][root["kids"][1].as_u64().unwrap() as usize];
        assert_eq!((&bar["label"], &bar["fill"]), (&"乙".into(), &30.into()));
    }

    #[test]
    fn 恢复会话的命令_各家认自己的() {
        assert_eq!(
            past_command("claude", " /resume 限流 "),
            Some("限流".into())
        );
        assert_eq!(past_command("opencode", "/sessions"), Some(String::new()));
        assert_eq!(past_command("codex", "/sessions"), None);
        assert_eq!(past_command("没有这家", "/resume"), None);
    }
}
