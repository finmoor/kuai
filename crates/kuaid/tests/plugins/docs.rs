//! 开发文档里的例子照抄就能用：清单和代码放进一个目录，用 `kuai plugin call` 照文档里写的那几句问它。

use super::*;

/// 有例子的各篇，和各有几段。`session` 的由 `plugins/sdk/test.js` 跑。
const PAGES: &[(&str, usize)] = &[
    ("carry", 1),
    ("catalog", 1),
    ("command", 1),
    ("connect", 3),
    ("context", 1),
    ("events", 2),
    ("export", 1),
    ("files", 1),
    ("forge", 1),
    ("hosts", 1),
    ("job", 1),
    ("link", 1),
    ("memory", 1),
    ("mention", 1),
    ("notice", 1),
    ("notify", 1),
    ("page", 2),
    ("panel", 2),
    ("preview", 1),
    ("quota", 1),
    ("reach", 1),
    ("runner", 1),
    ("screen", 1),
    ("secret", 1),
    ("session", 1),
    ("settings", 1),
    ("step", 1),
    ("trigger", 1),
];

/// 没有代码的几篇：讲共用的、只写清单的。
const NONE: [&str; 6] = ["mcp", "program", "protocol", "shell", "shots", "skill"];

/// 一篇里的代码块：` ``` ` 后面写的、里面的字。
fn blocks(page: &str) -> Vec<(String, String)> {
    let file = repo("plugins/docs").join(format!("{page}.md"));
    let text = std::fs::read_to_string(file).unwrap();
    let mut blocks = Vec::new();
    let mut open: Option<(String, String)> = None;
    for line in text.lines() {
        match (line.strip_prefix("```"), &mut open) {
            (Some(info), None) => open = Some((info.to_string(), String::new())),
            (Some(_), Some(_)) => blocks.extend(open.take()),
            (None, Some((_, text))) => {
                text.push_str(line);
                text.push('\n');
            }
            (None, None) => {}
        }
    }
    blocks
}

/// 一篇里的例子：代码，和它上面最近的那段清单。
fn examples(page: &str) -> Vec<(&'static str, String, String)> {
    let mut manifest = String::new();
    let mut found = Vec::new();
    for (info, text) in blocks(page) {
        match info.as_str() {
            "toml" => manifest = text,
            "js main.js" => found.push(("main.js", text, manifest.clone())),
            "python main.py" => found.push(("main.py", text, manifest.clone())),
            _ => {}
        }
    }
    found
}

/// 一个例子放成了插件的目录。
struct Example<'a> {
    home: &'a Home,
    page: &'static str,
    dir: String,
    /// 每次都带的几个词：`--set 名称=值`
    with: Vec<String>,
}

