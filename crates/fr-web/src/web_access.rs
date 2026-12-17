//! 「管理此主机 → 网页」（同电脑版 `fr-app/src/web_page.rs`）：网页访问的开关、地址、端口、外部地址，
//! 已登录的浏览器，生成登录码。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::web::{Browser, Status};
use serde::Serialize;

/// 端口最小能设多少（再小的要管理员权限）。
const PORT_MIN: u16 = 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BrowserRow {
    pub id: String,
    pub name: String,
    /// 「在线 · 有效期至 2026-12-31」「3 小时前 · 有效期至 …」
    pub line: String,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebView {
    pub enabled: bool,
    /// 「使用账号 {user} 的密码登录。…」
    pub enabled_text: String,
    /// 在监听的地址 `http://127.0.0.1:5824`；没在监听为空
    pub address: String,
    /// 地址下面的说明；开着却没监听上时是错误
    pub address_note: String,
    pub address_bad: bool,
    pub port: u16,
    pub port_note: String,
    pub port_bad: bool,
    pub origin: String,
    /// 这个版本的 kuaid 没打包网页
    pub missing: bool,
    pub browsers: Vec<BrowserRow>,
}

/// Unix 秒按 `offset`（分钟，东为正）写成那里的年月日。
fn date_text(secs: u64, offset: i32) -> String {
    let days = (secs as i64 + i64::from(offset) * 60).div_euclid(86_400);
    // 1970-01-01 以来第 `days` 天的年月日（Howard Hinnant 的 civil_from_days）
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn browser_row(browser: &Browser, now: u64, offset: i32) -> BrowserRow {
    let date = date_text(browser.expires, offset);
    BrowserRow {
        id: browser.id.clone(),
        name: match browser.name.trim().is_empty() {
            true => tr("未知浏览器").to_string(),
            false => browser.name.clone(),
        },
        line: match browser.online {
            true => tf!("在线 · 有效期至 {date}", date),
            false => tf!(
                "{when} · 有效期至 {date}",
                when = fr_core::task_text::ago(browser.seen, now),
                date
            ),
        },
        online: browser.online,
    }
}

/// `web.get` 问来的算成页面。`now`：现在（Unix 秒）；`offset`：浏览器所在的时区（分钟，东为正）。
pub fn web_view(status: &Status, now: u64, offset: i32) -> WebView {
    let (address_note, address_bad) = match (&status.error, status.enabled) {
        (Some(error), true) => (error.clone(), true),
        _ => (
            tr("仅监听 127.0.0.1，从其他电脑访问须经 SSH 转发或反向代理。").to_string(),
            false,
        ),
    };
    let (port_note, port_bad) = match status.listening {
        Some(listening) if status.enabled && listening != status.port => (
            tf!(
                "端口 {port} 已被占用，正在使用 {listening}。",
                port = status.port,
                listening
            ),
            true,
        ),
        _ => (tr("默认 5824").to_string(), false),
    };
    WebView {
        enabled: status.enabled,
        enabled_text: tf!(
            "使用账号 {user} 的密码登录。开启后常驻进程保持运行，并在开机时启动。",
            user = status.user.clone()
        ),
        address: (status.listening)
            .map(|port| format!("http://127.0.0.1:{port}"))
            .unwrap_or_default(),
        address_note,
        address_bad,
        port: status.port,
        port_note,
        port_bad,
        origin: status.origin.clone(),
        missing: !status.bundled,
        browsers: (status.browsers.iter())
            .map(|browser| browser_row(browser, now, offset))
            .collect(),
    }
}

/// 端口框里填的：能用、和现在的不同才给；不然 None（框恢复成现在的）。
pub fn port_typed(text: &str, current: u16) -> Option<u16> {
    text.trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port >= PORT_MIN && *port != current)
}

/// 二维码：边长（格）和一条 SVG 路径（每个深色格一个 1×1 的方块），画的时候 `viewBox` 用边长。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Qr {
    pub size: usize,
    pub path: String,
}

/// `text` 画成二维码；太长画不了是 None。
pub fn qr(text: &str) -> Option<Qr> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L).ok()?;
    let size = code.width();
    let mut path = String::new();
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color == qrcode::Color::Dark {
            let (x, y) = (index % size, index / size);
            path.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    Some(Qr { size, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 日期按时区() {
        // 2026-12-17 16:30 UTC：东八区已是 18 日
        let at = 1_797_525_000;
        assert_eq!(date_text(at, 0), "2026-12-17");
        assert_eq!(date_text(at, 8 * 60), "2026-12-18");
        assert_eq!(date_text(0, 0), "1970-01-01");
    }

    #[test]
    fn 端口() {
        assert_eq!(port_typed(" 6000 ", 5824), Some(6000));
        assert_eq!(port_typed("5824", 5824), None);
        assert_eq!(port_typed("80", 5824), None);
        assert_eq!(port_typed("x", 5824), None);
    }

    #[test]
    fn 二维码() {
        let qr = qr("https://kuai.example.com/#k=ABCD-EFGH-JKLM").unwrap();
        assert!(qr.size >= 21 && qr.path.starts_with('M'));
    }
}
