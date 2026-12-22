// 链接：工单号、`#12` 在清单里写了网址，由 Kuai 打开；提交号点了到这里：说是哪次提交，复制完整的编号。
"use strict";

const { execFile } = require("node:child_process");

const { fail, serve } = require("./kuai.js");

/** 在 `cwd` 里运行 git，回它写的；退出码不是 0 的回 null。 */
function git(cwd, args, signal) {
  return new Promise((resolve, reject) => {
    execFile("git", ["-C", cwd, ...args], { signal, windowsHide: true }, (err, stdout) => {
      if (!err) return resolve(stdout.trim());
      if (typeof err.code === "number") return resolve(null);
      reject(err.code === "ENOENT" ? fail("未找到 git 命令", { en: "git command not found" }) : err);
    });
  });
}

async function open({ text, cwd }, { signal }) {
  if (!cwd) throw fail("不知道是哪个仓库", { en: "Cannot tell which repository this is" });
  const found = await git(cwd, ["log", "-1", "--format=%H%n%s%n%an, %ad", "--date=short", `${text}^{commit}`, "--"], signal);
  if (!found) throw fail(`此仓库中没有提交 ${text}`, { en: `No commit ${text} in this repository` });
  const [commit, ...about] = found.split("\n");
  return { message: about.join("\n"), copy: commit };
}

serve({ "link.open": open });
