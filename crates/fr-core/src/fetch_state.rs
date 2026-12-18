//! 上次获取：「获取」按钮的提示和状态点，自动获取的档位。电脑版、网页共用。
//!
//! - 没点：获取过不久；黄点：超过 [`stale_after`] 没获取，待拉取、待推送的数字可能过期，或者从没
//!   获取过；红点：上次获取失败了（自动获取要密码、断网……），之后还没成功过。
//! - 时间先取 `FETCH_HEAD` 的修改时间（在终端里获取的也算，订阅推来），这个页面里获取、拉取、
//!   自动获取成功了就记成那一刻。时间都是 Unix 毫秒。

use crate::i18n::tr;
use crate::tf;

/// 自动获取的几档（分钟，0 是不自动获取）。
pub const AUTO_FETCH_CHOICES: [u32; 6] = [0, 5, 10, 15, 30, 60];

/// 自动获取默认的一档。
pub const AUTO_FETCH_DEFAULT: u32 = 10;

/// 自动获取的一档叫什么。
pub fn auto_fetch_label(minutes: u32) -> String {
    match minutes {
        0 => tr("不自动获取").to_string(),
        60 => tr("每小时").to_string(),
        minutes => tf!("每 {minutes} 分钟", minutes),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchState {
    /// 上次成功获取
    pub at: Option<i64>,
    /// 知道上次获取了（订阅推来了第一份）：之前不显示，免得刚打开时闪一下「从未获取」
    pub known: bool,
    /// 上次获取失败了，之后没有成功过
    pub failed: Option<Failure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub at: i64,
    /// 原因：认得出的是中文说明，认不出是 git 说的第一句
    pub reason: String,
    /// 自动获取失败的（不是用户点的）
    pub auto: bool,
}

/// 按钮上的点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// 获取过不久：没点
    Fresh,
    /// 过期、从未获取：黄点
    Stale,
    /// 失败：红点
    Failed,
}

/// 「获取」按钮的提示（两行）和点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub level: Level,
    pub title: String,
    pub body: String,
}

impl FetchState {
    /// 订阅推来的上次获取（`FETCH_HEAD` 改的时间，Unix 秒）：比记着的新就是在别处（终端里）获取过。
    /// 返回是不是第一次知道（自动获取从那时算起，见 [`clock_back`]）。
    pub fn saw(&mut self, fetched: Option<i64>) -> bool {
        let first = !self.known;
        self.known = true;
        if let Some(secs) = fetched {
            let mtime = secs * 1000;
            if self.at.is_none_or(|at| mtime > at) {
                self.at = Some(mtime);
            }
            if self.failed.as_ref().is_some_and(|failed| mtime > failed.at) {
                self.failed = None;
            }
        }
        first
    }

    /// 获取成功了（手动的获取、拉取的第一步、自动获取）。
    pub fn succeeded(&mut self, now: i64) {
        self.at = Some(now);
        self.failed = None;
        self.known = true;
    }

    /// 获取失败了（取消的不算）。`output` 是 git 的输出。
    pub fn failed(&mut self, now: i64, output: &str, auto: bool) {
        self.failed = Some(Failure {
            at: now,
            reason: reason(output),
            auto,
        });
        self.known = true;
    }

    /// 按钮上的提示和点。还没读到上次获取的时间时没有（没有远程的也别调）。`when` 把失败的时刻写成
    /// 「14:02」「12-17 14:02」（各端按本地时区写）。
    pub fn brief(&self, now: i64, minutes: u32, when: impl Fn(i64) -> String) -> Option<Brief> {
        if !self.known {
            return None;
        }
        let ago =
            |at: i64| crate::task_text::ago((at / 1000).max(0) as u64, (now / 1000).max(0) as u64);
        let (level, title, body) = match (&self.failed, self.at) {
            (Some(failed), _) => (
                Level::Failed,
                match failed.auto {
                    true => tf!("{when} 自动获取失败", when = when(failed.at)),
                    false => tf!("{when} 获取失败", when = when(failed.at)),
                },
                failed.reason.clone(),
            ),
            (None, Some(at)) if now - at < stale_after(minutes) => (
                Level::Fresh,
                tf!("上次获取：{when}", when = ago(at)),
                String::new(),
            ),
            (None, Some(at)) => (
                Level::Stale,
                tf!("上次获取：{when}", when = ago(at)),
                tr("待拉取、待推送的数量可能过期").to_string(),
            ),
            (None, None) => (Level::Stale, tr("从未获取").to_string(), String::new()),
        };
        Some(Brief { level, title, body })
    }
}

