# 任务步骤

定时任务运行前后各做几件事：装依赖、准备数据、提交改动、把产物传上去。用户在任务里照先后排好，Kuai 一步一步做，每一步的结果、输出、用时都记在这次运行里。

「新建工作树」「运行命令」「运行前检查」由 Kuai 自带。命令行：`kuai task kinds` 列出有哪些，`kuai task add`、`kuai task set` 用 `--before`、`--after` 指定。

外挂插件：[`git-publish`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/git-publish)，运行完提交、推送、创建合并请求。

## 清单

```toml
[[step]]
id = "port"                # 小写字母、数字、-、_
name = "分配端口"
name_en = "Pick a port"    # 界面是英文时用；不写用 name
when = ["before"]          # 能放在哪：before 运行前，after 运行后。不写是都能

[[step]]
id = "tag"
name = "添加标签"
name_en = "Add a tag"
when = ["after"]

[[step.field]]             # 每个任务要填的，写法见 settings.md
id = "prefix"
label = "标签前缀"
label_en = "Tag prefix"
default = "nightly"
```

字段的 `kind` 不能是 `secret`：每个任务填的随任务发给各端。口令、令牌写成插件的[设置](settings.md)。

## 代码

```js main.js
const net = require("node:net");
const { fail, output, run, serve } = require("./kuai.js");

const steps = {
  // 运行前：后面的步骤和运行的程序都带上 PORT
  async port() {
    const server = net.createServer();
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address();
    server.close();
    return { message: `端口 ${port}`, env: { PORT: String(port) } };
  },

  // 运行后：给运行完的提交添加标签
  async tag({ key, values, run: at }, { signal }) {
    const git = async (...args) => {
      const { code, stdout, stderr } = await run("git", ["-C", at.cwd, ...args], { signal });
      output(key, `$ git ${args.join(" ")}\n${stdout}${stderr}`);
      if (code) throw fail(stderr.trim());
      return stdout.trim();
    };
    const had = await git("tag", "--points-at", "HEAD", "--list", `${values.prefix}-*`);
    if (had) return { skip: true, message: `已有标签 ${had}` };
    const tag = `${values.prefix}-${at.id}`;
    await git("tag", tag);
    return { message: `已添加标签 ${tag}` };
  },
};

serve({
  "step.run"(params, stop) {
    const step = steps[params.step];
    return step(params, stop);
  },
});
```

## 消息

### `step.run`

做一步。运行前的，做完了才做下一步、才开始运行；运行后的，在运行成功后做：AI 程序答完这一轮、没有在问人、没有报错，命令退出码是 0。

```json
{"jsonrpc": "2.0", "id": 2, "method": "step.run", "params": {
  "key": "step-1",
  "step": "port",
  "values": {},
  "when": "before",
  "run": {
    "id": "run1797871210983",
    "task": {"id": "task1797871210001", "name": "更新依赖"},
    "repo": "/home/me/app",
    "cwd": "/home/me/app-worktrees/task-1223",
    "worktree": "/home/me/app-worktrees/task-1223",
    "branch": "task-1223",
    "base": "4f1c2d3e5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d",
    "session": "",
    "program": "",
    "conversation": "",
    "reply": "",
    "trigger": "scheduled",
    "cause": ""
  },
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"message": "端口 49152", "env": {"PORT": "49152"}}}
```

| `run` 里 | |
|---|---|
| `id`、`task` | 哪一次运行，哪个任务 |
| `repo`、`cwd` | 任务的仓库；在哪个目录里运行：新建的工作树、仓库、任务目录 |
| `worktree`、`branch`、`base` | 新建了工作树的：它的目录、分支、从哪个提交开出来的。没有的是空的 |
| `session` | 运行它的会话，运行前的还没有 |
| `program`、`conversation` | 哪家 AI 程序，它的哪个对话。命令类的没有 |
| `exit` | 命令的退出码。AI 程序的没有这一项 |
| `reply` | AI 最后一条回复的全文；命令的是最后一行输出 |
| `trigger`、`cause` | 怎么运行起来的：`scheduled` 到点、`catchup` 补运行、`manual` 手动、`event` 触发器；触发器说的原因 |

