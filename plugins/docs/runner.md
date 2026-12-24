# 运行环境

会话不直接在主机上运行，先包一层：在容器里、在沙盒里、限制能用多少内存。用户在新建会话、预设、定时任务里选，填几样东西。

插件把「程序＋参数」包成另一条命令，Kuai 在终端里运行包好的；程序退出了，再请插件收拾。会话照样有对话、休眠、归档后继续。

命令行：`kuai session runners` 列出有哪些，`kuai session new`、`kuai preset`、`kuai task` 用 `--runner` 指定。

外挂插件：[`docker-runner`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/docker-runner)，在 Docker、Podman 容器里运行。

## 清单

```toml
[[runner]]
id = "docker"              # 小写字母、数字、-、_
name = "Docker 容器"
name_en = "Docker container" # 界面是英文时用；不写用 name
os = ["linux"]             # 哪几种系统的主机上有；不写是都有

[[runner.field]]           # 要用户填的，写法见 settings.md
id = "image"
label = "镜像"
label_en = "Image"
example = "node:22-bookworm"
required = true
```

字段的 `kind` 不能是 `secret`：填的随会话、任务发给各端。口令、令牌写成插件的[设置](settings.md)。

## 代码

```js main.js
const os = require("node:os");
const { fail, run, serve } = require("./kuai.js");

serve({
  async "runner.wrap"({ key, values, argv, env, cwd, mounts, tty }, { signal }) {
    const { code, stderr } = await run("docker", ["version"], { signal });
    if (code !== 0) throw fail(stderr.trim());
    const { uid, gid } = os.userInfo();
    return {
      argv: [
        "docker", "run", "--rm", "--init", "--interactive", ...(tty ? ["--tty"] : []),
        "--name", `kuai-${key}`,
        "--user", `${uid}:${gid}`,
        "--workdir", cwd,
        ...mounts.flatMap(({ path, mode }) => ["--volume", `${path}:${path}:${mode}`]),
        ...Object.keys(env).flatMap((name) => ["--env", name]),
        "--entrypoint=", values.image,
        ...argv,
      ],
      label: values.image,
    };
  },

  async "runner.done"({ key }, { signal }) {
    const { code, stderr } = await run("docker", ["rm", "--force", `kuai-${key}`], { signal });
    if (code !== 0 && !/no such container/i.test(stderr)) throw fail(stderr.trim());
  },
});
```

## 消息

### `runner.wrap`

要起一个程序了，怎么包。

```json
{"jsonrpc": "2.0", "id": 2, "method": "runner.wrap", "params": {
  "key": "k3f0c9d2a1b77",
  "runner": "docker",
  "values": {"image": "node:22-bookworm"},
  "argv": ["claude", "--session-id", "c323b398-7bc2-40fc-9210-a4de57fa9f5e"],
  "env": {"HTTPS_PROXY": "http://192.0.2.7:8080"},
  "cwd": "/home/me/app",
  "mounts": [
    {"path": "/home/me/.claude", "mode": "rw", "kind": "config"},
    {"path": "/home/me/.gitconfig", "mode": "ro", "kind": "config"},
    {"path": "/home/me/app", "mode": "rw", "kind": "repo"}
  ],
  "tty": true,
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {
  "argv": [
    "docker", "run", "--rm", "--init", "--interactive", "--tty",
    "--name", "kuai-k3f0c9d2a1b77",
    "--user", "1000:1000",
    "--workdir", "/home/me/app",
    "--volume", "/home/me/.claude:/home/me/.claude:rw",
    "--volume", "/home/me/.gitconfig:/home/me/.gitconfig:ro",
    "--volume", "/home/me/app:/home/me/app:rw",
    "--env", "HTTPS_PROXY",
    "--entrypoint=", "node:22-bookworm",
    "claude", "--session-id", "c323b398-7bc2-40fc-9210-a4de57fa9f5e"
  ],
  "label": "node:22-bookworm"
}}
```

- `key` 是这一次的编号，小写字母和数字，能当容器的名字。每次启动、恢复、继续都是新的。
- `values` 是用户填的，没填的给默认值。
- `argv` 是里面运行的程序和参数。程序没写目录的照里面的 `PATH` 找。命令类的定时任务是 `["sh", "-c", "…"]`。
- `mounts` 是要带进去的目录和文件，都在。里面用一样的路径、一样的用户：程序的记录里写着路径，恢复时照它找。
  - `kind`：`repo` 仓库，`git` 工作树的主仓库的 Git 目录，`config` 程序的配置、登录和记录，Git 的用户设置，`drop` 用户发给程序的附件，`handoff` 转交过来的记录。
  - `mode`：`rw` 能改，`ro` 只读。
  - 主目录不在里面：程序要往里写临时文件的，给它一个空的。
