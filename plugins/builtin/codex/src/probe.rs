//! 起一次 `codex app-server` 问它：能选什么（`model/list`、`skills/list`、`config/read`）、额度
//! （`account/read`、`account/rateLimits/read`）。问完就结束，不花额度。

use std::time::{Duration, Instant};

use fr_core::agent::{Caps, Command, Mode, Model, TIER_STANDARD, Tier};
use fr_core::i18n::tr;
use fr_core::quota::{More, Reset, Window, grouped, span_of};
use fr_plugin::proto::{Ctx, QuotaRead, QuotaResetAsk};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Launch, Lines};
use fr_plugin::serve::Reply;
use serde_json::{Value, json};

/// 起来到问完最多等多久
const WAIT: Duration = Duration::from_secs(60);

/// 起来、握过手的服务。
struct Server {
    lines: Lines,
    deadline: Instant,
    next: u64,
}

impl Server {
    fn start(ctx: &Ctx) -> Reply<Server> {
        let lines = Lines::start(&Launch {
            ctx,
            args: &["app-server".to_string()],
            drop_env: &[],
            env: &[],
        })
        .map_err(RpcError::other)?;
        let mut server = Server {
            lines,
            deadline: Instant::now() + WAIT,
            next: 0,
        };
        let info = json!({
            "clientInfo": { "name": "kuai", "title": "Kuai", "version": env!("CARGO_PKG_VERSION") },
        });
        server.call("initialize", info)?;
        let ready = json!({ "method": "initialized", "params": {} });
        (server.lines.write(&ready)).map_err(|_| server.silent())?;
        Ok(server)
    }

