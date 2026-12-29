//! 「插件」页的批量：勾选、底部那一条、一起确认、逐个装和启用。插件库和「已安装」共用一份 [`Batch`]，
//! 一台主机一份，换分类、搜索、换页都留着。
//!
//! 权限照样逐个确认：没装的先装上（装上是未确认的，不运行），才知道装下来的是哪一份；再出一个确认框，逐个
//! 列出和单个启用时一样的说明，点了才启用。交给主机的是确认框里那一份的摘要，确认时又变了的主机不启用。
//!
//! 各端只管画、发请求：
//!
//! 1. 画之前叫 [`Batch::store`]、[`Batch::installed`]，把勾选、底部那一条、结果画进去。
//! 2. 点「安装并启用…」「仅安装」：[`Batch::start`]，再循环：[`Batch::next`] 给一个请求就发，回来叫
//!    [`Batch::done`]；没有了就停。没成的先重读一遍 `plugin.list` 再要下一个。
//! 3. 停下来时 [`Batch::confirm`] 有东西就弹确认框：点「启用」是 [`Batch::agree`] 再接着循环，关掉是
//!    [`Batch::refuse`]。

use std::collections::{BTreeMap, BTreeSet};

use fr_core::i18n::tr;
use fr_core::library::{Listed, Listing, key};
use fr_core::plugins::{Named, Plugin, Plugins, Source, State, method, usual_lead};
use fr_core::tf;
use serde_json::{Value, json};

use crate::store::{
    InstalledView, StoreAct, StoreHere, StorePick, StoreView, StoreWork, icon, pick_in, pick_own,
};

/// 勾着的一个。一台主机上一个名字只能装一个：照名字认，没装的照 `source` 装。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BatchPick {
    pub name: String,
    /// 哪个插件源里的；在「已安装」勾的是空的
    pub source: String,
}

/// 底部那一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BatchBar {
    /// 「已选 3 个插件」；正在做的是「正在安装 1/3 · ntfy」
    pub text: String,
    /// 正在做：转圈，没有按钮；各行的按钮、勾选框都不给点
    pub busy: bool,
    /// 主按钮：有没装的是「安装并启用…」，都装着的是「启用…」
    pub main: String,
    /// 「仅安装」；没有要装的是空的
    pub only: String,
    /// 「全选 12」：现在列着的里能勾的；都勾着了是空的
    pub all: String,
    /// 点「全选」要加上的：原样交给 [`Batch::pick`]
    pub rest: Vec<BatchPick>,
}

/// 做完以后列表上面的一条：都成了、没有要填的，没有这一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BatchNote {
    /// 哪几个没成，一种一行；各自的原因写在那一行里
    pub lines: Vec<String>,
    /// 「尚未填写设置」；没有是空的
    pub lacks_text: String,
    /// 启用了、必填的设置还没填的几个：点了打开它的「设置」
    pub lacks: Vec<String>,
}

/// 启用前的确认框。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BatchConfirm {
    pub title: String,
    /// 各个共通的一句；没有是空的
    pub lead: String,
    pub items: Vec<BatchItem>,
    /// 按钮上的字
    pub button: String,
}

/// 确认框里的一个，各项同单个启用时的 [`fr_core::plugins::Confirm`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BatchItem {
    pub name: String,
    pub icon: String,
    pub version: String,
    /// 和共通的那句不一样时才有：「它不运行自己的程序。启用后：」
    pub lead: String,
    /// 启用后能做什么，一条一行；内置的没有
    pub points: Vec<String>,
    pub run: String,
    /// 来源；内置的写「内置」
    pub source: String,
    /// 确认的是哪一份；内置的是空的
    pub digest: String,
}

/// 要发给主机的一个请求，回的都是改完以后的 [`Plugins`]。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BatchCall {
    pub name: String,
    pub method: &'static str,
    pub params: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    Install,
    Enable,
    /// 确认时又变了，没启用
    Changed,
}

impl Way {
    fn said(self, err: &str) -> String {
        match self {
            Way::Install => tf!("安装失败：{err}", err),
            Way::Enable => tf!("启用失败：{err}", err),
            Way::Changed => tr("确认期间内容已更改，未启用").to_string(),
        }
    }

