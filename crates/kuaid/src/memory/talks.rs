//! 整理要的：列出、读各家存着的对话，问模型，看额度（[`Talks`]）。

use std::sync::{Arc, Weak};

use anyhow::Result;
use fr_core::agent::Item;
use fr_core::oneshot::Choice;
use fr_core::program::Program;
use fr_plugin::proto::Ref;

use super::tidy::{Talk, Talks};
use crate::conn::Shared;

pub struct Real(pub Weak<Shared>);

impl Real {
    fn shared(&self) -> Result<Arc<Shared>> {
        self.0
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("shutting down"))
    }

    /// 用哪家、起它的命令。
    fn using(&self, using: Option<Choice>) -> Option<(Program, String)> {
        let shared = self.0.upgrade()?;
        let presets = shared.presets();
        let setting = shared.native.oneshot_setting(&presets);
        let using = using.or(setting.using)?;
        let able = setting.programs.into_iter();
        let command = (able.into_iter())
            .find(|one| one.program == using.program)?
            .command;
        Some((Program::by_id(&using.program)?, command))
    }
}

fn talk_of(reference: Ref, title: String, updated: u64) -> Talk {
    Talk {
        id: format!("{}/{}", reference.program, reference.conversation),
        title,
        updated,
        reference: serde_json::json!(reference),
    }
}

impl Talks for Real {
    fn list(&self, dirs: &[String], since: u64) -> Vec<Talk> {
        let Ok(shared) = self.shared() else {
            return Vec::new();
        };
        let mut made: Vec<Talk> = Vec::new();
        let listed = shared.native.stored_talks(&shared.presets(), dirs, since);
        for one in listed {
            let talk = talk_of(one.reference, one.title, one.updated);
            if !made.iter().any(|old| old.id == talk.id) {
                made.push(talk);
            }
        }
        made.sort_by_key(|talk| std::cmp::Reverse(talk.updated));
        made
    }

    fn items(&self, talk: &Talk) -> Result<Vec<Item>> {
        let reference: Ref = serde_json::from_value(talk.reference.clone())?;
        self.shared()?.native.talk_items(reference)
    }

    fn of_term(&self, term: &str) -> Option<Talk> {
        let reference = self.0.upgrade()?.native.term_reference(term)?;
        Some(talk_of(reference, String::new(), fr_core::store::now_ms()))
    }

    fn ask(&self, prompt: &str, using: Option<Choice>) -> Result<String> {
        let shared = self.shared()?;
        let (text, _) = shared.native.oneshot(prompt, using, &shared.presets())?;
        Ok(text)
    }

    fn room(&self, using: Option<Choice>) -> Option<u8> {
        let (program, command) = self.using(using)?;
        let read = self.0.upgrade()?.native.quota(program, &command)?.ok()?;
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
