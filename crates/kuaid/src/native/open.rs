//! 插件里开着的东西（压缩包、连接、网页……）：各有一个 `key`（kuaid 起的，发给插件的 `*.open` 里带着）。
//! 有开着的插件不算闲。插件退出了、又起来的，照原来的 `key` 重发 `*.open`，带 `again`：要一直开着的
//! （[`Held::on_restart`]）马上重发，别的下次用到时再发（[`Held::again`]）。

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};

use fr_core::i18n::tr;
use fr_core::offers::Client;
use fr_core::plugins::{Up, UsingItem, ViewNow, WebPage};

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
    /// 见 [`Held::apart`]
    apart: bool,
    /// 开在插件的哪一个进程里；还没开成是 0
    instance: u64,
    reopen: Option<Reopen>,
    /// 正在重发
    busy: bool,
    /// 开的是网页：在哪
    web: Option<WebPage>,
    /// 等着看网页在哪的（网关），见 [`Opens::follow`]
    followers: Vec<mpsc::Sender<WebPage>>,
    /// 连着没有，断开的原因
    state: (Up, String),
    /// 打开它的那一头等着看有没有变，见 [`Held::watch`]
    watcher: Option<mpsc::Sender<ViewNow>>,
}

impl Entry {
    /// 插件停一下就断了：连接、打开着的文件。页面、面板自己会重新打开，在单独的进程里的不受影响。
    fn fragile(&self) -> bool {
        !self.apart && !["page", "panel"].contains(&self.kind)
    }

    /// 命令行看过的压缩包：看一眼就走了，留着只为下次快。
    fn glanced(&self) -> bool {
        self.kind == "files" && self.client == Some(Client::Cli)
    }

    /// 换成这样。`None` 的不变。
    fn show(&mut self, key: &str, web: Option<WebPage>, state: Option<(Up, String)>) {
        let web = web.filter(|web| self.web.as_ref() != Some(web));
        let state = state.filter(|state| self.state != *state);
        if web.is_none() && state.is_none() {
            return;
        }
        if let Some(web) = web {
            (self.followers).retain(|follower| follower.send(web.clone()).is_ok());
            self.web = Some(web);
        }
        if let Some(state) = state {
            self.state = state;
        }
        if let Some(watcher) = &self.watcher {
            let _ = watcher.send(self.now(key));
        }
    }

    fn now(&self, key: &str) -> ViewNow {
        let (state, text) = self.state.clone();
        ViewNow {
            view: key.to_string(),
            web: self.web.clone().unwrap_or_default(),
            state,
            text,
        }
    }
}

/// 登记着的一样；丢掉就是关了。
pub struct Held {
    opens: Opens,
    pub key: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release();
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
            apart: false,
            instance: 0,
            reopen: None,
            busy: false,
            web: None,
            followers: Vec::new(),
            state: Default::default(),
            watcher: None,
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

    /// 插件 `plugin`（现在的进程是 `instance`）开着的，停用、更新它就关了的那些。命令行看过的压缩包不算；插件重起
    /// 过、等下次用到才再开的也不算。
    pub fn using(&self, plugin: &str, instance: Option<u64>) -> Vec<UsingItem> {
        let gone = |one: &&Entry| {
            one.instance != 0 && Some(one.instance) != instance && one.reopen.is_none()
        };
        (self.table().values())
            .filter(|one| one.plugin == plugin && !one.apart)
            .filter(|one| !one.glanced() && !gone(one))
            .map(|one| UsingItem {
                kind: one.kind.to_string(),
                name: one.name.clone(),
                client: one.client.map_or("", Client::id).to_string(),
            })
            .collect()
    }

    /// 插件 `plugin` 有停一下就断了的（[`Entry::fragile`]），正要打开的也算。
    pub fn held(&self, plugin: &str) -> bool {
        (self.table().values())
            .filter(|one| one.plugin == plugin && !one.apart)
            .any(|one| one.busy || one.fragile())
    }

    /// 同 [`Self::held`]，只看已经开在进程 `instance` 里的。
    pub fn held_in(&self, instance: u64) -> bool {
        (self.table().values())
            .any(|one| one.instance == instance && one.fragile() && !one.glanced())
    }