    fn line(self, names: &[&str]) -> String {
        let (count, names) = (names.len(), names.join(tr("、")));
        match self {
            Way::Install => tf!("{count} 个插件安装失败：{names}", count, names),
            Way::Enable => tf!("{count} 个插件启用失败：{names}", count, names),
            Way::Changed => tf!(
                "{count} 个插件在确认期间内容已更改，未启用：{names}",
                count,
                names
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Failure {
    way: Way,
    error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    pick: BatchPick,
    install: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Install,
    /// 等着确认
    Confirm,
    Enable,
}

/// 正在做的一轮。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    /// 装完接着启用；不是的只装
    enable: bool,
    stage: Stage,
    jobs: Vec<Job>,
    /// 确认框里的，也是要启用的
    confirm: BatchConfirm,
    /// 这一步做到第几个
    at: usize,
    /// 请求发出去了，还没回来
    sent: bool,
    enabled: Vec<String>,
    failed: Vec<String>,
}

impl Run {
    /// 正在做的：哪一步、名字、第几个、一共几个。
    fn now(&self) -> Option<(Way, &str, usize, usize)> {
        match self.stage {
            Stage::Install => {
                let name = &self.jobs.get(self.at)?.pick.name;
                let count = |jobs: &[Job]| jobs.iter().filter(|job| job.install).count();
                let done = count(&self.jobs[..self.at]);
                Some((Way::Install, name, done + 1, count(&self.jobs)))
            }
            Stage::Confirm => None,
            Stage::Enable => {
                let items = &self.confirm.items;
                let name = &items.get(self.at)?.name;
                Some((Way::Enable, name, self.at + 1, items.len()))
            }
        }
    }
}

/// 一台主机上的批量。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    /// 照勾的先后
    picks: Vec<BatchPick>,
    /// 没成的：名字 → 原因
    failures: BTreeMap<String, Failure>,
    run: Option<Run>,
    note: Option<BatchNote>,
}

/// 勾的 `pick` 说的就是装着的 `plugin`。
fn means(pick: &BatchPick, plugin: &Plugin) -> bool {
    let same = plugin.builtin || plugin.store && key(&plugin.source) == key(&pick.source);
    pick.name == plugin.name && (pick.source.is_empty() || same)
}

fn named<'a>(plugins: &'a Plugins, pick: &BatchPick) -> Option<&'a Plugin> {
    plugins.plugins.iter().find(|plugin| means(pick, plugin))
}

/// 现在能做什么：`install`、`enable`；做不了的是空的。
fn doable(
    pick: &BatchPick,
    listing: &Listing,
    plugins: &Plugins,
    works: &[StoreWork],
    here: &StoreHere,
) -> String {
    if let Some(plugin) = named(plugins, pick) {
        return pick_own(plugin, works).act;
    }
    let same = |one: &&Listed| one.item.name == pick.name && key(&one.source) == key(&pick.source);
    let listed = listing.plugins.iter().find(same);
    listed.map_or(String::new(), |one| pick_in(one, plugins, works, here).act)
}

impl Batch {
    /// 点了一个的勾选框。`source`：插件库里的给它的插件源，「已安装」里的给空的。
    pub fn toggle(&mut self, name: &str, source: &str) {
        if self.run.is_some() {
            return;
        }
        let same = |one: &BatchPick| {
            source.is_empty() || one.source.is_empty() || key(&one.source) == key(source)
        };
        let had = self.picks.iter().any(|one| one.name == name && same(one));
        self.drop_pick(name);
        self.failures.remove(name);
        if !had {
            self.picks.push(BatchPick {
                name: name.to_string(),
                source: source.to_string(),
            });
        }
    }

    /// 「全选」：[`BatchBar::rest`]。
    pub fn pick(&mut self, rest: &[BatchPick]) {
        if self.run.is_some() {
            return;
        }
        for one in rest {
            if !self.picks.iter().any(|had| had.name == one.name) {
                self.picks.push(one.clone());
            }
        }
    }

    /// 「取消选择」。
    pub fn clear(&mut self) {
        if self.run.is_none() {
            self.picks.clear();
            self.failures.clear();
        }
    }

    /// 关掉做完以后的那一条。
    pub fn shut(&mut self) {
        self.note = None;
    }

    fn drop_pick(&mut self, name: &str) {
        self.picks.retain(|one| one.name != name);
    }

