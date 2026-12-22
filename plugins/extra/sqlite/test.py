# python plugins/extra/sqlite/test.py
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))


class Preview(unittest.TestCase):
    maxDiff = None

    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)

    def path(self, name="a b#%?.db"):
        # Windows 的文件名里不能有 ?
        return os.path.join(self.root.name, name.replace("?", "") if os.name == "nt" else name)

    def base(self, *lines, name="a b#%?.db"):
        base = sqlite3.connect(self.path(name))
        for line in lines:
            base.execute(line)
        base.commit()
        return base

    def open(self, path=None, limit=2 << 20, purpose="view", lang="zh-CN"):
        """起插件，问一次，回答案。"""
        params = {"path": path or self.path(), "limit": limit, "purpose": purpose, "by": {"lang": lang}}
        asked = [{"id": 1, "method": "initialize", "params": {"protocol": 4}}, {"id": 2, "method": "preview.open", "params": params}]
        child = subprocess.Popen([sys.executable, "-B", "main.py"], cwd=HERE, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        with child:
            for one in asked:
                child.stdin.write(json.dumps(one).encode() + b"\n")
                child.stdin.flush()
                answer = json.loads(child.stdout.readline())
        return answer.get("result") or answer["error"]

    def test_结构和各张表_各种值(self):
        base = self.base(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, name TEXT, price REAL, photo BLOB)",
            "INSERT INTO orders VALUES (1, '螺丝', 0.5, x'0102'), (2, NULL, 1e30, NULL)",
            'CREATE TABLE "a ""b" (x)',
            "CREATE VIEW cheap AS SELECT name FROM orders WHERE price < 1",
        )
        base.close()
        shown = self.open()
        self.assertEqual([one["name"] for one in shown["sheets"]], ["结构", "orders", 'a "b', "cheap"])
        self.assertEqual(shown["sheets"][1]["rows"], [["id", "name", "price", "photo"], ["1", "螺丝", "0.5", "<BLOB 2>"], ["2", "NULL", "1e+30", "NULL"]])
        structure = shown["sheets"][0]["rows"]
        self.assertEqual(structure[0], ["名称", "种类", "行数", "建表语句"])
        self.assertEqual(structure[2], ['a "b', "表", "0", 'CREATE TABLE "a ""b" (x)'])
        self.assertEqual(structure[3][:3], ["cheap", "视图", "1"])
        self.assertNotIn("more_sheets", shown)
        self.assertEqual(self.open(lang="en")["sheets"][0]["rows"][0], ["Name", "Kind", "Rows", "SQL"])

    def test_没给全的写明(self):
        columns = ", ".join(f"c{at}" for at in range(120))
        base = self.base("CREATE TABLE long (n)", f"CREATE TABLE wide ({columns})", *(f"CREATE TABLE t{at} (n)" for at in range(70)))
        base.executemany("INSERT INTO long VALUES (?)", ((f"{at}" + "长" * 600,) for at in range(1000)))
        base.commit()
        base.close()
        shown = self.open()
        long, wide = shown["sheets"][1:3]
        self.assertEqual((len(long["rows"]), long["more"]), (201, 800))
        self.assertEqual(len(long["rows"][1][0]), 501)
        self.assertEqual((len(wide["rows"][0]), wide["more_cols"]), (100, 20))
        self.assertEqual((len(shown["sheets"]), shown["more_sheets"]), (61, 12))
        # 每张表都在结构里
        self.assertEqual(len(shown["sheets"][0]["rows"]), 73)
        agent = self.open(purpose="agent")["sheets"][1]
        self.assertEqual((len(agent["rows"]), agent["more"]), (21, 980))
        # 放不下：只给前面的
        small = self.open(limit=20000)
        self.assertEqual((len(small["sheets"]), small["more_sheets"]), (1, 72))

    def test_读不了的视图不影响别的(self):
        base = self.base("CREATE TABLE t (n)", "CREATE VIEW broken AS SELECT no_such(n) FROM t")
        base.close()
        shown = self.open()
        self.assertEqual(shown["sheets"][2]["rows"], [["无法读取：no such function: no_such"]])
        self.assertEqual([sheet.get("head") for sheet in shown["sheets"]], [True, True, None])
        self.assertEqual(shown["sheets"][1]["rows"], [["n"]])

    def test_不在旁边留下文件_开着的也读得到最新的(self):
        base = self.base("PRAGMA journal_mode = WAL", "CREATE TABLE t (n)", "INSERT INTO t VALUES (1)")
        # 开着：刚写的在 -wal 里
        self.assertEqual(self.open()["sheets"][1]["rows"], [["n"], ["1"]])
        with open(f"{self.path()}-wal", "rb") as wal:
            left = wal.read()
        base.close()
        name = os.path.basename(self.path())
        self.assertEqual(os.listdir(self.root.name), [name])
        self.assertEqual(self.open()["sheets"][1]["rows"], [["n"], ["1"]])
        self.assertEqual(os.listdir(self.root.name), [name])
        # 只拷来了 -wal：里面有没写回的，不拿旧的当新的给
        with open(f"{self.path()}-wal", "wb") as wal:
            wal.write(left)
        self.assertIn("-wal", self.open()["message"])
        self.assertEqual(sorted(os.listdir(self.root.name)), [name, f"{name}-wal"])

    def test_不是数据库_坏了(self):
        with open(self.path(), "wb") as file:
            file.write(b"hello")
        self.assertEqual(self.open()["code"], -32009)
        base = self.base("CREATE TABLE t (n)", name="b.db")
        base.close()
        with open(self.path("b.db"), "r+b") as file:
            file.seek(100)
            file.write(b"\xff" * 3000)
        self.assertEqual(self.open(self.path("b.db"))["code"], -32009)

    def test_正在写的等不到就说明原因(self):
        base = self.base("CREATE TABLE t (n)")
        base.execute("BEGIN EXCLUSIVE")
        said = self.open()
        base.close()
        self.assertEqual((said["code"], said["message"]), (-32000, "无法读取数据库：database is locked"))


if __name__ == "__main__":
    unittest.main()
