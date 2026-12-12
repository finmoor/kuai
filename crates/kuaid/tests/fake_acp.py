#!/usr/bin/env python3
"""测试用的假 ACP 程序（agent/tests.rs 的「假_ACP_程序」那几个测试用）。

照 ACP v1 走 JSON-RPC：报 config options 里的模型、思考深度、模式，按话里的词做不同的事：

- `hello`：逐字回 `Hi there`
- `tool`：要运行一条命令，先问批准；批准了回 `ran`，拒绝了回 `denied`
- `slow`：说一句 `working`，等 `session/cancel` 再停
- `crash`：在标准错误写一句，退出码 3
- `switch`：自己把模型换成 m2（`config_option_update`）、模式换成 plan（`current_mode_update`）
- `images`：回收到几张图（`images=N`）
- `form`：中途提问，要一张表单（名字、语言单选、标签多选、是否公开、端口），回收到的（`accept {...}`、
  `decline`、`cancel`）；客户端没说支持的回 `no elicitation`
- `link`：中途提问，要人打开一个链接，回收到的；`link done`：发完就说做完了（`elicitation/complete`）
- `remember <词>`：记下（存在 `--dir` 目录里，程序重启也在）；`recall`：回记下的词

每个收到的消息原样记进 `--dir` 下的 `log.jsonl`，测试照它核对 kuaid 发了什么。
参数：`--dir <目录>`（必须），`--no-images`（不收图片），`--auth`（开会话要先登录：`authenticate`
`login` 登录；客户端说能在终端里登录的另列 `term`，`--dir` 下有 `authed` 文件算登录过），`--stderr-gbk`（往标准错误写一段 GBK 就退出），`--agy`（像
agy 1.5.30 那样两套设置都报：老的模型列表里深度写在名字里、老的模式，加上新的 config options）。
"""
import json
import os
import sys

args = sys.argv[1:]
DIR = args[args.index("--dir") + 1]
IMAGES = "--no-images" not in args
AUTH = "--auth" in args
AGY = "--agy" in args

if "--stderr-gbk" in args:
    # 像中文 Windows 上 cmd 说找不到程序那样往标准错误写 GBK，后面再一行，然后退出
    sys.stderr.buffer.write("'kuai-no-such' 不是内部或外部命令，也不是可运行的程序\r\n或批处理文件。\r\n"
                            .encode("gbk") + b"last line\n")
    sys.stderr.flush()
    sys.exit(1)
os.makedirs(DIR, exist_ok=True)
LOG = open(os.path.join(DIR, "log.jsonl"), "a", encoding="utf-8")

state = {
    "model": "m1",
    "effort": "low",
    "mode": "default",
}


