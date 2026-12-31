//! 技能和别的主机同步（[`fr_core::ledger`]，一条一个）。
//!
//! 账上只记从哪个仓库的哪次提交来、正文的摘要、不给哪几家；正文由各台自己照提交号去取，取来的摘要不对不要。
//!
//! 留在原处、又在 git 仓库里的，账上只记哪个仓库的哪个目录（`follow`）：别的主机有这个仓库的，用它自己的那一份；没有的
//! 跟着默认分支走。没推送的改动别的主机看不到。
//!
//! 拷来的、不在仓库里的、随 Kuai 提供的、AI 加了还没允许的不同步。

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
    let at = |url: &str, path: &str| {
        Fields::from([
            ("url".to_string(), json!(url)),
            ("path".to_string(), json!(path)),
        ])
    };
    let mut fields = match &skill.from {
        _ if skill.asked.is_some() => return None,
        From::Stay { url, under, .. } if !url.is_empty() => {
            let mut fields = at(url, under);
            fields.insert("follow".into(), json!(true));
            fields
        }
        From::Git { url, path, .. } if skill.follow => {
            let mut fields = at(url, path);
            fields.insert("follow".into(), json!(true));
            fields
        }
        // 提交号不知道的（别的工具装的）别的主机取不了，更新过一次就有了
        From::Git {
            url,
            path,
            branch,
            commit,
        } if !commit.is_empty() => {
            let mut fields = at(url, path);
            fields.insert("branch".into(), json!(branch));
            fields.insert("commit".into(), json!(commit));
            fields.insert("tree".into(), json!(tree_of(&skill.files)));
            fields
        }
        From::Site { url, digest } => {
            let mut fields = at(url, "");
            fields.insert("digest".into(), json!(digest));
            fields.insert("tree".into(), json!(tree_of(&skill.files)));
            fields
        }
        _ => return None,
    };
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

/// 是同一个仓库的同一个目录。
fn at_same(skill: &Skill, to: &Fields) -> bool {
    match &skill.from {
        From::Git { url, path, .. } => url == text(to, "url") && path == text(to, "path"),
        _ => false,
    }
}

impl Lib {
    /// 这台主机上有那个仓库的工作副本、里面有这个技能的：留在那里用。
    fn copy_here(&self, name: &str, to: &Fields) -> Option<From> {
        let (url, under) = (text(to, "url"), text(to, "path"));
        // 路径是别的主机说的
        if (under.split('/')).any(|part| part == ".." || part.contains(':')) {
            return None;
        }
        let dir = (self.around.sources).copy_of(url)?.join(under);
        let seen = self.seen_in(&dir, &dir, &[]);
        let fits = dir.join(FILE).is_file() && seen.bad.is_empty() && seen.name == name;
        fits.then(|| From::Stay {
            path: crate::dirs::shown(&fr_core::dir::show(&dir)),
            url: url.to_string(),
            under: under.to_string(),
        })
    }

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
                self.remove(&name, false)?;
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
        let follow = to.get("follow") == Some(&json!(true));
        let mut commit = text(to, "commit").to_string();
        // 这台有那个仓库的，用自己的那一份
        if let Some(from) = Some(follow)
            .filter(|on| *on)
            .and_then(|_| self.copy_here(&name, to))
        {
            let had = now.as_ref().is_some_and(|now| now.from == from);
            if !had {
                if now.is_some() {
                    self.remove(&name, false)?;
                }
                let body = match &from {
                    From::Stay { path, .. } => PathBuf::from(crate::dirs::real(path)),
                    _ => PathBuf::new(),
                };
                self.keep(&name, &body, from, None)?;
            }
            self.kept.locked().change(|kept| {
                if let Some(one) = kept.skills.iter_mut().find(|one| one.name == name) {
                    one.off = off_of(to);
                }
            })?;
            self.settle();
            return Ok(self.find(&name).ok().as_ref().and_then(fields_of));
        }
        let same = (now.as_ref()).is_some_and(|now| match follow {
            true => now.follow && at_same(now, to),
            false => tree_of(&now.files) == text(to, "tree"),
        });
        if !same {
            let staged = self.take(&name, to)?;
            commit = staged.commit.clone();
            let files = sums(staged.dir()).map_err(Held::Failed)?;
            let about = tree::read(staged.dir(), FILE, TEXT).map(|text| api::head(&text).1);
            let _one = self.settling.locked();
            // 原来留在原处的：链接指着那里，先撤掉
            let stayed = now
                .as_ref()
                .filter(|now| matches!(now.from, From::Stay { .. }));
            for old in stayed.iter().flat_map(|now| &now.placed) {
                self.withdraw(stayed.unwrap_or(&Skill::default()), old);
            }
            let placed = match stayed {
                Some(_) => Vec::new(),
                None => now.as_ref().map_or(Vec::new(), |now| now.placed.clone()),
            };
            // 从别处拷来的没有原样可比，整个换
            let was = now.as_ref().filter(|now| renews(&now.from));
            let was = was.map(|now| &now.files);
            self.store(&name, staged.dir(), &files, true, (was, &[]))?;
            self.kept.locked().change(|kept| {
                let made = Skill {
                    name: name.clone(),
                    about: about.unwrap_or_default(),
                    files,
                    placed,
                    ..now.clone().unwrap_or_default()
                };
                kept.skills.retain(|one| one.name != name);
                kept.skills.push(made);
            })?;
        }
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.skills.iter_mut().find(|one| one.name == name) {
                let url: String = text(to, "url").into();
                one.source = url.clone();
                one.follow = follow;
                one.from = match text(to, "digest") {
                    "" if follow && same => one.from.clone(),
                    "" => From::Git {
                        url,
                        path: text(to, "path").into(),
                        branch: text(to, "branch").into(),
                        commit,
                    },
                    digest => From::Site {
                        url,
                        digest: digest.into(),
                    },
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
        let key = format!("{name}@{}{}", text(to, "url"), text(to, "tree"));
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
        let (url, path) = (text(to, "url"), text(to, "path"));
        let follow = to.get("follow") == Some(&json!(true));
        let staged = match text(to, "digest") {
            "" => {
                let commit = match follow {
                    true => source::branch_head(url, "", "", &self.root)?,
                    false => text(to, "commit").to_string(),
                };
                library::take_dir(url, &commit, path, &beside)?
            }
            digest => library::take_site(url, name, digest, &beside)?,
        };
        let files = sums(staged.dir())?;
        // 内容和账上写的不是一份，或者不合规矩
        let seen = self.seen_in(staged.dir(), staged.dir(), &[]);
        if (!follow && tree_of(&files) != text(to, "tree")) || !files.contains_key(FILE) {
            return Err(tr("来源中已没有此技能").into());
        }
        match seen.bad.is_empty() || seen.name != name {
            true => Ok(staged),
            false => Err(seen.bad),
        }
    }
}
