//! 输入框里打 `@` 时插件给的候选（`plugin.mention`）。几个插件一起问，到时候了有几个算几个；上回没赶上的
//! 不等它，免得一个慢的让每打一个字都等满时限。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use fr_core::i18n;
use fr_core::offers::Offer;
use fr_core::plugins::{MentionAsk, MentionItem, Mentions};
use fr_plugin::proto::{MentionList, MentionsListed};
use fr_plugin::rpc::RpcError;

use super::Native;
use super::caller::{self, Caller};
use super::running::both;
use crate::sync::LockExt as _;

/// 一共最多等这么久，把插件起起来的时间也算在里面
const WAIT: Duration = Duration::from_secs(2);
/// 没赶上的这么久以内不等它
const REST: Duration = Duration::from_secs(60);
/// 一种最多给几条：没说要几条时，和最多能要几条
const LIMIT: (usize, usize) = (20, 50);
/// 插进输入框的字最多这么长
const TEXT: usize = 16 << 10;
/// 名称、说明最多几个字
const LINE: usize = 200;

/// 没赶上、没答上来的几种：什么时候的事。
#[derive(Default)]
pub struct Slow(Mutex<HashMap<String, Instant>>);

impl Slow {
    fn has(&self, key: &str) -> bool {
        (self.0.locked().get(key)).is_some_and(|at| at.elapsed() < REST)
    }

    /// 记下来；原来没记着的返回 true。
    fn mark(&self, key: &str) -> bool {
        let before = self.0.locked().insert(key.to_string(), Instant::now());
        before.is_none_or(|at| at.elapsed() >= REST)
    }

    fn clear(&self, key: &str) {
        self.0.locked().remove(key);
    }
}

/// 一行字：去掉控制字符，截到 [`LINE`]。
fn line(text: &str) -> String {
    let text = text.trim().lines().next().unwrap_or_default();
    let mut out: String = (text.chars().filter(|c| !c.is_control()))
        .take(LINE)
        .collect();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}

/// 插件给的收拾一遍：没有字的、太长的不要，名称空着的写插进去的头一行。
fn tidy(key: &str, listed: MentionsListed, limit: usize) -> Vec<MentionItem> {
    let item = |one: fr_plugin::proto::MentionEntry| {
        let text: String = (one.text.chars())
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        (!text.trim().is_empty() && text.len() <= TEXT).then(|| MentionItem {
            label: match line(&one.label) {
                empty if empty.is_empty() => line(&text),
                label => label,
            },
            detail: line(&one.detail),
            mention: key.to_string(),
            text,
        })
    };
    (listed.items.into_iter().filter_map(item))
        .take(limit)
        .collect()
}

impl Native {
    /// `plugin.mention`。`cwd` 由调用的人填好。空的 `query` 只把插件起起来：刚打了一个 `@`。
    pub fn mentions(&self, ask: MentionAsk) -> Mentions {
        let plugins = &self.0.plugins;
        // 打字的时候不弹出来问他
        let caller = caller::current().map(Caller::silent);
        let client = caller.as_ref().and_then(|caller| caller.client);
        let offers: Vec<Offer> = (plugins.of_kind("mention"))
            .filter(|offer| client.is_none_or(|client| offer.fits(client)))
            // 起不来的隔一阵再试
            .filter(|offer| !plugins.resting(&offer.plugin))
            .collect();
        if ask.query.is_empty() {
            let names: HashSet<&String> = offers.iter().map(|offer| &offer.plugin).collect();
            std::thread::scope(|scope| {
                for name in names {
                    scope.spawn(move || plugins.get(name).is_ok());
                }
            });
            return Mentions::default();
        }
        let limit = match ask.limit {
            0 => LIMIT.0,
            limit => limit.min(LIMIT.1),
        };
        let until = Instant::now() + WAIT;
        let mut waiting: HashSet<usize> = HashSet::new();
        let mut found: Vec<Vec<MentionItem>> = vec![Vec::new(); offers.len()];
        let mut failed = BTreeMap::new();
        let (sender, receiver) = mpsc::channel();
        for (index, offer) in offers.iter().enumerate() {
            let key = offer.key();
            if !self.0.slow.has(&key) {
                waiting.insert(index);
            }
            let list = MentionList {
                mention: offer.id.clone(),
                query: ask.query.clone(),
                cwd: ask.cwd.clone(),
                session: ask.session.clone(),
                limit,
                by: Default::default(),
            };
            let (native, plugin) = (Native(Arc::clone(&self.0)), offer.plugin.clone());
            let (lang, caller, sender) = (i18n::lang(), caller.clone(), sender.clone());
            std::thread::spawn(move || {
                let _lang = i18n::scoped(Some(lang));
                let _caller = caller::scoped(caller);
                let running = native.0.plugins.get(&plugin);
                let listed: Result<MentionsListed, RpcError> =
                    running.and_then(|running| running.call("mention.list", &list));
                match &listed {
                    Ok(_) => native.0.slow.clear(&key),
                    Err(err) if err.is(RpcError::CANCELLED) => {}
                    Err(err) => {
                        if native.0.slow.mark(&key) {
                            crate::daemon::log(&format!(
                                "Could not get suggestions for {key}: {}",
                                err.log_message()
                            ));
                        }
                    }
                }
                let _ = sender.send((index, listed.map(|listed| tidy(&key, listed, limit))));
            });
        }
        drop(sender);
        let mut take = |index: usize, listed: Result<Vec<MentionItem>, RpcError>| match listed {
            Ok(items) => found[index] = items,
            Err(err) => drop(failed.insert(offers[index].key(), err.said())),
        };
        while !waiting.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            let Ok((index, listed)) = receiver.recv_timeout(left) else {
                break;
            };
            waiting.remove(&index);
            take(index, listed);
        }
        // 不等的那几个正好也到了
        for (index, listed) in receiver.try_iter() {
            waiting.remove(&index);
            take(index, listed);
        }
        for index in waiting {
            let key = offers[index].key();
            self.0.slow.mark(&key);
            let late = both(|| i18n::tr("2 秒内未返回结果").to_string());
            failed.insert(key, late.said());
        }
        Mentions {
            items: found.into_iter().flatten().collect(),
            failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use fr_plugin::proto::MentionEntry;

    use super::*;

    #[test]
    fn 插件给的收拾成一行名称_一行说明_没有字的不要() {
        let one = |text: &str, label: &str, detail: &str| MentionEntry {
            text: text.into(),
            label: label.into(),
            detail: detail.into(),
        };
        let listed = MentionsListed {
            items: vec![
                one(" \n", "空的", ""),
                one("a\u{1b}[31m\nb", "", "x\ny"),
                one("c", &"长".repeat(300), ""),
                one(&"d".repeat(TEXT + 1), "太长", ""),
                one("e", "", ""),
                one("f", "", ""),
            ],
        };
        let items = tidy("p/x", listed, 3);
        let shown: Vec<(&str, usize, &str)> = (items.iter())
            .map(|one| (one.text.as_str(), one.label.chars().count(), &*one.detail))
            .collect();
        assert_eq!(shown, [("a[31m\nb", 5, "x"), ("c", 201, ""), ("e", 1, "")]);
        assert!(items.iter().all(|one| one.mention == "p/x"));
    }

    #[test]
    fn 没赶上的歇一分钟_答上来了就不算() {
        let slow = Slow::default();
        assert!(!slow.has("a"));
        assert!(slow.mark("a") && !slow.mark("a"));
        assert!(slow.has("a") && !slow.has("b"));
        slow.clear("a");
        assert!(!slow.has("a"));
    }
}
