//! 起一次 Claude Code 问它：能选什么（`initialize` 的回答）、额度（`get_usage`）。问完就结束，不花
//! 额度。走 `claude --input-format stream-json --output-format stream-json`，一行一条 JSON（Agent SDK
//! 用的就是这个接口）。

use std::time::{Duration, Instant};

use fr_core::agent::{Caps, Command, Mode, Model, Tier};
use fr_core::quota::{More, Window, money, parse_time};
use fr_plugin::proto::{Ctx, QuotaRead};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Launch, Lines};
use fr_plugin::serve::Reply;
use serde_json::{Value, json};

use crate::launch::unified_mode;

/// 不传给 Claude Code 的环境变量：在别的 Claude Code 里起的 kuaid 会带着这些
pub const DROP_ENV: [&str; 2] = ["CLAUDECODE", "CLAUDE_CODE_"];
/// 默认设的环境变量（预设命令里设了的照预设）：入口名；关掉 Artifact 工具
const DEFAULT_ENV: [(&str, &str); 2] = [
    ("CLAUDE_CODE_ENTRYPOINT", "kuai"),
    ("CLAUDE_CODE_ARTIFACT", "0"),
];
/// 一个问题最多等多久
const WAIT: Duration = Duration::from_secs(40);
/// 快速模式这一档的编号（模型列表里 `supportsFastMode` 的模型才有）
const FAST: &str = "fast";
/// 空的 MCP 配置，给 `--mcp-config`
const NO_MCP: &[u8] = br#"{"mcpServers":{}}"#;

/// 不起 MCP 服务：问完就结束，起了用不上，还会在半路被结束（有的 MCP 服务因此留下锁文件，之后起不来）。
/// 只带 `--strict-mcp-config` 时 `get_usage` 迟迟不答（2.1.341 实测），再给一份空的 `--mcp-config`
/// 约 4 秒就答。JSON 经 cmd 传不了，写成文件；写不了的只带前一个，慢一些。
pub fn no_mcp_args() -> Vec<String> {
    let dir = std::env::var_os("KUAI_PLUGIN_DATA");
    let path = dir.and_then(|dir| no_mcp_file(std::path::Path::new(&dir)));
    let mut args = vec!["--strict-mcp-config".to_string()];
    if let Some(path) = path {
        args.extend(["--mcp-config".to_string(), path]);
    }
    args
}

/// `dir`（插件自己的数据目录）里那份空的配置。它写着要运行什么，不能放在别的用户也写得了的临时目录里。
fn no_mcp_file(dir: &std::path::Path) -> Option<String> {
    let path = dir.join("no-mcp.json");
    let ready = std::fs::read(&path).is_ok_and(|bytes| bytes == NO_MCP)
        || std::fs::write(&path, NO_MCP).is_ok();
    ready.then(|| path.to_string_lossy().into_owned())
}

/// 启动参数。没选权限模式的会话是「完全访问」（root 上不许，退成「自动」），这里照样起，`initialize`
/// 报的当前模式就是新会话默认的。
fn args(ctx: &Ctx) -> Vec<String> {
    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--permission-prompt-tool=stdio",
    ]
    .map(String::from)
    .to_vec();
    match ctx.user.root {
        true => args.extend(["--permission-mode".into(), "auto".into()]),
        false => args.extend([
            "--allow-dangerously-skip-permissions".into(),
            "--permission-mode".into(),
            "bypassPermissions".into(),
        ]),
    }
    args
}

/// 设给程序的环境变量：预设命令里 `--settings` 设的（换配置目录），再补上 [`DEFAULT_ENV`] 里没设的。
pub fn env(ctx: &Ctx) -> Vec<(String, String)> {
    let cwd = (!ctx.cwd.is_empty()).then(|| std::path::Path::new(&ctx.cwd));
    let mut env = fr_core::task::command_settings_env(&ctx.command, cwd);
    let leading = fr_core::task::command_env(&ctx.command);
    for (name, default) in DEFAULT_ENV {
        if env.iter().any(|(key, _)| key == name) {
            continue;
        }
        // 命令前面设的照它的：继承来的 CLAUDE_CODE_* 都不传，要在这里补上
        let value = (leading.iter().rev())
            .find(|(key, _)| key == name)
            .map_or(default, |(_, value)| value.as_str());
        env.push((name.to_string(), value.to_string()));
    }
    env
}

