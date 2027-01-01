//! 一个服务在各台主机上怎样：单个服务那一页的「主机」、清单上的「仅 study 可用」、登录时依次走哪几台。
//!
//! 服务和密钥各台共用，命令装没装、登没登录是各台自己的（令牌不同步，见 kuaid 的 `mcp/login.rs`）。各台的清单由各端直接问那台
//! （`mcp.list`），没连着的写没连着。

use super::*;

/// 一台主机和它的清单，窗口的这台在前。
#[derive(Clone, Copy)]
pub struct McpPlace<'a> {
    pub name: &'a str,
    /// 还没读到的是 None
    pub board: Option<&'a Board>,
    /// 正在检查的几个
    pub checking: &'a [String],
    /// 没连着时写什么：「未连接」；连着的是空的
    pub note: &'a str,
}

/// 「主机」的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpHost {
    pub name: String,
    /// 名称下面的小字：怎么办、连不上的原因
    pub note: String,
    /// 「12 个工具」「需要登录」「未找到命令 uvx」「未连接」
    pub text: String,
    pub tone: McpTone,
    pub live: bool,
    /// [`McpAct::Login`]、[`McpAct::Retry`]，都在那台上做
    pub act: McpAct,
    /// 由 Kuai 登录着：给「退出登录」
    pub signed: bool,
}

/// 登录的窗口里的一台。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpStep {
    pub name: String,
    /// 「已登录」「等待登录…」「未登录」
    pub text: String,
    pub done: bool,
    /// 正在登录的
    pub now: bool,
}

impl<'a> McpPlace<'a> {
    fn live(&self) -> bool {
        self.note.is_empty()
    }

    fn row(&self, id: &str) -> Option<(&'a Board, &'a Row)> {
        let board = self.board.filter(|_| self.live())?;
        Some((board, find(board, id)?))
    }

    fn state(&self, id: &str) -> Option<McpState> {
        let (board, row) = self.row(id)?;
        Some(state(board, row, self.checking))
    }
}

fn host(id: &str, place: &McpPlace) -> McpHost {
    let made = |text: &str| McpHost {
        name: place.name.into(),
        text: text.into(),
        live: place.live(),
        ..McpHost::default()
    };
    if !place.live() {
        return made(place.note);
    }
    if place.board.is_none() {
        return made(tr("正在读取…"));
    }
    let (Some((_, row)), Some(state)) = (place.row(id), place.state(id)) else {
        return made(tr("尚未同步"));
    };
    let failed = match row.checked.as_ref().map(|checked| &checked.end) {
        Some(End::Failed { why }) if state.act == McpAct::Retry => Some(why),
        _ => None,
    };
    // 小字只有一句的，末尾不加句号
    let how = state.how.strip_suffix(['。', '.']);
    let how = how.filter(|how| !how.contains(['。', '.']));
    McpHost {
        note: failed.map_or(how.unwrap_or(&state.how), |why| why).into(),
        text: match failed {
            Some(_) => tr("无法连接").into(),
            None => state.text,
        },
        tone: state.tone,
        // 缺密钥的各台一样，在上面填
        act: match state.act {
            act @ (McpAct::Login | McpAct::Retry) => act,
            _ => McpAct::None,
        },
        signed: row.signed == Some(Signed::In) && state.act != McpAct::Login,
        ..made("")
    }
}

/// 「主机」一段。
pub fn hosts(id: &str, places: &[McpPlace]) -> Vec<McpHost> {
    places.iter().map(|place| host(id, place)).collect()
}

/// 依次登录哪几台（`places` 里的第几个）：要登录的；别处说要登录、这台还没检查过的也算。没连着的不算。
pub fn logins(id: &str, places: &[McpPlace]) -> Vec<u32> {
    let wants = |row: &Row| {
        row.signed.is_some() || matches!(&row.checked, Some(one) if one.end == End::Login)
    };
    let known = (places.iter()).any(|place| place.row(id).is_some_and(|(_, row)| wants(row)));
    let out = |place: &McpPlace| {
        let fresh = |(_, row): (_, &Row)| known && row.signed.is_none() && row.checked.is_none();
        place.state(id).is_some_and(|it| it.act == McpAct::Login)
            || place.row(id).is_some_and(fresh)
    };
    let all = places.iter().enumerate().filter(|(_, place)| out(place));
    all.map(|(at, _)| at as u32).collect()
}

/// 清单的一行要说的别的主机的事。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpElse {
    /// 只在几台上能用的：「仅 study 可用」
    pub usable: String,
    /// 有主机要登录，窗口这台自己不用也给「登录…」
    pub login: bool,
}

/// 清单的那一行 `row`；不是各台都有的没有。
pub fn elsewhere(row: &McpRow, places: &[McpPlace]) -> McpElse {
    match row.everywhere && places.len() > 1 {
        true => McpElse {
            usable: usable(&row.id, places),
            login: !logins(&row.id, places).is_empty(),
        },
        false => McpElse::default(),
    }
}

/// 都能用、都不能用的是空的；没连着、没检查过的不说。
fn usable(id: &str, places: &[McpPlace]) -> String {
    let rows = (places.iter()).filter_map(|place| Some((place.name, place.row(id)?.1)));
    let rows = rows.filter(|(_, row)| row.checked.is_some() || needs(row));
    let (bad, good): (Vec<_>, Vec<_>) = rows.partition(|(_, row)| needs(row));
    if bad.is_empty() || good.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = good.into_iter().map(|(name, _)| name).collect();
    tf!("仅 {hosts} 可用", hosts = names.join(tr("、")))
}

/// 要另外检查的：页面开着，那台连着、还没检查过。
pub fn unchecked(id: &str, place: &McpPlace) -> bool {
    place.row(id).is_some_and(|(_, row)| {
        row.asked.is_none() && row.checked.is_none() && !place.checking.contains(&row.server.id)
    })
}

/// 登录的窗口里的字和列的几台。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpSteps {
    pub text: String,
    /// 只有一台时是空的
    pub list: Vec<McpStep>,
}

/// 依次登录 `names` 里的几台：`text` 是 [`McpLogin::text`]，`at` 是正在登录的那个，`opened` 是浏览器打开了。
pub fn steps(text: &str, names: &[String], at: u32, opened: bool) -> McpSteps {
    if names.len() < 2 {
        return McpSteps {
            text: text.into(),
            list: Vec::new(),
        };
    }
    let step = |(nth, name): (usize, &String)| {
        let (done, now) = ((nth as u32) < at, nth as u32 == at);
        McpStep {
            name: name.clone(),
            text: match (done, now && opened) {
                (true, _) => tr("已登录"),
                (_, true) => tr("等待登录…"),
                _ => tr("未登录"),
            }
            .into(),
            done,
            now,
        }
    };
    let each = tr("将依次登录以下主机，登录信息只保存在各自主机上。");
    McpSteps {
        text: sentences([text, each]),
        list: names.iter().enumerate().map(step).collect(),
    }
}
