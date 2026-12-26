//! Git 的几个插件（一个一份清单）：
//!
//! - [`github`]、[`gitlab`]：托管平台的合并请求、检查、创建
//! - [`publish`]：任务运行后提交、推送、创建合并请求（`git-publish`）
//! - [`permalink`]：复制网页链接，[`pages`] 是各平台的网页怎么写
//! - [`issues`]：识别工单号、`#12`、提交号（`issue-links`）
//! - [`mention`]：`@` 引用提交、分支、标签（`mention-git`）
//!
//! 公用的：[`git`] 运行 git，[`http`] 问平台的接口，[`login`] 平台的登录，[`url`] 拆网址，[`words`] 提交说明
//! 怎么写。

mod git;
mod github;
mod gitlab;
mod http;
mod issues;
mod login;
mod mention;
mod pages;
mod permalink;
mod publish;
#[cfg(test)]
mod stand;
mod url;
mod words;

use std::ffi::OsString;

use fr_core::form::Values;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Builtin, Reply};
use serde_json::Value;

/// `kuai` 命令在哪。没说的用自己：kuaid 就是 `kuai` 命令。
fn kuai() -> OsString {
    (std::env::var_os("KUAI_BIN"))
        .or_else(|| fr_core::exe::path().ok().map(Into::into))
        .unwrap_or_else(|| "kuai".into())
}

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
    Builtin {
        manifest: include_str!("../permalink.toml"),
        icons: &[("icon.svg", include_str!("../icons/permalink.svg"))],
        agent: || permalink::Permalink::new(),
        shelf: true,
    },
    Builtin {
        manifest: include_str!("../issue-links.toml"),
        icons: &[
            ("ticket.svg", include_str!("../icons/ticket.svg")),
            ("issue.svg", include_str!("../icons/issue.svg")),
            ("commit.svg", include_str!("../icons/commit.svg")),
        ],
        agent: || issues::Issues::new(),
        shelf: true,
    },
    Builtin {
        manifest: include_str!("../mention-git.toml"),
        icons: &[
            ("commit.svg", include_str!("../icons/commit.svg")),
            ("branch.svg", include_str!("../icons/branch.svg")),
        ],
        agent: || mention::Mention::new(),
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

fn outside() -> RpcError {
    RpcError::other("不在 Git 仓库中").en("Not in a Git repository")
}

/// git 不肯打开仓库，`why` 是它说的。
fn unopened(why: &str) -> RpcError {
    RpcError::other(format!("Git 无法打开此仓库：{why}"))
        .en(format!("Git cannot open this repository: {why}"))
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
