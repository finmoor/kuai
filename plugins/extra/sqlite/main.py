"""预览 SQLite 数据库：第一张是结构，后面一张表一页，各给前 200 行。只读地打开，不在旁边留下文件。"""
from __future__ import annotations

import os
import sqlite3
import time
from urllib.parse import quote

import kuai
from kuai import codes, fail

ROWS, AGENT_ROWS = 200, 20  # 一张表给几行：给人看的、给 AI 程序读的
COLUMNS = 100
TABLES = 60
CELL = 500  # 一格最多几个字
BUDGET = 20  # 一共最多算几秒：数大表有几行很慢

WORDS = {
    "zh-CN": {"structure": "结构", "heads": ["名称", "种类", "行数", "建表语句"], "table": "表", "view": "视图", "unread": "无法读取：{why}"},
    "en": {"structure": "Structure", "heads": ["Name", "Kind", "Rows", "SQL"], "table": "Table", "view": "View", "unread": "Cannot read: {why}"},
}


def connect(path):
    """只读地打开。

    WAL 模式的数据库没有程序开着时，SQLite 要在旁边建一个 `-shm` 才读得了，所以当成不会变的来读。
    """
    with open(path, "rb") as file:
        head = file.read(20)
    if not head.startswith(b"SQLite format 3\0"):
        raise fail("不是 SQLite 数据库", codes.BROKEN, "Not a SQLite database")
    how = "mode=ro"
    if head[18] == 2 and not os.path.exists(f"{path}-shm"):
        if os.path.exists(f"{path}-wal") and os.path.getsize(f"{path}-wal"):
            raise fail("-wal 文件中有尚未写回的改动，请先用原来的程序打开一次", en="The -wal file has changes not yet written back. Open the database in its own program first")
        how = "immutable=1"
    place = path.replace("\\", "/") if os.name == "nt" else path
    base = sqlite3.connect(f"file://{'' if place.startswith('/') else '/'}{quote(place)}?{how}", uri=True, timeout=2)
    base.text_factory = lambda raw: raw.decode("utf-8", "replace")
    return base


def quoted(name):
    return '"' + name.replace('"', '""') + '"'


def shown(value):
    """一格里显示的字。"""
    if value is None:
        return "NULL"
    if isinstance(value, bytes):
        return f"<BLOB {len(value)}>"
    text = str(value)
    return text if len(text) <= CELL else f"{text[:CELL]}…"


def tables(base):
    """`[(名字, 种类, 建表语句)]`，照建的先后，先表后视图。全文索引自己用的那几张不列。"""
    found = base.execute(
        "SELECT name, type, coalesce(sql, '') FROM sqlite_master"
        " WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY type, rowid"
    ).fetchall()
    # 3.37 起才有，没有的回空的
    shadow = {row[1] for row in base.execute("PRAGMA table_list") if row[2] == "shadow"}
    return [one for one in found if one[0] not in shadow]


class Reader:
    """在时限里读，超过了、取消了就让正在跑的语句停下。"""

    def __init__(self, base, stop, words):
        self.base, self.stop, self.words = base, stop, words
        self.end = time.monotonic() + BUDGET
        base.set_progress_handler(self.over, 10000)

    def over(self):
        return self.stop.is_set() or time.monotonic() > self.end

    def count(self, name):
        """一共几行；没数完是 None。"""
        try:
            return self.base.execute(f"SELECT count(*) FROM {quoted(name)}").fetchone()[0]
        except sqlite3.Error:
            return None

    def sheet(self, name, limit):
        """一张表的那一页，和它一共几行（不知道是 None）。没时间读了，页是 None。"""
        if self.over():
            return None, None
        try:
            # 多取一行，好知道后面还有没有
            cursor = self.base.execute(f"SELECT * FROM {quoted(name)} LIMIT {limit + 1}")
            heads, rows = [one[0] for one in cursor.description], cursor.fetchall()
        except sqlite3.Error as err:
            if self.over():
                return None, None
            # 视图用到的函数、扩展这里没有：写上原因，别的表照样看
            return {"name": name, "rows": [[self.words["unread"].format(why=err)]]}, None
        cells = [heads[:COLUMNS]] + [[shown(cell) for cell in row[:COLUMNS]] for row in rows[:limit]]
        sheet = {"name": name, "rows": cells, "head": True}
        if len(heads) > COLUMNS:
            sheet["more_cols"] = len(heads) - COLUMNS
        if len(rows) <= limit:
            return sheet, len(rows)
        count = self.count(name)
        if count is None:
            cells.append(["…"])
        else:
            sheet["more"] = min(count - limit, 2**32 - 1)
        return sheet, count


def read(params, stop):
    words = WORDS["en" if params["by"].get("lang") == "en" else "zh-CN"]
    limit, room = (AGENT_ROWS if params["purpose"] == "agent" else ROWS), params["limit"]
    base = connect(params["path"])
    try:
        found = tables(base)
        reader = Reader(base, stop, words)
        structure = {"name": words["structure"], "rows": [words["heads"]], "head": True}
        sheets, cut = [structure], False
        for name, kind, sql in found:
            sheet, count = (None, None) if cut or len(sheets) > TABLES else reader.sheet(name, limit)
            stop.check()
            size = sum(len(cell.encode()) + 3 for row in sheet["rows"] for cell in row) if sheet else room + 1
            cut = cut or size > room
            if not cut:
                room -= size
                sheets.append(sheet)
            structure["rows"].append([name, words[kind], "" if count is None else str(count), sql])
        left = len(found) - (len(sheets) - 1)
        return {"format": "sheets", "sheets": sheets, **({"more_sheets": left} if left else {})}
    except sqlite3.OperationalError as err:
        # 被别的程序锁着
        raise fail(f"无法读取数据库：{err}", en=f"Cannot read the database: {err}")
    except sqlite3.DatabaseError as err:
        raise fail(f"数据库已损坏：{err}", codes.BROKEN, f"The database is damaged: {err}")
    finally:
        base.close()


kuai.serve({"preview.open": read})
