// node --test plugins/extra/github/test.js。假服务器照 GitHub 接口文档的样子回。
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { apis } = require("./main.js");
const { call, resting } = require("./http.js");

const SHA = "a".repeat(40);
const PLAIN = { number: 1, title: "x", url: "u", state: "OPEN", isDraft: false, updatedAt: "2026-12-20T00:00:00Z", headRefName: "x", headRefOid: SHA, baseRefName: "main", isCrossRepository: false, reviewDecision: null, author: null, headRepositoryOwner: { login: "team" }, reviewRequests: { totalCount: 0 }, latestOpinionatedReviews: { nodes: [] }, commits: { nodes: [{ commit: { statusCheckRollup: null } }] } };

/** 起假服务器和插件。`answer(url, body, headers)` 回 `[状态码, 内容, 头]`；PATH 里没有 `gh`。 */
async function start(t, answer, env = {}) {
  const got = [];
  const it = http.createServer((request, reply) => {
    let text = "";
    request.on("data", (some) => (text += some)).on("end", () => {
      const body = text ? JSON.parse(text) : undefined;
      got.push({ url: request.url, body, token: request.headers.authorization });
      const [status, content, headers = {}] = answer(request.url, body, request.headers);
      reply.writeHead(status, headers).end(typeof content === "string" ? content : JSON.stringify(content));
    });
  });
  await new Promise((resolve) => it.listen(0, "127.0.0.1", resolve));
  t.after(() => (it.closeAllConnections(), it.close()));
  const web = `http://127.0.0.1:${it.address().port}`;
  const plugin = stand([path.join(__dirname, "main.js")], { env: { PATH: "", Path: "", NODE_USE_ENV_PROXY: "", ...env } });
  await plugin.hello();
  t.after(() => plugin.end());
  const repo = { web: `${web}/team/app`, path: "team/app", url: `${web}/team/app.git` };
  const ask = (method, params = {}) => plugin.call(`forge.${method}`, { forge: "github", values: { token: "ghp_abc" }, repo, web, host: new URL(web).host, limit: 20, ...params });
  return { ask, got, web, repo };
}

const list = (nodes, more) => [200, { data: { repository: { pullRequests: { pageInfo: { hasNextPage: Boolean(more), endCursor: more ?? "Y3Vy" }, nodes } } } }];

test("一次取齐：检查、评审、草稿、别的仓库来的；翻页原样带回去", async (t) => {
  const { ask, got } = await start(t, () =>
    list(
      [
        { ...PLAIN, number: 12, title: "登录改版", isDraft: true, reviewDecision: "REVIEW_REQUIRED", author: { login: "dev-a" }, commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] } },
        { ...PLAIN, number: 11, state: "MERGED", isCrossRepository: true, headRepositoryOwner: { login: "dev-b" }, latestOpinionatedReviews: { nodes: [{ state: "APPROVED" }] }, commits: { nodes: [{ commit: { statusCheckRollup: { state: "EXPECTED" } } }] } },
        { ...PLAIN, number: 10, state: "CLOSED", latestOpinionatedReviews: { nodes: [{ state: "APPROVED" }, { state: "CHANGES_REQUESTED" }] } },
        { ...PLAIN, number: 9, reviewRequests: { totalCount: 1 } },
      ],
      "Y3Vyc29y",
    ),
  );
  const { result } = await ask("requests", { state: "open", branch: "feat/login", page: "MTA=" });
  assert.equal(result.next, "Y3Vyc29y");
  assert.deepEqual(result.requests[0], { id: "#12", title: "登录改版", url: "u", state: "open", draft: true, source: "x", target: "main", head: SHA, author: "dev-a", updated: Date.UTC(2026, 11, 20), checks: "fail", review: "waiting" });
  assert.deepEqual(
    result.requests.map((one) => [one.state, one.source, one.author, one.checks, one.review]),
    [["open", "x", "dev-a", "fail", "waiting"], ["merged", "dev-b:x", "ghost", "running", "approved"], ["closed", "x", "ghost", "none", "changes"], ["open", "x", "ghost", "none", "waiting"]],
  );
  // 四条拉取请求，只问了一次
  assert.equal(got.length, 1);
  assert.equal(got[0].url, "/api/graphql");
  assert.equal(got[0].token, "Bearer ghp_abc");
  assert.deepEqual(got[0].body.variables, { owner: "team", name: "app", first: 20, after: "MTA=", states: ["OPEN"], branch: "feat/login" });
  await ask("requests");
  assert.deepEqual(got[1].body.variables, { owner: "team", name: "app", first: 20, after: null, states: null, branch: null });
});

