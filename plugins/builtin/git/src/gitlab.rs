//! 托管平台 GitLab（gitlab.com、自己搭的）：合并请求、检查（流水线的作业）。读用 GraphQL，一次把流水线、评审一起
//! 取齐（<https://docs.gitlab.com/api/graphql/reference/>）；创建、登录的是谁用 REST
//! （<https://docs.gitlab.com/api/merge_requests/>）。公开的项目不登录也能读。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fr_core::forge::{Check, Checks, Outcome, Request, Review, State};
use fr_core::form::Values;
use fr_core::quota::parse_time_ms;
use fr_plugin::proto::{
    ChecksListed, ForgeChecks, ForgeCreate, ForgeRequests, ForgeTest, RequestsListed, Tested,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Reply, Stop};
use serde_json::{Value, json};

use crate::http::{Answer, Ask, Http, address, authorization};
use crate::login::{Logins, expired, filled, refused};
use crate::url::{Url, component};
use crate::{site, word};

/// 一次问几个提交：GitLab 给每次问的算复杂度，不登录的最多 200 分，一个提交连它的合并请求约 40 分
const TOGETHER: usize = 4;
/// 记着多少个合并请求的最新提交
const HEADS: usize = 2000;

pub struct Gitlab {
    http: Http,
    logins: Logins,
    /// `项目 提交` → 合并请求的编号，写成 JSON。合并结果流水线跑在临时的提交上，照提交找不到，要从合并请求找
    heads: Mutex<HashMap<String, String>>,
}

impl Gitlab {
    pub fn new() -> Arc<Gitlab> {
        Arc::new(Gitlab {
            http: Http::default(),
            logins: Logins::new("GitLab", "glab", &["config", "get", "token", "--host"]),
            heads: Mutex::default(),
        })
    }

    /// 填的 `values` → 怎么问。
    fn client(&self, values: &Values, web: &str) -> Reply<Client<'_>> {
        let web = site(web)?;
        let root = root(filled(values, "api"), &web)?;
        let host = web.host();
        let token = match filled(values, "token") {
            "" => self.logins.get(&host)?.unwrap_or_default(),
            mine => mine.to_string(),
        };
        Ok(Client {
            lab: self,
            auth: authorization(&token)?,
            host,
            web,
            root,
        })
    }
}

/// 装在哪：没填的照网页的主机名，装在子目录里的带着那一段。gitlab.com 一律 https，令牌不明文发出去。
fn root(api: &str, web: &Url) -> Reply<Url> {
    if api.is_empty() {
        return Ok(secured(web.root()));
    }
    let mut root = address(api)?;
    for tail in ["/api", "/api/v4", "/api/graphql"] {
        if let Some(base) = root.path.strip_suffix(tail) {
            root.path = base.to_string();
            break;
        }
    }
    Ok(secured(root))
}

fn secured(root: Url) -> Url {
    match root.name == "gitlab.com" {
        true => root.secured(),
        false => root,
    }
}

struct Client<'a> {
    lab: &'a Gitlab,
    /// 网页的主机名：照它记着登录
    host: String,
    web: Url,
    /// 没登录的是 None
    auth: Option<String>,
    root: Url,
}

