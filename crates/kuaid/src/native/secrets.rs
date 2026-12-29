//! 密钥来源（插件的 `[[secret]]`）：写成引用的密码（[`SecretRef`]）到要用时才取，取回来的不落盘，也不写进
//! 日志、收发记录、报错（[`super::mask`]）。
//!
//! 是替谁取的照 [`super::caller`]：他在场，插件可以请他解锁；不在场的只取得到已经解了锁的，锁着的报
//! [`RpcError::LOCKED`]，不等人。

use anyhow::Result;
use fr_core::form::{self, Field, Values};
use fr_core::i18n::tr;
use fr_core::offers::Offer;
use fr_core::plugins::{Secrets, SecretsAsk};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::secrets::SecretRef;
use fr_core::tf;
use fr_plugin::manifest::Manifest;
use fr_plugin::proto::{SecretGet, SecretGot, SecretList};
use fr_plugin::rpc::RpcError;

use super::Native;
use super::plugins::Plugins;
use super::points::failed;
use super::running::both;

/// 一次最多列几条
const MOST: usize = 1000;

impl Plugins {
    fn secret_source(&self, from: &str) -> Option<Offer> {
        let (plugin, id) = from.split_once('/')?;
        self.offer(plugin, "secret", id)
    }

    /// 取引用 `one` 说的那一条。报的错写明是哪个来源；要解锁的一律写「需要解锁」。
    pub fn take(&self, one: &SecretRef) -> Result<String, RpcError> {
        let (plugin, secret) = one.source().unwrap_or_default();
        let offer = (self.secret_source(&one.from))
            .ok_or_else(|| both(|| tf!("需要插件「{name}」", name = plugin)))?;
        let said = |err: RpcError| {
            crate::daemon::log(&format!(
                "Could not retrieve password from {}: {}",
                one.from,
                err.log_message()
            ));
            let words = both(|| match err.code {
                RpcError::LOCKED => tf!("需要解锁「{name}」", name = offer.shown()),
                _ => tf!(
                    "无法从「{name}」获取密码：{err}",
                    name = offer.shown(),
                    err = err.said()
                ),
            });
            RpcError {
                code: err.code,
                ..words
            }
        };
        let running = self.get(plugin).map_err(said)?;
        let ask = SecretGet {
            secret: secret.to_string(),
            name: one.name.clone(),
            by: Default::default(),
        };
        let got: SecretGot = running.call("secret.get", &ask).map_err(said)?;
        if got.value.is_empty() {
            let mut empty = both(|| tr("此条目没有密码").to_string());
            empty.code = RpcError::MISSING;
            return Err(said(empty));
        }
        running.mask(&got.value);
        Ok(got.value)
    }

    /// `values` 里写成引用的换成取来的：交给插件之前做。
    pub fn reveal(&self, fields: &[Field], mut values: Values) -> Result<Values, RpcError> {
        let refs: Vec<(String, SecretRef)> = form::refs(fields, &values)
            .map(|(field, one)| (field.id.clone(), one))
            .collect();
        for (id, one) in refs {
            values.insert(id, self.take(&one)?.into());
        }
        Ok(values)
    }

    /// 引用说的来源在不在：存的时候查，免得到连接时才知道写错了。
    pub fn vouch(&self, one: &SecretRef) -> Result<(), String> {
        match self.secret_source(&one.from) {
            Some(_) => Ok(()),
            None => Err(tf!("未找到密钥来源 {from}", from = one.from.as_str())),
        }
    }

    /// 同 [`Self::vouch`]，查一份值里新写的（`old` 里原样有的不查：插件可能正停用着）。
    pub fn vouch_all(&self, fields: &[Field], values: &Values, old: &Values) -> Result<(), String> {
        form::refs(fields, values)
            .filter(|(field, _)| values.get(&field.id) != old.get(&field.id))
            .try_for_each(|(_, one)| self.vouch(&one))
    }
}

/// 自己提供密钥来源的插件，设置里的密码不能写成引用：两个来源互相要，谁也起不来。
pub fn own_refs(manifest: &Manifest, values: &Values) -> Result<(), RpcError> {
    match !manifest.secret.is_empty() && form::refs(&manifest.settings, values).next().is_some() {
        true => Err(both(|| {
            tr("提供密钥来源的插件，其密码不能取自密钥来源").to_string()
        })),
        false => Ok(()),
    }
}

impl Native {
    /// 连接用的一份值里写成引用的换成取来的。
    pub fn reveal(&self, offer: &Offer, values: Values) -> Result<Values> {
        (self.0.plugins.reveal(&offer.fields, values)).map_err(|err| {
            let code = match err.is(RpcError::CANCELLED) {
                true => ErrorCode::Cancelled,
                false => ErrorCode::Failed,
            };
            ApiError::new(code, err.said()).into()
        })
    }

    /// 取引用 `one` 说的那一条；取不到是给人看的原因。
    pub fn take_secret(&self, one: &SecretRef) -> Result<String, String> {
        self.0.plugins.take(one).map_err(|err| err.said())
    }

    /// 存成一段文字的密码：是引用就换成取来的。
    pub fn reveal_text(&self, text: String) -> Result<String, String> {
        match SecretRef::read(&text) {
            Some(one) => self.take_secret(&one),
            None => Ok(text),
        }
    }

    /// 要存成一段文字的密码：是引用的查一遍来源在不在。
    pub fn vouch_text(&self, text: &str) -> Result<()> {
        let done = SecretRef::read(text).map_or(Ok(()), |one| self.0.plugins.vouch(&one));
        done.map_err(|said| ApiError::new(ErrorCode::BadRequest, said).into())
    }

    /// `plugin.secret.list`。
    pub fn secrets(&self, ask: SecretsAsk) -> Result<Secrets> {
        let plugins = &self.0.plugins;
        let offer = (plugins.secret_source(&ask.secret)).ok_or_else(|| {
            let missing = tf!("未找到密钥来源 {from}", from = ask.secret.as_str());
            ApiError::new(ErrorCode::NotFound, missing)
        })?;
        let list = SecretList {
            secret: offer.id.clone(),
            query: ask.query.trim().to_string(),
            by: Default::default(),
        };
        let mut found: Secrets = (plugins.get(&offer.plugin))
            .and_then(|running| running.call("secret.list", &list))
            .map_err(|err| match err.is(RpcError::LOCKED) {
                true => ApiError::new(
                    ErrorCode::Failed,
                    tf!("需要解锁「{name}」", name = offer.shown()),
                ),
                false => failed(&offer.plugin, "secret provider")(err),
            })?;
        found.items.retain(|item| !item.name.trim().is_empty());
        found.items.truncate(MOST);
        Ok(found)
    }
}