test("几个提交的检查一次问完：两种检查、没有检查的、平台上没有的提交", async (t) => {
  const run = (more) => ({ __typename: "CheckRun", name: "build", status: "COMPLETED", conclusion: "SUCCESS", detailsUrl: "https://ci.example.com/1", startedAt: "2026-12-20T00:00:00Z", completedAt: "2026-12-20T00:01:30Z", checkSuite: { workflowRun: { workflow: { name: "CI" } } }, ...more });
  const contexts = {
    nodes: [
      run(),
      run({ name: "lint", conclusion: "SKIPPED", checkSuite: { workflowRun: null } }),
      run({ name: "test", conclusion: "TIMED_OUT", completedAt: null }),
      run({ name: "deploy", status: "QUEUED", conclusion: null, startedAt: null, completedAt: null }),
      { __typename: "StatusContext", context: "ci/old", state: "ERROR", targetUrl: null },
    ],
  };
  const { ask, got } = await start(t, () => [200, { data: { repository: { c0: { statusCheckRollup: { state: "PENDING", contexts } }, c1: { statusCheckRollup: null }, c2: null } } }]);
  const commits = [SHA, "b".repeat(40), "c".repeat(40)];
  const { result } = await ask("checks", { commits });
  assert.equal(got.length, 1);
  assert.deepEqual(result.checks[SHA], {
    state: "running",
    items: [
      { name: "CI / build", state: "pass", url: "https://ci.example.com/1", ms: 90_000 },
      { name: "lint", state: "skipped", url: "https://ci.example.com/1", ms: 90_000 },
      { name: "CI / test", state: "fail", url: "https://ci.example.com/1", ms: 0 },
      { name: "CI / deploy", state: "running", url: "https://ci.example.com/1", ms: 0 },
      { name: "ci/old", state: "fail", url: "", ms: 0 },
    ],
  });
  for (const id of commits.slice(1)) assert.deepEqual(result.checks[id], { state: "none", items: [] });
});

test("登录的是谁；没令牌、过期、权限不够、限流、不是 GitHub 的各说各的", async (t) => {
  let answer = [200, { data: { viewer: { login: "dev-a" } } }];
  const { ask, got } = await start(t, () => answer);
  assert.deepEqual((await ask("test")).result, { message: "dev-a" });
  const fails = async (method, params) => {
    const { error } = await ask(method, params);
    assert.doesNotMatch(JSON.stringify(error), /ghp_/);
    return error;
  };
  const before = got.length;
  const none = await fails("test", { values: {} });
  assert.deepEqual([none.code, got.length], [-32004, before]);
  assert.match(none.message, /^未设置令牌/);
  answer = [401, { message: "Bad credentials" }];
  assert.deepEqual([(await fails("test")).code, (await fails("test")).message], [-32004, "令牌无效或已过期"]);
  answer = [200, { data: { repository: null }, errors: [{ type: "NOT_FOUND", message: "Could not resolve" }] }];
  assert.equal((await fails("requests")).code, -32012);
  answer = [200, { data: { repository: null }, errors: [{ type: "FORBIDDEN", message: "Resource protected by organization SAML enforcement" }] }];
  const saml = await fails("requests");
  assert.deepEqual([saml.code, saml.message], [-32013, "令牌的权限不足：Resource protected by organization SAML enforcement"]);
  answer = [200, { data: { repository: { c0: { statusCheckRollup: null } } }, errors: [{ type: "FORBIDDEN", message: "Resource not accessible by personal access token" }] }];
  assert.equal((await fails("checks", { commits: [SHA] })).code, -32013);
  const spent = [200, { errors: [{ type: "RATE_LIMITED", message: "API rate limit exceeded" }] }];
  answer = spent;
  assert.equal((await fails("requests")).data.retry_ms, 60_000);
  answer = [...spent, { "X-RateLimit-Remaining": "0", "X-RateLimit-Reset": String(Math.round(Date.now() / 1000) + 1800) }];
  const wait = (await fails("requests")).data.retry_ms;
  assert.ok(wait > 1_790_000 && wait <= 1_801_000, String(wait));
  answer = [429, { message: "slow down" }, { "Retry-After": "30" }];
  const slow = await fails("requests");
  assert.deepEqual([slow.code, slow.data.retry_ms], [-32006, 30_000]);
  answer = [200, "<html>请登录</html>"];
  assert.match((await fails("requests")).message, /不是 GitHub 接口的格式（HTTP 200）/);
  answer = [502, "<html>"];
  assert.match((await fails("requests")).message, /HTTP 502/);
  answer = [302, "", { Location: "https://sso.example.com/login" }];
  assert.match((await fails("requests")).message, /跳转到 https:\/\/sso\.example\.com/);
  assert.match((await fails("requests", { values: { token: "口令" } })).message, /^令牌无效/);
});

