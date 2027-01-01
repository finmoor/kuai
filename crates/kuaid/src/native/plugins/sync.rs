//! 几台主机之间同步（[`crate::replica`]）的插件那一半：插件源、装着的插件和它们的设置怎么读、怎么换；别的几类
//! 归插件存的密码。

use std::sync::Condvar;

use anyhow::Result;
use fr_core::ledger::{self, Fields, HIDDEN, Item, Kind, Ledger, Secret, VALUE};
use fr_core::source as sources;
use fr_core::span::Span;
use serde_json::Value;

use super::super::installed::{Code, Noted};
use super::super::library::Kept;
use super::super::safe::Chest;
use super::super::source::{Staged, is_git, split_login};
use super::*;
use crate::replica::homes::{self, Held, Home, Swap};
use crate::sync::CondvarExt as _;

/// 设置里的密码类存在 [`Safe`] 的哪一份里
const SETTING: &str = "setting";
/// 单独从 git 装的，来源的登录记在这一格（设置的格子名里没有 `/`）
const SOURCE_LOGIN: &str = "/login";

/// 没取成的隔多久再试（次数越多隔得越久）
const AGAIN: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
];

/// 照别的主机取插件：一次取一个，取来的放在一边，由 [`Plugins::put_plugin`] 换上。
#[derive(Default)]
pub struct Fetches {
    /// 插件名 → 要取的
    jobs: Mutex<BTreeMap<String, Job>>,
    wake: Condvar,
}

/// 要取哪一份，用什么登录。
#[derive(Clone, PartialEq, Eq)]
struct Wanted {
    code: Code,
    login: String,
}

struct Job {
    wanted: Wanted,
    /// 接连几次没取成
    failed: usize,
    /// 到这时候才去取；再取也一样的是 None
    next: Option<Instant>,
    /// 取来的，或者上次没取成的原因
    done: Option<Result<Staged, String>>,
}

/// 没取成的原因。
enum Miss {
    /// 过一阵再取
    Later(String),
    /// 取来了，这台装不了
    Never(String),
}

impl Miss {
    fn text(&self) -> &str {
        match self {
            Miss::Later(why) | Miss::Never(why) => why,
        }
    }
}

impl Job {
    fn new(wanted: Wanted) -> Job {
        Job {
            wanted,
            failed: 0,
            next: Some(Instant::now()),
            done: None,
        }
    }
}

impl Fetches {
    /// 取来了的拿走；没有的排上。
    fn claim(&self, name: &str, wanted: Wanted) -> Result<Staged, Held> {
        let mut jobs = self.jobs.locked();
        let job = (jobs.entry(name.to_string())).or_insert_with(|| Job::new(wanted.clone()));
        if job.wanted != wanted {
            *job = Job::new(wanted);
        }
        match job.done.take() {
            Some(Ok(staged)) => {
                jobs.remove(name);
                Ok(staged)
            }
            Some(Err(why)) => {
                job.done = Some(Err(why.clone()));
                Err(Held::Failed(why))
            }
            None => {
                self.wake.notify_all();
                Err(Held::Busy)
            }
        }
    }

    /// 现在该取的一个。
    fn next(&self) -> Option<(String, Wanted)> {
        let now = Instant::now();
        let jobs = self.jobs.locked();
        let due = |job: &Job| {
            !matches!(job.done, Some(Ok(_))) && job.next.is_some_and(|next| next <= now)
        };
        (jobs.iter().find(|(_, job)| due(job)))
            .map(|(name, job)| (name.clone(), job.wanted.clone()))
    }

    /// 取的时候不要了、换了一份的，取来的丢掉。
    fn finish(&self, name: &str, wanted: &Wanted, done: Result<Staged, Miss>) {
        let mut jobs = self.jobs.locked();
        if let Some(job) = jobs.get_mut(name).filter(|job| job.wanted == *wanted) {
            job.next = match done {
                Err(Miss::Later(_)) => {
                    Some(Instant::now() + AGAIN[job.failed.min(AGAIN.len() - 1)])
                }
                _ => None,
            };
            job.failed += 1;
            job.done = Some(done.map_err(|miss| miss.text().to_string()));
        }
    }

