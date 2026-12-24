// 待办的数据：增删改、按仓库分组、完成的留多久。不碰协议。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

/** 完成的留 30 天 */
const KEEP = 30 * 24 * 3600 * 1000;
/** 一条最多几个字 */
const LONGEST = 500;

/** 写成一行，太长的截断。 */
const tidy = (text) => [...text.replace(/\s+/g, " ").trim()].slice(0, LONGEST).join("");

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

/** `items`：`[{id, text, repo, from, at, done}]`，`from` 是哪个会话、哪个文件里加的，`done` 是完成的时刻。 */
class List {
  constructor(items = []) {
    this.items = items.filter((one) => one?.id && one.text);
  }

  add({ text, repo = "", from = null }, now) {
    const line = tidy(text);
    if (!line) return false;
    this.items.unshift({ id: crypto.randomUUID(), text: line, repo, from, at: now, done: 0 });
    return true;
  }

  find(id) {
    return this.items.find((one) => one.id === id);
  }

  remove(which) {
    const had = this.items.length;
    this.items = this.items.filter((one) => !which(one));
    return had - this.items.length;
  }

  /** 完成了太久的去掉，回去掉了几条。 */
  expire(now) {
    return this.remove((one) => one.done && now - one.done > KEEP);
  }

  /** 左栏：各个仓库和还剩几条。同名的写上一级目录。 */
  repos() {
    const all = new Map();
    for (const one of this.items) {
      if (one.repo) all.set(one.repo, (all.get(one.repo) ?? 0) + (one.done ? 0 : 1));
    }
    const base = (repo) => path.basename(repo) || repo;
    const named = [...all].map(([repo, left]) => {
      const twin = [...all.keys()].some((other) => other !== repo && base(other) === base(repo));
      return { repo, left, name: twin ? `${path.basename(path.dirname(repo))}/${base(repo)}` : base(repo) };
    });
    return named.sort((a, b) => a.name.localeCompare(b.name));
  }
}

/** 时刻写成「09:40」「昨天 09:40」「12-19」「2025-12-19」。 */
function when(at, now, en) {
  const [then, today] = [new Date(at), new Date(now)];
  const two = (n) => String(n).padStart(2, "0");
  const midnight = new Date(today.getFullYear(), today.getMonth(), today.getDate());
  const time = `${two(then.getHours())}:${two(then.getMinutes())}`;
  if (then >= midnight) return time;
  midnight.setDate(midnight.getDate() - 1);
  if (then >= midnight) return `${en ? "Yesterday" : "昨天"} ${time}`;
  const day = `${two(then.getMonth() + 1)}-${two(then.getDate())}`;
  return then.getFullYear() === today.getFullYear() ? day : `${then.getFullYear()}-${day}`;
}

module.exports = { KEEP, List, repoOf, tidy, when };
