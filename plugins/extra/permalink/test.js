// node --test plugins/extra/permalink/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { aliased, branchPage, commitPage, flavorOf, lineMark, page, web } = require("./web.js");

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

test("ssh 配置里起的名字换成真正的主机；走 443 端口的换回网页的域名", () => {
  assert.equal(aliased("git@github-work:acme/app.git"), "github-work");
  assert.equal(aliased("ssh://git@Git-Work:2222/acme/app.git"), "git-work");
  for (const plain of ["git@github.com:acme/app.git", "https://git.example.com/acme/app", "ssh://git@ssh.github.com:443/acme/app.git", "/srv/app.git", ""]) {
    assert.equal(aliased(plain), "", plain);
  }
  assert.equal(web("git@github-work:acme/app.git", "github.com").base, "https://github.com/acme/app");
  assert.equal(web("git@github-work:acme/app.git", "ssh.github.com").base, "https://github.com/acme/app");
  assert.equal(web("git@git-work:acme/app.git", "").base, "https://git-work/acme/app");
  assert.equal(web("ssh://git@ssh.github.com:443/acme/app.git").base, "https://github.com/acme/app");
  assert.equal(web("ssh://git@altssh.gitlab.com:443/acme/app.git").base, "https://gitlab.com/acme/app");
});

test("平台：公开的站点直接认，设置只管别的，都没有就看名字", () => {
  assert.equal(flavorOf("github.com", "gitea"), "github");
  assert.equal(flavorOf("git.example.com", "gitea"), "gitea");
  assert.equal(flavorOf("gitlab.example.com", "gitea"), "gitea");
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

test("链接：提交、分支、第几行", () => {
  assert.equal(commitPage("https://x/a/b", "gitlab", "c0ffee"), "https://x/a/b/-/commit/c0ffee");
  assert.equal(commitPage("https://x/a/b", "bitbucket", "c0ffee"), "https://x/a/b/commits/c0ffee");
  assert.equal(branchPage("https://x/a/b", "github", "feat/登录#2"), "https://x/a/b/tree/feat/%E7%99%BB%E5%BD%95%232");
  assert.equal(branchPage("https://x/a/b", "gitea", "main"), "https://x/a/b/src/branch/main");
  assert.equal(lineMark("github", "src/a.rs", 12), "#L12");
  assert.equal(lineMark("github", "README.md", 12), "?plain=1#L12");
  assert.equal(lineMark("bitbucket", "README.md", 12), "#lines-12");
  assert.equal(lineMark("gitlab", "a.rs", undefined), "");
});
