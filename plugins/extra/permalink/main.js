// 命令：文件、仓库、提交、分支、链接的菜单里「复制网页链接」。文件的链接带着当前提交：以后文件改了、删了，
// 打开的还是现在这一版。
"use strict";

const path = require("node:path");

const { fail, run, serve, settings } = require("./kuai.js");
const { aliased, branchPage, commitPage, flavorOf, lineMark, page, web } = require("./web.js");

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

/** 远程 `remote` 的网页：`{base, flavor}`。没有的、认不出平台的抛错。 */
async function siteOf(ask, remote, signal) {
  if (!remote) throw fail("仓库没有远程", { en: "The repository has no remote" });
  const url = (await ask("remote", "get-url", remote)) ?? "";
  // 一台电脑几个账号的，远程写的是 ssh 配置里起的名字
  const alias = aliased(url);
  const site = web(url, alias && (await resolve(alias, signal)));
  if (!site) throw fail(`远程 ${remote} 没有网页`, { en: `The remote ${remote} has no web page` });
  const flavor = flavorOf(site.host, settings.flavor);
  if (!flavor) throw fail(`无法识别 ${site.host} 的托管平台，请在插件的设置中选择`, { en: `Cannot tell which platform ${site.host} runs. Choose it in the plugin settings` });
  return { base: site.base, flavor };
}

/** 分支：在哪个远程上叫什么。没推送过的 `pushed` 是 false，照同名的写。 */
async function branchOn(ask, { branch, remote }) {
  if (remote) return { remote, name: branch, pushed: true };
  const upstream = (await ask("for-each-ref", "--format=%(upstream:remotename) %(upstream:remoteref) %(upstream)", `refs/heads/${branch}`)) ?? "";
  // 跟着本地分支的，远程写作 `.`
  const [on, ref, tracking] = upstream.split("\n")[0].split(" ");
  if (on && on !== "." && ref) return { remote: on, name: ref.replace(/^refs\/heads\//, ""), pushed: (await ask("rev-parse", "-q", "--verify", tracking)) !== null };
  const other = await remoteOf(ask);
  return { remote: other, name: branch, pushed: (await ask("rev-parse", "-q", "--verify", `refs/remotes/${other}/${branch}`)) !== null };
}

/** 没推送的说一句：链接照给，推送以后就能打开。 */
function copied(link, pushed, by, what, en) {
  if (pushed) return { copy: link };
  const message = by.lang === "en" ? `${en} is not pushed yet. The link works after you push it` : `${what}尚未推送，推送后才能打开此链接`;
  return { copy: link, message };
}

async function copy({ target, by }, { signal }) {
  // 指着网址的链接本来就是网址
  if (target.kind === "link" && target.url) return { copy: target.url };
  const file = target.kind === "link" ? target.file : target.kind === "file" ? target.path : "";
  const cwd = file ? path.dirname(file) : target.path;
  const ask = (...args) => git(cwd, args, signal);
  await check(cwd, signal);

  if (target.kind === "branch") {
    const { remote, name, pushed } = await branchOn(ask, target);
    const { base, flavor } = await siteOf(ask, remote, signal);
    return copied(branchPage(base, flavor, name), pushed, by, "此分支", "This branch");
  }

  const commit = target.commit || (await ask("rev-parse", "-q", "--verify", "HEAD^{commit}"));
  if (!commit) throw fail("仓库中没有提交", { en: "The repository has no commits" });
  let dir = true;
  let inside = "";
  if (file) {
    // `100644 blob <编号>\t<从仓库根目录起的路径>`
    const found = /^\d+ (\w+) \w+\t([^]+)$/.exec((await ask("ls-tree", "-z", "--full-name", "HEAD", "--", path.basename(file))) ?? "");
    if (!found) throw fail("当前提交中没有此文件", { en: "This file is not in the current commit" });
    dir = found[1] === "tree";
    inside = found[2];
  }
  const remote = await remoteOf(ask);
  const { base, flavor } = await siteOf(ask, remote, signal);
  const pushed = await ask("for-each-ref", "--count=1", `--contains=${commit}`, `refs/remotes/${remote}`);
  if (target.commit) return copied(commitPage(base, flavor, commit), pushed, by, "此提交", "This commit");
  const link = page(base, flavor, commit, dir, inside) + (dir ? "" : lineMark(flavor, inside, target.line));
  return copied(link, pushed, by, "当前提交", "The current commit");
}

serve({ "command.run": copy });
