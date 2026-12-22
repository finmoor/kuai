// 从远程地址拼出网页地址。只拼，不联网。
"use strict";

/**
 * 远程地址 → `{host, base}`：`base` 是仓库的网页，末尾不带 `/`。认 `git@主机:组/仓库.git`、`ssh://…`、
 * `https://…`；ssh 的端口不是网页的端口，丢掉；地址里的账号、密码不带。本机路径没有网页，回 null。
 */
function web(url) {
  // `主机:路径`；`C:\repo`、`C:/repo` 是本机路径
  const short = /^(?:[^@/\\:]+@)?([^/\\:]{2,}):(?![/\\])(.+)$/.exec(url);
  const long = /^(https?|ssh|git|git\+ssh|ssh\+git):\/\/(?:[^@/]*@)?([^/]+)\/(.+)$/i.exec(url);
  if (!long && !short) return null;
  const [scheme, given, path] = long ? [long[1].toLowerCase(), long[2], long[3]] : ["ssh", short[1], short[2]];
  const http = scheme.startsWith("http");
  const host = (http ? given : given.replace(/:\d+$/, "")).toLowerCase();
  const clean = path.replace(/^\/+|\/+$/g, "").replace(/\.git$/, "");
  if (!clean.includes("/")) return null;
  // 已经转义过的不再转一遍
  const escaped = encodeURI(clean).replace(/%25([0-9a-f]{2})/gi, "%$1");
  return { host, base: `${http ? scheme : "https"}://${host}/${escaped}` };
}

const KNOWN = { "github.com": "github", "gitlab.com": "gitlab", "gitee.com": "gitee", "bitbucket.org": "bitbucket", "codeberg.org": "gitea", "gitea.com": "gitea" };

/** 主机名上看得出的平台；看不出是空的。 */
function flavorOf(host) {
  const name = host.replace(/:\d+$/, "");
  if (Object.hasOwn(KNOWN, name)) return KNOWN[name];
  return [["github", /github/], ["gitlab", /gitlab/], ["gitea", /gitea|forgejo/]].find(([, seen]) => seen.test(name))?.[0] ?? "";
}

/** 各平台的写法：文件、目录在某个提交上的样子。 */
const PAGES = {
  github: ["blob", "tree"],
  gitee: ["blob", "tree"],
  gitlab: ["-/blob", "-/tree"],
  gitea: ["src/commit", "src/commit"],
  bitbucket: ["src", "src"],
};

/** `path` 是从仓库根目录起的，用 `/` 隔开；空的是整个仓库。 */
function page(base, flavor, commit, dir, path) {
  return [base, PAGES[flavor][dir ? 1 : 0], commit, ...path.split("/").filter(Boolean).map(encodeURIComponent)].join("/");
}

module.exports = { flavorOf, page, web };