    /// 开始做勾着的：`enable` 是装完接着启用，不是的只装。`works` 是单独在装的，不重复装。
    pub fn start(
        &mut self,
        enable: bool,
        listing: &Listing,
        plugins: &Plugins,
        works: &[StoreWork],
        here: &StoreHere,
    ) {
        if self.run.is_some() {
            return;
        }
        let jobs: Vec<Job> = (self.picks.iter())
            .filter_map(|pick| {
                let install = match doable(pick, listing, plugins, works, here).as_str() {
                    "install" => true,
                    "enable" if enable => false,
                    _ => return None,
                };
                Some(Job {
                    pick: pick.clone(),
                    install,
                })
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        for job in &jobs {
            self.failures.remove(&job.pick.name);
        }
        self.note = None;
        self.run = Some(Run {
            enable,
            stage: Stage::Install,
            jobs,
            confirm: BatchConfirm::default(),
            at: 0,
            sent: false,
            enabled: Vec::new(),
            failed: Vec::new(),
        });
    }

    /// 下一个要发的请求。没有的是等着确认（[`Self::confirm`]）、上一个还没回来，或者都做完了。
    /// `plugins` 是现在装着的。
    pub fn next(&mut self, plugins: &Plugins) -> Option<BatchCall> {
        loop {
            let run = self.run.as_mut().filter(|run| !run.sent)?;
            match run.stage {
                Stage::Install => match run.jobs.get(run.at) {
                    // 等的时候在别处装上了的不用再装
                    Some(job) if job.install && named(plugins, &job.pick).is_none() => {
                        run.sent = true;
                        let ask = Source {
                            store: job.pick.name.clone(),
                            source: job.pick.source.clone(),
                            ..Source::default()
                        };
                        return Some(BatchCall {
                            name: job.pick.name.clone(),
                            method: method::ADD,
                            params: json!(ask),
                        });
                    }
                    Some(_) => run.at += 1,
                    None if run.enable => self.review(plugins),
                    None => self.finish(plugins),
                },
                Stage::Confirm => return None,
                Stage::Enable => {
                    let Some(item) = run.confirm.items.get(run.at).cloned() else {
                        self.finish(plugins);
                        continue;
                    };
                    let now = plugins.plugins.iter().find(|one| one.name == item.name);
                    match now {
                        // 等的时候在别处启用了
                        Some(plugin) if plugin.state == State::Enabled => {
                            run.at += 1;
                            self.drop_pick(&item.name);
                        }
                        // 看到的已经不是这一份：不交
                        Some(plugin) if plugin.digest != item.digest && !plugin.builtin => {
                            run.at += 1;
                            self.fail(&item.name, Way::Changed, String::new());
                        }
                        Some(_) => {
                            run.sent = true;
                            let ask = Named {
                                name: item.name.clone(),
                                digest: item.digest,
                                ..Named::default()
                            };
                            return Some(BatchCall {
                                name: item.name,
                                method: method::ENABLE,
                                params: json!(ask),
                            });
                        }
                        None => {
                            run.at += 1;
                            self.fail(&item.name, Way::Enable, tr("未安装").to_string());
                        }
                    }
                }
            }
        }
    }

    /// 刚才那个请求回来了；`error` 是没成的原因，成了是空的。
    pub fn done(&mut self, error: &str) {
        let Some(run) = self.run.as_mut().filter(|run| run.sent) else {
            return;
        };
        run.sent = false;
        let now = run.now().map(|(way, name, ..)| (way, name.to_string()));
        run.at += 1;
        let Some((way, name)) = now else {
            return;
        };
        if !error.is_empty() {
            return self.fail(&name, way, error.to_string());
        }
        if way == Way::Enable {
            run.enabled.push(name.clone());
        } else if run.enable {
            return;
        }
        self.drop_pick(&name);
    }

    /// 没成的留着勾选。
    fn fail(&mut self, name: &str, way: Way, error: String) {
        (self.failures).insert(name.to_string(), Failure { way, error });
        if let Some(run) = &mut self.run {
            run.failed.push(name.to_string());
        }
    }

    /// 都装好了：把要启用的列出来等确认。都是内置的不用问。
    fn review(&mut self, plugins: &Plugins) {
        let Some(jobs) = self.run.as_ref().map(|run| run.jobs.clone()) else {
            return;
        };
        let rows = plugins.view().rows;
        let (mut items, mut guarded) = (Vec::new(), false);
        for Job { pick, .. } in jobs {
            if self.failures.contains_key(&pick.name) {
                continue;
            }
            let Some(plugin) = named(plugins, &pick) else {
                self.fail(&pick.name, Way::Enable, tr("未安装").to_string());
                continue;
            };
            let row = rows.iter().find(|row| row.name == plugin.name);
            match row.and_then(|row| row.enable.as_ref()) {
                Some(enable) => {
                    guarded |= enable.confirm.is_some();
                    let ask = enable.confirm.clone().unwrap_or_default();
                    items.push(BatchItem {
                        name: plugin.name.clone(),
                        icon: icon(plugin.kinds().first().copied().unwrap_or_default()),
                        version: plugin.version.clone(),
                        lead: ask.lead,
                        points: ask.points,
                        run: ask.run,
                        source: match plugin.builtin {
                            true => tr("内置").to_string(),
                            false => ask.source,
                        },
                        digest: ask.digest,
                    });
                }
                None if plugin.state == State::Enabled => self.drop_pick(&pick.name),
                None => self.fail(&pick.name, Way::Enable, plugin.note.clone()),
            }
        }
        let Some(run) = &mut self.run else {
            return;
        };
        run.at = 0;
        run.stage = match guarded {
            true => Stage::Confirm,
            false => Stage::Enable,
        };
        run.confirm = asked(items);
    }

    /// 等着确认的；没有是 None。内容是装好时的那一份，之后不再变。
    pub fn confirm(&self) -> Option<&BatchConfirm> {
        let run = self.run.as_ref();
        let run = run.filter(|run| run.stage == Stage::Confirm)?;
        Some(&run.confirm)
    }

    /// 确认了：接着叫 [`Self::next`]。
    pub fn agree(&mut self) {
        if let Some(run) = &mut self.run
            && run.stage == Stage::Confirm
        {
            run.stage = Stage::Enable;
        }
    }

    /// 没确认：装上的留着，不启用，照样勾着。
    pub fn refuse(&mut self) {
        if self.confirm().is_some() {
            self.finish(&Plugins::default());
        }
    }

    fn finish(&mut self, plugins: &Plugins) {
        let Some(run) = self.run.take() else {
            return;
        };
        // 主机不肯启用的，是不是因为又变了
        for name in &run.failed {
            let asked = run.confirm.items.iter().find(|item| item.name == *name);
            let now = plugins.plugins.iter().find(|one| one.name == *name);
            if let (Some(asked), Some(now), Some(failure)) =
                (asked, now, self.failures.get_mut(name))
                && now.digest != asked.digest
            {
                failure.way = Way::Changed;
            }
        }
        let mut note = BatchNote::default();
        for way in [Way::Install, Way::Enable, Way::Changed] {
            let names: Vec<&str> = (run.failed.iter())
                .filter(|name| self.failures.get(*name).is_some_and(|one| one.way == way))
                .map(String::as_str)
                .collect();
            if !names.is_empty() {
                note.lines.push(way.line(&names));
            }
        }
        let rows = plugins.view().rows;
        let lacks = |name: &String| {
            let settings =
                (rows.iter().find(|row| row.name == *name)).and_then(|row| row.settings.as_ref());
            settings.is_some_and(|settings| settings.lacks)
        };
        note.lacks = run.enabled.into_iter().filter(lacks).collect();
        if !note.lacks.is_empty() {
            note.lacks_text = tr("尚未填写设置").to_string();
        }
        self.note = (note != BatchNote::default()).then_some(note);
    }

    // ---------- 画 ----------

    /// 插件库画上勾选、正在做的、没成的原因、底部那一条、做完以后的那一条。
    pub fn store(
        &self,
        view: &mut StoreView,
        listing: &Listing,
        plugins: &Plugins,
        works: &[StoreWork],
        here: &StoreHere,
    ) {
        let mut every = Every::default();
        for row in &mut view.rows {
            let picked = (self.picks.iter()).any(|pick| {
                pick.name == row.name
                    && (pick.source.is_empty() || key(&pick.source) == key(&row.source))
            });
            let act = row.pick.act.clone();
            self.mark(&mut row.pick, picked, &row.name, &row.source, &mut every);
            // 别处来的同名的、装不了的，说的不是它
            if act.is_empty() {
                continue;
            }
            if let Some(label) = self.doing(&row.name).filter(|_| picked) {
                row.act = StoreAct::says(label, "busy", String::new());
            } else if let Some(why) = self.trouble(&row.name, &act).filter(|_| picked) {
                (row.about, row.failed) = (why, true);
            }
        }
        view.bar = self.bar(every, listing, plugins, works, here);
        view.note = self.note.clone();
    }

    /// 「已安装」画上同样的几样。
    pub fn installed(
        &self,
        view: &mut InstalledView,
        listing: &Listing,
        plugins: &Plugins,
        works: &[StoreWork],
        here: &StoreHere,
    ) {
        let mut every = Every::default();
        for row in &mut view.rows {
            let plugin = plugins.plugins.iter().find(|one| one.name == row.name);
            let picked =
                plugin.is_some_and(|plugin| self.picks.iter().any(|pick| means(pick, plugin)));
            let act = row.pick.act.clone();
            self.mark(&mut row.pick, picked, &row.name, "", &mut every);
            if picked && !act.is_empty() {
                row.doing = self.doing(&row.name).unwrap_or_default().to_string();
                row.failed = match row.doing.is_empty() {
                    true => self.trouble(&row.name, &act).unwrap_or_default(),
                    false => String::new(),
                };
            }
        }
        view.bar = self.bar(every, listing, plugins, works, here);
        view.note = self.note.clone();
    }

    fn mark(
        &self,
        pick: &mut StorePick,
        picked: bool,
        name: &str,
        source: &str,
        every: &mut Every,
    ) {
        if pick.act.is_empty() {
            return;
        }
        pick.on = picked;
        // 几个源里同名的只加头一个
        if every.names.insert(name.to_string()) && !self.picks.iter().any(|one| one.name == name) {
            every.rest.push(BatchPick {
                name: name.to_string(),
                source: source.to_string(),
            });
        }
    }

    /// 正在做 `name`：写在那一行的字。
    fn doing(&self, name: &str) -> Option<&'static str> {
        let (way, now, ..) = self.run.as_ref()?.now()?;
        (now == name).then(|| match way {
            Way::Install => tr("正在安装…"),
            _ => tr("正在启用…"),
        })
    }

    /// `name` 没成的原因，写成一句。后来在别处装上了的，没装成的原因不再写（`act` 是现在能做什么）。
    fn trouble(&self, name: &str, act: &str) -> Option<String> {
        let failure = self.failures.get(name)?;
        let past = failure.way == Way::Install && act != "install";
        (!past).then(|| failure.way.said(&failure.error))
    }

    fn bar(
        &self,
        every: Every,
        listing: &Listing,
        plugins: &Plugins,
        works: &[StoreWork],
        here: &StoreHere,
    ) -> Option<BatchBar> {
        if let Some((way, name, at, total)) = self.run.as_ref().and_then(Run::now) {
            return Some(BatchBar {
                text: match way {
                    Way::Install => tf!("正在安装 {at}/{total} · {name}", at, total, name),
                    _ => tf!("正在启用 {at}/{total} · {name}", at, total, name),
                },
                busy: true,
                ..BatchBar::default()
            });
        }
        let acts: Vec<String> = (self.picks.iter())
            .map(|pick| doable(pick, listing, plugins, works, here))
            .filter(|act| !act.is_empty())
            .collect();
        if acts.is_empty() {
            return None;
        }
        let fresh = acts.iter().any(|act| act == "install");
        Some(BatchBar {
            text: tf!("已选 {count} 个插件", count = acts.len()),
            busy: false,
            main: match fresh {
                true => tr("安装并启用…").to_string(),
                false => tr("启用…").to_string(),
            },
            only: match fresh {
                true => tr("仅安装").to_string(),
                false => String::new(),
            },
            all: match every.rest.is_empty() {
                true => String::new(),
                false => tf!("全选 {count}", count = every.names.len()),
            },
            rest: every.rest,
        })
    }
}

/// 现在列着的里能勾的。
#[derive(Default)]
struct Every {
    names: BTreeSet<String>,
    /// 还没勾的
    rest: Vec<BatchPick>,
}

/// 确认框：只有一个的和单个启用时一样问。
fn asked(items: Vec<BatchItem>) -> BatchConfirm {
    let usual = usual_lead();
    let runs = items.iter().any(|item| item.lead == usual);
    let single = items.len() == 1;
    let items: Vec<BatchItem> = (items.into_iter())
        .map(|item| BatchItem {
            // 共通的那句已经写在上面了
            lead: match item.lead == usual && !single {
                true => String::new(),
                false => item.lead,
            },
            ..item
        })
        .collect();
    BatchConfirm {
        title: match items.as_slice() {
            [only] => tf!("启用插件「{name}」？", name = only.name.as_str()),
            items => tf!("启用 {count} 个插件？", count = items.len()),
        },
        lead: match runs && !single {
            true => tr("启用后，插件的代码以您的身份在此主机上运行。").to_string(),
            false => String::new(),
        },
        items,
        button: tr("启用").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use fr_core::form::Field;
    use fr_core::library::{Given, Item, OFFICIAL, Origin};

    use super::*;
    use crate::store::{installed_view, store_view};

    const ACME: &str = "https://github.com/acme/kuai-plugins";

    fn listed(name: &str, source: &str, kind: &str) -> Listed {
        Listed {
            item: Item {
                name: name.into(),
                version: "1.0.0".into(),
                about: format!("{name} 的介绍"),
                offers: vec![Given {
                    kind: kind.into(),
                    name: name.into(),
                    ..Given::default()
                }],
                ..Item::default()
            },
            source: source.into(),
            official: source == OFFICIAL,
            ..Listed::default()
        }
    }

    fn plugin(name: &str, state: State) -> Plugin {
        Plugin {
            name: name.into(),
            version: "1.0.0".into(),
            state,
            store: true,
            official: true,
            source: OFFICIAL.into(),
            run: vec!["node".into(), "main.js".into()],
            digest: format!("<{name}>"),
            ..Plugin::default()
        }
    }

    /// 一台主机，和看着它的这一端。
    struct Host {
        listing: Listing,
        plugins: Plugins,
        batch: Batch,
        /// 装不上、启用不了的：名字 → 原因
        bad: BTreeMap<&'static str, &'static str>,
        /// 收到的请求
        asked: Vec<String>,
    }

    impl Host {
        fn new(listed: Vec<Listed>, plugins: Vec<Plugin>) -> Host {
            let origin = |url: &str| Origin {
                url: url.into(),
                official: url == OFFICIAL,
                fetched: 1,
                ..Origin::default()
            };
            Host {
                listing: Listing {
                    plugins: listed,
                    sources: vec![origin(OFFICIAL), origin(ACME)],
                    ..Listing::default()
                },
                plugins: Plugins {
                    plugins,
                    ..Plugins::default()
                },
                batch: Batch::default(),
                bad: BTreeMap::new(),
                asked: Vec::new(),
            }
        }

        fn view(&self, query: &str, tag: &str) -> StoreView {
            let (all, plugins, here) = (&self.listing, &self.plugins, StoreHere::default());
            let mut view = store_view(all, plugins, &[], &here, query, tag, "");
            self.batch.store(&mut view, all, plugins, &[], &here);
            view
        }

        fn mine(&self) -> InstalledView {
            let mut view = installed_view(&self.plugins, "", "");
            let here = StoreHere::default();
            (self.batch).installed(&mut view, &self.listing, &self.plugins, &[], &here);
            view
        }

        fn bar(&self) -> [String; 4] {
            let bar = self.view("", "").bar.unwrap_or_default();
            [bar.text, bar.main, bar.only, bar.all]
        }

        fn all(&mut self, query: &str, tag: &str) {
            let rest = self.view(query, tag).bar.unwrap().rest;
            self.batch.pick(&rest);
        }

        fn start(&mut self, enable: bool) {
            let here = StoreHere::default();
            (self.batch).start(enable, &self.listing, &self.plugins, &[], &here);
            self.drive();
        }

        fn agree(&mut self) {
            self.batch.agree();
            self.drive();
        }

        /// 各端照着做的那个循环。
        fn drive(&mut self) {
            while let Some(call) = self.batch.next(&self.plugins) {
                assert!(self.batch.next(&self.plugins).is_none(), "一次只发一个");
                let done = self.answer(&call);
                self.batch.done(done.err().unwrap_or_default());
            }
        }

        fn answer(&mut self, call: &BatchCall) -> Result<(), &'static str> {
            let of = |key: &str| call.params[key].as_str().unwrap_or_default().to_string();
            let name = call.name.as_str();
            self.asked.push(match call.method {
                method::ADD => format!("装 {} {}", of("store"), of("source")),
                _ => format!("启用 {} {}", of("name"), of("digest")),
            });
            if let Some(why) = self.bad.get(name) {
                return Err(why);
            }
            let all = &mut self.plugins.plugins;
            if call.method == method::ADD {
                let source = of("source");
                all.push(Plugin {
                    official: source == OFFICIAL,
                    source,
                    ..plugin(name, State::Unconfirmed)
                });
                return Ok(());
            }
            let one = all.iter_mut().find(|one| one.name == name).unwrap();
            if !one.builtin && one.digest != of("digest") {
                return Err("又变了");
            }
            one.state = State::Enabled;
            Ok(())
        }

        fn state(&self, name: &str) -> Option<State> {
            let found = self.plugins.plugins.iter().find(|one| one.name == name);
            found.map(|one| one.state)
        }

        fn picked(&self) -> Vec<&str> {
            self.batch
                .picks
                .iter()
                .map(|one| one.name.as_str())
                .collect()
        }
    }

    #[test]
    fn 勾着的换分类搜索都在_勾不了的写明原因() {
        let mut windows = listed("wsl", OFFICIAL, "reach");
        windows.item.os = vec!["windows".into()];
        windows.blocked = "仅支持 Windows".into();
        let mut later = listed("later", OFFICIAL, "page");
        later.blocked = "需要新版 Kuai".into();
        let mut broken = plugin("broken", State::Broken);
        broken.note = "清单读不了".into();
        let mut host = Host::new(
            vec![
                listed("ntfy", OFFICIAL, "notify"),
                listed("todo", OFFICIAL, "page"),
                listed("off", OFFICIAL, "page"),
                listed("on", OFFICIAL, "page"),
                listed("broken", OFFICIAL, "page"),
                listed("ntfy", ACME, "notify"),
                windows,
                later,
            ],
            vec![
                plugin("off", State::Disabled),
                plugin("on", State::Enabled),
                broken,
            ],
        );
        let picks: Vec<(String, String, String)> = (host.view("", "").rows.into_iter())
            .map(|row| (row.name, row.pick.act, row.pick.tip))
            .collect();
        let want = |name: &str, act: &str, tip: &str| (name.into(), act.into(), tip.into());
        assert_eq!(
            picks,
            [
                want("ntfy", "install", ""),
                want("todo", "install", ""),
                want("off", "enable", ""),
                want("on", "", ""),
                want("broken", "", "清单读不了"),
                want("ntfy", "install", ""),
                want("wsl", "", "仅支持 Windows"),
                want("later", "", "需要新版 Kuai"),
            ]
        );
        assert!(host.view("", "").bar.is_none());

        host.batch.toggle("off", OFFICIAL);
        assert_eq!(host.bar(), ["已选 1 个插件", "启用…", "", "全选 3"]);
        // 全选只加现在列着的；同名的只加一个
        host.all("", "notice");
        assert_eq!(host.picked(), ["off", "ntfy"]);
        let bar = host.view("", "notice").bar.unwrap();
        assert_eq!((bar.text.as_str(), bar.all.as_str()), ("已选 2 个插件", ""));
        assert_eq!(host.view("没有这个", "").bar.unwrap().text, "已选 2 个插件");
        assert_eq!(
            host.bar(),
            ["已选 2 个插件", "安装并启用…", "仅安装", "全选 3"]
        );
        // 换成另一个源里的
        host.batch.toggle("ntfy", ACME);
        let on: Vec<bool> = (host.view("", "").rows.iter())
            .map(|row| row.pick.on)
            .collect();
        assert_eq!(on, [false, false, true, false, false, true, false, false]);
        host.batch.toggle("ntfy", ACME);
        assert_eq!(host.picked(), ["off"]);
        // 装不了的，勾了也不算
        host.batch.toggle("wsl", OFFICIAL);
        assert_eq!(host.bar()[0], "已选 1 个插件");
        host.batch.clear();
        assert!(host.view("", "").bar.is_none());
    }

    #[test]
    fn 先都装上_一起确认_逐个启用_没成的留着() {
        let mut host = Host::new(
            vec![
                listed("ntfy", OFFICIAL, "notify"),
                listed("torn", OFFICIAL, "page"),
                listed("pods", ACME, "connect"),
                listed("old", OFFICIAL, "page"),
            ],
            vec![plugin("old", State::Changed)],
        );
        host.bad = [("torn", "连接超时")].into();
        for (name, source) in [("ntfy", OFFICIAL), ("torn", OFFICIAL), ("old", OFFICIAL)] {
            host.batch.toggle(name, source);
        }
        host.batch.toggle("pods", ACME);
        host.start(true);
        // 没装上的不影响别的；没确认一个也不启用
        assert_eq!(
            host.asked,
            [
                format!("装 ntfy {OFFICIAL}"),
                format!("装 torn {OFFICIAL}"),
                format!("装 pods {ACME}"),
            ]
        );
        assert_eq!(host.state("ntfy"), Some(State::Unconfirmed));
        let ask = host.batch.confirm().unwrap().clone();
        assert_eq!(ask.title, "启用 3 个插件？");
        assert_eq!(ask.lead, "启用后，插件的代码以您的身份在此主机上运行。");
        let names: Vec<&str> = ask.items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["ntfy", "old", "pods"]);
        // 和单个启用时说的一样
        let rows = host.plugins.view().rows;
        for item in &ask.items {
            let row = rows.iter().find(|row| row.name == item.name).unwrap();
            let one = (row.enable.as_ref().unwrap().confirm.clone()).unwrap();
            assert_eq!(
                (&item.points, &item.run, &item.source, &item.digest),
                (&one.points, &one.run, &one.source, &one.digest)
            );
            assert!(!item.points.is_empty() && item.lead.is_empty());
        }
        assert!(ask.items[2].points[0].contains("acme/kuai-plugins"));

        host.asked.clear();
        host.agree();
        assert_eq!(
            host.asked,
            ["启用 ntfy <ntfy>", "启用 old <old>", "启用 pods <pods>"]
        );
        assert_eq!(host.picked(), ["torn"]);
        let view = host.view("", "");
        assert_eq!(view.note.unwrap().lines, ["1 个插件安装失败：torn"]);
        let row = &view.rows[1];
        assert_eq!(
            (row.about.as_str(), row.failed),
            ("安装失败：连接超时", true)
        );
        assert!(row.pick.on);

        // 再来一次：这次成了，原因、那一条都不再写
        host.bad.clear();
        host.start(true);
        let ask = host.batch.confirm().unwrap();
        assert_eq!(
            (ask.title.as_str(), ask.lead.as_str()),
            ("启用插件「torn」？", "")
        );
        assert_eq!(
            ask.items[0].lead,
            "启用后，它的代码以您的身份在此主机上运行："
        );
        host.agree();
        let view = host.view("", "");
        assert!(view.bar.is_none() && view.note.is_none() && !view.rows[1].failed);
    }

