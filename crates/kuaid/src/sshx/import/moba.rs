//! MobaXterm：书签在 `MobaXterm.ini` 的 `[Bookmarks]`、`[Bookmarks_N]` 节（便携版在程序旁边，安装版在
//! `%APPDATA%\MobaXterm`，也可能存在注册表 `HKCU\Software\Mobatek\MobaXterm`）。`SubRep` 是文件夹，
//! 每一行是一个书签：`名称=#109#0%地址%端口%用户名%…`，109 是 SSH。密码由主密码加密，不读。

use fr_core::ssh_import::{Batch, Candidate, target_of};

use super::{Files, get, ini};

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let sections = match files {
        Some(files) => ini(&super::text(files.first()?)),
        None => locate()?,
    };
    Some(parse(&sections))
}

type Sections = Vec<(String, Vec<(String, String)>)>;

fn locate() -> Option<Sections> {
    let docs = super::xshell::documents();
    let files = [
        super::env_dir("APPDATA").map(|dir| dir.join("MobaXterm").join("MobaXterm.ini")),
        docs.map(|dir| dir.join("MobaXterm").join("MobaXterm.ini")),
    ];
    if let Some(found) = files
        .into_iter()
        .flatten()
        .find_map(|path| Files::file(&path))
    {
        return Some(ini(&super::text(found.first()?)));
    }
    #[cfg(windows)]
    {
        let key = super::registry::Key::user(r"Software\Mobatek\MobaXterm")?;
        let sections: Sections = (key.subkeys().into_iter())
            .filter(|name| name.to_lowercase().starts_with("bookmarks"))
            .filter_map(|name| {
                let values = key.sub(&name)?.values();
                let lines = values
                    .into_iter()
                    .map(|(field, value)| (field, value.text()));
                Some((name, lines.collect()))
            })
            .collect();
        (!sections.is_empty()).then_some(sections)
    }
    #[cfg(not(windows))]
    None
}

pub fn parse(sections: &Sections) -> Batch {
    let mut batch = Batch::default();
    for (section, lines) in sections {
        if !section.to_lowercase().starts_with("bookmarks") {
            continue;
        }
        let groups: Vec<String> = (get(lines, "SubRep").unwrap_or_default().split('\\'))
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        for (name, value) in lines {
            if name.eq_ignore_ascii_case("SubRep") || name.eq_ignore_ascii_case("ImgNum") {
                continue;
            }
            let Some(rest) = value.strip_prefix('#') else {
                continue;
            };
            let mut parts = rest.split('#');
            let kind = parts.next().unwrap_or_default();
            let fields: Vec<&str> = parts.next().unwrap_or_default().split('%').collect();
            let field = |at: usize| fields.get(at).copied().unwrap_or_default();
            let target = target_of(field(1), field(3), field(2).parse().ok());
            let Some(target) = target.filter(|_| kind == "109") else {
                batch.skipped += 1;
                continue;
            };
            let key = (field(14).contains(['\\', '/']))
                .then(|| super::key_file(&placeholders(field(14))))
                .flatten();
            batch.items.push(Candidate {
                name: name.clone(),
                destination: target,
                groups: groups.clone(),
                key,
                on: true,
                ..Candidate::default()
            });
        }
    }
    batch
}

/// MobaXterm 路径里的占位：`_ProfileDir_` 是主目录，`_CurrentDrive_` 是系统盘。
fn placeholders(path: &str) -> String {
    let home = super::home().to_string_lossy().into_owned();
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let drive = drive.trim_end_matches(':');
    path.replace("_ProfileDir_", &home)
        .replace("_CurrentDrive_", drive)
}
