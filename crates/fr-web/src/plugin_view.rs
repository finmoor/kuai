//! 插件的页面、面板（[`fr_front::view`]）、插件库（[`fr_front::store`]）和表单里写成引用的密码，给网页用的
//! 一层。

use fr_core::plugins::Using;
use fr_front::batch::{Batch, BatchPick};
use fr_front::store;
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

/// 插件库画成什么（[`store::store_view`]）：`listing` 是 `plugin.store.list` 回的，`plugins` 是
/// `plugin.list` 回的，`works`、`here` 是 [`store::StoreWork`]、[`store::StoreHere`]。
#[wasm_bindgen]
pub fn plugin_store(
    listing: &str,
    plugins: &str,
    works: &str,
    here: &str,
    query: &str,
    tag: &str,
    source: &str,
) -> Result<String, JsError> {
    let listing = serde_json::from_str(listing).map_err(bad)?;
    let plugins = serde_json::from_str(plugins).map_err(bad)?;
    let works: Vec<store::StoreWork> = serde_json::from_str(works).map_err(bad)?;
    let here = serde_json::from_str(here).map_err(bad)?;
    Ok(json(&store::store_view(
        &listing, &plugins, &works, &here, query, tag, source,
    )))
}

/// 「已安装」列出哪几个（[`store::installed_view`]）。
#[wasm_bindgen]
pub fn plugins_installed(plugins: &str, query: &str, tag: &str) -> Result<String, JsError> {
    let plugins = serde_json::from_str(plugins).map_err(bad)?;
    Ok(json(&store::installed_view(&plugins, query, tag)))
}

/// 插件库的摆法（[`store::layouts`]）：`saved` 是存着的，没存过是空的。
#[wasm_bindgen]
pub fn plugin_layouts(saved: &str) -> String {
    json(&store::layouts(saved))
}

/// 批量装、启用（[`Batch`]）：插件库、「已安装」共用一份。各个参数同 [`plugin_store`]、[`plugins_installed`]。
#[wasm_bindgen]
#[derive(Default)]
pub struct PluginBatch(Batch);

#[wasm_bindgen]
impl PluginBatch {
    #[wasm_bindgen(constructor)]
    pub fn new() -> PluginBatch {
        PluginBatch::default()
    }

    /// 同 [`plugin_store`]，画上勾选（`rows[].pick`）、底部那一条（`bar`）、做完以后的那一条（`note`）。
    #[allow(clippy::too_many_arguments)]
    pub fn store(
        &self,
        listing: &str,
        plugins: &str,
        works: &str,
        here: &str,
        query: &str,
        tag: &str,
        source: &str,
    ) -> Result<String, JsError> {
        let listing = serde_json::from_str(listing).map_err(bad)?;
        let plugins = serde_json::from_str(plugins).map_err(bad)?;
        let works: Vec<store::StoreWork> = serde_json::from_str(works).map_err(bad)?;
        let here = serde_json::from_str(here).map_err(bad)?;
        let mut view = store::store_view(&listing, &plugins, &works, &here, query, tag, source);
        (self.0).store(&mut view, &listing, &plugins, &works, &here);
        Ok(json(&view))
    }

    /// 同 [`plugins_installed`]，画上同样的几样。
    #[allow(clippy::too_many_arguments)]
    pub fn installed(
        &self,
        listing: &str,
        plugins: &str,
        works: &str,
        here: &str,
        query: &str,
        tag: &str,
    ) -> Result<String, JsError> {
        let listing = serde_json::from_str(listing).map_err(bad)?;
        let plugins = serde_json::from_str(plugins).map_err(bad)?;
        let works: Vec<store::StoreWork> = serde_json::from_str(works).map_err(bad)?;
        let here = serde_json::from_str(here).map_err(bad)?;
        let mut view = store::installed_view(&plugins, query, tag);
        (self.0).installed(&mut view, &listing, &plugins, &works, &here);
        Ok(json(&view))
    }

    /// 点了一个的勾选框；`source` 是那一行的，「已安装」里的给空的。
    pub fn toggle(&mut self, name: &str, source: &str) {
        self.0.toggle(name, source);
    }

    /// 「全选」：`rest` 是 `bar.rest`。
    pub fn pick(&mut self, rest: &str) -> Result<(), JsError> {
        let rest: Vec<BatchPick> = serde_json::from_str(rest).map_err(bad)?;
        self.0.pick(&rest);
        Ok(())
    }

    /// 「取消选择」。
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// 关掉做完以后的那一条。
    pub fn shut(&mut self) {
        self.0.shut();
    }

