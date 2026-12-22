// 命令：文件、仓库菜单里「复制网页链接」。链接带着当前提交：以后文件改了、删了，打开的还是现在这一版。
"use strict";

const path = require("node:path");

const { fail, run, serve, settings } = require("./kuai.js");
const { aliased, flavorOf, page, web } = require("./web.js");

/** 在 `cwd` 里运行 git，回它写的（去掉末尾的换行）；退出码不是 0 的回 null。 */
async function git(cwd, args, signal) {
  const { code, stdout } = await run("git", ["-C", cwd, ...args], { signal });
  return code === 0 ? stdout.replace(/[\r\n\0]+$/, "") : null;
}

/** `cwd` 不在仓库里、git 不肯打开（仓库是别的用户建的）的抛错。 */
async function check(cwd, signal) {
  const { code, stderr } = await run("git", ["-C", cwd, "rev-parse", "--git-dir"], { signal, env: { LC_ALL: "C" } });
  if (code === 0) return;
  if (/not a git repository/i.test(stderr)) throw fail("不在 Git 仓库中", { en: "Not in a Git repository" });
  const why = /^fatal: (.+)$/m.exec(stderr)?.[1] ?? stderr.trim();
  throw fail(`Git 无法打开此仓库：${why}`, { en: `Git cannot open this repository: ${why}` });
}

/** 用哪个远程：当前分支的上游在哪个远程，没有就 origin，再没有就头一个。 */
async function remoteOf(ask) {
  const branch = await ask("symbolic-ref", "-q", "HEAD");
  const upstream = branch && (await ask("for-each-ref", "--format=%(upstream:remotename)", branch));
  if (upstream && upstream !== ".") return upstream;
  const all = ((await ask("remote")) ?? "").split("\n").filter(Boolean);
  return all.includes("origin") ? "origin" : (all[0] ?? "");
}

/** `~/.ssh/config` 里这个名字真正连到哪台：只读配置，不联网。没有 ssh 的是空的。 */
async function resolve(host, signal) {
  try {
    const { code, stdout } = await run("ssh", ["-G", "--", host], { signal, timeout: 5000 });
    return (code === 0 && /^hostname (.+?)\r?$/m.exec(stdout)?.[1]) || "";
  } catch (err) {
    signal.throwIfAborted();
    return "";
  }
}

async function copy({ target, by }, { signal }) {
  const repo = target.kind === "repo";
  const cwd = repo ? target.path : path.dirname(target.path);
  const ask = (...args) => git(cwd, args, signal);

  await check(cwd, signal);
  const commit = await ask("rev-parse", "-q", "--verify", "HEAD^{commit}");
  if (!commit) throw fail("仓库中没有提交", { en: "The repository has no commits" });

  let dir = true;
  let inside = "";
  if (!repo) {
    // `100644 blob <编号>\t<从仓库根目录起的路径>`
    const found = /^\d+ (\w+) \w+\t([^]+)$/.exec((await ask("ls-tree", "-z", "--full-name", "HEAD", "--", path.basename(target.path))) ?? "");
    if (!found) throw fail("当前提交中没有此文件", { en: "This file is not in the current commit" });
    dir = found[1] === "tree";
    inside = found[2];
  }

  const remote = await remoteOf(ask);
  if (!remote) throw fail("仓库没有远程", { en: "The repository has no remote" });
  const url = (await ask("remote", "get-url", remote)) ?? "";
  // 一台电脑几个账号的，远程写的是 ssh 配置里起的名字
  const alias = aliased(url);
  const site = web(url, alias && (await resolve(alias, signal)));
  if (!site) throw fail(`远程 ${remote} 没有网页`, { en: `The remote ${remote} has no web page` });
  const flavor = flavorOf(site.host, settings.flavor);
  if (!flavor) throw fail(`无法识别 ${site.host} 的托管平台，请在插件的设置中选择`, { en: `Cannot tell which platform ${site.host} runs. Choose it in the plugin settings` });

  const pushed = await ask("for-each-ref", "--count=1", `--contains=${commit}`, `refs/remotes/${remote}`);
  const message = by.lang === "en" ? "The current commit is not pushed yet. The link works after you push it" : "当前提交尚未推送，推送后才能打开此链接";
  return { copy: page(site.base, flavor, commit, dir, inside), ...(pushed ? {} : { message }) };
}

serve({ "command.run": copy });
