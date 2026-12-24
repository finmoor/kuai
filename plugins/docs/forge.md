# 托管平台

仓库放在哪种平台上：网页的地址怎么拼，平台上有哪些合并请求、检查过没过，怎么创建一个合并请求。Kuai 里的「在网页上查看」「创建合并请求」、合并请求的列表、提交旁边的检查结果都照它；定时任务做完了提交、开合并请求也经它。

用户给每个主机名指定一种平台，填令牌：`kuai forge set git.example.com token --forge gitlab`。`hosts` 里写了的主机名不用指定。

外挂插件：[`github`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/github)，GitHub 和 GitHub Enterprise；[`gitlab`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/gitlab)，gitlab.com 和自己搭的 GitLab。

## 清单

```toml
[[forge]]
id = "gitea"               # 小写字母、数字、-、_
name = "Gitea"
hosts = ["gitea.com"]      # 这些主机名直接认作它
request = "合并请求"         # 「合并请求」在它那里的叫法
request_en = "pull request"
commit = "{web}/commit/{id}"                       # 网页：一个提交
branch = "{web}/src/branch/{branch}"               # 一个分支
new = "{web}/compare/{target}...{source}"          # 创建合并请求
new_plain = "{web}/compare/{source}"               # 不知道目标分支时
features = ["requests", "checks", "create"]        # 除了打开网页还能做哪几样

[[forge.field]]            # 每个主机名要填的，写法见 settings.md
id = "token"
label = "访问令牌"
kind = "secret"

[[forge.field]]
id = "api"
label = "接口地址"
endpoint = true            # 改了它，令牌要重填
advanced = true
```

- 模板里能写 `{web}`（仓库首页，末尾没有 `/`）、`{owner}`、`{repo}`，和各行注释旁边用到的那几个。代进去的已经转义；问号后面的，`/` 也转义。空着的是没有这种网页。
- `features` 写了哪几样，就要做哪几个方法：`requests` 是 `forge.requests`，`checks` 是 `forge.checks`，`create` 是 `forge.create`，写了任何一样都要做 `forge.test`。一样没写的只用来拼网址，不用写 `run`，也不起进程。
- `id` 和 Kuai 自带的一样（`github`、`gitlab`、`gitee`、`gitea`、`bitbucket`）时接替它：已经指定成 GitLab 的主机名，装了插件就由插件做。
- 可带 `name_en`、`os`、`clients`、`icon`。

## 代码

合并请求的列表里没有带检查：Gitea 要一个提交一个提交地问。能一次问齐的平台写上 `checks`、`review`，见 `github`。

```js main.js
const { codes, fail, fetch, serve } = require("./kuai.js");

const CODES = { 401: codes.LOGIN, 403: codes.DENIED, 404: codes.MISSING, 409: codes.EXISTS, 429: codes.BUSY };

/** 问接口一次。`web` 是主机的或仓库的首页。 */
async function api(path, { values, web, body }, signal) {
  const root = values.api || `${new URL(web).origin}/api/v1`;
  const headers = { "content-type": "application/json" };
  if (values.token) headers.authorization = `token ${values.token}`;
  const reply = await fetch(root + path, {
    method: body ? "POST" : "GET",
    headers,
    body: JSON.stringify(body),
    signal: AbortSignal.any([signal, AbortSignal.timeout(25000)]),
  }).catch(({ message, cause }) => {
    const why = cause?.code ?? message;
    throw fail(`无法连接：${why}`, { en: `Cannot connect: ${why}` });
  });
  const said = await reply.json().catch(() => ({}));
  if (reply.ok) return said;
  throw fail(said.message ?? `HTTP ${reply.status}`, { code: CODES[reply.status] });
}

const request = (pull) => ({
  id: `#${pull.number}`,
  title: pull.title,
  url: pull.html_url,
  state: pull.merged ? "merged" : pull.state,
  draft: pull.draft,
  source: pull.head.label,
  target: pull.base.ref,
  head: pull.head.sha,
  author: pull.user.login,
  updated: Date.parse(pull.updated_at),
});

const STATES = { success: "pass", warning: "pass", pending: "running", skipped: "skipped", "": "none" };
const state = (one) => STATES[one] ?? "fail";

