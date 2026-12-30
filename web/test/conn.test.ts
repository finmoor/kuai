// 到 kuaid 的连接：不看了的订阅当场放下，还要结果的照常等。
import assert from "node:assert/strict";
import { test } from "node:test";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { Conn } from "../src/conn.ts";

setFlagsFromString("--expose-gc");
const gc = runInNewContext("gc") as () => void;

/** 替 kuaid 的那一头：`sent` 是收到的方法名，`say` 发一条过去。 */
async function connected() {
  const sent: string[] = [];
  let socket!: { onopen(): void; onmessage(event: { data: ArrayBuffer }): void };
  globalThis.WebSocket = class {
    constructor() {
      socket = this as unknown as typeof socket;
    }
    send(frame: Uint8Array) {
      sent.push((JSON.parse(new TextDecoder().decode(frame)) as { method: string }).method);
    }
  } as unknown as typeof WebSocket;
  const opening = Conn.open("ws://kuaid");
  socket.onopen();
  const conn = await opening;
  const say = (head: object) => socket.onmessage({ data: new TextEncoder().encode(`${JSON.stringify(head)}\n`).buffer });
  return { conn, sent, say };
}

test("不看了的：叫 kuaid 停下，之后来的不要，收它的函数连同带着的不留着", async () => {
  const { conn, sent, say } = await connected();
  const ended: (number | null)[] = [];
  conn.onEnd = (request) => ended.push(request);
  let got = 0;
  // 单独在一个函数里：外面没有变量还指着这块屏幕
  const watched = () => {
    const screen = { cells: new Uint8Array(1000) };
    const stream = conn.stream("term.attach", { term: "t1" }, () => (got += screen.cells.length));
    const settled = () => assert.fail("不该了结");
    stream.done.then(settled, settled);
    say({ id: stream.id, chunk: true });
    stream.leave();
    say({ id: stream.id, chunk: true });
    stream.leave();
    return { id: stream.id, screen: new WeakRef(screen) };
  };
  const { id, screen } = watched();
  assert.equal(got, 1000);
  assert.deepEqual(sent, ["term.attach", "cancel"]);
  // 它名下的提问收掉
  assert.deepEqual(ended, [id]);
  for (let round = 0; round < 50 && screen.deref(); round++) {
    await new Promise((done) => setTimeout(done, 10));
    gc();
  }
  assert.equal(screen.deref(), undefined);
});

test("取消的：照常等最后一条", async () => {
  const { conn, sent, say } = await connected();
  const stream = conn.stream("repo.clone", {}, () => {});
  stream.cancel();
  say({ id: stream.id, error: { code: "cancelled", message: "已取消" } });
  await assert.rejects(stream.done, { code: "cancelled" });
  // 结束了的，不用再说
  stream.cancel();
  stream.leave();
  assert.deepEqual(sent, ["repo.clone", "cancel"]);
});
