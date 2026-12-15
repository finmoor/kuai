//! Tabby：`config.yaml`（Windows 在 `%APPDATA%\tabby`，Linux 在 `~/.config/tabby`）的 `profiles` 里
//! `type: ssh` 的。分组按 `groups` 里的 id 对到名称；跳板机是另一个配置的 id。密码存在系统钥匙串或
//! Tabby 的保险库里，不读。

use fr_core::ssh_import::{Batch, Candidate, ImportForward, target_of};
use fr_core::store::ForwardKind;
use serde_json::Value;

use super::Files;

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let text = match files {
        Some(files) => super::text(files.first()?),
        None => {
            let dirs = [
                super::env_dir("APPDATA").map(|dir| dir.join("tabby")),
                Some(super::home().join(".config").join("tabby")),
            ];
            let found = (dirs.into_iter().flatten())
                .find_map(|dir| Files::file(&dir.join("config.yaml")))?;
            super::text(found.first()?)
        }
    };
    Some(parse(&text))
}

pub fn parse(text: &str) -> Batch {
    let config = super::yaml::parse(text);
    let empty = Vec::new();
    let profiles = config["profiles"].as_array().unwrap_or(&empty);
    let groups = config["groups"].as_array().unwrap_or(&empty);
    let text_of = |value: &Value| match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let target = |profile: &Value| {
        let options = &profile["options"];
        let port = options["port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok());
        target_of(&text_of(&options["host"]), &text_of(&options["user"]), port)
    };
    let mut batch = Batch::default();
    for profile in profiles {
        if text_of(&profile["type"]) != "ssh" {
            continue;
        }
        let Some(destination) = target(profile) else {
            batch.skipped += 1;
            continue;
        };
        let options = &profile["options"];
        // 分组：新版写 id，旧版直接写名称
        let group = text_of(&profile["group"]);
        let group = (groups.iter())
            .find(|item| text_of(&item["id"]) == group)
            .map_or(group, |item| text_of(&item["name"]));
        let jump = Some(text_of(&options["jumpHost"]))
            .filter(|id| !id.is_empty())
            .map(|id| {
                profiles
                    .iter()
                    .find(|other| text_of(&other["id"]) == id)
                    .and_then(target)
            });
        let key = (options["privateKeys"].as_array())
            .and_then(|keys| keys.first())
            .and_then(|key| super::key_file(&text_of(key)));
        let forwards = (options["forwardedPorts"]
            .as_array()
            .unwrap_or(&empty)
            .iter())
        .filter_map(|item| {
            let kind = match text_of(&item["type"]).as_str() {
                "Local" => ForwardKind::Local,
                "Remote" => ForwardKind::Remote,
                "Dynamic" => ForwardKind::Dynamic,
                _ => return None,
            };
            let port = item["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())?;
            let target = match kind {
                ForwardKind::Dynamic => String::new(),
                _ => format!(
                    "{}:{}",
                    text_of(&item["targetAddress"]),
                    text_of(&item["targetPort"])
                ),
            };
            Some(ImportForward { kind, port, target })
        })
        .collect();
        let name = Some(text_of(&profile["name"])).filter(|name| !name.is_empty());
        batch.items.push(Candidate {
            name: name.unwrap_or_else(|| destination.clone()),
            destination,
            groups: (!group.is_empty()).then_some(group).into_iter().collect(),
            password_auth: text_of(&options["auth"]) == "password",
            key,
            jump_lost: jump.as_ref().is_some_and(Option::is_none),
            jump: jump.flatten(),
            forwards,
            forward_agent: options["agentForward"].as_bool() == Some(true),
            on: true,
            ..Candidate::default()
        });
    }
    batch
}
