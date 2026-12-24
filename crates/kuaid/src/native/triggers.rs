//! 触发器：定时任务挂着的（[`fr_core::tasks::On`]）交给插件盯着，插件说该运行了就叫任务运行。
//!
//! - 要盯哪些由定时任务给（[`Triggers::set_source`]）：启用着、挂了触发器的任务，一个任务一个，`key`
//!   是任务的编号。
//! - [`Triggers::sync`] 把「要盯的」和「已经交给插件的」对一遍：多的撤、少的补、参数变了的重交；插件
//!   重起过的（换了一个进程）全部重交。心跳时（[`Triggers::recheck`]）、任务改了以后各做一次。
//! - 插件报的（`trigger.fired`）由 [`Triggers::poll`] 取出来交给定时任务；它说盯不了了的
//!   （`trigger.state`）记下原因。有任务挂着的插件算在用，不因为闲着结束。

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use fr_core::form;
use fr_core::tasks::On;
use fr_plugin::proto::{TriggerFired, TriggerUnwatch, TriggerWatch};
use fr_plugin::rpc::RpcError;
use serde_json::Value;

use super::plugins::Plugins;
use super::running::TriggerNews;

/// 要盯的一个：`key` 是任务的编号。
pub struct Want {
    pub key: String,
    pub on: On,
}

struct Armed {
    on: On,
    /// 交给了插件的哪一个进程
    instance: u64,
}

pub type Source = Box<dyn Fn() -> Vec<Want> + Send + Sync>;
pub type Fire = Box<dyn Fn(&TriggerFired) + Send + Sync>;

#[derive(Default)]
pub struct Triggers {
    /// 同时只对一遍。要等插件回（起它、交给它），等的时候不占着 `armed`：盯终端的线程也看它
    syncing: Mutex<()>,
    armed: Mutex<HashMap<String, Armed>>,
    /// 没交成的原因（任务的编号 → 插件说的）
    errors: Mutex<HashMap<String, RpcError>>,
    /// 交成了以后它说盯不了了的原因，好了、撤了就没有
    trouble: Mutex<HashMap<String, RpcError>>,
    source: Mutex<Option<Source>>,
    fire: Mutex<Option<Fire>>,
}

impl Triggers {
    pub fn set_source(&self, source: Source) {
        *self.source.lock().unwrap_or_else(|e| e.into_inner()) = Some(source);
    }

    pub fn set_fire(&self, fire: Fire) {
        *self.fire.lock().unwrap_or_else(|e| e.into_inner()) = Some(fire);
    }

    fn armed(&self) -> std::sync::MutexGuard<'_, HashMap<String, Armed>> {
        self.armed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 有任务挂着的插件：算在用。
    pub fn used(&self) -> HashSet<String> {
        (self.armed().values())
            .map(|one| one.on.plugin.clone())
            .collect()
    }

    fn trouble(&self) -> std::sync::MutexGuard<'_, HashMap<String, RpcError>> {
        self.trouble.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 各个任务的触发器没交成、盯不了的原因（任务的编号 → 一句话）；好着的、没挂的不在里面。
    pub fn errors(&self) -> HashMap<String, String> {
        let errors = (self.errors.lock().unwrap_or_else(|e| e.into_inner())).clone();
        (self.trouble().iter())
            .chain(&errors)
            .map(|(key, err)| (key.clone(), err.said()))
            .collect()
    }

    /// 隔一阵补一遍：正在对的不等它，刚才没起来的插件过一阵再试。
    pub fn recheck(&self, plugins: &Plugins) {
        if let Ok(_syncing) = self.syncing.try_lock() {
            self.compare(plugins, |plugin| plugins.resting(plugin));
        }
    }

    /// 任务改了：把要盯的和已经交给插件的对一遍。
    pub fn sync(&self, plugins: &Plugins) {
        let _syncing = self.syncing.lock().unwrap_or_else(|e| e.into_inner());
        self.compare(plugins, |_| false);
    }