impl Client<'_> {
    /// 项目的路径：装在子目录里的，网址里多一段。
    fn path<'p>(&self, path: &'p str) -> &'p str {
        let base = self.root.path.trim_start_matches('/');
        let under = path
            .strip_prefix(base)
            .and_then(|path| path.strip_prefix('/'));
        under.filter(|_| !base.is_empty()).unwrap_or(path)
    }

    fn call(&self, url: &Url, body: Option<&Value>) -> Reply<Answer> {
        let auth = self.auth.as_deref();
        let got = self.lab.http.call(url, Ask { auth, body })?;
        if got.status == 401 {
            self.lab.logins.forget(&self.host);
            return Err(match auth {
                Some(_) => expired(),
                None => self.lab.logins.unset(),
            });
        }
        match got.body.as_ref().is_some_and(Value::is_object) {
            true => Ok(got),
            false => Err(self.lab.logins.odd(&url.host(), got.status)),
        }
    }

    /// 问 REST，回状态码和内容。
    fn rest(&self, path: &str, body: Option<&Value>) -> Reply<(u16, Value)> {
        let got = self.call(&self.root.under("/api/v4").under(path), body)?;
        Ok((got.status, got.body.unwrap_or_default()))
    }

    /// 问 GraphQL 项目 `path` 的几样，回项目那一层。
    fn project(&self, query: &str, variables: Value, path: &str) -> Reply<Value> {
        let url = self.root.under("/api/graphql");
        let got = self.call(
            &url,
            Some(&json!({ "query": query, "variables": variables })),
        )?;
        let mut body = got.body.unwrap_or_default();
        let errors: Vec<&str> = (body["errors"].as_array().into_iter().flatten())
            .filter_map(|one| one["message"].as_str())
            .collect();
        let none = body["errors"].as_array().is_none_or(Vec::is_empty);
        if none && body["data"].is_object() {
            return match body["data"]["project"].take() {
                Value::Null => Err(self.unseen(path)),
                project => Ok(project),
            };
        }
        let why = match (errors.join("; "), body["message"].as_str()) {
            (why, _) if !why.is_empty() => why,
            (_, Some(why)) if !why.is_empty() => why.to_string(),
            _ => format!("HTTP {}", got.status),
        };
        Err(match got.status {
            403 => refused(&why),
            _ => {
                RpcError::other(format!("请求失败：{why}")).en(format!("The request failed: {why}"))
            }
        })
    }

    /// 看不到项目：没登录的请他填令牌。只是这个项目的事，公开的照样能读。
    fn unseen(&self, path: &str) -> RpcError {
        match self.auth {
            Some(_) => RpcError::new(
                RpcError::MISSING,
                format!("项目 {path} 不存在，或令牌没有访问权限"),
            )
            .en(format!(
                "Project {path} does not exist, or the token has no access to it"
            )),
            None => RpcError::new(
                RpcError::DENIED,
                format!(
                    "项目 {path} 不存在，或需要登录：未设置令牌，此主机上的 GitLab CLI 也未登录"
                ),
            )
            .en(format!(
                "Project {path} does not exist or requires sign-in: no token set, and GitLab CLI on this host is not signed in"
            )),
        }
    }

    /// 几个提交的检查，问一次。
    fn some(&self, path: &str, commits: &[String]) -> Reply<Vec<(String, Checks)>> {
        let asks: Vec<String> = {
            let heads = self.lab.heads();
            (commits.iter().enumerate())
                .map(|(at, id)| {
                    let mine = match heads.get(&format!("{path} {id}")) {
                        Some(iid) => {
                            format!("m{at}: mergeRequest(iid: {iid}) {{ headPipeline {PIPELINE} }}")
                        }
                        None => String::new(),
                    };
                    let id = json!(id);
                    format!("c{at}: pipelines(sha: {id}, first: 1) {{ nodes {PIPELINE} }} {mine}")
                })
                .collect()
        };
        let query = format!(
            "query($path: ID!) {{\n  project(fullPath: $path) {{\n{}\n  }}\n}}",
            asks.join("\n")
        );
        let project = self.project(&query, json!({ "path": path }), path)?;
        let checks = commits.iter().enumerate().map(|(at, id)| {
            let pipeline = match &project[format!("m{at}")]["headPipeline"] {
                Value::Null => &project[format!("c{at}")]["nodes"][0],
                pipeline => pipeline,
            };
            let jobs = pipeline["jobs"]["nodes"].as_array().into_iter().flatten();
            let checks = Checks {
                state: status(&pipeline["status"]),
                items: jobs
                    .filter(|job| !job.is_null())
                    .map(|job| self.check(job))
                    .collect(),
            };
            (id.clone(), checks)
        });
        Ok(checks.collect())
    }

    fn check(&self, job: &Value) -> Check {
        let page = job["webPath"].as_str().and_then(|path| self.web.join(path));
        Check {
            name: word(&job["name"]),
            state: status(&job["status"]),
            url: page.map_or(String::new(), |page| page.to_string()),
            ms: (job["duration"].as_f64().unwrap_or(0.0).max(0.0) * 1000.0) as u64,
        }
    }
}

