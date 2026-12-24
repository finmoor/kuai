// 工时：订阅会话的状态，记下各仓库每天 AI 工作、等待用户各多久；标题栏里的一个页面，按天、按周看；导出成 CSV。
"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { askUser, dataDir, fail, load, log, pages, save, serve } = require("./kuai.js");
const { Clock, TICK, csv, dayOf, names, shift, span, startOf } = require("./clock.js");

const english = (by) => by?.lang === "en";

/** 一天一个文件 */
const FILE = /^(\d{4}-\d\d-\d\d)\.json$/;
const clock = new Clock(
  Object.fromEntries(
    fs
      .readdirSync(dataDir())
      .map((name) => FILE.exec(name)?.[1])
      .filter(Boolean)
      .map((day) => [day, load(`${day}.json`, {})]),
  ),
);

/** 存改过的几天。这一次存不了的（正被别的程序占着）留到下一次。 */
function store() {
  for (const day of clock.dirty) {
    try {
      save(`${day}.json`, clock.days.get(day));
    } catch (err) {
      return log(err.message);
    }
    clock.dirty.delete(day);
  }
}

function beat() {
  const now = Date.now();
  clock.tick(now);
  for (const day of clock.expire(now)) {
    for (const end of ["", ".bak", ".broken"]) fs.rmSync(path.join(dataDir(), `${day}.json${end}`), { force: true });
  }
  store();
}

/** 星期一是第一天。 */
const weekOf = (day) => shift(day, -((startOf(day).getDay() + 6) % 7));

/** 左栏：最近 30 天、有记录的各周。编号是 `day/2026-12-23`、`week/2026-12-21`。 */
function side(now, en) {
  const today = dayOf(now);
  const short = (day) => (day.slice(0, 4) === today.slice(0, 4) ? day.slice(5) : day);
  const days = [...clock.days.keys()].sort().reverse();
  const dayName = (day) => (day === today ? (en ? "Today" : "今天") : day === shift(today, -1) ? (en ? "Yesterday" : "昨天") : short(day));
  const week = weekOf(today);
  const weekName = (one) => {
    if (one === week) return en ? "This week" : "本周";
    if (one === shift(week, -7)) return en ? "Last week" : "上周";
    return `${short(one)} – ${short(shift(one, 6))}`;
  };
  const total = (from, to) => span(clock.sum(from, to).reduce((all, { run }) => all + run, 0), en);
  const recent = [...new Set([today, ...days.filter((day) => day > shift(today, -30))])];
  const weeks = [...new Set([week, ...days.map(weekOf)])];
  return [
    ...recent.map((day) => ({ id: `day/${day}`, text: dayName(day), detail: total(day, day), group: en ? "By day" : "按天" })),
    ...weeks.map((one) => ({ id: `week/${one}`, text: weekName(one), detail: total(one, shift(one, 6)), group: en ? "By week" : "按周" })),
  ];
}

function show(view) {
  beat();
  const now = Date.now();
  const en = english(view.by);
  const items = side(now, en);
  // 没选过、选着的那天过期了：今天
  if (!items.some(({ id }) => id === view.item)) view.item = `day/${dayOf(now)}`;
  const [kind, from] = view.item.split("/");
  const rows = clock.sum(from, kind === "week" ? shift(from, 6) : from);
  const named = names(rows.map(({ repo }) => repo), en);
  const line = (name, run, wait) => ({ cells: [name, span(run, en), span(wait, en)] });
  const lines = rows.map(({ repo, run, wait }) => line(named.get(repo), run, wait));
  const add = (what) => rows.reduce((all, one) => all + one[what], 0);
  if (rows.length > 1) lines.push(line(en ? "Total" : "合计", add("run"), add("wait")));
  return {
    item: view.item,
    title: items.find(({ id }) => id === view.item).text,
    side: items,
    buttons: [{ id: "export", text: en ? "Export…" : "导出…" }],
    blocks: rows.length
      ? [
          {
            kind: "table",
            columns: [
              { name: en ? "Repository" : "仓库" },
              { name: en ? "Working" : "工作", align: "right" },
              { name: en ? "Waiting for you" : "等待您", align: "right" },
            ],
            rows: lines,
          },
        ]
      : [{ kind: "text", text: en ? "No records" : "暂无记录" }],
  };
}

/** Linux 的桌面上改过的下载目录；没改过、没有桌面的是空的。 */
function moved(home) {
  try {
    const text = fs.readFileSync(path.join(home, ".config", "user-dirs.dirs"), "utf8");
    return (/^XDG_DOWNLOAD_DIR="(.+)"/m.exec(text)?.[1] ?? "").replace(/^\$HOME(?=\/|$)/, () => home);
  } catch {
    return "";
  }
}

/** 主机的下载目录；没有的是主目录。 */
function downloads() {
  const home = os.homedir();
  const wanted = [process.platform === "linux" ? moved(home) : "", path.join(home, "Downloads")];
  return wanted.find((dir) => dir && fs.statSync(dir, { throwIfNoEntry: false })?.isDirectory()) ?? home;
}

/** 写一个新文件，不盖掉已有的：重名的加「 (2)」。 */
function write(dir, name, text) {
  for (let n = 1; ; n++) {
    const file = path.join(dir, `${name}${n > 1 ? ` (${n})` : ""}.csv`);
    try {
      fs.writeFileSync(file, text, { flag: "wx" });
      return file;
    } catch (err) {
      if (err.code !== "EEXIST") throw fail(`无法写入 ${file}：${err.message}`, { en: `Cannot write ${file}: ${err.message}` });
    }
  }
}

async function exportAs({ by }) {
  beat();
  const en = english(by);
  if (!clock.days.size) return { message: en ? "No records" : "暂无记录" };
  const { range } = await askUser(by, {
    title: en ? "Export work log" : "导出工时",
    fields: [
      {
        id: "range",
        label: en ? "Range" : "范围",
        kind: "choice",
        options: ["week", "month", "last", "all"],
        option_names: en ? ["This week", "This month", "Last month", "All"] : ["本周", "本月", "上月", "全部"],
        default: "month",
      },
    ],
    confirm: en ? "Export" : "导出",
  });
  const today = dayOf(Date.now());
  const month = `${today.slice(0, 7)}-01`;
  const last = shift(month, -1);
  const [from, to] = {
    week: [weekOf(today), today],
    month: [month, today],
    last: [`${last.slice(0, 7)}-01`, last],
    all: [[...clock.days.keys()].sort()[0], today],
  }[range];
  const file = write(downloads(), `${en ? "worklog" : "工时"} ${from} – ${to}`, csv(clock, from, to, en));
  return { message: en ? `Saved to ${file}` : `已保存到 ${file}`, open: { file } };
}

// 被叫停时把最后一段记上
process.on("exit", beat);

const board = pages({ worklog: { show, every: 60_000, actions: { export: exportAs } } });

serve(
  {
    ...board.methods,
    "command.run": exportAs,
    "events.push"({ events }) {
      for (const event of events) if (event.kind === "session") clock.take(event, Date.now());
      store();
    },
  },
  {
    on: board.on,
    start() {
      setInterval(beat, TICK);
    },
  },
);
