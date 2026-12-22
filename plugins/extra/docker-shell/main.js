// 打开容器的 shell：`docker exec -it`，不在容器里安装 Kuai。
"use strict";

const { codes, fail, run, serve } = require("./kuai.js");
const { base, hosts, inspected, options, shell } = require("./docker.js");

/** 不在 PATH 里时，安装程序放在哪。 */
const PLACES = {
  win32: ["docker", "C:\\Program Files\\Docker\\Docker\\resources\\bin\\docker.exe"],
  darwin: ["docker", "/usr/local/bin/docker", "/Applications/Docker.app/Contents/Resources/bin/docker"],
};

/** 运行一次，回用的是哪个命令和它的标准输出。 */
async function docker(values, args, signal) {
  const places = values.command || (PLACES[process.platform] ?? "docker");
  const { file, code, stdout, stderr } = await run(places, [...base(values), ...args], { signal, timeout: 40_000 });
  if (code !== 0) throw fail(stderr.trim() || `docker 的退出码是 ${code}`, stderr.trim() ? {} : { en: `docker exited with code ${code}` });
  return { command: file, out: stdout };
}

async function look(values, signal) {
  try {
    const { command, out } = await docker(values, ["container", "inspect", values.container], signal);
    return { command, ...inspected(out) };
  } catch (err) {
    if (!/no such (container|object)/i.test(err.message)) throw err;
    throw fail(`未找到容器 ${values.container}`, { code: codes.MISSING, en: `Container ${values.container} was not found` });
  }
}

function stopped({ container }) {
  return fail(`容器 ${container} 未运行`, { en: `Container ${container} is not running` });
}

async function open({ values }, { signal }) {
  let now = await look(values, signal);
  if (now.status !== "running" && values.start) {
    await docker(values, [now.status === "paused" ? "unpause" : "start", values.container], signal);
    now = await look(values, signal);
  }
  if (now.status !== "running") throw stopped(values);
  return { terminal: { argv: shell(now.command, values, now.os) } };
}

/** 只看一眼，不启动。 */
async function test({ values }, { signal }) {
  const now = await look(values, signal);
  if (now.status !== "running" && !values.start) throw stopped(values);
  return { message: now.image };
}

async function list({ values }, { signal }) {
  const args = ["ps", "--format", "{{json .}}"];
  if (values.label) args.push("--filter", `label=${values.label}`);
  const { out } = await docker(values, args, signal);
  return { hosts: hosts(out, values) };
}

/** 「容器」那一格有哪些可选。 */
async function choices({ values, query }, { signal }) {
  const { out } = await docker(values, ["ps", "--all", "--format", "{{json .}}"], signal);
  return { options: options(out, query) };
}

serve({ "connect.open": open, "connect.test": test, "hosts.list": list, "field.options": choices });