- `env` 是要让它进得去的环境变量：配置目录、代理、用户写在命令前面的。运行包好的命令时已经设好，参数里只写名字，不写值：同一台主机上谁都看得到参数。
- `tty`：接着终端，要能交互。

回的：

- `argv` 是包好的，照用户登录 shell 的 `PATH` 找程序。把原来的 `argv` 原样放在最后：第一句话能当参数传的，Kuai 接在后面。不在最后的，等程序停在输入框再贴进去；答完就退出的程序（`claude -p`）不能用。
- `env` 是另加的环境变量，只给这一条命令。
- `label` 是给人看的一句，写在会话的详情里，不写用 `name`。
- 它要一直在前台，里面的程序退出时跟着退出，退出码一样。

### `runner.done`

程序退出了，或者没有起来：收拾掉留下的。

```json
{"jsonrpc": "2.0", "id": 3, "method": "runner.done", "params": {"key": "k3f0c9d2a1b77", "runner": "docker"}}
{"jsonrpc": "2.0", "id": 3, "result": {}}
```

- 用户关了终端、常驻进程被结束时，包好的命令没了，里面的可能还在跑：在这里结束它。
- 做完再回。报错、没回的过一会儿再叫，常驻进程重启以后也补叫，所以同一个 `key` 可能叫几次，已经没有了的也要回成功。
- `runner.wrap` 报了错的不叫；没等到它回答的照样叫。
- 包好的命令没起来（镜像没有、里面没有那个程序），几秒里就叫，不等人关终端。
- 没有要收拾的可以不做这个方法。

## 时限和出错

都是 60 秒。费时间的（下载镜像）放到包好的命令里做，进度在终端里看得到。

`runner.wrap` 报错就是没启动，`message` 原样给用户看：没有安装、没有启动、没有权限、里面没有那个程序，各写清楚怎么办。

```json
{"jsonrpc": "2.0", "id": 4, "method": "runner.wrap", "params": {
  "key": "k9a41e07c52d8",
  "runner": "docker",
  "values": {"image": "node:22-bookworm"},
  "argv": ["claude"],
  "env": {},
  "cwd": "/home/me/app",
  "mounts": [{"path": "/home/me/app", "mode": "rw", "kind": "repo"}],
  "tty": true,
  "by": {"lang": "zh-CN"}
}}
{"jsonrpc": "2.0", "id": 4, "error": {
  "code": -32000,
  "message": "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?"
}}
```

定时任务用的时候没人在场：`by` 里没有 `ask`，不能问人。

插件停用、卸载以后，用着它的会话休眠了就恢复不了，用户看到「需要插件」；重新启用以后可以。

## 限制

- 预设的命令要拆得成「变量、程序、参数」，用了管道、重定向、`$变量` 的不能选运行环境。
- 会话号由 Kuai 指定、交给程序的[启动计划](session.md#launch)。在里面用 `/clear`、`/resume` 换了对话，外面跟不上。指定不了会话号的程序照目录认，同一个目录里不要同时开两个。
- 看不到里面还有没有后台命令在跑：休眠、结束会话时一起没有。
- 不加 Kuai 的状态钩子，状态照画面和记录判断。
- 定时任务的步骤、插件带来的任务种类、工作树的准备命令在主机上运行。

## 调试

```sh
kuai plugin call . runner.wrap '{"key": "k1", "runner": "docker", "values": {"image": "node:22-bookworm"}, "argv": ["node", "--version"], "cwd": "/home/me/app", "mounts": [{"path": "/home/me/app", "mode": "rw", "kind": "repo"}], "tty": true}'
kuai plugin call . runner.done '{"key": "k1", "runner": "docker"}'
kuai plugin dev .
kuai session runners                                 # 有哪些、各要填什么
kuai session new --runner docker-runner/docker --with image=node:22-bookworm -- node
kuai preset set 工作 --runner "docker image=node:22-bookworm"
kuai plugin log docker-runner -f
```