impl Gitlab {
    fn heads(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.heads.lock().unwrap_or_else(|e| e.into_inner())
    }
}

const REQUESTS: &str = "\
query($path: ID!, $first: Int!, $after: String, $state: MergeRequestState, $branches: [String!]) {
  project(fullPath: $path) {
    mergeRequests(first: $first, after: $after, state: $state, sourceBranches: $branches) {
      pageInfo { hasNextPage endCursor }
      nodes {
        iid title webUrl state draft updatedAt sourceBranch targetBranch diffHeadSha approved
        author { username }
        sourceProject { fullPath }
        headPipeline { status }
        approvedBy(first: 1) { nodes { username } }
        reviewers(first: 5) { nodes { mergeRequestInteraction { reviewState } } }
      }
    }
  }
}";

const PIPELINE: &str =
    "{ status jobs(first: 100, retried: false) { nodes { name status webPath duration } } }";

/// 流水线、作业的状态：`PipelineStatusEnum`、`CiJobStatus`。认不得的是还没完
fn status(status: &Value) -> Outcome {
    match status.as_str() {
        None | Some("") => Outcome::None,
        Some("SUCCESS") => Outcome::Pass,
        Some("FAILED" | "CANCELED") => Outcome::Fail,
        Some("SKIPPED" | "MANUAL") => Outcome::Skipped,
        Some(_) => Outcome::Running,
    }
}

/// 评审到哪了。`approved` 在不要求批准的项目里一直是真的，要有人批准过才算；没指定评审人、也没人批准的不算在
/// 等。
fn review(one: &Value) -> Review {
    let some = |value: &Value| value["nodes"].as_array().is_some_and(|all| !all.is_empty());
    let reviewers = one["reviewers"]["nodes"].as_array();
    let changes = reviewers
        .into_iter()
        .flatten()
        .any(|one| one["mergeRequestInteraction"]["reviewState"] == "REQUESTED_CHANGES");
    let given = some(&one["approvedBy"]);
    match () {
        _ if changes => Review::Changes,
        _ if given && one["approved"] == true => Review::Approved,
        _ if given || some(&one["reviewers"]) => Review::Waiting,
        _ => Review::None,
    }
}

fn request(one: &Value, path: &str) -> Request {
    let branch = word(&one["sourceBranch"]);
    let from = one["sourceProject"]["fullPath"]
        .as_str()
        .filter(|from| from.to_lowercase() != path.to_lowercase());
    Request {
        id: format!("!{}", word(&one["iid"])),
        title: word(&one["title"]),
        url: word(&one["webUrl"]),
        state: match one["state"].as_str() {
            Some("merged") => State::Merged,
            Some("closed") => State::Closed,
            // `opened`、`locked`
            _ => State::Open,
        },
        draft: one["draft"] == true,
        source: from.map_or(branch.clone(), |from| format!("{from}:{branch}")),
        target: word(&one["targetBranch"]),
        head: word(&one["diffHeadSha"]),
        author: one["author"]["username"].as_str().unwrap_or("ghost").into(),
        updated: time(&one["updatedAt"]),
        checks: status(&one["headPipeline"]["status"]),
        review: review(one),
    }
}

fn time(at: &Value) -> u64 {
    at.as_str().and_then(parse_time_ms).unwrap_or(0)
}

