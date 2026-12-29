//! 看文件的几个插件。
//!
//! `office-official`，Word、Excel、PowerPoint 文件的预览：`.docx` 转成 Markdown，`.xlsx`、`.xlsm` 转成表格，`.pptx` 转成
//! Markdown（一页一节），`.csv`、`.tsv` 转成一张表。Office 的文件都是 zip 包着的 XML，只读里面的字。客户端画得了的
//! （[`Want`]）照原样给：`.docx` 转成带图片、样式的网页，表格带样式、合并、列宽。给 AI 程序读的总是只有字。
//!
//! - [`pack`]：从 zip 里取一个文件、解析 XML
//! - [`docx`]、[`xlsx`]、[`pptx`]、[`csv`]：各一种
//! - [`page`]：`.docx` 转成网页，[`numbering`] 是里面的编号
//! - [`look`]：表格在文件里的样子，[`numfmt`] 是数字格式
//! - [`md`]：写 Markdown 时要转义的、表格
//!
//! `archive`：压缩包当目录看（[`archive`]）。`notebook`：预览 Jupyter 笔记本（[`notebook`]）。

pub mod archive;
pub mod csv;
pub mod docx;
pub mod look;
pub mod md;
pub mod notebook;
pub mod numbering;
pub mod numfmt;
pub mod pack;
pub mod page;
pub mod pptx;
pub mod xlsx;

use std::sync::Arc;

use fr_core::preview::{Accept, Preview, Purpose};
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

/// 要转成什么样。
#[derive(Debug, Clone, Default)]
pub struct Want {
    /// 内容最多给这么多字节
    pub limit: usize,
    /// 能转成网页的（Word）转成网页，里面的图片最多这么多字节
    pub html: Option<usize>,
    /// 表格带上在文件里的样子
    pub look: bool,
    /// 自己加的字、日期照中文的写法
    pub chinese: bool,
}

impl Want {
    fn of(ask: &PreviewAsk) -> Want {
        let can = |one| ask.purpose == Purpose::View && ask.accept.contains(&one);
        Want {
            limit: ask.limit,
            html: can(Accept::Html).then_some(ask.images),
            look: can(Accept::Look),
            chinese: ask.by.lang != "en",
        }
    }
}

/// 转一个文件，只要字。
#[cfg(test)]
pub fn convert(path: &std::path::Path, limit: usize) -> Reply<Preview> {
    let want = Want {
        limit,
        ..Want::default()
    };
    convert_as(path, &want)
}

/// 转一个文件。
pub fn convert_as(path: &std::path::Path, want: &Want) -> Reply<Preview> {
    let extension = (path.extension().and_then(|ext| ext.to_str()))
        .unwrap_or_default()
        .to_lowercase();
    if matches!(extension.as_str(), "csv" | "tsv") {
        return csv::convert(path, extension == "tsv", want.limit);
    }
    let mut pack = pack::Pack::open(path)?;
    match extension.as_str() {
        "docx" => match want.html {
            Some(images) => page::convert(&mut pack, want, images),
            None => docx::convert(&mut pack, want.limit),
        },
        "xlsx" | "xlsm" => xlsx::convert(&mut pack, want),
        "pptx" => pptx::convert(&mut pack, want.limit),
        _ => Err(RpcError::unsupported()),
    }
}

impl Agent for Office {
    fn preview_open(&self, ask: PreviewAsk) -> Reply<Preview> {
        convert_as(std::path::Path::new(&ask.path), &Want::of(&ask))
    }
}
