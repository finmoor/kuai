// 盯着磁盘：用到设置里的比例就报一次「磁盘将满」，腾出来以后再满才再报。
"use strict";

const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");

const { load, log, notice, save, serve, sessions, settings } = require("./kuai.js");

/** 隔多久看一次 */
const EVERY = 5 * 60 * 1000;
/** 比通知的线低这么多才算腾出来了：在线上下来回跳的不反复报 */
const SLACK = 2;

/** 要看哪些位置：设置里填的，没填是系统和主目录所在的磁盘。 */
function places() {
  const wanted = String(settings.paths ?? "").split(";").map((one) => one.trim()).filter(Boolean);
  return wanted.length > 0 ? wanted : [path.parse(process.env.SystemRoot ?? "/").root, os.homedir()];
}

/** 各个磁盘用了多少（同一个盘上的几个位置只算头一个）。 */
async function look() {
  const seen = new Set();
  const disks = [];
  for (const place of places()) {
    try {
      const { dev } = await fs.stat(place);
      if (seen.has(dev)) continue;
      seen.add(dev);
      const { bsize, blocks, bfree, bavail } = await fs.statfs(place);
      // 同 df 的算法：留给 root 的那部分不算能用的
      const used = blocks - bfree;
      disks.push({ place, percent: Math.ceil((used / Math.max(1, used + bavail)) * 100), free: bavail * bsize });
    } catch (err) {
      log(`看不了 ${place}：${err.message}`);
    }
  }
  return disks;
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

/** 看一遍。`failed`：刚没跑成的任务叫什么，这时满着的都报，不管报没报过。 */
async function check(failed) {
  const disks = await look();
  const told = new Set(load("told.json", []));
  const low = disks.filter((disk) => disk.percent >= settings.percent);
  const news = failed === undefined ? low.filter((disk) => !told.has(disk.place)) : low;
  if (news.length > 0) {
    const list = (one, stop) => news.map(one).join(stop);
    const busy = await running();
    await notice({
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
  // 报出去了才记
  save("told.json", disks.filter((disk) => disk.percent >= settings.percent || (told.has(disk.place) && disk.percent > settings.percent - SLACK)).map((disk) => disk.place));
}

const lookAgain = (failed) => check(failed).catch((err) => log(`没报出去：${err.message}`));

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
