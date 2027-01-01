import assert from "node:assert/strict";
import { test } from "node:test";
import { keyOf, pick, put, same, settle, type Shared } from "../src/lookMerge.ts";

const size = { part: "terminal", path: ["font_size"] };

test("数照近似的比，键的先后不管", () => {
  assert.ok(same(1.1, 1.100000023841858));
  assert.ok(!same(1.1, 1.25));
  assert.ok(same({ a: 1, b: ["x"] }, { b: ["x"], a: 1 }));
  assert.ok(!same({ a: 1 }, { a: 1, b: undefined, c: 2 }));
  assert.ok(!same(["x"], ["x", "y"]));
  assert.ok(!same(undefined, false));
});

test("换掉一项，认不出的留着", () => {
  const shared: Shared = { terminal: { font_size: 15, font: "Cascadia" }, notify: { term_alerts: { last_line: true } } };
  assert.equal(pick(shared, size), 15);
  assert.equal(pick(shared, { part: "notify", path: ["term_alerts", "last_line"] }), true);
  assert.equal(pick(shared, { part: "chat", path: ["chat_font"] }), undefined);
  assert.deepEqual(put(shared.terminal!, ["font_size"], undefined), { font: "Cascadia" });
  assert.deepEqual(put({ term_alerts: { last_line: true, quiet: 3 } }, ["term_alerts", "last_line"], undefined), { term_alerts: { quiet: 3 } });
  assert.deepEqual(put({ term_alerts: { last_line: true } }, ["term_alerts", "last_line"], undefined), {});
  assert.deepEqual(put({}, ["term_alerts", "last_line"], true), { term_alerts: { last_line: true } });
});

test("没对过的照共用的，对过以后谁改了照谁", () => {
  const key = keyOf(size);
  // 头一次：这个浏览器原来的不带过去
  assert.equal(settle(undefined, key, 18, 15), 15);
  assert.equal(settle(undefined, key, 18, undefined), undefined);
  // 这边改了
  assert.equal(settle({ [key]: 15 }, key, 18, 15), 18);
  // 改回默认
  assert.equal(settle({ [key]: 15 }, key, undefined, 15), undefined);
  // 别处改了
  assert.equal(settle({ [key]: 15 }, key, 15, 20), 20);
  // 都没动
  assert.equal(settle({}, key, undefined, undefined), undefined);
});
