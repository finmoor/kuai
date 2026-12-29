// 工作表：各列在哪、合并的格子、选中的一块、复制成什么。
import assert from "node:assert/strict";
import { test } from "node:test";
import { blockOf, copied, covered, indexAt, starts } from "../src/sheetMath.ts";

test("落在第几列：隐藏的不会选中", () => {
  // 第 1、2 列隐藏
  const edges = starts(5, (at) => [50, 0, 0, 30, 20][at]);
  assert.deepEqual([...edges], [0, 50, 50, 50, 80, 100]);
  assert.deepEqual([-5, 0, 49, 50, 79, 80, 99, 500].map((pos) => indexAt(edges, pos)), [0, 0, 0, 3, 3, 4, 4, 4]);
  assert.equal(indexAt(starts(0, () => 9), 3), 0);
});

test("合并的格子：盖住哪些、伸到外面的截掉", () => {
  const owner = covered(3, 3, [{ row: 0, col: 0, rows: 1, cols: 2 }, { row: 1, col: 2, rows: 9, cols: 9 }]);
  assert.deepEqual([...owner], [1, 1, 0, 0, 0, 2, 0, 0, 2]);
});

test("拖出来的一块把碰到的合并格子整个算进来，一块带出另一块", () => {
  const merges = [{ row: 0, col: 1, rows: 2, cols: 2 }, { row: 2, col: 2, rows: 1, cols: 3 }];
  assert.deepEqual(blockOf({ line: 0, col: 0 }, { line: 0, col: 1 }, merges), { top: 0, left: 0, bottom: 1, right: 2 });
  // 往左上拖也一样
  assert.deepEqual(blockOf({ line: 2, col: 2 }, { line: 1, col: 0 }, merges), { top: 0, left: 0, bottom: 2, right: 4 });
  assert.deepEqual(blockOf({ line: 5, col: 5 }, { line: 5, col: 5 }, merges), { top: 5, left: 5, bottom: 5, right: 5 });
});

test("复制：一格照原样，几格用制表符分开，隐藏的不带", () => {
  const rows = [["甲", "a\tb", "3"], ["说「\"」", "", "4"], ["藏", "x", "5"]];
  const text = (line: number, col: number) => rows[line][col];
  assert.equal(copied({ top: 0, left: 1, bottom: 0, right: 1 }, text, () => false), "a\tb");
  assert.equal(copied({ top: 0, left: 0, bottom: 2, right: 2 }, text, (line) => line === 2), '甲\t"a\tb"\t3\n"说「""」"\t\t4');
});
