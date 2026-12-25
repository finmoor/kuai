//! 随 Kuai 提供的 Git 那几个插件（`plugins/builtin/git`）：不用装，直接用。网上的东西是本机的假服务器。

use super::*;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// 一个仓库 `app`：远程是 `url`，在 `topic` 分支上，两头都推送过。回它的目录。
fn app(home: &Home, url: &str) -> String {
    home.write("app/a.txt", "a");
    let root = home.dir.join("app");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "first"]);
    git(&root, &["remote", "add", "origin", url]);
    git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&root, &["checkout", "-q", "-b", "topic"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "登录改版"]);
    git(&root, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    root.to_string_lossy().into_owned()
}

/// 直接和一个编进来的插件说一句：`kuaid agent-impl <名字>`，回它答的。
fn talk(home: &Home, plugin: &str, env: &[(&str, &str)], method: &str, params: Value) -> Value {
    let mut child = (home.command().args(["agent-impl", plugin]))
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    writeln!(stdin, "{ask}").unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let answer = lines.next().unwrap().unwrap();
    drop(stdin);
    child.wait().unwrap();
    serde_json::from_str(&answer).unwrap()
}

#[test]
fn 随_kuai_提供的_github_用主机上_cli_的登录() {
    let Some(mut home) = Home::shipped() else {
        return;
    };
    let script = r#"const [auth, token, flag, host] = process.argv.slice(2);
if (auth === "auth" && token === "token" && flag === "--hostname") console.log("gho_" + host);
else process.exit(1);"#;
    fake_program(&mut home, "gh", script);
    // 只在登录 shell 的 PATH 里有：homebrew 这类装的，开机时起的常驻进程自己找不到
    home.env.retain(|(name, _)| name != "PATH");
    let server = forge::github(Arc::default());
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    let repo = app(&home, &format!("{}/team/app.git", server.url));
    home.kuai(&["forge", "set", &host, "--forge", "github"]);
    let got = home.json(&["forge", "requests", "--repo", &repo]);
    assert!(got["trouble"].is_null(), "{got}");
    assert_eq!(got["place"]["forge"], "github/github");
    let first = &got["requests"][0];
    assert_eq!(
        (&first["title"], &first["checks"], &got["next"]),
        (&json!("新的"), &json!("pass"), &json!("P2"))
    );
    let asked = server.next("令牌");
    let token = format!("authorization: bearer gho_{host}");
    assert!(asked.headers.contains(&token), "{}", asked.headers);
    assert_eq!(home.kuai(&["forge", "test", &host]), "登录成功：dev-a");
    let head = git(&home.dir.join("app"), &["rev-parse", "HEAD"]);
    let checks = home.json(&["forge", "checks", "--repo", &repo]);
    let one = &checks["checks"][&head];
    assert_eq!(
        (&one["state"], &one["items"][0]["ms"]),
        (&json!("fail"), &json!(120_000))
    );
    let made = home.kuai(&["forge", "create", "--repo", &repo]);
    assert_eq!(made, "#13  https://x.example/13");
    let err = home.fails(&["forge", "create", "--repo", &repo]);
    assert!(err.contains("已有打开的合并请求"), "{err}");
}

#[test]
fn 随_kuai_提供的_gitlab() {
    let Some(mut home) = Home::shipped() else {
        return;
    };
    fake_program(&mut home, "glab", "process.exit(1);");
    let server = Server::new(|asked| {
        if !asked.headers.contains("authorization: bearer glpat-x") {
            return (200, json!({ "data": { "project": null } }));
        }
        if asked.line == "POST /api/v4/projects/team%2Fapp/merge_requests" {
            let made = json!({ "iid": 7, "title": asked.body["title"], "sha": SHA, "web_url": "https://x.example/7", "updated_at": "2026-12-20T00:00:00Z" });
            return (201, made);
        }
        if asked.line == "GET /api/v4/user" {
            return (200, json!({ "username": "dev-a" }));
        }
        let page = json!({ "hasNextPage": false, "endCursor": null });
        let requests = json!({ "pageInfo": page, "nodes": [] });
        (
            200,
            json!({ "data": { "project": { "mergeRequests": requests } } }),
        )
    });
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    let repo = app(&home, &format!("{}/team/app.git", server.url));
    home.kuai(&["forge", "set", &host, "--forge", "gitlab"]);
    let requests = ["forge", "requests", "--repo", &repo];
    let (ok, _, err) = home.run(&requests);
    assert!(!ok && err.contains("GitLab CLI 也未登录"), "{err}");
    home.kuai(&["forge", "set", &host, "token=glpat-x"]);
    assert_eq!(home.kuai(&["forge", "test", &host]), "登录成功：dev-a");
    let (ok, out, err) = home.run(&requests);
    assert!(ok && err.contains("暂无合并请求"), "{out}{err}");
    let made = home.kuai(&["forge", "create", "--repo", &repo]);
    assert_eq!(made, "!7  https://x.example/7");
}

