//! 会话菜单里的「导出对话」：内容由主机写好，界面存成文件交给系统的分享面板。

use fr_core::export::Format;

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 导出成哪种格式。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ExportFormat {
    pub id: String,
    /// 选的时候写的：「JSON（.json） · 插件名」
    pub label: String,
}

/// 导出好的一份。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ExportedChat {
    /// 文件名
    pub name: String,
    pub text: String,
}

#[uniffi::export]
impl Core {
    /// 对话能导出成哪些格式，第一个是 Markdown。
    pub fn export_formats(&self, host: String) -> Result<Vec<ExportFormat>, CoreError> {
        let conn = self.live(&host)?;
        let formats: Vec<Format> = runtime().block_on(conn.chat_formats())?;
        Ok((formats.iter())
            .map(|format| ExportFormat {
                id: format.id.clone(),
                label: format.label(),
            })
            .collect())
    }

    /// 导出一段对话；`term` 是会话的编号，归档的是 `archive:` 加归档的编号，`format` 空着是 Markdown。
    pub fn export_chat(
        &self,
        host: String,
        term: String,
        format: String,
    ) -> Result<ExportedChat, CoreError> {
        let conn = self.live(&host)?;
        let done = runtime().block_on(conn.chat_export(&term, &format))?;
        Ok(ExportedChat {
            name: done.name,
            text: done.text,
        })
    }
}
