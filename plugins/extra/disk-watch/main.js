// 盯着磁盘：用到设置里的比例就报一次「磁盘将满」，腾出来以后再满才再报。填的位置检查不了的也报一次。
"use strict";

const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const timers = require("node:timers/promises");

const { codes, fail, load, log, notice, save, serve, sessions, settings } = require("./kuai.js");

/** 隔多久看一次 */
const EVERY = 5 * 60 * 1000;
/** 比通知的线低这么多才算腾出来了：在线上下来回跳的不反复报 */
const SLACK = 2;
/** 一个位置最多等多久：网络盘断开时会一直不回 */
const WAIT = 20_000;

const WHY = {
  ENOENT: ["不存在", "not found"],
  ENOTDIR: ["不存在", "not found"],
  EACCES: ["没有读取权限", "permission denied"],
  EPERM: ["没有读取权限", "permission denied"],
};

/** 填的位置：分号隔开，全角的也认；`~` 是主目录。没填是系统和主目录所在的磁盘。 */
function places(text) {
  const wanted = String(text ?? "")
    .split(/[;；]/)
    .map((one) => one.trim().replace(/^~(?=$|[\\/])/, () => os.homedir()))
    .filter(Boolean);
  return wanted.length > 0 ? wanted : [path.parse(process.env.SystemRoot ?? "/").root, os.homedir()];
}

/** 问了还没回的位置：不再叠一个上去 */
const asking = new Set();

/** 这个位置所在的磁盘：总共多大、用了百分之几、还剩多少。 */
async function measure(place, wait = WAIT) {
  const silent = () => fail("没有响应", { code: codes.TIMEOUT, en: "no response" });
  if (asking.has(place)) throw silent();
  asking.add(place);
  const work = (async () => {
    const { dev } = await fs.stat(place);
    const { bsize, blocks, bfree, bavail } = await fs.statfs(place);
    // 同 df 的算法：留给 root 的那部分不算能用的
    const used = blocks - bfree;
    // 一个盘上的几个子卷（btrfs、APFS）编号不同，大小和剩余一样
    return { place, same: [dev, `${blocks * bsize}/${bfree * bsize}`], percent: Math.ceil((used / Math.max(1, used + bavail)) * 100), free: bavail * bsize };
  })().finally(() => asking.delete(place));
  work.catch(() => {});
  const late = new AbortController();
  try {
    return await Promise.race([work, timers.setTimeout(wait, null, { signal: late.signal }).then(() => Promise.reject(silent()))]);
  } catch (err) {
    const [message, en] = WHY[err.code] ?? [err.message, err.en ?? err.message];
    throw fail(message, { en });
  } finally {
    late.abort();
  }
}

/** 各个磁盘用了多少（同一个盘上的几个位置只算头一个），和检查不了的位置。 */
async function look(wanted) {
  const seen = new Set();
  const disks = [];
  const bad = [];
  const found = await Promise.allSettled(wanted.map((place) => measure(place)));
  for (const [at, one] of found.entries()) {
    if (one.status === "rejected") {
      bad.push({ place: wanted[at], why: one.reason.message, en: one.reason.en });
      continue;
    }
    const { same, ...disk } = one.value;
    if (same.some((mark) => seen.has(mark))) continue;
    for (const mark of same) seen.add(mark);
    disks.push(disk);
  }
  return { disks, bad };
}

function size(bytes) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let at = 0;
  while (bytes >= 1024 && at < units.length - 1) {
    bytes /= 1024;
    at += 1;
  }
  return `${bytes >= 100 || at === 0 ? Math.round(bytes) : bytes.toFixed(1)} ${units[at]}`;
}

/** 正在运行的会话叫什么：磁盘一满，先出错的是它们。问不到不妨碍报。 */
async function running() {
  try {
    return (await sessions()).filter((one) => one.status === "running").map((one) => one.name);
  } catch (err) {
    log(`没问到会话：${err.message}`);
    return [];
  }
}

/** 报「磁盘将满」，回有没有人收。`failed`：刚没跑成的任务叫什么。 */
async function tell(disks, failed) {
  const list = (one, stop) => disks.map(one).join(stop);
  const busy = await running();
  return notice({
    kind: "low",
    title: list((disk) => `${disk.place} 已用 ${disk.percent}%`, "，"),
    title_en: list((disk) => `${disk.place} is ${disk.percent}% full`, ", "),
    text: [
      `剩余 ${list((disk) => size(disk.free), "、")}`,
      ...(failed ? [`任务「${failed}」刚才没有运行成功`] : []),
      ...(busy.length > 0 ? [`正在运行的会话：${busy.join("、")}`] : []),
    ].join("。"),
    text_en: [
      `${list((disk) => size(disk.free), ", ")} left`,
      ...(failed ? [`The task "${failed}" just failed`] : []),
      ...(busy.length > 0 ? [`Running sessions: ${busy.join(", ")}`] : []),
    ].join(". "),
  });
}

/** 报「无法检查磁盘」，回有没有人收。 */
function complain(bad) {
  return notice({
    kind: "unreadable",
    title: bad.map((one) => `无法检查 ${one.place}：${one.why}`).join("，"),
    title_en: bad.map((one) => `Cannot check ${one.place}: ${one.en}`).join(", "),
    text: "请在插件 disk-watch 的设置中核对「检查哪些位置」",
    text_en: "Check \"Locations to check\" in the settings of the plugin disk-watch",
  });
}

/** 报过的位置，两类各记各的。没人收的不记：先装的插件、后加的通知渠道，加了以后还要报。 */
const TOLD = "told.json";

/** 看一遍。`failed`：刚没跑成的任务叫什么，这时满着的都报，不管报没报过。 */
async function check(failed) {
  const { disks, bad } = await look(places(settings.paths));
  const kept = load(TOLD, {});
  const told = { low: new Set(kept.low), bad: new Set(kept.bad) };

  const low = disks.filter((disk) => disk.percent >= settings.percent);
  const news = failed === undefined ? low.filter((disk) => !told.low.has(disk.place)) : low;
  const heard = news.length > 0 && (await tell(news, failed));
  // 没降到线下面一截的还算满着
  const still = disks.filter((disk) => told.low.has(disk.place) && disk.percent > settings.percent - SLACK);
  const full = [...still, ...(heard ? news : [])].map((disk) => disk.place);

  for (const one of bad) log(`无法检查 ${one.place}：${one.why}`);
  const broken = bad.filter((one) => !told.bad.has(one.place));
  const known = broken.length > 0 && (await complain(broken));
  const missing = bad.filter((one) => told.bad.has(one.place) || known).map((one) => one.place);

  save(TOLD, { low: [...new Set(full)], bad: missing });
}

/** 正在看的那一遍：没看完又要看的，看完再看 */
let looking = Promise.resolve();
const lookAgain = (failed) => (looking = looking.then(() => check(failed)).catch((err) => log(`没报出去：${err.message}`)));

module.exports = { look, measure, places };

if (require.main === module) {
  serve(
    {
      "events.push"({ events }) {
        const last = events.filter((event) => event.kind === "task_failed").at(-1);
        // 先回收到了，再慢慢看
        if (last) void lookAgain(last.task?.name ?? "");
      },
    },
    {
      start() {
        // 握完手才问得了 kuaid
        setTimeout(lookAgain, 1000);
        setInterval(lookAgain, EVERY);
      },
    },
  );
}
