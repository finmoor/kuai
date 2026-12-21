//! 文件预览：不能直接显示的文件（Word、Excel、PowerPoint……）由主机上的插件转成能画的东西：文字、
//! Markdown、表格、网页（`fs.preview`）。插件只做转换，画是各端的事。
//!
//! 同一个接口两种用途：给人看（[`Purpose::View`]），给 AI 程序读（[`Purpose::Agent`]：要纯文字、短些）。

use serde::{Deserialize, Serialize};

/// 方法名：参数是 `repo`、`path`（同 `fs.read`）和 `purpose`，回 [`Preview`]。
pub const METHOD: &str = "fs.preview";

/// 给人看的最多给这么多字节的内容；给 AI 程序读的少些
pub const VIEW_MAX: usize = 2 * 1024 * 1024;
pub const AGENT_MAX: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// 给人看
    #[default]
    View,
    /// 给 AI 程序读
    Agent,
}

impl Purpose {
    /// 这种用途最多给多少字节的内容。
    pub fn limit(self) -> usize {
        match self {
            Purpose::View => VIEW_MAX,
            Purpose::Agent => AGENT_MAX,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// 纯文字（[`Preview::text`]）
    #[default]
    Text,
    /// Markdown（[`Preview::text`]）
    Markdown,
    /// 表格（[`Preview::sheets`]）
    Sheets,
    /// 一份不联网、不跑脚本也能看的网页（[`Preview::text`]）
    Html,
}

/// 转换的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    #[serde(default)]
    pub format: Format,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<Sheet>,
    /// 内容太多，没给全
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// 由哪个插件转的（kuaid 填）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

/// 一张表：一行行的格子，每格是显示的字。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sheet {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
    /// 后面没给的行数
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl Preview {
    /// 写成一段文字（命令行输出、给 AI 程序读）：表格一张一节，格子用制表符隔开。
    pub fn plain(&self) -> String {
        if self.format != Format::Sheets {
            return self.text.clone();
        }
        let mut out = String::new();
        for sheet in &self.sheets {
            if self.sheets.len() > 1 || !sheet.name.is_empty() {
                out.push_str(&format!("# {}\n", sheet.name));
            }
            for row in &sheet.rows {
                out.push_str(&row.join("\t"));
                out.push('\n');
            }
            if sheet.more > 0 {
                out.push_str(&format!("… +{}\n", sheet.more));
            }
            out.push('\n');
        }
        out
    }
}
