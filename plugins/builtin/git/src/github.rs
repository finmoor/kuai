//! 托管平台 GitHub（github.com、GitHub Enterprise）：拉取请求、检查。读用 GraphQL，一次把检查、评审一起取齐
//! （<https://docs.github.com/graphql>）；创建用 REST（<https://docs.github.com/rest/pulls/pulls>）。

use std::sync::Arc;

use fr_core::forge::{Check, Checks, Outcome, Request, Review, State};
use fr_core::form::Values;
use fr_core::quota::parse_time_ms;
use fr_plugin::proto::{
    ChecksListed, ForgeChecks, ForgeCreate, ForgeRequests, ForgeTest, RequestsListed, Tested,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Reply};
use serde_json::{Value, json};

use crate::http::{Answer, Ask, Http, address, authorization, limited};
use crate::login::{Logins, expired, filled, refused};
use crate::url::{Url, component};
use crate::{site, word};

pub struct Github {
    http: Http,
    logins: Logins,
}

fn logins() -> Logins {
    Logins::new("GitHub", "gh", &["auth", "token", "--hostname"])
}

impl Github {
    pub fn new() -> Arc<Github> {
        Arc::new(Github {
            http: Http::default(),
            logins: logins(),
        })
    }

    /// 填的 `values` → 怎么问。
    fn client(&self, values: &Values, web: &str) -> Reply<Client<'_>> {
        let web = site(web)?;
        let (rest, graphql) = apis(filled(values, "api"), &web)?;
        let host = web.host();
        let token = match filled(values, "token") {
            "" => (self.logins.get(&host)?).ok_or_else(|| self.logins.unset())?,
            mine => mine.to_string(),
        };
        Ok(Client {
            hub: self,
            auth: authorization(&token)?,
            host,
            rest,
            graphql,
        })
    }
}

/// 接口在哪：REST 的、GraphQL 的。没填的照网页的主机名。GitHub 自己的站点一律 https，令牌不明文发出去。
fn apis(api: &str, web: &Url) -> Reply<(Url, Url)> {
    let given = match api {
        "" => None,
        api => Some(address(api)?),
    };
    // 只填了站点的，当没填
    let given = given.filter(|api| *api != web.root());
    let mut rest = match given {
        Some(api) => api,
        None if web.name == "github.com" || web.name.ends_with(".ghe.com") => Url {
            name: format!("api.{}", web.name),
            port: None,
            ..web.root()
        },
        None => web.root().under("/api/v3"),
    };
    let of = |site: &str| {
        let before = rest.name.strip_suffix(site);
        before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
    };
    if of("github.com") || of("ghe.com") {
        rest = rest.secured();
    }
    if let Some(base) = rest.path.strip_suffix("/graphql") {
        rest.path = format!("{base}/v3");
    }
    // 不是自己搭的，路径里没有 /v3
    if rest.name.starts_with("api.") && rest.path == "/v3" {
        rest.path.clear();
    }
    let base = rest.path.strip_suffix("/v3").unwrap_or(&rest.path);
    let graphql = Url {
        path: format!("{base}/graphql"),
        ..rest.clone()
    };
    Ok((rest, graphql))
}

struct Client<'a> {
    hub: &'a Github,
    /// 网页的主机名：照它记着登录
    host: String,
    auth: Option<String>,
    rest: Url,
    graphql: Url,
}

impl Client<'_> {
    fn post(&self, url: &Url, body: &Value) -> Reply<Answer> {
        let ask = Ask {
            auth: self.auth.as_deref(),
            body: Some(body),
        };
        let got = self.hub.http.call(url, ask)?;
        if got.status == 401 {
            self.hub.logins.forget(&self.host);
            return Err(expired());
        }
        let Some(Value::Object(body)) = &got.body else {
            return Err(self.hub.logins.odd(&url.host(), got.status));
        };
        // 有几种限流只写在内容里
        let said = body.get("message").and_then(Value::as_str);
        if got.status == 403 && said.is_some_and(spent) {
            return Err(limited(url, got.status, &got.headers));
        }
        Ok(got)
    }

    /// 问 GraphQL，回 `data` 和 `errors`：仓库在、里面有几样没权限看的，两样都有。
    fn ask(&self, query: &str, variables: Value) -> Reply<(Value, Vec<Value>)> {
        let url = &self.graphql;
        let mut body = json!({ "query": query });
        if !variables.is_null() {
            body["variables"] = variables;
        }
        let got = self.post(url, &body)?;
        let mut body = got.body.unwrap_or_default();
        let errors = match body["errors"].take() {
            Value::Array(errors) => errors,
            _ => Vec::new(),
        };
        let first = errors.first().and_then(|err| err["message"].as_str());
        let said = (first.or(body["message"].as_str()))
            .map_or_else(|| format!("HTTP {}", got.status), str::to_string);
        let out = errors.iter().any(|err| err["type"] == "RATE_LIMITED");
        if out || got.status == 403 && spent(&said) {
            return Err(limited(url, got.status, &got.headers));
        }
        if body["data"].is_object() {
            return Ok((body["data"].take(), errors));
        }
        if got.status == 403 {
            return Err(refused(&said));
        }
        Err(RpcError::other(format!("请求失败：{said}")).en(format!("The request failed: {said}")))
    }
}

