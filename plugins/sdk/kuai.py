# 写 Kuai 插件用的 SDK：一个文件，Python 3.9 以上，只用标准库。
# Copyright (c) 2026 Finn，MIT 许可（SPDX-License-Identifier: MIT），全文在 Kuai 仓库的 plugins/sdk/LICENSE。
#
# 插件装上去是整个目录拷走，所以每个插件目录里各放一份，不要改（源文件是 Kuai 仓库的 plugins/sdk/kuai.py）。
# 写法见 plugins/README.md，各条消息带什么见 plugins/docs/。
#
#   import kuai
#
#   def run(params):
#       return {"message": params["target"]["path"]}
#
#   kuai.serve({"command.run": run})
from __future__ import annotations

import inspect
import itertools
import json
import os
import queue
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import types

# 协议号：和 kuaid 的不一样就起不来
PROTOCOL = 4


class codes:
    """错误码：`raise fail("文件已损坏", code=codes.BROKEN)`。"""

    NO_METHOD = -32601  # 没有这个方法
    BAD_PARAMS = -32602  # 参数不对
    OTHER = -32000  # 别的错，不写就是它
    UNSUPPORTED = -32001  # 这个版本、这种情形不支持
    UNEXPECTED = -32002  # 程序的画面、回答不是预期的样子
    TIMEOUT = -32003  # 没等到
    LOGIN = -32004  # 没登录
    STALE = -32005  # 请求里的 `at` 过期了
    BUSY = -32006  # 正忙
    CANCELLED = -32007  # 取消了
    BROKEN = -32009  # 文件坏了，或不是说的那种格式
    TOO_BIG = -32010  # 文件太大
    LOCKED = -32011  # 文件加了密
    MISSING = -32012  # 要的那一样不存在
    DENIED = -32013  # 没有权限
    EXISTS = -32014  # 已经有了
    LIMIT = -32015  # 到了用量上限


# 设置里现在填的（清单的 `[[setting]]`）：握手时填好，改了设置 kuaid 会重起插件
settings = {}

_out = None  # 和 kuaid 说话的标准输出，`serve` 里收过来
_writing = threading.Lock()
_storing = threading.Lock()  # 数据目录里的文件一次一个人动
_numbers = itertools.count(1)
_waiting = {}  # 问出去、等着回答的：编号 → _Answer
_working = {}  # 正在做的：kuaid 的请求的编号 → Stop


class Failure(Exception):
    """给人看的错，用 `fail` 建。"""

    def __init__(self, message, code, en, retry=None):
        super().__init__(message)
        self.code = code
        self.en = en
        self.retry = retry


def fail(message, code=codes.OTHER, en=None, retry=None):
    """一个给人看的错，拿去 `raise`：`code` 见 `codes`，`en` 是英文的说法；限流了的写 `retry`，多少毫秒以后再来。"""
    return Failure(message, code, en, retry)


class Stop(threading.Event):
    """kuaid 不等了（取消、超时）就设上。做得久的在循环里 `check()`；要等的用 `wait(秒)`，等到了就停手。"""

    def check(self):
        if self.is_set():
            raise fail("已取消", codes.CANCELLED, "Canceled")


class _Answer:
    def __init__(self):
        self.came = threading.Event()
        self.message = {}


def log(*parts):
    """写一行日志：`kuai plugin log` 看得到，也进 kuaid 的日志。"""
    print(*parts, file=sys.stderr, flush=True)


def _send(message):
    line = json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False, allow_nan=False)
    # 单独的半个代理对编不成 UTF-8：换成问号，别让整条发不出去
    data = line.encode("utf-8", "replace") + b"\n"
    with _writing:
        _out.write(data)
        _out.flush()


def notify(method, params=None):
    """给 kuaid 发一条通知，不等回答。"""
    _send({"method": method, "params": params or {}})


