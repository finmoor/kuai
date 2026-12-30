//! 给 AI 程序的 kuai 技能（能力 `skill`，接口 `skill.*`，形状见 [`fr_core::skill`]）。
//!
//! - 正文：随程序编进来的 `skill/SKILL.md`（中文）、`skill/SKILL.en.md`（英文），版本就是 kuaid 的
//!   版本。按发起安装那一端的语言写，记下来，更新时照旧。
//! - 装到哪（[`list`]）：从这台主机的预设推出各程序读技能的目录：Claude Code 读配置目录下的 `skills`
//!   （`~/.claude`；命令前面、`--settings` 里或登录 shell 里设了 `CLAUDE_CONFIG_DIR` 的用它），Codex、
//!   OpenCode 读 `~/.agents/skills`，Antigravity CLI 读 `~/.gemini/config/skills`。经链接是同一个目录的
//!   并成一行。也能装到任意目录（手动添加，给 Kuai 不认识的程序）。
//! - 写实文件，不建链接：agy 不认技能目录里的目录联接。装过的记下（[`fr_core::skill::path`]），常驻进程
//!   启动时换成这一版（[`refresh`]）；只动带标记的，别人放的同名目录不碰。

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Result, bail};
use fr_core::i18n::{Lang, tr, trc};
use fr_core::program::{Program, Skills};
use fr_core::protocol::{ApiError, ErrorCode, Request, method as m};
use fr_core::skill::{
    InstallAsk, Marker, Records, ShowAsk, SkillDir, SkillList, SkillState, UninstallAsk, dir_key,
    look,
};
use fr_core::store::Store;
use fr_core::tf;
use serde_json::{Value, json};

use crate::VERSION;
use crate::launch_env::Env;

/// 正文。Windows 上检出的文件可能是 CRLF（`core.autocrlf`），统一成 LF：各平台编出来的一样
static ZH: LazyLock<String> =
    LazyLock::new(|| include_str!("../skill/SKILL.md").replace("\r\n", "\n"));
static EN: LazyLock<String> =
    LazyLock::new(|| include_str!("../skill/SKILL.en.md").replace("\r\n", "\n"));

/// 这一版的正文。
pub fn text(lang: Lang) -> &'static str {
    if lang.is_chinese() { &ZH } else { &EN }
}

/// 按记下的语言代码（`zh`、`en`）取正文；认不出的用中文。
fn text_of(code: &str) -> &'static str {
    text(Lang::parse(code).unwrap_or(Lang::Zh))
}

/// 记下的语言代码。
fn code(lang: Lang) -> &'static str {
    lang.bilingual_code()
}

/// 给客户端看的路径：Windows 上用 `/`。
fn shown(path: &Path) -> String {
    crate::dirs::shown(&path.to_string_lossy())
}

/// `skill.*`。读预设要的环境（Linux 上要问登录 shell）可能要等几秒，在自己的线程里调。
pub fn request(store: &Store, request: &Request) -> Result<Value> {
    let params = request.params.clone();
    let bad = |err: serde_json::Error| -> anyhow::Error {
        ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)).into()
    };
    match request.method.as_str() {
        m::SKILL_LIST => Ok(serde_json::to_value(list(store, &fr_core::skill::path()))?),
        m::SKILL_INSTALL => {
            let ask: InstallAsk = serde_json::from_value(params).map_err(bad)?;
            Ok(serde_json::to_value(install(
                store,
                &ask,
                &fr_core::skill::path(),
            )?)?)
        }
        m::SKILL_UNINSTALL => {
            let ask: UninstallAsk = serde_json::from_value(params).map_err(bad)?;
            let dir = uninstall(&ask, &fr_core::skill::path())?;
            Ok(json!({ "dir": shown(&dir) }))
        }
        m::SKILL_SHOW => {
            let ask: ShowAsk = serde_json::from_value(params).map_err(bad)?;
            let lang = Lang::parse(&ask.lang).unwrap_or_else(fr_core::i18n::lang);
            Ok(json!({ "text": text(lang) }))
        }
        method => Err(ApiError::new(
            ErrorCode::UnknownMethod,
            tf!("未知方法：{method}", method = method),
        )
        .into()),
    }
}

