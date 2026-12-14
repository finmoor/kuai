#!/usr/bin/env python3
"""测试用的假 Codex app-server（agent/fake_codex_tests.rs 用）。

照 `codex app-server` 走 JSON-RPC（一行一条，不带 `jsonrpc` 字段），只认测试用到的方法。按话里的词做
不同的事：

- 别的话：回一句 `echo <线程号>: <话>`
- `crash`：开始这一轮以后退出，退出码 3
- `background`：起一条后台命令（一直在跑，`thread/backgroundTerminals/list` 列得出），再回那一句

后台终端的接口（`thread/backgroundTerminals/*`）同真的：`initialize` 没开 `experimentalApi` 的回出错。

每个收到的消息原样记进 `--dir` 下的 `log.jsonl`，加上自己的进程号（`pid`），测试照它核对 kuaid 发了
什么、几个会话是不是共用一个进程。线程号 `thread-<进程号>-<序号>`；接着用（`thread/resume`）以
`missing` 开头的线程号回出错。
参数：`--dir <目录>`（必须），后面跟 `app-server`。
"""
import json
import os
import sys


def main():
    args = sys.argv[1:]
    folder = args[args.index("--dir") + 1]
    os.makedirs(folder, exist_ok=True)
    log = open(os.path.join(folder, "log.jsonl"), "a", encoding="utf-8")
    pid = os.getpid()
    started = 0
    turns = 0
    experimental = False
    # 线程号 → 在跑的后台命令（commandExecution 那一条）
    background = {}

    def send(message):
        sys.stdout.write(json.dumps(message) + "\n")
        sys.stdout.flush()

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        message = json.loads(line)
        message["pid"] = pid
        log.write(json.dumps(message, ensure_ascii=False) + "\n")
        log.flush()
        method = message.get("method")
        mid = message.get("id")
        params = message.get("params") or {}
        if method is None or mid is None:
            continue
        if method == "initialize":
            experimental = bool((params.get("capabilities") or {}).get("experimentalApi"))
            send({"id": mid, "result": {"userAgent": "kuai/0.0.1-fake (test)"}})
        elif method.startswith("thread/backgroundTerminals/") and not experimental:
            error = {"code": -32600, "message": f"{method} requires experimentalApi capability"}
            send({"id": mid, "error": error})
        elif method == "thread/backgroundTerminals/list":
            data = [
                {"itemId": item["id"], "processId": item["processId"], "command": item["command"]}
                for item in background.get(params["threadId"], [])
            ]
            send({"id": mid, "result": {"data": data, "nextCursor": None}})
        elif method == "thread/backgroundTerminals/clean":
            thread = params["threadId"]
            for item in background.pop(thread, []):
                item = dict(item, status="failed", exitCode=None)
                send({"method": "item/completed", "params": {"threadId": thread, "item": item}})
            send({"id": mid, "result": {}})
        elif method == "thread/start":
            started += 1
            thread = f"thread-{pid}-{started}"
            send({"method": "thread/started", "params": {"thread": {"id": thread}}})
            send({"id": mid, "result": {"thread": {"id": thread}, "serviceTier": None}})
        elif method == "thread/resume":
            thread = params["threadId"]
            if thread.startswith("missing"):
                error = {"code": -32600, "message": f"no rollout found for thread id {thread}"}
                send({"id": mid, "error": error})
                continue
            send({"id": mid, "result": {"thread": {"id": thread}, "serviceTier": None}})
        elif method == "thread/unsubscribe":
            send({"id": mid, "result": {"status": "unsubscribed"}})
        elif method == "model/list":
            model = {
                "id": "fake-model",
                "displayName": "Fake",
                "isDefault": True,
                "supportedReasoningEfforts": [],
                "defaultReasoningEffort": "",
            }
            send({"id": mid, "result": {"data": [model]}})
        elif method == "account/rateLimits/read":
            send({"id": mid, "result": {"rateLimits": {}}})
        elif method == "account/read":
            send({"id": mid, "result": {"account": None}})
        elif method == "skills/list":
            send({"id": mid, "result": {"data": []}})
        elif method == "config/read":
            send({"id": mid, "result": {"config": {}}})
        elif method == "turn/start":
            thread = params["threadId"]
            turns += 1
            turn = f"turn-{turns}"
            text = "".join(
                part.get("text", "") for part in params.get("input", []) if part.get("type") == "text"
            )
            send({"id": mid, "result": {"turn": {"id": turn}}})
            send({"method": "turn/started", "params": {"threadId": thread, "turn": {"id": turn}}})
            if text == "crash":
                sys.stderr.write("fake codex crashed\n")
                sys.stderr.flush()
                os._exit(3)
            if text == "background":
                command = {
                    "type": "commandExecution",
                    "id": f"exec-{pid}-{turns}",
                    "command": "sleep 600",
                    "cwd": ".",
                    "processId": str(1000 + turns),
                    "status": "inProgress",
                }
                background.setdefault(thread, []).append(command)
                send({"method": "item/started", "params": {"threadId": thread, "item": command}})
            item = {"type": "agentMessage", "id": f"msg-{pid}-{turns}", "text": f"echo {thread}: {text}"}
            send({"method": "item/started", "params": {"threadId": thread, "item": item}})
            send({"method": "item/completed", "params": {"threadId": thread, "item": item}})
            done = {"id": turn, "status": "completed"}
            send({"method": "turn/completed", "params": {"threadId": thread, "turn": done}})
        elif method == "turn/interrupt":
            send({"id": mid, "result": {}})
        else:
            send({"id": mid, "error": {"code": -32601, "message": f"unknown method {method}"}})


main()
