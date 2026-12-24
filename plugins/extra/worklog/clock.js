// 工时的数据：各个会话的状态换算成各仓库每天多久。不碰协议。
"use strict";

const fs = require("node:fs");
const path = require("node:path");

/** 隔多久记一次（毫秒） */
const TICK = 30_000;
/** 两次隔得比这久：电脑睡着了、进程被停住过，中间那段不算 */
const GAP = 3 * TICK;
/** 留几天 */
const KEEP = 366;

/** 要记的两种状态，在一天的记录里的位置 */
const KINDS = { running: 0, waiting: 1 };

const two = (n) => String(n).padStart(2, "0");
const dayOf = (at) => {
  const date = new Date(at);
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
};
/** `day`（2026-12-23）当天零点，往后 `more` 天。 */
const startOf = (day, more = 0) => {
  const [year, month, date] = day.split("-").map(Number);
  return new Date(year, month - 1, date + more);
};
const shift = (day, more) => dayOf(startOf(day, more));

/** 目录所在的仓库：往上找 `.git`；工作树算到它的主仓库。不在仓库里的、读不了的（断开了的网络盘）是空的。 */
function repoOf(dir) {
  try {
    for (let at = path.resolve(dir); ; at = path.dirname(at)) {
      const git = path.join(at, ".git");
      const found = fs.statSync(git, { throwIfNoEntry: false });
      if (found?.isDirectory()) return at;
      if (found) {
        // `gitdir: /repo/.git/worktrees/名字`
        const main = /^gitdir: (.+)[/\\]\.git[/\\]worktrees[/\\][^/\\]+\s*$/m.exec(fs.readFileSync(git, "utf8"));
        return main ? path.resolve(main[1]) : at;
      }
      if (path.dirname(at) === at) return "";
    }
  } catch {
    return "";
  }
}

/**
 * 记到哪了。`days`：哪天 → 仓库（不在仓库里是空的）→ `[工作了, 等了]`（毫秒）。
 *
 * 时间是一段段加上去的：每隔 `TICK`、状态每变一次，把上次到现在这一段加给在工作、在等的会话。所以进程没了最多少
 * 记一段，不会把停掉的时间算进去。
 */
class Clock {
  constructor(days = {}) {
    this.days = new Map(Object.entries(days));
    /** 开着的会话：编号 → `{repo, state}` */
    this.open = new Map();
    this.last = 0;
    /** 改过、还没存的 */
    this.dirty = new Set();
  }

  /** 记到 `now`。 */
  tick(now) {
    const from = this.last;
    // 时钟往回拨的从新的时刻记起
    this.last = now;
    if (!from || now <= from || now - from > GAP) return;
    for (const { repo, state } of this.open.values()) {
      if (state in KINDS) this.add(repo, KINDS[state], from, now);
    }
  }

  /** 加一段，跨零点的分到两天。 */
  add(repo, kind, from, to) {
    for (let at = from; at < to; ) {
      const day = dayOf(at);
      const end = Math.min(to, startOf(day, 1).getTime());
      const repos = this.days.get(day) ?? {};
      (repos[repo] ??= [0, 0])[kind] += end - at;
      this.days.set(day, repos);
      this.dirty.add(day);
      at = end;
    }
  }

  /** 会话的状态变了（`events.push` 里 `session` 那一类的）。 */
  take({ at, session, state, first }, now, repo = repoOf(session.cwd)) {
    // 插件刚起来时给的那一遍（`first`）说的是现在的样子：`at` 是以前变的，那以后的上次运行时记过了
    if (first) this.tick(now);
    // 晚到的从现在算起：前面那段已经照原来的状态记了
    else if (at > this.last || !this.last) this.tick(Math.min(at, now));
    if (state === "closed") this.open.delete(session.id);
    else this.open.set(session.id, { repo, state });
  }

  /** 太久以前的几天，去掉，回是哪几天。 */
  expire(now) {
    const first = shift(dayOf(now), -KEEP);
    const old = [...this.days.keys()].filter((day) => day < first);
    for (const day of old) this.days.delete(day);
    return old;
  }

  /** `from` 到 `to` 这几天各仓库加起来，久的在前：`[{repo, run, wait}]`。 */
  sum(from, to) {
    const all = new Map();
    for (const [day, repos] of this.days) {
      if (day < from || day > to) continue;
      for (const [repo, [run, wait]] of Object.entries(repos)) {
        const one = all.get(repo) ?? { repo, run: 0, wait: 0 };
        all.set(repo, { repo, run: one.run + run, wait: one.wait + wait });
      }
    }
    return [...all.values()].sort((a, b) => b.run + b.wait - a.run - a.wait);
  }
}

/** 各个仓库显示的名字，同名的写上一级目录。 */
function names(repos, en) {
  const base = (repo) => path.basename(repo) || repo;
  return new Map(
    repos.map((repo) => {
      if (!repo) return [repo, en ? "No repository" : "不在仓库中"];
      const twin = repos.some((other) => other !== repo && base(other) === base(repo));
      return [repo, twin ? `${path.basename(path.dirname(repo))}/${base(repo)}` : base(repo)];
    }),
  );
}

/** 时长写成「3 小时 20 分钟」。 */
function span(ms, en) {
  if (!ms) return "—";
  const minutes = Math.round(ms / 60_000);
  if (!minutes) return en ? "< 1m" : "不到 1 分钟";
  const [hours, rest] = [Math.floor(minutes / 60), minutes % 60];
  const parts = [hours && (en ? `${hours}h` : `${hours} 小时`), rest && (en ? `${rest}m` : `${rest} 分钟`)];
  return parts.filter(Boolean).join(" ");
}

/** 一天一仓库一行的 CSV，时长是分钟。带 BOM：不带的 Excel 认不出中文。 */
function csv(clock, from, to, en) {
  const cell = (text) => (/[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text);
  const minutes = (ms) => String(Math.round(ms / 6000) / 10);
  const rows = [en ? ["Date", "Repository", "Path", "Working (min)", "Waiting (min)"] : ["日期", "仓库", "路径", "工作（分钟）", "等待（分钟）"]];
  const days = [...clock.days.keys()].filter((day) => day >= from && day <= to).sort();
  const named = names(clock.sum(from, to).map(({ repo }) => repo), en);
  for (const day of days) {
    for (const { repo, run, wait } of clock.sum(day, day)) rows.push([day, named.get(repo), repo, minutes(run), minutes(wait)]);
  }
  return `\ufeff${rows.map((row) => row.map(cell).join(",")).join("\r\n")}\r\n`;
}

module.exports = { Clock, GAP, KEEP, TICK, csv, dayOf, names, repoOf, shift, span, startOf };
