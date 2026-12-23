//! 连接方式（插件的 `[[connect]]`）：SSH 页里不用 SSH 的主机。有哪几种视图、地址怎么写。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::form::{Field, Kind, Values};
use crate::i18n::{Lang, tr};
use crate::tf;

/// 一条连接能怎么看。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum View {
    /// 终端
    #[default]
    Terminal,
    /// 文件
    Files,
    /// 网页（画面）
    Web,
}

impl View {
    pub const ALL: [View; 3] = [View::Terminal, View::Files, View::Web];

    pub fn id(self) -> &'static str {
        match self {
            View::Terminal => "terminal",
            View::Files => "files",
            View::Web => "web",
        }
    }
}

/// 一种连接方式随清单发给各端的几样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way {
    /// 有哪几种视图，第一个是默认
    pub views: Vec<View>,
    /// 视图写在切换上的名字；没写的是「终端」「文件」「网页」
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<View, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names_en: BTreeMap<View, String>,
    /// 地址的写法（[`address`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// 能经跳板机连：主机、端口这两个字段换成转发好的本机地址。空的是不能
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunnel: Vec<String>,
}

impl Way {
    /// 视图 `view` 照现在的语言写的名字。
    pub fn view_name(&self, view: View) -> &str {
        let english = (self.names_en.get(&view)).filter(|_| crate::i18n::lang() == Lang::En);
        match english.or_else(|| self.names.get(&view)) {
            Some(name) => name,
            None => match view {
                View::Terminal => tr("终端"),
                View::Files => tr("文件"),
                View::Web => tr("网页"),
            },
        }
    }
}

/// 清单里写的对不对：地址里的、`tunnel` 里的都是声明过的字段，密码不能写进地址；存着的密码类只认地址，决定
/// 连到哪的（[`Field::endpoint`]）就要写进地址。
pub fn check(way: &Way, fields: &[Field]) -> Result<(), String> {
    let mut seen = Vec::new();
    for view in &way.views {
        if seen.contains(view) {
            return Err(tf!("视图（views）重复：{id}", id = view.id()));
        }
        seen.push(*view);
    }
    if seen.is_empty() {
        return Err(tr("未写视图（views）：terminal、files、web").to_string());
    }
    let pieces = pieces(&way.address);
    let outside = |field: &&Field| {
        field.endpoint && !pieces.iter().any(|(_, hole)| *hole == Some(&*field.id))
    };
    if let Some(field) = (fields.iter().find(outside)).filter(|_| !way.address.is_empty()) {
        return Err(tf!(
            "标了 endpoint 的字段必须写进地址（address）：{id}",
            id = field.id
        ));
    }
    for (_, hole) in pieces {
        let field = fields.iter().find(|field| Some(&*field.id) == hole);
        if hole.is_some() && field.is_none_or(|field| field.kind == Kind::Secret) {
            let hole = hole.unwrap_or_default();
            return Err(tf!(
                "地址（address）中有无法识别的 {hole}：可用字段的编号（密码除外）",
                hole = format!("{{{hole}}}")
            ));
        }
    }
    let shaped = way.tunnel.is_empty()
        || matches!(way.tunnel.as_slice(), [host, port] if host != port
        && [host, port].iter().all(|id| fields.iter().any(|field| {
            field.id == **id && matches!(field.kind, Kind::Text | Kind::Number)
        })));
    match shaped {
        true => Ok(()),
        false => Err(tr("tunnel 应写两个字段的编号：主机、端口").to_string()),
    }
}

/// 写法拆成一段段：前面的字，和后面跟着的 `{字段}`（最后一段可以没有）。
fn pieces(template: &str) -> Vec<(&str, Option<&str>)> {
    let mut rest = template;
    let mut out = Vec::new();
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        out.push((&rest[..start], Some(&rest[start + 1..start + len])));
        rest = &rest[start + len + 1..];
    }
    if !rest.is_empty() {
        out.push((rest, None));
    }
    out
}

/// 地址的写法里依次写着哪几个字段。
pub fn holes(template: &str) -> Vec<&str> {
    let holes = pieces(template).into_iter().filter_map(|(_, hole)| hole);
    holes.collect()
}