    /// 跟着 `key` 这一样的网页：现在在哪，插件重起后换到哪（退出了、还没重新开时端口是 0）；关了就
    /// 到头。没有这一样、开的不是网页的是 None。
    pub fn follow(&self, key: &str) -> Option<mpsc::Receiver<WebPage>> {
        let mut table = self.table();
        let one = table.get_mut(key)?;
        let web = one.web.clone()?;
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(web);
        one.followers.push(tx);
        Some(rx)
    }

    /// `key` 的网页在 `web`。写得不对的不收；已经关了的是 false。
    pub fn web(&self, key: &str, web: WebPage) -> Result<bool, String> {
        web.check()?;
        let mut table = self.table();
        let one = table.get_mut(key);
        let open = one.is_some();
        if let Some(one) = one {
            one.show(key, Some(web), Some((Up::Up, String::new())));
        }
        Ok(open)
    }

    /// 插件 `plugin` 说 `key` 断了、又连上了；不是它的不听。
    pub fn state(&self, plugin: &str, key: &str, state: Up, text: String) {
        let mut table = self.table();
        if let Some(one) = table.get_mut(key).filter(|one| one.plugin == plugin) {
            one.show(key, None, Some((state, text)));
        }
    }

    /// 隔一阵看一遍：要一直开着的、插件退出了的，把插件起起来重发。起不来的过一阵再试
    /// （[`Plugins::resting`]）。
    pub fn revive(&self, plugins: &Arc<Plugins>) {
        let mut lost: BTreeMap<String, Vec<(String, Reopen)>> = BTreeMap::new();
        for (key, one) in self.table().iter_mut() {
            // 端口没人听了，换成别的程序听上之前先告诉在看的
            if one.web.is_some()
                && one.instance != 0
                && !one.busy
                && plugins.instance(&one.plugin) != Some(one.instance)
            {
                let gone = tr("插件已退出").to_string();
                one.show(key, Some(WebPage::default()), Some((Up::Down, gone)));
            }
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
    /// 关了：从登记里去掉。
    pub fn release(&self) {
        self.opens.table().remove(&self.key);
    }

    /// 开成了，在 `running` 这个进程里。
    pub fn opened(&self, running: &Running) {
        if let Some(one) = self.opens.table().get_mut(&self.key) {
            one.instance = running.instance;
        }
    }

    /// 又有人用它了：命令行打开、别的端接着看的，算在那一端名下。
    pub fn by(&self, client: Option<Client>) {
        if let Some(one) = self.opens.table().get_mut(&self.key)
            && client.is_some_and(|client| client != Client::Cli)
        {
            one.client = client;
        }
    }

    /// 在单独的进程里（终端）：停用、更新插件不影响它。
    pub fn apart(&self) {
        if let Some(one) = self.opens.table().get_mut(&self.key) {
            one.apart = true;
        }
    }

    /// 开成过：再发 `*.open` 是重发，带 `again`。
    pub fn again(&self) -> bool {
        (self.opens.table().get(&self.key)).is_some_and(|one| one.instance != 0)
    }

    /// 插件回的是网页，在 `web`；重起后换了端口的再调一次。写得不对的不收。
    pub fn web(&self, web: WebPage) -> Result<(), String> {
        self.opens.web(&self.key, web).map(drop)
    }

    /// 现在什么样，以后每变一次来一份。
    pub fn watch(&self) -> mpsc::Receiver<ViewNow> {
        let (tx, rx) = mpsc::channel();
        if let Some(one) = self.opens.table().get_mut(&self.key) {
            let _ = tx.send(one.now(&self.key));
            one.watcher = Some(tx);
        }
        rx
    }

    /// 不再是网页了：在看的到头。
    pub fn no_web(&self) {
        if let Some(one) = self.opens.table().get_mut(&self.key) {
            one.web = None;
            one.followers.clear();
        }
    }

    /// 插件退出了：在看的先别连那个端口，等它再起来。
    pub fn lost(&self) {
        if let Some(one) = self.opens.table().get_mut(&self.key)
            && one.web.is_some()
        {
            let gone = tr("插件已退出").to_string();
            one.show(&self.key, Some(WebPage::default()), Some((Up::Down, gone)));
        }
    }

    /// 插件退出了马上起起来，由 `reopen` 重发 `*.open`（带 `again`）。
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
    fn 网页在哪_换了端口跟着变_关了就到头() {
        let opens = Opens::default();
        let held = opens.add("vnc", "connect", "办公室");
        assert!(opens.follow(&held.key).is_none());
        let page = |port| WebPage {
            port,
            path: "/0123456789abcdef/".into(),
            height: 0,
        };
        assert!(held.web(page(0)).is_err());
        held.web(page(5001)).unwrap();
        let rx = opens.follow(&held.key).unwrap();
        held.web(page(5002)).unwrap();
        assert_eq!(
            (rx.recv().unwrap().port, rx.recv().unwrap().port),
            (5001, 5002)
        );
        // 连着没有：打开它的那头一份一份看，别的插件说的不听
        let now = held.watch();
        assert_eq!(now.recv().unwrap().web, page(5002));
        opens.state("x", &held.key, Up::Down, "假的".into());
        opens.state("vnc", &held.key, Up::Down, "连接被拒绝".into());
        opens.state("vnc", &held.key, Up::Down, "连接被拒绝".into());
        assert!(opens.web(&held.key, page(5003)).unwrap());
        let said = [now.recv().unwrap(), now.recv().unwrap()];
        assert_eq!((said[0].state, &*said[0].text), (Up::Down, "连接被拒绝"));
        assert_eq!((said[1].state, said[1].web.port), (Up::Up, 5003));
        assert_eq!(rx.recv().unwrap().port, 5003);
        let key = held.key.clone();
        drop(held);
        assert!(rx.recv().is_err() && now.recv().is_err());
        assert!(!opens.web(&key, page(5004)).unwrap());
    }

    #[test]
    fn 开着的不算闲_插件重起了照原来的_key_重发_关了就没了() {
        let plugins = Arc::new(Plugins::default());
        let opens = plugins.opens.clone();
        let running = plugins.get("office-official").unwrap();
        let held = opens.add("office-official", "page", "报表");
        assert!(!held.again());
        held.opened(&running);
        assert!(held.again());
        // 开的是网页：插件一退出就说没有了，不等它再起来
        held.web(WebPage {
            port: 5001,
            path: "/0123456789abcdef/".into(),
            height: 0,
        })
        .unwrap();
        let pages = opens.follow(&held.key).unwrap();
        assert_eq!(pages.recv().unwrap().port, 5001);
        assert_eq!(
            opens.using("office-official", Some(running.instance)),
            [UsingItem {
                kind: "page".into(),
                name: "报表".into(),
                client: String::new(),
            }]
        );
        assert!(opens.used().contains("office-official"));
        // 页面自己会重新打开，连接断了就断了
        assert!(!opens.held("office-official"));
        let link = opens.add("office-official", "connect", "交换机");
        assert!(opens.held("office-official"));
        drop(link);
        let (tx, rx) = std::sync::mpsc::channel();
        held.on_restart(move |running| tx.send(running.instance).unwrap());
        opens.revive(&plugins);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        running.stop();
        opens.revive(&plugins);
        let again = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(pages.try_recv().unwrap(), WebPage::default());
        assert!(again != running.instance);
        // 记上新的那个以后不再重发
        let since = Instant::now();
        while opens.table()[&held.key].busy && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        opens.revive(&plugins);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        drop(held);
        assert!(opens.used().is_empty());
        assert!(opens.using("office-official", None).is_empty());

        // 插件重起过、自己不重发的：等下次用到才再开，不算
        let packed = opens.add("office-official", "files", "a.zip");
        opens.table().get_mut(&packed.key).unwrap().instance = again;
        assert_eq!(opens.using("office-official", Some(again)).len(), 1);
        assert!(opens.using("office-official", Some(again + 1)).is_empty());
        // 命令行看过一眼的不算；别的端又打开了就算它的
        opens.table().get_mut(&packed.key).unwrap().client = Some(Client::Cli);
        assert!(opens.using("office-official", Some(again)).is_empty());
        packed.by(Some(Client::Cli));
        assert!(opens.using("office-official", Some(again)).is_empty());
        packed.by(Some(Client::Desktop));
        assert_eq!(opens.using("office-official", Some(again)).len(), 1);
    }
}