test("创建：草稿、已经有了、没有新提交、权限不够", async (t) => {
  let answer = [201, { number: 13, title: "登录改版", html_url: "https://git.example.com/team/app/pull/13", draft: true, head: { sha: SHA }, user: { login: "dev-a" }, updated_at: "2026-12-20T00:00:00Z" }];
  const { ask, got } = await start(t, () => answer);
  const wanted = { source: "feat/login", target: "main", title: "登录改版", body: "说明", draft: true };
  const { result } = await ask("create", wanted);
  assert.deepEqual([result.id, result.url, result.draft, result.head, result.source], ["#13", "https://git.example.com/team/app/pull/13", true, SHA, "feat/login"]);
  assert.equal(got[0].url, "/api/v3/repos/team/app/pulls");
  assert.deepEqual(got[0].body, { title: "登录改版", head: "feat/login", base: "main", body: "说明", draft: true });
  answer = [422, { message: "Validation Failed", errors: [{ resource: "PullRequest", code: "custom", message: "A pull request already exists for team:feat/login." }] }];
  assert.equal((await ask("create", wanted)).error.code, -32014);
  answer = [422, { message: "Validation Failed", errors: [{ message: "No commits between main and feat/login" }] }];
  assert.equal((await ask("create", wanted)).error.message, "创建失败：No commits between main and feat/login");
  answer = [403, { message: "Resource not accessible by personal access token" }];
  assert.equal((await ask("create", wanted)).error.code, -32013);
});

test("改过名的仓库跟着跳转：还是 POST，内容和令牌都带着", async (t) => {
  const { ask, got, web } = await start(t, (url) => (url.includes("/old/") ? [307, {}, { Location: "/api/v3/repositories/7/pulls" }] : [201, { number: 1, title: "x", html_url: "u", updated_at: "2026-12-20T00:00:00Z" }]));
  const repo = { web: `${web}/old/app`, path: "old/app", url: "" };
  assert.equal((await ask("create", { repo, source: "a", target: "b", title: "x" })).result.id, "#1");
  assert.deepEqual(got.map((one) => [one.url, one.body.head, one.token]), [["/api/v3/repos/old/app/pulls", "a", "Bearer ghp_abc"], ["/api/v3/repositories/7/pulls", "a", "Bearer ghp_abc"]]);
});

