//! 选模型、选项目的两个部件（`web/src/pick.tsx`、`repoPick.tsx`）要的：列什么、写什么照 [`fr_front::pick`]，滑动和
//! 叠放照 [`fr_front::deck`]。每帧取的位置是一串数（[`flat`]），别的进出都是 JSON。

use std::collections::BTreeMap;

use fr_core::oneshot::Setting;
use fr_front::belt;
use fr_front::board::RepoView;
use fr_front::deck::{Place, Rows, Strip};
use fr_front::pick::{self, AiKept, AiLook, AiNow, AiRule, AiSeat, AiSource, PickItem};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

use crate::{Host, bad, json, session, start, task_form};

pub(crate) fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsError> {
    serde_json::from_str(text).map_err(bad)
}

// ---------- 滑动、叠放 ----------

/// 一样东西 9 个数，先后同 [`Place`]。
fn flat(places: &[Place]) -> Vec<f32> {
    (places.iter())
        .flat_map(|one| {
            [
                one.index as f32,
                one.start,
                one.size,
                one.scale,
                one.alpha,
                one.ink,
                one.lift,
                one.z as f32,
                one.side as f32,
            ]
        })
        .collect()
}

/// 横着的一排（[`Strip`]）。
#[wasm_bindgen]
#[derive(Default)]
pub struct DeckStrip(Strip);

#[wasm_bindgen]
impl DeckStrip {
    #[wasm_bindgen(constructor)]
    pub fn new() -> DeckStrip {
        DeckStrip::default()
    }

    pub fn fit_cards(&mut self, count: u32, width: f32) {
        self.0.fit_cards(count, width);
    }

    pub fn fit_sizes(&mut self, sizes: Vec<f32>, width: f32) {
        self.0.fit_sizes(sizes, width);
    }

    pub fn select(&mut self, at: u32) {
        self.0.select(at);
    }

    pub fn wheel(&mut self, delta: f32) -> bool {
        self.0.wheel(delta)
    }

    pub fn press(&mut self, x: f32) {
        self.0.press(x);
    }

    pub fn drag(&mut self, x: f32, dt: f32) -> bool {
        self.0.drag(x, dt)
    }

    pub fn release(&mut self) -> bool {
        self.0.release()
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.0.step(dt)
    }

    pub fn settle(&mut self) {
        self.0.settle();
    }

    pub fn cells(&self) -> Vec<f32> {
        flat(&self.0.cells())
    }

    pub fn ring(&self) -> Vec<f32> {
        flat(&[self.0.ring()])
    }
}

/// 竖着的一列（[`Rows`]）。
#[wasm_bindgen]
pub struct DeckRows(Rows);

#[wasm_bindgen]
impl DeckRows {
    #[wasm_bindgen(constructor)]
    pub fn new(row: f32) -> DeckRows {
        DeckRows(Rows::new(row))
    }

    pub fn scrolled(&mut self, height: f32, scroll: f32) {
        self.0.scrolled(height, scroll);
    }

    pub fn show(&mut self, all: Vec<String>, show: Vec<u32>) {
        self.0.show(&all, &show);
    }

    pub fn hover(&mut self, at: Option<u32>) {
        self.0.hover(at);
    }

    pub fn pick(&mut self, at: Option<u32>) {
        self.0.pick(at);
    }

    pub fn reveal(&self, at: u32) -> f32 {
        self.0.reveal(at)
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.0.step(dt)
    }

    pub fn settle(&mut self) {
        self.0.settle();
    }

    pub fn cells(&self) -> Vec<f32> {
        flat(&self.0.cells())
    }

    pub fn plate(&self) -> Vec<f32> {
        flat(&[self.0.plate()])
    }

    pub fn ring(&self) -> Vec<f32> {
        flat(&[self.0.ring()])
    }
}

// ---------- 新建会话的转台 ----------

/// 转台（[`fr_front::belt::Belt`]）。
#[wasm_bindgen]
pub struct Belt(belt::Belt);

#[wasm_bindgen]
impl Belt {
    #[wasm_bindgen(constructor)]
    pub fn new(slim: bool) -> Belt {
        Belt(belt::Belt::new(slim))
    }

    pub fn fill(&mut self, count: u32, at: u32) {
        self.0.fill(count, at);
    }

    pub fn resize(&mut self, width: f32) {
        self.0.resize(width);
    }

    pub fn at(&self) -> u32 {
        self.0.at()
    }

    pub fn select(&mut self, at: u32) {
        self.0.select(at);
    }

    pub fn turn(&mut self, by: i32) -> u32 {
        self.0.turn(by)
    }

    pub fn wheel(&mut self, delta: f32) -> Option<u32> {
        self.0.wheel(delta)
    }