impl<'a> Example<'a> {
    fn new(home: &'a Home, page: &'static str, nth: usize) -> Example<'a> {
        let (file, code, manifest) = examples(page).swap_remove(nth);
        let dir = format!("{page}-{nth}");
        // 文档里只写了要紧的几样，前面那几行是 `kuai plugin new` 生成的
        let mut head = format!("protocol = 4\nname = \"{dir}\"\nversion = \"0.1.0\"\n");
        if !manifest.contains("run = ") {
            head.push_str("run = [\"node\", \"main.js\"]\n");
        }
        home.write(&format!("{dir}/plugin.toml"), &format!("{head}{manifest}"));
        home.write(&format!("{dir}/{file}"), &code);
        for sdk in ["kuai.js", "jsonl.js", "kuai.py"] {
            link(
                &repo("plugins/sdk").join(sdk),
                &home.dir.join(&dir).join(sdk),
            );
        }
        Example {
            home,
            page,
            dir,
            with: Vec::new(),
        }
    }

    fn set(mut self, value: &str) -> Self {
        self.with.extend(["--set".to_string(), value.to_string()]);
        self
    }

    /// 代码里的 `from` 换成 `to`：等不起的一分钟、看不到的临时目录。
    fn change(self, from: &str, to: &str) -> Self {
        let file = self.home.dir.join(&self.dir).join("main.js");
        let code = std::fs::read_to_string(&file).unwrap();
        assert!(code.contains(from), "{from}");
        std::fs::write(file, code.replace(from, to)).unwrap();
        self
    }

    /// 文档里编号是 `id` 的那句：方法、参数，写着的回答（出错的是 `{"error": …}`）。
    fn said(&self, id: u64) -> (String, Value, Value) {
        let mut ask = None;
        for (_, text) in blocks(self.page).iter().filter(|(info, _)| info == "json") {
            for value in serde_json::Deserializer::from_str(text).into_iter::<Value>() {
                let value = value.unwrap();
                if value["id"] != id {
                    continue;
                }
                if value["method"].is_string() {
                    ask = Some(value);
                    continue;
                }
                let ask = ask.expect("先问后答");
                let method = ask["method"].as_str().unwrap().to_string();
                let answer = match value.get("result") {
                    Some(result) => result.clone(),
                    None => value,
                };
                return (method, self.real(ask["params"].clone()), answer);
            }
        }
        panic!("{}.md 里没有编号是 {id} 的一问一答", self.page);
    }

    /// 例子里的 `/home/me` 换成测试的主目录。
    fn real(&self, value: Value) -> Value {
        match value {
            Value::String(text) => match text.strip_prefix("/home/me") {
                Some(rest) => {
                    let rest = rest.trim_start_matches('/');
                    let path = self.home.dir.join(rest).components().collect::<PathBuf>();
                    json!(path.to_string_lossy())
                }
                None => json!(text),
            },
            Value::Array(items) => items.into_iter().map(|item| self.real(item)).collect(),
            Value::Object(fields) => (fields.into_iter())
                .map(|(key, value)| (key, self.real(value)))
                .collect(),
            other => other,
        }
    }

    fn words(&self, asks: &[(String, Value)]) -> Vec<String> {
        let mut words = vec!["plugin".to_string(), "call".into(), self.dir.clone()];
        for (method, params) in asks {
            words.extend([method.clone(), params.to_string()]);
        }
        words.extend(self.with.iter().cloned());
        words
    }

    /// 照先后问，回各句的回答，和它自己发来的那些。出错的、回答写错了的当场失败。
    fn ask(&self, asks: &[(String, Value)]) -> (Vec<Value>, String) {
        let mut words = self.words(asks);
        words.push("--json".into());
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let (ok, out, err) = self.home.run(&words);
        assert!(ok, "{}：{out}\n{err}", self.dir);
        let read = |line: &str| serde_json::from_str(line).unwrap_or_else(|_| panic!("{out}"));
        (out.lines().map(read).collect(), err)
    }

    /// 照文档里编号是 `id` 的那句问，`fix` 改它的参数。回：回答，文档里写的。
    fn asked(&self, id: u64, fix: impl FnOnce(&mut Value)) -> (Value, Value) {
        let (method, mut params, wanted) = self.said(id);
        fix(&mut params);
        let said = self.ask(&[(method, params)]).0.swap_remove(0);
        (said, wanted)
    }

    /// 照文档里编号是 `id` 的那句问，它该报错：错误码要和写的一样。回报的错，和文档里写的那句。
    fn refused(&self, id: u64, fix: impl FnOnce(&mut Value)) -> (String, String) {
        let (method, mut params, wanted) = self.said(id);
        fix(&mut params);
        let words = self.words(&[(method, params)]);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let err = self.home.fails(&words);
        let code = format!("（{}）", wanted["error"]["code"]);
        assert!(err.contains(&code), "{}：{err}", self.dir);
        let wanted = wanted["error"]["message"].as_str().unwrap().to_string();
        (err, wanted)
    }
}

/// 例子里的 `/home/me/app`：一个仓库，一次提交，之后又改了一行。回那次提交。
fn app(home: &Home) -> String {
    let root = home.dir.join("app");
    home.write("app/src/main.rs", "fn main() {}\n");
    git(&root, &["init", "--quiet", "--initial-branch=main"]);
    let origin = "git@github.com:acme/app.git";
    git(&root, &["remote", "add", "origin", origin]);
    git(&root, &["add", "--all"]);
    let author = "--author=张三 <z@example.com>";
    let date = "--date=2026-01-05T12:00:00";
    git(
        &root,
        &["commit", "--quiet", author, date, "-m", "修复登录"],
    );
    home.write("app/src/main.rs", "fn main() {}\n// 改了\n");
    git(&root, &["rev-parse", "HEAD"])
}

#[test]
fn 每一段都有测试跑它() {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(repo("plugins/docs")).unwrap() {
        let page = entry.unwrap().path();
        let page = page.file_stem().unwrap().to_string_lossy().into_owned();
        match examples(&page).len() {
            0 => assert!(NONE.contains(&page.as_str()), "{page}.md 没有「代码」"),
            many => found.push((page, many)),
        }
    }
    found.sort();
    let known: Vec<_> = (PAGES.iter())
        .map(|(page, many)| (page.to_string(), *many))
        .collect();
    assert_eq!(found, known);
}

