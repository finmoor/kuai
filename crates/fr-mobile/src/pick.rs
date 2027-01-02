//! 选模型、选项目的两个部件（`Pick.kt`、`Deck.kt`）要的：列什么、写什么照 [`fr_front::pick`]，滑动和叠放照
//! [`fr_front::deck`]。模型从哪读是一段 JSON（[`AiSource`]），界面只管拿着、传回来。

use std::sync::Mutex;

use fr_front::belt::{self, Spot, Stick, Tile};
use fr_front::board::RepoView;
use fr_front::deck::{Place, Rows, Strip};
use fr_front::pick::{self, AiKept, AiLook, AiNow, AiRule, AiSource, PickItem, PickTally};
use serde::de::DeserializeOwned;

pub(crate) fn text(source: &AiSource) -> String {
    serde_json::to_string(source).unwrap_or_default()
}

fn read<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

// ---------- 滑动、叠放 ----------

/// 横着的一排（[`Strip`]），长度都是 dp。
#[derive(Default, uniffi::Object)]
pub struct DeckStrip(Mutex<Strip>);

#[uniffi::export]
impl DeckStrip {
    #[uniffi::constructor]
    #[allow(clippy::new_without_default)]
    pub fn new() -> DeckStrip {
        DeckStrip::default()
    }

    pub fn fit_cards(&self, count: u32, width: f32) {
        self.0.lock().unwrap().fit_cards(count, width);
    }

    pub fn fit_sizes(&self, sizes: Vec<f32>, width: f32) {
        self.0.lock().unwrap().fit_sizes(sizes, width);
    }

    pub fn select(&self, at: u32) {
        self.0.lock().unwrap().select(at);
    }

    pub fn press(&self, x: f32) {
        self.0.lock().unwrap().press(x);
    }

    pub fn drag(&self, x: f32, dt: f32) -> bool {
        self.0.lock().unwrap().drag(x, dt)
    }

    pub fn release(&self) -> bool {
        self.0.lock().unwrap().release()
    }

    pub fn step(&self, dt: f32) -> bool {
        self.0.lock().unwrap().step(dt)
    }

    pub fn settle(&self) {
        self.0.lock().unwrap().settle();
    }

    pub fn cells(&self) -> Vec<Place> {
        self.0.lock().unwrap().cells()
    }

    pub fn ring(&self) -> Place {
        self.0.lock().unwrap().ring()
    }
}

/// 竖着的一列（[`Rows`]）。
#[derive(uniffi::Object)]
pub struct DeckRows(Mutex<Rows>);

#[uniffi::export]
impl DeckRows {
    #[uniffi::constructor]
    pub fn new(row: f32) -> DeckRows {
        DeckRows(Mutex::new(Rows::new(row)))
    }

    pub fn scrolled(&self, height: f32, scroll: f32) {
        self.0.lock().unwrap().scrolled(height, scroll);
    }

    pub fn show(&self, all: Vec<String>, show: Vec<u32>) {
        self.0.lock().unwrap().show(&all, &show);
    }

    pub fn pick(&self, at: Option<u32>) {
        self.0.lock().unwrap().pick(at);
    }

    pub fn reveal(&self, at: u32) -> f32 {
        self.0.lock().unwrap().reveal(at)
    }

    pub fn step(&self, dt: f32) -> bool {
        self.0.lock().unwrap().step(dt)
    }

    pub fn settle(&self) {
        self.0.lock().unwrap().settle();
    }

    pub fn cells(&self) -> Vec<Place> {
        self.0.lock().unwrap().cells()
    }

    pub fn ring(&self) -> Place {
        self.0.lock().unwrap().ring()
    }
}

// ---------- 新建会话的转台 ----------

/// 转台（[`belt::Belt`]），手机上小一号，长度都是 dp。
#[derive(uniffi::Object)]
pub struct Belt(Mutex<belt::Belt>);

#[uniffi::export]
impl Belt {
    #[uniffi::constructor]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Belt {
        Belt(Mutex::new(belt::Belt::new(true)))
    }

    pub fn fill(&self, count: u32, at: u32) {
        self.0.lock().unwrap().fill(count, at);
    }

    pub fn resize(&self, width: f32) {
        self.0.lock().unwrap().resize(width);
    }

    pub fn select(&self, at: u32) {
        self.0.lock().unwrap().select(at);
    }

    pub fn press(&self, x: f32) {
        self.0.lock().unwrap().press(x);
    }

    pub fn drag(&self, x: f32, dt: f32) -> bool {
        self.0.lock().unwrap().drag(x, dt)
    }

    pub fn release(&self) -> Option<u32> {
        self.0.lock().unwrap().release()
    }

    pub fn step(&self, dt: f32) -> bool {
        self.0.lock().unwrap().step(dt)
    }

    pub fn settle(&self) {
        self.0.lock().unwrap().settle();
    }

    pub fn spots(&self) -> Vec<Spot> {
        self.0.lock().unwrap().spots()
    }

    pub fn sticks(&self) -> Vec<Stick> {
        self.0.lock().unwrap().sticks()
    }
}

