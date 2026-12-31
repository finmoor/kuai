//! 主机页的「技能」（同电脑版「管理此主机」的那一页，写的字、规则都在 [`fr_front::skills`]）。
//!
//! 同「MCP」（[`crate::mcp`]）：界面拿着主机回的那一份（[`Shelf`] 的 JSON），看的几样是照它算的函数，不联网；改动的几样是
//! [`Core`] 的方法，回改完以后的那一份。

use fr_core::protocol::CAP_SKILL_LIB;
use fr_core::skills::{
    Add, Changes, Fetch, Fetched, Finding, Market, Shelf, Shown, Switch, Update, method,
};
use fr_front::skills::{
    self as front, Place, SkillAllow, SkillAsk, SkillListed, SkillOne, SkillPage, SkillPick,
    SkillSide, SkillSource, SkillText, SkillTouched, SkillTyped, SkillUpdate, Updated,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 更新以后：新的那一份，和要留意的几处（[`Finding`] 的 JSON 数组）。有要留意的是还没更新，没有的是空的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SkillsUpdated {
    pub shelf: String,
    pub findings: String,
}

fn read(shelf: &str) -> Shelf {
    serde_json::from_str(shelf).unwrap_or_default()
}

#[uniffi::export]
pub fn skill_page(shelf: String) -> SkillPage {
    front::page(&read(&shelf))
}

/// 主机页那一行写的：几个、要人处理的。
#[uniffi::export]
pub fn skill_side(shelf: String) -> SkillSide {
    front::side(&read(&shelf))
}

/// 单个技能；没有的是 None。
#[uniffi::export]
pub fn skill_one(shelf: String, name: String) -> Option<SkillOne> {
    front::one(&read(&shelf), &name)
}

/// 由 Kuai 接管的确认；链接收不了的是 None。
#[uniffi::export]
pub fn skill_adoption(shelf: String, path: String) -> Option<SkillAsk> {
    front::adoption(&read(&shelf), &path)
}

/// 确认会话里加的。
#[uniffi::export]
pub fn skill_allow(shelf: String, name: String) -> Option<SkillAllow> {
    front::allow(&read(&shelf), &name)
}

/// 添加页的框里写着的是什么。
#[uniffi::export]
pub fn skill_typed(text: String) -> SkillTyped {
    front::typed(&text)
}

/// 没搜时列的几个仓库。
#[uniffi::export]
pub fn skill_sources() -> Vec<SkillSource> {
    front::sources()
}

/// 取回来的一批：`fetched` 是 [`Core::skills_fetch`] 回的，`picked` 是选着的几个。
#[uniffi::export]
pub fn skill_found(fetched: String, picked: Vec<String>) -> SkillPick {
    let fetched: Fetched = serde_json::from_str(&fetched).unwrap_or_default();
    front::found(&fetched, &picked)
}

/// 搜到的：`found` 是 [`Core::skills_search`] 回的。
#[uniffi::export]
pub fn skill_market(shelf: String, found: String) -> Vec<SkillListed> {
    let found: Market = serde_json::from_str(&found).unwrap_or_default();
    front::market(&read(&shelf), &found)
}

/// 更新的那一页：`findings` 是 [`SkillsUpdated::findings`]。
#[uniffi::export]
pub fn skill_updating(name: String, changed: bool, findings: String) -> SkillUpdate {
    let findings: Vec<Finding> = serde_json::from_str(&findings).unwrap_or_default();
    front::updating(&name, changed, &findings)
}

impl Core {
    fn skills_ask<T: DeserializeOwned + Send + 'static>(
        &self,
        host: &str,
        method: &str,
        params: Value,
    ) -> Result<T, CoreError> {
        let conn = self.live(host)?;
        Ok(runtime().block_on(conn.mcp(method, params))?)
    }

    fn skills(&self, host: &str, method: &str, params: Value) -> Result<String, CoreError> {
        let shelf: Shelf = self.skills_ask(host, method, params)?;
        Ok(json!(shelf).to_string())
    }
}