#[test]
fn 仓库和文件的几篇() {
    let Some(home) = Home::new() else { return };
    let commit = app(&home);
    let same = |(said, wanted): (Value, Value)| assert_eq!(said, wanted);

    let one = Example::new(&home, "command", 0);
    let (said, _) = one.asked(2, |_| {});
    let web = "https://github.com/acme/app";
    let copied = json!({ "copy": format!("{web}/blob/{commit}/src/main.rs") });
    assert_eq!(said, copied);
    let (said, _) = one.asked(2, |ask| {
        ask["target"] = one.real(json!({ "kind": "repo", "path": "/home/me/app" }));
    });
    assert_eq!(said, json!({ "copy": web }));
    // 名字里有井号的
    home.write("app/src/C#笔记.md", "x");
    let (said, _) = one.asked(2, |ask| {
        ask["target"]["path"] = one.real(json!("/home/me/app/src/C#笔记.md"));
    });
    let copied = said["copy"].as_str().unwrap();
    assert!(copied.ends_with("/src/C%23%E7%AC%94%E8%AE%B0.md"), "{said}");

    let one = Example::new(&home, "link", 0);
    let (said, wanted) = one.asked(2, |ask| ask["text"] = json!(commit[..7]));
    assert_eq!(said["message"], wanted["message"]);
    assert_eq!(said["copy"], json!(commit));
    let (err, wanted) = one.refused(3, |_| {});
    assert!(err.contains(&wanted), "{err}");

    let one = Example::new(&home, "mention", 0);
    let (said, wanted) = one.asked(2, |_| {});
    let short = &commit[..7];
    assert_eq!(said["items"][0]["text"], format!("{short} (修复登录)"));
    assert_eq!(said["items"][0]["detail"], wanted["items"][0]["detail"]);
    let (said, _) = one.asked(2, |ask| ask["query"] = json!("没有的"));
    assert_eq!(said, json!({ "items": [] }));

    let one = Example::new(&home, "context", 0);
    let (said, _) = one.asked(2, |_| {});
    assert_eq!(said, json!({ "text": format!("{short} 张三 修复登录\n") }));
    let (said, _) = one.asked(2, |ask| {
        ask.as_object_mut().unwrap().remove("dir");
    });
    assert_eq!(said, json!({}), "不在仓库里");

    let one = Example::new(&home, "catalog", 0);
    same(one.asked(2, |_| {}));
    let (said, _) = one.asked(3, |_| {});
    assert_eq!(said["items"][0]["name"], "release");
    let (said, _) = one.asked(2, |ask| ask["query"] = json!("没有的"));
    assert_eq!(said, json!({ "items": [], "next": "" }));

    let one = Example::new(&home, "panel", 0);
    let (said, _) = one.asked(2, |_| {});
    let rows = &said["blocks"][0]["rows"];
    assert_eq!(rows[0]["cells"], json!(["src/main.rs", "1", "0"]), "{said}");

    let source = "df.groupby('month').sum()";
    let printed = json!([{ "output_type": "stream", "text": ["1 320\n", "2 415\n"] }]);
    let book = json!({ "cells": [
        { "cell_type": "markdown", "source": ["# 销量\n", "按月汇总。"] },
        { "cell_type": "code", "source": source, "outputs": printed },
    ]});
    home.write("app/sales.ipynb", &book.to_string());
    home.write("app/broken.ipynb", "{");
    let one = Example::new(&home, "preview", 0);
    let (said, _) = one.asked(2, |_| {});
    let text = format!("# 销量\n按月汇总。\n\n```python\n{source}\n```\n\n```\n1 320\n2 415\n```");
    assert_eq!(
        (&said["format"], &said["text"], &said["cut"]),
        (&json!("markdown"), &json!(text), &json!(false))
    );
    let (said, _) = one.asked(2, |ask| ask["limit"] = json!(30));
    assert_eq!(said["text"], "# 销量\n按月汇总。");
    assert_eq!(said["cut"], true);
    one.refused(3, |_| {});

    home.write("pack/app/README.md", &"说明\n".repeat(172));
    home.write("pack/app/bin/run", "#!/bin/sh\n");
    let packed = (Command::new("tar").args(["-czf", "app/dist.tar.gz", "-C", "pack", "app"]))
        .current_dir(&home.dir)
        .output()
        .unwrap();
    assert!(packed.status.success(), "{packed:?}");
    home.write(".kuai/run/archives/4120-7.md", "");
    let one = Example::new(&home, "files", 0);
    let (open, list, stat, get) = (one.said(2), one.said(3), one.said(4), one.said(5));
    let asks =
        [&open, &list, &stat, &get].map(|(method, params, _)| (method.clone(), params.clone()));
    let (said, _) = one.ask(&asks);
    same((said[0].clone(), open.2.clone()));
    let mut names: Vec<_> = (said[1]["entries"].as_array().unwrap().iter())
        .map(|one| (one["name"].as_str().unwrap(), one["dir"] == true))
        .collect();
    names.sort();
    assert_eq!(names, [("README.md", false), ("bin", true)]);
    assert_eq!(
        (&said[2]["name"], &said[2]["size"]),
        (&stat.2["name"], &json!(1204))
    );
    let got = std::fs::read(get.1["to"].as_str().unwrap()).unwrap();
    assert_eq!(
        got,
        std::fs::read(home.dir.join("pack/app/README.md")).unwrap()
    );
    let mut words = one.words(&[(open.0, open.1), (one.said(6).0, one.said(6).1)]);
    words.push("--json".into());
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let err = home.fails(&words);
    assert!(err.contains("files.stat 出错（-32012）"), "{err}");
}

