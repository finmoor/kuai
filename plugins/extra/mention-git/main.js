// `@` 候选：照编号、说明、作者找提交，照名字找分支和标签。
"use strict";

const { execFile } = require("node:child_process");

const { serve } = require("./kuai.js");

/** 只在最近这么多次提交里找：再多就赶不上 2 秒了 */
const COMMITS = 5000;
/** 打字时每个字问一次，读过的这么久（毫秒）以内接着用 */
const FRESH = 5000;

/** 在 `cwd` 里运行 git，一行拆成几栏；不是仓库、没有 git 的是空的。 */
function rows(cwd, args) {
  return new Promise((resolve) => {
    execFile("git", ["-C", cwd, ...args], { windowsHide: true, maxBuffer: 1 << 26, timeout: 20000 }, (err, stdout) => {
      resolve(err ? [] : stdout.split("\n").filter(Boolean).map((line) => line.split("\x1f")));
    });
  });
}

const kept = new Map();

/** 同 `rows`，刚读过的不再读。 */
function recent(cwd, args) {
  const key = [cwd, ...args].join("\0");
  const old = kept.get(key);
  if (old && Date.now() - old.at < FRESH) return old.rows;
  const found = rows(cwd, args);
  kept.clear();
  kept.set(key, { at: Date.now(), rows: found });
  return found;
}

/** 对得上的，`rank` 小的在前，一样的照原来的先后；对不上的 `rank` 是 -1。 */
function pick(list, limit, rank) {
  return list
    .map((row) => [rank(row), row])
    .filter(([at]) => at >= 0)
    .sort((a, b) => a[0] - b[0])
    .slice(0, limit)
    .map(([, row]) => row);
}

const list = {
  async commit(cwd, query, limit) {
    const all = await recent(cwd, ["log", "--exclude=refs/stash", "--all", `--max-count=${COMMITS}`, "--format=%H%x1f%h%x1f%s%x1f%an%x1f%as"]);
    const found = pick(all, limit, ([commit, , subject, author]) =>
      commit.startsWith(query) ? 0 : subject.toLowerCase().includes(query) ? 1 : author.toLowerCase().includes(query) ? 2 : -1,
    );
    return found.map(([, short, subject, author, date]) => ({ text: `${short} (${subject})`, label: `${short} ${subject}`, detail: `${author}, ${date}` }));
  },

  async ref(cwd, query, limit) {
    const format = "--format=%(refname)%1f%(refname:short)%1f%(creatordate:short)%1f%(subject)";
    const all = await recent(cwd, ["for-each-ref", "--sort=-creatordate", format, "refs/heads", "refs/tags", "refs/remotes"]);
    const found = pick(all, limit, ([full, name]) => {
      const at = name.toLowerCase().indexOf(query);
      if (at < 0 || full.endsWith("/HEAD")) return -1;
      return (full.startsWith("refs/remotes/") ? 2 : 0) + (at === 0 ? 0 : 1);
    });
    return found.map(([, name, date, subject]) => ({ text: name, label: name, detail: [date, subject].filter(Boolean).join(", ") }));
  },
};

serve({
  "mention.list": async ({ mention, query, cwd, limit }) => ({ items: cwd ? await list[mention](cwd, query.toLowerCase(), limit) : [] }),
});
