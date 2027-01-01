//! 「插件」管理页：装着的（`plugin.list`）和插件库的目录（`plugin.store.list`）合在一起，画成什么由公用层算
//! （[`fr_front::store`]）。一台主机一份、一直留着：离开那一页，正在装的接着装，回来还看得到。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::library::{Intro, ListAsk, Listing, ShotAsk, ShowAsk};
use fr_core::plugins::{Named, Plugins, Source, Spread, Using, method};
use fr_core::protocol::CAP_PLUGIN_AUTO;
use fr_core::store::Op;
use fr_core::tf;
use fr_front::batch::{Batch, BatchConfirm, BatchPick};
use fr_front::store::{
    self, InstalledView, IntroView, StoreAsk, StoreHere, StoreLayouts, StoreView, StoreWork,
};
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
    /// 读的路上插件源加了、移除了：那一份里没有，读完再要一遍
    again: bool,
    works: Vec<StoreWork>,
    /// 批量装、启用
    batch: Batch,
    /// 说明和更新记录，照「名字 插件源 版本」记着；读不到的是原因
    intros: HashMap<String, Result<Intro, String>>,
}

/// 只要主机手上的，不等它去读。
const KEPT: ListAsk = ListAsk {
    query: String::new(),
    refresh: false,
    kept: true,
};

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

/// 一张配图。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StorePicture {
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

/// 插件库的摆法：`saved` 是存着的，没存过是空的。
#[uniffi::export]
pub fn store_layouts(saved: String) -> StoreLayouts {
    store::layouts(&saved)
}

impl State {
    /// 开始装、开始更新一个；已经在做的回 false。
    fn begin(&mut self, work: StoreWork) -> bool {
        let busy = |one: &StoreWork| one.name == work.name && one.error.is_empty();
        if self.works.iter().any(busy) {
            return false;
        }
        self.settle(&work.name, None);
        self.works.push(work);
        true
    }

    /// 装完、更新完：没成的留着原因。
    fn settle(&mut self, name: &str, failed: Option<StoreWork>) {
        self.works.retain(|work| work.name != name);
        self.works.extend(failed);
    }

