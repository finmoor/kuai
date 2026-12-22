//! 随 Kuai 提供的几家编成一个独立的程序：`standalone <名字>`，在标准输入输出上说插件协议。
//!
//! 它们编进了 kuaid，容易不知不觉用上内部的东西。`tests/plugins.rs` 把这个程序当另装的插件装上跑一遍：
//! 不经 `kuaid agent-impl`，没有 kuaid 交给它们的那几样，照样能用。

fn main() {
    let name = std::env::args().nth(1).unwrap_or_default();
    match name.as_str() {
        "claude-official" => agent_claude::serve(),
        "codex-official" => agent_codex::serve(),
        "opencode-official" => agent_opencode::serve(),
        "office-official" => plugin_office::serve(),
        "notify-official" => plugin_notify::serve(),
        "triggers-official" => plugin_triggers::serve(),
        _ => {
            eprintln!("没有这个插件：{name}");
            std::process::exit(2);
        }
    }
}
