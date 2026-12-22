// 列出 Tailscale 网络里的主机：问本机的 `tailscale status --json`，不连 Tailscale 的服务器。
"use strict";

const { execFile } = require("node:child_process");

const { codes, fail, serve } = require("./kuai.js");
const { hosts } = require("./hosts.js");

/** 不在 PATH 里时，安装程序放在哪。 */
const PLACES = {
  win32: ["tailscale", "C:\\Program Files\\Tailscale\\tailscale.exe"],
  darwin: ["tailscale", "/Applications/Tailscale.app/Contents/MacOS/Tailscale"],
};

/** 运行一次，回标准输出。没有这个命令是 null。 */
function run(command, signal) {
  const options = { signal, timeout: 30000, windowsHide: true, maxBuffer: 64 * 1024 * 1024 };
  return new Promise((resolve, reject) => {
    execFile(command, ["status", "--json"], options, (err, stdout, stderr) => {
      if (err?.code === "ENOENT") return resolve(null);
      // 没连上时退出码也不是 0，标准输出照样有
      if (err && !stdout.trim()) return reject(err.name === "AbortError" ? err : fail(stderr.trim() || err.message));
      resolve(stdout);
    });
  });
}

async function list({ values }, { signal }) {
  const places = values.command ? [values.command] : (PLACES[process.platform] ?? ["tailscale"]);
  let text = null;
  for (const place of places) {
    text = await run(place, signal);
    if (text !== null) break;
  }
  if (text === null) throw fail("未找到 tailscale 命令", { en: "The tailscale command was not found" });
  let status;
  try {
    status = JSON.parse(text);
  } catch {
    throw fail("tailscale 的输出不是 JSON", { code: codes.UNEXPECTED, en: "The output of tailscale is not JSON" });
  }
  if (status.BackendState === "NeedsLogin") throw fail("Tailscale 未登录", { code: codes.LOGIN, en: "Tailscale is not logged in" });
  if (status.BackendState !== "Running") throw fail("Tailscale 未连接", { en: "Tailscale is not connected" });
  return { hosts: hosts(status, values) };
}

serve({ "hosts.list": list });
