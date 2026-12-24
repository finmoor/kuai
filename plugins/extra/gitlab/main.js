// 托管平台 GitLab（gitlab.com、自己搭的）：合并请求、检查（流水线的作业）。读用 GraphQL，一次把流水线、评审一起取齐
// （https://docs.gitlab.com/api/graphql/reference/）；创建、登录的是谁用 REST
// （https://docs.gitlab.com/api/merge_requests/）。公开的项目不登录也能读。
"use strict";

const { codes, fail, run, serve } = require("./kuai.js");
const { address, authorization, call } = require("./http.js");

/** 从 GitLab CLI 取来的登录留多久，毫秒。 */
const KEPT = 5 * 60_000;
/** 一次问几个提交：GitLab 给每次问的算复杂度，不登录的最多 200 分，一个提交连它的合并请求约 40 分 */
const TOGETHER = 4;
/** 记着多少个合并请求的最新提交 */
const HEADS = 2000;

/** 接口在哪：没填的照网页的主机名。`base` 是装在子目录里时的那一段。gitlab.com 一律 https，令牌不明文发出去。 */
function apis(api, web) {
  let root = new URL(web).origin;
  if (api?.trim()) root = address(api).replace(/\/api(\/(v4|graphql))?$/, "");
  root = root.replace(/^http:(?=\/\/gitlab\.com(\/|$))/, "https:");
  return { rest: `${root}/api/v4`, graphql: `${root}/api/graphql`, base: new URL(root).pathname.replace(/^\/|\/$/g, "") };
}

/** 主机名 → GitLab CLI 的登录：`{token, at}` */
const logins = new Map();
/** `项目 提交` → 合并请求的编号。合并结果流水线跑在临时的提交上，照提交找不到，要从合并请求找 */
const heads = new Map();

const unset = () => fail("未设置令牌，此主机上的 GitLab CLI 也未登录", { code: codes.LOGIN, en: "No token set, and GitLab CLI on this host is not signed in" });
const expired = () => fail("令牌无效或已过期", { code: codes.LOGIN, en: "The token is invalid or has expired" });
const refused = (why) => fail(`令牌的权限不足：${why}`, { code: codes.DENIED, en: `The token lacks permission: ${why}` });

/** GitLab CLI 在 `host` 上的登录；没装、没登录是空的。 */
async function signedIn(host, signal) {
  const kept = logins.get(host);
  if (kept && Date.now() - kept.at < KEPT) return kept.token;
  let token = "";
  try {
    const got = await run("glab", ["config", "get", "token", "--host", host], { signal });
    if (got.code === 0) token = got.stdout.trim();
  } catch (err) {
    if (err.code !== codes.MISSING) throw err;
  }
  // 没登录的不记：人这就去登录
  if (token) logins.set(host, { token, at: Date.now() });
  return token;
}

/** 填的 `values` → 怎么问：`ask` 问 GraphQL，回 `data`；`rest` 问 REST，回 `{status, body}`；`path` 换成项目的路径。 */
async function client(values, web, signal) {
  const { host } = new URL(web);
  const { rest, graphql, base } = apis(values.api, web);
  const token = values.token?.trim() || (await signedIn(host, signal));
  const headers = authorization(token);
  const checked = async (url, how) => {
    const got = await call(url, { headers, signal, ...how });
    if (got.status === 401) {
      logins.delete(host);
      throw token ? expired() : unset();
    }
    if (got.body === undefined || typeof got.body !== "object") {
      const at = new URL(url).host;
      throw fail(`${at} 的回答不是 GitLab 接口的格式（HTTP ${got.status}），请检查接口地址`, { en: `${at} did not answer like the GitLab API (HTTP ${got.status}). Check the API address` });
    }
    return got;
  };
  return {
    token,
    path: (path) => (base && path.startsWith(`${base}/`) ? path.slice(base.length + 1) : path),
    async ask(query, variables) {
      const { status, body } = await checked(graphql, { method: "POST", body: { query, variables } });
      if (body.data && !body.errors?.length) return body.data;
      const why = body.errors?.map((one) => one.message).join("; ") || body.message || `HTTP ${status}`;
      if (status === 403) throw refused(why);
      throw fail(`请求失败：${why}`, { en: `The request failed: ${why}` });
    },
    rest: (path, how) => checked(`${rest}${path}`, how),
  };
}

