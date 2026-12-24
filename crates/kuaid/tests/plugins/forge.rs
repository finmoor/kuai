//! 托管平台（`[[forge]]`）：`github`、`gitlab` 两个插件，平台是本机的假服务器。

use super::*;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// 一个仓库 `app`：`main` 已经推送，`topic` 比它多一个提交，也推送了；远程是 `url`。回它的目录。
fn app(home: &Home, url: &str) -> String {
    home.write("app/a.txt", "a");
    let root = home.dir.join("app");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "first"]);
    git(
        &root,
        &["remote", "add", "origin", &format!("{url}/team/app.git")],
    );
    git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&root, &["checkout", "-q", "-b", "topic"]);
    let message = "登录改版\n\n改成手机号";
    git(&root, &["commit", "-q", "--allow-empty", "-m", message]);
    git(&root, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    root.to_string_lossy().into_owned()
}

/// 命令没成时写出来的 JSON：没读成的，结果照给，退出码是 1。
fn troubled(home: &Home, args: &[&str]) -> (Value, String) {
    let mut args = args.to_vec();
    args.push("--json");
    let (ok, out, err) = home.run(&args);
    assert!(!ok, "{args:?}：{out}");
    (serde_json::from_str(&out).unwrap(), err)
}

fn pull(number: u32, title: &str) -> Value {
    json!({
        "number": number, "title": title, "url": format!("https://x.example/{number}"),
        "state": "OPEN", "isDraft": false, "updatedAt": "2026-12-20T00:00:00Z",
        "headRefName": "topic", "headRefOid": SHA, "baseRefName": "main",
        "isCrossRepository": false, "reviewDecision": "APPROVED",
        "author": { "login": "dev-a" }, "headRepositoryOwner": { "login": "team" },
        "reviewRequests": { "totalCount": 0 }, "latestOpinionatedReviews": { "nodes": [] },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS" } } }] },
    })
}

/// 假的 GitHub：`limited` 里是真的时限流；`topic` 创建过一次就已经有了。
pub fn github(limited: Arc<Mutex<bool>>) -> Server {
    let made = Mutex::new(false);
    Server::new(move |asked| {
        if *limited.lock().unwrap() {
            return (429, json!({ "message": "slow down" }));
        }
        let query = asked.body["query"].as_str().unwrap_or_default();
        if asked.line == "POST /api/v3/repos/team/app/pulls" {
            if asked.body["title"] == "拒绝" {
                return (403, json!({ "message": "Must be a collaborator" }));
            }
            if std::mem::replace(&mut *made.lock().unwrap(), true) {
                let said = "A pull request already exists for team:topic.";
                return (
                    422,
                    json!({ "message": "Validation Failed", "errors": [{ "message": said }] }),
                );
            }
            return (
                201,
                json!({
                    "number": 13, "title": asked.body["title"], "draft": asked.body["draft"],
                    "html_url": "https://x.example/13", "updated_at": "2026-12-20T00:00:00Z",
                    "head": { "sha": SHA }, "user": { "login": "dev-a" },
                }),
            );
        }
        let data = if query.contains("viewer") {
            json!({ "viewer": { "login": "dev-a" } })
        } else if query.contains("pullRequests") {
            let (after, more) = (&asked.body["variables"]["after"], json!("P2"));
            let (one, page) = match *after == more {
                true => (
                    pull(11, "旧的"),
                    json!({ "hasNextPage": false, "endCursor": null }),
                ),
                false => (
                    pull(12, "新的"),
                    json!({ "hasNextPage": true, "endCursor": more }),
                ),
            };
            json!({ "repository": { "pullRequests": { "pageInfo": page, "nodes": [one] } } })
        } else {
            let run = json!({
                "__typename": "CheckRun", "name": "build", "status": "COMPLETED",
                "conclusion": "FAILURE", "detailsUrl": "https://ci.example/1",
                "startedAt": "2026-12-20T00:00:00Z", "completedAt": "2026-12-20T00:02:00Z",
                "checkSuite": null,
            });
            let rollup = json!({ "state": "FAILURE", "contexts": { "nodes": [run] } });
            json!({ "repository": { "c0": { "statusCheckRollup": rollup } } })
        };
        (200, json!({ "data": data }))
    })
}

