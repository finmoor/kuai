//! 自动写提交说明的按钮、说明框下面那一行、选程序和模型的弹层（[`fr_front::message`]）。写到哪了
//! （`Writing`）由网页按仓库存着，原样传回来。

use fr_core::agent::Caps;
use fr_core::oneshot::{Message, Setting};
use fr_core::protocol::ApiError;
use fr_front::message::{self, Writing};
use wasm_bindgen::prelude::*;

use crate::{bad, json};

/// 按钮和下面那一行怎么画（`WritingLook`）。`setting`：`oneshot.get` 回的，空着是还没读到；`text`：说明框里的字。
#[wasm_bindgen]
pub fn writing_look(
    setting: &str,
    writing: &str,
    text: &str,
    ready: bool,
) -> Result<String, JsError> {
    let setting: Option<Setting> = match setting.is_empty() {
        true => None,
        false => Some(serde_json::from_str(setting).map_err(bad)?),
    };
    let writing: Writing = serde_json::from_str(writing).map_err(bad)?;
    Ok(json(&message::look(
        setting.as_ref(),
        &writing,
        text,
        ready,
    )))
}

/// 写好了（`Writing`）。`made`：`repo.message` 回的；`was`：说明框里原来的字。
#[wasm_bindgen]
pub fn writing_done(made: &str, was: &str) -> Result<String, JsError> {
    let made: Message = serde_json::from_str(made).map_err(bad)?;
    Ok(json(&Writing::done(made, was)))
}

/// 没写成（`Writing`）。`err`：`{code, message, details}`。
#[wasm_bindgen]
pub fn writing_failed(err: &str) -> Result<String, JsError> {
    let err: ApiError = serde_json::from_str(err).map_err(bad)?;
    Ok(json(&Writing::failed(&err)))
}

/// 弹层左边的几家（`WriterProgram`）。
#[wasm_bindgen]
pub fn writer_programs(setting: &str) -> Result<String, JsError> {
    let setting: Setting = serde_json::from_str(setting).map_err(bad)?;
    Ok(json(&message::programs(&setting)))
}

/// 弹层右边的模型（`WriterModel`）。`caps`：`chat.caps` 回的；`picked`：选着的，空的是默认。
#[wasm_bindgen]
pub fn writer_models(caps: &str, picked: &str) -> Result<String, JsError> {
    let caps: Caps = serde_json::from_str(caps).map_err(bad)?;
    Ok(json(&message::models(&caps, picked)))
}
