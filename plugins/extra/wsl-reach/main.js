// 连接这台电脑上的 WSL 发行版：`wsl.exe --exec` 就是管子，装 kuaid、开会话都由 Kuai 在里面做。
"use strict";

const { codes, fail, run, serve } = require("./kuai.js");
const { decode, hosts, names, options, prefix } = require("./wsl.js");

/** wsl.exe 说的话用 UTF-8。 */
const ENV = { WSL_UTF8: "1" };

/** 有哪些；`running`：只要开着的。旧版一个都没有时退出码不是 0，算空的；带错误码的才是出错。 */
async function distros(running, signal) {
  const args = ["--list", "--quiet", ...(running ? ["--running"] : [])];
  let found;
  try {
    found = await run("wsl.exe", args, { signal, timeout: 40_000, encoding: "buffer", env: ENV });
  } catch (err) {
    throw err.code === codes.MISSING ? fail("未安装 WSL", { en: "WSL is not installed" }) : err;
  }
  const said = decode(found.stdout).trim();
  if (found.code === 0) return names(said);
  if (/Wsl\/|0x[0-9a-f]{8}/i.test(said)) throw fail(said);
  return [];
}

async function reach({ values, wake }, { signal }) {
  const all = await distros(false, signal);
  // 第一个是默认的
  const distro = values.distro || all[0];
  const known = all.find((name) => name.toLowerCase() === distro?.toLowerCase());
  if (!known) {
    const [text, en] = distro ? [`未找到发行版 ${distro}`, `Distribution ${distro} was not found`] : ["未安装 WSL 发行版", "No WSL distribution is installed"];
    throw fail(text, { code: codes.MISSING, en });
  }
  // 运行 wsl.exe 就会把它开起来
  if (!wake && !(await distros(true, signal)).includes(known)) {
    throw fail(`发行版 ${known} 未运行`, { en: `Distribution ${known} is not running` });
  }
  return { prefix: prefix({ ...values, distro: known }), env: ENV, os: "linux", keep: true };
}

async function list(_, { signal }) {
  return { hosts: hosts(await distros(false, signal), await distros(true, signal)) };
}

/** 「发行版」那一格有哪些可选。 */
async function choices({ query }, { signal }) {
  return { options: options(await distros(false, signal), query) };
}

serve({ "reach.command": reach, "hosts.list": list, "field.options": choices });
