//! 技能和别的主机同步（[`fr_core::ledger`]，一条一个）。
//!
//! 账上只记从哪个仓库的哪次提交来、正文的摘要、不给哪几家；正文由各台自己照提交号去取，取来的摘要不对不要。
//! 从本机目录装的、随 Kuai 提供的、AI 加了还没允许的不同步。

use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::ledger::{self, Fields, Item};
use serde_json::json;

use super::*;
use crate::native::library;
use crate::replica::homes::{Held, Home, Swap};

/// 没取成的隔多久再试
const AGAIN: Duration = Duration::from_secs(300);

/// 照账上的取正文，取到哪一步了。
pub(super) enum Taking {
    Busy,
    Done(source::Staged),
    Failed(String, Instant),
}

/// 正文的摘要。
fn tree_of(files: &BTreeMap<String, String>) -> String {
    fr_core::mcp::digest_of(&json!(files).to_string())
}

/// 同步的是哪几个。
fn fields_of(skill: &Skill) -> Option<Fields> {
    let From::Git {
        url,
        path,
        branch,
        commit,
    } = &skill.from
    else {
        return None;
    };
    if skill.asked.is_some() {
        return None;
    }
    let mut fields = Fields::from([
        ("url".to_string(), json!(url)),
        ("path".to_string(), json!(path)),
        ("branch".to_string(), json!(branch)),
        ("commit".to_string(), json!(commit)),
        ("tree".to_string(), json!(tree_of(&skill.files))),
    ]);
    if !skill.off.is_empty() {
        fields.insert("off".into(), json!(skill.off));
    }
    Some(fields)
}

fn text<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn off_of(fields: &Fields) -> BTreeSet<String> {
    let off = fields.get("off").cloned().unwrap_or_default();
    serde_json::from_value(off).unwrap_or_default()
}

impl Lib {
    /// 存着的变没变：开着的页面据此重读。放到了哪几处不算。
    pub fn mark(&self) -> String {
        let mut kept = self.kept.locked();
        let all: Vec<Skill> = (kept.get().skills.iter())
            .map(|skill| Skill {
                placed: Vec::new(),
                ..skill.clone()
            })
            .collect();
        fr_core::mcp::digest_of(&json!(all).to_string())
    }

    pub fn read_sync(&self) -> Result<Home, String> {
        let mut kept = self.kept.locked();
        kept.ready().map_err(|err| format!("{err:#}"))?;
        let item = |skill: &Skill| {
            Some(Item {
                key: ledger::key(ledger::SKILL, &skill.name),
                fields: fields_of(skill)?,
                since: None,
            })
        };
        Ok(Home {
            items: kept.get().skills.iter().filter_map(item).collect(),
            ..Home::default()
        })
    }

    pub fn put_sync(self: &Arc<Self>, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let name = ledger::id_of(&step.key).to_string();
        self.kept.locked().ready()?;
        let now = self.find(&name).ok();
        if now.as_ref().and_then(fields_of) != step.from {
            return Err(Held::Moved);
        }
        let Some(to) = &step.to else {
            if now.is_some() {
                self.remove(&name)?;
            }
            return Ok(None);
        };
        let bad = || Held::Failed(tr("内容无法识别").to_string());
        if !api::is_name(&name) || name == api::BUILTIN {
            return Err(bad());
        }
        // 这台上从别处装的同名技能，不盖掉
        if step.from.is_none() && now.is_some() {
            return Err(Held::Failed(tf!(
                "已有同名技能 {name}",
                name = name.as_str()
            )));
        }
        let same = (now.as_ref()).is_some_and(|now| tree_of(&now.files) == text(to, "tree"));
        if !same {
            let staged = self.take(&name, to)?;
            let files = sums(staged.dir()).map_err(Held::Failed)?;
            let about = tree::read(staged.dir(), FILE, TEXT).map(|text| api::head(&text).1);
            let _one = self.settling.locked();
            self.store(&name, staged.dir(), &files)?;
            self.kept.locked().change(|kept| {
                let made = Skill {
                    name: name.clone(),
                    about: about.unwrap_or_default(),
                    files,
                    ..now.clone().unwrap_or_default()
                };
                kept.skills.retain(|one| one.name != name);
                kept.skills.push(made);
            })?;
        }
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.skills.iter_mut().find(|one| one.name == name) {
                one.from = From::Git {
                    url: text(to, "url").into(),
                    path: text(to, "path").into(),
                    branch: text(to, "branch").into(),
                    commit: text(to, "commit").into(),
                };
                one.off = off_of(to);
                one.newer.clear();
            }
        })?;
        self.settle();
        Ok(self.find(&name).ok().as_ref().and_then(fields_of))
    }

    /// 取好了的正文；还没取的在后台取，取完叫同步再来换。
    fn take(self: &Arc<Self>, name: &str, to: &Fields) -> Result<source::Staged, Held> {
        let key = format!("{name}@{}", text(to, "tree"));
        let mut taking = self.taking.locked();
        match taking.remove(&key) {
            Some(Taking::Done(staged)) => return Ok(staged),
            Some(Taking::Failed(why, at)) if at.elapsed() < AGAIN => {
                taking.insert(key, Taking::Failed(why.clone(), at));
                return Err(Held::Failed(why));
            }
            Some(Taking::Busy) => {
                taking.insert(key, Taking::Busy);
                return Err(Held::Busy);
            }
            _ => {}
        }
        taking.insert(key.clone(), Taking::Busy);
        drop(taking);
        let (lib, to, name) = (self.clone(), to.clone(), name.to_string());
        std::thread::spawn(move || {
            let got = lib.take_now(&name, &to);
            let made = match got {
                Ok(staged) => Taking::Done(staged),
                Err(why) => {
                    crate::daemon::log(&format!("Cannot get skill {name}: {why}"));
                    Taking::Failed(why, Instant::now())
                }
            };
            lib.taking.locked().insert(key, made);
            (lib.around.changed)();
        });
        Err(Held::Busy)
    }

    fn take_now(&self, name: &str, to: &Fields) -> Result<source::Staged, String> {
        let beside = self.root.join("skills-new");
        std::fs::create_dir_all(&beside).map_err(|err| err.to_string())?;
        let (url, path, commit) = (text(to, "url"), text(to, "path"), text(to, "commit"));
        let staged = library::take_dir(url, commit, path, &beside)?;
        let files = sums(staged.dir())?;
        // 内容和账上写的不是一份，或者不合规矩
        let seen = self.seen_in(staged.dir(), staged.dir(), &[]);
        if tree_of(&files) != text(to, "tree") || !files.contains_key(FILE) {
            return Err(tr("来源中已没有此技能").into());
        }
        match seen.bad.is_empty() || seen.name != name {
            true => Ok(staged),
            false => Err(seen.bad),
        }
    }
}