    /// 只留这几个的。
    pub fn keep(&self, names: &BTreeSet<&str>) {
        (self.jobs.locked()).retain(|name, _| names.contains(name.as_str()));
    }

    /// 没取成的马上再取。
    pub fn retry(&self, name: &str) {
        let mut jobs = self.jobs.locked();
        if let Some(job) = jobs.get_mut(name)
            && matches!(job.done, Some(Err(_)))
        {
            *job = Job::new(job.wanted.clone());
            self.wake.notify_all();
        }
    }

    /// 等到有新排上的，最多 `most`。
    pub fn wait(&self, most: Duration) {
        let jobs = self.jobs.locked();
        if !jobs.values().any(|job| job.done.is_none()) {
            let _ = self.wake.wait_timeout_locked(jobs, most);
        }
    }
}

fn code_of(fields: &Fields) -> Code {
    let text = |name: &str| {
        let value = fields.get(name).and_then(Value::as_str);
        value.unwrap_or_default().to_string()
    };
    Code {
        source: text("source"),
        path: text("path"),
        tree: text("tree"),
        commit: text("commit"),
        version: text("version"),
    }
}

fn fields_of(code: &Code) -> Fields {
    let all = [
        ("source", &code.source),
        ("path", &code.path),
        ("tree", &code.tree),
        ("commit", &code.commit),
        ("version", &code.version),
    ];
    (all.into_iter())
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (name.to_string(), value.as_str().into()))
        .collect()
}

/// 只归这台主机的格子（[`form::Field::local`]）。
fn is_local(known: &Known, cell: &str) -> bool {
    (known.manifest.settings.iter()).any(|field| field.local && field.id == cell)
}

/// 字段名里的格子：填的值、密码。
fn cell_of(field: &str) -> Option<&str> {
    field
        .strip_prefix(VALUE)
        .or_else(|| field.strip_prefix(HIDDEN))
}

impl Plugins {
    // ---------- 读 ----------

    /// 升级成各台共用：写上这台原来启用没启用。
    pub fn spread_before(&self, me: &str) {
        let shelf = self.builtin.iter().filter(|one| one.shelf);
        let shipped: Vec<String> = shelf.map(|one| one.manifest.name.clone()).collect();
        self.store.meet(me);
        self.store.spread_before(me, &shipped);
    }

