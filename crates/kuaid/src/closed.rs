//! 常驻进程被人关闭了的记号：`~/.kuai/run/closed`。
//!
//! 常驻进程没在跑，平常谁连上来谁拉起它（[`crate::bridge`]）：空闲退出、意外退出、`kuaid --stop` 都是这样。
//! 人关闭的（`daemon.shutdown` 带 `stay`：电脑版的「关闭」、托盘、`kuai daemon stop`）不一样，得留着关：
//! 退出前写下这个记号，转接程序见了不拉起，回「常驻进程已关闭」。明确说启动的（点「启动」、刚打开 Kuai、
//! `kuai daemon start`、登录和开机时启动）去掉记号再起；常驻进程一起来也去掉它。

use std::path::PathBuf;

fn mark() -> PathBuf {
    crate::dirs::kuai_root().join("run").join("closed")
}

/// 要关闭了，之后不自己拉起来。写不下就算了：照平常那样，有人连就起。
pub fn set() {
    if let Err(err) = std::fs::write(mark(), "") {
        crate::daemon::log(&format!("Could not persist daemon shutdown state: {err}"));
    }
}

/// 被关闭了，没人说启动。
pub fn is_set() -> bool {
    mark().exists()
}

/// 要启动、已经启动了。
pub fn clear() {
    let _ = std::fs::remove_file(mark());
}