#[test]
fn 托管平台那篇() {
    let Some(home) = Home::new() else { return };
    let server = Server::new(|asked| {
        let pull = |number: u32, title: &str, label: &str| {
            json!({
                "number": number, "title": title, "state": "open", "merged": false,
                "html_url": format!("https://git.example.com/team/app/pulls/{number}"),
                "draft": title.starts_with("WIP: "),
                "head": { "label": label, "sha": "73f0d5b2c1a94e6f8d0b7a3c5e9f1d2b4a6c8e0f" },
                "base": { "ref": "main" },
                "user": { "login": "dev-a" },
                "updated_at": "2026-12-21T16:23:10Z",
            })
        };
        if asked.headers.contains("authorization: token old") {
            return (401, json!({ "message": "token is expired" }));
        }
        let line = asked.line.replace("/api/v1", "");
        match line.split('?').next().unwrap() {
            "GET /user" => (200, json!({ "login": "dev-a" })),
            "GET /repos/team/app/pulls" => (
                200,
                json!([
                    pull(12, "登录改用手机号", "fix/login"),
                    pull(11, "别的", "dev-b:x")
                ]),
            ),
            "POST /repos/team/app/pulls" if asked.body["head"] == "fix/again" => {
                (409, json!({ "message": "pull request already exists" }))
            }
            "POST /repos/team/app/pulls" => {
                let title = asked.body["title"].as_str().unwrap();
                (201, pull(13, title, "fix/login"))
            }
            _ => (
                200,
                json!({ "state": "failure", "statuses": [
                    { "context": "build", "status": "success", "target_url": "https://ci.example.com/7" },
                    { "context": "test", "status": "failure", "target_url": "https://ci.example.com/8" },
                ]}),
            ),
        }
    });
    let one = Example::new(&home, "forge", 0);
    let here = |ask: &mut Value| {
        let api = format!("{}/api/v1", server.url);
        ask["values"] = json!({ "api": api, "token": "tk_1" });
    };
    let pick = |value: &Value, keys: &[&str]| -> Vec<Value> {
        keys.iter().map(|key| value[*key].clone()).collect()
    };
    let keys = [
        "id", "title", "url", "state", "source", "target", "head", "author",
    ];

    let (said, wanted) = one.asked(2, |ask| {
        here(ask);
        ask["limit"] = json!(2);
    });
    let line = server.next("合并请求").line;
    assert!(
        line.starts_with("GET /api/v1/repos/team/app/pulls?state=open&"),
        "{line}"
    );
    assert_eq!(said["requests"].as_array().unwrap().len(), 1);
    let (first, meant) = (&said["requests"][0], &wanted["requests"][0]);
    assert_eq!(pick(first, &keys), pick(meant, &keys));
    assert_eq!(
        (&said["next"], &first["draft"]),
        (&wanted["next"], &json!(false))
    );

    let (said, wanted) = one.asked(3, here);
    let commit = "73f0d5b2c1a94e6f8d0b7a3c5e9f1d2b4a6c8e0f";
    let (said, wanted) = (&said["checks"][commit], &wanted["checks"][commit]);
    assert_eq!(said["state"], wanted["state"]);
    for nth in 0..2 {
        let keys = ["name", "state", "url"];
        assert_eq!(
            pick(&said["items"][nth], &keys),
            pick(&wanted["items"][nth], &keys)
        );
    }

    let (said, wanted) = one.asked(4, here);
    assert_eq!(said, wanted);
    let (said, wanted) = one.asked(5, here);
    let keys = ["id", "url", "draft", "source", "target"];
    assert_eq!(pick(&said, &keys), pick(&wanted, &keys));

    let (err, wanted) = one.refused(6, |ask| {
        here(ask);
        ask["values"]["token"] = json!("old");
    });
    assert!(err.contains(&wanted), "{err}");
    let (method, mut again, _) = one.said(5);
    here(&mut again);
    again["source"] = json!("fix/again");
    let words = one.words(&[(method, again)]);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    assert!(home.fails(&words).contains("-32014"));
}

