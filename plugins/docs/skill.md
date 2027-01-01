# 技能

插件自带的技能：启用插件后进 Kuai 的技能库，放进各家 AI 程序读取的技能目录。用户照样按程序开关；停用、卸载插件时收回。只要声明，不用另外写消息。

让用户自己搜、自己加的，做成[目录](catalog.md)。

外挂插件：[`team-kit`](https://github.com/finmoor/kuai-plugins-official/tree/main/plugins/team-kit)，一个检索团队文档的 [MCP 服务](mcp.md)，和教 AI 程序使用它的技能。

## 清单

```toml
[[skill]]
id = "release"                 # 小写字母、数字、-、_
name = "发版流程"
name_en = "Release steps"
dir = "skills/release"         # 插件目录里的一个目录，里面有 SKILL.md
```

- `os`：哪几种系统的主机上有，不写是都有。
- 技能的名称以 `SKILL.md` 开头写的 `name` 为准，只能包含小写字母、数字、`-`；没写的照目录名。

```md
---
name: release
description: 发布新版本。用户说「发版」「发布」时使用。
---

1. 运行 `npm test`，全部通过再继续。
```

- `description` 每次开始会话都会交给模型，写清楚做什么、什么时候用，一两句话。正文和同一目录里的其他文件，用到时才读。
- 一个技能最多 2000 个文件、50 MB，一个文件最多 5 MB，不能有链接。

## 消息

没有。

## 时限和出错

- 插件更新后，技能跟着换成新的；用户改过的文件不覆盖。
- 技能库里已有同名技能、内容不合要求的不放，原因写在常驻进程的日志里。
- 用户在一家程序上关掉的，停用插件再启用后仍然关着。

## 调试

```sh
kuai plugin dev .
kuai skill list
kuai skill show release
```