serve({
  "forge.requests": async ({ values, repo: { web, path }, branch, state, limit, page = "1" }, { signal }) => {
    const which = !state ? "all" : state === "open" ? "open" : "closed";
    const query = new URLSearchParams({ state: which, sort: "recentupdate", limit, page });
    const pulls = await api(`/repos/${path}/pulls?${query}`, { values, web }, signal);
    return {
      requests: pulls.map(request).filter((one) => (!branch || one.source === branch) && (!state || one.state === state)),
      next: pulls.length < limit ? undefined : String(Number(page) + 1),
    };
  },
  "forge.checks": async ({ values, repo: { web, path }, commits }, { signal }) => {
    const one = async (commit) => {
      const said = await api(`/repos/${path}/commits/${commit}/status`, { values, web }, signal);
      const items = said.statuses.map((one) => ({ name: one.context, state: state(one.status), url: one.target_url }));
      return [commit, { state: state(said.state), items }];
    };
    return { checks: Object.fromEntries(await Promise.all(commits.map(one))) };
  },
  "forge.test": async ({ values, web }, { signal }) => ({ message: (await api("/user", { values, web }, signal)).login }),
  "forge.create": async ({ values, repo: { web, path }, source, target, title, body, draft }, { signal }) => {
    const wanted = { head: source, base: target, title: draft ? `WIP: ${title}` : title, body };
    return request(await api(`/repos/${path}/pulls`, { values, web, body: wanted }, signal));
  },
});
```

## 消息

各个方法都带着：

- `forge` 是 `[[forge]]` 的 `id`；`values` 是这个主机名填的，没填的给默认值。令牌没填时，主机上有平台自己的命令行工具（`gh`、`glab`）就用它的登录，用户不用再填一遍。
- `repo` 是哪个仓库：`web` 是首页，`path` 是首页里主机名后面那一段（`组/仓库`，组可以有几层），`url` 是远程的地址，里面的账号密码已经去掉。

### `forge.requests`

列出合并请求，新的在前。

```json
{"jsonrpc": "2.0", "id": 2, "method": "forge.requests", "params": {
  "forge": "gitea",
  "values": {"token": "…"},
  "repo": {"web": "https://git.example.com/team/app", "path": "team/app", "url": "git@git.example.com:team/app.git"},
  "branch": "fix/login",
  "state": "open",
  "limit": 20,
  "by": {"lang": "zh-CN", "client": "desktop"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "requests": [{
    "id": "#12",
    "title": "登录改用手机号",
    "url": "https://git.example.com/team/app/pulls/12",
    "state": "open",
    "draft": false,
    "source": "fix/login",
    "target": "main",
    "head": "73f0d5b2c1a94e6f8d0b7a3c5e9f1d2b4a6c8e0f",
    "author": "dev-a",
    "updated": 1797870190856,
    "checks": "pass",
    "review": "approved"
  }],
  "next": "2"
}}
```

- `branch` 是只要从这个分支来的，`state` 是只要这一种；没有就是全部。
- `next` 写下一页从哪开始，自己定；用户要下一页时在 `page` 里原样带回来。没有了就不写。
- 一次取齐：检查、评审和合并请求一起问，不要每个合并请求再问一次。平台按次数限流。
- `id` 照原样显示，带着 `#`、`!`。`updated` 是 1970 年以来的毫秒数。
- `state` 是 `open`、`merged`、`closed`。`checks` 是 `head` 这个提交的检查合起来怎样，取值见下。`review` 是 `approved`（已批准）、`changes`（要求修改）、`waiting`（等待评审），不写是不用评审。
- `source`、`target` 是分支名。从别的仓库来的，`source` 写成平台的写法（`dev-b:fix/login`）。

### `forge.checks`

几个提交的检查，一次最多 50 个。

```json
{"jsonrpc": "2.0", "id": 3, "method": "forge.checks", "params": {
  "forge": "gitea",
  "values": {"token": "…"},
  "repo": {"web": "https://git.example.com/team/app", "path": "team/app", "url": "git@git.example.com:team/app.git"},
  "commits": ["73f0d5b2c1a94e6f8d0b7a3c5e9f1d2b4a6c8e0f"],
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"checks": {
  "73f0d5b2c1a94e6f8d0b7a3c5e9f1d2b4a6c8e0f": {
    "state": "fail",
    "items": [
      {"name": "build", "state": "pass", "url": "https://ci.example.com/7", "ms": 169000},
      {"name": "test", "state": "fail", "url": "https://ci.example.com/8", "ms": 42000}
    ]
  }
}}}
```

- `state` 是 `pass`、`fail`、`running`（排队、运行中）、`skipped`（没运行：跳过了、等人手动运行）；整个提交没有检查的是 `none`。
- 平台上没有的提交（还没推送）不写，或写 `none`，不要报错。
- `ms` 是用了多久，不知道的写 0。

### `forge.test`

照填的登录得了吗，用户点「测试」、保存时问。回登录的是谁。

```json
{"jsonrpc": "2.0", "id": 4, "method": "forge.test", "params": {
  "forge": "gitea",
  "values": {"token": "…"},
  "host": "git.example.com",
  "web": "https://git.example.com",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 4, "result": {"message": "dev-a"}}
```

`host` 是主机名，有端口的带着；`web` 是它的首页，没填接口地址时照它推。

### `forge.create`

创建一个合并请求。回创建好的那一个，写法同 `forge.requests` 的一条。

```json
{"jsonrpc": "2.0", "id": 5, "method": "forge.create", "params": {
  "forge": "gitea",
  "values": {"token": "…"},
  "repo": {"web": "https://git.example.com/team/app", "path": "team/app", "url": "git@git.example.com:team/app.git"},
  "source": "fix/login",
  "target": "main",
  "title": "登录改用手机号",
  "body": "验证码走短信。",
  "draft": true,
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 5, "result": {
  "id": "#13",
  "title": "登录改用手机号",
  "url": "https://git.example.com/team/app/pulls/13",
  "state": "open",
  "draft": true,
  "source": "fix/login",
  "target": "main",
  "head": "73f0d5b2c1a94e6f8d0b7a3c5e9f1d2b4a6c8e0f",
  "author": "dev-a",
  "updated": 1797870480112,
  "checks": "none",
  "review": ""
}}
```

- 来源分支已经推送，来源、目标、标题都填好了，由 kuaid 照仓库补齐。
- 定时任务、别的插件也会创建，没人在场，不要问。

## 时限和出错

- 60 秒。自己的网络请求定短一些（`github` 是 25 秒），超时才说得出原因。
- 没有令牌、令牌过期回 `-32004`，权限不够回 `-32013`：界面上写明原因，给出填令牌的按钮。前一种这个主机名都先不再问，后一种只是这个仓库的这个方法，别的照样来。仓库不存在回 `-32012`。
- 已经有打开着的合并请求回 `-32014`，kuaid 会再问一次 `forge.requests`，告诉用户是哪一个。
- 限流了回 `-32006`，`data.retry_ms` 写多久以后再来（SDK 是 `fail("…", { code: codes.BUSY, retry: 30000 })`），不知道就写 0。到时候之前 kuaid 不再来问。
- 读到的 kuaid 留 60 秒，几端同时看、来回切换不会多问；没读成的也歇 60 秒，这期间显示上次读到的和原因。用户点了刷新的马上问。
- 主机设了代理时，环境变量里有 `HTTPS_PROXY` 这些，见 [protocol.md](protocol.md#起进程)。令牌只发给填的那个地址，跟着跳转时不要带到别处去。
- `web` 照仓库的远程写的来，清单 `hosts` 里的站点总是 https。自己搭的可能是 http，服务器再跳到 https：带着令牌问之前先不带令牌问一次，跳的话改问 https，见 `github` 的 `http.js`。

```json
{"jsonrpc": "2.0", "id": 6, "method": "forge.test", "params": {
  "forge": "gitea",
  "values": {"token": "…"},
  "host": "git.example.com",
  "web": "https://git.example.com",
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 6, "error": {"code": -32004, "message": "token is expired"}}
```

## 调试

```sh
kuai plugin call . forge.test '{"forge": "gitea", "values": {"token": "…"}, "host": "git.example.com", "web": "https://git.example.com"}'
kuai plugin dev .                             # 装上；下面几句在仓库的目录里运行
kuai forge types                              # 有哪些平台、各要填什么
kuai forge set git.example.com token --forge gitea
kuai forge test git.example.com               # 登录的是谁，不行写出原因
kuai forge requests --refresh                 # 合并请求
kuai forge checks                             # HEAD 的检查
kuai forge create --draft                     # 从当前分支创建
```