#[test]
fn 定时任务的几篇() {
    let Some(home) = Home::new() else { return };
    app(&home);
    let one = Example::new(&home, "job", 0);
    let (said, wanted) = one.asked(2, |_| {});
    let argv = said["argv"].as_array().unwrap();
    assert_eq!(argv[0], wanted["argv"][0]);
    assert_eq!(argv.last(), wanted["argv"].as_array().unwrap().last());
    let (err, wanted) = one.refused(3, |_| {});
    assert!(err.contains(&wanted), "{err}");

    let one = Example::new(&home, "step", 0);
    let (said, _) = one.asked(2, |_| {});
    let port = said["env"]["PORT"].as_str().unwrap();
    assert_eq!(said["message"], format!("端口 {port}"));
    let (said, wanted) = one.asked(3, |_| {});
    assert_eq!(said, wanted);
    let tag = git(&home.dir.join("app"), &["tag", "--points-at", "HEAD"]);
    assert_eq!(wanted["message"], format!("已添加标签 {tag}"));
    // 重来一次：做过的不再做
    let (said, _) = one.asked(3, |_| {});
    assert_eq!(
        said,
        json!({ "skip": true, "message": format!("已有标签 {tag}") })
    );
    let (err, wanted) = one.refused(4, |_| {});
    assert!(err.contains(&wanted), "{err}");
}

#[test]
fn 运行环境那篇() {
    let Some(mut home) = Home::new() else { return };
    let docker = r#"
        const [verb, ...rest] = process.argv.slice(2);
        const refuse = (why) => { console.error(why); process.exitCode = 1; };
        if (require("fs").existsSync("down")) refuse("Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?");
        else if (verb === "rm") refuse(`Error response from daemon: No such container: ${rest[1]}`);
        else console.log("Version: 29.1.0");
    "#;
    fake_program(&mut home, "docker", docker);
    let one = Example::new(&home, "runner", 0);
    let (said, mut wanted) = one.asked(2, |_| {});
    // 主目录、用户号照跑测试的这个用户
    for (at, arg) in wanted["argv"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let text = arg.as_str().unwrap().to_string();
        *arg = match text.split(':').collect::<Vec<_>>()[..] {
            ["1000", "1000"] => said["argv"][at].clone(),
            [path, _, mode] => {
                let path = one.real(json!(path));
                let path = path.as_str().unwrap();
                json!(format!("{path}:{path}:{mode}"))
            }
            _ => one.real(json!(text)),
        };
    }
    assert_eq!(said, wanted);
    let (said, wanted) = one.asked(3, |_| {});
    assert_eq!(said, wanted);
    home.write("runner-0/down", "");
    let (err, wanted) = one.refused(4, |_| {});
    assert!(err.contains(&wanted), "{err}");
}

#[test]
fn 密钥来源那篇() {
    let Some(mut home) = Home::new() else { return };
    // 主密码从标准输入来，不对的、没有这一条的都是退出码 1
    let cli = r#"
        const [verb, ...rest] = process.argv.slice(2);
        const key = require("fs").readFileSync(0, "utf8").split(/\r?\n/)[0];
        const items = { "servers/web": " k7 Q2 ", "servers/db": "x", mail: "y" };
        const refuse = (why) => { console.error(why); process.exitCode = 1; };
        if (!rest.includes("-q")) refuse("Enter password to unlock:");
        else if (key !== "master") refuse("Invalid credentials were provided");
        else if (verb === "ls") console.log(["servers/", ...Object.keys(items)].join("\n"));
        else if (rest.join(" ") === `-q ${rest[1]} ${rest[2]} -a Password` && rest[2] in items) console.log(items[rest[2]]);
        else refuse("Could not find entry with path " + rest[2]);
    "#;
    fake_program(&mut home, "keepassxc-cli", cli);
    let mut one = Example::new(&home, "secret", 0).set("file=vault.kdbx");
    // 没人在场不问
    let (err, wanted) = one.refused(4, |_| {});
    assert!(err.contains(&wanted), "{err}");

    (one.with).extend(["--answer".to_string(), "key=master".into()]);
    let (said, wanted) = one.asked(3, |_| {});
    assert_eq!(said, wanted);
    // 值里的空白留着，只去掉多写的那个换行
    let (get, list) = (one.said(2), one.said(3));
    let (said, _) = one.ask(&[(get.0.clone(), get.1.clone()), (list.0, list.1)]);
    assert_eq!(said[0], json!({ "value": " k7 Q2 " }));
    assert_eq!(said.len(), 2);

    *one.with.last_mut().unwrap() = "key=wrong".into();
    let words = one.words(&[(get.0, get.1)]);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let err = home.fails(&words);
    assert!(err.contains("主密码不正确，或没有这一条"), "{err}");
}