    pub fn press(&mut self, x: f32) {
        self.0.press(x);
    }

    pub fn drag(&mut self, x: f32, dt: f32) -> bool {
        self.0.drag(x, dt)
    }

    pub fn release(&mut self) -> Option<u32> {
        self.0.release()
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.0.step(dt)
    }

    pub fn settle(&mut self) {
        self.0.settle();
    }

    /// 一块 7 个数：横着多远、抬高多少、边长、不透明度、离正中间多近、谁在上、名称最宽多少。照先后排。
    pub fn spots(&self) -> Vec<f32> {
        (self.0.spots().iter())
            .flat_map(|one| {
                [
                    one.x,
                    one.up,
                    one.size,
                    one.alpha,
                    one.near,
                    one.z as f32,
                    one.label,
                ]
            })
            .collect()
    }

    /// 两根筷子，一根 3 个数：横着多远、缩上去多少、斜多少度。
    pub fn sticks(&self) -> Vec<f32> {
        (self.0.sticks().iter())
            .flat_map(|one| [one.x, one.y, one.turn])
            .collect()
    }
}

/// 转台上有哪些、什么先后（[`belt::tiles`]）。`repos` 是 [`Host::new_form`] 里的那份。
#[wasm_bindgen]
pub fn belt_tiles(
    repos: &str,
    recent: Vec<String>,
    space: &str,
    first: &str,
    more: Vec<String>,
) -> Result<String, JsError> {
    let repos: Vec<RepoView> = read(repos)?;
    Ok(json(&belt::tiles(&repos, &recent, space, first, &more)))
}

/// 各个仓库的方块（[`belt::faces`]）：全部仓库的列表里画在名称前面。
#[wasm_bindgen]
pub fn belt_faces(repos: &str, more: Vec<String>) -> Result<String, JsError> {
    let repos: Vec<RepoView> = read(repos)?;
    Ok(json(&belt::faces(&repos, &more)))
}

// ---------- 选模型 ----------

/// [`AiLook`]，加上带着名称的按钮文字。
#[derive(Serialize)]
struct LookView {
    #[serde(flatten)]
    look: AiLook,
    full: String,
}

/// 弹层里预设下面几节、按钮上的字。`source`、`rule`、`now`：[`AiSource`]、[`AiRule`]、[`AiNow`]；`seat`：选着的那一家
/// 叫什么。
#[wasm_bindgen]
pub fn ai_look(
    source: &str,
    rule: &str,
    now: &str,
    query: &str,
    seat: &str,
) -> Result<String, JsError> {
    let (source, rule, now): (AiSource, AiRule, AiNow) = (read(source)?, read(rule)?, read(now)?);
    let look = pick::look(&source, &rule, &now, query);
    Ok(json(&LookView {
        full: look.full(seat),
        look,
    }))
}

/// 写提交说明、整理记忆的规矩（[`AiRule`]）。
#[wasm_bindgen]
pub fn ai_rule_oneshot() -> String {
    json(&AiRule::oneshot())
}

/// 换了一家、换了模型、读到新列表以后选着的（[`AiNow`]）。
#[wasm_bindgen]
pub fn ai_settle(source: &str, rule: &str, now: &str) -> Result<String, JsError> {
    let (source, rule, now): (AiSource, AiRule, AiNow) = (read(source)?, read(rule)?, read(now)?);
    Ok(json(&pick::settle(&source, &rule, &now)))
}

/// 从 `now` 换到 `seat`：`{kept, now}`。`kept`：各家上次选的（[`AiKept`]）。
#[wasm_bindgen]
pub fn ai_turn(kept: &str, now: &str, seat: &str) -> Result<String, JsError> {
    let mut kept: AiKept = read(kept)?;
    let now = kept.turn(&read(now)?, seat);
    Ok(json(&serde_json::json!({ "kept": kept, "now": now })))
}

/// 各预设（按名称）本周额度用了百分之几。
type Used = BTreeMap<String, u8>;

/// 写提交说明、整理记忆的第一排（[`AiSeat`]）。`setting`：`oneshot.get` 回的。
#[wasm_bindgen]
pub fn oneshot_seats(setting: &str, used: &str) -> Result<String, JsError> {
    let (setting, used): (Setting, Used) = (read(setting)?, read(used)?);
    let used = |preset: &str| {
        let able = (setting.programs.iter()).find(|one| !preset.is_empty() && one.preset == preset);
        used.get(&able?.name).copied()
    };
    Ok(json(&pick::oneshot_seats(&setting, used)))
}

/// 现在用着的（[`AiNow`]）。
#[wasm_bindgen]
pub fn oneshot_now(setting: &str) -> Result<String, JsError> {
    let setting: Setting = read(setting)?;
    Ok(json(&pick::oneshot_now(&setting, setting.using.as_ref())))
}