def configs():
    return [
        {"id": "mode", "name": "Mode", "category": "mode", "type": "select",
         "currentValue": state["mode"],
         "options": [{"value": v, "name": v} for v in ["default", "accept-edits", "plan", "yolo"]]},
        {"id": "model", "name": "Model", "category": "model", "type": "select",
         "currentValue": state["model"],
         "options": [{"group": "fast", "name": "Fast",
                      "options": [{"value": "m1", "name": "Model One"}]},
                     {"group": "smart", "name": "Smart",
                      "options": [{"value": "m2", "name": "Model Two"}]}]},
        {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
         "currentValue": state["effort"],
         "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]},
    ]


AGY_MODELS = ["gemini-4-hydrogen", "gemini-4-helium"]
AGY_MODES = ["default", "accept-edits", "plan", "auto"]


def agy_state():
    if state["model"] == "m1":
        state.update(model="gemini-4-hydrogen", effort="high", mode="auto")


def agy_opened():
    """agy 1.5.30 的开会话回答：两套都报。"""
    agy_state()
    select = lambda values: [{"value": v, "name": v} for v in values]
    return {
        "models": {"currentModelId": state["model"] + "-" + state["effort"],
                   "availableModels": [{"modelId": m + "-" + e, "name": "%s (%s)" % (m, e)}
                                       for m in AGY_MODELS for e in ("low", "medium", "high")]},
        "modes": {"currentModeId": state["mode"],
                  "availableModes": [{"id": m, "name": m} for m in AGY_MODES]},
        "configOptions": [
            {"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": state["model"], "options": select(AGY_MODELS)},
            {"id": "thought_level", "name": "Thinking", "category": "thought_level",
             "type": "select", "currentValue": state["effort"],
             "options": select(["low", "medium", "high"])},
            {"id": "mode", "name": "Mode", "category": "mode", "type": "select",
             "currentValue": state["mode"], "options": select(AGY_MODES)},
        ],
    }


def opened():
    return agy_opened() if AGY else {"configOptions": configs()}


def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def reply(id, result):
    send({"jsonrpc": "2.0", "id": id, "result": result})


def update(session, body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": session, "update": body}})


def say(session, text):
    update(session, {"sessionUpdate": "agent_message_chunk",
                     "content": {"type": "text", "text": text}})


def memory_file(session):
    return os.path.join(DIR, "memory-" + session + ".txt")


def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    message = json.loads(line)
    LOG.write(json.dumps(message, ensure_ascii=False) + "\n")
    LOG.flush()
    return message


next_out = [1000]
client = {}
authed = [False]


def logged_in():
    return authed[0] or os.path.exists(os.path.join(DIR, "authed"))
sessions = [0]


def handle(message):
    """处理一条请求或通知；`session/prompt` 返回 True，交给 prompt()。"""
    method = message.get("method")
    id = message.get("id")
    params = message.get("params") or {}
    if method == "initialize":
        client.update(params.get("clientCapabilities") or {})
        methods = [{"id": "login", "name": "Log in", "description": "Run `fake login`"}]
        if (client.get("auth") or {}).get("terminal"):
            methods.append({"id": "term", "name": "Terminal", "type": "terminal", "args": ["login", "--now"]})
        reply(id, {
            "protocolVersion": 1,
            "agentInfo": {"name": "fake-acp", "title": "Fake ACP", "version": "1.2.3"},
            "authMethods": methods,
            "agentCapabilities": {
                "loadSession": True,
                "promptCapabilities": {"image": IMAGES},
                "sessionCapabilities": {"resume": {}, "close": {}},
            },
        })
    elif method == "authenticate":
        if params.get("methodId") == "login":
            authed[0] = True
            reply(id, {})
        else:
            send({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "use a terminal"}})
    elif method == "session/new":
        if AUTH and not logged_in():
            send({"jsonrpc": "2.0", "id": id,
                  "error": {"code": -32000, "message": "Authentication required"}})
            return
        sessions[0] += 1
        reply(id, dict(opened(), sessionId="fake-%d-%d" % (os.getpid(), sessions[0])))
    elif method in ("session/resume", "session/load"):
        reply(id, opened())
    elif method == "session/set_model":
        model = params["modelId"]
        state["model"], _, state["effort"] = model.rpartition("-")
        reply(id, {})
    elif method == "session/set_mode":
        state["mode"] = params["modeId"]
        reply(id, {})
    elif method == "session/close":
        reply(id, {})
    elif method == "session/set_config_option":
        key = {"mode": "mode", "model": "model", "effort": "effort",
               "thought_level": "effort"}[params["configId"]]
        state[key] = params["value"]
        reply(id, {"configOptions": agy_opened()["configOptions"] if AGY else configs()})
    elif method == "session/prompt":
        prompt(message)
    elif id is not None and method is not None:
        send({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}})


def wait_for(want):
    """读消息直到 `want(message)`；中间来的别的请求照常处理。"""
    while True:
        message = read()
        if want(message):
            return message
        handle(message)


