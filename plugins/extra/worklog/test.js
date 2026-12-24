"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { test } = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { Clock, GAP, TICK, csv, dayOf, names, repoOf, shift, span } = require("./clock.js");

const at = (text) => new Date(`2026-12-23T${text}`).getTime();
const event = (state, when, id = "t1") => ({ at: when, state, session: { id, cwd: "/app" } });
/** 照 `TICK` 一下下走到 `to`。 */
function walk(clock, to) {
  while (clock.last < to) clock.tick(Math.min(to, clock.last + TICK));
}

test("在工作、在等的各算各的，别的不算；同时开着的分别计时", () => {
  const clock = new Clock();
  const take = (state, when, id) => clock.take(event(state, when, id), when, "/app");
  take("idle", at("10:00:00"));
  walk(clock, at("10:05:00"));
  take("running", at("10:05:00"));
  walk(clock, at("10:10:10"));
  take("running", at("10:10:10"), "t2");
  walk(clock, at("10:11:10"));
  take("waiting", at("10:11:10"));
  take("closed", at("10:11:10"), "t2");
  walk(clock, at("10:13:10"));
  take("asleep", at("10:13:10"));
  walk(clock, at("11:00:00"));
  const minute = 60_000;
  assert.deepEqual(clock.sum("2026-12-23", "2026-12-23"), [{ repo: "/app", run: 7 * minute + 10_000, wait: 2 * minute }]);
});

test("隔得比心跳久的那段不算：睡着了、停过；时钟往回拨的从新的时刻记起", () => {
  const clock = new Clock();
  clock.take(event("running", at("10:00:00")), at("10:00:00"), "/app");
  clock.tick(at("10:00:30"));
  clock.tick(at("13:00:00"));
  clock.tick(at("13:00:30"));
  clock.tick(at("12:00:00"));
  clock.tick(at("12:00:00") + GAP);
  const run = 60_000 + GAP;
  assert.equal(clock.sum("2026-12-23", "2026-12-23")[0].run, run);
  // 晚到的不倒回去记
  clock.take(event("idle", at("11:59:00")), at("12:02:00"), "/app");
  clock.tick(at("12:02:30"));
  assert.equal(clock.sum("2026-12-23", "2026-12-23")[0].run, run);
});

test("重新起来后给的那一遍不加时间；目录读不了的算不在仓库里，后面的照收", () => {
  const clock = new Clock();
  for (const n of [0, 1, 2, 3]) clock.take({ ...event("running", at("10:00:00") + n * 80_000, `t${n}`), first: true }, at("10:10:00"), "/app");
  assert.deepEqual(clock.sum("2026-12-23", "2026-12-23"), []);
  clock.tick(at("10:10:30"));
  assert.equal(clock.sum("2026-12-23", "2026-12-23")[0].run, 4 * TICK);
  assert.equal(repoOf(path.join(__filename, "none")), repoOf(__dirname));
  assert.deepEqual([repoOf("\0"), repoOf(undefined)], ["", ""]);
});

test("跨零点的分到两天；一年以前的去掉", () => {
  const clock = new Clock({ "2025-12-01": { "/old": [1, 1] }, "2025-12-22": { "/old": [1, 1] } });
  clock.take(event("running", at("23:59:40")), at("23:59:40"), "/app");
  clock.tick(at("23:59:40") + 30_000);
  assert.deepEqual([clock.days.get("2026-12-23"), clock.days.get("2026-12-24")], [{ "/app": [20_000, 0] }, { "/app": [10_000, 0] }]);
  assert.deepEqual([...clock.dirty], ["2026-12-23", "2026-12-24"]);
  assert.deepEqual(clock.expire(at("12:00:00")), ["2025-12-01"]);
  assert.equal(clock.days.has("2025-12-22"), true);
  assert.equal(shift("2026-03-01", -1), "2026-02-28");
});