#[uniffi::export]
impl Core {
    /// 主机页有没有「技能」一行：连着、主机有这项功能。
    pub fn can_skills(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_SKILL_LIB))
    }

    pub fn skills_list(&self, host: String) -> Result<String, CoreError> {
        self.skills(&host, method::LIST, json!({}))
    }

    /// 在 skills.sh 里搜：[`Market`] 的 JSON，交给 [`skill_market`]。
    pub fn skills_search(&self, host: String, query: String) -> Result<String, CoreError> {
        let found: Market = self.skills_ask(&host, method::MARKET, json!({ "query": query }))?;
        Ok(json!(found).to_string())
    }

    /// 取 `source` 来看有哪些，`only` 是只要这一个：[`Fetched`] 的 JSON，交给 [`skill_found`]。
    pub fn skills_fetch(
        &self,
        host: String,
        source: String,
        only: String,
    ) -> Result<String, CoreError> {
        let ask = json!(Fetch { source, only });
        let fetched: Fetched = self.skills_ask(&host, method::FETCH, ask)?;
        Ok(json!(fetched).to_string())
    }

    /// 装上 `fetched` 里选着的几个。
    pub fn skills_add(
        &self,
        host: String,
        fetched: String,
        names: Vec<String>,
        anyway: bool,
    ) -> Result<String, CoreError> {
        let fetched: Fetched = serde_json::from_str(&fetched).unwrap_or_default();
        let ask = Add {
            key: fetched.key,
            names,
            anyway,
        };
        self.skills(&host, method::ADD, json!(ask))
    }

    /// 看一个文件，空着是正文。`fetched` 不空的是看没装的。
    pub fn skills_read(
        &self,
        host: String,
        fetched: String,
        name: String,
        file: String,
    ) -> Result<SkillText, CoreError> {
        let mut ask = json!({ "name": name, "file": file });
        if let Ok(fetched) = serde_json::from_str::<Fetched>(&fetched) {
            ask["key"] = json!(fetched.key);
        }
        let shown: Shown = self.skills_ask(&host, method::READ, ask)?;
        Ok(front::text(&file, &shown))
    }

    /// 本地改过的 `places` 几处和库里的差在哪。
    pub fn skills_changes(
        &self,
        host: String,
        name: String,
        places: Vec<String>,
    ) -> Result<Vec<SkillTouched>, CoreError> {
        let mut got = Vec::new();
        for place in places {
            let ask = json!({ "name": name, "dir": place });
            let changes: Changes = self.skills_ask(&host, method::DIFF, ask)?;
            got.push(Place { place, changes });
        }
        Ok(front::touched(&got))
    }

    pub fn skills_switch(
        &self,
        host: String,
        name: String,
        program: String,
        on: bool,
    ) -> Result<String, CoreError> {
        self.skills(&host, method::SWITCH, json!(Switch { name, program, on }))
    }

    /// 允许看到的那一版。
    pub fn skills_permit(&self, host: String, ask: SkillAllow) -> Result<String, CoreError> {
        let ask = json!({ "name": ask.name, "digest": ask.digest });
        self.skills(&host, method::ALLOW, ask)
    }

    /// 删除的确认，别的主机跟着删的也写上。
    pub fn skills_removal(&self, host: String, shelf: String, name: String) -> Option<SkillAsk> {
        let also = self.sync_also_gone(host, front::sync_key(&name));
        front::removal(&read(&shelf), &name, &also)
    }

    pub fn skills_remove(&self, host: String, name: String) -> Result<String, CoreError> {
        self.skills(&host, method::REMOVE, json!({ "name": name }))
    }

    /// 由 Kuai 接管 `path` 上的那个。
    pub fn skills_adopt(&self, host: String, path: String) -> Result<String, CoreError> {
        self.skills(&host, method::ADOPT, json!({ "path": path }))
    }

    /// 有没有新版；`names` 空着是全部。
    pub fn skills_check(&self, host: String, names: Vec<String>) -> Result<String, CoreError> {
        self.skills(&host, method::CHECK, json!({ "names": names }))
    }

    /// 更新一个：改过的文件在 `take` 里的换成新的，别的留着。
    pub fn skills_update(
        &self,
        host: String,
        name: String,
        take: Vec<String>,
        anyway: bool,
    ) -> Result<SkillsUpdated, CoreError> {
        let ask = json!(Update { name, take, anyway });
        let got: Updated = self.skills_ask(&host, method::UPDATE, ask)?;
        Ok(SkillsUpdated {
            shelf: json!(got.shelf).to_string(),
            findings: match got.findings.is_empty() {
                true => String::new(),
                false => json!(got.findings).to_string(),
            },
        })
    }
}
