# shell

教 Kuai 一种 shell 的写法：往终端里敲命令时引号、变量怎么写，提示符长什么样，新建终端时能选它。Kuai 自带 sh 一类（bash、zsh、fish……）、PowerShell 和命令提示符的。

只写清单，插件的进程不用起来；只有这一种（和写了网址的[链接](link.md)）时，清单里不用写 `run`。

外挂插件：[`nushell`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/nushell)，Nushell。

## 清单

```toml
[[shell]]
id = "nu"                                # 小写字母、数字、-、_
name = "Nushell"
bins = ["nu"]                            # 命令名，不带 .exe。照它认出是这种 shell，也照它在 PATH 里找
args = ["-l"]                            # 开终端时的参数
run = ["-l", "-c", "{line}"]             # 运行一条命令
call = "^{word}"                         # 程序的路径加了引号时怎么写
quote = "single"
var = "($env.{name})"                    # 环境变量当一个参数
spaced = '$" ($env.{name})"'             # 同上，前面多一个空格
set = "$env.{name} = {value}"            # 设一个环境变量
unset = "hide-env -i {name}"             # 去掉一个环境变量
then = "; "                              # 写在一行里的两条命令用什么隔开
prompt = '^(?P<dir>[~/][^>]*)> (?P<typed>.*)$'
```

除了 `bins` 都可以不写：

| | 花括号里 | 用在哪 | 不写 |
|---|---|---|---|
| `run` | `{line}` 整条命令 | 定时任务的运行前检查，读登录 shell 的环境变量、程序的模型列表 | `["-c", "{line}"]` |
| `call` | `{word}` 加好引号的程序 | 程序的路径里有空格：不少 shell 里加了引号的只是一段字，不运行 | `{word}` |
| `quote` | | 参数里有空格、符号 | `single` |
| `var` | `{name}` 变量名 | 第一句话放在环境变量里，写在 AI 程序的参数里交给它。要能接在 `--选项=` 后面 | 等程序起来以后粘贴 |
| `spaced` | `{name}` | 同上，这家程序会把 `-` 开头的话当成选项时 | 等程序起来以后粘贴 |
| `set`、`unset` | `{name}`、`{value}`（加好引号的） | 终端开着时换了代理 | 不换，照开的时候的 |
| `then` | | 几条命令写成一行 | `; ` |
| `prompt` | | 见下面 | 不认 |

- `run` 要读得到用户的配置（登录的、交互的），环境和终端里的一样；Kuai 起它的时候不另加参数。
- `unset` 的变量不存在时不能报错。
- Windows 上第一句话一律等程序起来以后粘贴：npm 装的程序是 `.cmd`，参数还要过一遍命令提示符。
- `args`、`run` 和写进命令的几样会以用户的身份运行，启用前原样列给用户看。`bins` 里有 bash 这类自带的，也写明是取代它。

`quote`：

| 写 | 样子 | 里面有引号 |
|---|---|---|
| `single` | `'…'` | 有单引号的改写成 `"…"`，`"`、`\` 前面加 `\` |
| `double` | `"…"` | `"`、`\` 前面加 `\` |
| `posix` | `'…'` | `'` 写成 `'\''` |
| `powershell` | `'…'` | `'` 写两遍 |

`single`、`double` 里换行和控制字符写不了，带着它们的命令报错，不运行。

### 提示符

`prompt` 是正则，写法和限制同[链接](link.md#清单)。终端里一行（折开的先接好）对得上就是提示符，两个括号至少写一个：

- `(?P<dir>…)`：写着的目录。命令打出来的相对路径照它找文件。要是 `/`、`~`、盘符开头的。
- `(?P<typed>…)`：后面敲的字。按回车时记下来，是终端右边的一条刻度。

行尾的空格写不写都行。同一行最右边还有别的（Nushell 默认写着日期和时间）要写进正则，不然会当成敲的字。写得太宽，输出里的行也会当成提示符。

## 先后

- 插件写的先于自带的：`bins` 里写了 `bash`，往 bash 里敲命令就照插件的。
- 几个插件写了同一个命令名的，用先装的。
- `clients` 写了不管：各端都要认提示符。

## 消息

没有。

## 时限和出错

写错的装不上：`bins` 是空的或带路径，模板里少了花括号的那一样，正则编译不过、两个括号都没有。`kuai plugin check` 说得出是哪样。

## 调试

```sh
kuai plugin dev .
kuai session shells                                         # 列出来了没有，参数对不对
kuai session new --shell nu --cwd ~/app -- node -e 'console.log(process.argv.slice(1))' 'a b' "it's"
kuai session capture <会话>                                 # 敲进去的那一行、运行的结果
```
