# 技能和 MCP 目录

公司内部的技能、MCP 服务列成一个目录。启用插件后，它出现在「技能」「MCP」两页的「添加」里，和 skills.sh、官方 MCP 目录排在一起；用户搜到了照常添加，装到哪、给哪几家程序用由用户选。

只带固定的几个、启用插件就有的，用 [`[[skill]]`](skill.md)、[`[[mcp]]`](mcp.md)，不用写代码。

外挂插件：[`team-kit`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/team-kit)，团队文档目录里的 `catalog.json` 列出的技能和服务。

## 清单

```toml
[[catalog]]
id = "hub"                     # 小写字母、数字、-、_
name = "团队目录"               # 来源列表里的名称
name_en = "Team catalog"
kinds = ["skill", "mcp"]       # 里面有什么，至少写一样
```

## 代码

```js main.js
const { serve } = require("./kuai.js");

const SKILLS = [{ name: "release", about: "发布新版本", git: "https://git.example.com/team/skills", path: "release" }];
const SERVERS = [{
  name: "Team DB",
  about: "只读查询业务库",
  version: "1.2.0",
  site: "https://git.example.com/team/db-mcp",
  server: { command: "npx", args: ["-y", "@team/db-mcp@1.2.0"], env: { DB_TOKEN: "${DB_TOKEN}" } },
  vars: [{ name: "DB_TOKEN", about: "在内网的「令牌」页申请", secret: true }],
}];

serve({
  // 没有搜索词的是从头列
  async "catalog.search"({ kind, query = "", next, limit }) {
    const text = query.toLowerCase();
    const all = (kind === "skill" ? SKILLS : SERVERS).filter((one) => `${one.name} ${one.about}`.toLowerCase().includes(text));
    const from = Number(next ?? 0);
    const more = from + limit < all.length;
    return { items: all.slice(from, from + limit), next: more ? String(from + limit) : "" };
  },
});
```

## 消息

### `catalog.search`

用户打开这个来源、换了搜索词、点「加载更多」时问。

```json
{"jsonrpc": "2.0", "id": 2, "method": "catalog.search", "params": {
  "catalog": "hub",
  "kind": "mcp",
  "query": "db",
  "limit": 30,
  "by": {"lang": "zh-CN", "client": "desktop"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"items": [
  {
    "name": "Team DB",
    "about": "只读查询业务库",
    "version": "1.2.0",
    "site": "https://git.example.com/team/db-mcp",
    "server": {"command": "npx", "args": ["-y", "@team/db-mcp@1.2.0"], "env": {"DB_TOKEN": "${DB_TOKEN}"}},
    "vars": [{"name": "DB_TOKEN", "about": "在内网的「令牌」页申请", "secret": true}]
  }
], "next": ""}}
```

- `kind` 是 `skill` 或 `mcp`，照它只给一样。`query` 空着时没有，从头列。
- 一页最多 `limit` 个，多的不要。还有的给 `next`，接着要时原样带回来。

每一个都有 `name`、`about`，可以有 `version`、`site`（`https://` 的才显示）。另外：

| | |
|---|---|
| 技能 | `git`：所在的仓库，`https://`、`ssh://` 或 `git@…`。`path`：在它的哪个目录，不写照名称找。`name` 和 `SKILL.md` 里的一样，只能包含小写字母、数字、`-` |
| MCP 服务 | `server`：写法同 `.mcp.json` 里的一条，命令写 `command`、`args`、`env`，网址写 `url`、`headers`。版本写死，不写 `@latest` |

`vars` 是添加时要用户填的，在 `server` 里写成 `${名称}`：

| | |
|---|---|
| `name`、`about` | 名称、填写框下面的说明 |
| `value` | 默认值，可以没有；密钥的忽略 |
| `secret` | 是密钥：单独保存，不写进程序的配置 |

写得不对的不列出来，日志里写着几个。

## 时限和出错

20 秒。报的错写在列表的位置：

```json
{"jsonrpc": "2.0", "id": 3, "method": "catalog.search", "params": {"catalog": "hub", "kind": "skill", "limit": 30, "by": {"lang": "zh-CN", "client": "desktop"}}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32004, "message": "令牌已过期，请在插件设置中更新", "data": {"en": "The token has expired. Update it in the plugin settings."}}}
```

## 调试

```sh
kuai plugin call . catalog.search '{"catalog": "hub", "kind": "mcp", "query": "db", "limit": 30}'
kuai plugin dev .
kuai plugin log team-kit -f
```
