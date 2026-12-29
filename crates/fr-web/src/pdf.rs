//! 看 PDF 的那一页（`web/pdf`）要的文字。

use wasm_bindgen::prelude::*;

use crate::json;

/// [`fr_core::pdf::words`]：`{"outline": "大纲", …}`。
#[wasm_bindgen]
pub fn pdf_words() -> String {
    json(&fr_core::pdf::words())
}