/// REST 报错的样子有好几种：一句、几句、按字段分的。
fn why(body: &Value, status: u16) -> String {
    let said = ["message", "error_description", "error"];
    let said = said
        .iter()
        .map(|key| &body[*key])
        .find(|one| !one.is_null());
    let each = |all: &[Value], between: &str| {
        let all: Vec<String> = all.iter().map(word).collect();
        all.join(between)
    };
    match said {
        None => format!("HTTP {status}"),
        Some(Value::Array(all)) => each(all, "; "),
        Some(Value::Object(fields)) => {
            let fields = fields.iter().map(|(field, says)| match says {
                Value::Array(all) => format!("{field} {}", each(all, ", ")),
                one => format!("{field} {}", word(one)),
            });
            fields.collect::<Vec<_>>().join("; ")
        }
        Some(one) => word(one),
    }
}

impl Agent for Gitlab {
    fn forge_requests(&self, ask: ForgeRequests) -> Reply<RequestsListed> {
        let gitlab = self.client(&ask.values, &ask.repo.web)?;
        let path = gitlab.path(&ask.repo.path);
        let variables = json!({
            "path": path,
            "first": ask.limit,
            "after": (!ask.page.is_empty()).then_some(&ask.page),
            "state": match ask.state {
                Some(State::Open) => "opened",
                Some(State::Merged) => "merged",
                Some(State::Closed) => "closed",
                None => "all",
            },
            "branches": (!ask.branch.is_empty()).then_some([&ask.branch]),
        });
        let project = gitlab.project(REQUESTS, variables, path)?;
        let found = &project["mergeRequests"];
        let nodes: Vec<&Value> = (found["nodes"].as_array().into_iter().flatten())
            .filter(|one| !one.is_null())
            .collect();
        {
            let mut heads = self.heads();
            if heads.len() > HEADS {
                heads.clear();
            }
            for one in &nodes {
                if let Some(head) = one["diffHeadSha"].as_str() {
                    heads.insert(format!("{path} {head}"), one["iid"].to_string());
                }
            }
        }
        Ok(RequestsListed {
            requests: nodes.into_iter().map(|one| request(one, path)).collect(),
            next: match found["pageInfo"]["hasNextPage"] == true {
                true => word(&found["pageInfo"]["endCursor"]),
                false => String::new(),
            },
        })
    }

    fn forge_checks(&self, ask: ForgeChecks) -> Reply<ChecksListed> {
        let gitlab = &self.client(&ask.values, &ask.repo.web)?;
        let path = gitlab.path(&ask.repo.path);
        let all = std::thread::scope(|scope| {
            let asked: Vec<_> = (ask.commits.chunks(TOGETHER))
                .map(|part| {
                    let stop = Stop::here();
                    scope.spawn(move || {
                        stop.adopt();
                        gitlab.some(path, part)
                    })
                })
                .collect();
            let broken = |_| Err(RpcError::other("读取检查时出错").en("Cannot read the checks"));
            (asked.into_iter())
                .map(|one| one.join().unwrap_or_else(broken))
                .collect::<Reply<Vec<_>>>()
        })?;
        Ok(ChecksListed {
            checks: all.into_iter().flatten().collect(),
        })
    }

    fn forge_test(&self, ask: ForgeTest) -> Reply<Tested> {
        let gitlab = self.client(&ask.values, &ask.web)?;
        if gitlab.auth.is_none() {
            return Err(self.logins.unset());
        }
        let (status, body) = gitlab.rest("/user", None)?;
        match word(&body["username"]) {
            name if name.is_empty() => Err(refused(&why(&body, status))),
            message => Ok(Tested { message }),
        }
    }

