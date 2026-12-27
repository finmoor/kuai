//! 一台主机的会话列表：共用的 [`fr_front::board`]（和网页端同一套）。

pub use fr_front::board::*;

/// 程序标志的颜色（0xRRGGBB）；没有自己颜色的（黑白的标志、命令行、别的程序）是空的。
#[uniffi::export]
pub fn tool_color(tool: Tool) -> Option<u32> {
    program_of(tool)?.hue
}

/// 插件带来的程序的标志（SVG）；安卓自己有图的、没有标志的是空的。
#[uniffi::export]
pub fn tool_logo(tool: Tool) -> Option<String> {
    let logo = program_of(tool)?.logo?;
    fr_core::program::logo_svg(logo).map(str::to_string)
}

fn program_of(tool: Tool) -> Option<fr_core::program::Program> {
    let Tool::Program { id } = tool else {
        return None;
    };
    fr_core::program::Program::all().find(|program| program.id == id)
}