fn spent(said: &str) -> bool {
    said.to_lowercase().contains("rate limit")
}

const REQUESTS: &str = "\
query($owner: String!, $name: String!, $first: Int!, $after: String, $states: [PullRequestState!], $branch: String) {
  repository(owner: $owner, name: $name) {
    pullRequests(first: $first, after: $after, states: $states, headRefName: $branch, orderBy: { field: CREATED_AT, direction: DESC }) {
      pageInfo { hasNextPage endCursor }
      nodes {
        number title url state isDraft updatedAt headRefName headRefOid baseRefName isCrossRepository reviewDecision
        author { login }
        headRepositoryOwner { login }
        reviewRequests { totalCount }
        latestOpinionatedReviews(first: 20) { nodes { state } }
        commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
      }
    }
  }
}";

const CHECKS: &str = "\
fragment checks on Commit {
  statusCheckRollup {
    state
    contexts(first: 100) {
      nodes {
        __typename
        ... on CheckRun { name status conclusion detailsUrl startedAt completedAt checkSuite { workflowRun { workflow { name } } } }
        ... on StatusContext { context state targetUrl }
      }
    }
  }
}";

/// 合起来的状态、以前的「提交状态」：`StatusState`。认不得的是 None
fn status(state: &Value) -> Option<Outcome> {
    Some(match state.as_str()? {
        "SUCCESS" => Outcome::Pass,
        "FAILURE" | "ERROR" => Outcome::Fail,
        "PENDING" | "EXPECTED" => Outcome::Running,
        _ => return None,
    })
}

/// 一项检查完了的：`CheckConclusionState`。没写的是没过
fn conclusion(state: &Value) -> Outcome {
    match state.as_str() {
        Some("SUCCESS" | "NEUTRAL") => Outcome::Pass,
        Some("SKIPPED" | "STALE") => Outcome::Skipped,
        _ => Outcome::Fail,
    }
}

/// 评审到哪了。仓库没有要求评审的，GitHub 不给结论，照各人的看。
fn review(one: &Value) -> Review {
    match one["reviewDecision"].as_str() {
        Some("APPROVED") => return Review::Approved,
        Some("CHANGES_REQUESTED") => return Review::Changes,
        Some("REVIEW_REQUIRED") => return Review::Waiting,
        Some(_) => return Review::None,
        None => {}
    }
    let given = |state: &str| {
        let all = one["latestOpinionatedReviews"]["nodes"].as_array();
        all.is_some_and(|all| all.iter().any(|one| one["state"] == state))
    };
    let asked = one["reviewRequests"]["totalCount"].as_u64().unwrap_or(0) > 0;
    match () {
        _ if given("CHANGES_REQUESTED") => Review::Changes,
        _ if asked => Review::Waiting,
        _ if given("APPROVED") => Review::Approved,
        _ => Review::None,
    }
}

fn request(one: &Value) -> Request {
    let branch = word(&one["headRefName"]);
    let other = one["headRepositoryOwner"]["login"]
        .as_str()
        .filter(|_| one["isCrossRepository"] == true);
    let last = &one["commits"]["nodes"][0]["commit"];
    Request {
        id: format!("#{}", one["number"]),
        title: word(&one["title"]),
        url: word(&one["url"]),
        state: match one["state"].as_str() {
            Some("MERGED") => State::Merged,
            Some("CLOSED") => State::Closed,
            _ => State::Open,
        },
        draft: one["isDraft"] == true,
        source: other.map_or(branch.clone(), |other| format!("{other}:{branch}")),
        target: word(&one["baseRefName"]),
        head: word(&one["headRefOid"]),
        // 账号已经删了的没有
        author: one["author"]["login"].as_str().unwrap_or("ghost").into(),
        updated: time(&one["updatedAt"]).unwrap_or(0),
        checks: status(&last["statusCheckRollup"]["state"]).unwrap_or_default(),
        review: review(one),
    }
}

fn time(at: &Value) -> Option<u64> {
    parse_time_ms(at.as_str()?)
}

