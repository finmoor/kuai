//! 随 Kuai 提供的几家编成一个独立的程序：`standalone <名字>`，在标准输入输出上说插件协议。
//!
//! 它们编进了 kuaid，容易不知不觉用上内部的东西。`tests/plugins.rs` 把这个程序当另装的插件装上跑一遍：
//! 不经 `kuaid agent-impl`，没有 kuaid 交给它们的那几样，照样能用。

use fr_plugin::manifest::Manifest;
use fr_plugin::serve::Builtin;

fn main() {
    let name = std::env::args().nth(1).unwrap_or_default();
    let all = [
        agent_claude::PLUGINS,
        agent_codex::PLUGINS,
        agent_opencode::PLUGINS,
        plugin_office::PLUGINS,
        plugin_notify::PLUGINS,
        plugin_triggers::PLUGINS,
        plugin_git::PLUGINS,
        agent_agy::PLUGINS,
        agent_pi::PLUGINS,
        plugin_wsl::PLUGINS,
        plugin_prompts::PLUGINS,
    ];
    let named =
        |one: &&Builtin| Manifest::parse(one.manifest).is_ok_and(|manifest| manifest.name == name);
    match all.into_iter().flatten().find(named) {
        Some(one) => fr_plugin::serve::serve((one.agent)()),
        None => {
            eprintln!("没有这个插件：{name}");
            std::process::exit(2);
        }
    }
}
