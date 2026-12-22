// node --test plugins/extra/disk-watch/test.js
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const timers = require("node:timers/promises");

const { stand } = require("../../sdk/stand.js");
const { look, measure, places } = require("./main.js");

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-disk-"));
test.after(() => fs.rmSync(dir, { recursive: true }));

test("填的位置：两种分号、主目录、没填的", () => {
  const home = os.homedir();
  assert.deepEqual(places(" /data ;~/work； ~ ;;~x"), ["/data", `${home}/work`, home, "~x"]);
  assert.deepEqual(places("~\\work"), [`${home}\\work`]);
  assert.deepEqual(places(undefined).at(-1), home);
  assert.equal(places(" ; ").length, 2);
});

test("同一个盘只算一次；检查不了的说原因", async () => {
  const none = path.join(dir, "没有");
  const { disks, bad } = await look([dir, none, os.tmpdir()]);
  assert.equal(disks.length, 1);
  assert.equal(disks[0].place, dir);
  assert.ok(disks[0].percent > 0 && disks[0].percent <= 100 && disks[0].free > 0);
  assert.deepEqual(bad, [{ place: none, why: "不存在", en: "not found" }]);
});

test("一直不回的位置：到时候说没有响应，没回来以前不再叠一个", async (t) => {
  const real = fs.promises.stat;
  let asked = 0;
  let back;
  t.mock.method(fs.promises, "stat", (place) => (place === "/net" ? ((asked += 1), new Promise((resolve) => (back = resolve))) : real(place)));
  for (let at = 0; at < 2; at += 1) await assert.rejects(measure("/net", 50), { message: "没有响应" });
  assert.equal(asked, 1);
  back({ dev: 1 });
  await timers.setTimeout(20);
  await assert.rejects(measure("/net", 50), { message: "没有响应" });
  assert.equal(asked, 2);
});

test("没人收的不记，有人收了才算报过；位置填错的也报一次", async () => {
  const data = path.join(dir, "data");
  const none = path.join(dir, "没有");
  const kept = () => {
    try {
      return JSON.parse(fs.readFileSync(path.join(data, "told.json"), "utf8"));
    } catch {
      return null;
    }
  };
  /** 起一次，看完一遍就关：回报了什么。 */
  const round = async (heard, act) => {
    const before = fs.statSync(path.join(data, "told.json"), { throwIfNoEntry: false })?.mtimeMs;
    const told = [];
    const one = stand([path.join(__dirname, "main.js")], {
      env: { KUAI_PLUGIN_DATA: data },
      answers: {
        "host.sessions": () => ({ sessions: [{ id: "t1", name: "修登录", status: "running" }, { id: "t2", name: "闲着", status: "idle" }] }),
        "host.notice": (what) => (told.push(what), { heard }),
      },
    });
    await one.hello({ percent: 1, paths: `${dir};${none}` });
    const since = Date.now();
    while (fs.statSync(path.join(data, "told.json"), { throwIfNoEntry: false })?.mtimeMs === before) {
      assert.ok(Date.now() - since < 10_000, one.errors());
      await timers.setTimeout(50);
    }
    await act?.(one, told);
    assert.equal(await one.end(), 0);
    return told;
  };
  const first = await round(false);
  assert.deepEqual(first.map((one) => one.kind), ["low", "unreadable"]);
  assert.match(first[0].title, /已用 \d+%$/);
  assert.match(first[0].text, /^剩余 .+。正在运行的会话：修登录$/);
  assert.match(first[0].text_en, /^.+ left\. Running sessions: 修登录$/);
  assert.equal(first[1].title, `无法检查 ${none}：不存在`);
  assert.equal(first[1].title_en, `Cannot check ${none}: not found`);
  assert.deepEqual(kept(), { low: [], bad: [] });

  assert.equal((await round(true)).length, 2);
  assert.deepEqual(kept(), { low: [dir], bad: [none] });

  // 报过了：不再报。任务没跑成的时候满着的再说一次
  const again = await round(true, async (one, told) => {
    assert.deepEqual(told, []);
    await one.call("events.push", { events: [{ kind: "done" }, { kind: "task_failed", task: { name: "备份" } }] });
    const since = Date.now();
    while (told.length === 0 && Date.now() - since < 5000) await timers.setTimeout(20);
  });
  assert.deepEqual(again.map((one) => one.kind), ["low"]);
  assert.match(again[0].text, /任务「备份」刚才没有运行成功/);
});