def prompt(message):
    id = message["id"]
    params = message["params"]
    session = params["sessionId"]
    blocks = params.get("prompt") or []
    text = " ".join(b.get("text", "") for b in blocks if b.get("type") == "text")
    images = sum(1 for b in blocks if b.get("type") == "image")
    stop = "end_turn"
    if "crash" in text:
        sys.stderr.write("boom: fake agent crashed\n")
        sys.stderr.flush()
        sys.exit(3)
    elif "hello" in text:
        update(session, {"sessionUpdate": "agent_thought_chunk",
                         "content": {"type": "text", "text": "thinking"}})
        say(session, "Hi ")
        say(session, "there")
    elif "tool" in text:
        call = {"toolCallId": "call-1", "title": "ls -la", "kind": "execute", "status": "pending",
                "rawInput": {"command": "ls -la"}}
        update(session, dict(call, sessionUpdate="tool_call"))
        next_out[0] += 1
        ask = next_out[0]
        send({"jsonrpc": "2.0", "id": ask, "method": "session/request_permission",
              "params": {"sessionId": session, "toolCall": call, "options": [
                  {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                  {"optionId": "always", "name": "Always", "kind": "allow_always"},
                  {"optionId": "no", "name": "Reject", "kind": "reject_once"}]}})
        answer = wait_for(lambda m: m.get("id") == ask and "method" not in m)
        outcome = (answer.get("result") or {}).get("outcome") or {}
        allowed = outcome.get("optionId") in ("yes", "always")
        update(session, {"sessionUpdate": "tool_call_update", "toolCallId": "call-1",
                         "status": "completed" if allowed else "failed",
                         "content": [{"type": "content",
                                      "content": {"type": "text", "text": "a.txt\nb.txt"}}]})
        say(session, "ran" if allowed else "denied")
    elif "form" in text or "link" in text:
        mode = "form" if "form" in text else "url"
        if mode not in (client.get("elicitation") or {}):
            say(session, "no elicitation")
            reply(id, {"stopReason": stop})
            return
        next_out[0] += 1
        ask = next_out[0]
        params = {"sessionId": session, "mode": mode}
        if mode == "form":
            params.update(message="Set up the project", requestedSchema={
                "type": "object", "required": ["name", "lang"], "properties": {
                    "name": {"type": "string", "title": "Name"},
                    "lang": {"type": "string", "title": "Language",
                             "oneOf": [{"const": "rs", "title": "Rust"}, {"const": "py", "title": "Python"}]},
                    "tags": {"type": "array", "title": "Tags", "items": {"type": "string", "enum": ["cli", "web"]}},
                    "public": {"type": "boolean", "title": "Public"},
                    "port": {"type": "integer", "title": "Port"}}})
        else:
            params.update(message="Authorize access", elicitationId="el-1",
                          url="https://example.com/authorize")
        send({"jsonrpc": "2.0", "id": ask, "method": "elicitation/create", "params": params})
        if "done" in text:
            send({"jsonrpc": "2.0", "method": "elicitation/complete", "params": {"elicitationId": "el-1"}})
        answer = wait_for(lambda m: m.get("id") == ask and "method" not in m)
        result = answer.get("result") or {}
        action = result.get("action")
        if action == "accept" and "content" in result:
            say(session, "accept " + json.dumps(result["content"], sort_keys=True))
        else:
            say(session, str(action))
    elif "slow" in text:
        say(session, "working")
        wait_for(lambda m: m.get("method") == "session/cancel")
        stop = "cancelled"
    elif "switch" in text and AGY:
        # 只在新的那套里报：照 agy 1.5.30 的样子，老的接口的会话设置没动
        update(session, {"sessionUpdate": "config_option_update", "configOptions": [
            {"id": "model", "category": "model", "type": "select", "currentValue": "gemini-4-helium",
             "options": [{"value": m, "name": m} for m in AGY_MODELS]}]})
        say(session, "switched")
    elif "switch" in text:
        state["model"] = "m2"
        state["mode"] = "plan"
        update(session, {"sessionUpdate": "config_option_update", "configOptions": configs()})
        update(session, {"sessionUpdate": "current_mode_update", "currentModeId": "plan"})
        say(session, "switched")
    elif "images" in text:
        say(session, "images=%d" % images)
    elif "compact" in text:
        # 照规范：客户端说了支持才发提示、压缩，没说的不发
        caps = client.get("session") or {}
        if "notices" in caps:
            update(session, {"sessionUpdate": "notice", "severity": "warning",
                             "title": "Context almost full"})
        if "compaction" in caps:
            for status in ("in_progress", "completed"):
                update(session, {"sessionUpdate": "compaction_update", "compactionId": "c1",
                                 "status": status})
        say(session, "compacted")
    elif text.startswith("remember "):
        with open(memory_file(session), "w", encoding="utf-8") as f:
            f.write(text[len("remember "):].strip())
        say(session, "ok")
    elif "recall" in text:
        try:
            with open(memory_file(session), encoding="utf-8") as f:
                say(session, f.read())
        except OSError:
            say(session, "nothing")
    else:
        say(session, "?")
    reply(id, {"stopReason": stop})


while True:
    handle(read())