    /// 在用的插件源、插件。
    pub fn read_plugins(&self, ledger: &Ledger, me: &str) -> Result<Home, String> {
        self.store.meet(me);
        let _changing = self.changing.locked();
        let noted = self.store.noted()?;
        let sources = self.library.added()?;
        (self.settings.locked().ready()).map_err(|err| format!("{err:#}"))?;
        let chest = self.chest();
        let mut home = Home::default();
        // 官方的各台都有，不用同步
        let official = ledger::key(ledger::SOURCE, &key(shelves::OFFICIAL));
        if ledger.rows.contains_key(&official) {
            home.aside.apart.insert(official);
        }
        for one in sources {
            // 文件夹只有这台有
            if !is_git(&one.url) {
                continue;
            }
            let key = ledger::key(ledger::SOURCE, &key(&one.url));
            let (fields, hidden) = source_fields(&one, &chest, ledger.used(&key));
            home.keep(hidden.into_values());
            home.items.push(Item {
                key,
                fields,
                since: Some(one.added),
            });
        }
        let mut names: BTreeSet<String> = (self.builtin.iter())
            .map(|one| one.manifest.name.clone())
            .collect();
        for one in noted {
            names.insert(one.name.clone());
            let key = ledger::key(ledger::PLUGIN, &one.name);
            if one.own || !(is_git(&one.code.source) || self.library.official(&one.code.source)) {
                home.aside.apart.insert(key);
                continue;
            }
            let Some(agreed) = &one.agreed else {
                // 装了还没确认的不算在用；账上是别处来的同名的那个，先不拿它换掉
                let other = ledger.rows.get(&key).map(|row| code_of(&row.fields));
                let ours = self.there(one.code.clone());
                if other.is_some_and(|other| (other.source, other.path) != (ours.source, ours.path))
                {
                    home.aside.apart.insert(key);
                }
                continue;
            };
            let at = agreed.at;
            let (fields, hidden) =
                self.plugin_fields(&one, &agreed.code, &chest, ledger.used(&key));
            home.keep(hidden.into_values());
            home.items.push(Item {
                key,
                fields,
                since: Some(at),
            });
        }
        for (key, row) in &ledger.rows {
            // 别的主机的 Kuai 带着、这台没有的：等这台也更新。没装着、也不用在这台上的：不去取
            let plugin = Kind::of(key).is_some_and(|kind| kind.id == ledger::PLUGIN);
            let idle = || is_plain(&row.fields) || !Span::take(&mut row.fields.clone()).on(me);
            if plugin && !names.contains(ledger::id_of(key)) && idle() {
                home.aside.apart.insert(key.clone());
            }
        }
        for known in self.known().iter().filter(|known| known.shipped()) {
            let key = ledger::key(ledger::PLUGIN, &known.manifest.name);
            let row = ledger.rows.get(&key).map(|row| code_of(&row.fields));
            // 账上是别处来的同名的：这台装不了，各用各的
            if row.as_ref().is_some_and(|code| !ships(code)) {
                home.aside.apart.insert(key);
                continue;
            }
            // 别处卸了从插件源装的那一份：这台填着的设置重新算这台加的
            let used = ledger.used(&key);
            if let Some((fields, hidden)) = self.shipped_fields(known, &chest, used, row.is_some())
            {
                home.keep(hidden.into_values());
                home.items.push(Item {
                    key,
                    fields,
                    since: None,
                });
            }
        }
        self.read_places(ledger, &mut home)?;
        Ok(home)
    }

    /// 随 Kuai 提供的 `known` 写成账上的样子：各台都有，只同步设置，没填的不上账。`echo`：`used` 里写着从官方
    /// 插件源装的是哪一份的（别的主机还没更新 Kuai，或者这台更新以前装的）照它写，不算这台改了。
    fn shipped_fields(
        &self,
        known: &Known,
        chest: &Chest,
        used: Option<&Fields>,
        echo: bool,
    ) -> Option<(Fields, BTreeMap<String, Secret>)> {
        let code = used.filter(|_| echo).map(code_of).filter(ships);
        let mut fields = fields_of(&code.unwrap_or_default());
        let mut hidden = BTreeMap::new();
        self.setting_fields(
            &known.manifest.name,
            &known.owner,
            (&mut fields, &mut hidden),
            chest,
            used,
        );
        (self.store.span(&known.manifest.name)).put(&mut fields);
        (!fields.is_empty()).then_some((fields, hidden))
    }

    /// 装着的 `one` 写成账上的样子（`code` 是确认过的那一份），和用到的密码。`used` 是账上记的在用的：读不到的
    /// 照它写。
    fn plugin_fields(
        &self,
        one: &Noted,
        code: &Code,
        chest: &Chest,
        used: Option<&Fields>,
    ) -> (Fields, BTreeMap<String, Secret>) {
        let mut fields = fields_of(&self.there(code.clone()));
        let mut hidden = BTreeMap::new();
        if code.path.is_empty()
            && let Some(login) = chest.of(&one.owner, "source").remove("login")
        {
            hidden.insert(SOURCE_LOGIN.to_string(), login);
        }
        self.setting_fields(
            &one.name,
            &one.owner,
            (&mut fields, &mut hidden),
            chest,
            used,
        );
        self.store.span(&one.name).settled().put(&mut fields);
        (fields, hidden)
    }

