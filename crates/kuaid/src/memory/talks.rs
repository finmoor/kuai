//! 整理要的：列出、读各家存着的对话，问模型，看额度（[`Talks`]）。

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};

use anyhow::Result;
use fr_core::agent::{Body, Item};
use fr_core::oneshot::{Able, Choice};
use fr_core::program::Program;
use fr_plugin::proto::Ref;

use super::tidy::{Talk, Talks};
use crate::conn::Shared;
use crate::native::caller::{self, Caller};

pub struct Real(pub Weak<Shared>);

impl Real {
    fn shared(&self) -> Result<Arc<Shared>> {
        self.0
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("shutting down"))
    }

    /// 用哪家，和列着的那一个。
    fn seat(&self, using: Option<Choice>) -> Option<(Choice, Able)> {
        let shared = self.0.upgrade()?;
        let presets = shared.presets();
        let setting = shared.native.oneshot_setting(&presets);
        let using = using.or_else(|| setting.using.clone())?;
        let seat = setting.seat(&using)?.clone();
        Some((using, seat))
    }
}

fn talk_of(reference: Ref, title: String, updated: u64, scheduled: bool) -> Talk {
    Talk {
        id: format!("{}/{}", reference.program, reference.conversation),
        title,
        updated,
        reference: serde_json::json!(reference),
        scheduled,
    }
}

/// 定时任务跑出来的对话：程序、会话号。
fn run_by_tasks(shared: &Shared) -> HashSet<(String, String)> {
    (shared.tasks).talks(|term| {
        let found = shared.native.term_reference(term)?;
        Some((found.program, found.conversation))
    })
}

impl Talks for Real {
    fn list(&self, dirs: &[String], since: u64) -> Vec<Talk> {
        let Ok(shared) = self.shared() else {
            return Vec::new();
        };
        let mut made: Vec<Talk> = Vec::new();
        let listed = shared.native.stored_talks(&shared.presets(), dirs, since);
        let runs = run_by_tasks(&shared);
        for one in listed {
            let key = (
                one.reference.program.clone(),
                one.reference.conversation.clone(),
            );
            let scheduled = one.scheduled || runs.contains(&key);
            let talk = talk_of(one.reference, one.title, one.updated, scheduled);
            if !made.iter().any(|old| old.id == talk.id) {
                made.push(talk);
            }
        }
        made.sort_by_key(|talk| std::cmp::Reverse(talk.updated));
        made
    }

    fn items(&self, talk: &Talk, since: u64) -> Result<(Vec<Item>, BTreeSet<String>)> {
        let reference: Ref = serde_json::from_value(talk.reference.clone())?;
        let shared = self.shared()?;
        let items = shared.native.talk_words(&reference, since)?;
        let said =
            |item: &&Item| matches!(&item.body, Body::User { text, .. } if !text.trim().is_empty());
        // 任务起的会话，头一句是它发的；接着同一个会话跑的，每次都发一遍
        let key = (reference.program, reference.conversation);
        let run = since == 0 && (talk.scheduled || run_by_tasks(&shared).contains(&key));
        let first = items.iter().find(said).filter(|_| run);
        let same = |item: &&Item| matches!(&item.body, Body::User { text, .. } if shared.tasks.sends(text));
        let sent = items.iter().filter(same).chain(first);
        let sent = sent.map(|item| item.id.clone()).collect();
        Ok((items, sent))
    }

    fn of_term(&self, term: &str) -> Option<Talk> {
        let reference = self.0.upgrade()?.native.term_reference(term)?;
        let now = fr_core::store::now_ms();
        Some(talk_of(reference, String::new(), now, false))
    }

    fn ask(
        &self,
        prompt: &str,
        using: Option<Choice>,
        stop: &Arc<AtomicBool>,
        heard: &dyn Fn(&str),
    ) -> Result<String> {
        let shared = self.shared()?;
        let _stops = caller::scoped(Some(Caller::nobody(stop.clone())));
        let (text, _) = (shared.native).oneshot_heard(prompt, using, &shared.presets(), heard)?;
        Ok(text)
    }

    fn using(&self, using: Option<Choice>) -> Option<(Choice, String)> {
        let (using, seat) = self.seat(using)?;
        Some((using, seat.name))
    }

    fn room(&self, using: Option<Choice>) -> Option<u8> {
        let (using, seat) = self.seat(using)?;
        let program = Program::by_id(&using.program)?;
        let read = (self.0.upgrade()?.native)
            .quota(program, &seat.command)?
            .ok()?;
        let used = (read.windows.iter())
            .filter(|window| window.scope.is_empty())
            .map(|window| window.used)
            .max()?;
        Some(100u8.saturating_sub(used))
    }

    fn busy(&self) -> bool {
        (self.0.upgrade()).is_none_or(|shared| crate::awake::working(&shared) > 0)
    }
}
