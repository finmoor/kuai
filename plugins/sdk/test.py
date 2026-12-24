# python plugins/sdk/test.py
import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

import kuai

HERE = os.path.dirname(os.path.abspath(__file__))
HELLO = {"protocol": 4, "kuaid": "0.0.0", "os": "linux"}


class Plugin:
    """起一个用 SDK 写的插件（`source` 是它的代码），站在 kuaid 那一头和它说话。"""

    def __init__(self, source, env=None, args=None, cwd=None):
        code = f"import sys\nsys.path.insert(0, {HERE!r})\nimport kuai\n{source}"
        self.child = subprocess.Popen(
            args or [sys.executable, "-B", "-c", code],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env={**os.environ, **(env or {})},
            cwd=cwd,
        )
        self.got = []
        self.came = threading.Condition()
        self.said = []
        self.number = 0
        for work in (self._read, self._listen):
            threading.Thread(target=work, daemon=True).start()

    def _read(self):
        for line in self.child.stdout:
            with self.came:
                self.got.append(json.loads(line))
                self.came.notify_all()

    def _listen(self):
        for line in self.child.stderr:
            self.said.append(line.decode("utf-8"))

    def next(self, wants, timeout=20):
        end = time.monotonic() + timeout
        with self.came:
            while True:
                for at, message in enumerate(self.got):
                    if wants(message):
                        return self.got.pop(at)
                left = end - time.monotonic()
                if left <= 0:
                    raise AssertionError(f"没等到；收到的：{self.got}，日志：{self.log()}")
                self.came.wait(left)

    def asked(self, method):
        return self.next(lambda message: message.get("method") == method)

    def reply(self, id):
        return self.next(lambda message: message.get("id") == id and "method" not in message)

    def write(self, data):
        self.child.stdin.write(data)
        self.child.stdin.flush()

    def send(self, message):
        self.write(json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False).encode() + b"\n")

    def call(self, method, params=None):
        self.number += 1
        self.send({"id": self.number, "method": method, "params": params or {}})
        return self.reply(self.number)

    def log(self):
        return "".join(self.said)

    def close(self):
        """关了标准输入等它退出，回退出码。"""
        self.child.stdin.close()
        code = self.child.wait(10)
        time.sleep(0.1)
        self.child.stdout.close()
        self.child.stderr.close()
        return code


