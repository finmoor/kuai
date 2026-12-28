// 提交在上、详情在下：各占多高、拖到哪算哪种状态、目录的合计、叠着的改动各在哪。
import assert from "node:assert/strict";
import { test } from "node:test";
import { BAR, detailHeight, dirSums, dragTo, LIST_LOW, RATIO, segmentAt, topsOf } from "../src/commitSplit.ts";

const list = (area: number, detail: number) => area - BAR - detail;

test("默认各占一半，两边都不小于下限", () => {
  assert.equal(detailHeight(811, RATIO), 400);
  assert.equal(list(811, 400), 400);
  // 比例再大，列表也留三行；再小，详情也留 160（下面还有 10）
  assert.equal(list(811, detailHeight(811, 0.99)), LIST_LOW);
  assert.equal(detailHeight(811, 0.01), 170);
});

test("不够高时先保列表，详情缩到一条那么高，再矮也不溢出", () => {
  assert.equal(detailHeight(233, RATIO), 120);
  assert.equal(detailHeight(130, RATIO), 50);
  assert.equal(detailHeight(31, RATIO), 20);
  assert.equal(detailHeight(10, RATIO), 0);
});

test("拖到顶是占满，拖到底是收起，比例都回到拖之前的", () => {
  assert.deepEqual(dragTo(69, 800, 0.4), { mode: "max", ratio: 0.4 });
  assert.deepEqual(dragTo(-30, 800, 0.4), { mode: "max", ratio: 0.4 });
  assert.deepEqual(dragTo(711, 800, 0.4), { mode: "min", ratio: 0.4 });
  assert.equal(dragTo(70, 800, 0.4).mode, "half");
  assert.equal(dragTo(710, 800, 0.4).mode, "half");
});

test("中间跟着指针：横条的中线停在指针那里", () => {
  for (const y of [200, 333, 500]) {
    const { mode, ratio } = dragTo(y, 811, RATIO);
    assert.equal(mode, "half");
    assert.ok(Math.abs(list(811, detailHeight(811, ratio)) + BAR / 2 - y) <= 1);
  }
  // 按在把手偏下 4 的地方，一直差这 4
  assert.equal(dragTo(404, 811, RATIO, 4).ratio, dragTo(400, 811, RATIO).ratio);
  // 和电脑版算的一样：711 高的正中间是一半
  assert.equal(dragTo(355.5, 711, 0.3).ratio, 0.5);
});

test("到了下限再拖，停在下限", () => {
  assert.equal(list(811, detailHeight(811, dragTo(80, 811, RATIO).ratio)), LIST_LOW);
  assert.equal(detailHeight(811, dragTo(710, 811, RATIO).ratio), 170);
  assert.deepEqual(dragTo(120, 233, 0.3), { mode: "half", ratio: 0.3 });
});

test("目录的合计：各级都算，全是同一种改动才有字母", () => {
  const sums = dirSums([
    { path: "a/b/x.ts", added: 0, removed: 5, letter: "D" },
    { path: "a/b/y.ts", removed: 2, letter: "D" },
    { path: "a/c.ts", added: 3, removed: 1, letter: "M" },
    { path: "a/logo.png", letter: "M" },
    { path: "top.ts", added: 9, letter: "A" },
  ]);
  assert.deepEqual([...sums.keys()].sort(), ["a", "a/b"]);
  assert.deepEqual(sums.get("a/b"), { files: 2, added: 0, removed: 7, letter: "D" });
  assert.deepEqual(sums.get("a"), { files: 4, added: 3, removed: 8, letter: "" });
});

test("叠着的几段：滚到哪算哪一段", () => {
  const tops = topsOf([100, 0, 50, 200]);
  assert.deepEqual(tops, [0, 100, 100, 150, 350]);
  assert.equal(segmentAt(tops, -5), 0);
  assert.equal(segmentAt(tops, 99), 0);
  assert.equal(segmentAt(tops, 100), 2);
  assert.equal(segmentAt(tops, 150), 3);
  assert.equal(segmentAt(tops, 9999), 3);
});