/// 问了平台几次（到现在为止还没数过的）。
fn count(server: &Server) -> usize {
    server.seen.try_iter().count()
}

#[test]
fn 托管平台_github() {
    let Some(mut home) = Home::new() else { return };
    // 令牌没填，用主机上 GitHub CLI 的登录
    let script = r#"const [auth, token, flag, host] = process.argv.slice(2);
if (auth === "auth" && token === "token" && flag === "--hostname") console.log("gho_" + host);
else process.exit(1);"#;
    fake_program(&mut home, "gh", script);
    let limited = Arc::new(Mutex::new(false));
    let server = github(limited.clone());
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    let repo = app(&home, &server.url);
    let requests = ["forge", "requests", "--repo", &repo];

    // 没装插件、没指定：各说各的，都没去问
    let (got, err) = troubled(&home, &requests);
    assert_eq!(
        (&got["trouble"]["why"], &got["place"]["host"]),
        (&json!("unset"), &json!(host))
    );
    assert!(err.contains("未指定"), "{err}");
    // 远程写成 http 的公开站点照 https 问：令牌不明文发出去
    git(&home.dir, &["init", "-q", "plain"]);
    let plain = home.dir.join("plain");
    git(
        &plain,
        &["remote", "add", "origin", "http://github.com/team/app.git"],
    );
    let there = plain.to_string_lossy();
    let (got, _) = troubled(&home, &["forge", "requests", "--repo", &there]);
    assert_eq!(got["place"]["web"], "https://github.com/team/app");
    home.kuai(&["forge", "set", &host, "--forge", "github"]);
    assert_eq!(troubled(&home, &requests).0["trouble"]["why"], "plain");
    // 装上就由它接着做，不用重新指定
    home.add("github");
    let types = home.json(&["forge", "types"]);
    let kinds: Vec<&str> = (types.as_array().unwrap().iter())
        .map(|one| one["key"].as_str().unwrap())
        .collect();
    assert_eq!(kinds[0], "github/github", "{kinds:?}");
    let said = home.kuai(&["forge", "test", &host]);
    assert_eq!(said, "登录成功：dev-a");
    assert_eq!(count(&server), 1);

    let got = home.json(&requests);
    let first = &got["requests"][0];
    assert_eq!(
        (&first["id"], &first["title"]),
        (&json!("#12"), &json!("新的"))
    );
    assert_eq!(
        (&first["checks"], &first["review"]),
        (&json!("pass"), &json!("approved"))
    );
    assert_eq!(
        (&got["next"], &got["place"]["request"]),
        (&json!("P2"), &json!("拉取请求"))
    );
    assert!(got["trouble"].is_null() && got["read"].is_string());
    let asked = server.next("合并请求");
    assert_eq!(asked.line, "POST /api/graphql");
    assert!(
        asked
            .headers
            .contains(&format!("authorization: bearer gho_{host}"))
    );
    assert_eq!(asked.body["variables"]["states"], json!(["OPEN"]));
    // 一分钟内不再问；要新的才问
    assert_eq!(home.json(&requests), got);
    assert_eq!(count(&server), 0);
    home.kuai(&[&requests[..], &["--refresh"]].concat());
    assert_eq!(count(&server), 1);
    let more = home.json(&[&requests[..], &["--page", "P2"]].concat());
    assert_eq!(
        (&more["requests"][0]["id"], &more["next"]),
        (&json!("#11"), &json!(""))
    );
    let table = home.kuai(&requests);
    assert!(
        table.contains("topic → main") && table.contains("已批准"),
        "{table}"
    );

    let head = git(&home.dir.join("app"), &["rev-parse", "HEAD"]);
    let checks = home.json(&["forge", "checks", "--repo", &repo]);
    let one = &checks["checks"][&head];
    assert_eq!(
        (&one["state"], &one["items"][0]["ms"]),
        (&json!("fail"), &json!(120_000))
    );
    let err = home.fails(&["forge", "checks", "nothing", "--repo", &repo]);
    assert!(err.contains("未找到提交 nothing"), "{err}");
    count(&server);

    // 这个合并请求改了什么：从两边分开的地方比；没获取到本地的说是哪个提交
    let root = home.dir.join("app");
    let main = git(&root, &["rev-parse", "main"]);
    let range = |head: &str| json!({ "repo": repo, "target": "main", "head": head });
    let got = home.api("plugin.forge.range", range(&head));
    assert_eq!(got["base"], json!(main));
    let asked = range(SHA).to_string();
    let err = home.fails(&["api", "plugin.forge.range", &asked]);
    assert!(err.contains("尚未获取提交 01234567"), "{err}");

    // 创建之前看一眼：两头照仓库补齐，标题、说明照提交
    git(&root, &["commit", "-q", "--allow-empty", "-m", "later"]);
    let draft = |target: &str| {
        let ask = json!({ "repo": repo, "remote": "", "source": "", "target": target });
        home.api("plugin.forge.draft", ask)
    };
    let got = draft("");
    assert_eq!(
        (&got["source"], &got["pushed_as"], &got["target"]),
        (&json!("topic"), &json!("topic"), &json!("main"))
    );
    assert_eq!(
        (&got["sources"], &got["targets"]),
        (&json!(["topic", "main"]), &json!(["main", "topic"]))
    );
    assert_eq!(
        (&got["commits"], &got["unpushed"], &got["title"]),
        (&json!(2), &json!(1), &json!("登录改版"))
    );
    assert_eq!(got["body"], "改成手机号\n\n- later");
    assert!(got["problem"].is_null(), "{got}");
    let got = draft("topic");
    assert!(got["problem"].as_str().unwrap().contains("相同"), "{got}");
    assert_eq!(count(&server), 0);

    // 创建：没写的照仓库补齐，本地没推送的说一声；再来一次说已经有了是哪一个。不让创建的，照样能读
    let create = ["forge", "create", "--repo", &repo, "--draft"];
    let err = home.fails(&[&create[..], &["--title", "拒绝"]].concat());
    assert!(err.contains("Must be a collaborator"), "{err}");
    let merged = home.json(&[&requests[..], &["--state", "merged"]].concat());
    assert!(merged["trouble"].is_null(), "{merged}");
    count(&server);
    let (ok, out, err) = home.run(&create);
    assert!(ok, "{err}");
    assert_eq!(out, "#13  https://x.example/13");
    assert!(err.contains("1 个提交未推送"), "{err}");
    let asked = server.next("创建");
    assert_eq!(
        asked.body,
        json!({ "title": "登录改版", "body": "改成手机号", "head": "topic", "base": "main", "draft": true })
    );
    let err = home.fails(&create);
    assert!(
        err.contains("已有打开的合并请求：#12 https://x.example/12"),
        "{err}"
    );
    let err = home.fails(&["forge", "create", "--repo", &repo, "--source", "main"]);
    assert!(err.contains("相同"), "{err}");

    // 限流了：给上次读到的，说什么时候再试；到时候之前不再问
    count(&server);
    *limited.lock().unwrap() = true;
    let again = [&requests[..], &["--refresh"]].concat();
    let (got, err) = troubled(&home, &again);
    assert_eq!(
        (&got["trouble"]["why"], &got["requests"][0]["id"]),
        (&json!("limited"), &json!("#12"))
    );
    assert!(
        got["trouble"]["retry"].is_string() && err.contains("请求频率"),
        "{err}"
    );
    assert_eq!(count(&server), 1);
    let other = [&requests[..], &["--state", "all"]].concat();
    assert_eq!(troubled(&home, &other).0["trouble"]["why"], "limited");
    assert_eq!(count(&server), 0);
    let board = home.json(&["forge", "list"]);
    let site = &board["sites"][0];
    assert_eq!(
        (&site["host"], &site["trouble"]["why"]),
        (&json!(host), &json!("limited"))
    );
}

