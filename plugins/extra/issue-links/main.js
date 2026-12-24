// 链接：工单号、`#12` 在清单里写了网址，由 Kuai 打开；提交号点了到这里：说是哪次提交，复制完整的编号。
"use strict";

const { fail, run, serve } = require("./kuai.js");

async function open({ text, cwd }, { signal }) {
  if (!cwd) throw fail("不知道是哪个仓库", { en: "Cannot tell which repository this is" });
  const args = ["log", "-1", "--no-show-signature", "--format=%H%n%s%n%an, %ad", "--date=short", `${text}^{commit}`, "--"];
  const { code, stdout, stderr } = await run("git", ["-C", cwd, ...args], { signal, env: { LC_ALL: "C" } });
  if (code !== 0) {
    if (/not a git repository/i.test(stderr)) throw fail("不在 Git 仓库中", { en: "Not in a Git repository" });
    // git 不肯打开：仓库是别的用户建的
    const why = /^fatal: (detected dubious ownership.*)$/m.exec(stderr)?.[1];
    if (why) throw fail(`Git 无法打开此仓库：${why}`, { en: `Git cannot open this repository: ${why}` });
    throw fail(`此仓库中没有提交 ${text}`, { en: `No commit ${text} in this repository` });
  }
  const [commit, ...about] = stdout.trim().split("\n");
  return { message: about.join("\n"), copy: commit };
}

serve({ "link.open": open });