    #[test]
    fn 正在做的写明第几个_那期间勾选不动() {
        let all = ["a", "b"]
            .map(|name| listed(name, OFFICIAL, "page"))
            .to_vec();
        let mut host = Host::new(all, vec![plugin("c", State::Disabled)]);
        host.listing.plugins.push(listed("c", OFFICIAL, "page"));
        host.batch.toggle("a", OFFICIAL);
        host.all("", "");
        let here = StoreHere::default();
        (host.batch).start(true, &host.listing, &host.plugins, &[], &here);
        let mut said = Vec::new();
        for _ in 0..2 {
            while let Some(call) = host.batch.next(&host.plugins) {
                let view = host.view("", "");
                let bar = view.bar.unwrap();
                assert!(bar.busy && bar.main.is_empty());
                let row = view.rows.iter().find(|row| row.act.tone == "busy").unwrap();
                assert_eq!(row.name, call.name);
                said.push(format!("{} {}", bar.text, row.act.label));
                host.batch.toggle("b", OFFICIAL);
                host.batch.clear();
                (host.batch).start(false, &host.listing, &host.plugins, &[], &here);
                assert_eq!(host.answer(&call), Ok(()));
                host.batch.done("");
            }
            host.batch.agree();
        }
        assert_eq!(
            said,
            [
                "正在安装 1/2 · a 正在安装…",
                "正在安装 2/2 · b 正在安装…",
                "正在启用 1/3 · a 正在启用…",
                "正在启用 2/3 · b 正在启用…",
                "正在启用 3/3 · c 正在启用…",
            ]
        );
        assert!(host.picked().is_empty());
    }