#[test]
fn 问公开的站点_一律走_https_经代理时不把令牌给代理_没装_curl_的说清楚() {
    let Some(home) = Home::shipped() else { return };
    let ask = json!({
        "forge": "github", "values": { "token": "ghp_secret" },
        "host": "github.com", "web": "http://github.com",
    });
    // 不肯转的代理：到不了真的 GitHub
    let proxy = Server::new(|_| (502, json!({})));
    let env = [
        ("HTTPS_PROXY", proxy.url.as_str()),
        ("https_proxy", &proxy.url),
        ("http_proxy", &proxy.url),
    ];
    let answer = talk(&home, "github", &env, "forge.test", ask.clone());
    let said = answer["error"]["message"].as_str().unwrap();
    assert!(said.starts_with("无法连接 api.github.com（"), "{answer}");
    let asked = proxy.next("经代理");
    assert_eq!(asked.line, "CONNECT api.github.com:443");
    assert!(!asked.headers.contains("ghp_"), "{}", asked.headers);
    assert!(!answer.to_string().contains("ghp_"));

    let nothing = [("PATH", "")];
    let answer = talk(&home, "github", &nothing, "forge.test", ask);
    assert_eq!(
        (&answer["error"]["code"], &answer["error"]["message"]),
        (&json!(-32012), &json!("未找到命令 curl"))
    );
}

#[test]
fn 随_kuai_提供的_git_publish_推送后经_kuai_创建合并请求() {
    let Some(mut home) = Home::shipped() else {
        return;
    };
    home.env.push(("FR_KUAID_TASK_TICK".into(), "300".into()));
    let work = tasks::Work::at(home);
    let home = &work.home;
    let server = forge::github(Arc::default());
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    // 地址是托管平台的，推送到本机的一个裸仓库
    let (code, bare) = (home.dir.join("code"), home.dir.join("bare.git"));
    git(&home.dir, &["init", "-q", "--bare", "bare.git"]);
    let web = format!("{}/team/app.git", server.url);
    git(&code, &["remote", "add", "origin", &web]);
    let instead = format!("url.{}.pushInsteadOf", bare.to_string_lossy());
    for (key, value) in [
        (instead.as_str(), web.as_str()),
        ("user.name", "dev-a"),
        ("user.email", "dev-a@example.com"),
    ] {
        git(&code, &["config", key, value]);
    }
    git(&code, &["push", "-q", "origin", "main"]);
    home.kuai(&["plugin", "config", "git-publish", "message=chore: {task}"]);
    home.kuai(&["forge", "set", &host, "--forge", "github", "token=ghp_x"]);

    let steps = |job| {
        let after = "publish draft=true";
        ["--before", "worktree", "--job", job, "--after", after]
    };
    work.add("更新依赖", &steps("command echo new> b.txt"));
    let run = work.done(&work.start("更新依赖"));
    let step = &run["steps"][1];
    assert_eq!(
        (&step["message"], &step["url"]),
        (&json!("已创建拉取请求 #13"), &json!("https://x.example/13")),
        "{run}"
    );
    let branch = run["branch"].as_str().unwrap();
    let said = git(&bare, &["log", "-1", "--format=%s", branch]);
    assert_eq!(said, "chore: 更新依赖");
    let output = home.kuai(&["task", "step", run["id"].as_str().unwrap(), "2"]);
    for one in ["$ git add --all", "$ git push", "#13  https://x.example/13"] {
        assert!(output.contains(one), "{output}");
    }
    // 没有改动的跳过
    work.add("没改", &steps("command echo hi"));
    let run = work.done(&work.start("没改"));
    assert_eq!(tasks::states(&run), ["ok", "skipped"], "{run}");
}

#[test]
fn 随_kuai_提供的_网页链接_工单号_提交号_候选() {
    let Some(home) = Home::shipped() else { return };
    let repo = app(&home, "ssh://git@git.example.com:2222/acme/app.git");
    let root = home.dir.join("app");
    let head = git(&root, &["rev-parse", "HEAD"]);
    let copy = ["plugin", "run", "permalink/copy", "--repo", &repo];
    let err = home.fails(&copy);
    assert!(err.contains("无法识别 git.example.com 的托管平台"), "{err}");
    home.kuai(&["plugin", "config", "permalink", "flavor=gitlab"]);
    let web = "https://git.example.com/acme/app";
    assert_eq!(home.kuai(&copy), format!("{web}/-/tree/{head}"));
    let branch = [&copy[..], &["--branch", "topic"]].concat();
    assert_eq!(home.kuai(&branch), format!("{web}/-/tree/topic"));

    let tickets = "tickets=https://t.example/browse";
    home.kuai(&["plugin", "config", "issue-links", tickets]);
    let found = home.json(&["plugin", "links", "修 CORE-7、#12", "--repo", &repo]);
    let urls: Vec<_> = (found["links"].as_array().unwrap().iter())
        .map(|one| one["url"].as_str().unwrap())
        .collect();
    let issue = format!("{web}/issues/12");
    assert_eq!(urls, ["https://t.example/browse/CORE-7", issue.as_str()]);
    // 前几个字可能全是数字，那样的不认
    let letter = head.find(|c: char| c.is_ascii_lowercase()).unwrap();
    let short = &head[..=letter.max(8)];
    let out = home.kuai(&["plugin", "links", short, "--open", "--repo", &repo]);
    assert!(
        out.starts_with("登录改版\n") && out.ends_with(&head),
        "{out}"
    );

    let find = |query: &str| {
        let found = home.json(&["plugin", "mention", query, "--cwd", &repo]);
        let items = found["items"].as_array().unwrap().iter();
        let texts = items.map(|one| one["text"].as_str().unwrap().to_string());
        texts.collect::<Vec<_>>()
    };
    let abbreviated = git(&root, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(find("登录"), [format!("{abbreviated} (登录改版)")]);
    assert_eq!(find("topic"), ["topic", "origin/topic"]);
}
