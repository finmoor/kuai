//! 「插件」管理页：装着的（`plugin.list`）和插件库的目录（`plugin.store.list`）合在一起，画成什么由公用层算
//! （[`fr_front::store`]）。一台主机一份、一直留着：离开那一页，正在装的接着装，回来还看得到。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::library::{Intro, Listing};
use fr_core::plugins::{Named, Plugins, Source, Using, method};
use fr_core::tf;
use fr_front::store::{self, IntroView, StoreAsk, StoreHere, StoreView, StoreWork};
use serde_json::{Value, json};

use crate::app::{Core, CoreError, Inner};
use crate::plugins::{PluginLine, PluginList, plugin_list};
use crate::ssh::runtime;

/// 界面实现：内容变了，重新要一遍来画。
#[uniffi::export(with_foreign)]
pub trait StoreListener: Send + Sync {
    fn changed(&self);
}

#[derive(uniffi::Object)]
pub struct PluginStore {
    inner: Weak<Inner>,
    host: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    listener: Option<Arc<dyn StoreListener>>,
    /// 还没读到过的是 None
    plugins: Option<Plugins>,
    /// 做完过几个改动
    changes: u64,
    listing: Option<Listing>,
    /// 正在读目录
    reading: bool,
    works: Vec<StoreWork>,
    /// 说明和更新记录，照「名字 版本」记着；读不到的是原因
    intros: HashMap<String, Result<Intro, String>>,
}

/// 一个插件的介绍。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StoreIntro {
    pub view: IntroView,
    /// 说明还没读到
    pub waiting: bool,
    /// 说明读不到的原因
    pub error: String,
    /// 装着的：「设置」「停用」这些照它
    pub line: Option<PluginLine>,
}

impl State {
    /// 开始装、开始更新 `name`；已经在做的回 false。
    fn begin(&mut self, name: &str, update: bool) -> bool {
        let busy = |work: &StoreWork| work.name == name && work.error.is_empty();
        if self.works.iter().any(busy) {
            return false;
        }
        self.settle(name, None);
        self.works.push(StoreWork {
            name: name.to_string(),
            update,
            error: String::new(),
        });
        true
    }

    /// 装完、更新完：没成的留着原因。
    fn settle(&mut self, name: &str, failed: Option<StoreWork>) {
        self.works.retain(|work| work.name != name);
        self.works.extend(failed);
    }

    /// 目录换了一份的回 true。没读成的留着上次的内容，写上原因。
    fn take(&mut self, got: Result<Listing, String>) -> bool {
        self.reading = false;
        let last = self.listing.as_ref().map(|listing| listing.fetched);
        match got {
            Ok(listing) => {
                let fresh = last != Some(listing.fetched);
                self.listing = Some(listing);
                fresh
            }
            Err(error) => {
                self.listing.get_or_insert_default().error = error;
                false
            }
        }
    }

    /// 读到了装着的，开始读的时候做完过 `changes` 个改动。读的时候又做完了的不用它：可能是改之前的，返回 false。
    fn listed(&mut self, changes: u64, plugins: Plugins) -> bool {
        let same = changes == self.changes;
        if same {
            self.plugins = Some(plugins);
        }
        same
    }

    /// 装着的，加上正在更新的、更新没成的。
    fn installed(&self) -> Option<PluginList> {
        let mut list = plugin_list(self.plugins.as_ref()?.view());
        for line in &mut list.plugins {
            let mut works = self.works.iter().filter(|work| work.update);
            let Some(work) = works.find(|work| work.name == line.name) else {
                continue;
            };
            match work.error.as_str() {
                "" => line.working = tr("正在更新…").to_string(),
                err => line.failed = tf!("更新失败：{err}", err),
            }
        }
        Some(list)
    }

    fn intro_key(&self, name: &str) -> String {
        let plugins = self.plugins.iter().flat_map(|all| &all.plugins);
        let version = plugins.into_iter().find(|one| one.name == name);
        format!("{name} {}", version.map_or("", |one| one.version.as_str()))
    }
}

