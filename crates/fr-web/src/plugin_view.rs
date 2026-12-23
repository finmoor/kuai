//! 插件的页面、面板（[`fr_front::view`]）和表单里写成引用的密码，给网页用的一层。

use fr_front::view::{self, Fit};
use wasm_bindgen::prelude::*;

use crate::{answer, bad, json};

/// 主机 `machine` 上的插件给的 `kind`（`page`、`panel`、`secret`，见 [`view::tabs`]）。
#[wasm_bindgen]
pub fn plugin_tabs(machine: &str, kind: &str) -> String {
    json(&view::tabs(machine, kind))
}

/// 标题栏的标签怎么放（[`view::fit`]）：每个是 0 图标加名字、1 只有图标、2 收进「更多页面」。
/// `full`、`icon` 是各个的两种宽，`on` 小于 0 是没有选中的。
#[wasm_bindgen]
pub fn plugin_tabs_fit(full: Vec<f32>, icon: Vec<f32>, on: i32, room: f32, more: f32) -> Vec<u8> {
    let widths: Vec<(f32, f32)> = full.into_iter().zip(icon).collect();
    (view::fit(&widths, usize::try_from(on).ok(), room, more).into_iter())
        .map(|fit| match fit {
            Fit::Full => 0,
            Fit::Icon => 1,
            Fit::Hidden => 2,
        })
        .collect()
}

/// 停在插件 `name` 的页面上、它已经打不开时画什么（[`view::blocked`]）；`plugins` 是 `plugin.list` 回的。
#[wasm_bindgen]
pub fn plugin_blocked(plugins: &str, name: &str) -> Result<String, JsError> {
    let plugins = serde_json::from_str(plugins).map_err(bad)?;
    Ok(json(&view::blocked(&plugins, name)))
}

/// 命令、按钮执行途中插件报的进度（[`fr_core::plugins::Progress`]）写成的字（[`view::ViewProgress`]）。
#[wasm_bindgen]
pub fn plugin_progress(one: &str) -> Result<String, JsError> {
    Ok(json(&view::progress(
        &serde_json::from_str(one).map_err(bad)?,
    )))
}

/// 开着的一个页面、面板（[`view::Open`]）。
#[wasm_bindgen]
#[derive(Default)]
pub struct PluginView(view::Open);

#[wasm_bindgen]
impl PluginView {
    #[wasm_bindgen(constructor)]
    pub fn new() -> PluginView {
        PluginView::default()
    }

    /// 收到 `plugin.view.open` 的一块：现在画什么（[`view::Drawn`]）。
    pub fn take(&mut self, chunk: &str) -> Result<String, JsError> {
        Ok(json(
            &self.0.take(serde_json::from_str(chunk).map_err(bad)?),
        ))
    }

    /// 表单 `id` 里写着的收成值：`{ok}`，没填对的是 `{error}`。
    pub fn submit(&self, id: &str, typed: &str) -> Result<String, JsError> {
        let typed = serde_json::from_str(typed).map_err(bad)?;
        Ok(answer(self.0.submit(id, &typed)))
    }
}

/// 密码类那一格要清掉存着的时，交的文字。
#[wasm_bindgen]
pub fn form_cleared() -> String {
    fr_front::form::form_cleared()
}

/// 把密码写成引用（密钥来源 `from` 里的 `name`）时那一格交的文字。
#[wasm_bindgen]
pub fn secret_text(from: &str, name: &str) -> String {
    fr_front::form::secret_text(from, name)
}

/// 主机 `machine` 上的密钥来源叫什么。
#[wasm_bindgen]
pub fn secret_source_name(machine: &str, from: &str) -> String {
    fr_front::form::source_name(machine, from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 收到的一块画成网页要的样子() {
        let mut open = PluginView::new();
        let chunk = r#"{"view":"k","state":"up","content":{"title":"待办","blocks":[
            {"id":"add","kind":"form","fields":[{"id":"text","label":"事项","required":true}]}]}}"#;
        let drawn: serde_json::Value = serde_json::from_str(&open.take(chunk).unwrap()).unwrap();
        assert_eq!(drawn["title"], "待办");
        assert_eq!(drawn["blocks"][0]["kind"], "form");
        assert_eq!(drawn["blocks"][0]["cells"][0]["label"], "事项");
        let got = open.submit("add", r#"{"text":"写文档"}"#).unwrap();
        assert_eq!(got, r#"{"ok":{"text":"写文档"}}"#);
        assert_eq!(
            plugin_tabs_fit(vec![80.0, 90.0], vec![30.0, 30.0], 1, 125.0, 30.0),
            [1, 0]
        );
    }
}