const lines = (...parts) => parts.join("\n");

const REQUESTS = lines(
  "query($path: ID!, $first: Int!, $after: String, $state: MergeRequestState, $branches: [String!]) {",
  "  project(fullPath: $path) {",
  "    mergeRequests(first: $first, after: $after, state: $state, sourceBranches: $branches) {",
  "      pageInfo { hasNextPage endCursor }",
  "      nodes {",
  "        iid title webUrl state draft updatedAt sourceBranch targetBranch diffHeadSha approved",
  "        author { username }",
  "        sourceProject { fullPath }",
  "        headPipeline { status }",
  "        approvedBy(first: 1) { nodes { username } }",
  "        reviewers(first: 5) { nodes { mergeRequestInteraction { reviewState } } }",
  "      }",
  "    }",
  "  }",
  "}",
);

const PIPELINE = "{ status jobs(first: 100, retried: false) { nodes { name status webPath duration } } }";

/** 流水线、作业的状态：`PipelineStatusEnum`、`CiJobStatus`；没写的是还没完 */
const STATES = { SUCCESS: "pass", FAILED: "fail", CANCELED: "fail", SKIPPED: "skipped", MANUAL: "skipped" };
const stateOf = (status) => (status ? (STATES[status] ?? "running") : "none");

const REQUEST_STATES = { opened: "open", locked: "open", merged: "merged", closed: "closed" };
const ASKED_STATES = { open: "opened", merged: "merged", closed: "closed" };

/** 评审到哪了。`approved` 在不要求批准的项目里一直是真的，要有人批准过才算；没指定评审人、也没人批准的不算在等。 */
function review({ approved, approvedBy, reviewers }) {
  const states = (reviewers?.nodes ?? []).map((one) => one.mergeRequestInteraction?.reviewState);
  const given = approvedBy?.nodes.length > 0;
  if (states.includes("REQUESTED_CHANGES")) return "changes";
  if (approved && given) return "approved";
  return states.length || given ? "waiting" : "";
}

function request(one, path) {
  const from = one.sourceProject?.fullPath;
  return {
    id: `!${one.iid}`,
    title: one.title,
    url: one.webUrl,
    state: REQUEST_STATES[one.state] ?? "open",
    draft: one.draft,
    source: from && from.toLowerCase() !== path.toLowerCase() ? `${from}:${one.sourceBranch}` : one.sourceBranch,
    target: one.targetBranch,
    head: one.diffHeadSha ?? "",
    author: one.author?.username ?? "ghost",
    updated: Date.parse(one.updatedAt),
    checks: stateOf(one.headPipeline?.status),
    review: review(one),
  };
}

/** 看不到项目：没登录的请他填令牌。只是这个项目的事，公开的照样能读。 */
function unseen(gitlab, path) {
  if (!gitlab.token) return fail(`项目 ${path} 不存在，或需要登录：未设置令牌，此主机上的 GitLab CLI 也未登录`, { code: codes.DENIED, en: `Project ${path} does not exist or requires sign-in: no token set, and GitLab CLI on this host is not signed in` });
  return fail(`项目 ${path} 不存在，或令牌没有访问权限`, { code: codes.MISSING, en: `Project ${path} does not exist, or the token has no access to it` });
}

