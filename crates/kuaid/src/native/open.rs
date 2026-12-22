//! 插件里开着的东西（压缩包、连接、网页……）：各有一个 `key`（kuaid 起的，发给插件的 `*.open` 里带着）。
//! 有开着的插件不算闲。插件退出了、又起来的，照原来的 `key` 重发 `*.open`，带 `again`：要一直开着的
//! （[`Held::on_restart`]）马上重发，别的下次用到时再发（[`Held::again`]）。

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use fr_core::offers::Client;
use fr_core::plugins::UsingItem;

use super::caller;
use super::plugins::Plugins;
use super::running::Running;

type Reopen = Arc<dyn Fn(&Arc<Running>) + Send + Sync>;

#[derive(Clone, Default)]
pub struct Opens(Arc<Mutex<BTreeMap<String, Entry>>>);

struct Entry {
    plugin: String,
    kind: &'static str,
    /// 给人看的：文件、连接的名字
    name: String,
    /// 哪一端开的
    client: Option<Client>,
    /// 开在插件的哪一个进程里；还没开成是 0
    instance: u64,
    reopen: Option<Reopen>,
    /// 正在重发
    busy: bool,
}

/// 登记着的一样；丢掉就是关了。
pub struct Held {
    opens: Opens,
    pub key: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.opens.table().remove(&self.key);
    }
}

impl Opens {
    fn table(&self) -> MutexGuard<'_, BTreeMap<String, Entry>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 要打开一样：登记，拿到它的 `key`。`kind` 是功能点的种类。
    pub fn add(&self, plugin: &str, kind: &'static str, name: &str) -> Held {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = format!("k{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let entry = Entry {
            plugin: plugin.to_string(),
            kind,
            name: name.to_string(),
            client: caller::current().and_then(|caller| caller.client),
            instance: 0,
            reopen: None,
            busy: false,
        };
        self.table().insert(key.clone(), entry);
        Held {
            opens: self.clone(),
            key,
        }
    }

    /// 有东西开着的插件：不算闲着。
    pub fn used(&self) -> HashSet<String> {
        (self.table().values())
            .map(|one| one.plugin.clone())
            .collect()
    }

    /// 插件 `plugin` 现在开着的。
    pub fn using(&self, plugin: &str) -> Vec<UsingItem> {
        (self.table().values())
            .filter(|one| one.plugin == plugin)
            .map(|one| UsingItem {
                kind: one.kind.to_string(),
                name: one.name.clone(),
                client: one.client.map_or("", Client::id).to_string(),
            })
            .collect()
    }

    /// 隔一阵看一遍：要一直开着的、插件退出了的，把插件起起来重发。起不来的过一阵再试
    /// （[`Plugins::resting`]）。
    pub fn revive(&self, plugins: &Arc<Plugins>) {
        let mut lost: BTreeMap<String, Vec<(String, Reopen)>> = BTreeMap::new();
        for (key, one) in self.table().iter_mut() {
            let Some(reopen) = one
                .reopen
                .clone()
                .filter(|_| one.instance != 0 && !one.busy)
            else {
                continue;
            };
            if plugins.instance(&one.plugin) != Some(one.instance) && !plugins.resting(&one.plugin)
            {
                one.busy = true;
                (lost.entry(one.plugin.clone()).or_default()).push((key.clone(), reopen));
            }
        }
        for (plugin, lost) in lost {
            let (opens, plugins) = (self.clone(), plugins.clone());
            std::thread::spawn(move || {
                let running = plugins.get(&plugin);
                for (key, reopen) in lost {
                    if let Ok(running) = &running {
                        reopen(running);
                    }
                    if let Some(one) = opens.table().get_mut(&key) {
                        one.busy = false;
                        // 重发没成的也记上：再退出时才再发
                        one.instance = (running.as_ref()).map_or(one.instance, |one| one.instance);
                    }
                }
            });
        }
    }
}

impl Held {
    /// 开成了，在 `running` 这个进程里。
    pub fn opened(&self, running: &Running) {
        if let Some(one) = self.opens.table().get_mut(&self.key) {
            one.instance = running.instance;
        }
    }

    /// 开成过：再发 `*.open` 是重发，带 `again`。
    pub fn again(&self) -> bool {
        (self.opens.table().get(&self.key)).is_some_and(|one| one.instance != 0)
    }

    /// 插件退出了马上起起来，由 `reopen` 重发 `*.open`（带 `again`）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn on_restart(&self, reopen: impl Fn(&Arc<Running>) + Send + Sync + 'static) {
        if let Some(one) = self.opens.table().get_mut(&self.key) {
            one.reopen = Some(Arc::new(reopen));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn 开着的不算闲_插件重起了照原来的_key_重发_关了就没了() {
        let plugins = Arc::new(Plugins::default());
        let opens = plugins.opens.clone();
        let running = plugins.get("office-official").unwrap();
        let held = opens.add("office-official", "page", "报表");
        assert!(!held.again());
        held.opened(&running);
        assert!(held.again());
        assert_eq!(
            opens.using("office-official"),
            [UsingItem {
                kind: "page".into(),
                name: "报表".into(),
                client: String::new(),
            }]
        );
        assert!(opens.used().contains("office-official"));
        let (tx, rx) = std::sync::mpsc::channel();
        held.on_restart(move |running| tx.send(running.instance).unwrap());
        opens.revive(&plugins);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        running.stop();
        opens.revive(&plugins);
        let again = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(again != running.instance);
        // 记上新的那个以后不再重发
        let since = Instant::now();
        while opens.table()[&held.key].busy && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        opens.revive(&plugins);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        drop(held);
        assert!(opens.used().is_empty() && opens.using("office-official").is_empty());
    }
}
