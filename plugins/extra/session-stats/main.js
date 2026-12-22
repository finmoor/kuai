// 会话详情里的「改动统计」：会话所在的仓库里还没推送的改动，按目录加起来，开着的时候跟着变。
"use strict";

const { pages, run, serve } = require("./kuai.js");
const { byFolder, numstat, total, untracked } = require("./stats.js");

/** 空的树：一个提交都没有的仓库和它比 */
const EMPTY = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/** 在 `cwd` 里运行 git，回它写的；退出码不是 0 的回 null。不抢仓库的锁：旁边的 AI 正在用。 */
async function git(cwd, ...args) {
  const { code, stdout } = await run("git", ["--no-optional-locks", "-C", cwd, ...args]);
  return code === 0 ? stdout : null;
}

async function show({ target, by }) {
  const en = by?.lang === "en";
  const says = (text) => ({ blocks: [{ kind: "text", text }] });
  const root = (await git(target.path, "rev-parse", "--show-toplevel"))?.trimEnd();
  if (!root) return says(en ? "Not in a Git repository" : "不在 Git 仓库中");

  const head = (await git(root, "rev-parse", "-q", "--verify", "HEAD^{commit}"))?.trim();
  // 有上游的连没推送的提交一起算，没有的只算没提交的
  const pushed = head && (await git(root, "merge-base", "HEAD", "@{upstream}"))?.trim();
  const base = pushed || head || EMPTY;
  const [diff, fresh, status, ahead] = await Promise.all([
    git(root, "diff", "--no-ext-diff", "--numstat", "-z", "-M", base, "--"),
    git(root, "ls-files", "--others", "--exclude-standard", "-z"),
    git(root, "status", "--porcelain", "-z", "--no-renames", "--untracked-files=all"),
    pushed ? git(root, "rev-list", "--count", `${pushed}..HEAD`) : null,
  ]);
  const files = [...numstat(diff ?? ""), ...(await untracked(root, (fresh ?? "").split("\0").filter(Boolean)))];
  if (!files.length) return says(en ? "No changes" : "暂无改动");

  const sum = total(files);
  const { shown, rest } = byFolder(files);
  const dirty = (status ?? "").split("\0").filter(Boolean).length;
  const commits = Number(ahead) || 0;
  const count = (n, one, many, zh) => (en ? `${n} ${n === 1 ? one : many}` : `${n} ${zh}`);
  const pairs = [
    [en ? "Changed" : "改动", `${count(files.length, "file", "files", "个文件")} · +${sum.add} −${sum.del}`],
    [en ? "Uncommitted" : "未提交", dirty ? count(dirty, "file", "files", "个文件") : en ? "None" : "无"],
    ...(pushed ? [[en ? "Unpushed" : "未推送", commits ? count(commits, "commit", "commits", "个提交") : en ? "None" : "无"]] : []),
  ];
  const rows = shown.map((one) => ({ cells: [one.name === "/" ? (en ? "(root)" : "（根目录）") : one.name, one.add, one.del] }));
  if (rest) rows.push({ cells: [en ? `${rest.folders} more` : `其他 ${rest.folders} 个目录`, rest.add, rest.del] });
  return {
    blocks: [
      { kind: "pairs", pairs },
      {
        kind: "table",
        columns: [
          { name: en ? "Folder" : "目录" },
          { name: en ? "Added" : "新增", align: "right" },
          { name: en ? "Deleted" : "删除", align: "right" },
        ],
        rows,
      },
    ],
  };
}

const board = pages({ stats: { show, every: 3000 } });
serve(board.methods, { on: board.on });