    /// 没等到回答：程序自己说了什么报什么，没说就是超时。
    fn silent(&self) -> RpcError {
        match self.lines.complaint() {
            text if text.is_empty() => RpcError::new(RpcError::TIMEOUT, ""),
            text => RpcError::other(text),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Reply<Value> {
        self.next += 1;
        let id = self.next;
        let line = json!({ "id": id, "method": method, "params": params });
        if self.lines.write(&line).is_err() {
            return Err(self.silent());
        }
        let answer = (self.lines).wait(self.deadline, |value| {
            value["id"].as_u64() == Some(id) && value.get("method").is_none()
        });
        let Some(answer) = answer else {
            return Err(self.silent());
        };
        if let Some(error) = answer.get("error") {
            return Err(RpcError::other(
                error["message"].as_str().unwrap_or("error"),
            ));
        }
        Ok(answer["result"].clone())
    }
}

/// `caps`：模型、思考深度、权限模式、技能。
pub fn caps(ctx: &Ctx) -> Reply<Caps> {
    let mut server = Server::start(ctx)?;
    let home = match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    };
    let listed = server.call("model/list", json!({}))?;
    // 技能、配置问不到（旧版没有这些方法）不影响模型列表
    let skills = server.call("skills/list", json!({ "cwds": [home] }));
    let config = server.call("config/read", json!({ "cwd": home }));
    let models = models(&listed);
    let tier = match &config {
        Ok(config) => config_tier(config, &models),
        Err(_) => String::new(),
    };
    Ok(Caps {
        models,
        modes: modes(),
        commands: skills.as_ref().map(skills_of).unwrap_or_default(),
        steer: true,
        tier,
        ..Caps::default()
    })
}

/// `quota`：这个登录的订阅额度。
pub fn quota(ctx: &Ctx) -> Reply<QuotaRead> {
    let mut server = Server::start(ctx)?;
    let account = server.call("account/read", json!({}))?;
    let limits = server.call("account/rateLimits/read", json!({}))?;
    read_of(&account, &limits)
}

/// `quota.reset`：用掉一张重置卡（先到期的那张由服务端挑）。
pub fn quota_reset(ask: &QuotaResetAsk) -> Reply<Reset> {
    let mut server = Server::start(&ask.ctx)?;
    let used = server.call(
        "account/rateLimitResetCredit/consume",
        json!({ "idempotencyKey": ask.id }),
    )?;
    reset_of(&used)
}

fn reset_of(used: &Value) -> Reply<Reset> {
    let not = |note: &str| Reset {
        done: false,
        note: note.to_string(),
    };
    Ok(match used["outcome"].as_str() {
        // 同一次问了两遍的，头一遍已经用掉
        Some("reset" | "alreadyRedeemed") => Reset {
            done: true,
            note: String::new(),
        },
        Some("nothingToReset") => not(tr("额度尚未使用，无需重置")),
        Some("noCredit") => not(tr("没有可用的重置卡")),
        _ => return Err(RpcError::new(RpcError::UNEXPECTED, "")),
    })
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn modes() -> Vec<Mode> {
    ["supervised", "edits", "auto", "full"]
        .into_iter()
        .map(|id| Mode {
            id: id.to_string(),
            default: id == "auto",
        })
        .collect()
}

/// `skills/list` 的回答 → `$` 菜单列的。关掉的不列。
fn skills_of(result: &Value) -> Vec<Command> {
    let entries = result["data"].as_array().into_iter().flatten();
    entries
        .flat_map(|entry| entry["skills"].as_array().into_iter().flatten())
        .filter(|skill| skill["enabled"].as_bool() != Some(false))
        .filter_map(|skill| {
            Some(Command {
                name: skill["name"].as_str()?.to_string(),
                detail: skill["shortDescription"]
                    .as_str()
                    .or_else(|| skill["description"].as_str())
                    .unwrap_or_default()
                    .to_string(),
                hint: String::new(),
                skill: true,
            })
        })
        .collect()
}

/// `config/read` 回的 → 配置里的速度档（模型列表里的编号）；没配是空的。旧写法是名字（`fast`），对到
/// 编号（`priority`）；对不上的照原样。
fn config_tier(result: &Value, models: &[Model]) -> String {
    let Some(value) = result["config"]["service_tier"]
        .as_str()
        .filter(|tier| !tier.is_empty())
    else {
        return String::new();
    };
    let tiers = || models.iter().flat_map(|model| &model.tiers);
    tiers()
        .find(|tier| tier.id == value)
        .or_else(|| tiers().find(|tier| tier.name.eq_ignore_ascii_case(value)))
        .map_or_else(|| value.to_string(), |tier| tier.id.clone())
}

fn models(result: &Value) -> Vec<Model> {
    (result["data"].as_array().into_iter().flatten())
        .filter(|model| model["hidden"].as_bool() != Some(true))
        .filter_map(|model| {
            let id = model["id"]
                .as_str()
                .or_else(|| model["model"].as_str())?
                .to_string();
            Some(Model {
                name: text(&model["displayName"]),
                detail: text(&model["description"]),
                efforts: (model["supportedReasoningEfforts"].as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["reasoningEffort"].as_str().map(str::to_string))
                    .collect(),
                effort: text(&model["defaultReasoningEffort"]),
                default: model["isDefault"].as_bool() == Some(true),
                tiers: (model["serviceTiers"].as_array().into_iter().flatten())
                    .filter_map(|tier| {
                        let id = tier["id"].as_str().filter(|id| !id.is_empty())?;
                        // 标准速度客户端自己列
                        (id != TIER_STANDARD).then(|| Tier {
                            id: id.to_string(),
                            name: text(&tier["name"]),
                            detail: text(&tier["description"]),
                        })
                    })
                    .collect(),
                id,
            })
        })
        .collect()
}

fn percent(used: f64) -> u8 {
    used.ceil().clamp(0., 100.) as u8
}

/// 订阅的写法：`plus` → Plus。
fn plan_name(raw: &str) -> String {
    let mut chars = raw.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `rateLimits` → 各档。没写长度的：前一个是 5 小时，后一个是每周。
fn windows(rate: &Value) -> Vec<Window> {
    [("primary", 300), ("secondary", 10_080)]
        .into_iter()
        .filter_map(|(key, fallback)| {
            let window = &rate[key];
            let used = window["usedPercent"].as_f64()?;
            let minutes = window["windowDurationMins"].as_u64().unwrap_or(fallback);
            Some(Window {
                span: span_of(minutes),
                scope: String::new(),
                used: percent(used),
                resets: window["resetsAt"].as_u64(),
                minutes: u32::try_from(minutes).unwrap_or(0),
            })
        })
        .collect()
}

/// 额外用量的余额（`credits`）、重置卡。
fn more(limits: &Value) -> More {
    let credits = &limits["rateLimits"]["credits"];
    let unlimited = credits["unlimited"].as_bool() == Some(true);
    let left = match credits["balance"].as_str() {
        _ if unlimited => String::new(),
        Some(balance) => match balance.trim().parse::<f64>() {
            // 小数只在余额不多时有用
            Ok(n) if n >= 100. || n.fract() == 0. => grouped(n, 0),
            Ok(n) => grouped(n, 2),
            Err(_) => balance.trim().to_string(),
        },
        None if credits["hasCredits"].as_bool() == Some(false) => "0".to_string(),
        None => String::new(),
    };
    let cards = &limits["rateLimitResetCredits"];
    More {
        extra_usage: unlimited.then_some(true),
        extra_left: left,
        extra_spent: String::new(),
        resets_left: (cards["availableCount"].as_u64()).and_then(|n| u32::try_from(n).ok()),
        resets_until: (cards["credits"].as_array().into_iter().flatten())
            .filter(|card| {
                card["status"]
                    .as_str()
                    .is_none_or(|status| status == "available")
            })
            .filter_map(|card| card["expiresAt"].as_u64())
            .min(),
        resets_command: String::new(),
    }
}

/// `account/read`、`account/rateLimits/read` 的回答 → 额度。
fn read_of(account: &Value, limits: &Value) -> Reply<QuotaRead> {
    let who = &account["account"];
    if who.is_null() {
        return Err(RpcError::new(RpcError::LOGIN, ""));
    }
    let rate = &limits["rateLimits"];
    let windows = windows(rate);
    if windows.is_empty() {
        return Err(RpcError::new(RpcError::UNEXPECTED, ""));
    }
    let plan = rate["planType"]
        .as_str()
        .or_else(|| who["planType"].as_str())
        .unwrap_or_default();
    // 同一个邮箱的个人版、团队版是两个订阅
    let identity: Vec<&str> = [&who["email"], &limits["accountId"]]
        .into_iter()
        .filter_map(Value::as_str)
        .collect();
    Ok(QuotaRead {
        identity: identity.join("/"),
        plan: plan_name(plan),
        windows,
        more: more(limits),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 模型和速度档() {
        let listed = json!({"data": [
            {"id": "gpt-a", "displayName": "A", "isDefault": true, "defaultReasoningEffort": "medium",
             "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "medium"}],
             "serviceTiers": [{"id": "default", "name": "Standard"}, {"id": "priority", "name": "Fast"}]},
            {"model": "gpt-b", "hidden": false},
            {"id": "gpt-hidden", "hidden": true},
        ]});
        let models = models(&listed);
        assert_eq!(models.len(), 2);
        assert!(models[0].default && models[0].effort == "medium");
        assert_eq!(models[0].efforts, ["low", "medium"]);
        assert_eq!(models[0].tiers.len(), 1);
        assert_eq!(models[1].id, "gpt-b");
        // 配置里按名字写的对到编号；对不上的照原样；没配是空的
        let tier = |value: &str| config_tier(&json!({"config": {"service_tier": value}}), &models);
        assert_eq!(tier("fast"), "priority");
        assert_eq!(tier("priority"), "priority");
        assert_eq!(tier("flex"), "flex");
        assert_eq!(config_tier(&json!({"config": {}}), &models), "");
    }

    #[test]
    fn 技能关掉的不列() {
        let skills = json!({"data": [{"skills": [
            {"name": "a", "shortDescription": "short", "description": "long"},
            {"name": "b", "enabled": false},
            {"name": "c", "description": "long"},
        ]}]});
        let commands = skills_of(&skills);
        let got: Vec<(&str, &str)> = (commands.iter())
            .map(|command| (command.name.as_str(), command.detail.as_str()))
            .collect();
        assert_eq!(got, [("a", "short"), ("c", "long")]);
        assert!(commands.iter().all(|command| command.skill));
    }

    #[test]
    fn 额度() {
        let account = json!({"account": {"email": "a@example.com", "planType": "plus"}});
        let limits = json!({"rateLimits": {
            "primary": {"usedPercent": 10.5, "windowDurationMins": 300, "resetsAt": 100},
            "secondary": {"usedPercent": 99.1}},
            "rateLimitResetCredits": {"availableCount": 2, "credits": [
                {"id": "a", "status": "available", "expiresAt": 300},
                {"id": "b", "status": "available", "expiresAt": 200},
                {"id": "c", "status": "redeemed", "expiresAt": 100}]}});
        let read = read_of(&account, &limits).unwrap();
        assert_eq!(
            (read.identity.as_str(), read.plan.as_str()),
            ("a@example.com", "Plus")
        );
        assert_eq!(
            (read.windows[0].span.as_str(), read.windows[0].used),
            ("5h", 11)
        );
        assert_eq!(
            (read.windows[1].minutes, read.windows[1].used),
            (10_080, 100)
        );
        assert_eq!(read.more.resets_left, Some(2));
        assert_eq!(read.more.resets_until, Some(200));
        assert_eq!(read.more.extra(), None);
        // 没登录、没给额度
        assert!(
            read_of(&json!({}), &limits)
                .unwrap_err()
                .is(RpcError::LOGIN)
        );
        let none = read_of(&account, &json!({})).unwrap_err();
        assert!(none.is(RpcError::UNEXPECTED));
    }

    #[test]
    fn 额外用量的余额() {
        let left = |credits: Value| more(&json!({"rateLimits": {"credits": credits}}));
        let some =
            left(json!({"hasCredits": true, "unlimited": false, "balance": "15765.7897130000"}));
        assert_eq!(some.extra_left, "15,765");
        assert_eq!(
            left(json!({"hasCredits": true, "balance": "9.5"})).extra_left,
            "9.50"
        );
        assert_eq!(
            left(json!({"hasCredits": false, "balance": "0"})).extra_left,
            "0"
        );
        assert_eq!(
            left(json!({"hasCredits": false, "balance": null})).extra_left,
            "0"
        );
        let unlimited = left(json!({"hasCredits": true, "unlimited": true, "balance": null}));
        assert_eq!(
            (unlimited.extra_usage, unlimited.extra_left.as_str()),
            (Some(true), "")
        );
        assert_eq!(left(Value::Null), More::default());
    }

    #[test]
    fn 用重置卡的结果() {
        let of = |outcome: &str| reset_of(&json!({ "outcome": outcome }));
        assert!(of("reset").unwrap().done);
        assert!(of("alreadyRedeemed").unwrap().done);
        let none = of("noCredit").unwrap();
        assert!(!none.done && !none.note.is_empty());
        assert!(!of("nothingToReset").unwrap().done);
        assert!(of("other").unwrap_err().is(RpcError::UNEXPECTED));
    }
}