    /// 插件 `name` 的设置写进 `fields`，密码记进 `hidden`（里面有的一起写进 `fields`）。
    fn setting_fields(
        &self,
        name: &str,
        owner: &Owner,
        (fields, hidden): (&mut Fields, &mut BTreeMap<String, Secret>),
        chest: &Chest,
        used: Option<&Fields>,
    ) {
        let known = self.find(name);
        if let Some(known) = &known {
            let kept = self.settings.locked().get().get(name).cloned();
            let mut values = kept.unwrap_or_default();
            values.retain(|cell, _| !is_local(known, cell));
            homes::give(fields, &values);
            hidden.extend(chest.of(owner, SETTING));
            hidden.retain(|cell, _| !is_local(known, cell));
        }
        homes::hide(fields, hidden);
        for (field, value) in used.into_iter().flatten() {
            let Some(cell) = cell_of(field) else {
                continue;
            };
            // 清单读不了的不知道哪几格归这台
            let ours = known.as_ref().is_none_or(|known| is_local(known, cell));
            let unseen = field.starts_with(HIDDEN) && !chest.whole;
            if ours || unseen {
                fields.entry(field.clone()).or_insert_with(|| value.clone());
            }
        }
    }

    /// 换一条插件的共用数据，它起着的告诉它。
    pub fn put_shared(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let done = self.share.put(swap)?;
        let (plugin, id) = (ledger::id_of(&swap.step.key).split_once('/')).unwrap_or_default();
        if let Some(running) = self.up(plugin) {
            let ids = vec![id.to_string()];
            running.notify("share.changed", fr_plugin::proto::ShareChanged { ids });
        }
        Ok(done)
    }

    /// `name` 在用的，照 [`Self::read_plugins`] 再读一遍。
    fn plugin_now(&self, name: &str, used: Option<&Fields>) -> Result<Option<Fields>, Held> {
        if let Some(known) = self.find(name).filter(|known| known.shipped()) {
            let now = self.shipped_fields(&known, &self.chest(), used, true);
            return Ok(now.map(|(fields, _)| fields));
        }
        let noted = self.store.noted().map_err(Held::Failed)?;
        let one = noted.iter().find(|one| one.name == name);
        Ok(one.and_then(|one| {
            let agreed = one.agreed.as_ref()?;
            Some(self.plugin_fields(one, &agreed.code, &self.chest(), used).0)
        }))
    }

    /// 官方的那个源，账上写它公开的地址；这台可能换成了别处的（测试）。
    fn there(&self, mut code: Code) -> Code {
        if self.library.official(&code.source) {
            code.source = shelves::OFFICIAL.to_string();
        }
        code
    }

    fn here(&self, mut code: Code) -> Code {
        if key(&code.source) == key(shelves::OFFICIAL) {
            code.source = self.library.official_url();
        }
        code
    }

    // ---------- 换 ----------

    /// 换一个插件源，回换好以后读出来的样子。
    pub fn put_source(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        // 加完了再换：这边拿着同步的锁，不等它联网
        if self.library.is_adding() {
            return Err(Held::Busy);
        }
        let step = swap.step;
        let id = ledger::id_of(&step.key);
        let now = |used: Option<&Fields>| -> Result<Option<(String, Fields)>, Held> {
            let sources = self.library.added().map_err(Held::Failed)?;
            let found = sources.into_iter().find(|one| key(&one.url) == id);
            Ok(found.map(|one| {
                let fields = source_fields(&one, &self.chest(), used).0;
                (one.url, fields)
            }))
        };
        let from = now(step.from.as_ref())?;
        if from.as_ref().map(|(_, fields)| fields) != step.from.as_ref() {
            return Err(Held::Moved);
        }
        match &step.to {
            None => {
                let (url, _) = from.unwrap_or_default();
                self.remove_source(&url).map_err(Held::Failed)?;
                // 留着的技能不再查更新；要删的自己会同步过来
                if let Some(lib) = crate::skills::lib() {
                    std::thread::spawn(move || lib.left(&url, false));
                }
            }
            Some(to) => {
                let url = to.get("url").and_then(Value::as_str).unwrap_or_default();
                // 别的主机说的：只收 git 认得的地址
                if key(url) != id || !is_git(url) || !split_login(url).1.is_empty() {
                    return Err(Held::Failed(tr("来源的地址无效").to_string()));
                }
                let login = homes::secrets(to, swap.secrets).remove("login");
                let login = login.unwrap_or_default().value;
                let kind = to.get("kind").cloned().unwrap_or_default();
                let kept = Kept {
                    url: url.to_string(),
                    kind: serde_json::from_value(kind).unwrap_or_default(),
                    header: (to.get("header").and_then(Value::as_str))
                        .unwrap_or_default()
                        .to_string(),
                    auto: to.get("auto").and_then(Value::as_bool) == Some(true),
                    ..Kept::default()
                };
                if kept.kind.asks() && kept.kind != sources::Kind::Registry {
                    return Err(Held::Failed(tr("内容无法识别").to_string()));
                }
                self.library.hold(&kept, &login).map_err(Held::Failed)?;
                self.safe.set(&source_owner(url), LOGIN, &login)?;
            }
        }
        Ok(now(step.to.as_ref())?.map(|(_, fields)| fields))
    }

