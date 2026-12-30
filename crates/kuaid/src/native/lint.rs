//! 装得上、但多半写错了的：清单里不认得的项、用不了的图标。`kuai plugin check` 和开发模式提醒这几样。代码里用了、
//! `[uses]` 里没声明的只有 `check` 提醒。

use std::collections::BTreeSet;
use std::path::Path;

use fr_core::form::{self, Kind};
use fr_core::i18n::tr;
use fr_core::library::{SHOT_BYTES, SHOTS, ShotInfo};
use fr_core::tf;
use fr_plugin::manifest::Manifest;
use fr_plugin::shots::{INDEX, Index, ShotDef};
use regex_lite::Regex;

use super::plugins::ICON;
use super::tree;

/// 目录里的插件写错了的几样，写成给人看的。
pub fn wrong(dir: &Path, manifest: &Manifest) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).unwrap_or_default();
    let mut found: Vec<String> = Manifest::unread(&text)
        .into_iter()
        .map(|key| match misplaced(&key) {
            Some((name, table)) => tf!(
                "清单中的 {name} 写在 {table} 之后，成了它的一项。请移到文件最前面（所有方括号行之前）",
                name,
                table
            ),
            None => tf!("清单中有无法识别的项：{key}", key),
        })
        .collect();
    let mut icons: Vec<&str> = Vec::new();
    for head in manifest.heads() {
        if head.icon.is_empty() || icons.contains(&head.icon) {
            continue;
        }
        icons.push(head.icon);
        let why = match tree::read(dir, head.icon, ICON) {
            Ok(text) if text.contains("<svg") => continue,
            Ok(_) => tr("不是 SVG 文件").to_string(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => tr("文件不存在").to_string(),
            Err(err) => err.to_string(),
        };
        found.push(tf!("无法使用图标 {file}：{why}", file = head.icon, why));
    }
    found
}

/// 插件源 `repo` 里各个插件的配图写错了的几样：一个目录一项，都对的是空的。`names` 是能有配图的各个插件：里面的，和随 Kuai
/// 提供的。
pub fn shots(repo: &Path, names: &[String]) -> Vec<(String, Vec<String>)> {
    let dirs = std::fs::read_dir(repo.join(SHOTS)).into_iter().flatten();
    let mut found: Vec<(String, Vec<String>)> = (dirs.flatten())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let mut wrong = wrong_shots(&entry.path());
            if !names.contains(&name) {
                wrong.insert(0, tr("没有同名的插件").to_string());
            }
            (name, wrong)
        })
        .collect();
    found.sort();
    found
}

fn wrong_shots(dir: &Path) -> Vec<String> {
    let said = |what: &str, why: &str| format!("{what}{}{why}", tr("："));
    let why = |err: std::io::Error| match err.kind() {
        std::io::ErrorKind::NotFound => tr("文件不存在").to_string(),
        _ => err.to_string(),
    };
    let text = match tree::read(dir, INDEX, 256 * 1024) {
        Ok(text) => text,
        Err(err) => return vec![said(INDEX, &why(err))],
    };
    let index = match Index::parse(&text) {
        Ok(index) => index,
        Err(err) => return vec![said(INDEX, &err)],
    };
    let mut wrong: Vec<String> = (Index::unread(&text).into_iter())
        .map(|key| said(INDEX, &tf!("有无法识别的项：{key}", key)))
        .collect();
    // 读得了的才算有：链接、目录不算
    let read = |file: &str| tree::bytes(dir, file, SHOT_BYTES + 1);
    let plain = |file: &str| !file.contains(['/', '\\']) && read(file).is_ok();
    index.listed(|file| plain(file).then(String::new), &mut wrong);
    let mut used = BTreeSet::from([INDEX.to_string()]);
    for def in &index.shot {
        wrong.extend(unsaid(def));
        for (file, size) in def.files() {
            used.insert(file.to_string());
            let mime = fr_core::picture::mime_of(file).filter(|_| plain(file));
            let (Some(mime), Ok(bytes)) = (mime, read(file)) else {
                continue;
            };
            let (width, height) = match ShotInfo::check(&bytes, mime) {
                Ok(info) => (info.width, info.height),
                Err(err) => {
                    wrong.push(said(file, &err));
                    continue;
                }
            };
            if size != [width, height] {
                let line = tf!("宽高应写为 size = [{width}, {height}]", width, height);
                wrong.push(said(file, &line));
            }
        }
    }
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut idle: Vec<String> = files
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file| !used.contains(file))
        .collect();
    idle.sort();
    wrong.extend(idle.iter().map(|file| said(file, tr("索引中未列出"))));
    wrong
}