    /// 内容换了一份的回 true。没读成的留着上次的，写上原因。
    fn take(&mut self, got: Result<Listing, String>) -> bool {
        match got {
            Ok(listing) => {
                let fresh = listing.moved(self.listing.as_ref());
                self.listing = Some(listing);
                fresh
            }
            Err(error) => {
                self.listing.get_or_insert_default().fail(&error);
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

    /// 说明读到了、没读成。
    fn told(&mut self, key: String, got: Result<Intro, String>) {
        if got.is_ok() || !matches!(self.intros.get(&key), Some(Ok(_))) {
            self.intros.insert(key, got);
        }
    }

    /// 装着的，加上正在更新的、更新没成的。
    fn installed(&self) -> Option<PluginList> {
        let plugins = self.plugins.as_ref()?;
        let mut list = plugin_list(plugins);
        for line in &mut list.plugins {
            let own = plugins.plugins.iter().find(|one| one.name == line.name);
            let mut works = self.works.iter().filter(|work| work.update);
            let Some(work) = works.find(|work| work.name == line.name && !work.past(own)) else {
                continue;
            };
            match work.error.as_str() {
                "" => line.working = tr("正在更新…").to_string(),
                err => line.failed = tf!("更新失败：{err}", err),
            }
        }
        Some(list)
    }

    fn intro_key(&self, name: &str, source: &str) -> String {
        let plugins = self.plugins.iter().flat_map(|all| &all.plugins);
        let version = plugins.into_iter().find(|one| one.name == name);
        let version = version.map_or("", |one| one.version.as_str());
        format!("{name} {source} {version}")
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

    /// 装、更新一个：别的按钮不用等它。没成的原因写在那一行。`source` 见 [`StoreWork::source`]。
    fn work(&self, name: String, source: String, method: &str, params: Value) {
        let work = StoreWork {
            name,
            source,
            update: method == method::UPDATE,
            error: String::new(),
        };
        if self.change(|state| state.begin(work.clone())) {
            self.carry(work, method, params);
        }
    }

    /// 开始了的做完。
    fn carry(&self, work: StoreWork, method: &str, params: Value) {
        let got = self.run(method, params);
        let failed = got.err().map(|err| StoreWork {
            error: err.to_string(),
            ..work.clone()
        });
        self.change(|state| state.settle(&work.name, failed));
    }

    /// 读一遍插件库；没读成的回原因。
    fn shelf(&self, ask: ListAsk) -> Result<Listing, String> {
        let got = (self.conn()).and_then(|conn| runtime().block_on(conn.plugin_store(&ask)));
        got.map_err(|err| format!("{err:#}"))
    }

    /// 来源加了、移除了：主机手上已经是新的，要过来。
    fn moved(&self) {
        self.change(|state| state.again |= state.reading);
        let got = self.shelf(KEPT);
        if self.change(|state| state.take(got)) {
            let _ = self.refresh();
        }
    }

    /// 批量接着做：一个一个发，到等确认、做完为止。
    fn drive(&self) {
        let next = || {
            self.change(|state| {
                let none = Plugins::default();
                let plugins = state.plugins.as_ref().unwrap_or(&none);
                state.batch.next(plugins)
            })
        };
        while let Some(call) = next() {
            let error = (self.run(call.method, call.params).err())
                .map_or(String::new(), |err| err.to_string());
            self.change(|state| state.batch.done(&error));
        }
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

    /// 读插件库；`now` 是让主机马上再去取一遍，不然由它定。没读成的写在内容里。头一次先画主机手上的，再照常
    /// 读：有的插件源很慢。
    pub fn read(&self, now: bool) {
        let begun = self.change(|state| !std::mem::replace(&mut state.reading, true));
        if !begun {
            return;
        }
        let first = self.state.lock().unwrap().listing.is_none();
        if first && let Ok(listing) = self.shelf(KEPT) {
            self.change(|state| state.listing.get_or_insert(listing).sources.len());
        }
        let mut got = self.shelf(ListAsk {
            refresh: now,
            ..ListAsk::default()
        });
        while std::mem::take(&mut self.state.lock().unwrap().again) {
            got = self.shelf(KEPT);
        }
        let fresh = self.change(|state| {
            state.reading = false;
            state.take(got)
        });
        // 内容换了一份：装着的有没有新版，主机照它又看了一遍
        if fresh {
            let _ = self.refresh();
        }
    }

    /// 在「来源」页加了、移除了来源以后叫一次。
    pub fn sources_changed(&self) {
        self.moved();
    }

    /// 插件库画成什么；目录还没读到过是空的。`source` 是选着的插件源（地址，空的是全部），`zone` 是比世界时
    /// 早几分钟。
    pub fn view(&self, query: String, tag: String, source: String, zone: i32) -> Option<StoreView> {
        let here = self.here(zone);
        let state = self.state.lock().unwrap();
        let (listing, none) = (state.listing.as_ref()?, Plugins::default());
        let plugins = state.plugins.as_ref().unwrap_or(&none);
        let works = &state.works;
        let mut view = store::store_view(listing, plugins, works, &here, &query, &tag, &source);
        (state.batch).store(&mut view, listing, plugins, works, &here);
        Some(view)
    }

    /// 「已安装」列出哪几个；列表还没读到过是空的。
    pub fn installed_view(&self, query: String, tag: String) -> Option<InstalledView> {
        let here = self.here(0);
        let state = self.state.lock().unwrap();
        let (plugins, empty) = (state.plugins.as_ref()?, Listing::default());
        let listing = state.listing.as_ref().unwrap_or(&empty);
        let mut view = store::installed_view(plugins, &query, &tag);
        (state.batch).installed(&mut view, listing, plugins, &state.works, &here);
        Some(view)
    }

    /// 取一张配图（`StoreShot` 的 `source`、`id`）：要联网，头一次慢。取不到的画占位，不用提示。`id` 一样就是
    /// 同一张，照它存。
    pub fn shot(&self, source: String, id: String) -> Result<StorePicture, CoreError> {
        let ask = ShotAsk { source, id };
        let (info, bytes) = runtime().block_on(self.conn()?.plugin_shot(&ask))?;
        Ok(StorePicture {
            mime: info.mime,
            width: info.width,
            height: info.height,
            bytes,
        })
    }

    /// 点了一个的勾选框；`source` 是那一行的，「已安装」里的给空的。
    pub fn toggle(&self, name: String, source: String) {
        self.change(|state| state.batch.toggle(&name, &source));
    }

    /// 「全选」：`rest` 是那一条的 `rest`。
    pub fn pick(&self, rest: Vec<BatchPick>) {
        self.change(|state| state.batch.pick(&rest));
    }

    /// 「取消选择」。
    pub fn unpick(&self) {
        self.change(|state| state.batch.clear());
    }

    /// 关掉做完以后的那一条。
    pub fn batch_shut(&self) {
        self.change(|state| state.batch.shut());
    }

    /// 做勾着的：`enable` 是「安装并启用…」「启用…」，不是的是「仅安装」。到等确认（[`Self::batch_confirm`]）、做完才
    /// 返回。
    pub fn batch_start(&self, enable: bool) {
        let here = self.here(0);
        self.change(|state| {
            let (none, empty) = (Plugins::default(), Listing::default());
            let listing = state.listing.as_ref().unwrap_or(&empty);
            let plugins = state.plugins.as_ref().unwrap_or(&none);
            (state.batch).start(enable, listing, plugins, &state.works, &here);
        });
        self.drive();
    }

    /// 等着确认的框；没有是空的。
    pub fn batch_confirm(&self) -> Option<BatchConfirm> {
        self.state.lock().unwrap().batch.confirm().cloned()
    }

    /// 点了确认框里的「启用」：做完才返回。
    pub fn batch_agree(&self) {
        self.change(|state| state.batch.agree());
        self.drive();
    }

    /// 关掉了确认框：装上的留着，不启用。
    pub fn batch_refuse(&self) {
        self.change(|state| state.batch.refuse());
    }

    /// 读插件源 `source`（空的先看装着的）里插件 `name` 的说明和更新记录：读过的先画着，没读成也留着。
    pub fn read_intro(&self, name: String, source: String) {
        let key = self.state.lock().unwrap().intro_key(&name, &source);
        let got = (self.conn())
            .and_then(|conn| runtime().block_on(conn.plugin_intro(&ShowAsk { name, source })))
            .map_err(|err| format!("{err:#}"));
        self.change(|state| state.told(key, got));
    }

    /// 插件源 `source`（空的先看装着的）里插件 `name` 的介绍；插件库里没有、也没装着是空的。
    pub fn intro(&self, name: String, source: String, zone: i32) -> Option<StoreIntro> {
        let here = self.here(zone);
        let state = self.state.lock().unwrap();
        let (none, empty) = (Plugins::default(), Listing::default());
        let plugins = state.plugins.as_ref().unwrap_or(&none);
        let got = state.intros.get(&state.intro_key(&name, &source));
        let view = store::intro_view(
            &name,
            &source,
            state.listing.as_ref().unwrap_or(&empty),
            plugins,
            &state.works,
            &here,
            got.and_then(|got| got.as_ref().ok()),
        )?;
        let installed = view.installed;
        Some(StoreIntro {
            view,
            waiting: got.is_none(),
            error: (got.and_then(|got| got.as_ref().err()))
                .cloned()
                .unwrap_or_default(),
            line: (state.installed().filter(|_| installed))
                .and_then(|all| all.plugins.into_iter().find(|line| line.name == name)),
        })
    }

    /// 装插件源 `source` 里的 `name`。
    pub fn install(&self, name: String, source: String) {
        let ask = Source {
            store: name.clone(),
            source: source.clone(),
            ..Source::default()
        };
        self.work(name, source, method::ADD, json!(ask));
    }

    pub fn update(&self, name: String) {
        let ask = Source {
            name: name.clone(),
            ..Source::default()
        };
        self.work(name, String::new(), method::UPDATE, json!(ask));
    }

    /// 有新版的几个。
    pub fn newer(&self) -> Vec<String> {
        let plugins = self.installed().map(|list| list.plugins);
        (plugins.into_iter().flatten())
            .filter(|line| line.update && !line.newer.is_empty())
            .map(|line| line.name)
            .collect()
    }

    /// 一起更新 `names` 之前要不要先问：有要断开的连接才问。
    pub fn ask_all(&self, names: Vec<String>) -> Option<StoreAsk> {
        let items = names.iter().flat_map(|name| self.using(name).items);
        let using = Using {
            items: items.collect(),
        };
        store::store_ask_all(names.len() as u32, &using)
    }

    /// 一起更新，一个一个来；没成的原因写在各自那一行。
    pub fn update_all(&self, names: Vec<String>) {
        let work = |name: &String| StoreWork {
            name: name.clone(),
            update: true,
            ..StoreWork::default()
        };
        let mine: Vec<String> = (names.into_iter())
            .filter(|name| self.change(|state| state.begin(work(name))))
            .collect();
        for name in mine {
            let ask = Source {
                name: name.clone(),
                ..Source::default()
            };
            self.carry(work(&name), method::UPDATE, json!(ask));
        }
    }

    /// 自动更新开着没有（各台共用）；主机的版本旧、没连着是 None。
    pub fn auto(&self) -> Option<bool> {
        let able = self.conn().is_ok_and(|conn| conn.can(CAP_PLUGIN_AUTO));
        let inner = self.inner.upgrade().filter(|_| able)?;
        inner.read_board(&self.host, |board| !board.store().plugin_auto_off)
    }

    pub fn set_auto(&self, on: bool) -> Result<(), CoreError> {
        runtime().block_on((self.conn()?).state_apply(vec![Op::SetPluginAuto { on }]))?;
        self.change(|_| ());
        Ok(())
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

    /// 改成用在这几台（`span`：[`fr_core::span::Span`] 的 JSON，来自 [`Core::host_picked`](crate::app::Core::host_picked)）。
    pub fn spread(&self, name: String, span: String) -> Result<(), CoreError> {
        let span = serde_json::from_str(&span).unwrap_or_default();
        self.run(method::SPAN, json!(Spread { name, span }))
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
    use fr_core::library::{OFFICIAL, Origin};

    fn listing(fetched: u64) -> Listing {
        Listing {
            sources: vec![Origin {
                url: OFFICIAL.into(),
                official: true,
                fetched,
                ..Origin::default()
            }],
            ..Listing::default()
        }
    }

    fn work(name: &str, update: bool) -> StoreWork {
        StoreWork {
            name: name.into(),
            update,
            ..StoreWork::default()
        }
    }

    #[test]
    fn 目录换了一份才要再读装着的_没读成的留着上次的() {
        let mut state = State::default();
        assert!(state.take(Ok(listing(1))));
        assert!(!state.take(Ok(listing(1))));
        assert!(!state.take(Err("连不上".into())));
        let kept = &state.listing.as_ref().unwrap().sources[0];
        assert_eq!((kept.fetched, kept.error.as_str()), (1, "连不上"));
        assert!(state.take(Ok(listing(2))));
        // 一次也没读成过
        let mut state = State::default();
        assert!(!state.take(Err("连不上".into())));
        assert_eq!(state.listing.unwrap().sources[0].error, "连不上");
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
    fn 说明每次都换成新读到的_没读成的留着上次的() {
        let mut state = State::default();
        let key = state.intro_key("todo", "");
        let intro = |text: &str| Intro {
            readme: text.into(),
            ..Intro::default()
        };
        state.told(key.clone(), Err("连不上".into()));
        assert!(state.intros[&key].is_err());
        for text in ["旧的", "新的"] {
            state.told(key.clone(), Ok(intro(text)));
        }
        state.told(key.clone(), Err("连不上".into()));
        assert_eq!(state.intros[&key].as_ref().unwrap().readme, "新的");
    }

    #[test]
    fn 正在装的不重复装_没成的能再来一次() {
        let mut state = State::default();
        assert!(state.begin(work("todo", false)));
        assert!(!state.begin(work("todo", false)));
        assert!(state.begin(work("telnet", true)));
        state.settle(
            "todo",
            Some(StoreWork {
                error: "没成".into(),
                ..work("todo", false)
            }),
        );
        assert_eq!(state.works.len(), 2);
        assert!(state.begin(work("todo", false)));
        state.settle("todo", None);
        assert_eq!(state.works.len(), 1);
    }
}
