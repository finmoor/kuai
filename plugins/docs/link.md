# 链接识别

在终端、对话和提交说明里认出一段字，点了打开一个网址，或者交给插件做：工单号、`#12`、提交号、公司内部的编号。

写了网址的由 Kuai 自己认、自己打开，插件的进程不用起来；没写的点了才问插件。

外挂插件：[`issue-links`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/issue-links)，工单号、`#12` 打开网页，提交号说明是哪次提交。

## 清单

```toml
[[link]]
id = "ticket"              # 小写字母、数字、-、_
name = "工单"
name_en = "Ticket"
pattern = '\b([A-Z][A-Z0-9]+-\d+)\b'
url = "{base}/browse/{1}"  # 不写的点了问插件，见下面
programs = ["claude"]      # 只在这几家 AI 程序的终端、对话里认；不写是哪都认

[[link]]
id = "commit"
name = "提交"
name_en = "Commit"
pattern = '\b[0-9a-f]{7,40}\b'

[[setting]]                # 网址里用到的设置
id = "base"
label = "工单系统的网址"
label_en = "Ticket system URL"
example = "https://example.atlassian.net"
```

`pattern` 是正则，写法照 Rust 的 [`regex-lite`](https://docs.rs/regex-lite/latest/regex_lite/#syntax)，用 TOML 的单引号写就不用转义反斜杠：

- 没有前后断言（`(?=…)`、`(?<!…)`）和反向引用。`\b`、`\B` 能用：`\B#(\d+)\b` 认 ` #12`，不认 `a#12`。
- `\d`、`\w`、`\b` 只管 ASCII。
- 编译不过的、对得上空字的装不上。

`url` 里花括号中能写：

| 写 | 换成 |
|---|---|
| `{0}` | 认出来的整段 |
| `{1}`、`{2}`…… | 第几个括号里的字 |
| `{设置的编号}` | 插件的设置里填的，末尾的 `/` 去掉。密码类的不行 |
| `{web}` | 当前仓库的网页首页，如 `https://github.com/acme/app`。照上游所在的远程，没有上游用 `origin` |

认出来的字换进去时会转义，`/` 照原样。只打开 `http`、`https` 的；设置没填、仓库没有网页时，那段字不算链接。

`programs` 写程序的编号，见 [AI 程序](program.md#清单)；插件自己带的程序写它在 `[program]` 里的编号。

## 代码

都写了 `url` 的不用代码，清单里也不用写 `run`。上面的 `commit` 没写，点了说明是哪次提交：

```js main.js
const { fail, run, serve } = require("./kuai.js");

serve({
  async "link.open"({ text, cwd }) {
    if (!cwd) throw fail("不知道是哪个仓库", { en: "Cannot tell which repository this is" });
    const { code, stdout } = await run("git", ["show", "--no-patch", "--no-show-signature", "--format=%s%n%an, %as%n%H", text, "--"], { cwd });
    if (code) throw fail(`此仓库中没有提交 ${text}`, { en: `No commit ${text} in this repository` });
    const [subject, who, hash] = stdout.split("\n");
    return { message: `${subject}\n${who}`, copy: hash };
  },
});
```

## 在哪认、谁先谁后

- 终端里，终端自己折成几行的接好了认，表格的格子里折开的也接；程序自己换行断开的不接。
- 对话里认正文和整段都是它的行内代码（`` `CORE-7` ``），代码块、已经是链接的不认。
- 几样叠在一起时：网址先，然后是带扩展名或行号的路径，然后是插件的，最后是别的路径。路径不存在就轮到插件的。几条规则叠在一起时，先装的插件、清单里先写的先。

## 消息

### `link.open`

点了一处没写 `url` 的链接。

```json
{"jsonrpc": "2.0", "id": 2, "method": "link.open", "params": {
  "link": "commit",
  "text": "3f9c2ab",
  "groups": [],
  "session": "t12",
  "cwd": "/home/me/app",
  "by": {"lang": "zh-CN", "client": "desktop", "ask": "f0c1a9…"}
}}
{"jsonrpc": "2.0", "id": 2, "result": {"message": "修复登录\n张三, 2026-01-05", "copy": "3f9c2ab0d1e2f3a4b5c6d7e8f90112233445566a"}}
```

- `link` 是清单里的编号；`text` 是认出来的那段字；`groups` 是各个括号里的字，从第 1 个起，没用上的是空的。Kuai 交过来之前照正则再认过一遍。
- `session`、`cwd`：在哪个会话里点的、它的目录。提交说明里点的没有 `session`，`cwd` 是仓库的目录；两样都可能没有。
- 回的和[命令](command.md#commandrun)一样：一句话、打开的网址、复制的字、打开的文件，都可以没有。

## 时限和出错

60 秒。报的错原样给用户看。

```json
{"jsonrpc": "2.0", "id": 3, "method": "link.open", "params": {"link": "commit", "text": "deadbee", "groups": [], "by": {"lang": "zh-CN", "client": "desktop"}}}
{"jsonrpc": "2.0", "id": 3, "error": {"code": -32000, "message": "不知道是哪个仓库", "data": {"en": "Cannot tell which repository this is"}}}
```

## 限制

- 对话里认出来的一直画着线。正则写得太宽，满屏都是链接：`[A-Z]+-\d+` 会认上 `UTF-8`。
- 压成一行、超过 32 KB 的文字不认。

## 调试

```sh
kuai plugin call . link.open '{"link": "commit", "text": "3f9c2ab", "groups": [], "cwd": "/home/me/app"}'
kuai plugin dev .
kuai plugin config issue-links tickets=https://example.atlassian.net/browse
kuai plugin links '修复 CORE-7，关闭 #12' --program claude   # 认出哪些、点了打开什么；认不了的写明缺什么
kuai plugin links 3f9c2ab --open            # 点一下
kuai plugin log issue-links                  # 收到什么、回了什么
```

`--program claude` 照那家程序的会话认，`--repo <目录>` 换一个仓库。