    /// 换一个插件：代码、设置分两次换。回换好以后读出来的样子。
    pub fn put_plugin(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let name = ledger::id_of(&step.key);
        let _changing = self.changing.locked();
        if self.plugin_now(name, step.from.as_ref())? != step.from {
            return Err(Held::Moved);
        }
        let using = !(self.opens.using(name, self.instance(name))).is_empty();
        let shipped = self.ships(name);
        let empty = Fields::new();
        let to = match &step.to {
            Some(to) => to,
            // 别处卸的是从插件源装的那一份，不管这台填着的
            None if shipped && step.from.as_ref().is_some_and(|from| !is_plain(from)) => {
                return Err(Held::Moved);
            }
            None if shipped => &empty,
            None if using => {
                return Err(Held::Failed(tr("插件正在使用，稍后卸载").to_string()));
            }
            None => {
                self.take_out(name, false).map_err(Held::Failed)?;
                return Ok(None);
            }
        };
        let wait = || Held::Failed(tr("插件正在使用，稍后更新").to_string());
        let split = |fields: &Fields| {
            let mut rest = fields.clone();
            (Span::take(&mut rest), rest)
        };
        let ((was, before), (span, after)) =
            (split(step.from.as_ref().unwrap_or(&empty)), split(to));
        // 只改了用在哪几台：不用停下来换
        if was != span && before == after && step.from.is_some() {
            (self.store.set_span(name, span, shipped)).map_err(Held::Failed)?;
            self.retry(name);
            self.refresh();
            return self.plugin_now(name, step.to.as_ref());
        }
        let from = step.from.as_ref().map(code_of);
        let code = code_of(to);
        if shipped && !ships(&code) {
            return Err(Held::Failed(taken_name(name)));
        }
        if !shipped && from.as_ref() != Some(&code) {
            if from.as_ref().is_some_and(|from| from.alike(&code)) {
                let code = self.here(code);
                self.store.restate(name, &code).map_err(Held::Failed)?;
            } else {
                self.check_code(name, &code).map_err(Held::Failed)?;
                let wanted = self.wanted(code, to, swap.secrets);
                if using {
                    return Err(wait());
                }
                let staged = self.fetches.claim(name, wanted.clone())?;
                (self.store.set_span(name, span.clone(), false)).map_err(Held::Failed)?;
                let taken = |name: &str| self.reserved(name);
                let done = self.halted(name, || {
                    self.store.settle(name, staged, &wanted.code, &taken)
                });
                self.retry(name);
                self.refresh();
                done.map_err(Held::Failed)?;
            }
            let now = self.plugin_now(name, step.from.as_ref())?;
            // 代码换好了，接着换设置
            let rest = now.as_ref().map(code_of) == Some(code_of(to)) && now != step.to;
            return match rest {
                true => Err(Held::Part(now)),
                false => Ok(now),
            };
        }
        if using {
            return Err(wait());
        }
        self.put_settings(name, (step.from.as_ref(), to), swap.secrets)?;
        (self.store.set_span(name, span, shipped)).map_err(Held::Failed)?;
        self.halt(name);
        self.retry(name);
        self.refresh();
        self.plugin_now(name, step.to.as_ref())
    }

