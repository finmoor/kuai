//! 命令对着的那个对象（[`Target`]）：各端只给是哪一个，这里核对它还在，补上插件要用的别的几样。

use super::requests::saved_source;
use super::*;
use fr_core::agent::{Body, Item};
use fr_core::plugins::Target;

/// 一条消息最多交给插件多少字
const TEXT: usize = 100_000;

/// 照 `kind` 要的几样留下、补齐。别的不要。
pub(super) fn fill(shared: &Shared, asked: Target) -> Result<Target> {
    let bad = |said: String| anyhow::anyhow!(ApiError::new(ErrorCode::BadRequest, said));
    let Target { kind, path, .. } = &asked;
    let plain = Target {
        kind: kind.clone(),
        ..Target::default()
    };
    // 在哪个会话里：名字、目录、程序照会话的
    let inside = |target: Target| -> Result<Target> {
        let session = shared.native.target(&asked.session)?;
        Ok(Target {
            session: session.session,
            name: session.name,
            program: session.program,
            path: session.path,
            ..target
        })
    };
    Ok(match kind.as_str() {
        "file" => Target {
            path: path.clone(),
            line: asked.line,
            session: match asked.session.is_empty() {
                true => String::new(),
                false => shared.native.target(&asked.session)?.session,
            },
            ..plain
        },
        "repo" => Target {
            path: path.clone(),
            ..plain
        },
        "commit" => Target {
            path: path.clone(),
            commit: crate::repo::known_commit(path, &asked.commit)?,
            ..plain
        },
        "branch" => {
            let (branch, remote) = crate::repo::known_branch(path, &asked.branch, &asked.remote)?;
            Target {
                path: path.clone(),
                branch,
                remote,
                ..plain
            }
        }
        "message" => {
            let found = item(shared, &asked.session, &asked.item)?;
            let (role, text) = match found.body {
                Body::User { text, .. } => ("user", text),
                Body::Assistant { text } | Body::Plan { text } => ("assistant", text),
                _ => return Err(bad(tr("只能用于消息和回复").to_string())),
            };
            let cut = text.char_indices().nth(TEXT).map(|(at, _)| at);
            inside(Target {
                item: found.id,
                role: role.to_string(),
                text: text[..cut.unwrap_or(text.len())].to_string(),
                cut: cut.is_some(),
                ..plain
            })?
        }
        "link" => {
            if asked.url.is_empty() {
                return Err(bad(tr("请指定网址").to_string()));
            }
            inside(Target {
                url: asked.url.clone(),
                ..plain
            })?
        }
        "input" => inside(Target {
            text: asked.text.trim().to_string(),
            ..plain
        })?,
        "session" => inside(plain)?,
        _ => plain,
    })
}

/// 会话 `term` 的对话里编号是 `id` 的那一条。
fn item(shared: &Shared, term: &str, id: &str) -> Result<Item> {
    let gone = || ApiError::not_found(tr("未找到这条消息"));
    let asleep = (shared.terms.get(term)).is_some_and(|session| session.asleep().is_some());
    if asleep {
        let (items, _) = shared.native.whole_saved(saved_source(shared, term)?)?;
        return items.into_iter().find(|one| one.id == id).ok_or_else(gone);
    }
    let mut ask = fr_core::agent::HistoryAsk {
        id: term.to_string(),
        limit: 500,
        ..Default::default()
    };
    // 多半是最近的：从最后一页往回找
    loop {
        let page = shared.native.history(&ask)?;
        let over = page.items.is_empty() || page.first == 0;
        if let Some(found) = page.items.into_iter().find(|one| one.id == id) {
            return Ok(found);
        }
        if over {
            return Err(gone());
        }
        ask.before = page.first;
    }
}