def ask(method, params=None, timeout=10):
    """问 kuaid 一件事，最多等 `timeout` 秒；None 是一直等。"""
    if not isinstance(method, str):
        raise TypeError("ask() takes a method name; to ask the user use ask_user(by, what)")
    number, answer = next(_numbers), _Answer()
    _waiting[number] = answer
    _send({"id": number, "method": method, "params": params or {}})
    if not answer.came.wait(timeout):
        _waiting.pop(number, None)
        raise fail("Kuai 没有回答", codes.TIMEOUT, "No answer from Kuai")
    error = answer.message.get("error")
    if error:
        raise fail(error.get("message", ""), error.get("code", codes.OTHER), (error.get("data") or {}).get("en"))
    return answer.message.get("result") or {}


def sessions():
    """这台主机上现在的会话：`[{id, name, cwd, program, status}]`。"""
    return ask("host.sessions")["sessions"]


def notice(what):
    """报一件事：`{kind, title, text, title_en, text_en}`，`kind` 是清单里 `[[notice]]` 的编号。

    回有没有人收：没有渠道勾这一类的是 False，别记成报过了。
    """
    return ask("host.notice", what).get("heard") is True


class memory:
    """项目记忆，清单里要写 `[grant] memory = "read"` 或 `"write"`。`dir` 是项目里的一个目录，那个项目没开记忆时抛 `MISSING`。

    `save` 改已有的要带读到的 `rev`，不对时抛 `STALE`。
    """

    @staticmethod
    def projects():
        return ask("host.memory.projects")["projects"]

    @staticmethod
    def search(dir, query=""):
        return ask("host.memory.search", {"dir": dir, "query": query})["notes"]

    @staticmethod
    def read(dir, name):
        return ask("host.memory.read", {"dir": dir, "name": name})

    @staticmethod
    def save(dir, note):
        """`note`：`{name, about, kind, text, quote, rev}`"""
        return ask("host.memory.save", {**note, "dir": dir})

    @staticmethod
    def archive(dir, name, rev):
        ask("host.memory.archive", {"dir": dir, "name": name, "rev": rev})


def ask_user(by, what):
    """做到一半问用户：弹一个框，等他填好，回各格的值。

    `by` 是请求里带着的那个；`what` 是 `{title, text, fields, values, errors, confirm}`，`fields` 和清单里的
    字段一个写法，不写就是问他确不确定；`values` 是先填上的。他取消了、没人在场时抛 `CANCELLED`，不接就是这个
    请求也取消了。
    """
    return ask("host.ask", {**what, "ask": (by or {}).get("ask", "")}, None)["values"]


def progress(by, what):
    """做到哪了，显示给用户：`{text, done, total}`，都可以不写。`by` 是请求里带着的那个。"""
    if (by or {}).get("ask"):
        notify("host.progress", {**what, "ask": by["ask"]})


class keep:
    """插件自己的密码、令牌，存在系统的密钥库里：`get` 没存过的是 None。"""

    @staticmethod
    def get(id):
        return ask("host.keep.get", {"id": id})["value"]

    @staticmethod
    def set(id, value):
        return ask("host.keep.set", {"id": id, "value": value})

    @staticmethod
    def delete(id):
        return ask("host.keep.delete", {"id": id})


# 浏览器不肯连的端口（WHATWG Fetch 标准的 port blocking）里 1024 以上的：网页落在上面就打不开
BLOCKED = {1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, *range(6665, 6670), 6679, 6697, 10080}


def web_page(handler, height=0):
    """在本机开一个网页，给能放网页的功能点用。回 `(web, close)`：`web` 原样放进回答的 `web`，不用了调 `close()`。

    `handler` 是 `http.server.BaseHTTPRequestHandler` 的子类，`self.path` 已经去掉地址里随机的那段，是 `/`、
    `/app.js?v=1`。只听 127.0.0.1，不带那一段的一律拒绝。
    """
    import http.server
    import secrets

    key = f"/{secrets.token_hex(24)}"

    class Ours(handler):
        def parse_request(self):
            if not super().parse_request():
                return False
            if not self.path.startswith(f"{key}/"):
                self.send_error(403)
                return False
            self.path = self.path[len(key):]
            return True

        def log_request(self, *_):
            """随机的那段不写进日志。"""

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ours)
    while server.server_address[1] in BLOCKED:
        server.server_close()
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ours)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def close():
        server.shutdown()
        server.server_close()

    return {"port": server.server_address[1], "path": f"{key}/", "height": height}, close