    /// 别的主机说的来源：只收 git 认得的地址。
    fn check_code(&self, name: &str, code: &Code) -> Result<(), String> {
        if !valid_name(name) || !is_git(&code.source) || !split_login(&code.source).1.is_empty() {
            return Err(tr("插件的来源无效").to_string());
        }
        // 已经装着别处那份的照样更新
        match self.reserved(name) && self.store.one(name).is_none() {
            true => Err(taken_name(name)),
            false => Ok(()),
        }
    }

    /// 现在的 `name` 是随 Kuai 提供的，官方插件源里也有：别处说的来源不用管，只换设置。
    pub fn ships(&self, name: &str) -> bool {
        self.find(name).is_some_and(|known| known.shipped())
    }

    /// 要取的：从插件源装的用那个源的登录，单独装的用它自己带着的。
    fn wanted(&self, code: Code, to: &Fields, secrets: &BTreeMap<String, Secret>) -> Wanted {
        let code = self.here(code);
        let login = match code.path.is_empty() {
            true => homes::secrets(to, secrets)
                .remove(SOURCE_LOGIN)
                .map(|one| one.value),
            false => (self.safe.get(&source_owner(&code.source), LOGIN)).unwrap_or_default(),
        };
        Wanted {
            code,
            login: login.unwrap_or_default(),
        }
    }

    fn fetch(&self, name: &str, wanted: &Wanted) -> Result<Staged, Miss> {
        let plugins = self.store.made_dir().map_err(Miss::Later)?;
        let staged =
            (self.library.take(&wanted.code, &wanted.login, &plugins)).map_err(Miss::Later)?;
        self.store.check(name, &staged).map_err(Miss::Never)?;
        Ok(staged)
    }

    /// 取一个排着的；都没到时候是 false。
    pub fn fetch_next(&self) -> bool {
        let Some((name, wanted)) = self.fetches.next() else {
            return false;
        };
        let done = self.fetch(&name, &wanted);
        if let Err(miss) = &done {
            crate::daemon::log(&format!(
                "Sync: could not install plugin {name}: {}",
                miss.text()
            ));
        }
        self.fetches.finish(&name, &wanted, done);
        true
    }

    /// 设置换成 `to` 里的；只归这台的格子留着。
    fn put_settings(
        &self,
        name: &str,
        (from, to): (Option<&Fields>, &Fields),
        secrets: &BTreeMap<String, Secret>,
    ) -> Result<(), Held> {
        let known = (self.find(name)).ok_or_else(|| Held::Failed(absent(name)))?;
        let mut values = homes::values(to);
        values.retain(|cell, _| !is_local(&known, cell));
        let save = || {
            self.settings.locked().change(|all| {
                let kept = all.remove(name).unwrap_or_default().into_iter();
                values.extend(kept.filter(|(cell, _)| is_local(&known, cell)));
                if !values.is_empty() {
                    all.insert(name.to_string(), values);
                }
            })
        };
        self.rehide(name, SETTING, (from, to), secrets, save)?;
        if !known.builtin() && code_of(to).path.is_empty() {
            let login = homes::secrets(to, secrets).remove(SOURCE_LOGIN);
            let login = login.unwrap_or_default().value;
            self.safe.set(&known.owner, LOGIN, &login)?;
        }
        Ok(())
    }

    // ---------- 归插件存的密码 ----------

    /// 插件的通知渠道 `id` 要填的几样；停用着的也算，没装着、清单里没有的是 None。
    pub fn channel_fields(&self, name: &str, id: &str) -> Option<Vec<form::Field>> {
        let known = self.find(name)?;
        let one = known.manifest.notify.iter().find(|one| one.id == id)?;
        Some(one.fields.clone())
    }