async function requests({ values, repo, branch, state, limit, page }, { signal }) {
  const gitlab = await client(values, repo.web, signal);
  const path = gitlab.path(repo.path);
  const { project } = await gitlab.ask(REQUESTS, {
    path,
    first: limit,
    after: page || null,
    state: ASKED_STATES[state] ?? "all",
    branches: branch ? [branch] : null,
  });
  if (!project) throw unseen(gitlab, path);
  const { nodes, pageInfo } = project.mergeRequests;
  if (heads.size > HEADS) heads.clear();
  for (const one of nodes) if (one.diffHeadSha) heads.set(`${path} ${one.diffHeadSha}`, one.iid);
  return { requests: nodes.map((one) => request(one, path)), next: pageInfo.hasNextPage ? pageInfo.endCursor : "" };
}

async function checks({ values, repo, commits }, { signal }) {
  const gitlab = await client(values, repo.web, signal);
  const path = gitlab.path(repo.path);
  const some = async (part) => {
    const asks = part.map((id, at) => {
      const iid = heads.get(`${path} ${id}`);
      const mine = iid ? `m${at}: mergeRequest(iid: ${JSON.stringify(iid)}) { headPipeline ${PIPELINE} }` : "";
      return `c${at}: pipelines(sha: ${JSON.stringify(id)}, first: 1) { nodes ${PIPELINE} } ${mine}`;
    });
    const { project } = await gitlab.ask(lines("query($path: ID!) {", "  project(fullPath: $path) {", ...asks, "  }", "}"), { path });
    if (!project) throw unseen(gitlab, path);
    return part.map((id, at) => {
      const pipeline = project[`m${at}`]?.headPipeline ?? project[`c${at}`]?.nodes?.[0];
      const items = (pipeline?.jobs?.nodes ?? []).map((job) => ({
        name: job.name,
        state: stateOf(job.status),
        url: job.webPath ? new URL(job.webPath, repo.web).href : "",
        ms: (job.duration ?? 0) * 1000,
      }));
      return [id, { state: stateOf(pipeline?.status), items }];
    });
  };
  const parts = [];
  for (let at = 0; at < commits.length; at += TOGETHER) parts.push(commits.slice(at, at + TOGETHER));
  return { checks: Object.fromEntries((await Promise.all(parts.map(some))).flat()) };
}

async function test({ values, web }, { signal }) {
  const gitlab = await client(values, web, signal);
  if (!gitlab.token) throw unset();
  const { status, body } = await gitlab.rest("/user");
  if (body.username) return { message: body.username };
  throw refused(body.error_description ?? body.message ?? `HTTP ${status}`);
}

/** REST 报错的样子有好几种：一句、几句、按字段分的。 */
function why({ message, error_description, error }, status) {
  const said = message ?? error_description ?? error ?? `HTTP ${status}`;
  if (typeof said === "string") return said;
  if (Array.isArray(said)) return said.join("; ");
  return Object.entries(said)
    .map(([field, says]) => `${field} ${[says].flat().join(", ")}`)
    .join("; ");
}

async function create({ values, repo, source, target, title, body = "", draft = false }, { signal }) {
  const gitlab = await client(values, repo.web, signal);
  if (!gitlab.token) throw unset();
  const path = gitlab.path(repo.path);
  const { status, body: made } = await gitlab.rest(`/projects/${encodeURIComponent(path)}/merge_requests`, {
    method: "POST",
    body: { source_branch: source, target_branch: target, title: draft && !/^draft:/i.test(title) ? `Draft: ${title}` : title, description: body },
  });
  if (status === 201) {
    return {
      id: `!${made.iid}`,
      title: made.title,
      url: made.web_url,
      state: "open",
      draft: made.draft === true,
      source,
      target,
      head: made.sha ?? "",
      author: made.author?.username ?? "",
      updated: Date.parse(made.updated_at),
    };
  }
  const said = why(made, status);
  if (status === 409) throw fail(`已有打开的合并请求：${said}`, { code: codes.EXISTS, en: `A merge request is already open: ${said}` });
  if (status === 403) throw refused(said);
  if (status === 404) throw unseen(gitlab, path);
  throw fail(`创建失败：${said}`, { en: `Cannot create it: ${said}` });
}

module.exports = { apis };

if (require.main === module) serve({ "forge.requests": requests, "forge.checks": checks, "forge.test": test, "forge.create": create });
