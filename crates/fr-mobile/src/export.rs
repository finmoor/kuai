//! 会话菜单里的「导出对话」和插件带来的命令。导出的内容由主机写好，界面存成文件交给系统的分享面板。

use fr_core::export::Format;
use fr_core::plugins::{RunAsk, Target};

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

/// 插件带来的一条命令。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PluginCommand {
    pub plugin: String,
    pub id: String,
    pub name: String,
}

/// 命令做完了要做的：显示插件回的一句、打开网址、复制。都可以是空的。复制了什么系统自己会提示，
/// 不再写一句。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CommandDone {
    pub note: String,
    pub url: String,
    pub copy: String,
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

    /// 主机上插件对会话的命令。
    pub fn session_commands(&self, host: String) -> Vec<PluginCommand> {
        let Some(conn) = self.inner.conn_of(&host) else {
            return Vec::new();
        };
        (fr_core::program::commands(&conn.hello.machine, "session").iter())
            .map(|command| PluginCommand {
                plugin: command.plugin.clone(),
                id: command.id.clone(),
                name: command.shown().to_string(),
            })
            .collect()
    }

    /// 对会话运行一条。
    pub fn run_session_command(
        &self,
        host: String,
        session: String,
        command: PluginCommand,
    ) -> Result<CommandDone, CoreError> {
        let conn = self.live(&host)?;
        let done = runtime().block_on(conn.plugin_run(&RunAsk {
            plugin: command.plugin,
            command: command.id,
            target: Target {
                kind: "session".to_string(),
                session,
                ..Target::default()
            },
        }))?;
        Ok(CommandDone {
            note: done.message.trim().to_string(),
            url: done.url,
            copy: done.copy,
        })
    }
}