    /// 开始：`enable` 是「安装并启用…」「启用…」，不是的是「仅安装」。接着循环叫 [`Self::next`]。
    pub fn start(
        &mut self,
        enable: bool,
        listing: &str,
        plugins: &str,
        works: &str,
        here: &str,
    ) -> Result<(), JsError> {
        let listing = serde_json::from_str(listing).map_err(bad)?;
        let plugins = serde_json::from_str(plugins).map_err(bad)?;
        let works: Vec<store::StoreWork> = serde_json::from_str(works).map_err(bad)?;
        let here = serde_json::from_str(here).map_err(bad)?;
        (self.0).start(enable, &listing, &plugins, &works, &here);
        Ok(())
    }

    /// 下一个要发的请求 `{name, method, params}`；没有是 `null`。`plugins` 要是上一个请求做完以后的。
    pub fn next(&mut self, plugins: &str) -> Result<String, JsError> {
        let plugins = serde_json::from_str(plugins).map_err(bad)?;
        Ok(json(&self.0.next(&plugins)))
    }

    /// 刚才那个请求回来了；没成的 `error` 是原因。
    pub fn done(&mut self, error: &str) {
        self.0.done(error);
    }

    /// 等着确认的框；没有是 `null`。
    pub fn confirm(&self) -> String {
        json(&self.0.confirm())
    }

    /// 点了「启用」：接着循环叫 [`Self::next`]。
    pub fn agree(&mut self) {
        self.0.agree();
    }

    /// 关掉了确认框。
    pub fn refuse(&mut self) {
        self.0.refuse();
    }
}

/// 这一次没问成主机（`err`）：手上的 `listing`（空的是还没读到过）标成旧的。
#[wasm_bindgen]
pub fn plugin_store_failed(listing: &str, err: &str) -> Result<String, JsError> {
    let mut listing: fr_core::library::Listing = match listing.is_empty() {
        true => Default::default(),
        false => serde_json::from_str(listing).map_err(bad)?,
    };
    listing.fail(err);
    Ok(json(&listing))
}

/// 插件 `name` 的介绍（[`store::intro_view`]）；`source` 是哪个插件源里的（地址、名字都行），空的先看装着
/// 的；`intro` 是 `plugin.store.show` 回的，还没回来是空的。
#[wasm_bindgen]
pub fn plugin_intro(
    name: &str,
    source: &str,
    listing: &str,
    plugins: &str,
    works: &str,
    here: &str,
    intro: &str,
) -> Result<String, JsError> {
    let listing = serde_json::from_str(listing).map_err(bad)?;
    let plugins = serde_json::from_str(plugins).map_err(bad)?;
    let works: Vec<store::StoreWork> = serde_json::from_str(works).map_err(bad)?;
    let here = serde_json::from_str(here).map_err(bad)?;
    let intro = match intro.is_empty() {
        true => None,
        false => Some(serde_json::from_str(intro).map_err(bad)?),
    };
    Ok(json(&store::intro_view(
        name,
        source,
        &listing,
        &plugins,
        &works,
        &here,
        intro.as_ref(),
    )))
}

/// 更新、停用插件 `name` 前要不要先问（[`store::store_ask`]）；`using` 是 `plugin.using` 回的。
#[wasm_bindgen]
pub fn plugin_store_ask(
    plugins: &str,
    name: &str,
    what: &str,
    using: &str,
) -> Result<String, JsError> {
    let plugins = serde_json::from_str(plugins).map_err(bad)?;
    let using = serde_json::from_str(using).map_err(bad)?;
    Ok(json(&store::store_ask(&plugins, name, what, &using)))
}

/// 一起更新 `count` 个前要不要先问（[`store::store_ask_all`]）；`using` 是各个的 `plugin.using` 回的。
#[wasm_bindgen]
pub fn plugin_store_ask_all(count: u32, using: Vec<String>) -> Result<String, JsError> {
    let mut all = Using::default();
    for one in using {
        let one: Using = serde_json::from_str(&one).map_err(bad)?;
        all.items.extend(one.items);
    }
    Ok(json(&store::store_ask_all(count, &all)))
}

/// 开着的写成一句（[`store::using_text`]）。
#[wasm_bindgen]
pub fn plugin_using_text(using: &str) -> Result<String, JsError> {
    let using = serde_json::from_str(using).map_err(bad)?;
    Ok(store::using_text(&using))
}

/// 改设置时写在「保存」旁边的（[`store::using_note`]）。
#[wasm_bindgen]
pub fn plugin_using_note(using: &str) -> Result<String, JsError> {
    let using = serde_json::from_str(using).map_err(bad)?;
    Ok(store::using_note(&using))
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

/// 从密钥来源挑的框：`items` 是 `plugin.secret.list` 列出来的，别的和回的见 [`fr_front::form::secret_list`]。
#[wasm_bindgen]
pub fn secret_list(items: &str, query: &str, picked: &str, chosen: &str) -> String {
    let items: Vec<fr_core::plugins::SecretItem> = serde_json::from_str(items).unwrap_or_default();
    json(&fr_front::form::secret_list(&items, query, picked, chosen))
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