test("没填令牌的用 GitHub CLI 的登录", { skip: process.platform === "win32" && "Windows 上由 kuaid 的测试照看" }, async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-gh-"));
  t.after(() => fs.rmSync(dir, { recursive: true }));
  fs.writeFileSync(path.join(dir, "gh"), '#!/bin/sh\necho "gho_$4"\n', { mode: 0o755 });
  const { ask, got, web } = await start(t, () => [200, { data: { viewer: { login: "dev-a" } } }], { PATH: dir });
  assert.deepEqual((await ask("test", { values: {} })).result, { message: "dev-a" });
  assert.equal(got[0].token, `Bearer gho_${new URL(web).host}`);
});

test("接口在哪", () => {
  const at = (web, api) => Object.values(apis(api, web));
  assert.deepEqual(at("https://github.com/team/app"), ["https://api.github.com", "https://api.github.com/graphql"]);
  assert.deepEqual(at("https://github.com/team/app", "https://api.github.com/"), ["https://api.github.com", "https://api.github.com/graphql"]);
  assert.deepEqual(at("https://corp.ghe.com/team/app"), ["https://api.corp.ghe.com", "https://api.corp.ghe.com/graphql"]);
  // 远程、接口地址写成 http 的，令牌也不明文发出去
  assert.deepEqual(at("http://github.com/team/app"), ["https://api.github.com", "https://api.github.com/graphql"]);
  assert.deepEqual(at("http://github.com/team/app", "http://api.github.com"), ["https://api.github.com", "https://api.github.com/graphql"]);
  assert.deepEqual(at("http://corp.ghe.com/team/app"), ["https://api.corp.ghe.com", "https://api.corp.ghe.com/graphql"]);
  assert.deepEqual(at("http://github.com.example.com/a/b")[0], "http://github.com.example.com/api/v3");
  const own = ["https://git.example.com/api/v3", "https://git.example.com/api/graphql"];
  for (const api of [undefined, "https://git.example.com", "https://git.example.com/api/v3/", "https://git.example.com/api/graphql"]) {
    assert.deepEqual(at("https://git.example.com/team/app", api), own, api);
  }
  assert.throws(() => apis("git.example.com", "https://git.example.com/a/b"), /接口地址无效/);
  assert.throws(() => apis("https://me:pw@git.example.com", "https://git.example.com/a/b"), /不能带账号和密码/);
});

test("服务器把 http 跳到 https 的：令牌只发给 https；不跳的照 http 问", async (t) => {
  const seen = [];
  t.mock.method(globalThis, "fetch", async (url, { method = "GET", headers }) => {
    const { href, protocol, hostname } = new URL(url);
    seen.push([method, href, headers.Authorization]);
    if (protocol === "http:" && hostname === "git.example.com") return new Response(null, { status: 301, headers: { location: href.replace("http:", "https:") } });
    return Response.json({ ok: true });
  });
  const ask = (host) => call(`http://${host}/api/graphql`, { method: "POST", headers: { Authorization: "Bearer x" }, body: {} });
  for (const host of ["git.example.com", "plain.example.com"]) {
    for (const _ of [1, 2]) assert.deepEqual((await ask(host)).body, { ok: true });
    const [first, ...then] = seen.splice(0);
    assert.deepEqual(first, ["GET", `http://${host}/api/graphql`, undefined]);
    const to = `${host.startsWith("git") ? "https" : "http"}://${host}/api/graphql`;
    assert.deepEqual(then, Array(2).fill(["POST", to, "Bearer x"]));
  }
});

test("限流要等多久", () => {
  const wait = (status, headers, said) => resting(status, new Headers(headers), { said, now: 1_000_000 });
  assert.equal(wait(429, {}), 60_000);
  assert.equal(wait(429, { "Retry-After": "5" }), 5_000);
  assert.equal(wait(403, { "X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "1030" }), 30_000);
  assert.equal(wait(403, { "RateLimit-Remaining": "0", "RateLimit-Reset": "999" }), 1_000);
  assert.equal(wait(403, { "X-RateLimit-Remaining": "10" }), undefined);
  assert.equal(wait(200, { "X-RateLimit-Remaining": "0" }), undefined);
  assert.equal(wait(200, { "X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "2800" }, true), 1_800_000);
  assert.equal(wait(200, {}, true), 60_000);
});