class web_socket:
    """接下一个 WebSocket，在 `web_page` 的 `handler` 的 `do_GET` 里用：`with kuai.web_socket(self) as ws:`。

    `recv()` 等下一条消息，文字的是 str，别的是 bytes，断了是 None；`send(what)` 发一条，哪个线程都能发，断了
    抛 OSError。不是 WebSocket 的握手已经拒绝，`recv()` 直接是 None。
    """

    LIMIT = 64 << 20  # 一条消息最长这么多字节

    def __init__(self, handler):
        import base64
        import hashlib

        self._read, self._to = handler.rfile, handler.connection
        self._lock, self._open = threading.Lock(), False
        handler.close_connection = True
        key, spoken = handler.headers.get("Sec-WebSocket-Key"), handler.headers.get("Sec-WebSocket-Protocol")
        if not key or handler.headers.get("Sec-WebSocket-Version") != "13":
            handler.send_error(400)
            return
        digest = hashlib.sha1(f"{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11".encode()).digest()
        lines = ["HTTP/1.1 101 Switching Protocols", "Upgrade: websocket", "Connection: Upgrade"]
        lines.append(f"Sec-WebSocket-Accept: {base64.b64encode(digest).decode()}")
        if spoken:
            lines.append(f"Sec-WebSocket-Protocol: {spoken.split(',')[0].strip()}")
        self._to.sendall("\r\n".join([*lines, "", ""]).encode())
        self._open = True

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def recv(self):
        parts, text = [], False
        while self._open:
            try:
                first, body = self._frame(sum(map(len, parts)))
                kind = first & 15
                if kind == 9:
                    self._send(10, body)
            except (OSError, EOFError):
                break
            if kind == 8:
                break
            if kind > 2:
                continue
            if kind:
                text = kind == 1
            parts.append(body)
            if first & 128:
                whole = b"".join(parts)
                return whole.decode("utf-8", "replace") if text else whole
        self.close()
        return None

    def send(self, what):
        if not self._open:
            raise OSError("WebSocket closed")
        self._send(1 if isinstance(what, str) else 2, what.encode() if isinstance(what, str) else bytes(what))

    def close(self):
        if self._open:
            self._open = False
            try:
                self._send(8, (1000).to_bytes(2, "big"))
            except OSError:
                pass

    def _exactly(self, size):
        got = self._read.read(size)
        if len(got) < size:
            raise EOFError
        return got

    def _frame(self, before):
        first, short = self._exactly(2)
        size = short & 127
        if size > 125:
            size = int.from_bytes(self._exactly(2 if size == 126 else 8), "big")
        # 浏览器发的都蒙着
        if not short & 128 or before + size > self.LIMIT:
            raise EOFError
        mask, body = self._exactly(4), self._exactly(size)
        whole = (mask * (size // 4 + 1))[:size]
        return first, (int.from_bytes(body, "big") ^ int.from_bytes(whole, "big")).to_bytes(size, "big")

    def _send(self, kind, body):
        size = len(body)
        if size < 126:
            lead = bytes([size])
        else:
            lead = b"\x7e" + size.to_bytes(2, "big") if size < 65536 else b"\x7f" + size.to_bytes(8, "big")
        with self._lock:
            self._to.sendall(bytes([128 | kind]) + lead + body)


def _which(name, env):
    """命令的完整路径，照 PATH 找；没有是 None。不看当前目录：不然仓库里放一个 git.exe，就会被当成 git 运行。"""
    windows = os.name == "nt"
    ends = [".exe", ".com", ".cmd", ".bat"]
    if not windows or name.lower().endswith(tuple(ends)):
        ends = [""]
    folders = [""] if os.path.dirname(name) else [one for one in env.get("PATH", "").split(os.pathsep) if os.path.isabs(one)]
    for folder in folders:
        for end in ends:
            full = os.path.join(folder, os.path.expanduser(name) + end)
            if os.path.isfile(full) and os.access(full, os.X_OK):
                return full
    return None


def _batch(words):
    """`.cmd`、`.bat`（npm 装的命令都是）只能经 cmd.exe 起：各个参数加引号，在引号里也会变样的字不收。"""
    name = os.path.basename(words[0])
    for word in words:
        if any(mark in word for mark in '"%\r\n\0'):
            raise fail(f"不能传给 {name} 的参数：{word}", codes.BAD_PARAMS, f"Cannot pass this argument to {name}: {word}")
    quoted = " ".join('"' + word + "\\" * (len(word) - len(word.rstrip("\\"))) + '"' for word in words)
    return f'"{os.environ.get("ComSpec", "cmd.exe")}" /d /v:off /s /c "{quoted}"'


def _under(pid):
    """`pid` 起的程序，一层层往下。没有 `ps` 的是空的。"""
    try:
        listed = subprocess.run(["ps", "-A", "-o", "pid=", "-o", "ppid="], capture_output=True, text=True).stdout
    except OSError:
        return []
    pairs = [tuple(map(int, line.split())) for line in listed.splitlines() if len(line.split()) == 2]
    found = [pid]
    for parent in found:
        found += [child for child, of in pairs if of == parent]
    return found[1:]


def _end(process):
    """结束一个程序和它起的：只结束 cmd.exe、`sh -c`，它起的那个还在。"""
    if os.name == "nt":
        taskkill = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "taskkill.exe")
        subprocess.run([taskkill, "/pid", str(process.pid), "/t", "/f"], capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)
    else:
        for pid in [process.pid, *_under(process.pid)]:
            try:
                os.kill(pid, signal.SIGTERM)
            except OSError:
                pass  # 已经退出了
    # 收尸，不等它
    threading.Thread(target=process.wait, daemon=True).start()


def _feed(stdin, data):
    try:
        with stdin:
            stdin.write(data)
    except OSError:
        pass  # 它没读完就退出了


def run(command, args=(), stop=None, timeout=20, cwd=None, env=None, input=b""):
    """运行一个程序，回 `file`（它的完整路径）、`code`、`stdout`、`stderr`；退出码不是 0 也照回，自己看 `code`。

    没有这个程序抛 `MISSING`，`timeout` 秒里没做完抛 `TIMEOUT`。`command` 是名字或完整路径，写几个的用头一个有的；
    Windows 上 npm 装的命令也起得来。`stop` 是处理函数收到的那个，kuaid 不等了就结束它。`env` 加在现在的环境变量
    上。`input` 写进它的标准输入。`stdout`、`stderr` 是字节，要字的自己 `decode()`。
    """
    names = [command] if isinstance(command, str) else list(command)
    env = {**os.environ, **(env or {})}
    file = next(filter(None, (_which(name, env) for name in names)), None)
    if file is None:
        raise fail(f"未找到命令 {names[0]}", codes.MISSING, f"Command not found: {names[0]}")
    if cwd and not os.path.isdir(cwd):
        raise fail(f"目录不存在：{cwd}", codes.MISSING, f"No such directory: {cwd}")
    if stop:
        stop.check()
    words = [file, *map(str, args)]
    process = subprocess.Popen(
        _batch(words) if os.name == "nt" and file.lower().endswith((".cmd", ".bat")) else words,
        cwd=cwd,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    # 另起线程写：它不读的话写满了就卡在那里，超时、取消都不管用
    stdin, process.stdin = process.stdin, None
    threading.Thread(target=_feed, args=(stdin, input), daemon=True).start()
    until = time.monotonic() + timeout
    while True:
        try:
            out, err = process.communicate(timeout=0.1)
            return types.SimpleNamespace(file=file, code=process.returncode, stdout=out, stderr=err)
        except subprocess.TimeoutExpired:
            pass
        if (stop and stop.is_set()) or time.monotonic() > until:
            _end(process)
            if stop:
                stop.check()
            raise fail(f"{names[0]} 没有响应", codes.TIMEOUT, f"No response from {names[0]}")


class _View:
    """开着的一个页面、面板：`key`、`id`（清单里的编号）、`target`（面板对着的会话）、`item`（左栏选着的那一项）、
    `by`。自己要记什么就放在它上面。"""

    def __init__(self, params):
        self.key = params["key"]
        self.id = params.get("page") or params.get("panel")
        self.target = params.get("target")
        self.item = params.get("item", "")
        self.by = params.get("by")
        self._last = {}
        self._shut = None
        self._closed = threading.Event()
        self._turn = threading.Lock()  # 一件件来：先算的先发，后算的不会被盖住


class pages:
    """页面、面板：`all` 是清单里的编号 → `{"show", "actions", "every", "close"}`。

    `methods`、`on` 两样交给 `serve`：`kuai.serve({**board.methods}, on=board.on)`。

    - `show(view)`：现在该是什么样，回 `{title, side, buttons, blocks}`，或 `{web, close}`（`web_page` 回的两样）、
      `{terminal}`。打开、点了左栏、`refresh()` 时都来问它；和上次不一样的几样才发出去。
    - `actions`：按钮、表单的编号 → 函数，收 `{item, values, by}` 和 `view`，做完自动 `refresh()`。
    - `every`：开着的时候隔多少秒 `refresh()` 一次；没人看就不做。
    - `close(view)`：关了。
    """

    def __init__(self, all):
        self._all = all
        self._open = {}
        self.methods = {"view.open": self._opened, "view.select": self._select, "view.action": self._action}
        self.on = {"view.close": self._close}

    def views(self):
        """开着的几个。"""
        return list(self._open.values())

    def refresh(self, which=lambda view: True):
        """重新问一遍开着的，`which(view)` 不写就是全部。"""
        for view in self.views():
            if which(view):
                try:
                    self._again(view)
                except Exception as err:
                    _error("view.changed", err)

    def _draw(self, view):
        content = dict(self._all[view.id]["show"](view) or {})
        shut = content.pop("close", None)
        return {"item": view.item, **content}, shut

    def _again(self, view):
        with view._turn:
            # 网页、终端自己会变，不重开
            if view.key not in self._open or view._last.get("web") or view._last.get("terminal"):
                return
            content, _ = self._draw(view)
            missing = object()
            changed = {name: value for name, value in content.items() if view._last.get(name, missing) != value}
            if changed and view.key in self._open:
                notify("view.changed", {"key": view.key, **changed})
                view._last.update(content)

    def _opened(self, params):
        view = _View(params)
        if view.id not in self._all:
            raise fail(f"没有这个页面：{view.id}", codes.MISSING, f"No such page: {view.id}")
        # 这个回答发出去之前不说变了的
        view._turn.acquire()
        try:
            view._last, view._shut = self._draw(view)
        except BaseException:
            view._turn.release()
            raise
        self._open[view.key] = view
        every = self._all[view.id].get("every")
        if every:
            threading.Thread(target=self._keep, args=(view, every), daemon=True).start()
        return _After(view._last, view._turn.release)

    def _keep(self, view, every):
        while not view._closed.wait(every):
            self.refresh(lambda one: one is view)

    def _find(self, key):
        view = self._open.get(key)
        if not view:
            raise fail("页面已关闭", codes.MISSING, "The page is closed")
        return view

    def _select(self, params):
        view = self._find(params["key"])
        view.item = params["item"]
        self._again(view)
        return {"item": view.item}

    def _action(self, params):
        view = self._find(params["key"])
        action = params["action"]
        work = (self._all[view.id].get("actions") or {}).get(action)
        if not work:
            raise fail(f"没有这个操作：{action}", codes.MISSING, f"No such action: {action}")
        done = work({"item": params.get("item", ""), "values": params.get("values") or {}, "by": params.get("by")}, view)
        self.refresh()
        return done

    def _close(self, params):
        view = self._open.pop(params["key"], None)
        if not view:
            return
        view._closed.set()
        if view._shut:
            view._shut()
        close = self._all[view.id].get("close")
        if close:
            close(view)


class _After:
    """回答，和发出去以后接着做的。"""

    def __init__(self, result, then):
        self.result = result
        self.then = then


def fired(key, summary="", at=None):
    """触发器该运行了：`key` 是 `trigger.watch` 给的，`summary` 写进运行记录。盯的东西任务自己也会改的，`at` 写
    最近一次改动的时刻（1970 年以来的毫秒）：是它运行时改的就不再运行。"""
    notify("trigger.fired", {"key": key, "summary": summary, **({} if at is None else {"at": int(at)})})


def output(key, text):
    """正在做的这一步（`step.run`）的输出，接在后面。`key` 是请求里的。"""
    if text:
        notify("step.output", {"key": key, "text": text})


def trouble(key, err=None):
    """触发器盯不了了：`err` 是原因（`fail(…)`），写进任务。自己接着试，好了再叫一次，不带 `err`。"""
    notify("trigger.state", {"key": key, **({"error": _error("trigger.state", err)} if err else {})})


def dirty(at):
    """这个会话的记录变了，请 kuaid 来读。"""
    notify("records.dirty", {"at": at})


def data_dir():
    """放数据的目录，更新插件时留着。装着插件的那个目录不要写：文件变了要重新确认。"""
    here = os.path.basename(os.path.dirname(os.path.abspath(__file__)))
    path = os.environ.get("KUAI_PLUGIN_DATA") or os.path.join(tempfile.gettempdir(), f"kuai-plugin-{here}")
    os.makedirs(path, exist_ok=True)
    return path


def _patient(work):
    """文件正被别的程序占着（杀毒、同步盘、备份）的，隔一会儿再试，最多约 1 秒。"""
    for _ in range(20):
        try:
            return work()
        except PermissionError:
            time.sleep(0.05)
    return work()


def _read(path):
    with open(path, "rb") as file:
        return file.read()


def load(name, fallback=None):
    """读数据目录里的一个 JSON 文件，没有的是 `fallback`。

    内容坏了的（写到一半断电）改名成 `.broken` 留着，用上一份（`.bak`）。读不了的抛错：当成没有的话，下次 `save`
    就把原来的盖掉了。
    """
    path = os.path.join(data_dir(), name)
    with _storing:
        while True:
            try:
                text = _patient(lambda: _read(path))
            except FileNotFoundError:
                return fallback
            except OSError as err:
                raise fail(f"无法读取 {path}：{err}", en=f"Cannot read {path}: {err}") from err
            try:
                return json.loads(text)
            except ValueError as err:
                log(f"{path} 已损坏，改名为 {name}.broken：{err}")
                _patient(lambda: os.replace(path, f"{path}.broken"))
            # 上一份也坏了的，下一圈读出来再看；用过就没有了，不会一直转
            if os.path.exists(f"{path}.bak"):
                _patient(lambda: os.replace(f"{path}.bak", path))


def save(name, value):
    """存成数据目录里的一个 JSON 文件，上一份留成 `.bak`。先写到旁边再换上去：写到一半被结束，原来的还在。"""
    path = os.path.join(data_dir(), name)
    text = json.dumps(value, ensure_ascii=False).encode("utf-8", "replace")

    def write():
        with open(os.open(f"{path}.new", os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_BINARY", 0), 0o600), "wb") as file:
            file.write(text)
            file.flush()
            # 真写到盘上了再换：不然断电以后可能只剩个空文件
            os.fsync(file.fileno())

    def keep():
        try:
            _patient(lambda: shutil.copy(path, f"{path}.bak"))
        except FileNotFoundError:
            pass  # 头一次存，还没有上一份
        except OSError as err:
            log(f"无法写入 {path}.bak：{err}")  # 只是少留一份，照样存

    with _storing:
        try:
            _patient(write)
            keep()
            _patient(lambda: os.replace(f"{path}.new", path))
        except OSError as err:
            raise fail(f"无法写入 {path}：{err}", en=f"Cannot write {path}: {err}") from err


def _error(method, err):
    """错误写成协议的样子。不是 `fail` 出来的把堆栈写进日志。"""
    if isinstance(err, Failure):
        data = {**({"en": err.en} if err.en else {}), **({} if err.retry is None else {"retry_ms": err.retry})}
        return {"code": err.code, "message": str(err), **({"data": data} if data else {})}
    log(f"{method}: " + "".join(traceback.format_exception(type(err), err, err.__traceback__)).rstrip())
    return {"code": codes.OTHER, "message": str(err) or type(err).__name__}


def _own_pipes():
    """标准输入输出收归协议用，回标准输入。

    插件起的子程序继承的换成空的输入和日志：不然它的输出会混进协议，Windows 上还会卡在这边正读着的管子上。
    """
    global _out
    source = os.fdopen(os.dup(0), "rb")
    _out = os.fdopen(os.dup(1), "wb")
    nothing = os.open(os.devnull, os.O_RDONLY)
    os.dup2(nothing, 0)
    os.close(nothing)
    os.dup2(2, 1)
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="backslashreplace")
    # 顺手写的 print 也到日志里
    sys.stdout = sys.stderr
    return source


def _takes_stop(work):
    """这个函数收不收第二个参数（`Stop`）。"""
    try:
        found = inspect.signature(work).parameters.values()
    except (TypeError, ValueError):
        return False
    places = [one for one in found if one.kind in (one.POSITIONAL_ONLY, one.POSITIONAL_OR_KEYWORD)]
    return len(places) > 1 or any(one.kind == one.VAR_POSITIONAL for one in found)


def serve(methods, start=None, on=None, lanes=None, closing=None):
    """在标准输入输出上服务，一直到 kuaid 让它退出。

    - `methods`：方法名 → 函数。函数收 `params`，回答是一个 dict，没东西可回就不回；做不成抛 `fail(…)`。
      各在各的线程里跑。再收一个参数的给它 `Stop`：kuaid 不等了（取消、超时）就设上，做得久的看着它停手。
    - `start`：握手前先做的（连上什么、起本机的服务），收握手的参数，做完才算起来；抛错就是起不来，原因写进日志。
    - `on`：kuaid 发的通知，方法名 → 函数，收 `params`。
    - `closing`：kuaid 要停它了，还攒着没说、没存的在这里做完（半秒内），做完就退出。
    - `lanes`：能同时处理几个请求，多的 kuaid 排着。默认 `{"watch": 4, "act": 4}`，`act` 是做得久的那几种（见
      docs/protocol.md）；一次只做一件的写 1。
    """
    source = _own_pipes()
    listeners = on or {}
    heard = queue.Queue()

    def initialize(params):
        settings.clear()
        settings.update(params.get("settings") or {})
        if start:
            start(params)
        return {"protocol": PROTOCOL, "methods": list(methods), **({"lanes": lanes} if lanes else {})}

    works = {name: (work, _takes_stop(work)) for name, work in {**methods, "initialize": initialize}.items()}

    def answer(id, method, params, stop):
        try:
            work, takes_stop = works.get(method, (None, False))
            if work is None:
                raise fail(f"没有这个方法：{method}", codes.NO_METHOD, f"No such method: {method}")
            result = work(params, stop) if takes_stop else work(params)
            if isinstance(result, _After):
                try:
                    _send({"id": id, "result": result.result})
                finally:
                    result.then()
            else:
                _send({"id": id, "result": {} if result is None else result})
        except Exception as err:
            # 停手时抛的不是毛病，不记日志
            cancelled = stop.is_set() and not isinstance(err, Failure)
            _send({"id": id, "error": _error(method, fail("已取消", codes.CANCELLED, "Canceled") if cancelled else err)})
        finally:
            _working.pop(id, None)

    # 通知照先后一条条做
    def listen():
        while True:
            method, params = heard.get()
            try:
                listeners[method](params)
            except Exception as err:
                _error(method, err)

    def receive(message):
        id, method, params = message.get("id"), message.get("method"), message.get("params") or {}
        if method is None:
            found = _waiting.pop(id, None)
            if found:
                found.message = message
                found.came.set()
        elif id is not None:
            stop = _working[id] = Stop()
            threading.Thread(target=answer, args=(id, method, params, stop), daemon=True).start()
        elif method == "ping":
            notify("pong", {"n": params.get("n")})
        elif method == "cancel":
            stop = _working.get(params.get("id"))
            if stop:
                stop.set()
        elif method in listeners:
            heard.put((method, params))

    threading.Thread(target=listen, daemon=True).start()
    try:
        for line in source:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if isinstance(message, dict):
                receive(message)
    except (OSError, KeyboardInterrupt):
        pass
    finally:
        # kuaid 关了标准输入就是让它退出：不自己退的话开着的线程、端口会一直留着它
        try:
            if closing:
                closing()
        except Exception as err:
            _error("closing", err)
        finally:
            os._exit(0)
