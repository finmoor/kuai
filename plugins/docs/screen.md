# 画面和操作

看终端里的一屏字，说出程序现在是什么样：停在输入框、在干活、在问人。有了它，才能在对话里发话、打断、回答提问、换模型。

没有插件做这一组的程序，对话照样看得到，操作要到终端里。

外挂插件：[`codebuddy-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/codebuddy-agent)（确认框、两种面板、权限模式）、[`pi-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/pi-agent)、[`antigravity-agent`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/antigravity-agent)（选项编了号的确认框、批准计划）。随 Kuai 提供的 [`claude`](../builtin/claude)、[`codex`](../builtin/codex) 也用默认做法；[`opencode`](../builtin/opencode) 的动作交给程序的服务，由插件自己做。

## 清单

```toml
[agent]
for = "codebuddy"

[[agent.group]]
id = "screen"
ranges = [{ since = "2.191.0" }]
features = [
  { id = "view" },
  { id = "act.send", by = "default", clear = "ctrl+k backspace ctrl+u backspace delete" },
  { id = "act.interrupt", by = "default", keys = ["esc"] },
  { id = "act.answer", by = "default" },
  { id = "option:model", by = "default", open = "/model", via = ["model-scope"] },
  { id = "option:effort", by = "default", open = "/model", via = ["model-scope"] },
  { id = "option:mode", by = "default", cycle = "shift+tab", order = ["supervised", "edits", "plan", "full", "auto"] },
]
```

| 功能点 | 做什么 |
|---|---|
| `view` | 一屏字是哪种界面。别的几样都靠它 |
| `act.send` | 发话 |
| `act.interrupt` | 打断正在干的这一轮 |
| `act.push` | 把排着队的话马上交给程序，不等手上的干完（「立即发送」）。`view` 里写了 `push` 的不用声明；写 `by = "none"` 是不做 |
| `act.answer` | 回答提问、菜单 |
| `act.aside` | 旁问：顺带问一句，不打断手上的，也不进对话记录（`/btw`）。答案在对话里另有一张卡片 |
| `option:model`、`option:effort`、`option:mode`、`option:tier` | 运行中换模型、思考深度、权限模式、速度档 |

除了 `view`，动作有两种做法，写在 `by` 里：