/// 多久没获取算「可能过期」：一小时；自动获取的间隔长的，三个间隔。
pub fn stale_after(auto_fetch_minutes: u32) -> i64 {
    let hour = 60 * 60 * 1000;
    hour.max(i64::from(auto_fetch_minutes) * 3 * 60 * 1000)
}

/// 刚知道上次获取是什么时候：自动获取的计时往前拨多少毫秒（从那时算起）。原来从打开页面算，上次
/// 获取在三小时前也要再等十分钟，这期间数字一直是旧的；从没获取过的，下一次检查就获取。最多拨两
/// 小时（比最长的间隔长就够了）。
pub fn clock_back(at: Option<i64>, now: i64) -> u64 {
    let most: u64 = 2 * 60 * 60 * 1000;
    match at {
        Some(at) => ((now - at).max(0) as u64).min(most),
        None => most,
    }
}

/// 获取失败的原因：认得出的换成中文说明，认不出就是 git 报的第一句错误。
pub fn reason(output: &str) -> String {
    if let Some(text) = crate::git_hint::explain(output) {
        return text.to_string();
    }
    let lines = || {
        output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    };
    lines()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .or_else(|| lines().next())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    #[test]
    fn 过期_失败_从未获取() {
        let now = 1_000_000_000_000;
        let when = |_| "14:02".to_string();
        let mut state = FetchState::default();
        assert_eq!(state.brief(now, 10, when), None);
        assert!(state.saw(None));
        let never = state.brief(now, 10, when).unwrap();
        assert_eq!(
            (never.level, never.title.as_str()),
            (Level::Stale, "从未获取")
        );
        assert!(!state.saw(Some((now - 5 * MIN) / 1000)));
        let fresh = state.brief(now, 10, when).unwrap();
        assert_eq!(
            (fresh.level, fresh.title.as_str()),
            (Level::Fresh, "上次获取：5 分钟前")
        );
        // 自动获取每 30 分钟：一个半小时内不算过期
        let old = now - 80 * MIN;
        state.at = Some(old);
        assert_eq!(state.brief(now, 30, when).unwrap().level, Level::Fresh);
        assert_eq!(state.brief(now, 10, when).unwrap().level, Level::Stale);
        state.failed(
            now,
            "fatal: could not read Username for 'https://x': terminal prompts disabled",
            true,
        );
        let failed = state.brief(now, 10, when).unwrap();
        assert_eq!(
            (failed.level, failed.title.as_str()),
            (Level::Failed, "14:02 自动获取失败")
        );
        // 之后在终端里获取成功了：失败的提示去掉
        state.saw(Some((now + MIN) / 1000));
        assert_eq!(
            state.brief(now + MIN, 10, when).unwrap().level,
            Level::Fresh
        );
    }

    #[test]
    fn 计时往前拨() {
        let now = 10 * 60 * MIN;
        assert_eq!(clock_back(Some(now - 3 * MIN), now), 3 * MIN as u64);
        assert_eq!(clock_back(Some(now - 300 * MIN), now), 120 * MIN as u64);
        assert_eq!(clock_back(None, now), 120 * MIN as u64);
    }

    #[test]
    fn 在别处获取过() {
        let mut state = FetchState {
            at: Some(100_000),
            failed: Some(Failure {
                at: 200_000,
                reason: String::new(),
                auto: true,
            }),
            ..Default::default()
        };
        // 比失败早的不算成功过
        state.saw(Some(150));
        assert_eq!(state.at, Some(150_000));
        assert!(state.failed.is_some());
        state.saw(Some(300));
        assert_eq!(state.at, Some(300_000));
        assert!(state.failed.is_none());
        // 旧的不往回拨
        state.saw(Some(50));
        assert_eq!(state.at, Some(300_000));
    }

    #[test]
    fn 多久算过期() {
        let hour = 60 * MIN;
        assert_eq!(stale_after(0), hour);
        assert_eq!(stale_after(10), hour);
        assert_eq!(stale_after(60), 3 * hour);
    }

    #[test]
    fn 失败原因取第一句错误() {
        assert_eq!(
            reason("remote: x\nfatal: unable to access 'https://h/': Could not resolve host: h"),
            "无法连接远程仓库。请检查网络、代理和远程地址。"
        );
        assert_eq!(reason("odd\n"), "odd");
        assert_eq!(
            reason("warning: x\nfatal: repository 'y' not found\n"),
            "fatal: repository 'y' not found"
        );
        assert_eq!(auto_fetch_label(0), "不自动获取");
        assert_eq!(auto_fetch_label(15), "每 15 分钟");
    }
}