#[test]
fn 没有权限的_只歇那个仓库的那件事() {
    let Some(home) = Home::new() else { return };
    let no =
        |said: &str| json!({ "data": {}, "errors": [{ "type": "FORBIDDEN", "message": said }] });
    let server = Server::new(move |asked| {
        let query = asked.body["query"].as_str().unwrap_or_default();
        let answer = match asked.body["variables"]["owner"].as_str() {
            Some("closed") => no("Resource protected by organization SAML enforcement"),
            _ if !query.contains("pullRequests") => no("Resource not accessible"),
            _ => json!({ "data": { "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pull(12, "新的")],
            } } } }),
        };
        (200, answer)
    });
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    let repo = app(&home, &server.url);
    git(&home.dir, &["init", "-q", "other"]);
    let other = home.dir.join("other");
    let url = format!("{}/closed/app.git", server.url);
    git(&other, &["remote", "add", "origin", &url]);
    let other = other.to_string_lossy();
    home.add("github");
    home.kuai(&["forge", "set", &host, "--forge", "github", "token=ghp_x"]);

    let refused = |args: &[&str], why: &str| {
        let (got, err) = troubled(&home, args);
        assert_eq!(got["trouble"]["why"], "expired", "{got}");
        assert!(err.contains(&format!("权限不足：{why}")), "{err}");
    };
    let checks = ["forge", "checks", "--repo", &repo];
    refused(&checks, "Resource not accessible");
    refused(
        &["forge", "requests", "--repo", &other],
        "Resource protected",
    );
    count(&server);
    // 一分钟内不再问的只有它们自己
    refused(&checks, "Resource not accessible");
    assert_eq!(count(&server), 0);
    for state in ["open", "closed"] {
        let got = home.json(&["forge", "requests", "--repo", &repo, "--state", state]);
        assert_eq!(got["requests"][0]["id"], "#12", "{got}");
    }
    let board = home.json(&["forge", "list"]);
    assert!(board["sites"][0]["trouble"].is_null(), "{board}");
}

