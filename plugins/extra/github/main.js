// 托管平台 GitHub（github.com、GitHub Enterprise）：拉取请求、检查。读用 GraphQL，一次把检查、评审一起取齐
// （https://docs.github.com/graphql）；创建用 REST（https://docs.github.com/rest/pulls/pulls）。
"use strict";

const { codes, fail, run, serve } = require("./kuai.js");
const { address, authorization, call, limited, resting } = require("./http.js");

/** 从 GitHub CLI 取来的登录留多久，毫秒。 */
const KEPT = 5 * 60_000;

/** 接口在哪：没填的照网页的主机名。GitHub 自己的站点一律 https，令牌不明文发出去。 */
function apis(api, web) {
  const { origin, hostname } = new URL(web);
  let rest = `${origin}/api/v3`;
  if (api?.trim()) {
    rest = address(api);
    // 只填了站点的
    if (rest === origin && hostname !== "github.com") rest = `${origin}/api/v3`;
  } else if (hostname === "github.com" || hostname.endsWith(".ghe.com")) {
    rest = `https://api.${hostname}`;
  }
  rest = rest.replace(/^http:(?=\/\/([^/]+\.)?(github|ghe)\.com(\/|$))/, "https:");
  rest = rest.replace(/\/graphql$/, "/v3").replace(/^(https?:\/\/api\.[^/]+)\/v3$/, "$1");
  return { rest, graphql: rest.endsWith("/v3") ? rest.replace(/v3$/, "graphql") : `${rest}/graphql` };
}

/** 主机名 → GitHub CLI 的登录：`{token, at}` */
const logins = new Map();

const unset = () => fail("未设置令牌，此主机上的 GitHub CLI 也未登录", { code: codes.LOGIN, en: "No token set, and GitHub CLI on this host is not signed in" });
const expired = () => fail("令牌无效或已过期", { code: codes.LOGIN, en: "The token is invalid or has expired" });
const refused = (why) => fail(`令牌的权限不足：${why}`, { code: codes.DENIED, en: `The token lacks permission: ${why}` });

/** GitHub CLI 在 `host` 上的登录；没装、没登录抛 `LOGIN`。 */
async function signedIn(host, signal) {
  const kept = logins.get(host);
  if (kept && Date.now() - kept.at < KEPT) return kept.token;
  let token = "";
  try {
    const got = await run("gh", ["auth", "token", "--hostname", host], { signal });
    if (got.code === 0) token = got.stdout.trim();
  } catch (err) {
    if (err.code !== codes.MISSING) throw err;
  }
  if (!token) throw unset();
  logins.set(host, { token, at: Date.now() });
  return token;
}

/** 填的 `values` → 怎么问：`ask` 问 GraphQL，回 `{data, errors}`；`post` 问 REST。 */
async function client(values, web, signal) {
  const { host } = new URL(web);
  const { rest, graphql } = apis(values.api, web);
  const mine = values.token?.trim();
  const headers = authorization(mine || (await signedIn(host, signal)));
  const checked = async (url, body) => {
    const got = await call(url, { method: "POST", headers, body, signal });
    if (got.status === 401) {
      logins.delete(host);
      throw expired();
    }
    if (got.body === undefined || typeof got.body !== "object") {
      const at = new URL(url).host;
      throw fail(`${at} 的回答不是 GitHub 接口的格式（HTTP ${got.status}），请检查接口地址`, { en: `${at} did not answer like the GitHub API (HTTP ${got.status}). Check the API address` });
    }
    return got;
  };
  return {
    async ask(query, variables) {
      const { status, headers, body } = await checked(graphql, { query, variables });
      const errors = body.errors ?? [];
      const said = errors[0]?.message ?? body.message;
      if (errors.some((err) => err.type === "RATE_LIMITED") || (status === 403 && /rate limit/i.test(said))) {
        throw limited(new URL(graphql).host, resting(status, headers, { said: true }));
      }
      if (body.data) return { data: body.data, errors };
      if (status === 403) throw refused(said);
      const why = said ?? `HTTP ${status}`;
      throw fail(`请求失败：${why}`, { en: `The request failed: ${why}` });
    },
    post: (path, body) => checked(`${rest}${path}`, body),
  };
}