test("写出来的样子", () => {
  assert.deepEqual([0, 20_000, 60_000, 3_600_000, 12_000_000].map((ms) => span(ms, false)), ["—", "不到 1 分钟", "1 分钟", "1 小时", "3 小时 20 分钟"]);
  assert.equal(span(12_000_000, true), "3h 20m");
  assert.deepEqual([...names(["/a/web", "/b/web", "/c/api", ""]).values()], ["a/web", "b/web", "api", "不在仓库中"]);
  const clock = new Clock({ "2026-12-22": { '/a/"x",y': [90_000, 0], "": [0, 60_000] }, "2026-12-20": { "/a/z": [1, 1] } });
  assert.equal(csv(clock, "2026-12-21", "2026-12-23", false), '\ufeff日期,仓库,路径,工作（分钟）,等待（分钟）\r\n2026-12-22,"""x"",y","/a/""x"",y",1.5,0\r\n2026-12-22,不在仓库中,,0,1\r\n');
});

test("收下状态，存成一天一个文件，看得到，导得出；重起以后接着加", async () => {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-worklog-"));
  const home = path.join(data, "home");
  const app = path.join(data, "app");
  // Linux 的桌面上下载目录能改
  const linux = process.platform === "linux";
  const down = path.join(home, linux ? "下载" : "Downloads");
  for (const dir of [down, path.join(home, ".config"), path.join(app, ".git")]) fs.mkdirSync(dir, { recursive: true });
  if (linux) fs.writeFileSync(path.join(home, ".config", "user-dirs.dirs"), '# 注释\nXDG_DOWNLOAD_DIR="$HOME/下载"\n');
  const kept = path.join(data, "data");
  const env = { KUAI_PLUGIN_DATA: kept, HOME: home, USERPROFILE: home };
  const by = { lang: "zh-CN", ask: "1" };
  const file = path.join(kept, `${dayOf(Date.now())}.json`);
  const ran = () => JSON.parse(fs.readFileSync(file, "utf8"))[app][0];
  let before = 0;
  for (const first of [true, false]) {
    const one = stand([path.join(__dirname, "main.js")], { env, answers: { "host.ask": () => ({ values: { range: "week" } }) } });
    await one.hello();
    const push = (state) => one.call("events.push", { events: [{ kind: "session", at: Date.now(), first, state, session: { id: "t1", name: "x", cwd: app } }] });
    await push("running");
    await new Promise((resolve) => setTimeout(resolve, 200));
    await push("idle");
    assert.ok(ran() - before >= 150, `${ran()} ${before}`);
    before = ran();
    const page = (await one.call("view.open", { key: "a", page: "worklog", by })).result;
    assert.equal(page.title, "今天");
    assert.deepEqual(page.blocks[0].rows, [{ cells: ["app", "不到 1 分钟", "—"] }]);
    assert.deepEqual(page.side.map(({ text }) => text), ["今天", "本周"]);
    const saved = (await one.call("view.action", { key: "a", action: "export", by })).result;
    assert.equal(path.dirname(saved.open.file), down);
    assert.match(path.basename(saved.open.file), first ? /^工时 [\d-]+ – [\d-]+\.csv$/ : / \(2\)\.csv$/);
    assert.ok(fs.readFileSync(saved.open.file, "utf8").includes(`,app,${app},0,0\r\n`));
    assert.equal(await one.end(), 0);
  }
  fs.rmSync(data, { recursive: true });
});

test("工作树算主仓库，没有仓库的是空的", () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "kuai-worklog-")));
  const [app, tree] = [path.join(root, "app"), path.join(root, "tree")];
  fs.mkdirSync(path.join(app, ".git"), { recursive: true });
  fs.mkdirSync(path.join(tree, "src"), { recursive: true });
  fs.writeFileSync(path.join(tree, ".git"), `gitdir: ${path.join(app, ".git", "worktrees", "tree")}\n`);
  assert.equal(repoOf(path.join(tree, "src")), app);
  fs.rmSync(root, { recursive: true });
});