/// 没写说明的。
fn unsaid(def: &ShotDef) -> Option<String> {
    let lost = match (def.text.is_empty(), def.text_en.is_empty()) {
        (true, _) => "text",
        (_, true) => "text_en",
        _ => return None,
    };
    let file = def.file.as_str();
    Some(tf!("{file}：未写说明（{lost}）", file, lost))
}

/// 只有最上面才有的项（`run`、`resident` 这些）落进了一个表里（TOML 里表后面的都算它的）：是哪一项、哪个表。
fn misplaced(key: &str) -> Option<(&str, String)> {
    const TOP: [&str; 9] = [
        "protocol", "name", "version", "about", "about_en", "run", "needs", "needs_en", "resident",
    ];
    let (table, name) = key.rsplit_once('.')?;
    TOP.contains(&name).then(|| {
        let nth = Regex::new(r"\[\d+\]").expect("写死的正则");
        let bare = nth.replace_all(table, "");
        let table = match table.ends_with(']') {
            true => format!("[[{bare}]]"),
            false => format!("[{bare}]"),
        };
        (name, table)
    })
}

/// 清单写了、代码没接的一个方法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmet {
    /// 清单里的哪一段
    place: String,
    method: String,
}

impl Unmet {
    pub fn say(&self) -> String {
        tf!(
            "清单写了 {place}，代码中没有方法 {method}",
            place = self.place.as_str(),
            method = self.method.as_str()
        )
    }
}

/// 清单写了、代码没接的：`methods` 是握手时插件说它接了哪几个方法，没说的（没用 SDK）不查。
pub fn unmet(manifest: &Manifest, methods: Option<&[String]>) -> Vec<Unmet> {
    let mut found: Vec<Unmet> = Vec::new();
    let Some(methods) = methods else {
        return found;
    };
    for (place, method) in manifest.asks() {
        let one = Unmet { place, method };
        if !methods.contains(&one.method) && !found.contains(&one) {
            found.push(one);
        }
    }
    found
}

/// 不是错、但这里看不到的：这台主机的系统上没有的，只在几端有的，只用于不认识的程序的。
pub fn hidden(manifest: &Manifest) -> Vec<String> {
    let mut found = Vec::new();
    let own = manifest.program.as_ref().map(|one| one.id.as_str());
    for link in &manifest.link {
        let known = |id: &&String| {
            fr_core::program::Program::by_id(id).is_some() || own == Some(id.as_str())
        };
        for program in link.programs.iter().filter(|id| !known(id)) {
            found.push(tf!(
                "[[link]] {id}：Kuai 不认识程序 {program}，需另有插件提供",
                id = link.id.as_str(),
                program = program.as_str()
            ));
        }
    }
    for head in manifest.heads() {
        let what = format!("[[{}]] {}", head.kind, head.id);
        if !fr_plugin::manifest::fits(head.os) {
            let os: Vec<&str> = head.os.iter().map(|os| os.id()).collect();
            found.push(tf!(
                "{what}：仅用于 {os} 主机",
                what,
                os = os.join(tr("、"))
            ));
        } else if !head.clients.is_empty() {
            let clients: Vec<&str> = head.clients.iter().map(|one| one.id()).collect();
            let clients = clients.join(tr("、"));
            found.push(tf!("{what}：仅在 {clients} 中可用", what, clients));
        }
    }
    found
}