fn check(one: &Value) -> Check {
    if one["__typename"] == "StatusContext" {
        return Check {
            name: word(&one["context"]),
            state: status(&one["state"]).unwrap_or(Outcome::Running),
            url: word(&one["targetUrl"]),
            ms: 0,
        };
    }
    let name = word(&one["name"]);
    let workflow = one["checkSuite"]["workflowRun"]["workflow"]["name"].as_str();
    let took = time(&one["completedAt"]).zip(time(&one["startedAt"]));
    Check {
        name: workflow.map_or(name.clone(), |workflow| format!("{workflow} / {name}")),
        state: match one["status"] == "COMPLETED" {
            true => conclusion(&one["conclusion"]),
            false => Outcome::Running,
        },
        url: word(&one["detailsUrl"]),
        ms: took.map_or(0, |(to, from)| to.saturating_sub(from)),
    }
}

/// `所有者/仓库` 拆开。
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// 没权限看哪一样时报的。
fn denied(err: &&Value) -> bool {
    err["type"] == "FORBIDDEN" || err["type"] == "INSUFFICIENT_SCOPES"
}

fn missing(path: &str) -> RpcError {
    RpcError::new(
        RpcError::MISSING,
        format!("仓库 {path} 不存在，或令牌没有访问权限"),
    )
    .en(format!(
        "Repository {path} does not exist, or the token has no access to it"
    ))
}

/// 仓库那一层；看不到的说清楚。仓库在、里面有几样没权限看的，有什么算什么。
fn repository(data: &mut Value, errors: &[Value], path: &str) -> Reply<Value> {
    match data["repository"].take() {
        Value::Null => {}
        found => return Ok(found),
    }
    Err(match errors.first().filter(denied) {
        Some(why) => refused(&word(&why["message"])),
        None => missing(path),
    })
}

impl Agent for Github {
    fn forge_requests(&self, ask: ForgeRequests) -> Reply<RequestsListed> {
        let github = self.client(&ask.values, &ask.repo.web)?;
        let (owner, name) = split(&ask.repo.path);
        let given = |text: &str| (!text.is_empty()).then(|| text.to_string());
        let variables = json!({
            "owner": owner,
            "name": name,
            "first": ask.limit,
            "after": given(&ask.page),
            "states": ask.state.map(|state| [state.id().to_uppercase()]),
            "branch": given(&ask.branch),
        });
        let (mut data, errors) = github.ask(REQUESTS, variables)?;
        let found = repository(&mut data, &errors, &ask.repo.path)?;
        let found = &found["pullRequests"];
        let next = &found["pageInfo"];
        Ok(RequestsListed {
            requests: (found["nodes"].as_array().into_iter().flatten())
                .filter(|one| !one.is_null())
                .map(request)
                .collect(),
            next: match next["hasNextPage"] == true {
                true => word(&next["endCursor"]),
                false => String::new(),
            },
        })
    }

    fn forge_checks(&self, ask: ForgeChecks) -> Reply<ChecksListed> {
        let github = self.client(&ask.values, &ask.repo.web)?;
        let parts: Vec<String> = (ask.commits.iter().enumerate())
            .map(|(at, id)| format!("c{at}: object(oid: {}) {{ ...checks }}", json!(id)))
            .collect();
        let query = format!(
            "query($owner: String!, $name: String!) {{\n  repository(owner: $owner, name: $name) {{\n{}\n  }}\n}}\n{CHECKS}",
            parts.join("\n")
        );
        let (owner, name) = split(&ask.repo.path);
        let (mut data, errors) = github.ask(&query, json!({ "owner": owner, "name": name }))?;
        let found = repository(&mut data, &errors, &ask.repo.path)?;
        let rollup = |at: usize| &found[format!("c{at}")]["statusCheckRollup"];
        // 看得到仓库，看不到检查：细粒度的令牌要另外勾
        if let Some(why) = errors.iter().find(denied)
            && (0..ask.commits.len()).all(|at| rollup(at).is_null())
        {
            return Err(refused(&word(&why["message"])));
        }
        let checks = ask.commits.into_iter().enumerate().map(|(at, id)| {
            let nodes = rollup(at)["contexts"]["nodes"].as_array();
            let items = nodes.into_iter().flatten().filter(|one| !one.is_null());
            let checks = Checks {
                state: status(&rollup(at)["state"]).unwrap_or_default(),
                items: items.map(check).collect(),
            };
            (id, checks)
        });
        Ok(ChecksListed {
            checks: checks.collect(),
        })
    }

    fn forge_test(&self, ask: ForgeTest) -> Reply<Tested> {
        let github = self.client(&ask.values, &ask.web)?;
        let (data, _) = github.ask("query { viewer { login } }", Value::Null)?;
        Ok(Tested {
            message: word(&data["viewer"]["login"]),
        })
    }