#[test]
fn 托管平台_gitlab() {
    let Some(mut home) = Home::new() else { return };
    // 主机上装着 GitLab CLI，没登录
    fake_program(&mut home, "glab", "process.exit(1);");
    let server = Server::new(|asked| {
        let token = (asked.headers.lines())
            .find_map(|line| line.strip_prefix("authorization: bearer "))
            .unwrap_or_default();
        if token == "glpat-old" || token == "glpat-cli" {
            return (401, json!({ "message": "401 Unauthorized" }));
        }
        if asked.line == "GET /api/v4/user" {
            return (200, json!({ "username": "dev-a" }));
        }
        if asked.line == "POST /api/v4/projects/team%2Fapp/merge_requests" {
            return (
                201,
                json!({
                    "iid": 7, "title": asked.body["title"], "draft": false, "sha": SHA,
                    "web_url": "https://x.example/7", "updated_at": "2026-12-20T00:00:00Z",
                    "author": { "username": "dev-a" },
                }),
            );
        }
        // 私有的项目：不登录看不到
        let project = match token.is_empty() {
            true => Value::Null,
            false => json!({ "mergeRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [],
            } }),
        };
        (200, json!({ "data": { "project": project } }))
    });
    let host = server.url.strip_prefix("http://").unwrap().to_string();
    let repo = app(&home, &server.url);
    home.add("gitlab");
    let requests = ["forge", "requests", "--repo", &repo];
    let set = |values: &[&str]| home.run(&[&["forge", "set", &host][..], values].concat());

    assert!(set(&[]).2.contains("--forge"));
    assert!(set(&["--forge", "gitlab", "nope=1"]).2.contains("nope"));
    assert!(set(&["--forge", "gitlab"]).0);
    assert_eq!(troubled(&home, &requests).0["trouble"]["why"], "token");
    // 照提示去登录了 GitLab CLI：马上就用得上
    let script = "bin/node_modules/fake-glab/cli.js";
    home.write(script, "console.log('glpat-cli');");
    let (_, err) = troubled(&home, &[&requests[..], &["--refresh"]].concat());
    assert!(err.contains("令牌无效或已过期"), "{err}");
    assert!(set(&["token=glpat-old"]).0);
    let (got, err) = troubled(&home, &requests);
    assert_eq!(got["trouble"]["why"], "expired");
    assert!(err.contains("令牌无效或已过期"), "{err}");
    let err = home.fails(&["forge", "test", &host]);
    assert!(err.contains("令牌无效或已过期"), "{err}");
    // 换了令牌马上再问；没有合并请求不是出错
    assert!(set(&["token=glpat-new"]).0);
    let (ok, out, err) = home.run(&requests);
    assert!(
        ok && out.is_empty() && err.contains("暂无合并请求"),
        "{out}{err}"
    );

    // 令牌在密钥库里，别处都没有；改了接口地址，存着的令牌不照用
    let kept =
        |name: &str| std::fs::read_to_string(home.dir.join(".kuai").join(name)).unwrap_or_default();
    assert!(
        kept("forges.json").contains("gitlab/gitlab") && !kept("forges.json").contains("glpat")
    );
    assert!(kept("plugin-secrets.json").contains("glpat-new"));
    let board = home.json(&["forge", "list", "--check"]);
    assert_eq!(
        (&board["sites"][0]["set"], &board["sites"][0]["message"]),
        (&json!(["token"]), &json!("dev-a"))
    );
    assert!(!board.to_string().contains("glpat"));
    assert!(
        set(&["api=https://git.example.com"])
            .2
            .contains("请重新填写「访问令牌」")
    );

    // 插件（定时任务的步骤）自己运行 `kuai forge create`
    home.write("maker/plugin.toml", "protocol = 4\nname = \"maker\"\nversion = \"1.0.0\"\nrun = [\"node\", \"main.js\"]\n[[command]]\nid = \"go\"\nname = \"go\"\nwhere = [\"repo\"]\n");
    home.write(
        "maker/main.js",
        r#"const kuai = require("./kuai.js");
kuai.serve({
  async "command.run"({ target }) {
    const made = await kuai.run(process.env.KUAI_BIN, ["forge", "create", "--repo", target.repo ?? target.path, "--body", "-", "--json"], { input: "由任务创建" });
    if (made.code) throw kuai.fail(made.stderr);
    return { message: JSON.parse(made.stdout).request.url };
  },
});"#,
    );
    std::fs::copy(
        super::repo("plugins/sdk/kuai.js"),
        home.dir.join("maker/kuai.js"),
    )
    .unwrap();
    home.kuai(&["plugin", "add", "./maker", "-q"]);
    home.kuai(&["plugin", "enable", "maker", "--yes"]);
    count(&server);
    let said = home.kuai(&["plugin", "run", "maker/go", "--repo", &repo]);
    assert!(said.contains("https://x.example/7"), "{said}");
    let asked = server.next("创建");
    assert_eq!(
        asked.body,
        json!({ "source_branch": "topic", "target_branch": "main", "title": "登录改版", "description": "由任务创建" })
    );

    // 删了：令牌一起删，又回到没指定
    let err = home.fails(&["forge", "delete", &host]);
    assert!(err.contains("--yes") && err.contains(&host), "{err}");
    assert!(kept("plugin-secrets.json").contains("glpat"));
    home.kuai(&["forge", "delete", &host, "--yes"]);
    assert!(!kept("plugin-secrets.json").contains("glpat"));
    assert_eq!(troubled(&home, &requests).0["trouble"]["why"], "unset");
    assert!(home.fails(&["forge", "delete", &host]).contains("未设置"));
    // 插件停用着的说是哪个插件；连数据一起卸了，指定给它的也不要了
    assert!(set(&["--forge", "gitlab", "token=glpat-x"]).0);
    home.kuai(&["plugin", "disable", "gitlab"]);
    let (got, err) = troubled(&home, &requests);
    assert_eq!(got["trouble"]["why"], "plugin");
    assert!(err.contains("插件「gitlab」未安装或未启用"), "{err}");
    home.kuai(&["plugin", "remove", "gitlab", "--data", "--yes"]);
    assert_eq!(troubled(&home, &requests).0["trouble"]["why"], "unset");
}
