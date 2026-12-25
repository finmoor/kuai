//! 看文件的几个插件。
//!
//! `office-official`，Word、Excel、PowerPoint 文件的预览：`.docx` 转成 Markdown，`.xlsx`、`.xlsm` 转成表格，`.pptx` 转成
//! Markdown（一页一节），`.csv`、`.tsv` 转成一张表。Office 的文件都是 zip 包着的 XML，只读里面的字，不带
//! 样式、图片。
//!
//! - [`pack`]：从 zip 里取一个文件、解析 XML
//! - [`docx`]、[`xlsx`]、[`pptx`]、[`csv`]：各一种
//! - [`md`]：写 Markdown 时要转义的、表格
//!
//! `archive`：压缩包当目录看（[`archive`]）。`notebook`：预览 Jupyter 笔记本（[`notebook`]）。

pub mod archive;
pub mod csv;
pub mod docx;
pub mod md;
pub mod notebook;
pub mod pack;
pub mod pptx;
pub mod xlsx;

use std::sync::Arc;

use fr_core::preview::Preview;
use fr_plugin::proto::PreviewAsk;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Reply};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[
    Builtin {
        manifest: MANIFEST,
        icons: &[],
        agent: || Office::new(),
        shelf: false,
    },
    Builtin {
        manifest: include_str!("../archive.toml"),
        icons: &[("icon.svg", include_str!("../icons/archive.svg"))],
        agent: || Arc::new(archive::Archive::default()),
        shelf: true,
    },
    Builtin {
        manifest: include_str!("../notebook.toml"),
        icons: &[("icon.svg", include_str!("../icons/notebook.svg"))],
        agent: || Arc::new(notebook::Notebook),
        shelf: true,
    },
];

#[derive(Default)]
pub struct Office;

impl Office {
    pub fn new() -> Arc<Office> {
        Arc::new(Office)
    }
}

/// 转一个文件。`limit`：内容最多给这么多字节。
pub fn convert(path: &std::path::Path, limit: usize) -> Reply<Preview> {
    let extension = (path.extension().and_then(|ext| ext.to_str()))
        .unwrap_or_default()
        .to_lowercase();
    if matches!(extension.as_str(), "csv" | "tsv") {
        return csv::convert(path, extension == "tsv", limit);
    }
    let mut pack = pack::Pack::open(path)?;
    match extension.as_str() {
        "docx" => docx::convert(&mut pack, limit),
        "xlsx" | "xlsm" => xlsx::convert(&mut pack, limit),
        "pptx" => pptx::convert(&mut pack, limit),
        _ => Err(RpcError::unsupported()),
    }
}

impl Agent for Office {
    fn preview_open(&self, ask: PreviewAsk) -> Reply<Preview> {
        convert(std::path::Path::new(&ask.path), ask.limit)
    }
}
