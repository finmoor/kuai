// node --test plugins/extra/permalink/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { flavorOf, page, web } = require("./web.js");

test("远程地址 → 网页：各种写法，账号、密码、ssh 的端口不带", () => {
  const base = (url) => web(url)?.base;
  assert.equal(base("git@github.com:acme/app.git"), "https://github.com/acme/app");
  assert.equal(base("ssh://git@git.example.com:2222/team/sub/app.git"), "https://git.example.com/team/sub/app");
  assert.equal(base("https://me:s3cret@git.example.com:8443/team/app.git/"), "https://git.example.com:8443/team/app");
  assert.equal(base("http://git.example.com/team/我的%20app"), "http://git.example.com/team/%E6%88%91%E7%9A%84%20app");
  assert.equal(base("GitHub.com:acme/app"), "https://github.com/acme/app");
  for (const local of ["C:\\repos\\app.git", "C:/repos/app.git", "/srv/git/app.git", "../app", "file:///srv/git/app.git", "host:app.git"]) {
    assert.equal(web(local), null, local);
  }
});

test("平台：公开的站点直接认，自己搭的看名字，看不出是空的", () => {
  assert.equal(flavorOf("codeberg.org"), "gitea");
  assert.equal(flavorOf("gitlab.example.com:8443"), "gitlab");
  assert.equal(flavorOf("git.example.com"), "");
});

test("链接：文件、目录、整个仓库，路径里的字转义", () => {
  const at = (flavor, dir, path) => page("https://x/a/b", flavor, "c0ffee", dir, path);
  assert.equal(at("github", false, "src/主 #1.rs"), "https://x/a/b/blob/c0ffee/src/%E4%B8%BB%20%231.rs");
  assert.equal(at("gitlab", true, "src"), "https://x/a/b/-/tree/c0ffee/src");
  assert.equal(at("gitea", false, "a.txt"), "https://x/a/b/src/commit/c0ffee/a.txt");
  assert.equal(at("bitbucket", true, ""), "https://x/a/b/src/c0ffee");
});
