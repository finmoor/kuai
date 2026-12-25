//! Git 的几个插件（一个一份清单）：
//!
//! - [`github`]、[`gitlab`]：托管平台的合并请求、检查、创建
//! - [`publish`]：任务运行后提交、推送、创建合并请求（`git-publish`）
//!
//! 公用的：[`git`] 运行 git，[`http`] 问平台的接口，[`login`] 平台的登录，[`url`] 拆网址，[`words`] 提交说明
//! 怎么写。

mod git;
mod github;
mod gitlab;
mod http;
mod login;
mod publish;
#[cfg(test)]
mod stand;
mod url;
mod words;

use fr_core::form::Values;
use fr_plugin::serve::{Builtin, Reply};
use serde_json::Value;

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[
    Builtin {
        manifest: include_str!("../github.toml"),
        icons: &[("icon.svg", include_str!("../icons/github.svg"))],
        agent: || github::Github::new(),
        shelf: true,
    },
    Builtin {
        manifest: include_str!("../gitlab.toml"),
        icons: &[("icon.svg", include_str!("../icons/gitlab.svg"))],
        agent: || gitlab::Gitlab::new(),
        shelf: true,
    },
    Builtin {
        manifest: include_str!("../git-publish.toml"),
        icons: &[("icon.svg", include_str!("../icons/git-publish.svg"))],
        agent: || publish::Publish::new(),
        shelf: true,
    },
];

/// JSON 里的一段字，数写成字；没有的是空的。
fn word(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// 填的 `id` 这一项；没填的是空的。
fn text(values: &Values, id: &str) -> String {
    values.get(id).map(word).unwrap_or_default()
}

/// 仓库的网页在哪个站点。
fn site(web: &str) -> Reply<url::Url> {
    url::Url::parse(web).ok_or_else(|| {
        http::wrong(
            "仓库的网页地址无效",
            "The web address of the repository is invalid",
        )
    })
}