    #[test]
    fn 关掉确认框_装上的不启用_照样勾着() {
        let mut host = Host::new(vec![listed("ntfy", OFFICIAL, "notify")], Vec::new());
        host.batch.toggle("ntfy", OFFICIAL);
        host.start(true);
        host.batch.refuse();
        host.agree();
        assert_eq!(host.asked.len(), 1, "{:?}", host.asked);
        assert_eq!(host.state("ntfy"), Some(State::Unconfirmed));
        assert!(host.batch.confirm().is_none());
        assert_eq!(host.bar(), ["已选 1 个插件", "启用…", "", ""]);
        // 「已安装」里也勾着
        let mine = host.mine();
        assert!(mine.rows[0].pick.on);
        assert_eq!(mine.bar.unwrap().main, "启用…");
        host.batch.toggle("ntfy", "");
        assert!(host.picked().is_empty());
    }

    #[test]
    fn 只装的不问_也不启用() {
        let mut host = Host::new(
            vec![listed("ntfy", OFFICIAL, "notify")],
            vec![plugin("old", State::Unconfirmed)],
        );
        host.batch.toggle("ntfy", OFFICIAL);
        host.batch.toggle("old", "");
        host.start(false);
        assert_eq!(host.asked, [format!("装 ntfy {OFFICIAL}")]);
        assert!(host.batch.confirm().is_none());
        // 装着没启用的不动，照样勾着
        assert_eq!(host.picked(), ["old"]);
        assert!(host.view("", "").note.is_none());
    }

