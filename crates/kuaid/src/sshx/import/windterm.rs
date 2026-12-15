//! WindTerm：会话在配置文件夹的 `terminal/user.sessions`（JSON 列表；配置文件夹默认 `~/.wind/profiles/
//! <名称>`，便携版在程序旁边，要手动选）。`session.group` 是分组，多级的用 `>` 隔开。密码由主密码加密，
//! 不读。

use fr_core::ssh::Target;
use fr_core::ssh_import::{Batch, Candidate, target_of};
use serde_json::Value;

use super::Files;

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let text = match files {
        Some(files) => super::text(files.first()?),
        None => {
            let roots = [
                Some(super::home().join(".wind").join("profiles")),
                super::env_dir("APPDATA").map(|dir| dir.join("WindTerm").join("profiles")),
            ];
            (roots.into_iter().flatten()).find_map(|root| {
                let profiles = Files::dir(&root, |name| name == "user.sessions")?;
                let (_, data) = profiles.iter().next()?;
                Some(super::text(data))
            })?
        }
    };
    Some(parse(&text))
}

pub fn parse(text: &str) -> Batch {
    let mut batch = Batch::default();
    let Ok(Value::Array(sessions)) = serde_json::from_str::<Value>(text) else {
        return batch;
    };
    let text_of = |value: &Value| match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    for session in &sessions {
        let field = |key: &str| text_of(&session[key]);
        // 目标可以写成 用户名@地址
        let parts = Target::parse(&field("session.target"));
        let user = match parts.user.is_empty() {
            true => field("session.user"),
            false => parts.user.clone(),
        };
        let port = field("session.port")
            .parse()
            .ok()
            .or_else(|| parts.port.parse().ok());
        let ssh = field("session.protocol").eq_ignore_ascii_case("ssh");
        let Some(destination) = target_of(&parts.host, &user, port).filter(|_| ssh) else {
            batch.skipped += 1;
            continue;
        };
        let groups = (field("session.group").split('>'))
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        let name = Some(field("session.label")).filter(|name| !name.is_empty());
        batch.items.push(Candidate {
            name: name.unwrap_or_else(|| parts.host.clone()),
            destination,
            groups,
            key: super::key_file(&field("ssh.identityFilePath")),
            on: true,
            ..Candidate::default()
        });
    }
    batch
}