/// 选着的交给 `oneshot.set`。
#[wasm_bindgen]
pub fn oneshot_choice(setting: &str, now: &str) -> Result<String, JsError> {
    Ok(json(&pick::oneshot_choice(&read(setting)?, &read(now)?)))
}

#[derive(Serialize)]
struct TalkSeats {
    seats: Vec<AiSeat>,
    own: String,
}

#[wasm_bindgen]
impl Host {
    /// 新建会话页的第一排（[`start::seats`]）。`inside`：选着运行环境。`used`：各预设本周额度用了百分之几。
    pub fn new_seats(&self, chat: bool, inside: bool, used: &str) -> Result<String, JsError> {
        let used: Used = read(used)?;
        Ok(json(&start::seats(&self.board, chat, inside, &used)))
    }

    /// 定时任务的（[`task_form::seats`]）。
    pub fn task_seats(&self, draft: &str, used: &str) -> Result<String, JsError> {
        Ok(json(&task_form::seats(
            &self.board,
            &read(draft)?,
            &read(used)?,
        )))
    }

    /// 对话里的，和会话自己是哪一个：`{seats, own}`。`program`：会话里的程序。
    pub fn talk_seats(&self, session: &str, program: &str, used: &str) -> Result<String, JsError> {
        let used: Used = read(used)?;
        let (seats, own) = session::seats(&self.board, session, program, &used);
        Ok(json(&TalkSeats { seats, own }))
    }

    /// 定时任务的模型从哪来，同 [`Host::models`]。
    pub fn task_models(&self, draft: &str, refresh: bool, wait: bool) -> Result<String, JsError> {
        let source = task_form::models(&self.board, &read(draft)?, refresh, wait);
        Ok(json(&source))
    }

    pub fn task_models_from(&self, draft: &str, result: &str) -> Result<String, JsError> {
        let got = task_form::models_from(&self.board, &read(draft)?, read(result)?);
        got.map(|choices| json(&choices)).map_err(bad)
    }

    /// 选仓库（[`pick::PickOffer`]）。
    pub fn pick_repos(&self) -> String {
        json(&pick::repos(&self.board))
    }

    /// 选记忆的使用范围。`shelf`：`memory.*` 回的那一份。
    pub fn pick_memories(&self, shelf: &str) -> Result<String, JsError> {
        Ok(json(&pick::memories(&self.board, &read(shelf)?)))
    }

    /// 选使用范围的项目。`shelf`：`mcp.*` 回的那一份；`chosen`：选着的。
    pub fn pick_projects(&self, shelf: &str, chosen: Vec<String>) -> Result<String, JsError> {
        let shelf = read(shelf)?;
        Ok(json(&pick::projects(&self.board, &shelf, &chosen)))
    }
}

// ---------- 选项目 ----------

/// 组 `group` 里搜得到 `query` 的，是第几个；`open`：展开着的那一个。`items`：[`PickItem`]。
#[wasm_bindgen]
pub fn pick_shown(items: &str, group: &str, query: &str, open: &str) -> Result<Vec<u32>, JsError> {
    let items: Vec<PickItem> = read(items)?;
    Ok(pick::shown(&items, group, query, open))
}

/// 「全选」点下去以后选着的。
#[wasm_bindgen]
pub fn pick_flip(
    items: &str,
    shown: Vec<u32>,
    chosen: Vec<String>,
) -> Result<Vec<String>, JsError> {
    let items: Vec<PickItem> = read(items)?;
    Ok(pick::flip_all(&items, &shown, &chosen))
}

/// 筛出来的里面选着几个（[`pick::PickTally`]）。
#[wasm_bindgen]
pub fn pick_tally(items: &str, shown: Vec<u32>, chosen: Vec<String>) -> Result<String, JsError> {
    let items: Vec<PickItem> = read(items)?;
    Ok(json(&pick::tally(&items, &shown, &chosen)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 每样九个数_先后不变() {
        let mut strip = DeckStrip::new();
        strip.fit_cards(3, 300.);
        strip.select(1);
        strip.settle();
        let cells = strip.cells();
        assert_eq!(cells.len(), 27);
        // 第几个、从哪开始、多大、缩放、不透明度
        assert_eq!(cells[9..14], [1., 100., 100., 1., 1.]);
        assert_eq!(strip.ring()[1..3], [100., 100.]);
        let mut rows = DeckRows::new(34.);
        rows.scrolled(100., 0.);
        rows.show(vec!["a".into(), "b".into()], vec![1]);
        rows.settle();
        assert_eq!(rows.cells()[..3], [1., 0., 34.]);
    }
}
