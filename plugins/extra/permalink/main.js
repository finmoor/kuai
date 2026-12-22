// 命令：文件、仓库菜单里「复制网页链接」。链接带着当前提交：以后文件改了、删了，打开的还是现在这一版。
"use strict";

const { execFile } = require("node:child_process");
const path = require("node:path");

const { fail, serve, settings } = require("./kuai.js");
const { flavorOf, page, web } = require("./web.js");

/** 在 `cwd` 里运行 git，回它写的（去掉末尾的换行）；退出码不是 0 的回 null。 */
function git(cwd, args, signal) {
  return new Promise((resolve, reject) => {
    execFile("git", ["-C", cwd, ...args], { signal, windowsHide: true, maxBuffer: 1 << 24 }, (err, stdout) => {
      if (!err) return resolve(stdout.replace(/[\r\n\0]+$/, ""));
      if (typeof err.code === "number") return resolve(null);
      reject(err.code === "ENOENT" ? fail("未找到 git 命令", { en: "git command not found" }) : err);
    });
  });
}

/** 用哪个远程：当前分支的上游在哪个远程，没有就 origin，再没有就头一个。 */
async function remoteOf(run) {
  const branch = await run("symbolic-ref", "-q", "HEAD");
  const upstream = branch && (await run("for-each-ref", "--format=%(upstream:remotename)", branch));
  if (upstream && upstream !== ".") return upstream;
  const all = ((await run("remote")) ?? "").split("\n").filter(Boolean);
  return all.includes("origin") ? "origin" : (all[0] ?? "");
}

async function copy({ target, by }, { signal }) {
  const repo = target.kind === "repo";
  const run = (...args) => git(repo ? target.path : path.dirname(target.path), args, signal);

  if ((await run("rev-parse", "--git-dir")) === null) throw fail("不在 Git 仓库中", { en: "Not in a Git repository" });
  const commit = await run("rev-parse", "-q", "--verify", "HEAD^{commit}");
  if (!commit) throw fail("仓库中没有提交", { en: "The repository has no commits" });

  let dir = true;
  let inside = "";
  if (!repo) {
    // `100644 blob <编号>\t<从仓库根目录起的路径>`
    const found = /^\d+ (\w+) \w+\t([^]+)$/.exec((await run("ls-tree", "-z", "--full-name", "HEAD", "--", path.basename(target.path))) ?? "");
    if (!found) throw fail("当前提交中没有此文件", { en: "This file is not in the current commit" });
    dir = found[1] === "tree";
    inside = found[2];
  }

  const remote = await remoteOf(run);
  if (!remote) throw fail("仓库没有远程", { en: "The repository has no remote" });
  const site = web((await run("remote", "get-url", remote)) ?? "");
  if (!site) throw fail(`远程 ${remote} 没有网页`, { en: `The remote ${remote} has no web page` });
  const flavor = settings.flavor === "auto" ? flavorOf(site.host) : settings.flavor;
  if (!flavor) throw fail(`无法识别 ${site.host} 的托管平台，请在插件的设置中选择`, { en: `Cannot tell which platform ${site.host} runs. Choose it in the plugin settings` });

  const pushed = await run("for-each-ref", "--count=1", `--contains=${commit}`, `refs/remotes/${remote}`);
  const message = by.lang === "en" ? "The current commit is not pushed yet. The link works after you push it" : "当前提交尚未推送，推送后才能打开此链接";
  return { copy: page(site.base, flavor, commit, dir, inside), ...(pushed ? {} : { message }) };
}

serve({ "command.run": copy });
