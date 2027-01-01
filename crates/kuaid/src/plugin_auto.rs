//! 自动更新插件（「插件」页的开关，[`fr_core::store::Store::plugin_auto_off`] 的反面，各台共用）：只管 Kuai 官方来源的，
//! 别的来源有新版只提示。有没有新版是 [`crate::native`] 隔几小时看的；正开着连接的先不动，断开以后再更新。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::conn::Shared;

/// 没更新成的隔多少分钟再试
const AGAIN: u32 = 6 * 60;

pub fn start(shared: &Arc<Shared>) {
    let weak = Arc::downgrade(shared);
    let _ = std::thread::Builder::new()
        .name("plugin-auto".into())
        .spawn(move || {
            let (tick, minute) = crate::doze::timing();
            let mut tried = HashMap::new();
            loop {
                std::thread::sleep(tick);
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                if !shared.workspaces.get().plugin_auto_off {
                    update(&shared, &mut tried, minute * AGAIN);
                }
            }
        });
}

fn update(
    shared: &Shared,
    tried: &mut HashMap<String, (String, std::time::Instant)>,
    again: Duration,
) {
    if shared.native.plugins().update_idle(tried, again) > 0 {
        shared.native.plugins_changed();
        shared.sources.changed(shared);
        shared.replica.changed();
    }
}