/// 运行预设命令 `command` 的程序读技能的目录（程序表的 [`Skills`]）。不读技能的程序（`npm run dev`）
/// 是 None；推不出来（配置目录的变量展开不了、读不到登录 shell 的环境）是错误。
fn preset_dir(command: &str) -> Option<Result<PathBuf>> {
    let program = Program::of_command(command)?;
    let env = Env::for_command(command);
    Some(match program.skills? {
        Skills::Config(default) => config_dir(program, default, command, &env),
        Skills::Home(path) => Ok(under(env.home(), path)),
    })
}

/// 配置目录下的 `skills`。配置目录的变量（[`fr_core::program::Spec::config_env`]）：`--settings` 里设的
/// 优先（Windows 的 Claude Code 预设常这样换配置目录），其次命令前面、登录 shell 里设的，都没有是主目录
/// 下的 `default`。
fn config_dir(program: Program, default: &str, command: &str, env: &Env) -> Result<PathBuf> {
    let Some(name) = program.config_env else {
        return Ok(under(env.home(), default).join("skills"));
    };
    if program.settings {
        // 写了 `--settings` 却读不出来（相对路径按哪个目录算不知道）：它可能换了配置目录，不猜
        if fr_core::task::command_settings_unreadable(command, None) {
            bail!(tr(
                "无法读取预设的 --settings（相对路径请改为绝对路径），请指定技能目录"
            ));
        }
        let settings = fr_core::task::command_settings_env(command, None);
        if let Some((_, value)) = settings.iter().rev().find(|(key, _)| key == name) {
            return Ok(env.path(name, value)?.join("skills"));
        }
    }
    let config = match env.dir(name)? {
        Some(dir) => dir,
        None => {
            // 登录 shell 里可能设了，读不到时不猜
            env.check()?;
            under(env.home(), default)
        }
    };
    Ok(config.join("skills"))
}

/// `dir` 下的 `path`（程序表里用 `/` 分隔）。
fn under(dir: PathBuf, path: &str) -> PathBuf {
    path.split('/').fold(dir, |dir, part| dir.join(part))
}

/// 客户端给的技能目录：绝对路径，或以 `~` 开头（这台主机的主目录）。给的是 `kuai` 本身的目录时报错。
fn resolve_dir(text: &str) -> Result<PathBuf> {
    let text = text.trim();
    let bad =
        |message: String| -> anyhow::Error { ApiError::new(ErrorCode::BadRequest, message).into() };
    if text.is_empty() {
        return Err(bad(tr("请指定技能目录").into()));
    }
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(fr_core::dir::home()).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(crate::dirs::real(text)),
    };
    if !path.is_absolute() {
        return Err(bad(tf!("技能目录须为绝对路径：{dir}", dir = text)));
    }
    // 去掉末尾的分隔符、`.`
    let path: PathBuf = path.components().collect();
    if path
        .file_name()
        .is_some_and(|name| name == fr_core::skill::NAME)
    {
        return Err(bad(tf!(
            "{dir} 是技能本身的目录，请指定其上一级",
            dir = shown(&path)
        )));
    }
    Ok(path)
}

/// 装、卸、启动时刷新：目录的变动和记录的读、改、存一次只做一件（几个客户端同时装到不同目录，
/// 各读各的再写回会只剩一条；临时文件名也是固定的）。
static CHANGING: Mutex<()> = Mutex::new(());

/// 记录文件读不了（格式坏了）时当作空的，记日志：不因此装不上。
fn records(path: &Path) -> Records {
    Records::load(path).unwrap_or_else(|err| {
        crate::daemon::log(&format!(
            "Could not read skill records, assuming none exist: {err:#}"
        ));
        Records::default()
    })
}

/// 改记录之前读：同 [`records`]，读不了的那份先改名留着（`.broken`），不被这次写回的盖掉。
fn records_to_change(path: &Path) -> Records {
    Records::load(path).unwrap_or_else(|err| {
        crate::daemon::log(&format!(
            "Could not read skill records, renaming file and starting fresh: {err:#}"
        ));
        let _ = std::fs::rename(path, path.with_extension("json.broken"));
        Records::default()
    })
}

