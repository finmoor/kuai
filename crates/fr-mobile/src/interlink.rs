//! 会话号：「会话互联」页（主机编号，内容照 [`fr_front::interlink`]），点了会话号打开哪个会话。

use fr_core::store::Op;
use fr_front::interlink::{self, CodeCheck, InterlinkPage, NumberAt};

use crate::app::{Core, CoreError, HUB};
use crate::ssh::runtime;

#[uniffi::export]
impl Core {
    /// 主机 `host` 的「会话互联」页；没连上过、版本旧的编号是空的。
    pub fn interlink(&self, host: String) -> InterlinkPage {
        (self.inner)
            .read_board(&host, |board| interlink::page(board.store()))
            .unwrap_or_default()
    }

    /// 改编号时输入框下面写的。
    pub fn code_check(&self, host: String, typed: String) -> CodeCheck {
        (self.inner)
            .read_board(&host, |board| interlink::check(board.store(), &typed))
            .unwrap_or_default()
    }

    /// 改主机 `host` 的编号；空的是随机换一个。
    pub fn set_code(&self, host: String, code: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        runtime().block_on(conn.state_apply(vec![Op::SetCode { code }]))?;
        Ok(())
    }

    /// 主机 `host` 上写着的会话号指的会话：`server` 是手机上那台主机的编号。先照电脑的名单认，再看 `host` 自己
    /// 的编号；手机连不到的主机是 None。
    pub fn locate_number(&self, host: String, number: String) -> Option<NumberAt> {
        let read = |base: &str| {
            let at = self
                .inner
                .read_board(base, |board| interlink::locate(board.store(), &number))??;
            let server = match (at.server.is_empty(), base == HUB) {
                (true, _) => base.to_string(),
                (false, true) => at.server,
                (false, false) => return None,
            };
            Some(NumberAt { server, ..at })
        };
        let at = read(HUB).or_else(|| read(&host))?;
        self.inner.run_ids().contains(&at.server).then_some(at)
    }
}
