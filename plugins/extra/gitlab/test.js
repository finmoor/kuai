// node --test plugins/extra/gitlab/test.js。假服务器照 GitLab 接口文档的样子回。
"use strict";

const assert = require("node:assert/strict");
const http = require("node:http");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { apis } = require("./main.js");

const SHA = "a".repeat(40);
const PLAIN = { iid: "1", title: "x", webUrl: "u", state: "opened", draft: false, updatedAt: "2026-12-20T00:00:00Z", sourceBranch: "x", targetBranch: "main", diffHeadSha: SHA, approved: true, author: { username: "dev-a" }, sourceProject: { fullPath: "team/sub/app" }, headPipeline: null, approvedBy: { nodes: [] }, reviewers: { nodes: [] } };
const reviewer = (reviewState) => ({ nodes: [{ mergeRequestInteraction: { reviewState } }] });

/** 起假服务器和插件。`answer(url, body)` 回 `[状态码, 内容]`；PATH 里没有 `glab`。 */
async function start(t, answer) {
  const got = [];
  const it = http.createServer((request, reply) => {
    let text = "";
    request.on("data", (some) => (text += some)).on("end", () => {
      const body = text ? JSON.parse(text) : undefined;
      got.push({ method: request.method, url: request.url, body, token: request.headers.authorization });
      const [status, content] = answer(request.url, body);
      reply.writeHead(status).end(typeof content === "string" ? content : JSON.stringify(content));
    });
  });
  await new Promise((resolve) => it.listen(0, "127.0.0.1", resolve));
  t.after(() => (it.closeAllConnections(), it.close()));
  const web = `http://127.0.0.1:${it.address().port}`;
  const plugin = stand([path.join(__dirname, "main.js")], { env: { PATH: "", Path: "", NODE_USE_ENV_PROXY: "" } });
  await plugin.hello();
  t.after(() => plugin.end());
  const repo = { web: `${web}/team/sub/app`, path: "team/sub/app", url: `${web}/team/sub/app.git` };
  const ask = (method, params = {}) => plugin.call(`forge.${method}`, { forge: "gitlab", values: { token: "glpat-abc" }, repo, web, host: new URL(web).host, limit: 20, ...params });
  return { ask, got, web };
}

const list = (nodes, more) => [200, { data: { project: { mergeRequests: { pageInfo: { hasNextPage: Boolean(more), endCursor: more ?? "x" }, nodes } } } }];

test("一次取齐：流水线、评审、草稿、别的项目来的；翻页原样带回去", async (t) => {
  const { ask, got } = await start(t, () =>
    list(
      [
        { ...PLAIN, iid: "12", title: "Draft: 登录改版", draft: true, headPipeline: { status: "FAILED" }, reviewers: reviewer("UNREVIEWED") },
        { ...PLAIN, iid: "11", state: "merged", sourceProject: { fullPath: "dev-b/app" }, headPipeline: { status: "SUCCESS" }, approvedBy: { nodes: [{ username: "dev-c" }] }, reviewers: reviewer("APPROVED") },
        { ...PLAIN, iid: "10", state: "locked", headPipeline: { status: "WAITING_FOR_RESOURCE" }, approvedBy: { nodes: [{ username: "dev-c" }] }, reviewers: reviewer("REQUESTED_CHANGES") },
        { ...PLAIN, iid: "9", state: "closed", sourceProject: null, author: null, approved: false, diffHeadSha: null, headPipeline: { status: "MANUAL" } },
      ],
      "eyJpZCI6IjkifQ",
    ),
  );
  const { result } = await ask("requests", { state: "merged", branch: "feat/login", page: "MTA=" });
  assert.equal(result.next, "eyJpZCI6IjkifQ");
  assert.deepEqual(result.requests[0], { id: "!12", title: "Draft: 登录改版", url: "u", state: "open", draft: true, source: "x", target: "main", head: SHA, author: "dev-a", updated: Date.UTC(2026, 11, 20), checks: "fail", review: "waiting" });
  assert.deepEqual(
    result.requests.slice(1).map((one) => [one.state, one.source, one.head, one.author, one.checks, one.review]),
    [["merged", "dev-b/app:x", SHA, "dev-a", "pass", "approved"], ["open", "x", SHA, "dev-a", "running", "changes"], ["closed", "x", "", "ghost", "skipped", ""]],
  );
  // 四个合并请求，只问了一次
  assert.equal(got.length, 1);
  assert.deepEqual([got[0].url, got[0].token], ["/api/graphql", "Bearer glpat-abc"]);
  assert.deepEqual(got[0].body.variables, { path: "team/sub/app", first: 20, after: "MTA=", state: "merged", branches: ["feat/login"] });
  await ask("requests");
  assert.deepEqual(got[1].body.variables, { path: "team/sub/app", first: 20, after: null, state: "all", branches: null });
});