/// `skill.list`：从预设推出的技能目录，加上记着装过、不在其中的（手动添加的），各自现在的状态。
pub fn list(store: &Store, records_path: &Path) -> SkillList {
    let presets = fr_core::preset::resolved("", store);
    // 关掉「显示」的（不用的内置预设）不算
    let found: Vec<(String, Option<Result<PathBuf>>)> = (presets.iter())
        .filter(|preset| preset.shown || !preset.places.is_empty())
        .map(|preset| (preset.name.clone(), preset_dir(&preset.run())))
        .collect();
    let records = records(records_path);
    let items = gather(found, &records)
        .into_iter()
        .map(|mut item| {
            if !item.dir.is_empty() {
                let (state, marker) = look(Path::new(&item.dir), |lang| text_of(lang).into());
                item.state = state;
                if let Some(marker) = marker {
                    item.version = marker.version;
                    item.lang = marker.lang;
                }
            }
            item
        })
        .collect();
    SkillList {
        version: VERSION.to_string(),
        items,
    }
}

/// 按预设的先后排成一行行：同一个目录（[`dir_key`]）的并成一行；推不出来的各占一行写着原因；记着装过、
/// 不在其中的排在最后（不带预设）。还没看状态。
fn gather(found: Vec<(String, Option<Result<PathBuf>>)>, records: &Records) -> Vec<SkillDir> {
    let mut rows: Vec<(String, SkillDir)> = Vec::new();
    for (name, dir) in found {
        match dir {
            None => {}
            Some(Ok(dir)) => {
                let key = dir_key(&dir);
                match rows.iter_mut().find(|(have, _)| *have == key) {
                    Some((_, row)) => {
                        if !row.presets.contains(&name) {
                            row.presets.push(name);
                        }
                    }
                    None => rows.push((
                        key,
                        SkillDir {
                            dir: shown(&dir),
                            presets: vec![name],
                            ..SkillDir::default()
                        },
                    )),
                }
            }
            Some(Err(err)) => rows.push((
                String::new(),
                SkillDir {
                    presets: vec![name],
                    error: format!("{err:#}"),
                    ..SkillDir::default()
                },
            )),
        }
    }
    for record in &records.dirs {
        let key = dir_key(Path::new(&record.dir));
        if !rows.iter().any(|(have, _)| *have == key) {
            rows.push((
                key,
                SkillDir {
                    dir: crate::dirs::shown(&record.dir),
                    ..SkillDir::default()
                },
            ));
        }
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

/// `skill.install`：装到给的目录，或预设读的目录；已装的换成这一版。别人放的 `kuai` 不覆盖。
pub fn install(store: &Store, ask: &InstallAsk, records_path: &Path) -> Result<SkillDir> {
    let lang = Lang::parse(&ask.lang).unwrap_or_else(fr_core::i18n::lang);
    let bad =
        |message: String| -> anyhow::Error { ApiError::new(ErrorCode::BadRequest, message).into() };
    let dir = match (ask.dir.trim(), ask.preset.trim()) {
        ("", "") => return Err(bad(tr("请指定技能目录或预设").into())),
        (dir, "") => resolve_dir(dir)?,
        ("", wanted) => {
            let presets = fr_core::preset::resolved("", store);
            let preset = (presets.iter())
                .find(|preset| preset.id == wanted)
                .or_else(|| {
                    (presets.iter()).find(|preset| preset.name.eq_ignore_ascii_case(wanted))
                })
                .ok_or_else(|| {
                    ApiError::not_found(tf!(
                        "未找到{what}：{query}",
                        what = trc("对象", "预设"),
                        query = wanted
                    ))
                })?;
            match preset_dir(&preset.run()) {
                Some(dir) => dir?,
                None => {
                    return Err(bad(tf!(
                        "预设「{name}」运行的程序不读技能，请指定技能目录",
                        name = preset.name.as_str()
                    )));
                }
            }
        }
        _ => return Err(bad(tr("技能目录和预设只能指定一个").into())),
    };
    if look(&dir, |_| String::new()).0 == SkillState::Foreign {
        bail!(ApiError::new(
            ErrorCode::Conflict,
            tf!(
                "{dir} 中已有其他 kuai 技能，未覆盖",
                dir = shown(&dir.join(fr_core::skill::NAME))
            )
        ));
    }
    let marker = Marker {
        version: VERSION.to_string(),
        lang: code(lang).to_string(),
    };
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    fr_core::skill::write(&dir, text(lang), &marker)?;
    let mut list = records_to_change(records_path);
    list.put(&shown(&dir), code(lang));
    list.save(records_path)?;
    crate::daemon::log(&format!("Installed Kuai skill: {}", dir.display()));
    let presets = (fr_core::preset::resolved("", store).iter())
        .filter(|preset| {
            matches!(preset_dir(&preset.run()), Some(Ok(found)) if dir_key(&found) == dir_key(&dir))
        })
        .map(|preset| preset.name.clone())
        .collect();
    Ok(SkillDir {
        dir: shown(&dir),
        presets,
        state: SkillState::Installed,
        version: marker.version,
        lang: marker.lang,
        error: String::new(),
    })
}

/// `skill.uninstall`：删掉 Kuai 装的 `kuai/`，不再记着，返回技能目录。别人放的不删；没装过的报错。
pub fn uninstall(ask: &UninstallAsk, records_path: &Path) -> Result<PathBuf> {
    let dir = resolve_dir(&ask.dir)?;
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = records_to_change(records_path);
    let recorded = list.find(&shown(&dir)).is_some();
    match look(&dir, |_| String::new()).0 {
        SkillState::Foreign | SkillState::Other => bail!(ApiError::new(
            ErrorCode::Conflict,
            tf!(
                "{dir} 不是 Kuai 安装的，未删除",
                dir = shown(&dir.join(fr_core::skill::NAME))
            )
        )),
        SkillState::Absent if !recorded => bail!(ApiError::not_found(tf!(
            "{dir} 中未安装 kuai 技能",
            dir = shown(&dir)
        ))),
        _ => {}
    }
    fr_core::skill::remove(&dir)?;
    if recorded {
        list.forget(&shown(&dir));
        list.save(records_path)?;
    }
    crate::daemon::log(&format!("Uninstalled Kuai skill: {}", dir.display()));
    Ok(dir)
}

/// 技能目录 `dir` 里的由技能库接着管（`crate::skills`）：不再记着。
pub fn forget(dir: &Path) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let path = fr_core::skill::path();
    let Ok(mut list) = Records::load(&path) else {
        return;
    };
    let (key, before) = (dir_key(dir), list.dirs.len());
    (list.dirs).retain(|record| dir_key(Path::new(&record.dir)) != key);
    if list.dirs.len() != before
        && let Err(err) = list.save(&path)
    {
        crate::daemon::log(&format!("Could not save skill records: {err:#}"));
    }
}

/// 常驻进程启动时：记着的目录换成这一版的内容（语言照记下的）。`kuai/` 已经不在、换成了别人的，
/// 不再记着（用户自己删了的不再装回去）。
pub fn refresh() {
    refresh_at(&fr_core::skill::path());
}

fn refresh_at(records_path: &Path) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(mut list) = Records::load(records_path) else {
        return;
    };
    let before = list.dirs.len();
    list.dirs.retain(|record| {
        let dir = Path::new(&record.dir);
        let (state, marker) = look(dir, |lang| text_of(lang).into());
        match state {
            SkillState::Installed => true,
            SkillState::Outdated => {
                let lang = match record.lang.is_empty() {
                    true => marker.map(|marker| marker.lang).unwrap_or_default(),
                    false => record.lang.clone(),
                };
                let lang = Lang::parse(&lang).unwrap_or(Lang::Zh);
                let marker = Marker {
                    version: VERSION.to_string(),
                    lang: code(lang).to_string(),
                };
                match fr_core::skill::write(dir, text(lang), &marker) {
                    Ok(()) => crate::daemon::log(&format!("Updated Kuai skill: {}", record.dir)),
                    Err(err) => {
                        crate::daemon::log(&format!("Could not update Kuai skill: {err:#}"))
                    }
                }
                true
            }
            SkillState::Absent | SkillState::Foreign | SkillState::Other => {
                crate::daemon::log(&format!(
                    "No Kuai-managed skill remains in {}, removing record",
                    record.dir
                ));
                false
            }
        }
    });
    if list.dirs.len() != before
        && let Err(err) = list.save(records_path)
    {
        crate::daemon::log(&format!("Could not save skill records: {err:#}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kuaid-skill-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn 正文有名字和说明() {
        for lang in [Lang::Zh, Lang::En] {
            let text = text(lang);
            assert!(
                text.starts_with("---\nname: kuai\ndescription: "),
                "{lang:?}"
            );
            assert!(!text.contains('\r'), "{lang:?} 不带 CR");
        }
    }

    #[test]
    fn 读技能的目录_按程序推() {
        let env = Env::for_command("claude");
        let home = env.home();
        let dir = |command: &str| preset_dir(command).map(|found| found.unwrap());
        assert_eq!(dir("npm run dev"), None);
        assert_eq!(
            dir("codex --no-alt-screen"),
            Some(home.join(".agents").join("skills"))
        );
        assert_eq!(dir("opencode"), Some(home.join(".agents").join("skills")));
        assert_eq!(
            dir("agy"),
            Some(home.join(".gemini").join("config").join("skills"))
        );
        let custom = home.join(".claude-work");
        assert_eq!(
            dir(&format!("CLAUDE_CONFIG_DIR={} claude", custom.display())),
            Some(custom.join("skills"))
        );
        // --settings 里设的优先
        let settings = home.join(".claude-x");
        let json = format!(
            r#"{{"env":{{"CLAUDE_CONFIG_DIR":"{}"}}}}"#,
            settings.display().to_string().replace('\\', "\\\\")
        );
        assert_eq!(
            dir(&format!("claude --settings '{json}'")),
            Some(settings.join("skills"))
        );
        assert_eq!(
            dir("CLAUDE_CONFIG_DIR=~/.claude-work claude"),
            Some(home.join(".claude-work").join("skills"))
        );
        // 展开不了的报错，不猜
        assert!(
            preset_dir("CLAUDE_CONFIG_DIR=$(pwd)/x claude")
                .unwrap()
                .is_err()
        );
        // --settings 是相对路径（按哪个目录算不知道）、读不出来的：报错，不落到默认目录
        assert!(preset_dir("claude --settings x.json").unwrap().is_err());
        assert!(preset_dir("claude --settings '{坏的'").unwrap().is_err());
    }

    #[test]
    fn 同一个目录并成一行_手动添加的排在最后() {
        let dir = temp("gather");
        let (a, b, manual) = (dir.join("a"), dir.join("b"), dir.join("m"));
        let found = vec![
            ("Claude Code".to_string(), Some(Ok(a.clone()))),
            ("开发服务器".to_string(), None),
            ("Codex".to_string(), Some(Ok(b.clone()))),
            ("OpenCode".to_string(), Some(Ok(b.join("")))),
            ("坏的".to_string(), Some(Err(anyhow::anyhow!("无法确定")))),
        ];
        let mut records = Records::default();
        records.put(&shown(&manual), "zh");
        records.put(&shown(&a), "en");
        let rows = gather(found, &records);
        let summary: Vec<(String, Vec<String>, bool)> = rows
            .iter()
            .map(|row| (row.dir.clone(), row.presets.clone(), row.error.is_empty()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (shown(&a), vec!["Claude Code".to_string()], true),
                (shown(&b), vec!["Codex".into(), "OpenCode".into()], true),
                (String::new(), vec!["坏的".to_string()], false),
                (shown(&manual), vec![], true),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 装_列出_卸载() {
        let dir = temp("install");
        let records_path = dir.join("skills.json");
        let skills = dir.join("tool").join("skills");
        let store = Store::default();
        let ask = InstallAsk {
            dir: skills.to_string_lossy().into_owned(),
            lang: "en".into(),
            ..InstallAsk::default()
        };
        let installed = install(&store, &ask, &records_path).unwrap();
        assert_eq!(installed.state, SkillState::Installed);
        assert_eq!(installed.lang, "en");
        assert!(installed.presets.is_empty());
        assert_eq!(
            std::fs::read_to_string(skills.join("kuai").join("SKILL.md")).unwrap(),
            text(Lang::En)
        );
        // 不在预设里的排在最后，状态从盘上看
        let listed = list(&store, &records_path);
        let row = listed
            .items
            .iter()
            .find(|row| row.dir == shown(&skills))
            .unwrap();
        assert_eq!(row.state, SkillState::Installed);
        assert_eq!(row.version, VERSION);
        // kuai 本身的目录、相对路径不收
        for wrong in [
            skills.join("kuai").to_string_lossy().into_owned(),
            "x/skills".into(),
        ] {
            let ask = InstallAsk {
                dir: wrong,
                ..InstallAsk::default()
            };
            assert!(install(&store, &ask, &records_path).is_err());
        }
        let gone = UninstallAsk {
            dir: shown(&skills),
        };
        uninstall(&gone, &records_path).unwrap();
        assert!(!skills.join("kuai").exists());
        assert!(Records::load(&records_path).unwrap().dirs.is_empty());
        // 再卸是没装
        let err = uninstall(&gone, &records_path).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::NotFound));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 几个客户端同时装到不同目录：记录一条都不丢；记录文件坏了的改名留着。
    #[test]
    fn 同时装到几个目录_记录都在() {
        let dir = temp("parallel");
        let records_path = dir.join("skills.json");
        let dirs: Vec<PathBuf> = (0..6)
            .map(|n| dir.join(format!("t{n}")).join("skills"))
            .collect();
        std::thread::scope(|scope| {
            for skills in &dirs {
                let records_path = &records_path;
                scope.spawn(move || {
                    let ask = InstallAsk {
                        dir: skills.to_string_lossy().into_owned(),
                        lang: "en".into(),
                        ..InstallAsk::default()
                    };
                    install(&Store::default(), &ask, records_path).unwrap();
                });
            }
        });
        assert_eq!(Records::load(&records_path).unwrap().dirs.len(), dirs.len());
        std::fs::write(&records_path, "{ 写到一半").unwrap();
        let ask = InstallAsk {
            dir: dirs[0].to_string_lossy().into_owned(),
            lang: "en".into(),
            ..InstallAsk::default()
        };
        install(&Store::default(), &ask, &records_path).unwrap();
        assert_eq!(
            std::fs::read_to_string(records_path.with_extension("json.broken")).unwrap(),
            "{ 写到一半"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 别人放的不覆盖() {
        let dir = temp("foreign");
        let records_path = dir.join("skills.json");
        std::fs::create_dir_all(dir.join("kuai")).unwrap();
        std::fs::write(dir.join("kuai").join("SKILL.md"), "别人的").unwrap();
        let ask = InstallAsk {
            dir: dir.to_string_lossy().into_owned(),
            ..InstallAsk::default()
        };
        let err = install(&Store::default(), &ask, &records_path).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Conflict));
        let gone = UninstallAsk {
            dir: dir.to_string_lossy().into_owned(),
        };
        let err = uninstall(&gone, &records_path).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Conflict));
        assert_eq!(
            std::fs::read_to_string(dir.join("kuai").join("SKILL.md")).unwrap(),
            "别人的"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 启动时_旧版换成这一版_删了的不再记着() {
        let dir = temp("refresh");
        let records_path = dir.join("skills.json");
        let (old, deleted) = (dir.join("old"), dir.join("deleted"));
        let marker = Marker {
            version: "0.1.0".into(),
            lang: "en".into(),
        };
        fr_core::skill::write(&old, "旧的", &marker).unwrap();
        let mut list = Records::default();
        list.put(&shown(&old), "en");
        list.put(&shown(&deleted), "zh");
        list.save(&records_path).unwrap();
        refresh_at(&records_path);
        assert_eq!(
            std::fs::read_to_string(old.join("kuai").join("SKILL.md")).unwrap(),
            text(Lang::En)
        );
        let (state, marker) = look(&old, |lang| text_of(lang).into());
        assert_eq!(state, SkillState::Installed);
        assert_eq!(marker.unwrap().version, VERSION);
        let kept = Records::load(&records_path).unwrap();
        assert_eq!(kept.dirs.len(), 1);
        assert!(!deleted.join("kuai").exists(), "删了的不装回去");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
