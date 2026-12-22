// node --test plugins/extra/wsl-reach/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { decode, hosts, names, options, prefix } = require("./wsl.js");

test("怎么进去", () => {
  assert.deepEqual(prefix({}), ["wsl.exe", "--exec"]);
  assert.deepEqual(prefix({ distro: "Ubuntu", user: "me" }), ["wsl.exe", "--distribution", "Ubuntu", "--user", "me", "--exec"]);
});

test("新旧两种编码的名单", () => {
  const text = "Ubuntu\r\nDebian\r\n";
  assert.deepEqual(names(decode(Buffer.from(text))), ["Ubuntu", "Debian"]);
  assert.deepEqual(names(decode(Buffer.from(`\uFEFF${text}`, "utf16le"))), ["Ubuntu", "Debian"]);
});

test("Docker Desktop 这类建的不列；编号只有认得的字符", () => {
  assert.deepEqual(options(["Ubuntu", "Debian", "docker-desktop"], "u"), [{ value: "Ubuntu" }]);
  assert.deepEqual(hosts(["Ubuntu-24.04", "docker-desktop", "我的 发行版"], ["Ubuntu-24.04"]), [
    { id: "Ubuntu-24.04", name: "Ubuntu-24.04", state: "on", reach: { id: "wsl", values: { distro: "Ubuntu-24.04" } } },
    { id: "_6211_7684_20_53d1_884c_7248", name: "我的 发行版", state: "off", reach: { id: "wsl", values: { distro: "我的 发行版" } } },
  ]);
});