impl PluginStore {
    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let (got, listener) = {
            let mut state = self.state.lock().unwrap();
            let got = change(&mut state);
            (got, state.listener.clone())
        };
        if let Some(listener) = listener {
            listener.changed();
        }
        got
    }

    fn conn(&self) -> anyhow::Result<Arc<Connection>> {
        let conn = (self.inner.upgrade()).and_then(|inner| inner.conn_of(&self.host));
        conn.ok_or_else(|| anyhow::anyhow!(tr("主机未连接")))
    }

    fn plugins(&self, method: &str, params: Value) -> anyhow::Result<Plugins> {
        runtime().block_on(self.conn()?.plugins(method, params))
    }

    /// 让主机做一个改动（回的是改完以后的整份）；出错的再读一遍。
    fn run(&self, method: &str, params: Value) -> Result<(), CoreError> {
        match self.plugins(method, params) {
            Ok(plugins) => {
                self.change(|state| {
                    state.changes += 1;
                    state.plugins = Some(plugins);
                });
                Ok(())
            }
            Err(err) => {
                let _ = self.refresh();
                Err(err.into())
            }
        }
    }

    /// 装、更新一个：别的按钮不用等它。没成的原因写在那一行。
    fn work(&self, name: String, update: bool, method: &str, params: Value) {
        if !self.change(|state| state.begin(&name, update)) {
            return;
        }
        let got = self.run(method, params);
        let failed = got.err().map(|err| StoreWork {
            name: name.clone(),
            update,
            error: err.to_string(),
        });
        self.change(|state| state.settle(&name, failed));
    }

    fn here(&self, zone: i32) -> StoreHere {
        let conn = self.conn().ok();
        StoreHere {
            os: conn.map_or(String::new(), |conn| conn.hello.os.clone()),
            now: fr_front::board::now_ms(),
            zone,
        }
    }

    /// 插件 `name` 现在开着的；问不到当作没有。
    fn using(&self, name: &str) -> Using {
        (self
            .conn()
            .and_then(|conn| runtime().block_on(conn.plugin_using(name))))
        .unwrap_or_default()
    }
}

#[uniffi::export]
impl PluginStore {
    /// 变了的告诉 `listener`：一台主机只有一个，后来的换掉先来的。
    pub fn watch(&self, listener: Arc<dyn StoreListener>) {
        self.state.lock().unwrap().listener = Some(listener);
    }

    /// 装着的；还没读到过是空的。
    pub fn installed(&self) -> Option<PluginList> {
        self.state.lock().unwrap().installed()
    }

    /// 读装着的（主机顺带核对一遍各个插件的文件变没变）。
    pub fn refresh(&self) -> Result<(), CoreError> {
        loop {
            let changes = self.state.lock().unwrap().changes;
            let plugins = self.plugins(method::LIST, json!({}))?;
            if self.change(|state| state.listed(changes, plugins)) {
                return Ok(());
            }
        }
    }

    /// 正在读目录。
    pub fn reading(&self) -> bool {
        self.state.lock().unwrap().reading
    }

    /// 读插件库的目录；`now` 是让主机马上再去取一遍，不然由它定。没读成的写在内容里。
    pub fn read(&self, now: bool) {
        let begun = self.change(|state| !std::mem::replace(&mut state.reading, true));
        if !begun {
            return;
        }
        let got = (self.conn()).and_then(|conn| runtime().block_on(conn.plugin_store(now)));
        // 目录换了一份：装着的有没有新版，主机照它又看了一遍
        if self.change(|state| state.take(got.map_err(|err| format!("{err:#}")))) {
            let _ = self.refresh();
        }
    }

    /// 插件库画成什么；目录还没读到过是空的。`zone` 是比世界时早几分钟。
    pub fn view(&self, query: String, tag: String, zone: i32) -> Option<StoreView> {
        let here = self.here(zone);
        let state = self.state.lock().unwrap();
        let none = Plugins::default();
        Some(store::store_view(
            state.listing.as_ref()?,
            state.plugins.as_ref().unwrap_or(&none),
            &state.works,
            &here,
            &query,
            &tag,
        ))
    }

    /// 读插件 `name` 的说明和更新记录；读过这一版的不再读。
    pub fn read_intro(&self, name: String) {
        let key = {
            let state = self.state.lock().unwrap();
            let key = state.intro_key(&name);
            if matches!(state.intros.get(&key), Some(Ok(_))) {
                return;
            }
            key
        };
        let got = (self.conn())
            .and_then(|conn| runtime().block_on(conn.plugin_intro(&name)))
            .map_err(|err| format!("{err:#}"));
        self.change(|state| state.intros.insert(key, got));
    }

    /// 插件 `name` 的介绍；插件库里没有、也没装着是空的。
    pub fn intro(&self, name: String, zone: i32) -> Option<StoreIntro> {
        let here = self.here(zone);
        let state = self.state.lock().unwrap();
        let (none, empty) = (Plugins::default(), Listing::default());
        let plugins = state.plugins.as_ref().unwrap_or(&none);
        let got = state.intros.get(&state.intro_key(&name));
        let view = store::intro_view(
            &name,
            state.listing.as_ref().unwrap_or(&empty),
            plugins,
            &state.works,
            &here,
            got.and_then(|got| got.as_ref().ok()),
        )?;
        Some(StoreIntro {
            view,
            waiting: got.is_none(),
            error: (got.and_then(|got| got.as_ref().err()))
                .cloned()
                .unwrap_or_default(),
            line: (state.installed())
                .and_then(|all| all.plugins.into_iter().find(|line| line.name == name)),
        })
    }

