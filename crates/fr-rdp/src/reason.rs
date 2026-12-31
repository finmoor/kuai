//! 连接是怎么没的：控件给的断开代码、补充的原因（`ExtendedDisconnectReason`）、系统写的一句话，归成几种。

use fr_core::i18n::tr;
use fr_core::tf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// 在远程里注销了、断开了，或者是这边断开的
    Left,
    /// 用户名、密码不对
    Refused,
    /// 没连上，附原因
    Failed(String),
    /// 连着的时候断了，附原因；再连多半还是这样，等人来定
    Lost(String),
    /// 连着的时候网络断了，附原因；可以自己再连
    Cut(String),
}

/// `code`：`OnDisconnected` 给的；`more`：补充的原因；`was`：连上过；`said`：系统写的一句。
pub(crate) fn end(code: i32, more: i32, was: bool, said: &str) -> End {
    match (code, more) {
        // 用户名或密码不正确；没有这个用户；老的服务器自己验证时的「凭据无效」
        (0x807 | 0xa07, _) | (_, 0x300) => return End::Refused,
        // 这边断开的；远程里点了「断开」「注销」
        (1 | 2, 0..=2) | (_, 11 | 12) => return End::Left,
        _ => {}
    }
    // 主机那边说了原因的不算网络断：被别的电脑顶掉的自己再连，两边会抢来抢去
    let cut = more == 0;
    let text = match (code, more) {
        (_, 5) => tr("其他电脑连接了此桌面").to_string(),
        (_, 3) => tr("闲置时间过长，远程主机已断开连接").to_string(),
        (_, 25) => tr("远程主机已关机").to_string(),
        (_, 26) => tr("远程主机正在重新启动").to_string(),
        (_, 9) => tr("此账户没有远程桌面权限").to_string(),
        (0x904 | 0x204 | 0x104 | 0x108, _) if !was => tr("无法连接远程桌面端口").to_string(),
        (0xd07, _) => tr("账户已锁定").to_string(),
        (0xb07, _) => tr("账户已停用").to_string(),
        (0xf07 | 0x1207, _) => tr("密码已过期，请先在该主机上更改密码").to_string(),
        _ => sentence(said).unwrap_or_else(|| tf!("错误码 {code}", code = format!("{code:#x}"))),
    };
    match was {
        true if cut => End::Cut(text),
        true => End::Lost(text),
        false => End::Failed(text),
    }
}

/// 系统写的有好几段（后面是「请联系管理员」这些）：留头一段，去掉换行。
fn sentence(said: &str) -> Option<String> {
    let first = said.split("\r\n\r\n").next()?.split("\n\n").next()?;
    let line = first.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 各种断开归成几种() {
        assert_eq!(end(0x807, 0, false, ""), End::Refused);
        assert_eq!(end(3, 0x300, false, ""), End::Refused);
        assert_eq!(end(1, 0, true, ""), End::Left);
        assert_eq!(end(2, 12, true, ""), End::Left);
        assert_eq!(end(3, 11, true, ""), End::Left);
        let lost = end(3, 5, true, "x");
        assert_eq!(lost, End::Lost("其他电脑连接了此桌面".into()));
        let failed = end(0x204, 0, false, "x");
        assert_eq!(failed, End::Failed("无法连接远程桌面端口".into()));
    }

    #[test]
    fn 不认得的用系统写的头一段() {
        let said = "The connection\nwas lost.\r\n\r\nContact your administrator.";
        let lost = End::Cut("The connection was lost.".into());
        assert_eq!(end(0x2008, 0, true, said), lost);
        let bare = End::Failed("错误码 0x2008".into());
        assert_eq!(end(0x2008, 0, false, " \n"), bare);
    }
}