#[test]
fn 主机的几篇() {
    let Some(mut home) = Home::new() else { return };
    let peers = json!({
        "a": { "ID": "nWeb", "HostName": "web", "TailscaleIPs": ["100.64.0.8"], "OS": "linux", "Online": true, "Tags": ["tag:server"] },
        "b": { "ID": "nPhone", "HostName": "phone", "TailscaleIPs": ["100.64.0.7"], "OS": "android" },
    });
    let status = |state: &str| json!({ "BackendState": state, "Peer": &peers }).to_string();
    let file = home.write("status.json", &status("Running"));
    let script = format!(
        "console.log(require('fs').readFileSync({}, 'utf8'))",
        json!(file)
    );
    fake_program(&mut home, "tailscale", &script);
    let docker = r#"
        const [verb, ...rest] = process.argv.slice(2);
        const fs = require("fs");
        const started = __filename + ".started";
        if (verb === "ps") console.log("web\ndb");
        else if (verb === "start") fs.writeFileSync(started, "");
        else if (rest.at(-1) !== "web") { console.error("No such container: " + rest.at(-1)); process.exitCode = 1; }
        else console.log(fs.existsSync(started));
    "#;
    fake_program(&mut home, "docker", docker);

    let one = Example::new(&home, "hosts", 0);
    let (said, wanted) = one.asked(2, |_| {});
    assert_eq!(said["hosts"], json!([&wanted["hosts"][0]]));
    let (said, _) = one.asked(2, |ask| ask["values"] = json!({}));
    assert_eq!(said["hosts"][1]["state"], "off", "{said}");
    std::fs::write(&file, status("NeedsLogin")).unwrap();
    let (err, wanted) = one.refused(3, |_| {});
    assert!(err.contains(&wanted), "{err}");

    // 停着的：没人在场时不开，在场时开起来
    let one = Example::new(&home, "reach", 0);
    let (err, wanted) = one.refused(3, |_| {});
    assert!(err.contains(&wanted), "{err}");
    let (said, wanted) = one.asked(2, |_| {});
    assert_eq!(
        (&said["prefix"], &said["os"]),
        (&wanted["prefix"], &wanted["os"])
    );
    let (method, params) = (
        "field.options".to_string(),
        json!({ "for": "reach/docker", "field": "container", "query": "w" }),
    );
    let (said, _) = one.ask(&[(method, params)]);
    assert_eq!(said[0], json!({ "options": [{ "value": "web" }] }));
    let (err, _) = one.refused(3, |ask| ask["values"]["container"] = json!("none"));
    assert!(err.contains("No such container: none"), "{err}");

    // 终端：运行它给的那个程序，收发原样转
    let device = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = device.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in device.incoming().flatten() {
            let _ = std::io::copy(&mut (&stream).take(4), &mut &stream);
        }
    });
    let one = Example::new(&home, "connect", 0);
    let near = |ask: &mut Value| {
        ask["values"]["host"] = json!("127.0.0.1");
        ask["values"]["port"] = json!(port);
    };
    one.asked(2, near);
    let (said, _) = one.asked(3, near);
    let argv = said["terminal"]["argv"].as_array().unwrap();
    let argv: Vec<&str> = argv.iter().map(|word| word.as_str().unwrap()).collect();
    let target = said["terminal"]["env"]["TARGET"].as_str().unwrap();
    let mut client = (Command::new(argv[0]).args(&argv[1..]))
        .env("TARGET", target)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    client.stdin.as_mut().unwrap().write_all(b"ping").unwrap();
    let mut shown = String::new();
    client
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut shown)
        .unwrap();
    assert_eq!(shown, "已连接 127.0.0.1\r\nping");
    assert!(client.wait().unwrap().success());

    // 文件：主机上的一个目录
    home.write("site/a.txt", "one");
    let one = Example::new(&home, "connect", 1);
    let to = home.write("out.txt", "");
    let open = json!({
        "key": "a", "connect": "dir", "address": "", "view": "files",
        "values": { "dir": home.dir.join("site") },
    });
    let ask = |method: &str, params: Value| (method.to_string(), params);
    let (said, _) = one.ask(&[
        ask("connect.open", open),
        ask(
            "files.put",
            json!({ "key": "a", "path": "/b.txt", "from": to }),
        ),
        ask("files.list", json!({ "key": "a", "path": "/" })),
        ask(
            "files.get",
            json!({ "key": "a", "path": "/a.txt", "to": to, "limit": 3 }),
        ),
    ]);
    let names: Vec<_> = (said[2]["entries"].as_array().unwrap().iter())
        .map(|one| &one["name"])
        .collect();
    assert_eq!(names, ["a.txt", "b.txt"]);
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "one");

    // 网页
    let one = Example::new(&home, "connect", 2);
    let server = Server::new(|_| (200, json!({})));
    let ask = json!({ "connect": "site", "values": { "url": server.url }, "address": "" });
    let (said, _) = one.ask(&[("connect.test".to_string(), ask)]);
    assert_eq!(said[0]["message"], "HTTP 200");
    let (said, _) = one.asked(6, |ask| {
        ask["values"] = json!({ "url": "http://127.0.0.1:9/" })
    });
    assert!(said["web"]["port"].as_u64().unwrap() > 0, "{said}");
}