fn start(ctx: &Ctx) -> Reply<Lines> {
    let (base, env) = (args(ctx), env(ctx));
    let launch = |args: &[String]| {
        Lines::start(&Launch {
            ctx,
            args,
            drop_env: &DROP_ENV,
            env: &env,
        })
    };
    let quiet: Vec<String> = base.iter().cloned().chain(no_mcp_args()).collect();
    // 文件路径经 cmd 传不过去的（带特殊字符）：照旧起 MCP
    launch(&quiet)
        .or_else(|_| launch(&base))
        .map_err(RpcError::other)
}

/// 问一句控制请求，等它的回答。没等到的报程序自己说的（没说就是超时）。
fn ask(lines: &mut Lines, id: &str, request: Value) -> Reply<Value> {
    let line = json!({ "type": "control_request", "request_id": id, "request": request });
    let silent = |lines: &Lines| match lines.complaint() {
        text if text.is_empty() => RpcError::new(RpcError::TIMEOUT, ""),
        text => RpcError::other(text),
    };
    if lines.write(&line).is_err() {
        return Err(silent(lines));
    }
    let answer = lines.wait(Instant::now() + WAIT, |value| {
        value["type"] == "control_response" && value["response"]["request_id"] == id
    });
    let Some(answer) = answer else {
        return Err(silent(lines));
    };
    let response = &answer["response"];
    if response["subtype"] == "error" {
        return Err(RpcError::other(
            response["error"].as_str().unwrap_or_default(),
        ));
    }
    Ok(response["response"].clone())
}

fn initialize(lines: &mut Lines) -> Reply<Value> {
    ask(
        lines,
        "init",
        json!({ "subtype": "initialize", "hooks": null }),
    )
}

/// `caps`：模型、思考深度、权限模式、命令。
pub fn caps(ctx: &Ctx) -> Reply<Caps> {
    let mut lines = start(ctx)?;
    let init = initialize(&mut lines)?;
    Ok(caps_of(&init, ctx.user.root))
}

/// `quota`：这个登录的订阅额度。
pub fn quota(ctx: &Ctx) -> Reply<QuotaRead> {
    let mut lines = start(ctx)?;
    let init = initialize(&mut lines)?;
    let usage = ask(&mut lines, "usage", json!({ "subtype": "get_usage" }))?;
    read_of(&init, &usage)
}