const lines = (...parts) => parts.join("\n");

const REQUESTS = lines(
  "query($owner: String!, $name: String!, $first: Int!, $after: String, $states: [PullRequestState!], $branch: String) {",
  "  repository(owner: $owner, name: $name) {",
  "    pullRequests(first: $first, after: $after, states: $states, headRefName: $branch, orderBy: { field: CREATED_AT, direction: DESC }) {",
  "      pageInfo { hasNextPage endCursor }",
  "      nodes {",
  "        number title url state isDraft updatedAt headRefName headRefOid baseRefName isCrossRepository reviewDecision",
  "        author { login }",
  "        headRepositoryOwner { login }",
  "        reviewRequests { totalCount }",
  "        latestOpinionatedReviews(first: 20) { nodes { state } }",
  "        commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }",
  "      }",
  "    }",
  "  }",
  "}",
);

const CHECKS = lines(
  "fragment checks on Commit {",
  "  statusCheckRollup {",
  "    state",
  "    contexts(first: 100) {",
  "      nodes {",
  "        __typename",
  "        ... on CheckRun { name status conclusion detailsUrl startedAt completedAt checkSuite { workflowRun { workflow { name } } } }",
  "        ... on StatusContext { context state targetUrl }",
  "      }",
  "    }",
  "  }",
  "}",
);

/** 合起来的状态、以前的「提交状态」：`StatusState` */
const STATES = { SUCCESS: "pass", FAILURE: "fail", ERROR: "fail", PENDING: "running", EXPECTED: "running" };
/** 一项检查完了的：`CheckConclusionState`，没写的是没过 */
const CONCLUSIONS = { SUCCESS: "pass", NEUTRAL: "pass", SKIPPED: "skipped", STALE: "skipped" };

const REVIEWS = { APPROVED: "approved", CHANGES_REQUESTED: "changes", REVIEW_REQUIRED: "waiting" };

/** 评审到哪了。仓库没有要求评审的，GitHub 不给结论，照各人的看。 */
function review({ reviewDecision, reviewRequests, latestOpinionatedReviews }) {
  if (reviewDecision) return REVIEWS[reviewDecision] ?? "";
  const states = (latestOpinionatedReviews?.nodes ?? []).map((one) => one.state);
  if (states.includes("CHANGES_REQUESTED")) return "changes";
  if (reviewRequests?.totalCount) return "waiting";
  return states.includes("APPROVED") ? "approved" : "";
}

function request(one) {
  const other = one.isCrossRepository && one.headRepositoryOwner?.login;
  return {
    id: `#${one.number}`,
    title: one.title,
    url: one.url,
    state: one.state.toLowerCase(),
    draft: one.isDraft,
    source: other ? `${other}:${one.headRefName}` : one.headRefName,
    target: one.baseRefName,
    head: one.headRefOid,
    // 账号已经删了的没有
    author: one.author?.login ?? "ghost",
    updated: Date.parse(one.updatedAt),
    checks: STATES[one.commits?.nodes[0]?.commit?.statusCheckRollup?.state] ?? "none",
    review: review(one),
  };
}

function check(one) {
  if (one.__typename === "StatusContext") {
    return { name: one.context, state: STATES[one.state] ?? "running", url: one.targetUrl ?? "", ms: 0 };
  }
  const workflow = one.checkSuite?.workflowRun?.workflow?.name;
  const took = one.completedAt && one.startedAt ? Date.parse(one.completedAt) - Date.parse(one.startedAt) : 0;
  return {
    name: workflow ? `${workflow} / ${one.name}` : one.name,
    state: one.status === "COMPLETED" ? (CONCLUSIONS[one.conclusion] ?? "fail") : "running",
    url: one.detailsUrl ?? "",
    ms: Math.max(took, 0),
  };
}