    /// `skip`：现在不去起的插件，它没交成的原因照留。
    fn compare(&self, plugins: &Plugins, skip: impl Fn(&str) -> bool) {
        let wanted = match self
            .source
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            Some(source) => source(),
            None => return,
        };
        // 不要了的、参数变了的：撤
        let stale: Vec<(String, Armed)> = (self.armed())
            .extract_if(|key, one| {
                !(wanted.iter()).any(|want| want.key == *key && want.on == one.on)
            })
            .collect();
        for (key, one) in stale {
            self.trouble().remove(&key);
            // 插件没起着的不用撤：起来以后只交现在要的
            if plugins.instance(&one.on.plugin) == Some(one.instance)
                && let Ok(running) = plugins.get(&one.on.plugin)
            {
                let _ = running.call::<Value>("trigger.unwatch", TriggerUnwatch { key });
            }
        }
        let kinds = plugins.triggers();
        let mut errors = HashMap::new();
        for want in wanted {
            if skip(&want.on.plugin) {
                let kept = self.errors.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(err) = kept.get(&want.key) {
                    errors.insert(want.key, err.clone());
                }
                continue;
            }
            let running = match plugins.get(&want.on.plugin) {
                Ok(running) => running,
                Err(err) => {
                    self.armed().remove(&want.key);
                    errors.insert(want.key, err);
                    continue;
                }
            };
            let instance = running.instance;
            if (self.armed().get(&want.key)).is_some_and(|one| one.instance == instance) {
                continue;
            }
            // 没填的写上清单里的默认值
            let kind = (kinds.iter())
                .find(|one| one.plugin == want.on.plugin && one.id == want.on.trigger);
            let watch = TriggerWatch {
                key: want.key.clone(),
                trigger: want.on.trigger.clone(),
                params: match kind {
                    Some(kind) => form::filled(&kind.fields, &want.on.params),
                    None => want.on.params.clone(),
                },
            };
            // 换了一个进程、换了参数：以前说的不算了
            self.trouble().remove(&want.key);
            // 先记上再交：它一盯上就报的也算数
            let armed = Armed {
                on: want.on,
                instance,
            };
            self.armed().insert(want.key.clone(), armed);
            if let Err(err) = running.call::<Value>("trigger.watch", &watch) {
                self.armed().remove(&want.key);
                errors.insert(want.key, err);
            }
        }
        *self.errors.lock().unwrap_or_else(|e| e.into_inner()) = errors;
    }

    /// 插件报的取出来，交给定时任务。
    pub fn poll(&self, plugins: &Plugins) {
        self.hand(plugins.take_triggers());
    }

    /// 插件说的一件件办：该运行了的叫任务，盯不了了的记下原因。不是现在盯着的（撤了以后才到的）不理。
    pub fn hand(&self, news: Vec<(String, TriggerNews)>) {
        for (plugin, news) in news {
            let key = match &news {
                TriggerNews::Fired(fired) => &fired.key,
                TriggerNews::State(state) => &state.key,
            };
            let known = (self.armed().get(key)).is_some_and(|one| one.on.plugin == plugin);
            match news {
                _ if !known => {}
                TriggerNews::Fired(fired) => {
                    let fire = self.fire.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(fire) = fire.as_ref() {
                        fire(&fired);
                    }
                }
                TriggerNews::State(state) => {
                    let mut trouble = self.trouble();
                    match state.error {
                        Some(error) => trouble.insert(state.key, error),
                        None => trouble.remove(&state.key),
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::TriggerState;
    use serde_json::json;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn 挂了触发器的任务交给插件盯_文件变了叫到任务_不要了就撤() {
        let plugins = Arc::new(Plugins::default());
        let triggers = Triggers::default();
        let dir = std::env::temp_dir().join(format!("kuaid-triggers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let on = |path: &std::path::Path| On {
            plugin: "triggers-official".into(),
            trigger: "file".into(),
            params: [("path".to_string(), json!(path.to_string_lossy()))].into(),
        };
        let wanted: Arc<Mutex<Vec<(String, On)>>> = Arc::default();
        let source = wanted.clone();
        triggers.set_source(Box::new(move || {
            (source.lock().unwrap().iter())
                .map(|(key, on)| Want {
                    key: key.clone(),
                    on: on.clone(),
                })
                .collect()
        }));
        let fired: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let got = fired.clone();
        triggers.set_fire(Box::new(move |TriggerFired { key, summary, .. }| {
            got.lock()
                .unwrap()
                .push((key.to_string(), summary.to_string()));
        }));
        // 没有的路径：交不成，记下原因
        *wanted.lock().unwrap() = vec![
            ("k1".to_string(), on(&dir)),
            ("k2".to_string(), on(&dir.join("none"))),
        ];
        triggers.sync(&plugins);
        let errors = triggers.errors();
        assert!(!errors.contains_key("k1") && errors["k2"].starts_with("路径不存在"));
        {
            let _lang = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::En));
            assert!(triggers.errors()["k2"].starts_with("Path not found"));
        }
        assert_eq!(triggers.used(), ["triggers-official".to_string()].into());

        // 盯上以后说盯不了了、又好了；不是它盯着的不理
        let state = |plugin: &str, key: &str, error: Option<RpcError>| {
            let state = TriggerState {
                key: key.into(),
                error,
            };
            triggers.hand(vec![(plugin.to_string(), TriggerNews::State(state))]);
        };
        let gone = || Some(RpcError::other("连不上").en("Unreachable"));
        state("triggers-official", "k1", gone());
        state("other", "k1", None);
        state("triggers-official", "k9", gone());
        let errors = triggers.errors();
        assert_eq!((errors.len(), errors["k1"].as_str()), (2, "连不上"));
        triggers.sync(&plugins);
        assert!(triggers.errors().contains_key("k1"));
        state("triggers-official", "k1", None);
        assert!(!triggers.errors().contains_key("k1"));

        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while fired.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
            triggers.poll(&plugins);
        }
        assert_eq!(
            *fired.lock().unwrap(),
            [("k1".to_string(), "a.txt".to_string())]
        );

        // 不要了：撤掉，再改不叫
        wanted.lock().unwrap().clear();
        triggers.sync(&plugins);
        assert!(triggers.used().is_empty());
        std::fs::write(dir.join("a.txt"), "2").unwrap();
        std::thread::sleep(Duration::from_secs(5));
        triggers.poll(&plugins);
        assert_eq!(fired.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