/// 看着只对一台主机作数（路径、会运行的命令）、却没写 `local` 的设置：会同步到其他主机。照编号、示例、默认值猜。
pub fn travels(manifest: &Manifest) -> Vec<String> {
    const WORDS: [&str; 11] = [
        "command", "cmd", "bin", "exe", "path", "paths", "dir", "dirs", "folder", "file", "files",
    ];
    let word = |id: &str| (id.split(['-', '_'])).any(|word| WORDS.contains(&word));
    let path = |text: &str| {
        let drive = text.as_bytes().get(1) == Some(&b':') && !text.contains("//");
        text.starts_with(['/', '~']) || text.starts_with("./") || drive
    };
    (manifest.settings.iter())
        .filter(|one| one.kind == Kind::Text && !one.local && !one.endpoint)
        .filter(|one| {
            let default = one.default.as_ref().map(form::plain).unwrap_or_default();
            word(&one.id.to_ascii_lowercase()) || path(&one.example) || path(&default)
        })
        .map(|one| {
            tf!(
                "设置 {id} 看起来是此主机上的路径或命令。加上 local = true，则不同步到其他主机",
                id = one.id.as_str()
            )
        })
        .collect()
}

/// 插件自己的代码：`.js`、`.py` 这些，去掉整行的注释。SDK、测试、装进来的依赖、录下的画面不看。
fn code(dir: &Path) -> String {
    /// 再大的是打包出来的
    const MAX: u64 = 1024 * 1024;
    let mut all = String::new();
    for item in super::tree::walk(dir, false).unwrap_or_default() {
        let path = item.relative.as_str();
        let name = path.rsplit('/').next().unwrap_or(path);
        let end = name.rsplit_once('.').map_or("", |(_, end)| end);
        let ours = ["js", "cjs", "mjs", "ts", "py"].contains(&end)
            && !["kuai.js", "kuai.py", "jsonl.js"].contains(&name)
            && !name.starts_with("test")
            && !(path.split('/')).any(|one| ["node_modules", "samples"].contains(&one));
        if !ours {
            continue;
        }
        let text = super::tree::read(dir, path, MAX).unwrap_or_default();
        let marks: &[&str] = if end == "py" {
            &["#"]
        } else {
            &["//", "/*", "*"]
        };
        for line in text.lines() {
            if !marks.iter().any(|mark| line.trim_start().starts_with(mark)) {
                all.push_str(line);
                all.push('\n');
            }
        }
    }
    all
}

