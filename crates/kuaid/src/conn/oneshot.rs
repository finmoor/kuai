//! 一次性问答用哪家（`oneshot.*`）、写提交说明（`repo.message`），形状见 [`fr_core::oneshot`]。

use fr_core::oneshot::{self as api, Choice, Message, MessageAsk, Why};

use super::*;
use crate::native::oneshot::{failed, nothing};

pub(super) fn request(shared: &Shared, method: &str, params: Value) -> Result<Value> {
    let store = shared.workspaces.get();
    let mut presets = fr_core::preset::resolved("", &store);
    // 默认预设排在最前面
    presets.sort_by_key(|preset| preset.id != store.preset_default);
    if method == api::MESSAGE {
        let ask: MessageAsk = serde_json::from_value(params).map_err(bad)?;
        return Ok(serde_json::to_value(message(shared, ask, &presets)?)?);
    }
    if method == api::SET {
        let choice: Choice = serde_json::from_value(params).map_err(bad)?;
        shared.native.oneshot_set(choice)?;
    }
    Ok(serde_json::to_value(
        shared.native.oneshot_setting(&presets),
    )?)
}

fn message(
    shared: &Shared,
    ask: MessageAsk,
    presets: &[fr_core::preset::Preset],
) -> Result<Message> {
    let draft = crate::repo::draft_message(&ask.repo, ask.amend)?;
    let draft = draft.ok_or_else(|| nothing(ask.amend))?;
    let (text, using) = (shared.native).oneshot(&draft.prompt, ask.using, presets)?;
    let text = crate::repo::clean_message(&text);
    if text.is_empty() {
        let name = fr_core::program::Program::by_id(&using.program).map_or("", |one| one.name);
        return Err(failed(
            Why::Failed,
            tf!("{program} 未返回结果", program = name),
        ));
    }
    Ok(Message {
        text,
        using,
        cut: draft.cut,
    })
}
