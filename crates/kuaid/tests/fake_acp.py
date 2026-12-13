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
- `perms`：要批准，像 Qwen 那样同一类给几个选项（两个「总是允许」、两种拒绝），回选了哪个（`chose <编号>`）
- `plan`：要批准，两个都是「这一次允许」的选项（批准计划时 Qwen 就这样），回选了哪个
- `earlyend`：问了批准不等回答就把这一轮结束了；下一句 `answered` 回程序收到的那个回答
- `twomsg`：连着两条回复，`messageId` 不一样
- `badline`：两段回复中间往标准输出写一行不是 UTF-8 的（GBK 的警告）；`chinese`：回一句不转义的中文
- `compact`：压缩对话（客户端说了支持才发）；话里再带 `summary` 的一块一块带上留下的摘要
- `started`：回开会话时（`--ask-at-start`）问到的回答
- `remember <词>`：记下（存在 `--dir` 目录里，程序重启也在）；`recall`：回记下的词
- `faildata`：这一轮回错误，`message` 只说 `Internal error`，原因在 `data.details`（Qwen Code 这样）

每个收到的消息原样记进 `--dir` 下的 `log.jsonl`，测试照它核对 kuaid 发了什么。
参数：`--dir <目录>`（必须），`--no-images`（不收图片），`--auth`（开会话要先登录：`authenticate`
`login` 登录；客户端说能在终端里登录的另列 `term`，启动时 `--dir` 下有 `authed` 文件算登录过：像真
程序那样只在启动时读一次，在终端里登录完要重新启动才认），`--quota`（换模型回 -32000「额度不够」，
和要先登录是同一个错误号），`--levels`（像 OpenCode 那样每个模型能选的思考深度不一样：m1 是
low、high，m2 是 medium、max，多一个不能选深度的 m3，换到它时深度那一项不报；设一个现在的模型
没有的档回 -32602），`--bad-handshake`（握手的回答前面先往标准输出写一行不是 UTF-8 的），`--resume-null`（`sessionCapabilities.resume`
报成 null：不支持），`--stderr-gbk`（往标准错误写一段 GBK 就退出），`--agy`（像
agy 1.5.30 那样两套设置都报：老的模型列表里深度写在名字里、老的模式，加上新的 config options；再加
`--agy-bare` 是开会话的回答里不报老的模式，`session/set_mode` 照认；再加 `--agy-yolo` 是老的模式里
多列一个 `yolo`），`--ask-at-start`（开会话时先问人一张表单，不属于哪个会话、带的是 `requestId`，等到
回答才回开会话的请求；`--ask-at-start-link` 问的是打开一个链接，`--ask-at-start-odd` 用一个客户端没说
支持的模式问）。
"""
import json
import os
import sys

args = sys.argv[1:]
DIR = args[args.index("--dir") + 1]
IMAGES = "--no-images" not in args
AUTH = "--auth" in args
AGY = "--agy" in args
AGY_BARE = "--agy-bare" in args
AGY_YOLO = "--agy-yolo" in args
QUOTA = "--quota" in args
LEVELS = "--levels" in args
# 一行不是 UTF-8 的输出：中文 Windows 上程序用系统编码写的警告
BAD_LINE = "警告：配置文件已过期".encode("gbk") + b"\n"
# `--levels` 时每个模型能选的思考深度
MODEL_LEVELS = {"m1": ["low", "high"], "m2": ["medium", "max"], "m3": []}

if "--stderr-gbk" in args:
    # 像中文 Windows 上 cmd 说找不到程序那样往标准错误写 GBK，后面再一行，然后退出
    sys.stderr.buffer.write("'kuai-no-such' 不是内部或外部命令，也不是可运行的程序\r\n或批处理文件。\r\n"
                            .encode("gbk") + b"last line\n")
    sys.stderr.flush()
    sys.exit(1)
os.makedirs(DIR, exist_ok=True)
LOG = open(os.path.join(DIR, "log.jsonl"), "a", encoding="utf-8")
# 登录过没有只在启动时看一次
AUTHED_AT_START = os.path.exists(os.path.join(DIR, "authed"))

state = {
    "model": "m1",
    "effort": "low",
    "mode": "default",
}


def levels():
    """现在的模型能选的思考深度。"""
    return MODEL_LEVELS[state["model"]] if LEVELS else ["low", "high"]


def configs():
    smart = [{"value": "m2", "name": "Model Two"}]
    if LEVELS:
        smart.append({"value": "m3", "name": "Model Three"})
    options = [
        {"id": "mode", "name": "Mode", "category": "mode", "type": "select",
         "currentValue": state["mode"],
         "options": [{"value": v, "name": v} for v in ["default", "accept-edits", "plan", "yolo"]]},
        {"id": "model", "name": "Model", "category": "model", "type": "select",
         "currentValue": state["model"],
         "options": [{"group": "fast", "name": "Fast",
                      "options": [{"value": "m1", "name": "Model One"}]},
                     {"group": "smart", "name": "Smart", "options": smart}]},
    ]
    # 不能选深度的模型：这一项干脆不报（OpenCode 就是这样）
    if levels():
        options.append(
            {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
             "currentValue": state["effort"],
             "options": [{"value": v, "name": v.capitalize()} for v in levels()]})
    return options


AGY_MODELS = ["gemini-4-hydrogen", "gemini-4-helium"]
AGY_MODES = ["default", "accept-edits", "plan", "auto"]


def agy_state():
    if state["model"] == "m1":
        state.update(model="gemini-4-hydrogen", effort="high", mode="auto")


def agy_opened():
    """agy 1.5.30 的开会话回答：两套都报。"""
    agy_state()
    select = lambda values: [{"value": v, "name": v} for v in values]
    models = {"currentModelId": state["model"] + "-" + state["effort"],
              "availableModels": [{"modelId": m + "-" + e, "name": "%s (%s)" % (m, e)}
                                  for m in AGY_MODELS for e in ("low", "medium", "high")]}
    if AGY_BARE:
        return {"models": models}
    modes = AGY_MODES + (["yolo"] if AGY_YOLO else [])
    return {
        "models": models,
        "modes": {"currentModeId": state["mode"],
                  "availableModes": [{"id": m, "name": m} for m in modes]},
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


def send(obj, ascii=True):
    sys.stdout.buffer.write((json.dumps(obj, ensure_ascii=ascii) + "\n").encode("utf-8"))
    sys.stdout.buffer.flush()


def bad_line():
    sys.stdout.buffer.write(BAD_LINE)
    sys.stdout.buffer.flush()


def reply(id, result):
    send({"jsonrpc": "2.0", "id": id, "result": result})


def update(session, body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": session, "update": body}})


def say(session, text, message=None):
    body = {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}
    if message:
        body["messageId"] = message
    update(session, body)


def ask_permission(session, call, options):
    """发一个批准请求，返回它的编号。"""
    update(session, dict(call, sessionUpdate="tool_call"))
    next_out[0] += 1
    send({"jsonrpc": "2.0", "id": next_out[0], "method": "session/request_permission",
          "params": {"sessionId": session, "toolCall": call, "options": [
              {"optionId": id, "name": name, "kind": kind} for id, name, kind in options]}})
    return next_out[0]


def chosen(answer):
    """批准请求的回答里选的：选项编号，取消的是 `cancelled`。"""
    outcome = (answer.get("result") or {}).get("outcome") or {}
    return outcome.get("optionId") or outcome.get("outcome")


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
# `earlyend` 问了没等的那个批准请求：(编号, 后来收到的回答)
early = {"ask": None, "answer": None}
# 开会话时问到的回答（`--ask-at-start`）
start_answer = [None]


def elicitation(scope, mode):
    """`elicitation/create` 的参数：`scope` 是它属于谁（`sessionId` 或 `requestId`）。"""
    params = dict(scope, mode=mode)
    if mode == "form":
        params.update(message="Set up the project", requestedSchema={
            "type": "object", "required": ["name", "lang"], "properties": {
                "name": {"type": "string", "title": "Name"},
                "lang": {"type": "string", "title": "Language",
                         "oneOf": [{"const": "rs", "title": "Rust"}, {"const": "py", "title": "Python"}]},
                "tags": {"type": "array", "title": "Tags", "items": {"type": "string", "enum": ["cli", "web"]}},
                "public": {"type": "boolean", "title": "Public"},
                "port": {"type": "integer", "title": "Port"}}})
    elif mode == "url":
        params.update(message="Authorize access", elicitationId="el-1",
                      url="https://example.com/authorize")
    else:
        params.update(message="Something new")
    return params


def answered(answer):
    """提问的回答 → 一句话：`accept {...}`、`decline`、`cancel`，报错的是 `error <错误号>`。"""
    if "error" in answer:
        return "error %s" % answer["error"].get("code")
    result = answer.get("result") or {}
    action = result.get("action")
    if action == "accept" and "content" in result:
        return "accept " + json.dumps(result["content"], sort_keys=True)
    return str(action)


def ask_at_start(request):
    """开会话时问人（不属于哪个会话）：等到回答再往下。"""
    mode = ("url" if "--ask-at-start-link" in args else
            "_new" if "--ask-at-start-odd" in args else "form")
    if mode in ("form", "url") and mode not in (client.get("elicitation") or {}):
        start_answer[0] = "no elicitation"
        return
    next_out[0] += 1
    ask = next_out[0]
    send({"jsonrpc": "2.0", "id": ask, "method": "elicitation/create",
          "params": elicitation({"requestId": request}, mode)})
    start_answer[0] = answered(wait_for(lambda m: m.get("id") == ask and "method" not in m))
authed = [False]


def logged_in():
    return authed[0] or AUTHED_AT_START
sessions = [0]


def handle(message):
    """处理一条请求或通知；`session/prompt` 返回 True，交给 prompt()。"""
    method = message.get("method")
    id = message.get("id")
    params = message.get("params") or {}
    if id is not None and method is None and id == early["ask"]:
        early["answer"] = chosen(message)
    elif method == "initialize":
        client.update(params.get("clientCapabilities") or {})
        if "--bad-handshake" in args:
            bad_line()
        methods = [{"id": "login", "name": "Log in", "description": "Run `fake login`"}]
        if (client.get("auth") or {}).get("terminal"):
            methods.append({"id": "term", "name": "Terminal", "type": "terminal",
                            "args": ["login", "--now"], "env": {"FAKE_LOGIN": "1"}})
        reply(id, {
            "protocolVersion": 1,
            "agentInfo": {"name": "fake-acp", "title": "Fake ACP", "version": "1.2.3"},
            "authMethods": methods,
            "agentCapabilities": {
                "loadSession": True,
                "promptCapabilities": {"image": IMAGES},
                "sessionCapabilities": {
                    "resume": None if "--resume-null" in args else {}, "close": {}},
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
        if any(arg.startswith("--ask-at-start") for arg in args) and start_answer[0] is None:
            ask_at_start(id)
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
    elif method == "session/set_config_option" and QUOTA and params["configId"] == "model":
        send({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "quota exceeded"}})
    elif method == "session/set_config_option":
        key = {"mode": "mode", "model": "model", "effort": "effort",
               "thought_level": "effort"}[params["configId"]]
        if LEVELS and key == "effort" and params["value"] not in levels():
            send({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "Invalid params"}})
            return
        state[key] = params["value"]
        # 换了模型：原来的深度新模型没有的，换成新模型的第一档
        if LEVELS and key == "model" and state["effort"] not in levels():
            state["effort"] = (levels() or [""])[0]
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
    elif "perms" in text:
        call = {"toolCallId": "call-p", "title": "touch a.txt", "kind": "execute",
                "status": "pending", "rawInput": {"command": "touch a.txt"}}
        ask = ask_permission(session, call, [
            ("always-project", "Always allow in this project: touch *", "allow_always"),
            ("always-user", "Always allow for this user: touch *", "allow_always"),
            ("once", "Allow", "allow_once"),
            ("no", "Reject", "reject_once"),
            ("never", "Reject and never ask again", "reject_always")])
        answer = wait_for(lambda m: m.get("id") == ask and "method" not in m)
        say(session, "chose %s" % chosen(answer))
    elif "plan" in text:
        call = {"toolCallId": "call-plan", "title": "Ready to code?", "kind": "switch_mode",
                "status": "pending"}
        ask = ask_permission(session, call, [
            ("auto", "Yes, and auto-accept edits", "allow_once"),
            ("manual", "Yes, and manually approve edits", "allow_once"),
            ("keep", "No, keep planning", "reject_once")])
        answer = wait_for(lambda m: m.get("id") == ask and "method" not in m)
        say(session, "chose %s" % chosen(answer))
    elif "earlyend" in text:
        call = {"toolCallId": "call-e", "title": "rm x", "kind": "execute", "status": "pending"}
        early["ask"] = ask_permission(session, call, [
            ("y", "Yes", "allow_once"), ("n", "No", "reject_once")])
        early["answer"] = None
        say(session, "gave up waiting")
    elif "answered" in text:
        say(session, "answer=%s" % early["answer"])
    elif "twomsg" in text:
        say(session, "First answer.", "msg-1")
        say(session, "Second answer.", "msg-2")
    elif "badline" in text:
        say(session, "before ")
        bad_line()
        say(session, "after")
    elif "chinese" in text:
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": session, "update": {
                  "sessionUpdate": "agent_message_chunk",
                  "content": {"type": "text", "text": "你好，世界"}}}}, ascii=False)
    elif "form" in text or "link" in text:
        mode = "form" if "form" in text else "url"
        if mode not in (client.get("elicitation") or {}):
            say(session, "no elicitation")
            reply(id, {"stopReason": stop})
            return
        next_out[0] += 1
        ask = next_out[0]
        send({"jsonrpc": "2.0", "id": ask, "method": "elicitation/create",
              "params": elicitation({"sessionId": session}, mode)})
        if "done" in text:
            send({"jsonrpc": "2.0", "method": "elicitation/complete", "params": {"elicitationId": "el-1"}})
        say(session, answered(wait_for(lambda m: m.get("id") == ask and "method" not in m)))
    elif "started" in text:
        say(session, "start=%s" % start_answer[0])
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
            update(session, {"sessionUpdate": "compaction_update", "compactionId": "c1",
                             "status": "in_progress"})
            if "summary" in text:
                for part in ("Kept the plan ", "and the open questions."):
                    update(session, {"sessionUpdate": "compaction_summary_chunk", "compactionId": "c1",
                                     "content": {"type": "text", "text": part}})
            update(session, {"sessionUpdate": "compaction_update", "compactionId": "c1",
                             "status": "completed"})
        say(session, "compacted")
    elif "faildata" in text:
        send({"jsonrpc": "2.0", "id": id, "error": {
            "code": -32603, "message": "Internal error",
            "data": {"details": "401 invalid access token or token expired"}}})
        return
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