fn strings(value: &Value) -> Vec<String> {
    (value.as_array().into_iter().flatten())
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// `initialize` 回的 → 模型、模式、命令。
fn caps_of(init: &Value, root: bool) -> Caps {
    let listed = || init["models"].as_array().into_iter().flatten();
    let models: Vec<Model> = listed()
        .filter_map(|model| {
            let id = model["value"].as_str()?.to_string();
            let efforts = match model["supportsEffort"].as_bool() {
                Some(true) => strings(&model["supportedEffortLevels"]),
                _ => Vec::new(),
            };
            // 说明由客户端按语言给（Claude Code 只有英文的「同一模型、输出更快」）
            let tiers = match model["supportsFastMode"].as_bool() {
                Some(true) => vec![Tier {
                    id: FAST.to_string(),
                    name: "Fast".to_string(),
                    detail: String::new(),
                }],
                _ => Vec::new(),
            };
            Some(Model {
                default: id == "default",
                name: text(&model["displayName"]),
                detail: text(&model["description"]),
                efforts,
                tiers,
                id,
                ..Default::default()
            })
        })
        .collect();
    let auto = listed().any(|model| model["supportsAutoMode"].as_bool() == Some(true));
    let current = init["current_permission_mode"]
        .as_str()
        .and_then(unified_mode)
        .unwrap_or("supervised");
    let mut modes: Vec<Mode> = ["supervised", "edits"]
        .into_iter()
        .chain(auto.then_some("auto"))
        .chain((!root).then_some("full"))
        .chain(["plan"])
        .map(|id| Mode {
            id: id.to_string(),
            default: id == current,
        })
        .collect();
    if !modes.iter().any(|mode| mode.default)
        && let Some(first) = modes.first_mut()
    {
        first.default = true;
    }
    let mut commands: Vec<Command> = (init["commands"].as_array().into_iter().flatten())
        .filter_map(|command| {
            Some(Command {
                name: command["name"].as_str()?.to_string(),
                detail: text(&command["description"]),
                hint: text(&command["argumentHint"]),
                skill: false,
            })
        })
        .collect();
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    Caps {
        models,
        modes,
        commands,
        ..Default::default()
    }
}

/// 百分数 → 0～100 的整数（往上取：99.3 算 100，和 Claude Code 自己显示的一样）。
fn percent(used: f64) -> u8 {
    used.ceil().clamp(0., 100.) as u8
}

/// 订阅的写法：`max` → Max，`Claude Max` → Max。
fn plan_name(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.strip_prefix("Claude ").unwrap_or(raw);
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// 额外用量（金额以分计）、重置卡（`cedar_ember`：没有的是 null，旧版没有这一项）。有卡时的样子没有
/// 真实样本：只认数量、到期时间，认不出就不写。卡只能在会话里发 `/limit-reset` 用。
fn more(limits: &Value) -> More {
    let extra = &limits["extra_usage"];
    let decimals = extra["decimal_places"].as_u64().unwrap_or(2).min(4) as u32;
    let currency = extra["currency"].as_str().unwrap_or_default();
    let amount = |key: &str| {
        let cents = extra[key].as_f64()?;
        Some(money(
            cents / 10f64.powi(decimals as i32),
            currency,
            decimals,
        ))
    };
    let cards = limits.get("cedar_ember");
    let grants = || {
        (cards.into_iter())
            .flat_map(|cards| [&cards["persistent_grants"], &cards["grants"]])
            .filter_map(Value::as_array)
            .flatten()
    };
    let count = |value: &Value| {
        (["resets_left_total", "resets_left"].iter()).find_map(|key| value[key].as_u64())
    };
    let left = cards.and_then(|cards| match cards {
        Value::Null => Some(0),
        cards => count(cards).or_else(|| {
            let each: Vec<u64> = grants().map(|grant| count(grant).unwrap_or(1)).collect();
            (!each.is_empty()).then(|| each.iter().sum())
        }),
    });
    More {
        extra_usage: extra["is_enabled"].as_bool(),
        extra_left: String::new(),
        extra_spent: match (amount("used_credits"), amount("monthly_limit")) {
            (Some(used), Some(limit)) => format!("{used} / {limit}"),
            (Some(used), None) => used,
            (None, _) => String::new(),
        },
        resets_left: left.and_then(|n| u32::try_from(n).ok()),
        resets_until: grants()
            .filter_map(|grant| {
                (["expires_at", "ends_at"].iter())
                    .find_map(|key| grant[key].as_str().and_then(parse_time))
            })
            .min(),
        resets_command: match left {
            Some(1..) => "/limit-reset".to_string(),
            _ => String::new(),
        },
    }
}

/// `initialize`、`get_usage` 的回答 → 额度。新的 `rate_limits.limits` 里有各档（只算某个模型的那档带
/// 模型名）；没有它时看 `five_hour`、`seven_day`。
fn read_of(init: &Value, usage: &Value) -> Reply<QuotaRead> {
    let limits = &usage["rate_limits"];
    let mut windows: Vec<Window> = (limits["limits"].as_array().into_iter().flatten())
        .filter_map(|item| {
            let used = item["percent"]
                .as_f64()
                .or_else(|| item["percent_precise"].as_f64())?;
            let (span, minutes) = match item["group"].as_str() {
                Some("session") => ("5h", 300),
                Some("weekly") => ("7d", 10_080),
                Some("daily") => ("1d", 1440),
                _ => return None,
            };
            Some(Window {
                span: span.to_string(),
                scope: text(&item["scope"]["model"]["display_name"]),
                used: percent(used),
                resets: item["resets_at"].as_str().and_then(parse_time),
                minutes,
            })
        })
        .collect();
    if windows.is_empty() {
        let old = [
            ("five_hour", "5h", 300, ""),
            ("seven_day", "7d", 10_080, ""),
            ("seven_day_opus", "7d", 10_080, "Opus"),
            ("seven_day_sonnet", "7d", 10_080, "Sonnet"),
        ];
        windows = old
            .into_iter()
            .filter_map(|(key, span, minutes, scope)| {
                let window = &limits[key];
                let used = window["utilization"].as_f64()?;
                Some(Window {
                    span: span.to_string(),
                    scope: scope.to_string(),
                    used: percent(used),
                    resets: window["resets_at"].as_str().and_then(parse_time),
                    minutes,
                })
            })
            .collect();
    }
    if windows.is_empty() {
        return Err(RpcError::new(RpcError::UNEXPECTED, ""));
    }
    let plan = usage["subscription_type"]
        .as_str()
        .or_else(|| init["account"]["subscriptionType"].as_str())
        .unwrap_or_default();
    Ok(QuotaRead {
        identity: text(&init["stored_login_organization_uuid"]),
        plan: plan_name(plan),
        windows,
        more: more(limits),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 额外用量的金额_重置卡() {
        let on = more(&json!({"extra_usage": {
            "is_enabled": true, "monthly_limit": 50000, "used_credits": 27140, "currency": "USD"},
            "cedar_ember": null}));
        assert_eq!(on.extra_spent, "$271.40 / $500.00");
        assert_eq!((on.resets_left, on.resets_command.as_str()), (Some(0), ""));
        // 没设上限
        let free = json!({"extra_usage": {"is_enabled": true, "monthly_limit": null,
            "used_credits": 320, "currency": "EUR", "decimal_places": 2}});
        assert_eq!(more(&free).extra_spent, "€3.20");
        let cards = |value: Value| more(&json!({ "cedar_ember": value }));
        let some = cards(json!({"persistent_grants": [
            {"id": "a", "resets_left": 2, "ends_at": "2026-12-31T00:00:00Z"},
            {"id": "b", "ends_at": "2026-12-30T00:00:00Z"}]}));
        assert_eq!(some.resets_left, Some(3));
        assert_eq!(some.resets_until, parse_time("2026-12-30T00:00:00Z"));
        assert_eq!(some.resets_command, "/limit-reset");
        assert_eq!(cards(json!({"resets_left_total": 1})).resets_left, Some(1));
        // 认不出的不写
        assert_eq!(cards(json!({"other": true})).resets_left, None);
    }

    #[test]
    fn 空的_mcp_配置被改过的重新写_写不了的只关掉_mcp() {
        let dir = std::env::temp_dir().join(format!("kuai-no-mcp-{}", std::process::id()));
        assert_eq!(no_mcp_file(&dir), None);
        std::fs::create_dir_all(&dir).unwrap();
        let path = no_mcp_file(&dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), NO_MCP);
        std::fs::write(&path, br#"{"mcpServers":{"x":{"command":"x"}}}"#).unwrap();
        assert_eq!(no_mcp_file(&dir).as_ref(), Some(&path));
        assert_eq!(std::fs::read(&path).unwrap(), NO_MCP);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(no_mcp_args()[0], "--strict-mcp-config");
    }

    #[test]
    fn 模型和模式() {
        let init = json!({
            "models": [
                {"value": "default", "displayName": "Default", "description": "Opus",
                 "supportsEffort": true, "supportedEffortLevels": ["low", "high"],
                 "supportsAutoMode": true, "supportsFastMode": true},
                {"value": "haiku", "displayName": "Haiku"},
            ],
            "current_permission_mode": "bypassPermissions",
            "commands": [{"name": "review", "description": "Review", "argumentHint": "[pr]"},
                         {"name": "compact"}],
        });
        let caps = caps_of(&init, false);
        assert_eq!(caps.models.len(), 2);
        assert!(caps.models[0].default && caps.models[0].tiers[0].id == FAST);
        assert_eq!(caps.models[0].efforts, ["low", "high"]);
        assert!(caps.models[1].efforts.is_empty() && caps.models[1].tiers.is_empty());
        let modes: Vec<(&str, bool)> = (caps.modes.iter())
            .map(|mode| (mode.id.as_str(), mode.default))
            .collect();
        assert_eq!(
            modes,
            [
                ("supervised", false),
                ("edits", false),
                ("auto", false),
                ("full", true),
                ("plan", false)
            ]
        );
        assert_eq!(caps.commands[0].name, "compact");
        assert_eq!(caps.commands[1].hint, "[pr]");
        // root 上没有「完全访问」；当前模式不在列的，第一个算默认
        let caps = caps_of(&init, true);
        assert!(caps.modes.iter().all(|mode| mode.id != "full"));
        assert!(caps.modes[0].default);
    }

    #[test]
    fn 额度的新旧两种写法() {
        let init = json!({"stored_login_organization_uuid": "org-1",
            "account": {"subscriptionType": "Claude Max"}});
        let new = json!({"rate_limits": {
            "limits": [
                {"group": "session", "percent": 12.2, "resets_at": "2026-01-01T05:00:00Z"},
                {"group": "weekly", "percent_precise": 99.3,
                 "scope": {"model": {"display_name": "Fable"}}},
                {"group": "other", "percent": 1},
            ],
            "extra_usage": {"is_enabled": true}}});
        let read = read_of(&init, &new).unwrap();
        assert_eq!(
            (read.identity.as_str(), read.plan.as_str()),
            ("org-1", "Max")
        );
        assert_eq!(read.windows.len(), 2);
        assert_eq!(
            (read.windows[0].span.as_str(), read.windows[0].used),
            ("5h", 13)
        );
        assert!(read.windows[0].resets.is_some());
        assert_eq!(
            (read.windows[1].scope.as_str(), read.windows[1].used),
            ("Fable", 100)
        );
        assert_eq!(read.more.extra_usage, Some(true));
        // 旧版没有重置卡这一项
        assert_eq!(read.more.resets_left, None);
        let old = json!({"subscription_type": "pro", "rate_limits": {
            "five_hour": {"utilization": 3.0},
            "seven_day_opus": {"utilization": 50.0}}});
        let read = read_of(&init, &old).unwrap();
        assert_eq!(read.plan, "Pro");
        assert_eq!(read.windows[1].scope, "Opus");
        // 什么都没给；API 密钥登录没有额度
        let none = read_of(&init, &json!({})).unwrap_err();
        assert!(none.is(RpcError::UNEXPECTED));
        let key = json!({ "rate_limits_available": false, "rate_limits": null });
        assert!(read_of(&init, &key).is_err());
    }

    /// 2.1.337 的 `get_usage`（只留用到的字段）。
    #[test]
    fn 额度_真程序回的样子() {
        let init = json!({"stored_login_organization_uuid": "org-1",
            "account": {"subscriptionType": "Claude Max"}});
        let usage = json!({
            "subscription_type": "max",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": 27, "resets_at": "2026-12-05T20:09:59.774321+00:00" },
                "seven_day": { "utilization": 64, "resets_at": "2026-12-07T10:59:59.774343+00:00" },
                "extra_usage": { "is_enabled": false },
                "limits": [
                    { "kind": "session", "group": "session", "percent": 27, "percent_precise": 26.1,
                      "resets_at": "2026-12-05T20:09:59.774321+00:00", "scope": null },
                    { "kind": "weekly_all", "group": "weekly", "percent": 64, "percent_precise": 63.6,
                      "resets_at": "2026-12-07T10:59:59.774343+00:00", "scope": null },
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 100, "percent_precise": 99.3,
                      "resets_at": "2026-12-07T10:59:59.774506+00:00",
                      "scope": { "model": { "id": null, "display_name": "Fable" }, "surface": null } },
                ],
            },
        });
        let read = read_of(&init, &usage).unwrap();
        assert_eq!(
            (read.plan.as_str(), read.more.extra_usage),
            ("Max", Some(false))
        );
        let spans: Vec<(&str, &str, u8, u32)> = (read.windows.iter())
            .map(|w| (w.span.as_str(), w.scope.as_str(), w.used, w.minutes))
            .collect();
        assert_eq!(
            spans,
            [
                ("5h", "", 27, 300),
                ("7d", "", 64, 10_080),
                ("7d", "Fable", 100, 10_080)
            ]
        );
        // 2026-12-05T20:09:59Z
        assert_eq!(read.windows[0].resets, Some(1_796_501_399));
    }

    #[test]
    fn 预设里设的入口名照预设() {
        let ctx = Ctx {
            command: "CLAUDE_CODE_ENTRYPOINT=mine claude".into(),
            ..Ctx::default()
        };
        let env = env(&ctx);
        assert!(env.contains(&("CLAUDE_CODE_ENTRYPOINT".into(), "mine".into())));
        assert!(env.contains(&("CLAUDE_CODE_ARTIFACT".into(), "0".into())));
    }
}