class Sdk(unittest.TestCase):
    maxDiff = None

    def test_握手_心跳_关了标准输入就退出(self):
        one = Plugin(
            "import time, threading\n"
            "threading.Thread(target=lambda: time.sleep(1000)).start()\n"
            "kuai.serve({'command.run': lambda params: {'message': kuai.settings['word']}},\n"
            "           start=lambda init: kuai.log('起来了', init['kuaid']), lanes={'watch': 1})"
        )
        hello = one.call("initialize", {**HELLO, "settings": {"word": "好"}})
        self.assertEqual(hello["result"], {"protocol": 4, "methods": ["command.run"], "lanes": {"watch": 1}})
        self.assertEqual(one.call("command.run")["result"], {"message": "好"})
        one.send({"method": "ping", "params": {"n": 7}})
        self.assertEqual(one.asked("pong")["params"], {"n": 7})
        since = time.monotonic()
        self.assertEqual(one.close(), 0)
        self.assertLess(time.monotonic() - since, 2)
        self.assertIn("起来了 0.0.0", one.log())

    def test_报错_给人看的带码和英文_意外的把堆栈写进日志_没有的方法(self):
        one = Plugin(
            "def known(params): raise kuai.fail('文件已损坏', code=kuai.codes.BROKEN, en='The file is damaged')\n"
            "def plain(params): raise kuai.fail('不行')\n"
            "def limited(params): raise kuai.fail('请求过于频繁', kuai.codes.BUSY, retry=30000)\n"
            "def system(params): open('/no/such/file')\n"
            "def circular(params):\n"
            "    it = {}\n"
            "    it['it'] = it\n"
            "    return it\n"
            "kuai.serve({'known': known, 'plain': plain, 'system': system, 'circular': circular, 'limited': limited,\n"
            "            'nothing': lambda params: None, 'number': lambda params: {'n': float('nan')}})"
        )
        one.call("initialize", HELLO)
        broken = {"code": -32009, "message": "文件已损坏", "data": {"en": "The file is damaged"}}
        self.assertEqual(one.call("known")["error"], broken)
        self.assertEqual(one.call("plain")["error"], {"code": -32000, "message": "不行"})
        limited = {"code": -32006, "message": "请求过于频繁", "data": {"retry_ms": 30000}}
        self.assertEqual(one.call("limited")["error"], limited)
        system = one.call("system")["error"]
        self.assertEqual(system["code"], -32000)
        self.assertIn("No such file", system["message"])
        self.assertEqual(one.call("nothing")["result"], {})
        # 写不成 JSON 的照样有回答，不会一直等着
        self.assertEqual(one.call("circular")["error"]["code"], -32000)
        self.assertEqual(one.call("number")["error"]["code"], -32000)
        self.assertEqual(one.call("__class__")["error"]["code"], -32601)
        one.close()
        self.assertRegex(one.log(), r"system: Traceback[\s\S]*No such file")
        self.assertNotIn("文件已损坏", one.log())

    def test_要停了_还攒着的说完再退_出了错记日志(self):
        one = Plugin(
            "def closing():\n"
            "    kuai.fired('k1', 'x' * 200_000, 1798114800000.4)\n"
            "    raise ValueError('坏了')\n"
            "kuai.serve({}, closing=closing)"
        )
        one.call("initialize", HELLO)
        one.child.stdin.close()
        fired = one.next(lambda message: message.get("method") == "trigger.fired")["params"]
        self.assertEqual((fired["key"], len(fired["summary"]), fired["at"]), ("k1", 200_000, 1798114800000))
        self.assertEqual(one.child.wait(20), 0)
        self.assertIn("closing: ", one.log())
        self.assertIn("ValueError: 坏了", one.log())

    def test_取消_设上那个请求的_stop_别的照做_也不记日志(self):
        one = Plugin(
            "import time\n"
            "def slow(params, stop):\n"
            "    if stop.wait(params['s']): raise RuntimeError('停了')\n"
            "    return {'done': True}\n"
            "def loop(params, stop):\n"
            "    while True:\n"
            "        stop.check()\n"
            "        time.sleep(0.01)\n"
            "def clean(params, stop):\n"
            "    stop.wait()\n"
            "    raise kuai.fail('收拾好了')\n"
            "kuai.serve({'slow': slow, 'loop': loop, 'clean': clean})"
        )
        one.call("initialize", HELLO)
        one.send({"id": "a", "method": "slow", "params": {"s": 60}})
        one.send({"id": "b", "method": "slow", "params": {"s": 0.3}})
        one.send({"id": "c", "method": "clean"})
        one.send({"id": "d", "method": "loop"})
        for id in ("a", "c", "d", 1):  # 1 早就做完了：不理
            one.send({"method": "cancel", "params": {"id": id}})
        cancelled = {"code": -32007, "message": "已取消", "data": {"en": "Canceled"}}
        self.assertEqual(one.reply("a")["error"], cancelled)
        self.assertEqual(one.reply("d")["error"], cancelled)
        self.assertEqual(one.reply("c")["error"], {"code": -32000, "message": "收拾好了"})
        self.assertEqual(one.reply("b")["result"], {"done": True})
        one.close()
        self.assertEqual(one.log(), "")

    def test_start_抛错_握手回错误_说明原因(self):
        one = Plugin("def start(init): raise kuai.fail('端口 47111 被占用')\nkuai.serve({}, start=start)")
        self.assertEqual(one.call("initialize", HELLO)["error"], {"code": -32000, "message": "端口 47111 被占用"})
        one.close()

    def test_开着端口_请求做到一半_关了标准输入也退出_端口放开(self):
        one = Plugin(
            "import socket, threading\n"
            "server = socket.create_server(('127.0.0.1', 0))\n"
            "threading.Thread(target=server.accept).start()\n"
            "kuai.serve({'port': lambda params: {'port': server.getsockname()[1]},\n"
            "            'forever': lambda params: threading.Event().wait()})"
        )
        one.call("initialize", HELLO)
        port = one.call("port")["result"]["port"]
        with socket.create_connection(("127.0.0.1", port)):
            one.send({"id": "x", "method": "forever"})
            self.assertEqual(one.close(), 0)
        with self.assertRaises(OSError):
            socket.create_connection(("127.0.0.1", port), 2)

    def test_消息里有_U2028_一个字拆在两截里_几兆长_都收得全(self):
        one = Plugin("kuai.serve({'echo': lambda params: {'text': params['text']}})")
        one.call("initialize", HELLO)
        odd = "前\u2028中\u2029后\u0085尾\x0b\x0c"
        self.assertEqual(one.call("echo", {"text": odd})["result"]["text"], odd)
        data = json.dumps({"id": "x", "method": "echo", "params": {"text": "筷子"}}, ensure_ascii=False).encode() + b"\n"
        cut = data.index("筷".encode()) + 1
        one.write(data[:cut])
        time.sleep(0.05)
        one.write(data[cut:])
        self.assertEqual(one.reply("x")["result"]["text"], "筷子")
        # 半个代理对：JSON 里写得出来，编不成 UTF-8。换成问号，照样有回答
        one.write(b'{"id": "y", "method": "echo", "params": {"text": "a\\ud83db"}}\n')
        self.assertEqual(one.reply("y")["result"]["text"], "a?b")
        long = "长" * (1 << 20)
        self.assertEqual(one.call("echo", {"text": long})["result"]["text"], long)
        one.close()

    def test_print_和起的子程序不碰标准输入输出(self):
        one = Plugin(
            "import subprocess, sys\n"
            "def run(params):\n"
            "    print('看看', 1)\n"
            "    code = 'import sys; print(\"子程序说\"); print(len(sys.stdin.read()))'\n"
            "    done = subprocess.run([sys.executable, '-X', 'utf8', '-c', code], timeout=20)\n"
            "    return {'code': done.returncode}\n"
            "kuai.serve({'run': run})"
        )
        one.call("initialize", HELLO)
        self.assertEqual(one.call("run")["result"], {"code": 0})
        self.assertEqual(one.call("run")["result"], {"code": 0})
        one.close()
        self.assertRegex(one.log(), r"看看 1[\s\S]*子程序说\s+0\s")

    def test_通知照先后(self):
        one = Plugin(
            "import time\n"
            "seen = []\n"
            "def one(params):\n"
            "    time.sleep(0.2 if params['n'] == 0 else 0)\n"
            "    if params['n'] == 1: raise ValueError('坏了')\n"
            "    seen.append(params['n'])\n"
            "kuai.serve({'seen': lambda params: {'seen': seen}}, on={'view.close': one})"
        )
        one.call("initialize", HELLO)
        for n in range(4):
            one.send({"method": "view.close", "params": {"n": n}})
        one.send({"method": "no.such", "params": {}})
        time.sleep(0.6)
        self.assertEqual(one.call("seen")["result"], {"seen": [0, 2, 3]})
        one.close()
        self.assertIn("坏了", one.log())

    def test_问_kuaid_答了_报了错_没答_触发和记录变了是通知(self):
        one = Plugin(
            "def tell(params):\n"
            "    kuai.trouble('k1', kuai.fail('连不上', en='Offline'))\n"
            "    kuai.trouble('k1')\n"
            "    kuai.fired('k1', 'GET /')\n"
            "    kuai.output('s1', 'a')\n"
            "    kuai.dirty({'session': 't1'})\n"
            "kuai.serve({'list': lambda params: {'list': kuai.sessions()},\n"
            "            'report': lambda params: kuai.notice({'kind': 'low', 'title': '满了', 'title_en': 'Full'}),\n"
            "            'heard': lambda params: {'heard': kuai.notice({'kind': 'low', 'title': '满了'})},\n"
            "            'slow': lambda params: kuai.ask('host.none', {}, 0.03), 'tell': tell})"
        )
        one.call("initialize", HELLO)
        one.send({"id": "a", "method": "list"})
        one.send({"id": one.asked("host.sessions")["id"], "result": {"sessions": [{"id": "t1"}]}})
        self.assertEqual(one.reply("a")["result"], {"list": [{"id": "t1"}]})

        one.send({"id": "b", "method": "report"})
        notice = one.asked("host.notice")
        self.assertEqual(notice["params"], {"kind": "low", "title": "满了", "title_en": "Full"})
        error = {"code": -32602, "message": "没有这种通知类型", "data": {"en": "No such kind"}}
        one.send({"id": notice["id"], "error": error})
        self.assertEqual(one.reply("b")["error"], error)

        for heard in (True, False):
            one.send({"id": "h", "method": "heard"})
            one.send({"id": one.asked("host.notice")["id"], "result": {"heard": heard}})
            self.assertEqual(one.reply("h")["result"], {"heard": heard})

        self.assertEqual(one.call("slow")["error"]["code"], -32003)
        one.call("tell")
        error = {"code": -32000, "message": "连不上", "data": {"en": "Offline"}}
        self.assertEqual(one.asked("trigger.state")["params"], {"key": "k1", "error": error})
        self.assertEqual(one.asked("trigger.state")["params"], {"key": "k1"})
        self.assertEqual(one.asked("trigger.fired")["params"], {"key": "k1", "summary": "GET /"})
        self.assertEqual(one.asked("step.output")["params"], {"key": "s1", "text": "a"})
        self.assertEqual(one.asked("records.dirty")["params"], {"at": {"session": "t1"}})
        one.close()

    def test_问用户_报进度_存密钥_带着请求里的记号_取消了这个请求也是取消(self):
        one = Plugin(
            "def code(params):\n"
            "    by = params['by']\n"
            "    kuai.progress(by, {'text': '登录', 'done': 1, 'total': 2})\n"
            "    code = kuai.ask_user(by, {'title': '验证码', 'fields': [{'id': 'code', 'label': '验证码'}]})['code']\n"
            "    kuai.keep.set('token', code)\n"
            "    return {'was': kuai.keep.get('none'), 'gone': kuai.keep.delete('token')}\n"
            "kuai.serve({'code': code})"
        )
        one.call("initialize", HELLO)

        def next(method, answer=None):
            message = one.asked(method)
            if answer:
                one.send({"id": message["id"], **answer})
            return message["params"]

        one.send({"id": "a", "method": "code", "params": {"by": {"lang": "zh-CN", "client": "desktop", "ask": "k1"}}})
        self.assertEqual(next("host.progress"), {"text": "登录", "done": 1, "total": 2, "ask": "k1"})
        asked = next("host.ask", {"result": {"values": {"code": "123"}}})
        self.assertEqual(asked, {"title": "验证码", "fields": [{"id": "code", "label": "验证码"}], "ask": "k1"})
        self.assertEqual(next("host.keep.set", {"result": {}}), {"id": "token", "value": "123"})
        self.assertEqual(next("host.keep.get", {"result": {"value": None}}), {"id": "none"})
        self.assertEqual(next("host.keep.delete", {"result": {}}), {"id": "token"})
        self.assertEqual(one.reply("a")["result"], {"was": None, "gone": {}})

        # 没人在场：不报进度，问了就是取消
        cancelled = {"code": -32007, "message": "已取消", "data": {"en": "Canceled"}}
        one.send({"id": "b", "method": "code", "params": {"by": {"lang": "zh-CN"}}})
        self.assertEqual(next("host.ask", {"error": cancelled})["ask"], "")
        self.assertEqual(one.reply("b")["error"], cancelled)
        one.close()
        self.assertEqual(one.log(), "")

    def test_网页_只认带着那一段的(self):
        import http.client
        import http.server

        sys.path.insert(0, HERE)
        import kuai

        class Page(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(self.path.encode())

        web, close = kuai.web_page(Page, height=240)
        self.assertEqual(web["height"], 240)
        self.assertRegex(web["path"], r"^/[0-9a-f]{48}/$")

        def get(path):
            one = http.client.HTTPConnection("127.0.0.1", web["port"], timeout=5)
            one.request("GET", path)
            reply = one.getresponse()
            return reply.status, reply.read().decode() if reply.status == 200 else ""

        self.assertEqual(get(f"{web['path']}app.js?v=1"), (200, "/app.js?v=1"))
        for wrong in ["/", web["path"][:-1], f"/{'0' * 48}/", f"/x{web['path']}"]:
            self.assertEqual(get(wrong), (403, ""))
        close()
        with self.assertRaises(OSError):
            get(web["path"])

    def test_网页_分到浏览器不肯连的端口_换一个(self):
        import http.server
        import urllib.request

        import kuai

        class First:
            """头一个分到的当成不肯连的。"""

            asked = []

            def __contains__(self, port):
                self.asked.append(port)
                return len(self.asked) == 1

        class Page(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"ok")

        blocked, kuai.BLOCKED = kuai.BLOCKED, First()
        try:
            web, close = kuai.web_page(Page)
        finally:
            kuai.BLOCKED = blocked
        self.assertEqual((len(First.asked), web["port"]), (2, First.asked[1]))
        with urllib.request.urlopen(f"http://127.0.0.1:{web['port']}{web['path']}", timeout=5) as reply:
            self.assertEqual(reply.read(), b"ok")
        close()

    def test_WebSocket_收发文字_二进制_分几段的_答_ping(self):
        import http.server
        import socket

        import kuai

        seen = []

        class Page(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                with kuai.web_socket(self) as ws:
                    while (one := ws.recv()) is not None:
                        ws.send(f"{one}！" if isinstance(one, str) else one)
                seen.append(self.path)

            def log_message(self, *_):
                pass

        web, close = kuai.web_page(Page)

        def frame(first, body, mask=True):
            size = len(body)
            lead = bytes([first, (128 if mask else 0) | (size if size < 126 else 126 if size < 65536 else 127)])
            lead += b"" if size < 126 else size.to_bytes(2 if size < 65536 else 8, "big")
            key = bytes([1, 2, 3, 4])
            return lead + (key + bytes(b ^ key[i & 3] for i, b in enumerate(body)) if mask else body)

        def talk(sent, version=13):
            with socket.create_connection(("127.0.0.1", web["port"]), timeout=10) as one:
                hello = (
                    f"GET {web['path']}ws HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"
                    f"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: {version}\r\n\r\n"
                )
                one.sendall(hello.encode() + sent)
                got = b""
                while part := one.recv(65536):
                    got += part
                return got

        big = b"k" * 70_000
        bye = (1000).to_bytes(2, "big")
        got = talk(
            frame(0x81, "你好".encode())
            + frame(0x01, "分".encode())
            + frame(0x89, b"p")
            + frame(0x80, "段".encode())
            + frame(0x82, big)
            + frame(0x88, bye)
        )
        head, body = got.split(b"\r\n\r\n", 1)
        self.assertIn(b"Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=", head)
        said = [(0x81, "你好！".encode()), (0x8A, b"p"), (0x81, "分段！".encode()), (0x82, big), (0x88, bye)]
        self.assertEqual(body, b"".join(frame(first, what, False) for first, what in said))
        self.assertTrue(talk(b"", version=8).startswith(b"HTTP/1.0 400 "))
        close()
        self.assertEqual(seen, ["/ws", "/ws"])

    def test_运行程序_参数_退出码_输入_没有的说清楚(self):
        show = "import json, os, sys; print(json.dumps([sys.argv[1:], os.environ['WORD'], sys.stdin.read()])); sys.exit(3)"
        odd = ["a b", 'c"d', "e%PATH%f", "&|<>^", "尾\\", ""]
        one = kuai.run(["kuai-no-such", sys.executable], ["-c", show, *odd], env={"WORD": "好", "PYTHONUTF8": "1"}, input="进".encode())
        self.assertEqual((one.file, one.code, one.stderr), (sys.executable, 3, b""))
        self.assertEqual(json.loads(one.stdout), [odd, "好", "进"])
        with self.assertRaises(kuai.Failure) as raised:
            kuai.run("kuai-no-such")
        self.assertEqual((str(raised.exception), raised.exception.code), ("未找到命令 kuai-no-such", kuai.codes.MISSING))

    def test_运行程序_不认当前目录里同名的_npm_装的命令也起得来(self):
        with tempfile.TemporaryDirectory(prefix="kuai sdk-") as folder:
            with open(os.path.join(folder, "show.py"), "w", encoding="utf-8") as file:
                file.write("import json, sys\nprint(json.dumps(sys.argv[1:]))\n")
            shim = os.path.join(folder, "kuai-shown.cmd" if os.name == "nt" else "kuai-shown")
            with open(shim, "w", encoding="utf-8", newline="") as file:
                file.write(
                    f'@"{sys.executable}" "%~dp0\\show.py" %*\r\n'
                    if os.name == "nt"
                    else f'#!/bin/sh\nexec "{sys.executable}" "$(dirname "$0")/show.py" "$@"\n'
                )
            os.chmod(shim, 0o755)
            with self.assertRaises(kuai.Failure):
                kuai.run("kuai-shown", cwd=folder)
            env = {"PATH": folder + os.pathsep + os.environ["PATH"]}
            odd = ["a b", "&|<>^!()", "尾\\", "", "--flag=x"]
            one = kuai.run("kuai-shown", odd, env=env)
            self.assertEqual((one.file, json.loads(one.stdout)), (shim, odd))
            if os.name == "nt":
                with self.assertRaises(kuai.Failure):
                    kuai.run("kuai-shown", ["%PATH%"], env=env)

    def test_运行程序_到时候没做完_kuaid_不等了就结束它(self):
        forever = "import time; time.sleep(60)"
        since = time.monotonic()
        with self.assertRaises(kuai.Failure) as raised:
            kuai.run(sys.executable, ["-c", forever], timeout=0.5)
        self.assertEqual(raised.exception.code, kuai.codes.TIMEOUT)
        stop = kuai.Stop()
        threading.Timer(0.5, stop.set).start()
        with self.assertRaises(kuai.Failure) as raised:
            # 它不读标准输入，写不完的不卡住
            kuai.run(sys.executable, ["-c", forever], stop, input=b"x" * (1 << 22))
        self.assertEqual(raised.exception.code, kuai.codes.CANCELLED)
        self.assertLess(time.monotonic() - since, 10)

    def test_运行程序_不等了的连它起的一起结束_输入写得全(self):
        with tempfile.TemporaryDirectory() as root:
            mark = os.path.join(root, "mark")
            beat = f"import time\nwhile True:\n    open({mark!r}, 'w').write(str(time.time()))\n    time.sleep(0.05)"
            nested = f"import subprocess, sys, time\nsubprocess.Popen([sys.executable, '-c', {beat!r}])\ntime.sleep(60)"
            stop = kuai.Stop()

            def watch():
                while not os.path.exists(mark):
                    time.sleep(0.05)
                stop.set()

            threading.Thread(target=watch, daemon=True).start()
            with self.assertRaises(kuai.Failure):
                kuai.run(sys.executable, ["-c", nested], stop, timeout=60)

            def last():
                with open(mark, encoding="utf-8") as file:
                    return file.read()

            end = time.monotonic() + 10
            was = last()
            time.sleep(0.5)
            while last() != was:
                self.assertLess(time.monotonic(), end)
                was = last()
                time.sleep(0.5)
        size = "import sys; print(len(sys.stdin.buffer.read()))"
        done = kuai.run(sys.executable, ["-c", size], input=b"x" * (1 << 22))
        self.assertEqual(done.stdout.strip(), str(1 << 22).encode())

    def test_页面_只发变了的_点了和到时候了自己再问一遍_关了就停(self):
        one = Plugin(
            "all = ['甲']\n"
            "def show(view):\n"
            "    return {'title': '清单', 'blocks': [{'kind': 'text', 'text': view.item + ','.join(all)}]}\n"
            "def add(what, view):\n"
            "    all.append(what['values']['text'])\n"
            "    return {'message': what['item'] + '/' + view.item}\n"
            "def clock(view):\n"
            "    view.n = getattr(view, 'n', 0) + 1\n"
            "    return {'blocks': [{'kind': 'text', 'text': str(view.n)}]}\n"
            "def web(view):\n"
            "    import http.server\n"
            "    page, close = kuai.web_page(http.server.BaseHTTPRequestHandler)\n"
            "    return {'web': page, 'close': close}\n"
            "def closed(view):\n"
            "    kuai.notify('closed', {'key': view.key, 'left': len(board.views())})\n"
            "board = kuai.pages({'list': {'show': show, 'actions': {'add': add}, 'close': closed},\n"
            "                    'clock': {'show': clock, 'every': 0.02}, 'web': {'show': web}})\n"
            "kuai.serve({**board.methods, 'refresh': lambda params: board.refresh()}, on=board.on)"
        )
        one.call("initialize", HELLO)
        by = {"lang": "zh-CN"}

        def text(text):
            return [{"kind": "text", "text": text}]

        self.assertEqual(
            one.call("view.open", {"key": "1", "page": "list", "by": by})["result"],
            {"item": "", "title": "清单", "blocks": text("甲")},
        )
        one.call("view.open", {"key": "2", "panel": "list", "item": "a", "by": by})
        self.assertEqual(one.call("view.select", {"key": "1", "item": "a"})["result"], {"item": "a"})
        self.assertEqual(one.asked("view.changed")["params"], {"key": "1", "item": "a", "blocks": text("a甲")})
        done = one.call("view.action", {"key": "2", "action": "add", "item": "r", "values": {"text": "乙"}, "by": by})
        self.assertEqual(done["result"], {"message": "r/a"})
        for key in "12":
            self.assertEqual(one.asked("view.changed")["params"], {"key": key, "blocks": text("a甲,乙")})
        one.call("refresh")
        self.assertEqual(one.call("view.action", {"key": "1", "action": "no", "by": by})["error"]["code"], -32012)
        self.assertEqual(one.call("view.open", {"key": "3", "page": "none", "by": by})["error"]["code"], -32012)
        one.send({"method": "view.close", "params": {"key": "1"}})
        # 没变的没发过
        self.assertEqual(one.next(lambda message: "method" in message)["params"], {"key": "1", "left": 1})
        self.assertEqual(one.call("view.select", {"key": "1", "item": ""})["error"]["code"], -32012)
        one.call("view.open", {"key": "4", "page": "clock", "by": by})
        self.assertEqual(one.asked("view.changed")["params"], {"key": "4", "blocks": text("2")})
        one.send({"method": "view.close", "params": {"key": "4"}})
        web = one.call("view.open", {"key": "5", "page": "web", "by": by})["result"]["web"]
        socket.create_connection(("127.0.0.1", web["port"]), 5).close()
        one.send({"method": "view.close", "params": {"key": "5"}})
        end = time.monotonic() + 10
        with self.assertRaises(OSError):
            while time.monotonic() < end:
                socket.create_connection(("127.0.0.1", web["port"]), 5).close()
                time.sleep(0.05)
        one.close()

    def test_数据目录_存下读得回_留着上一份_坏了的用上一份_读不了的不当成没有(self):
        with tempfile.TemporaryDirectory() as root:
            data = os.path.join(root, "data")
            one = Plugin(
                "kuai.serve({'put': lambda params: kuai.save('a.json', params['value']),\n"
                "            'get': lambda params: {'value': kuai.load('a.json'), 'none': kuai.load('b.json', []),\n"
                "                                   'dir': kuai.data_dir()},\n"
                "            'folder': lambda params: kuai.load('c.json')})",
                {"KUAI_PLUGIN_DATA": data},
            )
            one.call("initialize", HELLO)
            one.call("put", {"value": {"n": 1}})
            one.call("put", {"value": {"n": "二"}})
            self.assertEqual(one.call("get")["result"], {"value": {"n": "二"}, "none": [], "dir": data})
            self.assertEqual(sorted(os.listdir(data)), ["a.json", "a.json.bak"])

            def write(name, text):
                with open(os.path.join(data, name), "w", encoding="utf-8") as file:
                    file.write(text)

            def value():
                return one.call("get")["result"]["value"]

            # 写到一半断了电
            write("a.json", '{"n": 3, "m')
            self.assertEqual([value(), value()], [{"n": 1}, {"n": 1}])
            self.assertEqual(sorted(os.listdir(data)), ["a.json", "a.json.broken"])
            # 两份都坏了
            write("a.json", "\0\0\0")
            write("a.json.bak", "")
            self.assertIsNone(value())
            self.assertEqual(os.listdir(data), ["a.json.broken"])
            os.mkdir(os.path.join(data, "c.json"))
            self.assertRegex(one.call("folder")["error"]["message"], r"^无法读取 .*c\.json：")
            one.close()

    def test_开发文档_代码都读得进去_每个函数都写到了(self):
        docs = os.path.join(HERE, "..", "docs")
        blocks = {}
        for file in os.listdir(docs):
            with open(os.path.join(docs, file), encoding="utf-8") as text:
                blocks[file] = re.findall(r"^```python\r?\n(.*?)^```", text.read(), re.M | re.S)
        for file, found in blocks.items():
            for block in found:
                compile(block, file, "exec")
        self.assertTrue(blocks["protocol.md"])

        with open(os.path.join(docs, "protocol.md"), encoding="utf-8") as text:
            about = text.read()
        sys.path.insert(0, HERE)
        import kuai

        names = [name for name, value in vars(kuai).items() if not name.startswith("_") and getattr(value, "__module__", "") == "kuai"]
        for name in [*names, "settings", "PROTOCOL"]:
            self.assertRegex(about, rf"\b{name}\b", f"没写 {name}")


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    unittest.main()