/// 转台上有哪些、什么先后（[`belt::tiles`]）。
#[uniffi::export]
pub fn belt_tiles(
    repos: Vec<RepoView>,
    recent: Vec<String>,
    space: String,
    first: String,
    more: Vec<String>,
) -> Vec<Tile> {
    belt::tiles(&repos, &recent, &space, &first, &more)
}

/// 各个仓库的方块（[`belt::faces`]）：全部仓库的列表里画在名称前面。
#[uniffi::export]
pub fn belt_faces(repos: Vec<RepoView>, more: Vec<String>) -> Vec<Tile> {
    belt::faces(&repos, &more)
}

// ---------- 选模型 ----------

/// 预设下面几节、按钮上写的（[`pick::look`]）。
#[uniffi::export]
pub fn ai_look(source: String, rule: AiRule, now: AiNow, query: String) -> AiLook {
    read(&source).map_or_else(AiLook::default, |source| {
        pick::look(&source, &rule, &now, &query)
    })
}

/// 换了一家、换了模型、读到新列表以后选着的（[`pick::settle`]）。
#[uniffi::export]
pub fn ai_settle(source: String, rule: AiRule, now: AiNow) -> AiNow {
    match read(&source) {
        Some(source) => pick::settle(&source, &rule, &now),
        None => now,
    }
}

/// 写提交说明、整理记忆的规矩。
#[uniffi::export]
pub fn ai_oneshot_rule() -> AiRule {
    AiRule::oneshot()
}

/// 各家上次选的（[`AiKept`]）。
#[derive(Default, uniffi::Object)]
pub struct AiPast(Mutex<AiKept>);

#[uniffi::export]
impl AiPast {
    #[uniffi::constructor]
    #[allow(clippy::new_without_default)]
    pub fn new() -> AiPast {
        AiPast::default()
    }

    /// 从 `now` 换到 `seat`。
    pub fn turn(&self, now: AiNow, seat: String) -> AiNow {
        self.0.lock().unwrap().turn(&now, &seat)
    }
}

// ---------- 选项目 ----------

/// 组 `group` 里搜得到 `query` 的，是第几个。
#[uniffi::export]
pub fn pick_shown(items: Vec<PickItem>, group: String, query: String) -> Vec<u32> {
    pick::shown(&items, &group, &query, "")
}

/// 「全选」点下去以后选着的。
#[uniffi::export]
pub fn pick_flip(items: Vec<PickItem>, shown: Vec<u32>, chosen: Vec<String>) -> Vec<String> {
    pick::flip_all(&items, &shown, &chosen)
}

/// 筛出来的里面选着几个。
#[uniffi::export]
pub fn pick_tally(items: Vec<PickItem>, shown: Vec<u32>, chosen: Vec<String>) -> PickTally {
    pick::tally(&items, &shown, &chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 模型的来源原样传一圈_认不出的什么都不列() {
        let source = text(&AiSource::Known {
            program: "claude".into(),
        });
        let rule = AiRule {
            usual: true,
            ..AiRule::default()
        };
        let look = ai_look(
            source.clone(),
            rule.clone(),
            AiNow::default(),
            String::new(),
        );
        assert!(look.models && look.rows.len() > 1 && look.rows[0].on);
        // 列表里没有的模型回到「默认」
        let gone = AiNow {
            seat: "a".into(),
            model: "gone".into(),
            ..AiNow::default()
        };
        assert_eq!(ai_settle(source, rule.clone(), gone.clone()).model, "");
        assert_eq!(ai_settle("?".into(), rule.clone(), gone.clone()), gone);
        assert!(!ai_look("?".into(), rule, gone.clone(), String::new()).models);
        // 换走再换回来，还是上次选的
        let past = AiPast::new();
        assert_eq!(past.turn(gone.clone(), "b".into()).model, "");
        assert_eq!(past.turn(AiNow::default(), "a".into()), gone);
    }
}