    /// 各个插件存着的密码，整份读一次。
    pub fn chest(&self) -> Chest {
        self.safe.all()
    }

    /// 插件 `name` 的 `what` 那一份：格子 → 值。没装着、清单读不了的不知道归谁，是 None。
    pub fn hidden(
        &self,
        chest: &Chest,
        name: &str,
        what: &str,
    ) -> Option<BTreeMap<String, Secret>> {
        Some(chest.of(&self.find(name)?.owner, what))
    }

    /// `what` 那一份改名叫 `to`。
    pub fn rename_hidden(&self, name: &str, what: &str, to: &str) -> Result<(), String> {
        (self
            .safe
            .rename(name, &format!("{what}/"), &format!("{to}/")))
        .map_err(|err| format!("{err:#}"))
    }

    /// `what` 那一份里的密码换成 `to` 里的（值在 `secrets` 里），再 `save` 写文件：没写成的换回来。`from` 是
    /// 换之前的字段。
    pub fn rehide(
        &self,
        name: &str,
        what: &str,
        (from, to): (Option<&Fields>, &Fields),
        secrets: &BTreeMap<String, Secret>,
        save: impl FnOnce() -> Result<()>,
    ) -> Result<(), Held> {
        let known = (self.find(name)).ok_or_else(|| Held::Failed(absent(name)))?;
        let own = |cell: &str| cell == SOURCE_LOGIN || (what == SETTING && is_local(&known, cell));
        let old = self.safe.all().of(&known.owner, what);
        let mut wanted = homes::secrets(to, secrets);
        wanted.retain(|cell, _| !own(cell));
        let names = from.into_iter().flat_map(ledger::hidden);
        let gone: Vec<&str> = (names.map(|(name, _)| name))
            .chain(old.keys().map(String::as_str))
            .filter(|cell| !wanted.contains_key(*cell) && !own(cell))
            .collect();
        let done = (self.safe.place(&known.owner, what, &gone, &wanted)).and_then(|()| save());
        done.map_err(|err| {
            let added: Vec<&str> = (wanted.keys().map(String::as_str))
                .filter(|name| !old.contains_key(*name))
                .collect();
            if let Err(err) = self.safe.place(&known.owner, what, &added, &old) {
                crate::daemon::log(&format!(
                    "Could not restore password for plugin {name}: {err:#}"
                ));
            }
            Held::from(err)
        })
    }
}

/// 账上的这一份装的就是随 Kuai 提供的那个：没写来源的，从官方插件源装的。
fn ships(code: &Code) -> bool {
    code.source.is_empty() || key(&code.source) == key(shelves::OFFICIAL)
}

/// 只有设置，没写从哪装的。
fn is_plain(fields: &Fields) -> bool {
    code_of(fields) == Code::default()
}

fn taken_name(name: &str) -> String {
    tf!("插件「{name}」与随 Kuai 提供的插件同名，无法安装", name)
}

fn absent(name: &str) -> String {
    tf!("插件「{name}」未安装", name = name)
}

/// 插件源 `url` 写成账上的样子，和它的登录。
fn source_fields(
    one: &Kept,
    chest: &Chest,
    used: Option<&Fields>,
) -> (Fields, BTreeMap<String, Secret>) {
    let mut fields = Fields::from([("url".to_string(), one.url.as_str().into())]);
    // 平常的不写：以前的账上没有这几样
    if one.kind != sources::Kind::Git {
        fields.insert("kind".into(), serde_json::json!(one.kind));
    }
    if !one.header.is_empty() {
        fields.insert("header".into(), one.header.as_str().into());
    }
    if one.auto {
        fields.insert("auto".into(), true.into());
    }
    let hidden = chest.of(&source_owner(&one.url), "source");
    homes::hide(&mut fields, &hidden);
    if !chest.whole {
        homes::unseen(&mut fields, used);
    }
    (fields, hidden)
}