    fn forge_create(&self, ask: ForgeCreate) -> Reply<Request> {
        let gitlab = self.client(&ask.values, &ask.repo.web)?;
        if gitlab.auth.is_none() {
            return Err(self.logins.unset());
        }
        let path = gitlab.path(&ask.repo.path);
        // 草稿写在标题里
        let marked = ask.title.to_lowercase().starts_with("draft:");
        let title = match ask.draft && !marked {
            true => format!("Draft: {}", ask.title),
            false => ask.title,
        };
        let body = json!({
            "source_branch": ask.source,
            "target_branch": ask.target,
            "title": title,
            "description": ask.body,
        });
        let url = format!("/projects/{}/merge_requests", component(path));
        let (status, made) = gitlab.rest(&url, Some(&body))?;
        if status == 201 {
            if made["iid"].is_null() {
                return Err(self.logins.odd(&gitlab.root.host(), status));
            }
            return Ok(Request {
                id: format!("!{}", word(&made["iid"])),
                title: word(&made["title"]),
                url: word(&made["web_url"]),
                state: State::Open,
                draft: made["draft"] == true,
                source: ask.source,
                target: ask.target,
                head: word(&made["sha"]),
                author: word(&made["author"]["username"]),
                updated: time(&made["updated_at"]),
                ..Request::default()
            });
        }
        let said = why(&made, status);
        Err(match status {
            409 => RpcError::new(RpcError::EXISTS, format!("已有打开的合并请求：{said}"))
                .en(format!("A merge request is already open: {said}")),
            403 => refused(&said),
            404 => gitlab.unseen(path),
            _ => {
                RpcError::other(format!("创建失败：{said}")).en(format!("Cannot create it: {said}"))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::{Server, say};
    use fr_plugin::proto::ForgeRepo;

    fn sha(of: char) -> String {
        of.to_string().repeat(40)
    }

    fn plain(more: Value) -> Value {
        let mut one = json!({
            "iid": "1", "title": "x", "webUrl": "u", "state": "opened", "draft": false,
            "updatedAt": "2026-12-20T00:00:00Z", "sourceBranch": "x", "targetBranch": "main",
            "diffHeadSha": sha('a'), "approved": true, "author": { "username": "dev-a" },
            "sourceProject": { "fullPath": "team/sub/app" }, "headPipeline": null,
            "approvedBy": { "nodes": [] }, "reviewers": { "nodes": [] },
        });
        for (key, value) in more.as_object().unwrap() {
            one[key] = value.clone();
        }
        one
    }

    fn list(nodes: Value, more: Option<&str>) -> crate::stand::Said {
        let info = json!({ "hasNextPage": more.is_some(), "endCursor": more.unwrap_or("x") });
        let found = json!({ "pageInfo": info, "nodes": nodes });
        say(
            200,
            json!({ "data": { "project": { "mergeRequests": found } } }),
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
            web: format!("{}/team/sub/app", server.web()),
            path: "team/sub/app".into(),
            url: format!("{}/team/sub/app.git", server.web()),
        }
    }

    fn requests(server: &Server, token: &str) -> ForgeRequests {
        ForgeRequests {
            values: values(token),
            repo: repo(server),
            limit: 20,
            ..ForgeRequests::default()
        }
    }

    fn checks(server: &Server, commits: &[String]) -> ForgeChecks {
        ForgeChecks {
            values: values("glpat-abc"),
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
    fn 一次取齐_流水线_评审_草稿_别的项目来的_翻页原样带回去() {
        let reviewer = |state: &str| json!({ "nodes": [{ "mergeRequestInteraction": { "reviewState": state } }] });
        let given = json!({ "nodes": [{ "username": "dev-c" }] });
        let server = Server::new(move |_| {
            list(
                json!([
                    plain(
                        json!({ "iid": "12", "title": "Draft: 登录改版", "draft": true, "headPipeline": { "status": "FAILED" }, "reviewers": reviewer("UNREVIEWED") })
                    ),
                    plain(
                        json!({ "iid": "11", "state": "merged", "sourceProject": { "fullPath": "dev-b/app" }, "headPipeline": { "status": "SUCCESS" }, "approvedBy": given, "reviewers": reviewer("APPROVED") })
                    ),
                    plain(
                        json!({ "iid": "10", "state": "locked", "headPipeline": { "status": "WAITING_FOR_RESOURCE" }, "approvedBy": given, "reviewers": reviewer("REQUESTED_CHANGES") })
                    ),
                    plain(
                        json!({ "iid": "9", "state": "closed", "sourceProject": null, "author": null, "approved": false, "diffHeadSha": null, "headPipeline": { "status": "MANUAL" } })
                    ),
                ]),
                Some("eyJpZCI6IjkifQ"),
            )
        });
        let gitlab = Gitlab::new();
        let ask = ForgeRequests {
            state: Some(State::Merged),
            branch: "feat/login".into(),
            page: "MTA=".into(),
            ..requests(&server, "glpat-abc")
        };
        let listed = gitlab.forge_requests(ask).unwrap();
        assert_eq!(listed.next, "eyJpZCI6IjkifQ");
        let wanted = Request {
            id: "!12".into(),
            title: "Draft: 登录改版".into(),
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
                    one.head.len(),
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
                    "dev-b/app:x",
                    40,
                    "dev-a",
                    Outcome::Pass,
                    Review::Approved
                ),
                (
                    State::Open,
                    "x",
                    40,
                    "dev-a",
                    Outcome::Running,
                    Review::Changes
                ),
                (
                    State::Closed,
                    "x",
                    0,
                    "ghost",
                    Outcome::Skipped,
                    Review::None
                ),
            ]
        );
        // 四个合并请求，只问了一次
        let got = server.take();
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].url.as_str(), got[0].token.as_deref()),
            ("/api/graphql", Some("Bearer glpat-abc"))
        );
        let wanted = json!({ "path": "team/sub/app", "first": 20, "after": "MTA=", "state": "merged", "branches": ["feat/login"] });
        assert_eq!(got[0].body["variables"], wanted);
        gitlab
            .forge_requests(requests(&server, "glpat-abc"))
            .unwrap();
        let wanted = json!({ "path": "team/sub/app", "first": 20, "after": null, "state": "all", "branches": null });
        assert_eq!(server.take()[0].body["variables"], wanted);
    }

    #[test]
    fn 检查_照提交找流水线_合并请求的从合并请求找_问的次数有数() {
        let pipeline = json!({ "status": "RUNNING", "jobs": { "nodes": [
            { "name": "build", "status": "SUCCESS", "webPath": "/team/sub/app/-/jobs/7", "duration": 61 },
            { "name": "deploy", "status": "MANUAL", "webPath": null, "duration": null },
            { "name": "test", "status": "PENDING", "webPath": "/j/8", "duration": null },
        ] } });
        let server = Server::new(move |got| {
            let query = got.body["query"].as_str().unwrap();
            if query.contains("mergeRequests(") {
                return list(json!([plain(json!({ "iid": "12" }))]), None);
            }
            let known = query.contains("mergeRequest(iid");
            let mut found = json!({ "c1": { "nodes": [] } });
            found["c0"] = match known {
                true => json!({ "nodes": [] }),
                false => json!({ "nodes": [pipeline] }),
            };
            if query.contains("mergeRequest(iid: \"12\")") {
                found["m0"] = json!({ "headPipeline": pipeline });
            }
            say(200, json!({ "data": { "project": found } }))
        });
        let gitlab = Gitlab::new();
        let commits = [sha('a'), sha('b')];
        let listed = gitlab.forge_checks(checks(&server, &commits)).unwrap();
        let wanted = &listed.checks[&sha('a')];
        assert_eq!(wanted.state, Outcome::Running);
        let items: Vec<_> = (wanted.items.iter())
            .map(|one| (one.name.as_str(), one.state, one.url.clone(), one.ms))
            .collect();
        assert_eq!(
            items,
            [
                (
                    "build",
                    Outcome::Pass,
                    format!("{}/team/sub/app/-/jobs/7", server.web()),
                    61_000
                ),
                ("deploy", Outcome::Skipped, String::new(), 0),
                ("test", Outcome::Running, format!("{}/j/8", server.web()), 0),
            ]
        );
        assert_eq!(listed.checks[&sha('b')], Checks::default());
        assert_eq!(server.take().len(), 1);
        // 合并结果流水线跑在临时的提交上：列过合并请求以后，照它的编号找
        gitlab
            .forge_requests(requests(&server, "glpat-abc"))
            .unwrap();
        let again = gitlab.forge_checks(checks(&server, &commits[..1])).unwrap();
        assert_eq!(&again.checks[&sha('a')], wanted);
        server.take();
        let fifty: Vec<String> = (0..50).map(|at| format!("{at:0>40}")).collect();
        let listed = gitlab.forge_checks(checks(&server, &fifty)).unwrap();
        assert_eq!((listed.checks.len(), server.take().len()), (50, 13));
    }

    #[test]
    fn 不登录也能读公开的_看不到的请他登录_填了的说没权限() {
        let server = Server::new(|_| list(json!([plain(json!({}))]), None));
        let gitlab = Gitlab::new();
        let listed = gitlab.forge_requests(requests(&server, "")).unwrap();
        assert_eq!(listed.requests.len(), 1);
        assert_eq!(server.take()[0].token, None);
        server.always(say(200, json!({ "data": { "project": null } })));
        let err = gitlab.forge_requests(requests(&server, "")).unwrap_err();
        assert_eq!(err.code, RpcError::DENIED);
        assert!(err.message.contains("未设置令牌"), "{err}");
        let err = gitlab
            .forge_requests(requests(&server, "glpat-abc"))
            .unwrap_err();
        assert_eq!(err.code, RpcError::MISSING);
        server.always(say(
            401,
            json!({ "errors": [{ "message": "Invalid token" }] }),
        ));
        let err = gitlab
            .forge_checks(checks(&server, &[sha('a')]))
            .unwrap_err();
        assert_eq!(err.message, "令牌无效或已过期");
        let err = gitlab.forge_requests(requests(&server, "")).unwrap_err();
        assert!(err.message.starts_with("未设置令牌"), "{err}");
        let complex = "Query has complexity of 454, which exceeds max complexity of 200";
        server.always(say(
            200,
            json!({ "errors": [{ "message": complex }, { "message": "b" }] }),
        ));
        let err = gitlab
            .forge_requests(requests(&server, "glpat-abc"))
            .unwrap_err();
        assert_eq!(err.message, format!("请求失败：{complex}; b"));
        server.always(say(403, json!({ "message": "403 Forbidden" })));
        let err = gitlab
            .forge_requests(requests(&server, "glpat-abc"))
            .unwrap_err();
        assert_eq!(err.message, "令牌的权限不足：403 Forbidden");
        server.always((200, "<html>".into(), vec![]));
        let err = gitlab
            .forge_requests(requests(&server, "glpat-abc"))
            .unwrap_err();
        assert!(
            err.message.contains("不是 GitLab 接口的格式（HTTP 200）"),
            "{err}"
        );
        server.take();
        let err = gitlab.forge_test(test(&server, "")).unwrap_err();
        assert_eq!((err.code, server.take().len()), (RpcError::LOGIN, 0));
    }

    #[test]
    fn 登录的是谁() {
        let server =
            Server::new(|_| say(200, json!({ "id": 1, "username": "dev-a", "name": "A" })));
        let gitlab = Gitlab::new();
        let who = gitlab.forge_test(test(&server, "glpat-abc")).unwrap();
        assert_eq!(who.message, "dev-a");
        let got = server.take().remove(0);
        assert_eq!(
            (got.method.as_str(), got.url.as_str()),
            ("GET", "/api/v4/user")
        );
        assert_eq!(got.token.as_deref(), Some("Bearer glpat-abc"));
        let said = "The request requires higher privileges than provided by the access token.";
        server.always(say(
            403,
            json!({ "error": "insufficient_scope", "error_description": said }),
        ));
        let err = gitlab.forge_test(test(&server, "glpat-abc")).unwrap_err();
        assert_eq!(
            (err.code, err.message),
            (RpcError::DENIED, format!("令牌的权限不足：{said}"))
        );
    }

    #[test]
    fn 创建_草稿写在标题里_已经有了_填得不对_没登录() {
        let page = "https://git.example.com/team/sub/app/-/merge_requests/13";
        let made = json!({ "iid": 13, "title": "Draft: 登录改版", "web_url": page, "state": "opened", "draft": true, "sha": sha('a'), "author": { "username": "dev-a" }, "updated_at": "2026-12-20T00:00:00Z" });
        let server = Server::new(move |_| say(201, made.clone()));
        let gitlab = Gitlab::new();
        let ask = |title: &str, token: &str| ForgeCreate {
            values: values(token),
            repo: repo(&server),
            source: "feat/login".into(),
            target: "main".into(),
            title: title.into(),
            body: "说明".into(),
            draft: true,
            ..ForgeCreate::default()
        };
        let one = gitlab.forge_create(ask("登录改版", "glpat-abc")).unwrap();
        assert_eq!(
            (one.id.as_str(), one.url.as_str(), one.draft, one.head),
            ("!13", page, true, sha('a'))
        );
        let got = server.take().remove(0);
        assert_eq!(got.url, "/api/v4/projects/team%2Fsub%2Fapp/merge_requests");
        let wanted = json!({ "source_branch": "feat/login", "target_branch": "main", "title": "Draft: 登录改版", "description": "说明" });
        assert_eq!(got.body, wanted);
        // 已经写着的不再加一遍
        gitlab
            .forge_create(ask("draft: 登录", "glpat-abc"))
            .unwrap();
        assert_eq!(server.take()[0].body["title"], "draft: 登录");
        let fails = |status, body: Value| {
            server.always(say(status, body));
            gitlab.forge_create(ask("x", "glpat-abc")).unwrap_err()
        };
        let err = fails(
            409,
            json!({ "message": ["Another open merge request already exists for this source branch: !12"] }),
        );
        assert_eq!(err.code, RpcError::EXISTS);
        let err = fails(
            400,
            json!({ "message": { "title": ["can't be blank"], "base": ["Source branch does not exist"] } }),
        );
        let mut each: Vec<&str> = err
            .message
            .trim_start_matches("创建失败：")
            .split("; ")
            .collect();
        each.sort();
        assert_eq!(
            each,
            ["base Source branch does not exist", "title can't be blank"]
        );
        assert_eq!(
            fails(404, json!({ "message": "404" })).code,
            RpcError::MISSING
        );
        assert_eq!(fails(500, json!({})).message, "创建失败：HTTP 500");
        server.take();
        let err = gitlab.forge_create(ask("x", "")).unwrap_err();
        assert_eq!((err.code, server.take().len()), (RpcError::LOGIN, 0));
    }

    #[test]
    fn 接口在哪_装在子目录里的() {
        let at = |web: &str, api: &str| {
            let web = Url::parse(web).unwrap();
            root(api, &web).unwrap()
        };
        let own = "https://gitlab.com";
        assert_eq!(at("https://gitlab.com/team/app", "").to_string(), own);
        // 远程、接口地址写成 http 的，令牌也不明文发出去
        assert_eq!(at("http://gitlab.com/team/app", "").to_string(), own);
        assert_eq!(
            at("http://gitlab.com/team/app", "http://gitlab.com/api/v4").to_string(),
            own
        );
        for web in ["http://gitlab.com.example.com", "http://git.gitlab.com"] {
            assert_eq!(at(&format!("{web}/a/b"), "").to_string(), web);
        }
        for api in [
            "https://git.example.com/gitlab",
            "https://git.example.com/gitlab/api/v4/",
            "https://git.example.com/gitlab/api/graphql",
            "https://git.example.com/gitlab/api",
        ] {
            let root = at("https://git.example.com/gitlab/team/app", api);
            assert_eq!(root.to_string(), "https://git.example.com/gitlab", "{api}");
        }
        let gitlab = Gitlab::new();
        let mut given = values("x");
        given.insert("api".into(), json!("https://git.example.com/gitlab"));
        let client = gitlab
            .client(&given, "https://git.example.com/gitlab/team/app")
            .unwrap();
        assert_eq!(client.path("gitlab/team/app"), "team/app");
        assert_eq!(client.path("gitlabs/app"), "gitlabs/app");
        given.remove("api");
        let client = gitlab
            .client(&given, "https://git.example.com/team/app")
            .unwrap();
        assert_eq!(client.path("team/app"), "team/app");
    }
}