/// 代码里明显用了、`[uses]` 里没声明的：照字面找的，会漏（地址、程序名是拼出来的），也会多。
pub fn undeclared(dir: &Path, manifest: &Manifest) -> Vec<String> {
    if manifest.run.is_empty() && manifest.mcp.iter().all(|one| one.run.is_empty()) {
        return Vec::new();
    }
    let text = code(dir);
    let every = |pattern: &str| -> BTreeSet<String> {
        let pattern = Regex::new(pattern).expect("写死的正则");
        (pattern.captures_iter(&text))
            .filter_map(|found| Some(found.iter().skip(1).flatten().next()?.as_str().to_string()))
            .collect()
    };
    let mut found = Vec::new();
    let uses = match &manifest.uses {
        Some(uses) => uses.clone(),
        None => {
            found.push(tr("清单未声明会用到什么（[uses]）").to_string());
            Default::default()
        }
    };
    let mut miss = |key: &str, what: Vec<String>| {
        if !what.is_empty() {
            let what = what.join(tr("、"));
            found.push(tf!("[uses] 的 {key} 中未声明：{what}", key, what));
        }
    };

    let calls = r"\b(?:fetch|urlopen|WebSocket|(?:https?|http2|net|tls|requests|httpx)\.(?:request|get|post|put|connect|createConnection)|socket\.create_connection)\s*\(";
    let calls = Regex::new(calls).expect("写死的正则").is_match(&text);
    if calls {
        // 主机自己的不算；写明了随便连的不用一个个看
        let local = |host: &str| host == "localhost" || host.starts_with("127.");
        let hosts: Vec<String> =
            every(r#"["'`]https?://([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+|localhost)"#)
                .into_iter()
                .filter(|host| !uses.connects(host) && !local(host))
                .collect();
        match uses.net.is_empty() && hosts.is_empty() {
            true => miss("net", vec![tr("代码中有网络请求").to_string()]),
            false => miss("net", hosts),
        }
    }

    // 它自己的程序，和自带的 MCP 服务的
    let own: Vec<&str> = (manifest.run.first().into_iter())
        .chain(manifest.mcp.iter().filter_map(|mcp| mcp.run.first()))
        .map(|run| fr_core::uses::program(run))
        .collect();
    let known: Vec<&str> = uses.programs().into_iter().map(|(name, _)| name).collect();
    let runs = r#"(?:^|[^.\w]|\b(?:child_process|cp|subprocess|os|kuai)\.)(?:run|spawn|spawnSync|execFile|execFileSync|exec|execSync|Popen|check_output|check_call|call|system)\s*\(\s*\[?\s*["']([^"'\s]+)"#;
    let runs: BTreeSet<String> = (every(runs).iter())
        .map(|one| fr_core::uses::program(one).to_string())
        .filter(|name| {
            !own.contains(&name.as_str()) && !known.iter().any(|one| one.eq_ignore_ascii_case(name))
        })
        .collect();
    miss("run", runs.into_iter().collect());

    // 谁都有的不算；自己起程序时设给它的不算
    let common = |name: &str| {
        const COMMON: [&str; 10] = [
            "HOME",
            "USERPROFILE",
            "PATH",
            "PATHEXT",
            "SYSTEMROOT",
            "WINDIR",
            "TMP",
            "TEMP",
            "TMPDIR",
            "LANG",
        ];
        name.starts_with("KUAI_") || COMMON.iter().any(|one| one.eq_ignore_ascii_case(name))
    };
    let given = |name: &str| {
        let set = Regex::new(&format!(r#"\b{name}["']?\s*:"#));
        set.is_ok_and(|set| set.is_match(&text))
            || manifest.mcp.iter().any(|mcp| mcp.env.contains_key(name))
    };
    let names =
        r#"process\.env(?:\.|\[["'])(\w+)|os\.(?:getenv\(|environ(?:\.get\(|\[))\s*["'](\w+)"#;
    let names: Vec<String> = (every(names).into_iter())
        .filter(|name| !uses.env.contains(name) && !common(name) && !given(name))
        .collect();
    miss("env", names);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 配图写错的说得出是哪个() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let dir = std::env::temp_dir().join(format!("kuaid-lint-shots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let png = |width: u32| {
            let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            out.extend(width.to_be_bytes());
            out.extend(8u32.to_be_bytes());
            out
        };
        let write = |path: &str, bytes: &[u8]| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let names = ["good".to_string(), "odd".to_string(), "bare".to_string()];
        assert!(shots(&dir, &names).is_empty(), "没有配图的不用管");

        let one = "[[shot]]\nfile = \"a.png\"\ntext = \"一\"\ntext_en = \"One\"\n";
        write("shots/good/a.png", &png(4));
        write("shots/good/a.en.png", &png(5));
        let whole = "size = [4, 8]\nfile_en = \"a.en.png\"\nsize_en = [5, 8]\n";
        write("shots/good/shots.toml", format!("{one}{whole}").as_bytes());
        write("shots/bare/a.png", &png(4));
        write("shots/gone/shots.toml", b"");
        write("shots/odd/a.png", &png(4));
        write("shots/odd/b.webp", &png(4));
        write("shots/odd/idle.png", &png(4));
        let rest = "sise = [4, 8]\n[[shot]]\nfile = \"b.webp\"\ntext = \"二\"\n\
                    [[shot]]\nfile = \"../good/a.png\"\ntext = \"三\"\ntext_en = \"Three\"\n";
        write("shots/odd/shots.toml", format!("{one}{rest}").as_bytes());
        let found = shots(&dir, &names);
        let lines = |name: &str| {
            let one = found.iter().find(|(dir, _)| dir == name);
            one.unwrap().1.clone()
        };
        assert_eq!(lines("good"), Vec::<String>::new());
        assert_eq!(lines("bare"), ["shots.toml：文件不存在"]);
        assert_eq!(lines("gone"), ["没有同名的插件"]);
        assert_eq!(
            lines("odd"),
            [
                "shots.toml：有无法识别的项：shot[0].sise",
                "../good/a.png：文件不存在",
                "a.png：宽高应写为 size = [4, 8]",
                "b.webp：未写说明（text_en）",
                "b.webp：图片内容与扩展名不符",
                "idle.png：索引中未列出",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 写错的键_用不了的图标说得出_别的系统才有的另说() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let dir = std::env::temp_dir().join(format!("kuaid-lint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let other = if cfg!(windows) { "linux" } else { "windows" };
        let text = format!(
            "protocol = {}\nname = \"a\"\nversion = \"1\"\nrun = [\"a\"]\nneed = \"x\"\n\
             [[preview]]\nid = \"one\"\nextensions = [\"a\"]\nicon = \"no.svg\"\nos = [\"{other}\"]\n\
             [[preview]]\nid = \"two\"\nextensions = [\"b\"]\nicon = \"text.svg\"\nclients = [\"web\"]\n\
             [[preview]]\nid = \"three\"\nextensions = [\"c\"]\nicon = \"big.svg\"\n\
             [[preview]]\nid = \"four\"\nextensions = [\"d\"]\nicon = \"good.svg\"\n\
             [[link]]\nid = \"five\"\nname = \"f\"\npattern = \"x\"\nprograms = [\"codex\", \"nobody\"]\n",
            fr_plugin::PROTOCOL
        );
        std::fs::write(dir.join("plugin.toml"), &text).unwrap();
        std::fs::write(dir.join("text.svg"), "hello").unwrap();
        std::fs::write(
            dir.join("big.svg"),
            format!("<svg>{}</svg>", " ".repeat(40_000)),
        )
        .unwrap();
        std::fs::write(dir.join("good.svg"), "<svg/>").unwrap();
        let manifest = Manifest::parse(&text).unwrap();
        assert_eq!(
            wrong(&dir, &manifest),
            [
                "清单中有无法识别的项：need",
                "无法使用图标 no.svg：文件不存在",
                "无法使用图标 text.svg：不是 SVG 文件",
                "无法使用图标 big.svg：超过 32 KB",
            ]
        );
        assert_eq!(
            hidden(&manifest),
            [
                "[[link]] five：Kuai 不认识程序 nobody，需另有插件提供".to_string(),
                format!("[[preview]] one：仅用于 {other} 主机"),
                "[[preview]] two：仅在 web 中可用".to_string(),
            ]
        );
    }

    #[test]
    fn 像路径和命令的设置_没写只归一台的说得出() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let setting = |id: &str, more: &str| format!("[[setting]]\nid = \"{id}\"\n{more}\n");
        let text = [
            format!(
                "protocol = {}\nname = \"a\"\nversion = \"1\"\nrun = [\"a\"]",
                fr_plugin::PROTOCOL
            ),
            setting("op-command", ""),
            setting("where", "example = \"~/a.kdbx\""),
            setting("log", "default = \"C:\\\\log\""),
            // 写了的、是网址的、不是一段字的、看不出来的
            setting("file", "local = true"),
            setting("path", "endpoint = true"),
            setting("files", "kind = \"number\""),
            setting("url", "example = \"https://a.b/c\""),
        ];
        let manifest = Manifest::parse(&text.join("\n")).unwrap();
        let found = travels(&manifest);
        let ids: Vec<_> = (found.iter())
            .filter_map(|line| line.split(' ').nth(1))
            .collect();
        assert_eq!(ids, ["op-command", "where", "log"]);
    }

    #[test]
    fn 代码里用了没声明的说得出() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let dir = std::env::temp_dir().join(format!("kuaid-uses-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        let look = |uses: &str, files: &[(&str, &str)]| {
            for (file, text) in files {
                std::fs::write(dir.join(file), text).unwrap();
            }
            let head = format!(
                "protocol = {}\nname = \"a\"\nversion = \"1\"",
                fr_plugin::PROTOCOL
            );
            let text = format!("{head}\nrun = [\"node\", \"main.js\"]\n{uses}");
            undeclared(&dir, &Manifest::parse(&text).unwrap())
        };
        let js = r#"
            // fetch("https://notes.example.com") 是注释
            const API = "https://api.example.com/v1";
            await fetch(`${API}/x`); fetch("http://127.0.0.1:1/"); fetch("https://b.example.org");
            await run("git", ["status"]); spawn("C:\\bin\\Docker.exe"); /x/.exec("no"); run("node", []);
            const { env } = process; process.env.TOKEN; process.env["OTHER"]; process.env.KUAI_BIN; process.env.Path;
            spawn(process.execPath, [], { env: { MINE: "1" } }); process.env.MINE;
        "#;
        let py = "subprocess.run([\"ssh\", \"-V\"])\nos.environ.get(\"PY_ONE\")\nos.getenv('PY_TWO')\n# run(\"no\")\n";
        let files = [
            ("main.js", js),
            ("other.py", py),
            ("test.js", r#"run("no")"#),
            ("node_modules/x/x.js", r#"run("no")"#),
        ];
        assert_eq!(
            look("", &files),
            [
                "清单未声明会用到什么（[uses]）",
                "[uses] 的 net 中未声明：api.example.com、b.example.org",
                "[uses] 的 run 中未声明：Docker、git、ssh",
                "[uses] 的 env 中未声明：OTHER、PY_ONE、PY_TWO、TOKEN",
            ]
        );
        let all = "[uses]\nnet = [\"*.example.com\", \"*\"]\nrun = [\"docker\", \"git\", \"/usr/bin/ssh\"]\n\
                   env = [\"OTHER\", \"PY_ONE\", \"PY_TWO\", \"TOKEN\"]\n";
        assert_eq!(look(all, &[]), Vec::<String>::new());
        // 连哪里看不出来的也说一声
        let bare = [("main.js", "await fetch(url);"), ("other.py", "")];
        assert_eq!(
            look("[uses]\n", &bare),
            ["[uses] 的 net 中未声明：代码中有网络请求"]
        );
        assert_eq!(
            look("[uses]\nnet = [\"a.b\"]\n", &bare),
            Vec::<String>::new()
        );
        // 自带的 MCP 服务：它的程序、清单里设给它的变量不用声明
        let mcp = [(
            "main.js",
            r#"process.env.DOCS; process.env.TOKEN; run("node", [])"#,
        )];
        for file in ["other.py", "test.js"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        assert_eq!(
            look(
                "[uses]\n[[mcp]]\nid = \"m\"\nname = \"m\"\nrun = [\"node\", \"m.js\"]\nenv = { DOCS = \"x\" }",
                &mcp
            ),
            ["[uses] 的 env 中未声明：TOKEN"]
        );
    }

    #[test]
    fn 自己的插件都声明了会用到什么_哪些设置只归一台() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut seen = 0;
        // 编进来的一个包里可以有几份清单
        let manifests = |dir: &Path| {
            let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
            let files = files.map(|file| file.path()).filter(|file| {
                file.extension().is_some_and(|kind| kind == "toml") && !file.ends_with("Cargo.toml")
            });
            files.collect::<Vec<_>>()
        };
        for of in ["official/plugins", "builtin"] {
            let dirs = std::fs::read_dir(plugins.join(of)).unwrap().flatten();
            for file in dirs.flat_map(|entry| manifests(&entry.path())) {
                let dir = file.parent().unwrap();
                let manifest = Manifest::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
                let name = &manifest.name;
                assert_eq!(undeclared(dir, &manifest), Vec::<String>::new(), "{name}");
                assert_eq!(travels(&manifest), Vec::<String>::new(), "{name}");
                assert!(
                    manifest.uses.is_some() || (of != "builtin" && manifest.run.is_empty()),
                    "{name}"
                );
                seen += 1;
            }
        }
        assert!(seen > 30, "{seen}");
    }
}
