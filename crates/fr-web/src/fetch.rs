//! 上次获取、自动获取（判断在 [`fr_core::fetch_state`]，同电脑版）。时间都是 Unix 毫秒。

use fr_core::fetch_state::{FetchState, Level};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// 一个仓库的上次获取。
#[wasm_bindgen]
#[derive(Default)]
pub struct FetchClock(FetchState);

#[derive(Serialize)]
struct Brief {
    /// fresh、stale、failed
    level: &'static str,
    title: String,
    body: String,
}

#[wasm_bindgen]
impl FetchClock {
    #[wasm_bindgen(constructor)]
    pub fn new() -> FetchClock {
        FetchClock::default()
    }

    /// 订阅推来的上次获取（Unix 秒）。第一次知道时回自动获取的计时该往前拨多少毫秒，不是第一次回 0。
    pub fn saw(&mut self, fetched: Option<f64>, now: f64) -> f64 {
        match self.0.saw(fetched.map(|secs| secs as i64)) {
            true => fr_core::fetch_state::clock_back(self.0.at, now as i64) as f64,
            false => 0.0,
        }
    }

    pub fn succeeded(&mut self, now: f64) {
        self.0.succeeded(now as i64);
    }

    /// 获取失败了（取消的不算）。`output` 是 git 的输出。
    pub fn failed(&mut self, now: f64, output: &str, auto: bool) {
        self.0.failed(now as i64, output, auto);
    }

    /// 上次失败的时刻（让页面按本地时区写好再交给 [`Self::brief`]）。
    pub fn failed_at(&self) -> Option<f64> {
        self.0.failed.as_ref().map(|failed| failed.at as f64)
    }

    /// 按钮的提示和点：JSON `{level, title, body}`；还没读到时是空的。
    pub fn brief(&self, now: f64, minutes: u32, failed_when: String) -> String {
        let Some(brief) = self.0.brief(now as i64, minutes, |_| failed_when.clone()) else {
            return String::new();
        };
        let level = match brief.level {
            Level::Fresh => "fresh",
            Level::Stale => "stale",
            Level::Failed => "failed",
        };
        serde_json::to_string(&Brief {
            level,
            title: brief.title,
            body: brief.body,
        })
        .unwrap_or_default()
    }
}

/// 自动获取的几档（分钟，0 是不自动获取）。
#[wasm_bindgen]
pub fn auto_fetch_choices() -> Vec<u32> {
    fr_core::fetch_state::AUTO_FETCH_CHOICES.to_vec()
}

#[wasm_bindgen]
pub fn auto_fetch_default() -> u32 {
    fr_core::fetch_state::AUTO_FETCH_DEFAULT
}

#[wasm_bindgen]
pub fn auto_fetch_label(minutes: u32) -> String {
    fr_core::fetch_state::auto_fetch_label(minutes)
}