    fn forge_create(&self, ask: ForgeCreate) -> Reply<Request> {
        let github = self.client(&ask.values, &ask.repo.web)?;
        let (owner, name) = split(&ask.repo.path);
        let path = format!("/repos/{}/{}/pulls", component(owner), component(name));
        let body = json!({
            "title": ask.title,
            "head": ask.source,
            "base": ask.target,
            "body": ask.body,
            "draft": ask.draft,
        });
        let got = github.post(&github.rest.under(&path), &body)?;
        let made = got.body.unwrap_or_default();
        if got.status == 201 {
            if made["number"].is_null() {
                return Err(self.logins.odd(&github.rest.host(), got.status));
            }
            return Ok(Request {
                id: format!("#{}", made["number"]),
                title: word(&made["title"]),
                url: word(&made["html_url"]),
                state: State::Open,
                draft: made["draft"] == true,
                source: ask.source,
                target: ask.target,
                head: word(&made["head"]["sha"]),
                author: word(&made["user"]["login"]),
                updated: time(&made["updated_at"]).unwrap_or(0),
                ..Request::default()
            });
        }
        let each = made["errors"].as_array().into_iter().flatten();
        let each: Vec<&str> = each
            .filter_map(|one| {
                (one["message"].as_str())
                    .or(one["code"].as_str())
                    .or(one.as_str())
            })
            .collect();
        let why = match (each.join("; "), made["message"].as_str()) {
            (why, _) if !why.is_empty() => why,
            (_, Some(why)) if !why.is_empty() => why.to_string(),
            _ => format!("HTTP {}", got.status),
        };
        Err(match got.status {
            _ if why.to_lowercase().contains("pull request already exists") => {
                RpcError::new(RpcError::EXISTS, "已有打开的拉取请求")
                    .en("A pull request is already open")
            }
            403 => refused(&why),
            404 => missing(&ask.repo.path),
            _ => RpcError::other(format!("创建失败：{why}")).en(format!("Cannot create it: {why}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::{Bin, Server, say};
    use fr_plugin::proto::ForgeRepo;
    use std::io::{BufRead, Write};

    fn sha(of: char) -> String {
        of.to_string().repeat(40)
    }

    fn plain(more: Value) -> Value {
        let mut one = json!({
            "number": 1, "title": "x", "url": "u", "state": "OPEN", "isDraft": false,
            "updatedAt": "2026-12-20T00:00:00Z", "headRefName": "x", "headRefOid": sha('a'), "baseRefName": "main",
            "isCrossRepository": false, "reviewDecision": null, "author": null,
            "headRepositoryOwner": { "login": "team" }, "reviewRequests": { "totalCount": 0 },
            "latestOpinionatedReviews": { "nodes": [] },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": null } }] },
        });
        for (key, value) in more.as_object().unwrap() {
            one[key] = value.clone();
        }
        one
    }

    fn rolled(state: &str) -> Value {
        json!({ "nodes": [{ "commit": { "statusCheckRollup": { "state": state } } }] })
    }

    fn list(nodes: Value, more: Option<&str>) -> crate::stand::Said {
        let info = json!({ "hasNextPage": more.is_some(), "endCursor": more.unwrap_or("Y3Vy") });
        let pulls = json!({ "pageInfo": info, "nodes": nodes });
        say(
            200,
            json!({ "data": { "repository": { "pullRequests": pulls } } }),
        )
    }

    fn values(token: &str) -> Values {
        match token {
            "" => Values::new(),
            token => [("token".to_string(), json!(token))].into(),
        }
    }

    fn repo(server: &Server) -> ForgeRepo {
        ForgeRepo {
            web: format!("{}/team/app", server.web()),
            path: "team/app".into(),
            url: format!("{}/team/app.git", server.web()),
        }
    }

    fn requests(server: &Server) -> ForgeRequests {
        ForgeRequests {
            values: values("ghp_abc"),
            repo: repo(server),
            limit: 20,
            ..ForgeRequests::default()
        }
    }

    fn checks(server: &Server, commits: &[String]) -> ForgeChecks {
        ForgeChecks {
            values: values("ghp_abc"),
            repo: repo(server),
            commits: commits.to_vec(),
            ..ForgeChecks::default()
        }
    }

    fn test(server: &Server, token: &str) -> ForgeTest {
        ForgeTest {
            values: values(token),
            host: server.host(),
            web: server.web(),
            ..ForgeTest::default()
        }
    }

    #[test]
    fn 一次取齐_检查_评审_草稿_别的仓库来的_翻页原样带回去() {
        let server = Server::new(|_| {
            let given = |states: &[&str]| {
                let nodes: Vec<Value> = states
                    .iter()
                    .map(|state| json!({ "state": state }))
                    .collect();
                json!({ "nodes": nodes })
            };
            list(
                json!([
                    plain(
                        json!({ "number": 12, "title": "登录改版", "isDraft": true, "reviewDecision": "REVIEW_REQUIRED", "author": { "login": "dev-a" }, "commits": rolled("FAILURE") })
                    ),
                    plain(
                        json!({ "number": 11, "state": "MERGED", "isCrossRepository": true, "headRepositoryOwner": { "login": "dev-b" }, "latestOpinionatedReviews": given(&["APPROVED"]), "commits": rolled("EXPECTED") })
                    ),
                    plain(
                        json!({ "number": 10, "state": "CLOSED", "latestOpinionatedReviews": given(&["APPROVED", "CHANGES_REQUESTED"]) })
                    ),
                    plain(json!({ "number": 9, "reviewRequests": { "totalCount": 1 } })),
                ]),
                Some("Y3Vyc29y"),
            )
        });
        let github = Github::new();
        let ask = ForgeRequests {
            state: Some(State::Open),
            branch: "feat/login".into(),
            page: "MTA=".into(),
            ..requests(&server)
        };
        let listed = github.forge_requests(ask).unwrap();
        assert_eq!(listed.next, "Y3Vyc29y");
        let wanted = Request {
            id: "#12".into(),
            title: "登录改版".into(),
            url: "u".into(),
            state: State::Open,
            draft: true,
            source: "x".into(),
            target: "main".into(),
            head: sha('a'),
            author: "dev-a".into(),
            updated: 1_797_724_800_000,
            checks: Outcome::Fail,
            review: Review::Waiting,
        };
        assert_eq!(listed.requests[0], wanted);
        let rest: Vec<_> = (listed.requests[1..].iter())
            .map(|one| {
                (
                    one.state,
                    one.source.as_str(),
                    one.author.as_str(),
                    one.checks,
                    one.review,
                )
            })
            .collect();
        assert_eq!(
            rest,
            [
                (
                    State::Merged,
                    "dev-b:x",
                    "ghost",
                    Outcome::Running,
                    Review::Approved
                ),
                (State::Closed, "x", "ghost", Outcome::None, Review::Changes),
                (State::Open, "x", "ghost", Outcome::None, Review::Waiting),
            ]
        );
        // 四条拉取请求，只问了一次
        let got = server.take();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].url, "/api/graphql");
        assert_eq!(got[0].token.as_deref(), Some("Bearer ghp_abc"));
        let wanted = json!({ "owner": "team", "name": "app", "first": 20, "after": "MTA=", "states": ["OPEN"], "branch": "feat/login" });
        assert_eq!(got[0].body["variables"], wanted);
        github.forge_requests(requests(&server)).unwrap();
        let wanted = json!({ "owner": "team", "name": "app", "first": 20, "after": null, "states": null, "branch": null });
        assert_eq!(server.take()[0].body["variables"], wanted);
    }

    #[test]
    fn 几个提交的检查一次问完_两种检查_没有检查的_平台上没有的提交() {
        let run = |more: Value| {
            let mut one = json!({
                "__typename": "CheckRun", "name": "build", "status": "COMPLETED", "conclusion": "SUCCESS",
                "detailsUrl": "https://ci.example.com/1", "startedAt": "2026-12-20T00:00:00Z",
                "completedAt": "2026-12-20T00:01:30Z",
                "checkSuite": { "workflowRun": { "workflow": { "name": "CI" } } },
            });
            for (key, value) in more.as_object().unwrap() {
                one[key] = value.clone();
            }
            one
        };
        let nodes = json!([
            run(json!({})),
            run(json!({ "name": "lint", "conclusion": "SKIPPED", "checkSuite": { "workflowRun": null } })),
            run(json!({ "name": "test", "conclusion": "TIMED_OUT", "completedAt": null })),
            run(json!({ "name": "deploy", "status": "QUEUED", "conclusion": null, "startedAt": null, "completedAt": null })),
            null,
            { "__typename": "StatusContext", "context": "ci/old", "state": "ERROR", "targetUrl": null },
        ]);
        let server = Server::new(move |_| {
            let rollup = json!({ "state": "PENDING", "contexts": { "nodes": nodes } });
            let found = json!({ "c0": { "statusCheckRollup": rollup }, "c1": { "statusCheckRollup": null }, "c2": null });
            say(200, json!({ "data": { "repository": found } }))
        });
        let commits = [sha('a'), sha('b'), sha('c')];
        let listed = Github::new()
            .forge_checks(checks(&server, &commits))
            .unwrap();
        let got = server.take();
        assert_eq!(got.len(), 1);
        let query = got[0].body["query"].as_str().unwrap();
        assert!(query.contains(&format!(
            "c2: object(oid: \"{}\") {{ ...checks }}",
            sha('c')
        )));
        let ci = "https://ci.example.com/1";
        let first = &listed.checks[&sha('a')];
        assert_eq!(first.state, Outcome::Running);
        let items: Vec<_> = (first.items.iter())
            .map(|one| (one.name.as_str(), one.state, one.url.as_str(), one.ms))
            .collect();
        assert_eq!(
            items,
            [
                ("CI / build", Outcome::Pass, ci, 90_000),
                ("lint", Outcome::Skipped, ci, 90_000),
                ("CI / test", Outcome::Fail, ci, 0),
                ("CI / deploy", Outcome::Running, ci, 0),
                ("ci/old", Outcome::Fail, "", 0),
            ]
        );
        for id in &commits[1..] {
            assert_eq!(listed.checks[id], Checks::default());
        }
    }

    #[test]
    fn 登录的是谁_没令牌_过期_权限不够_限流_不是_github_的各说各的() {
        let server =
            Server::new(|_| say(200, json!({ "data": { "viewer": { "login": "dev-a" } } })));
        let github = Github::new();
        let who = github.forge_test(test(&server, "ghp_abc")).unwrap();
        assert_eq!(who.message, "dev-a");
        server.take();
        let err = github.forge_test(test(&server, "")).unwrap_err();
        assert_eq!(err.code, RpcError::LOGIN);
        assert!(err.message.starts_with("未设置令牌"), "{err}");
        // 不匿名去问
        assert!(server.take().is_empty());

        let says = |status, body: Value| {
            server.always(say(status, body));
            let err = github.forge_requests(requests(&server)).unwrap_err();
            assert!(!format!("{err:?}").contains("ghp_"));
            err
        };
        let err = says(401, json!({ "message": "Bad credentials" }));
        assert_eq!(
            (err.code, err.message.as_str()),
            (RpcError::LOGIN, "令牌无效或已过期")
        );
        let gone = |errors: Value| json!({ "data": { "repository": null }, "errors": errors });
        let err = says(
            200,
            gone(json!([{ "type": "NOT_FOUND", "message": "Could not resolve" }])),
        );
        assert_eq!(err.code, RpcError::MISSING);
        let saml = "Resource protected by organization SAML enforcement";
        let err = says(200, gone(json!([{ "type": "FORBIDDEN", "message": saml }])));
        assert_eq!(err.code, RpcError::DENIED);
        assert_eq!(err.message, format!("令牌的权限不足：{saml}"));
        let err = says(
            200,
            json!({ "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }] }),
        );
        assert_eq!(
            (err.code, &err.data["retry_ms"]),
            (RpcError::BUSY, &json!(60_000))
        );
        assert!(err.data["en"].is_string());
        // 限流只写在内容里的
        let err = says(
            403,
            json!({ "message": "You have exceeded a secondary rate limit" }),
        );
        assert_eq!(err.code, RpcError::BUSY);
        let err = says(403, json!({ "message": "Must have push access" }));
        assert_eq!(err.message, "令牌的权限不足：Must have push access");
        let err = says(
            200,
            json!({ "errors": [{ "message": "Something went wrong" }] }),
        );
        assert_eq!(err.message, "请求失败：Something went wrong");

        let hidden = json!([{ "type": "FORBIDDEN", "message": "Resource not accessible by personal access token" }]);
        let seen = json!({ "c0": { "statusCheckRollup": null } });
        server.always(say(
            200,
            json!({ "data": { "repository": seen }, "errors": hidden }),
        ));
        let err = github
            .forge_checks(checks(&server, &[sha('a')]))
            .unwrap_err();
        assert_eq!(err.code, RpcError::DENIED);

        let raw = |status, body: &str, headers: &[(&'static str, String)]| {
            server.always((status, body.into(), headers.to_vec()));
            github.forge_requests(requests(&server)).unwrap_err()
        };
        let spent = r#"{ "errors": [{ "type": "RATE_LIMITED" }] }"#;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let reset = (now.unwrap().as_secs() + 1800).to_string();
        let left = [
            ("X-RateLimit-Remaining", "0".into()),
            ("X-RateLimit-Reset", reset),
        ];
        let wait = raw(200, spent, &left).data["retry_ms"].as_u64().unwrap();
        assert!(wait > 1_790_000 && wait <= 1_801_000, "{wait}");
        let err = raw(
            429,
            r#"{ "message": "slow down" }"#,
            &[("Retry-After", "30".into())],
        );
        assert_eq!(
            (err.code, &err.data["retry_ms"]),
            (RpcError::BUSY, &json!(30_000))
        );
        let err = raw(200, "<html>请登录</html>", &[]);
        assert!(
            err.message.contains("不是 GitHub 接口的格式（HTTP 200）"),
            "{err}"
        );
        assert!(raw(502, "<html>", &[]).message.contains("HTTP 502"));
        assert!(raw(200, "null", &[]).message.contains("HTTP 200"));
        let err = raw(
            302,
            "",
            &[("Location", "https://sso.example.com/login".into())],
        );
        assert!(
            err.message.contains("跳转到 https://sso.example.com"),
            "{err}"
        );
        let err = github.forge_test(test(&server, "口令")).unwrap_err();
        assert!(err.message.starts_with("令牌无效"), "{err}");
    }

    fn create(server: &Server) -> ForgeCreate {
        ForgeCreate {
            values: values("ghp_abc"),
            repo: repo(server),
            source: "feat/login".into(),
            target: "main".into(),
            title: "登录改版".into(),
            body: "说明".into(),
            draft: true,
            ..ForgeCreate::default()
        }
    }

    #[test]
    fn 创建_草稿_已经有了_没有新提交_权限不够() {
        let page = "https://git.example.com/team/app/pull/13";
        let made = json!({ "number": 13, "title": "登录改版", "html_url": page, "draft": true, "head": { "sha": sha('a') }, "user": { "login": "dev-a" }, "updated_at": "2026-12-20T00:00:00Z" });
        let server = Server::new(move |_| say(201, made.clone()));
        let github = Github::new();
        let one = github.forge_create(create(&server)).unwrap();
        assert_eq!(
            (one.id.as_str(), one.url.as_str(), one.draft),
            ("#13", page, true)
        );
        assert_eq!(
            (one.head, one.source, one.updated),
            (sha('a'), "feat/login".into(), 1_797_724_800_000)
        );
        let got = server.take().remove(0);
        assert_eq!(
            (got.method.as_str(), got.url.as_str()),
            ("POST", "/api/v3/repos/team/app/pulls")
        );
        let wanted = json!({ "title": "登录改版", "head": "feat/login", "base": "main", "body": "说明", "draft": true });
        assert_eq!(got.body, wanted);
        let fails = |status, body: Value| {
            server.always(say(status, body));
            github.forge_create(create(&server)).unwrap_err()
        };
        let err = fails(
            422,
            json!({ "message": "Validation Failed", "errors": [{ "resource": "PullRequest", "code": "custom", "message": "A pull request already exists for team:feat/login." }] }),
        );
        assert_eq!(err.code, RpcError::EXISTS);
        let err = fails(
            422,
            json!({ "message": "Validation Failed", "errors": [{ "message": "No commits between main and feat/login" }, { "code": "invalid" }, "odd"] }),
        );
        assert_eq!(
            err.message,
            "创建失败：No commits between main and feat/login; invalid; odd"
        );
        let err = fails(
            403,
            json!({ "message": "Resource not accessible by personal access token" }),
        );
        assert_eq!(err.code, RpcError::DENIED);
        let err = fails(404, json!({ "message": "Not Found" }));
        assert_eq!(
            (err.code, err.message.as_str()),
            (
                RpcError::MISSING,
                "仓库 team/app 不存在，或令牌没有访问权限"
            )
        );
        assert_eq!(fails(500, json!({})).message, "创建失败：HTTP 500");
    }

    #[test]
    fn 改过名的仓库跟着跳转_还是_post_内容和令牌都带着() {
        let server = Server::new(|got| match got.url.contains("/old/") {
            true => (
                307,
                "{}".into(),
                vec![("Location", "/api/v3/repositories/7/pulls".into())],
            ),
            false => say(
                201,
                json!({ "number": 1, "title": "x", "html_url": "u", "updated_at": "2026-12-20T00:00:00Z" }),
            ),
        });
        let mut ask = create(&server);
        ask.repo.path = "old/app".into();
        assert_eq!(Github::new().forge_create(ask).unwrap().id, "#1");
        let got = server.take();
        let urls: Vec<_> = got.iter().map(|one| one.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "/api/v3/repos/old/app/pulls",
                "/api/v3/repositories/7/pulls"
            ]
        );
        for one in got {
            assert_eq!(
                (one.method.as_str(), &one.body["head"]),
                ("POST", &json!("feat/login"))
            );
            assert_eq!(one.token.as_deref(), Some("Bearer ghp_abc"));
        }
    }

    #[test]
    fn 没填令牌的用_github_cli_的登录_记五分钟_不认了重新取() {
        // 一次一个：取了几次看得出来
        let bin = Bin::new(
            "gh",
            "@echo off\r\necho x>>\"%~dp0count\"\r\necho gho_%~4\r\n",
            // `PATH` 里只有这个目录：不用别的命令
            "echo x >> \"${0%/*}/count\"; echo \"gho_$4\"",
        );
        let server =
            Server::new(|_| say(200, json!({ "data": { "viewer": { "login": "dev-a" } } })));
        let github = Github {
            http: Http::default(),
            logins: logins().at(bin.path()),
        };
        let count = || {
            std::fs::read_to_string(bin.0.join("count"))
                .unwrap()
                .lines()
                .count()
        };
        for _ in 0..2 {
            let who = github.forge_test(test(&server, "")).unwrap();
            assert_eq!(who.message, "dev-a");
        }
        let token = format!("Bearer gho_{}", server.host());
        assert!(
            server
                .take()
                .iter()
                .all(|got| got.token.as_deref() == Some(&token))
        );
        assert_eq!(count(), 1);
        server.always(say(401, json!({})));
        assert_eq!(
            github.forge_test(test(&server, "")).unwrap_err().message,
            "令牌无效或已过期"
        );
        assert!(github.forge_test(test(&server, "")).is_err());
        assert_eq!(count(), 2);
        // 没登录的退出码不是 0
        let bin = Bin::new(
            "gh",
            "@echo no oauth token 1>&2\r\n@exit /b 1\r\n",
            "echo no >&2; exit 1",
        );
        let github = Github {
            http: Http::default(),
            logins: logins().at(bin.path()),
        };
        server.take();
        let err = github.forge_test(test(&server, "")).unwrap_err();
        assert_eq!(err.message, "未设置令牌，此主机上的 GitHub CLI 也未登录");
        assert!(server.take().is_empty());
    }

    #[test]
    fn 取消了马上停手() {
        // 收下以后一直不答
        let (heard, asked) = std::sync::mpsc::channel();
        let server = Server::new(move |_| {
            let _ = heard.send(());
            std::thread::sleep(std::time::Duration::from_secs(20));
            say(200, json!({}))
        });
        let ask = json!({ "id": 7, "method": "forge.test", "params": test(&server, "ghp_abc") });
        let (read, mut write) = std::io::pipe().unwrap();
        let (said, out) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            fr_plugin::serve::serve_on(Github::new(), std::io::BufReader::new(read), out)
        });
        let started = std::time::Instant::now();
        writeln!(write, "{ask}").unwrap();
        asked.recv().unwrap();
        let cancel = json!({ "method": "cancel", "params": { "id": 7 } });
        writeln!(write, "{cancel}").unwrap();
        let mut line = String::new();
        std::io::BufReader::new(said).read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["error"]["code"], RpcError::CANCELLED, "{line}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn 接口在哪() {
        let at = |web: &str, api: &str| {
            let (rest, graphql) = apis(api, &Url::parse(web).unwrap()).unwrap();
            [rest.to_string(), graphql.to_string()]
        };
        let hub = ["https://api.github.com", "https://api.github.com/graphql"];
        assert_eq!(at("https://github.com/team/app", ""), hub);
        assert_eq!(
            at("https://github.com/team/app", "https://api.github.com/"),
            hub
        );
        // 只填了站点的，当没填
        assert_eq!(at("https://github.com/team/app", "https://github.com"), hub);
        let corp = [
            "https://api.corp.ghe.com",
            "https://api.corp.ghe.com/graphql",
        ];
        assert_eq!(at("https://corp.ghe.com/team/app", ""), corp);
        // 远程、接口地址写成 http 的，令牌也不明文发出去
        assert_eq!(at("http://github.com/team/app", ""), hub);
        assert_eq!(
            at("http://github.com/team/app", "http://api.github.com"),
            hub
        );
        assert_eq!(
            at(
                "http://github.com/team/app",
                "http://api.github.com:443/graphql"
            ),
            hub
        );
        assert_eq!(
            at("http://git.example.com/a/b", "http://api.github.com"),
            hub
        );
        assert_eq!(at("http://corp.ghe.com/team/app", ""), corp);
        assert_eq!(
            at("http://corp.ghe.com/a/b", "http://api.corp.ghe.com"),
            corp
        );
        for web in ["http://github.com.example.com", "http://mygithub.com"] {
            assert_eq!(at(&format!("{web}/a/b"), "")[0], format!("{web}/api/v3"));
        }
        let own = [
            "https://git.example.com/api/v3",
            "https://git.example.com/api/graphql",
        ];
        for api in [
            "",
            "https://git.example.com",
            "https://git.example.com/api/v3/",
            "https://git.example.com/api/graphql",
        ] {
            assert_eq!(at("https://git.example.com/team/app", api), own, "{api}");
        }
        let web = Url::parse("https://git.example.com/a/b").unwrap();
        assert!(
            apis("git.example.com", &web)
                .unwrap_err()
                .message
                .contains("接口地址无效")
        );
        let err = apis("https://me:pw@git.example.com", &web).unwrap_err();
        assert!(err.message.contains("不能带账号和密码"), "{err}");
    }
}
