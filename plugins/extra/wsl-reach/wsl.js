// 和 wsl.exe 打交道的那几样，不起程序，单独测。
"use strict";

/** 别的程序建的、不给人用的发行版。 */
const HIDDEN = /^(docker-desktop|rancher-desktop|podman-machine)/i;

/** wsl.exe 自己说的话：旧版不认 WSL_UTF8，写的是 UTF-16。 */
function decode(bytes) {
  return bytes.toString(bytes.includes(0) ? "utf16le" : "utf8").replace(/^\uFEFF/, "");
}

/** `wsl --list --quiet` 的输出：一行一个名字。 */
function names(text) {
  return text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

/** 怎么进到发行版里。`--exec` 不经登录 shell，后面的参数原样给。 */
function prefix({ distro, user }) {
  return ["wsl.exe", ...(distro ? ["--distribution", distro] : []), ...(user ? ["--user", user] : []), "--exec"];
}

/** 名字写成主机的编号：别的字符写成 `_` 加编码。 */
function idOf(name) {
  return name.replace(/[^A-Za-z0-9.-]/gu, (char) => `_${char.codePointAt(0).toString(16)}`);
}

/** `running` 是开着的那几个。 */
function hosts(all, running) {
  return all
    .filter((name) => !HIDDEN.test(name))
    .map((name) => ({
      id: idOf(name),
      name,
      state: running.includes(name) ? "on" : "off",
      reach: { id: "wsl", values: { distro: name } },
    }));
}

/** 名字里有 `query` 的，写成「发行版」那一格的选项。 */
function options(all, query = "") {
  const wanted = query.toLowerCase();
  return all.filter((name) => !HIDDEN.test(name) && name.toLowerCase().includes(wanted)).map((value) => ({ value }));
}

module.exports = { decode, hosts, names, options, prefix };
