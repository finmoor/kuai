//! 提前问好各家程序能选什么：有客户端连着时，显示着的预设里没问过的、问到很久了的，在后台一个一个问。
//! 头一次打开新建会话页也不用等（见 [`crate::kept`]）。
//!
//! 测试实例不提前问，免得每次测试都把真的程序起一遍；要测就设 `FR_WARM`。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use fr_core::program::Program;

use crate::conn::Shared;

/// 隔多久看一遍
const TICK: Duration = Duration::from_secs(3);
/// 问到多久了的提前重问。打开页面时过期的另有后台重问，这里只管放了很久的
const OLD: Duration = Duration::from_secs(12 * 3600);
/// 没问成的（没装、没登录）过多久再试
const RETRY: Duration = Duration::from_secs(3600);

pub fn start(shared: &Arc<Shared>) {
    let root = crate::dirs::kuai_root();
    shared.native.load_caps(root.join("caps.json"));
    crate::models::load(root.join("models.json"));
    if crate::dirs::isolated() && std::env::var_os("FR_WARM").is_none() {
        return;
    }
    let weak = Arc::downgrade(shared);
    let spawned = std::thread::Builder::new()
        .name("caps-warm".into())
        .spawn(move || run(weak));
    if let Err(err) = spawned {
        crate::daemon::log(&format!("Could not start model prefetch thread: {err}"));
    }
}

fn run(weak: Weak<Shared>) {
    let mut failed: HashMap<(Program, String), Instant> = HashMap::new();
    loop {
        std::thread::sleep(TICK);
        let Some(shared) = weak.upgrade() else {
            return;
        };
        if !shared.has_clients() {
            continue;
        }
        let mut seen = HashSet::new();
        let shown = (shared.presets().into_iter())
            .filter(|preset| preset.shown)
            .filter_map(|preset| Some((preset.program()?, preset.chat_command())))
            .filter(|one| seen.insert(one.clone()));
        for one in shown {
            let kept = shared.native.caps_age(one.0, &one.1);
            if kept.is_some_and(|age| age < OLD)
                || failed.get(&one).is_some_and(|at| at.elapsed() < RETRY)
            {
                continue;
            }
            match shared.native.warm(one.0, &one.1) {
                true => failed.remove(&one),
                false => failed.insert(one, Instant::now()),
            };
        }
    }
}