#[test]
fn 通知_额度_设置_导出的几篇() {
    let Some(mut home) = Home::new() else { return };
    let server = Server::new(|asked| match asked.line.as_str() {
        "POST /closed" => (403, json!({})),
        line if line.starts_with("GET /api/experimental/") => {
            (200, json!({ "data": { "cost": 12.344 } }))
        }
        line if line.starts_with("GET /api/v4/projects?") => (
            200,
            json!([{ "id": 42, "path_with_namespace": "acme/app" }]),
        ),
        _ => (200, json!({})),
    });
    home.env.push((
        "XDG_STATE_HOME".into(),
        home.dir.join("state").to_string_lossy().into_owned(),
    ));

    let one = Example::new(&home, "notify", 0);
    let here = |ask: &mut Value| {
        ask["values"]["server"] = json!(server.url);
        ask["values"]["token"] = json!("tk_1");
    };
    one.asked(2, here);
    let asked = server.next("通知");
    assert_eq!(asked.line, "POST /kuai-7f3a");
    assert!(asked.headers.contains("authorization: bearer tk_1"));
    assert_eq!(
        String::from_utf8_lossy(&asked.raw),
        "修登录：等待确认\n运行 npm test"
    );
    let (err, _) = one.refused(3, |ask| {
        here(ask);
        ask["values"]["topic"] = json!("closed");
    });
    assert!(err.contains("拒收：HTTP 403"), "{err}");
    server.next("不收的");
    let (err, _) = one.refused(3, |ask| {
        ask["values"]["server"] = json!("http://127.0.0.1:9")
    });
    assert!(err.contains("无法连接 127.0.0.1:9"), "{err}");

    let one = Example::new(&home, "quota", 0).set("budget=50");
    let (err, wanted) = one.refused(4, |_| {});
    assert!(err.contains(&wanted), "{err}");
    let service = json!({ "url": server.url, "password": "pw" }).to_string();
    home.write("state/opencode/service.json", &service);
    let (said, wanted) = one.asked(2, |_| {});
    assert_eq!(said["plan"], wanted["plan"]);
    assert_eq!(said["windows"][0]["used"], wanted["windows"][0]["used"]);

    let one = Example::new(&home, "settings", 0);
    let (said, _) = one.asked(2, here);
    assert_eq!(
        said,
        json!({ "options": [{ "value": "42", "text": "acme/app" }] })
    );

    let one = Example::new(&home, "export", 0);
    let (said, _) = one.asked(2, |ask| ask["items"][0]["text"] = json!("<script>"));
    let page = said["text"].as_str().unwrap();
    for part in [
        "<!doctype html>",
        "&#60;script&#62;",
        "$ npm test\n1 failing",
        "src/login.ts +1 −1",
    ] {
        assert!(page.contains(part), "{page}");
    }
}

