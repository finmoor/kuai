//! AI 会话开头加的资料（清单 `[[context]]`，`plugin.context`）：几个插件一起问，到时候了有几个算几个。

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use fr_core::i18n::{self, tr};
use fr_core::offers::Offer;
use fr_core::plugins::{Background, BackgroundAsk, BackgroundPart};
use fr_plugin::proto::{ContextOpen, ContextText};
use fr_plugin::rpc::RpcError;

use super::Native;

/// 一共最多等这么久，把插件起起来的时间也算在里面
const WAIT: Duration = Duration::from_secs(2);

impl Native {
    /// 有没有插件给资料。
    pub fn has_background(&self) -> bool {
        self.0.plugins.of_kind("context").next().is_some()
    }

    /// `plugin.context`。
    pub fn background(&self, ask: &BackgroundAsk) -> Background {
        let offers: Vec<Offer> = self.0.plugins.of_kind("context").collect();
        let project = crate::projects::here().and_then(|projects| projects.of(&ask.cwd));
        let (project, dir) = project.map_or_else(Default::default, |one| (one.name, one.dir));
        let until = Instant::now() + WAIT;
        let (sender, receiver) = mpsc::channel();
        for (index, offer) in offers.iter().enumerate() {
            let open = ContextOpen {
                context: offer.id.clone(),
                cwd: ask.cwd.clone(),
                project: project.clone(),
                dir: dir.clone(),
                program: ask.program.clone(),
                how: match ask.how.as_str() {
                    "" => "start".into(),
                    how => how.into(),
                },
                limit: Background::ONE,
                by: Default::default(),
            };
            let (native, plugin) = (Native(Arc::clone(&self.0)), offer.plugin.clone());
            let (lang, sender) = (i18n::lang(), sender.clone());
            std::thread::spawn(move || {
                let _lang = i18n::scoped(Some(lang));
                let told: Result<ContextText, RpcError> = (native.0.plugins.get(&plugin))
                    .and_then(|running| running.call("context.open", &open));
                let _ = sender.send((index, told));
            });
        }
        drop(sender);
        let mut told: Vec<Option<Result<ContextText, RpcError>>> =
            offers.iter().map(|_| None).collect();
        while told.iter().any(Option::is_none) {
            let left = until.saturating_duration_since(Instant::now());
            let Ok((index, one)) = receiver.recv_timeout(left) else {
                break;
            };
            told[index] = Some(one);
        }
        let mut all = Background::default();
        for (offer, told) in offers.iter().zip(told) {
            let why = match told {
                Some(Ok(told)) => {
                    all.take(BackgroundPart {
                        context: offer.key(),
                        name: offer.shown().to_string(),
                        text: told.text,
                    });
                    continue;
                }
                Some(Err(err)) => err.said(),
                None => tr("2 秒内未返回结果").to_string(),
            };
            crate::daemon::log(&format!("No background from {}: {why}", offer.key()));
            all.left.insert(offer.key(), why);
        }
        all
    }
}