    /// 装插件库里的 `name`。
    pub fn install(&self, name: String) {
        let ask = Source {
            store: name.clone(),
            ..Source::default()
        };
        self.work(name, false, method::ADD, json!(ask));
    }

    pub fn update(&self, name: String) {
        let ask = Source {
            name: name.clone(),
            ..Source::default()
        };
        self.work(name, true, method::UPDATE, json!(ask));
    }

    /// 安装：`source` 是主机上的目录或 git 地址。装上是「未确认」。
    pub fn add(&self, source: String) -> Result<(), CoreError> {
        let ask = Source {
            source,
            ..Source::default()
        };
        self.run(method::ADD, json!(ask))
    }

    /// 启用：`digest` 是确认的那一份。
    pub fn enable(&self, name: String, digest: String) -> Result<(), CoreError> {
        let ask = Named {
            name,
            digest,
            ..Named::default()
        };
        self.run(method::ENABLE, json!(ask))
    }

    pub fn disable(&self, name: String) -> Result<(), CoreError> {
        let ask = Named {
            name,
            ..Named::default()
        };
        self.run(method::DISABLE, json!(ask))
    }

    /// 卸载；`data`：连它存过的数据一起删。
    pub fn remove(&self, name: String, data: bool) -> Result<(), CoreError> {
        let ask = Named {
            name,
            data,
            ..Named::default()
        };
        self.run(method::REMOVE, json!(ask))
    }

    /// 「检查更新」：马上看一次各个来源。
    pub fn outdated(&self) -> Result<(), CoreError> {
        self.run(method::OUTDATED, json!({}))
    }

    /// 更新（`update`）、停用（`disable`）前要不要先问：有正在使用的才问。
    pub fn ask(&self, name: String, what: String) -> Option<StoreAsk> {
        let using = self.using(&name);
        let state = self.state.lock().unwrap();
        store::store_ask(state.plugins.as_ref()?, &name, &what, &using)
    }

    /// 卸载会断开、关闭哪些；没有正在使用的是空的。
    pub fn closes(&self, name: String) -> String {
        store::using_text(&self.using(&name))
    }
}

#[uniffi::export]
impl Core {
    /// 主机 `host` 的「插件」管理页。
    pub fn plugin_store(&self, host: String) -> Arc<PluginStore> {
        let mut stores = self.inner.stores.lock().unwrap();
        let store = stores.entry(host.clone()).or_insert_with(|| {
            Arc::new(PluginStore {
                inner: Arc::downgrade(&self.inner),
                host,
                state: Mutex::default(),
            })
        });
        store.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(fetched: u64) -> Listing {
        Listing {
            fetched,
            ..Listing::default()
        }
    }

    #[test]
    fn 目录换了一份才要再读装着的_没读成的留着上次的() {
        let mut state = State::default();
        assert!(state.take(Ok(listing(1))));
        assert!(!state.take(Ok(listing(1))));
        assert!(!state.take(Err("连不上".into())));
        let kept = state.listing.as_ref().unwrap();
        assert_eq!((kept.fetched, kept.error.as_str()), (1, "连不上"));
        assert!(state.take(Ok(listing(2))));
        // 一次也没读成过
        let mut state = State::default();
        assert!(!state.take(Err("连不上".into())));
        assert_eq!(state.listing.unwrap().error, "连不上");
    }

    #[test]
    fn 读装着的时候做完了改动_读到的不用() {
        let mut state = State::default();
        assert!(state.listed(0, Plugins::default()));
        (state.changes, state.plugins) = (1, None);
        assert!(!state.listed(0, Plugins::default()));
        assert!(state.plugins.is_none());
        assert!(state.listed(1, Plugins::default()));
    }

    #[test]
    fn 正在装的不重复装_没成的能再来一次() {
        let mut state = State::default();
        assert!(state.begin("todo", false));
        assert!(!state.begin("todo", false));
        assert!(state.begin("telnet", true));
        state.settle(
            "todo",
            Some(StoreWork {
                name: "todo".into(),
                update: false,
                error: "没成".into(),
            }),
        );
        assert_eq!(state.works.len(), 2);
        assert!(state.begin("todo", false));
        state.settle("todo", None);
        assert_eq!(state.works.len(), 1);
    }
}