#[test]
fn 自己盯着的几篇() {
    let Some(home) = Home::new() else { return };
    let one = Example::new(&home, "events", 0).change("dataDir()", &json!(&home.dir).to_string());
    // 一样的来两次，只记一次
    let (method, params, _) = one.said(2);
    one.ask(&[(method.clone(), params.clone()), (method, params)]);
    let log = std::fs::read_to_string(home.dir.join("events.log")).unwrap();
    assert_eq!(
        log.matches("修登录：等待确认：运行 npm test").count(),
        1,
        "{log}"
    );
    assert_eq!(log.lines().count(), 2, "{log}");
    let one = Example::new(&home, "events", 1);
    let (method, params, _) = one.said(3);
    let mut closed = params.clone();
    closed["events"][0]["state"] = json!("closed");
    let (_, said) = one.ask(&[(method.clone(), params), (method, closed)]);
    let at = |text: &str| said.find(text).unwrap_or_else(|| panic!("{said}"));
    assert!(at("在等确认的：修登录") < at("在等确认的：没有"), "{said}");

    // 报过一次就不再报
    let mut one = Example::new(&home, "notice", 0)
        // 忙的时候问一次要一会儿：隔得太近，下一次看的时候上一次还没记下
        .change("60_000", "600")
        .change("used >= 90", "used >= 0")
        .change("used < 88", "used < 0");
    one.with.extend(["--wait".into(), "2s".into()]);
    let (_, sent) = one.ask(&[]);
    assert_eq!(sent.matches("← host.notice").count(), 1, "{sent}");
    assert!(sent.contains(r#""kind":"low""#), "{sent}");

    let port = listener().local_addr().unwrap().port();
    let one = Example::new(&home, "trigger", 0);
    let (method, params, _) = one.said(2);
    let watch = [(method, params)];
    let words = one.words(&watch);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let err = home.fails(&words);
    assert!(err.contains("请先在插件的设置中填写口令"), "{err}");
    let mut words = (one.set("token=k7Q2").set(&format!("port={port}"))).words(&watch);
    words.extend(["--wait".into(), "60s".into()]);
    let mut waiting = (home.command().args(words))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let said = lines_of(waiting.stderr.take().unwrap());
    home.wait("端口开了", || request(port, "POST /other", "k7Q2"));
    assert_eq!(request(port, "POST /other", "k7Q2"), Some(404));
    assert_eq!(request(port, "POST /deploy", "wrong"), Some(401));
    assert_eq!(request(port, "POST /deploy", "k7Q2"), Some(202));
    let fired = said.recv_timeout(TIMEOUT).unwrap();
    let _ = waiting.kill();
    let _ = waiting.wait();
    let (_, wanted) = fired
        .split_once("← trigger.fired ")
        .unwrap_or_else(|| panic!("{fired}"));
    let fired: Value = serde_json::from_str(wanted).unwrap();
    assert_eq!(
        fired,
        json!({ "key": "task1797871210983", "summary": "POST /deploy" })
    );
}

#[test]
fn 画面_页面的几篇() {
    let Some(home) = Home::new() else { return };
    let one = Example::new(&home, "screen", 0);
    let (mut said, mut wanted) = one.asked(21, |_| {});
    // 干了几秒要自己记着，例子里没做
    for view in [&mut said, &mut wanted] {
        view.as_object_mut().unwrap().remove("progress");
    }
    assert_eq!(said, wanted);
    let (said, _) = one.asked(21, |ask| {
        ask["screen"]["lines"][3]["text"] = json!("再看看")
    });
    assert_eq!(said["draft"], json!({ "state": "text", "text": "再看看" }));
    let (said, _) = one.asked(21, |ask| ask["screen"]["lines"][4]["text"] = json!(""));
    assert_eq!(said["screen"], "unknown");

    let open = |page: &str| {
        let ask = json!({ "key": "a", "page": page });
        ("view.open".to_string(), ask)
    };
    let act = |action: &str, item: &str| {
        let ask = json!({ "key": "a", "action": action, "item": item });
        ("view.action".to_string(), ask)
    };
    let one = Example::new(&home, "page", 0);
    let (said, sent) = one.ask(&[open("build"), act("stop", "1")]);
    let cells = &said[0]["blocks"][0]["rows"][0]["cells"];
    assert_eq!(cells, &json!(["web", "正在构建"]));
    assert!(
        sent.contains("← view.changed") && sent.contains("已停止"),
        "{sent}"
    );

    if python(&home.dir, "").is_none() {
        return;
    }
    let one = Example::new(&home, "page", 1);
    let (said, sent) = one.ask(&[open("counter"), act("add", "")]);
    assert_eq!(said[0]["blocks"][0]["text"], "点了 0 次");
    assert!(sent.contains("点了 1 次"), "{sent}");

    let one = Example::new(&home, "panel", 1);
    let target = json!({ "kind": "session", "session": "t1", "path": home.dir });
    let ask = json!({ "key": "p", "panel": "place", "target": target });
    let (said, _) = one.ask(&[("view.open".to_string(), ask)]);
    let shown = json!(["目录", home.dir]);
    assert_eq!(said[0]["blocks"][0]["pairs"][0], shown);
}

#[test]
fn 带上_mcp_服务的一篇() {
    let Some(home) = Home::new() else { return };
    let one = Example::new(&home, "carry", 0);
    let (said, _) = one.asked(30, |_| {});
    let file = said["files"][0]["path"].as_str().unwrap();
    assert_eq!(said["insert"], json!([format!("--servers={file}")]));
    let made: Value = serde_json::from_str(said["files"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(made["linear"]["run"][1], "mcp");
    assert_eq!(made["context7"]["address"], "https://mcp.context7.com/mcp");
}