    /// 确认的是看到的那一份：确认框开着时、确认以后内容变了的不启用，单独说明。
    #[test]
    fn 看到以后又变了的不启用() {
        let names = ["a", "b", "c"];
        let have = names.map(|name| plugin(name, State::Unconfirmed)).to_vec();
        let mut host = Host::new(Vec::new(), have);
        for name in names {
            host.batch.toggle(name, "");
        }
        host.start(true);
        let seen = host.batch.confirm().unwrap().clone();
        // 开着确认框的时候，a 在别处更新了：框里还是原来的，不换成新的
        host.plugins.plugins[0].digest = "<新的>".into();
        assert_eq!(host.batch.confirm(), Some(&seen));
        host.batch.agree();
        // b 是请求到了主机才看出来变了，回来以后重读到的
        while let Some(call) = host.batch.next(&host.plugins) {
            assert_ne!(call.name, "a", "不是看到的那一份，连请求都不发");
            if call.name == "b" {
                host.plugins.plugins[1].digest = "<又一份>".into();
            }
            let done = host.answer(&call);
            host.batch.done(done.err().unwrap_or_default());
        }
        assert_eq!(host.asked, ["启用 b <b>", "启用 c <c>"]);
        let states = names.map(|name| host.state(name).unwrap());
        assert_eq!(
            states,
            [State::Unconfirmed, State::Unconfirmed, State::Enabled]
        );
        let mine = host.mine();
        assert_eq!(
            mine.note.unwrap().lines,
            ["2 个插件在确认期间内容已更改，未启用：a、b"]
        );
        assert_eq!(mine.rows[0].failed, "确认期间内容已更改，未启用");
        assert_eq!(host.picked(), ["a", "b"]);
        // 重新来一次，看到的是新的
        host.start(true);
        let again = host.batch.confirm().unwrap();
        let digests: Vec<&str> = again.items.iter().map(|one| one.digest.as_str()).collect();
        assert_eq!(digests, ["<新的>", "<又一份>"]);
    }

