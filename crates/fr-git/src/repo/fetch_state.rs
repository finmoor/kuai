//! 上次获取：工具栏上分支名下面一行「2 分钟前获取」，前面一个状态点，点它立即获取。
//!
//! - 绿：获取过不久；黄：超过 [`fr_core::fetch_state::stale_after`] 没获取，待拉取、待推送的数字可能过期，或者从没
//!   获取过；红：上次获取失败了（自动获取要密码、断网……），之后还没成功过。
//! - 时间先取 `FETCH_HEAD` 的修改时间（在终端里获取的也算，订阅推来），这个标签页里获取、拉取、
//!   自动获取成功了就记成那一刻。

use std::time::{Duration, Instant};

use fr_core::fetch_state::Level;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::RepoView;

/// 上次获取的状态（判断都在 [`fr_core::fetch_state`]，网页共用）。
pub(super) type FetchState = fr_core::fetch_state::FetchState;

/// 现在（Unix 毫秒）。
fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 悬停提示里的时刻：今天的只写时分，今年的写月日，再早的写年。
fn when(ms: i64) -> String {
    use chrono::{Datelike as _, TimeZone as _};
    let Some(at) = chrono::Local.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    let now = chrono::Local::now();
    if at.date_naive() == now.date_naive() {
        at.format("%H:%M").to_string()
    } else if at.year() == now.year() {
        at.format("%m-%d %H:%M").to_string()
    } else {
        at.format("%Y-%m-%d %H:%M").to_string()
    }
}

/// 「获取」按钮上显示的上次获取（见 [`RepoView::fetch_brief`]）。
pub(super) struct FetchBrief {
    /// 过期、失败、从未获取时图标上的点
    pub(crate) dot: Option<Hsla>,
    pub(crate) title: SharedString,
    pub(crate) body: SharedString,
}

impl RepoView {
    /// 订阅推来的上次获取（`FETCH_HEAD` 改的时间，Unix 秒）：比记着的新就是在别处（终端里）获取过。
    /// 第一次知道时自动获取从那时算起。
    pub(super) fn saw_fetch_head(&mut self, fetched: Option<i64>) {
        if self.remote_names.is_empty() {
            return;
        }
        if self.fetch.saw(fetched) {
            self.sync_auto_fetch_clock();
        }
    }

    /// 刚知道上次获取是什么时候：自动获取从那时算起。原来从打开标签页算，上次获取在三小时前也要
    /// 再等十分钟，这期间数字一直是旧的；从没获取过的，下一次检查就获取。
    fn sync_auto_fetch_clock(&mut self) {
        let ago = Duration::from_millis(fr_core::fetch_state::clock_back(self.fetch.at, now_ms()));
        let now = Instant::now();
        // 刚开机不久拨不了那么多时，拨十分钟
        let when = now
            .checked_sub(ago)
            .or_else(|| now.checked_sub(Duration::from_secs(600)));
        if let Some(when) = when
            && when < self.auto_fetch.last
        {
            self.auto_fetch.last = when;
        }
    }

    /// 获取成功了（手动的获取、拉取的第一步、自动获取）。
    pub(super) fn fetch_succeeded(&mut self) {
        self.fetch.succeeded(now_ms());
    }

    /// 获取失败了（取消的不算）。`output` 是 git 的输出。
    pub(super) fn fetch_failed(&mut self, output: &str, auto: bool) {
        self.fetch.failed(now_ms(), output, auto);
    }

    /// 「获取」按钮上的上次获取：提示的两行，和过期、失败、从未获取时按钮上的点。没有远程、还没读到
    /// 上次获取的时间时没有。
    pub(super) fn fetch_brief(&self, cx: &App) -> Option<FetchBrief> {
        if self.remote_names.is_empty() {
            return None;
        }
        let minutes = self.app.read(cx).settings.auto_fetch_minutes;
        let brief = self.fetch.brief(now_ms(), minutes, when)?;
        let theme = cx.theme();
        Some(FetchBrief {
            dot: match brief.level {
                Level::Fresh => None,
                Level::Stale => Some(theme.muted_foreground),
                Level::Failed => Some(theme.danger),
            },
            title: brief.title.into(),
            body: brief.body.into(),
        })
    }
}