/** `所有者/仓库` 拆开。 */
function split(path) {
  const at = path.lastIndexOf("/");
  return { owner: path.slice(0, at), name: path.slice(at + 1) };
}

/** 仓库那一层；看不到的说清楚。仓库在、里面有几样没权限看的，有什么算什么。 */
function repository({ data, errors }, path) {
  if (data.repository) return data.repository;
  const why = errors[0];
  if (["FORBIDDEN", "INSUFFICIENT_SCOPES"].includes(why?.type)) throw refused(why.message);
  throw fail(`仓库 ${path} 不存在，或令牌没有访问权限`, { code: codes.MISSING, en: `Repository ${path} does not exist, or the token has no access to it` });
}

async function requests({ values, repo, branch, state, limit, page }, { signal }) {
  const github = await client(values, repo.web, signal);
  const got = await github.ask(REQUESTS, {
    ...split(repo.path),
    first: limit,
    after: page || null,
    states: state ? [state.toUpperCase()] : null,
    branch: branch || null,
  });
  const { nodes, pageInfo } = repository(got, repo.path).pullRequests;
  return { requests: nodes.map(request), next: pageInfo.hasNextPage ? pageInfo.endCursor : "" };
}

async function checks({ values, repo, commits }, { signal }) {
  const github = await client(values, repo.web, signal);
  const parts = commits.map((id, at) => `c${at}: object(oid: ${JSON.stringify(id)}) { ...checks }`);
  const query = lines("query($owner: String!, $name: String!) {", "  repository(owner: $owner, name: $name) {", ...parts, "  }", "}", CHECKS);
  const got = await github.ask(query, split(repo.path));
  const found = repository(got, repo.path);
  // 看得到仓库，看不到检查：细粒度的令牌要另外勾
  const kept = got.errors.find((err) => ["FORBIDDEN", "INSUFFICIENT_SCOPES"].includes(err.type));
  if (kept && commits.every((_, at) => !found[`c${at}`]?.statusCheckRollup)) throw refused(kept.message);
  const all = commits.map((id, at) => {
    const rollup = found[`c${at}`]?.statusCheckRollup;
    const items = (rollup?.contexts?.nodes ?? []).filter(Boolean).map(check);
    return [id, { state: STATES[rollup?.state] ?? "none", items }];
  });
  return { checks: Object.fromEntries(all) };
}

async function test({ values, web }, { signal }) {
  const { data } = await (await client(values, web, signal)).ask("query { viewer { login } }");
  return { message: data.viewer.login };
}

async function create({ values, repo, source, target, title, body = "", draft = false }, { signal }) {
  const github = await client(values, repo.web, signal);
  const { owner, name } = split(repo.path);
  const path = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/pulls`;
  const { status, body: made } = await github.post(path, { title, head: source, base: target, body, draft });
  if (status === 201) {
    return {
      id: `#${made.number}`,
      title: made.title,
      url: made.html_url,
      state: "open",
      draft: made.draft === true,
      source,
      target,
      head: made.head?.sha ?? "",
      author: made.user?.login ?? "",
      updated: Date.parse(made.updated_at),
    };
  }
  const why = made.errors?.map((one) => one.message ?? one.code).join("; ") || made.message || `HTTP ${status}`;
  if (/pull request already exists/i.test(why)) throw fail("已有打开的拉取请求", { code: codes.EXISTS, en: "A pull request is already open" });
  if (status === 403) throw refused(why);
  if (status === 404) throw fail(`仓库 ${repo.path} 不存在，或令牌没有访问权限`, { code: codes.MISSING, en: `Repository ${repo.path} does not exist, or the token has no access to it` });
  throw fail(`创建失败：${why}`, { en: `Cannot create it: ${why}` });
}

module.exports = { apis };

if (require.main === module) serve({ "forge.requests": requests, "forge.checks": checks, "forge.test": test, "forge.create": create });