    #[test]
    fn 要填设置的最后一起列_内置的不用确认() {
        let shipped = |name: &str| Plugin {
            builtin: true,
            digest: String::new(),
            source: String::new(),
            store: false,
            ..plugin(name, State::Disabled)
        };
        let needy = Plugin {
            settings: vec![Field {
                id: "topic".into(),
                label: "主题".into(),
                required: true,
                ..Field::default()
            }],
            ..plugin("ntfy", State::Unconfirmed)
        };
        let mut host = Host::new(Vec::new(), vec![shipped("wsl"), needy, shipped("zip")]);
        host.batch.toggle("wsl", "");
        host.start(true);
        assert_eq!(host.asked, ["启用 wsl "], "都是内置的不问");

        host.batch.toggle("ntfy", "");
        host.batch.toggle("zip", "");
        host.start(true);
        let ask = host.batch.confirm().unwrap();
        let built = &ask.items[1];
        assert_eq!(
            (
                built.name.as_str(),
                built.source.as_str(),
                built.points.len()
            ),
            ("zip", "内置", 0)
        );
        host.agree();
        let note = host.mine().note.unwrap();
        assert_eq!(note.lines, Vec::<String>::new());
        assert_eq!(
            (note.lacks_text.as_str(), note.lacks),
            ("尚未填写设置", vec!["ntfy".into()])
        );
        host.batch.shut();
        assert!(host.mine().note.is_none());
    }

    #[test]
    fn 不带摘要的也要先确认() {
        // 开发模式的没有摘要
        let dev = Plugin {
            dev: true,
            digest: String::new(),
            ..plugin("mine", State::Disabled)
        };
        let mut host = Host::new(Vec::new(), vec![dev]);
        host.batch.toggle("mine", "");
        host.start(true);
        assert!(host.batch.confirm().is_some() && host.asked.is_empty());
    }
}
