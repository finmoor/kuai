//! 主机页的「技能」（同电脑版「管理此主机」的那一页，写的字、规则都在 [`fr_front::skills`]）。
//!
//! 同「MCP」（[`crate::mcp`]）：界面拿着主机回的那一份（[`Shelf`] 的 JSON），看的几样是照它算的函数，不联网；改动的几样是
//! [`Core`] 的方法，回改完以后的那一份。

use fr_core::protocol::CAP_SKILL_LIB;
use fr_core::skills::{
    Add, Adopt, Changes, Fetch, Fetched, Finding, Mend, Shelf, Shown, Switch, Update, method,
};
use fr_front::skills::{
    self as front, Place, SkillAdopt, SkillAllow, SkillAsk, SkillMend, SkillOne, SkillPage,
    SkillPick, SkillRelease, SkillSide, SkillSource, SkillText, SkillTouched, SkillTyped,
    SkillUpdate, SkillWay, Updated,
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

/// 另一台主机 `host` 上的：只有那台能用的，和它的程序自有的。
#[uniffi::export]
pub fn skill_there(shelf: String, host: String) -> SkillPage {
    front::there(&read(&shelf), &host)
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

/// 由 Kuai 接管各程序自有的一行（`SkillOwn` 的 `paths`）；链接失效的是 None。
#[uniffi::export]
pub fn skill_adopting(shelf: String, paths: Vec<String>) -> Option<SkillAdopt> {
    front::adopting(&read(&shelf), &paths)
}

/// 从 `source` 加时先问放哪；不是此主机文件夹的是空的，不问。
#[uniffi::export]
pub fn skill_adding(source: String) -> Vec<SkillWay> {
    front::adding(&source)
}

/// 去掉各程序自有的一行的确认。
#[uniffi::export]
pub fn skill_dropping(shelf: String, paths: Vec<String>) -> Option<SkillAsk> {
    front::dropping(&read(&shelf), &paths)
}

/// 程序 `program` 里的链接被人动过：恢复，还是保持现状。没动过的是 None。
#[uniffi::export]
pub fn skill_mending(shelf: String, name: String, program: String) -> Option<SkillMend> {
    front::mending(&read(&shelf), &name, &program)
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

    /// 取 `source` 来看有哪些，`path`、`only` 是只要里面的这一个：[`Fetched`] 的 JSON，交给 [`skill_found`]。
    pub fn skills_fetch(
        &self,
        host: String,
        source: String,
        path: String,
        only: String,
    ) -> Result<String, CoreError> {
        let ask = json!(Fetch { source, path, only });
        let fetched: Fetched = self.skills_ask(&host, method::FETCH, ask)?;
        Ok(json!(fetched).to_string())
    }

    /// 装上 `fetched` 里选着的几个；`stay`：主机上的文件夹里的，留在原处。
    pub fn skills_add(
        &self,
        host: String,
        fetched: String,
        names: Vec<String>,
        anyway: bool,
        stay: bool,
    ) -> Result<String, CoreError> {
        let fetched: Fetched = serde_json::from_str(&fetched).unwrap_or_default();
        let ask = Add {
            key: fetched.key,
            names,
            anyway,
            stay,
        };
        self.skills(&host, method::ADD, json!(ask))
    }

    /// 看一个文件，空着是正文。`fetched` 不空的是看没装的，`path` 不空的是看各程序自有的。
    pub fn skills_read(
        &self,
        host: String,
        fetched: String,
        name: String,
        path: String,
        file: String,
    ) -> Result<SkillText, CoreError> {
        let mut ask = json!({ "name": name, "path": path, "file": file });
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
        let also = self.also_gone(&host);
        front::removal(&read(&shelf), &name, &also)
    }

    pub fn skills_remove(&self, host: String, name: String) -> Result<String, CoreError> {
        self.skills(&host, method::REMOVE, json!({ "name": name }))
    }

    /// 整个来源的停止管理、删除，别的主机跟着删的也写上。
    pub fn skills_releasing(
        &self,
        host: String,
        shelf: String,
        source: String,
    ) -> Option<SkillRelease> {
        let shelf = read(&shelf);
        let also = self.also_gone(&host);
        front::releasing(&shelf, &source, &also)
    }

    /// `keep`：停止管理时链接留着。
    pub fn skills_release(
        &self,
        host: String,
        names: Vec<String>,
        keep: bool,
    ) -> Result<String, CoreError> {
        let ask = json!({ "names": names, "keep": keep });
        self.skills(&host, method::REMOVE, ask)
    }

    /// 由 Kuai 接管 `paths` 上的几个；`auto`：以后新增的自动加入。
    pub fn skills_adopt(
        &self,
        host: String,
        paths: Vec<String>,
        stay: bool,
        auto: bool,
    ) -> Result<String, CoreError> {
        let ask = Adopt {
            paths,
            stay: Some(stay),
            auto,
        };
        self.skills(&host, method::ADOPT, json!(ask))
    }

    /// 去掉各程序自有的。
    pub fn skills_drop(&self, host: String, paths: Vec<String>) -> Result<String, CoreError> {
        self.skills(&host, method::DROP, json!({ "paths": paths }))
    }

    /// 链接被人动过的：`back` 是恢复，不然保持现状。
    pub fn skills_mend(
        &self,
        host: String,
        name: String,
        program: String,
        back: bool,
    ) -> Result<String, CoreError> {
        let ask = Mend {
            name,
            program,
            back,
        };
        self.skills(&host, method::MEND, json!(ask))
    }

    /// 自动加入的看过了，不再标「新增」。
    pub fn skills_seen(&self, host: String, names: Vec<String>) -> Result<String, CoreError> {
        self.skills(&host, method::SEEN, json!({ "names": names }))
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