/// 填了的一项写成字：数字不带小数点后的零，开关不写。
pub fn text(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(_) | Value::Number(_) => crate::form::plain(value),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 给人看的地址：照 `template` 把填了的代进去，没填的连同它前面的标点去掉（`{host}:{port}` 没填端口时
/// 只剩主机）。没有写法的把填了的文字、数字连着写；一样都没填的用 `kind`（`插件/编号`）。
pub fn address(template: &str, fields: &[Field], values: &Values, kind: &str) -> String {
    let filled = |id: &str| {
        let field = fields.iter().find(|field| field.id == id)?;
        (field.kind != Kind::Secret).then(|| text(values.get(id)?))?
    };
    let mut out = String::new();
    let pieces = pieces(template);
    for (at, (before, hole)) in pieces.iter().enumerate() {
        let value = hole.map(filled);
        // 没填的：前面的标点不要；整个的开头也不留标点
        let before = match value {
            Some(None) => before.trim_end_matches(|c: char| !c.is_alphanumeric()),
            _ => before,
        };
        out.push_str(match out.is_empty() {
            true => before.trim_start_matches([':', '@', '/', ' ']),
            false => before,
        });
        let Some(Some(value)) = value else { continue };
        // IPv6 后面还跟着端口的加方括号
        let port = (pieces.get(at + 1))
            .is_some_and(|(next, hole)| next.starts_with(':') && hole.and_then(filled).is_some());
        match port && value.parse::<std::net::Ipv6Addr>().is_ok() {
            true => out.push_str(&format!("[{value}]")),
            false => out.push_str(&value),
        }
    }
    if out.trim().is_empty() {
        let all: Vec<String> = fields
            .iter()
            .filter(|field| matches!(field.kind, Kind::Text | Kind::Number))
            .filter_map(|field| filled(&field.id))
            .collect();
        out = all.join(" ");
    }
    match out.trim() {
        "" => kind.to_string(),
        out => out.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields() -> Vec<Field> {
        let field = |id: &str, kind| Field {
            id: id.into(),
            kind,
            ..Field::default()
        };
        vec![
            field("host", Kind::Text),
            field("port", Kind::Number),
            field("user", Kind::Text),
            field("password", Kind::Secret),
            field("tls", Kind::Bool),
            field("mode", Kind::Choice),
        ]
    }

    fn write(template: &str, values: Value) -> String {
        let values: Values = serde_json::from_value(values).unwrap();
        address(template, &fields(), &values, "demo/one")
    }

    #[test]
    fn 地址照写法代_没填的连同前面的标点去掉() {
        let full = json!({"host": "10.0.0.5", "port": 2323.0, "user": "ops", "password": "x"});
        assert_eq!(write("{host}:{port}", full.clone()), "10.0.0.5:2323");
        assert_eq!(write("{user}@{host}:{port}", full), "ops@10.0.0.5:2323");
        let short = json!({"host": "10.0.0.5"});
        assert_eq!(write("{host}:{port}", short.clone()), "10.0.0.5");
        assert_eq!(write("{user}@{host}:{port}", short), "10.0.0.5");
        assert_eq!(
            write("{host}:{port}", json!({"host": "fd7a::1", "port": 23})),
            "[fd7a::1]:23"
        );
        assert_eq!(
            write("{host}:{port}", json!({"host": "fd7a::1"})),
            "fd7a::1"
        );
    }

    #[test]
    fn 没有写法的连着写_一样没填的写编号_密码不写() {
        let values = json!({"host": "a", "port": 5, "password": "x", "tls": true, "mode": "auto"});
        assert_eq!(write("", values), "a 5");
        assert_eq!(write("", json!({"password": "x"})), "demo/one");
        assert_eq!(write("{host}:{port}", json!({"user": "ops"})), "ops");
        assert_eq!(holes("{user}@{host}:{port}"), ["user", "host", "port"]);
        assert!(holes("").is_empty());
    }

    #[test]
    fn 清单里写错的查得出() {
        let way = |address: &str, tunnel: &[&str]| Way {
            views: vec![View::Terminal],
            address: address.into(),
            tunnel: tunnel.iter().map(|one| one.to_string()).collect(),
            ..Way::default()
        };
        let ok = |way: Way| check(&way, &fields()).is_ok();
        assert!(ok(way("{host}:{port}", &["host", "port"])) && ok(way("", &[])));
        assert!(!ok(way("{where}", &[])) && !ok(way("{password}", &[])));
        assert!(!ok(way("", &["host"])) && !ok(way("", &["host", "tls"])));
        assert!(!ok(Way::default()));
        let mut moving = fields();
        moving[1].endpoint = true;
        assert!(check(&way("{host}:{port}", &[]), &moving).is_ok());
        assert!(check(&way("", &[]), &moving).is_ok());
        assert!(check(&way("{host}", &[]), &moving).is_err());
        let twice = Way {
            views: vec![View::Web, View::Web],
            ..Way::default()
        };
        assert!(!ok(twice));
    }
}