test("检查：照提交找流水线，合并请求的从合并请求找；问的次数有数", async (t) => {
  const pipeline = { status: "RUNNING", jobs: { nodes: [{ name: "build", status: "SUCCESS", webPath: "/team/sub/app/-/jobs/7", duration: 61 }, { name: "deploy", status: "MANUAL", webPath: null, duration: null }, { name: "test", status: "PENDING", webPath: "/j/8", duration: null }] } };
  const { ask, got, web } = await start(t, (_, { query }) => {
    if (query.includes("mergeRequests(")) return list([{ ...PLAIN, iid: "12" }]);
    return [200, { data: { project: { c0: { nodes: query.includes("mergeRequest(iid") ? [] : [pipeline] }, m0: query.includes('mergeRequest(iid: "12")') ? { headPipeline: pipeline } : undefined, c1: { nodes: [] } } } }];
  });
  const other = "b".repeat(40);
  const { result } = await ask("checks", { commits: [SHA, other] });
  const wanted = {
    state: "running",
    items: [
      { name: "build", state: "pass", url: `${web}/team/sub/app/-/jobs/7`, ms: 61_000 },
      { name: "deploy", state: "skipped", url: "", ms: 0 },
      { name: "test", state: "running", url: `${web}/j/8`, ms: 0 },
    ],
  };
  assert.deepEqual(result.checks, { [SHA]: wanted, [other]: { state: "none", items: [] } });
  assert.equal(got.length, 1);
  // 合并结果流水线跑在临时的提交上：列过合并请求以后，照它的编号找
  await ask("requests");
  assert.deepEqual((await ask("checks", { commits: [SHA] })).result.checks[SHA], wanted);
  const before = got.length;
  const fifty = Array.from({ length: 50 }, (_, at) => String(at).padStart(40, "0"));
  assert.equal(Object.keys((await ask("checks", { commits: fifty })).result.checks).length, 50);
  assert.equal(got.length - before, 13);
});

test("不登录也能读公开的；看不到的请他登录；填了的说没权限", async (t) => {
  let answer = list([PLAIN]);
  const { ask, got } = await start(t, () => answer);
  assert.equal((await ask("requests", { values: {} })).result.requests.length, 1);
  assert.equal(got[0].token, undefined);
  answer = [200, { data: { project: null } }];
  const none = (await ask("requests", { values: {} })).error;
  assert.deepEqual([none.code, none.message.includes("未设置令牌")], [-32013, true]);
  assert.equal((await ask("requests")).error.code, -32012);
  answer = [401, { errors: [{ message: "Invalid token" }] }];
  assert.equal((await ask("checks", { commits: [SHA] })).error.message, "令牌无效或已过期");
  answer = [200, { errors: [{ message: "Query has complexity of 454, which exceeds max complexity of 200" }] }];
  assert.match((await ask("requests")).error.message, /^请求失败：Query has complexity/);
  assert.equal((await ask("test", { values: {} })).error.code, -32004);
});

test("登录的是谁", async (t) => {
  let answer = [200, { id: 1, username: "dev-a", name: "A" }];
  const { ask, got } = await start(t, () => answer);
  assert.deepEqual((await ask("test")).result, { message: "dev-a" });
  assert.deepEqual([got[0].method, got[0].url, got[0].token], ["GET", "/api/v4/user", "Bearer glpat-abc"]);
  answer = [403, { error: "insufficient_scope", error_description: "The request requires higher privileges than provided by the access token." }];
  const { error } = await ask("test");
  assert.deepEqual([error.code, error.message], [-32013, "令牌的权限不足：The request requires higher privileges than provided by the access token."]);
});

test("创建：草稿写在标题里、已经有了、填得不对、没登录", async (t) => {
  let answer = [201, { iid: 13, title: "Draft: 登录改版", web_url: "https://git.example.com/team/sub/app/-/merge_requests/13", state: "opened", draft: true, sha: SHA, author: { username: "dev-a" }, updated_at: "2026-12-20T00:00:00Z" }];
  const { ask, got } = await start(t, () => answer);
  const wanted = { source: "feat/login", target: "main", title: "登录改版", body: "说明", draft: true };
  const { result } = await ask("create", wanted);
  assert.deepEqual([result.id, result.url, result.draft, result.head], ["!13", "https://git.example.com/team/sub/app/-/merge_requests/13", true, SHA]);
  assert.equal(got[0].url, "/api/v4/projects/team%2Fsub%2Fapp/merge_requests");
  assert.deepEqual(got[0].body, { source_branch: "feat/login", target_branch: "main", title: "Draft: 登录改版", description: "说明" });
  answer = [409, { message: ["Another open merge request already exists for this source branch: !12"] }];
  assert.equal((await ask("create", wanted)).error.code, -32014);
  answer = [400, { message: { title: ["can't be blank"], base: ["Source branch does not exist"] } }];
  assert.equal((await ask("create", wanted)).error.message, "创建失败：title can't be blank; base Source branch does not exist");
  const before = got.length;
  assert.equal((await ask("create", { ...wanted, values: {} })).error.code, -32004);
  assert.equal(got.length, before);
});

test("接口在哪；装在子目录里的", () => {
  const at = (web, api) => Object.values(apis(api, web));
  const own = ["https://gitlab.com/api/v4", "https://gitlab.com/api/graphql", ""];
  assert.deepEqual(at("https://gitlab.com/team/app"), own);
  // 远程、接口地址写成 http 的，令牌也不明文发出去
  assert.deepEqual(at("http://gitlab.com/team/app"), own);
  assert.deepEqual(at("http://gitlab.com/team/app", "http://gitlab.com/api/v4"), own);
  assert.equal(at("http://gitlab.com.example.com/a/b")[0], "http://gitlab.com.example.com/api/v4");
  const under = ["https://git.example.com/gitlab/api/v4", "https://git.example.com/gitlab/api/graphql", "gitlab"];
  for (const api of ["https://git.example.com/gitlab", "https://git.example.com/gitlab/api/v4/", "https://git.example.com/gitlab/api/graphql"]) {
    assert.deepEqual(at("https://git.example.com/gitlab/team/app", api), under, api);
  }
});
