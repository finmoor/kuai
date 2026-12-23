// 从远程地址拼出网页地址。只拼，不联网。
"use strict";

/** 走 443 端口的 SSH 用的是另一个主机名，网页还在原来的 */
const DOORS = { "ssh.github.com": "github.com", "altssh.gitlab.com": "gitlab.com", "altssh.bitbucket.org": "bitbucket.org" };
/** 公开的站点各是哪个平台 */
const KNOWN = { "github.com": "github", "gitlab.com": "gitlab", "gitee.com": "gitee", "bitbucket.org": "bitbucket", "codeberg.org": "gitea", "gitea.com": "gitea" };

/** 远程地址拆成 `{scheme, host, path}`：主机名小写，账号、密码、ssh 的端口去掉。本机路径回 null。 */
function split(url) {
  // `主机:路径`；`C:\repo`、`C:/repo` 是本机路径
  const short = /^(?:[^@/\\:]+@)?([^/\\:]{2,}):(?![/\\])(.+)$/.exec(url);
  const long = /^(https?|ssh|git|git\+ssh|ssh\+git):\/\/(?:[^@/]*@)?([^/]+)\/(.+)$/i.exec(url);
  if (!long && !short) return null;
  const [scheme, given, path] = long ? [long[1].toLowerCase(), long[2], long[3]] : ["ssh", short[1], short[2]];
  const host = (scheme.startsWith("http") ? given : given.replace(/:\d+$/, "")).toLowerCase();
  return { scheme, host: Object.hasOwn(DOORS, host) ? DOORS[host] : host, path };
}

/** 经 ssh 连、又不是公开站点的：主机名可能是 `~/.ssh/config` 里起的名字，要去问问真正是哪台。别的回空的。 */
function aliased(url) {
  const { scheme = "", host = "" } = split(url) ?? {};
  return scheme.includes("ssh") && !Object.hasOwn(KNOWN, host) ? host : "";
}

/**
 * 远程地址 → `{host, base}`：`base` 是仓库的网页，末尾不带 `/`。认 `git@主机:组/仓库.git`、`ssh://…`、
 * `https://…`。`real` 是 [`aliased`] 问到的真正的主机名，没问到是空的。
 */
function web(url, real) {
  const found = split(url);
  if (!found) return null;
  const { scheme, path } = found;
  const name = (real || found.host).toLowerCase();
  const host = Object.hasOwn(DOORS, name) ? DOORS[name] : name;
  const clean = path.replace(/^\/+|\/+$/g, "").replace(/\.git$/, "");
  if (!clean.includes("/")) return null;
  // 已经转义过的不再转一遍
  const escaped = encodeURI(clean).replace(/%25([0-9a-f]{2})/gi, "%$1");
  return { host, base: `${scheme.startsWith("http") ? scheme : "https"}://${host}/${escaped}` };
}

/** 是哪个平台：公开的站点直接认，再照设置里选的 `chosen`（为自己搭的选的，不套到公开的站点上），最后看主机名。看不出是空的。 */
function flavorOf(host, chosen = "auto") {
  const name = host.replace(/:\d+$/, "");
  if (Object.hasOwn(KNOWN, name)) return KNOWN[name];
  if (chosen !== "auto") return chosen;
  return [["github", /github/], ["gitlab", /gitlab/], ["gitea", /gitea|forgejo/]].find(([, seen]) => seen.test(name))?.[0] ?? "";
}

/** 各平台的写法：某个提交上的文件、目录，提交，分支。 */
const PAGES = {
  github: ["blob", "tree", "commit", "tree"],
  gitee: ["blob", "tree", "commit", "tree"],
  gitlab: ["-/blob", "-/tree", "-/commit", "-/tree"],
  gitea: ["src/commit", "src/commit", "commit", "src/branch"],
  bitbucket: ["src", "src", "commits", "branch"],
};

const escaped = (path) => path.split("/").filter(Boolean).map(encodeURIComponent);

/** `path` 是从仓库根目录起的，用 `/` 隔开；空的是整个仓库。 */
function page(base, flavor, commit, dir, path) {
  return [base, PAGES[flavor][dir ? 1 : 0], commit, ...escaped(path)].join("/");
}

/** 一个提交。 */
const commitPage = (base, flavor, commit) => [base, PAGES[flavor][2], commit].join("/");

/** 一个分支，名字里可以有 `/`。 */
const branchPage = (base, flavor, branch) => [base, PAGES[flavor][3], ...escaped(branch)].join("/");

/** 接在文件的网页后面，跳到第几行；0 是不知道第几行。 */
function lineMark(flavor, path, line) {
  if (!line) return "";
  // 渲染出来的 Markdown 没有行号，要看原文
  const plain = flavor === "github" && /\.(md|markdown)$/i.test(path) ? "?plain=1" : "";
  return `${plain}#${flavor === "bitbucket" ? "lines-" : "L"}${line}`;
}

module.exports = { aliased, branchPage, commitPage, flavorOf, lineMark, page, web };