- `default`：kuaid 照 `view` 的回答往终端里写键，每写一步重新看屏幕核对，对不上就停下。插件不用写代码，把 `view` 认全就行。怎么按见「[默认做法](#默认做法)」。
- `plugin`（不写就是它）：插件自己做，比如交给程序的服务。收到的是 `act.send`、`act.interrupt`、`act.push`、`act.answer`、`act.aside`、`option.set`。

默认做法另要写的：

| 键 | 哪个功能点 | |
|---|---|---|
| `clear` | `act.send` | 清掉输入框里没发的字，按一次清一行；清一行要按几个键的用空格隔开。光标可能停在哪一行的中间，上下左右都要清得到。不写的话框里有字就不发 |
| `keys` | `act.interrupt` | 依次按哪几个键打断，停了就不再按。不写是 `["esc"]`；要连按两下才停的写 `["esc", "esc"]` |
| `keys` | `act.push` | `view` 里没写 `push` 时按哪几个键 |
| `words` | `act.aside` | 用户以这几个词开头的话是旁问（`["/btw"]`），`plugin` 的也要写。默认做法用头一个，后面接上问的话输进去，答案照 `view` 里的 `aside` 读，读完替人关掉 |
| `again` | `act.aside` | 写 `true` 是再问一句时，程序看得到前几条的问和答 |
| `fork` | `act.aside` | 默认做法：只输 `words` 的头一个能重新打开答案的，再按哪个键把它交给子任务接着做。写了才有「交给子任务」 |
| `subs` | `act.send`、`act.interrupt` | 写 `true` 是对派出去的子任务也能做：在子任务的对话里能给它发话、停下它。`default` 的照 `view` 里的 `mates` 换过去再做；`plugin` 的参数里带着 `sub`。没写的，子任务的对话只能看 |
| `cycle` | `option:*` | 按这个键轮着换，按到 `status` 里是要的那个为止 |
| `order` | `option:*` | `cycle` 照什么先后轮，写 `caps` 里的编号，不是每个会话都轮得到的也写上。权限模式里有「完全访问」的要写：干活时 kuaid 不替人途经它 |
| `open` | `option:*` | 输入这句、回车打开面板，在面板里挪。和 `cycle` 写一个 |
| `toggle` | `option:tier` | 输入这句、回车开关一档速度，`{name}` 换成那一档名字的小写：`"/{name}"` 是 `/fast`。开着的再输一次是关掉。要看得出换没换成：`status` 里要有 `tier` |
| `via` | `option:*` | `open` 先开出来的是别的面板时，是哪几个：照指着的那一项确认，走过去 |

`view` 可以写 `colors = true`：每行带上 `style`，只变了颜色也再问一次。指着哪一项只靠颜色分得出的程序才用。

键的写法：`esc`、`enter`、`tab`、`up`、`backspace`、`delete`、`ctrl+u`、`shift+tab`、`s`。

`clear` 的几个键会一次写进去。多数程序是 `ctrl+k ctrl+u`（到了行头、行尾再按是接上隔壁一行）；CodeBuddy 一次读到挨着的几个控制键会当成文字，所以中间隔着退格。

## 代码

动作都用默认做法的，写一个 `view` 就能发话、打断。认的是下面[例子](#view)里那样的画面：输入框上下各一道线，干活时上面那道里转着圈，最下面一行写着思考深度。

```js main.js
const { serve } = require("./kuai.js");

serve({
  "session.open": () => ({}),

  view({ screen: { lines } }) {
    const rows = lines.map(({ text }) => text);
    const [top, bottom] = rows.flatMap((text, row) => (/^──.*──$/.test(text) ? [row] : [])).slice(-2);
    // 认不出就说认不出，不要猜
    if (bottom === undefined) return { screen: "unknown" };

    const typed = rows.slice(top + 1, bottom).join("\n");
    const effort = / • (\S+)$/.exec(rows.at(-1))?.[1];
    return {
      screen: "input",
      busy: /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]/.test(rows[top]) ? "yes" : "no",
      can_send: true,
      draft: typed ? { state: "text", text: typed } : { state: "empty" },
      ask: { state: "none" },
      // 输入框外面随便变，不影响往框里写字
      noise: [[0, top], [bottom + 1, rows.length - 1]],
      status: effort ? { effort } : {},
    };
  },
});
```

在问人的画面（[`ask`](#提问)）一种一种加，照着 [`pi/view.js`](https://github.com/finmoor/kuai-plugins-official/blob/main/plugins/pi-agent/view.js) 写。

## 消息

请求都带 `at`，见 [session.md](session.md#消息)。`session.open` 也来一次，`group` 是 `screen`。

### `view`

屏幕变了就问，一秒最多 4 次；程序在干活时一直在变，所以要快，不要在里面读文件、起程序。

```json
{"jsonrpc": "2.0", "id": 21, "method": "view", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "screen": {
    "rev": 8, "cols": 80, "rows": 7, "alt": true, "title": "π - app",
    "cursor": {"row": 4, "col": 2, "shown": true},
    "modes": {"paste": true, "mouse": false, "app_cursor": false},
    "lines": [
      {"text": "先看看怎么跑测试。", "at": 5},
      {"text": "", "at": 1},
      {"text": "── ⠋ Working ───────────────────────────────────────────────────────────────────", "at": 8},
      {"text": "", "at": 1},
      {"text": "────────────────────────────────────────────────────────────────────────────────", "at": 1},
      {"text": "~/app", "faint": 5, "at": 1},
      {"text": "$0.017 1.5%/500k (auto)                                                big • low", "faint": 80, "at": 7}
    ]
  }
}}
{"jsonrpc": "2.0", "id": 21, "result": {
  "noise": [[0, 2], [5, 6]],
  "screen": "input",
  "busy": "yes",
  "can_send": true,
  "draft": {"state": "empty"},
  "progress": {"secs": 12, "why": "work"},
  "ask": {"state": "none"},
  "status": {"effort": "low"}
}}
```

问的（`screen`）：

- `rev` 是第几版：字、光标、大小变了就加一；每行的 `at` 是它最后一次变在第几版。
- `lines` 正好 `rows` 行。行尾的空白去掉了；写满了折到下一行的带 `wraps`；`faint` 是行尾这么多个字是淡色的（占位提示、灰字建议都是淡色的）；`style` 是头一个看得见的字的颜色和样式，写成转义序列里的参数（`1;38;2;40;184;148`），没有特别样子的不写，清单里写了 `colors = true` 才带；`fills` 是这一行里铺着底色的几段（`[{"from": 0, "to": 120, "color": "48;2;42;42;42"}]`，按格算，满 20 格的才写），输入框没有边框、只铺底色的程序靠它认。制表符换成了空格。变体选择符、连接符、泰文印地文的元音这类叠在前一个字上的附加字符也在 `text` 里，按格数截取时不占格。
- `alt`：在备用屏里。`modes`：程序开着哪些终端模式（括号粘贴、鼠标、光标键）。`cursor` 的 `col` 按格算，宽字占两格。
- `over`：滚出屏幕顶上的几行，要了才有，见 `above`。

回的：

| | |
|---|---|
| `screen` | `input` 停在输入框（干活时也算，只要能打字）；`ask` 在问人；`terminal` 登录、设置页这类，要到终端操作；`starting` 还在启动；`unknown` 认不出 |
| `noise` | 可以随便变的行（转圈、计时、上面的内容），每段 `[从, 到]`，含两头。kuaid 写键以前要有一次还作数的回答：别的行变过就不作数了 |
| `busy` | 在不在干活：`yes`、`no`、`unknown`。被别的一屏盖住看不出的（见 `leave`）写 `unknown`，kuaid 照记录里这一轮写完没有算 |
| `only_subtasks` | 在干活的只剩派出去的子任务，程序自己停在输入框上，打断的键停不了它们：点「停止」时不按键，请用户到终端处理 |
| `can_send` | 现在发话收不收 |
| `draft` | 输入框里的字。`state`：`empty`；`text`，字放 `text`；`folded` 程序把贴进去的折成了一行摘要，摘要里写着几行的放 `lines`，写着几个字的放 `chars`（框里另外还有字的加上）；`partial` 太长、在框里滚着，只看得见末尾那一截，放 `text`；`unknown`。图片换成了记号的，几个写 `images`。敲 `!` 会换掉提示符、进入运行命令的模式的，把它写在 `text` 开头：不写时 kuaid 当成空框，贴进去的话被当命令运行 |
| `progress` | 在干活时：干了几秒 `secs`，在做什么 `why`（`work`、`compact` 压缩对话）。工具做完了才写进记录的，另给正在运行的命令、调用的工具 `what`（一行），写在「正在处理」后面 |
| `ask` | 在问什么，见「[提问](#提问)」。`state`：`present` 在问；`none` 没在问；`unknown` 看不清，上一个提问留着；`unsupported` 这个版本认不了提问。没在问要写明 `none`：不写是 `unknown` |
| `status` | 状态行上写的 `model`、`effort`、`mode`、`tier`（速度档），写 `caps` 里报的编号；没写着的不给。`tier` 也可以写名字，标准速度是 `default` |
| `panel`、`panels` | 开着的选项面板，见「[面板](#面板)」 |
| `rebind` | 看得出换了对话（在程序里新开、恢复了别的）：马上重新 `locate` |
| `above` | 提问比屏幕高，顶上滚出去了几行（最多 3000）：kuaid 把它们放进 `screen.over` 再问一次。带 `kept` 的是早先记下的，不用再对行数 |
| `folded` | 屏幕矮，提问没画全，往回翻也没有（收起了几项、框在里面自己滚、底下几行没画）：`ask` 写 `dialog`，kuaid 把终端临时改高再问一次 |
| `stretch` | 主屏上的程序，改了大小会整个重画、往回翻的记录也重写的写 `true`：`above`、`folded` 时照样临时改高。不写时只改高备用屏上的：别的重画会在记录里留下重复的几段 |
| `leave` | 只给人看的一屏（完整的对话记录、查找）盖着输入框，按哪个键退出来（几个键的用空格隔开）：发话、打断、换选项以前 kuaid 先按它。盖着几层的，一次写最上面那层的；`hint` 写是哪一层，各层要不一样 |
| `aside` | 旁问的答案盖在屏幕上，见「[旁问](#旁问)」 |
| `push` | 有话排着队，现在按什么键能马上交出去（`ctrl+x ctrl+s`，几个键的用空格隔开）：写了就有「立即发送」，照它一下一下按 |
| `mates` | 屏幕上列着主对话和派出去的子任务，选一个就看它的、跟它说话，见「[子任务](#子任务)」 |
| `later` | 程序问了、没停下来等的几题：屏幕上写着还剩几题，或者开着一题，见「[问了不等的提问](#问了不等的提问)」 |
| `ttl_ms` | 回答不是从屏幕上来的（问程序的服务）：屏幕没变，过这么多毫秒也再问一次 |
| `hint` | `terminal` 时的原因，只在 `kuai api talk.inspect` 里看得到 |

认不出就写 `unknown`，不要猜：连着 5 秒（刚启动时 20 秒）认不出，对话里会请用户到终端看。

程序启动后，回 `starting`、`unknown`（最多 20 秒）期间各端写「正在启动」。头一次回别的，kuaid 马上问一次 `locate`、`records.read`，读完才报闲着。

### 子任务

```json View
{
  "noise": [[0, 2], [5, 9]],
  "screen": "input",
  "busy": "yes",
  "can_send": true,
  "draft": {"state": "empty"},
  "ask": {"state": "none"},
  "mates": {
    "rows": [
      {"name": "main", "main": true},
      {"name": "side-android", "title": "查改动", "shown": true, "pointed": true},
      {"name": "general-purpose", "title": "查测试"}
    ],
    "nav": {"prev": "up", "next": "down", "confirm": "enter"}
  }
}
```

- `rows` 从上到下：`main` 是主对话；`shown` 是正看着的，框里的字、`busy` 都是它的；`pointed` 是指着的，没进列表时都不写。
- `name`、`title` 照屏幕上写的，和 [`records.read`](session.md#recordsread) 报的子任务对得上；太长截断的末尾是 `…`。没起名字的，`name` 是它的种类。
- `nav` 的 `prev`、`next` 在列表里挪（头一下进到列表里），`confirm` 看指着的那个。
- 正看着子任务时一定要写：不写的话，发给主对话的话会发给它。没画列表、只看得出不是主对话的，写它一行。

### 提问

`ask` 的 `state` 是 `present` 时写全：

```json AskView
{
  "state": "present",
  "mark": "1fb386a13950a843",
  "kind": "approve",
  "title": "Bash",
  "detail": "运行测试",
  "body": ["npm test"],
  "complete": true,
  "item": "c1",
  "about": "command",
  "choices": [
    {"id": "allow", "kind": "allow", "label": "Yes", "key": "1", "selected": true},
    {"id": "session", "kind": "session", "label": "Yes, and don't ask again for npm test", "key": "2", "scope": "npm test"},
    {"id": "deny", "kind": "deny", "label": "No, and tell what to do differently", "key": "3"}
  ]
}
```

- `mark`：按内容算的记号。内容没变就不变（光标挪了、指着另一项、窗口宽窄不同折行不同都不算），换了一个提问就变。
- `kind`：

| | 是什么 |
|---|---|
| `approve` | 要人批准：`title` 是工具，`detail` 是做什么，`body` 是全文（命令、对比） |
| `question` | 程序问人，几选一或多选：`title` 是问的话，`detail` 是短标题 |
| `plan` | 确认计划：`body` 是屏幕上的计划；全文另存成文件的，路径（完整的，或 `~/` 开头）写进 `file` |
| `menu` | 程序的菜单：一列选项选一个。信任目录也用它 |
| `dialog` | 别的样子的对话框：只出一个「关闭」，请人到终端操作 |

- `complete`：要做的事和每个选项会放开什么都读全了。没读全的不出选项，请人到终端看。
- `opened`：`menu`、`dialog` 里只有人自己用命令、按键才打得开的（`/usage`、`/model`）写 `true`：不算在等人，不提醒。程序自己会弹的不写。
- `item`：问的是记录里哪一条（它的 `id`），各端照那一条画命令、对比。不写的由 kuaid 照 `about` 和内容去找。同一条换了写法（窗口矮了，选项写得短）还算同一个提问。
- `about`：要批准的是什么，别的不写。定时任务的自动回答照它和记录里的那一条判断，两样都没有的等人回答。

| `about` | |
|---|---|
| `command` | 运行命令：`body` 是命令，程序照窗口宽度折开的接回一行，省略了的地方写 `…`（照两头在记录里找全文）。不在会话的目录里运行的，目录写进 `cwd` |
| `edit` | 改文件：`detail` 第一行是文件。记录里要做完才写的，改动放进 `files`，写法同记录条目 `edit` 的 `files` |
| `web` | 访问网址：`body` 写网址；程序没画网址的写它画的提示词，和记录条目的 `detail` 对 |
| `tool` | 调工具：`title` 是工具，MCP 的写 `mcp__<服务>__<工具>`；`body` 是参数，一行一个 |

- `title` 写成 `permissions`（要额外的权限）、`external_directory`（去项目外的目录）、`doom_loop`（反复做同一件事）的，问的不是做不做 `item` 那一条：各端照自己的语言问，范围写在 `detail`，定时任务不照规则替人答。
- `guess`：`body` 是照屏幕拼的，和原文可能有出入（折行的地方分不清是不是它自己换的行），或者不知道命令在哪个目录里运行。记录里也没有这一条的，定时任务不照规则替人答。
- `choices` 照屏幕上的先后。`id` 自己定；`key` 是按哪个键选它；`selected` 是指着的那一项；`checked` 勾上了；`hint` 是写在后面的说明；`current` 是现在用着的（`label` 里去掉打的勾、`(current)`）；`scope` 是「以后不再询问」放开到什么范围。
- 选项的 `kind`：`allow` 允许、`session` 本会话不再询问、`always` 一直不再询问、`deny` 拒绝、`abort` 拒绝并停下、`cancel` 关掉、`other` 别的。`question`、`plan` 里另有 `text`（指着它能自己写，`label` 是已经写的字）和 `submit`（多选的「交」）。选了要另开一屏才能写的那一项是 `other`，带 `write`：各端不列它，在题下直接写，kuaid 选它、在那一屏（有 `text`）写进去再确认。
- 有的选项没有自己的键，写 `nav`：挪动的 `prev`、`next`，确认的 `confirm`，勾选的 `toggle`。

```json AskView
{
  "state": "present",
  "mark": "8850f598ca5e0856",
  "kind": "question",
  "title": "要哪几样配料？",
  "detail": "配料",
  "complete": true,
  "choices": [
    {"id": "o1", "kind": "other", "label": "奶酪", "hint": "马苏里拉", "selected": true},
    {"id": "o2", "kind": "other", "label": "火腿", "checked": true},
    {"id": "text", "kind": "text", "label": ""},
    {"id": "submit", "kind": "submit", "label": ""},
    {"id": "cancel", "kind": "cancel", "label": "", "key": "esc"}
  ],
  "nav": {"prev": "up", "next": "down", "confirm": "enter", "toggle": "space"}
}
{
  "state": "present",
  "mark": "c0c250dc1335a208",
  "kind": "dialog",
  "title": "Select Model",
  "complete": true,
  "choices": [{"id": "cancel", "kind": "cancel", "label": "", "key": "esc"}]
}
```

几题分几页的，一页一个提问；最后问交不交的那一页写 `menu`，都答了的「交」的 `kind` 写 `submit`，kuaid 替人按。

### 问了不等的提问

有的程序问完不停下来，接着干活，题目收在输入框旁边，什么时候答都行。这种不写 `ask`：题目写进 [`records.read`](session.md#recordsread) 的 `info.later`，屏幕上的样子写进 `later`。停在输入框上时写还剩几题、按什么打开：

```json View
{
  "noise": [[0, 9]],
  "screen": "input",
  "busy": "yes",
  "can_send": true,
  "draft": {"state": "empty"},
  "ask": {"state": "none"},
  "later": {"left": 2, "next": "shift+left"}
}
```

开着一题时打的字是给它的，`screen` 写 `terminal`，`leave` 写退回去的键：

```json View
{
  "noise": [[0, 9]],
  "screen": "terminal",
  "busy": "unknown",
  "can_send": false,
  "draft": {"state": "unknown"},
  "ask": {"state": "none"},
  "leave": "shift+right",
  "later": {
    "left": 2,
    "next": "shift+left",
    "page": {
      "title": "每天几点备份？",
      "at": 1,
      "nav": {"prev": "up", "next": "down", "confirm": "enter"},
      "skip": "ctrl+]"
    }
  }
}
```

- `next`：停在输入框上时按它打开，开着一题时按它看下一题；没有下一题的不写。
- `title` 是题目，折行接回去，要和 `info.later` 里的 `text` 一样（空白不比）：照它找是哪一题。
- `at`：指着第几项，从 0 数，自己写的那一项排在选项后面。只能自己写的不写。
- `typed`：指着自己写的那一项时里面的字，写法同 `draft`。
- `skip`：按它跳过这一题。

kuaid 照它一题题打开、答，答完退回输入框。屏幕上已经没有的几题，把题目和回答当一句话发。

### 旁问

`/btw` 这类问完盖着一屏、哪也不存的，把它认出来，写 `leave`（关掉的键）和 `aside`：

```json View
{
  "screen": "terminal",
  "busy": "unknown",
  "ask": {"state": "none"},
  "leave": "esc",
  "hint": "终端里开着 /btw",
  "aside": {"ask": "刚才用的是哪个函数？", "rows": [31, 40], "left": 4, "folded": true}
}
```

- `ask` 是问的什么，折行、截断了的写看得到的。写得出就写：靠它分清是不是上一条。
- `busy`：还在答，写 `true`。
- 答案给一样：有原文的写 `text`（Markdown）；只画在屏幕上的写 `rows`（从第几行到第几行，含两头）和 `left`（左边有几格不是答案，缩进、竖线），kuaid 照样子还原成 Markdown。
- `folded`：要滚动才看得到剩下的，kuaid 把终端临时改高再读。
- `expand`：收着的，写按哪个键展开。

### 面板

换模型、思考深度的面板开着时，除了 `ask`（`dialog` 或 `menu`），另写 `panel`：

```json Panel
{
  "id": "model",
  "options": [
    {"id": "acme/big", "label": "Big", "pointed": true, "current": true, "hint": "难的活用它"},
    {"id": "acme/small", "label": "Small"},
    {"id": "more", "label": "More models…", "more": true}
  ],
  "prev": "up",
  "next": "down",
  "apply": "enter"
}
```

- `id` 是换的哪个选项：`model`、`effort`、`mode`；要先走过去的别的面板（选范围）自己起名，写进清单的 `via`。
- `options` 的 `id` 和 `caps` 里报的一样。`pointed` 是指着的，`current` 是现在用着的，`more` 是进下一层的那一项（里面是更多的值）。
- `apply` 是让指着的这一项只在这一个会话生效的键。有的程序回车是存成以后的默认，另有一个键只管这次：写那个键。
- 同一屏上还能调别的选项的（选模型时左右键调思考深度），放进 `panels`，写法一样。

用户自己打开面板时（`ask` 是 `dialog`），kuaid 把各项出成选项，让他在对话里选。

### 默认做法

kuaid 每写一步都等屏幕上出现结果：屏幕动过以后又 3 秒没动、一直没动过的 15 秒，还不是要的样子就停下，告诉用户。发话、打断、换选项以前先照 `leave` 退到输入框。要认得出的：

- **发话**：`screen` 是 `input`、`can_send`、`ask` 是 `none`。框里有字先照 `clear` 清掉，把话贴进去，等 `draft` 就是这句（空白不比；折成摘要的比行数、字数；只看得见一截的比末尾），按回车，等 `draft` 变空。最后一个词带 `@`、`$` 的，末尾是反斜杠的，补一个空格：不补时程序的候选菜单还开着，回车选的是候选。写了 `newline` 的程序，开头是 `?` 的前面也补一个：空的框里按 `?` 常是看快捷键。附的图片：[`[program]`](program.md) 写了 `attach` 的，话贴好以后一张张单独贴路径，每贴一张等 `draft` 的 `images` 多一个；没写的把路径接在话后面。
- **打断**：`busy` 是 `yes` 时依次按 `keys`，等它不是。按完还是 `yes` 的再来两遍，仍没停的报「程序未停止」。
- **子任务**：发话、打断以前照 `mates` 换到它那里，做完换回主对话。终端里正看着子任务的，对主对话做的事也先换回来。`/命令` 不发给子任务。
- **立即发送**：`busy` 是 `yes` 时按 `push`（没有的按 `keys`），等排着的几句都从 `info.queued` 里去掉（见 [session.md](session.md#recordsread)）。
- 有的程序停下来时把排着的话放回输入框：框原来空着、现在是它们的，替用户按回车。打断、立即发送都这样。
- **回答**：选项有 `key` 的按它；没有的照 `nav` 挪到 `selected` 是它，再按 `confirm`。多选的把 `checked` 对上再按 `submit` 那一项；自己写的挪到 `text` 那一项打进去。最后等 `mark` 变了。
- **换选项**：`cycle` 的一下一下按，看 `status`，转了一圈没有就报没有这一项；窗口窄、`status` 里没有这一项的，临时改宽再看，所以看不到时不写，别猜。途中会经过「完全访问」的（照 `order`），程序在干活时不换。`open` 的先清空输入框，输入那句、回车，等 `panel`（或 `panels` 里）出现要换的那个，挪到要的值，按 `apply`，等面板关掉。程序在干活时也这样换，下一次请求起生效；这时没认出面板的不按 Esc，免得打断它。

### `act.send`

往下五样只有写了由插件自己做的才会来。做完回 `{}`；报错的 `message` 给用户看。

```json
{"jsonrpc": "2.0", "id": 22, "method": "act.send", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "text": "照这张图改",
  "images": ["/home/me/.kuai/drop/paste-1225-0910.png"]
}}
{"jsonrpc": "2.0", "id": 22, "result": {}}
```

`images` 是附的图片，已经存成这台主机上的文件；没附的不写。只附了图的，`text` 是空的。发给子任务的另有 `sub`，是 `records.read` 报的编号；`act.interrupt` 也是。清单里写了 `subs = true` 才会来。

### `act.interrupt`

```json
{"jsonrpc": "2.0", "id": 23, "method": "act.interrupt", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1}
}}
{"jsonrpc": "2.0", "id": 23, "result": {}}
```

### `act.push`

排着队的话都交出去了再回；手上的停下、转到后台都行，不要丢掉它做完的。

```json
{"jsonrpc": "2.0", "id": 26, "method": "act.push", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1}
}}
{"jsonrpc": "2.0", "id": 26, "result": {}}
```

### `act.answer`

`mark`、`choice` 是 `view` 里给的那个提问、那一项的 `id`。`question` 的看 `answers`：每题一组，写选中的 `label` 和用户自己写的字。

```json
{"jsonrpc": "2.0", "id": 24, "method": "act.answer", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "mark": "1fb386a13950a843",
  "choice": "allow"
}}
{"jsonrpc": "2.0", "id": 24, "result": {}}
{"jsonrpc": "2.0", "id": 25, "method": "act.answer", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "mark": "8850f598ca5e0856",
  "choice": "",
  "answers": [["奶酪", "多放点"]]
}}
{"jsonrpc": "2.0", "id": 25, "error": {"code": -32000, "message": "该提问已结束", "data": {"en": "That question is already closed"}}}
```

拒绝时用户另写了话的，那句话随后再来一次 `act.send`。

### `act.aside`

答完了再回，最多等 5 分钟；等的时候别的动作照常来。`before` 是前几条的问和答，先问的在前。`text` 是 Markdown。

```json
{"jsonrpc": "2.0", "id": 27, "method": "act.aside", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "text": "讲细一点",
  "before": [{"ask": "刚才用的是哪个函数？", "answer": "用的是 `bucket()`。"}]
}}
{"jsonrpc": "2.0", "id": 27, "result": {"text": "它按小时分组。"}}
```

### `option.set`

```json
{"jsonrpc": "2.0", "id": 26, "method": "option.set", "params": {
  "at": {"session": "t12", "run": 1, "bind": 1, "serve": 1},
  "id": "model",
  "value": "acme/small"
}}
{"jsonrpc": "2.0", "id": 26, "result": {}}
```

`id` 是 `model`、`effort`、`mode`、`tier`，`value` 是 `caps` 里报的编号；标准速度是 `default`。

## 时限和出错

- `view` 1 秒，`act.aside` 5 分钟，别的动作 60 秒。`view` 超时、报错的当认不出，下一次再问。
- 做不了的动作（没认出来、按了没反应）对话里报原因；有别的插件能做这一组的，同时提示换一个。
- 一个会话一次只做一个动作。做完 kuaid 马上重新问 `view`、读记录。

## 调试

把各种画面开出来，一样录一份：空的输入框、有字、贴了很多行、在干活、各种提问、菜单、面板。

```sh
kuai plugin call . view - < screen.json                         # 不装：view 的参数存成文件，问一次
kuai plugin dev .
kuai plugin record t12 . ask-command --about "要人确认：运行命令"   # 存成 samples/<版本>/ask-command.json
kuai plugin check .                                             # 拿每个样本问一次 view，和样本里记的比
kuai plugin log codebuddy-agent -f                               # 问了什么、回了什么
kuai api talk.inspect '{}'                                       # 现在的 view、上一次的错
```

- 样本是 `{"about", "screen", "view"}`，`view` 是录的时候的回答：认错的改成对的。
- 公开以前去掉画面里的路径、账号。
- 窗口宽窄会折行，窄的（60 列）也录几份。