运行后的：

```json
{"jsonrpc": "2.0", "id": 3, "method": "step.run", "params": {
  "key": "step-2",
  "step": "tag",
  "values": {"prefix": "nightly"},
  "when": "after",
  "run": {
    "id": "run1797871210983",
    "task": {"id": "task1797871210001", "name": "更新依赖"},
    "repo": "/home/me/app",
    "cwd": "/home/me/app",
    "worktree": "",
    "branch": "",
    "base": "",
    "session": "t12",
    "program": "claude",
    "conversation": "5b0c6a1e-3f7d-4a52-9f0e-2f1f6f0f7a11",
    "reply": "3 个依赖已更新，测试全部通过。",
    "trigger": "scheduled",
    "cause": ""
  },
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 3, "result": {"message": "已添加标签 nightly-run1797871210983"}}
```

回答里几样都可以不写：

| | |
|---|---|
| `message` | 一句结果，显示在这一步旁边。照 `by.lang` 写 |
| `url` | 有网页可看的（合并请求、构建），显示成链接 |
| `env` | 后面的步骤和运行的程序带上的环境变量。只有运行前的看 |
| `clean` | `true` 是改动已经交出去了（推送了）：工作树里没有别的改动就删掉。不写照原来的：有新提交的留着 |
| `skip` | `true` 是不用做，原因写在 `message`。运行前的这么说，这一次就不运行，记成「已跳过」；运行后的只是这一步记成「已跳过」，接着做下一步 |

### `step.output`

插件发的通知：这一步的输出，接在后面。用户点开这一步看得到，做着的时候也看得到。

```json
{"jsonrpc": "2.0", "method": "step.output", "params": {"key": "step-2", "text": "$ git tag nightly-run1797871210983\n"}}
```

- `key` 是 `step.run` 给的。
- 一步最多留最后 256 KB。颜色这些控制序列会去掉。不要写密码、令牌。

SDK：`kuai.output(key, text)`。

## 时限和出错

10 分钟。任务被取消了会收到 `cancel`。

报错就是这一步失败：后面的步骤不再做，这次运行记成「步骤失败」，`message` 是原因。运行前的失败了，任务不运行。

```json
{"jsonrpc": "2.0", "id": 4, "method": "step.run", "params": {
  "key": "step-3",
  "step": "tag",
  "values": {"prefix": "my tag"},
  "when": "after",
  "run": {
    "id": "run1797871210983",
    "task": {"id": "task1797871210001", "name": "更新依赖"},
    "repo": "/home/me/app",
    "cwd": "/home/me/app",
    "worktree": "",
    "branch": "",
    "base": "",
    "session": "t12",
    "program": "claude",
    "conversation": "5b0c6a1e-3f7d-4a52-9f0e-2f1f6f0f7a11",
    "reply": "3 个依赖已更新，测试全部通过。",
    "trigger": "scheduled",
    "cause": ""
  },
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 4, "error": {"code": -32000, "message": "fatal: 'my tag-run1797871210983' is not a valid tag name."}}
```

- **没人在场**：`by` 里没有 `ask`，不能问人。要登录、要确认的直接报错；起的程序也一样（git 带上 `GIT_TERMINAL_PROMPT=0`、`GCM_INTERACTIVE=never`）。
- **可能重来一次**：常驻进程升级、重启时，做到一半的这一步从头再叫一次。写得能重来：先看上次做到哪了，做过的不再做。
- 几个任务的步骤可能同时做，不要共用临时文件。

## 调试

```sh
kuai plugin call . step.run '{"key": "a", "step": "tag", "values": {"prefix": "nightly"}, "when": "after", "run": {"id": "run1", "task": {"id": "t1", "name": "更新依赖"}, "cwd": "/home/me/app"}}'
kuai plugin dev .
kuai task kinds                                      # 有哪些步骤、各要填什么
kuai task set 更新依赖 --after "git-publish/publish draft=true"
kuai task run 更新依赖 --wait                         # 立即运行，等各步做完
kuai task runs 更新依赖                               # 每次运行做到哪一步
kuai task step <运行> 2                               # 第 2 步的输出
```
