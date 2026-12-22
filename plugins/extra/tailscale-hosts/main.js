// 列出 Tailscale 网络里的主机：问本机的 `tailscale status --json`，不连 Tailscale 的服务器。
"use strict";

const { codes, fail, run, serve } = require("./kuai.js");
const { hosts } = require("./hosts.js");

/** 不在 PATH 里时，安装程序放在哪。 */
const PLACES = {
  win32: ["tailscale", "C:\\Program Files\\Tailscale\\tailscale.exe"],
  darwin: ["tailscale", "/Applications/Tailscale.app/Contents/MacOS/Tailscale"],
};

async function list({ values }, { signal }) {
  const places = values.command || (PLACES[process.platform] ?? "tailscale");
  const { stdout, stderr } = await run(places, ["status", "--json"], { signal, timeout: 30_000 });
  let status;
  try {
    // 没连上时退出码也不是 0，标准输出照样有
    status = JSON.parse(stdout);
  } catch {
    if (stderr.trim()) throw fail(stderr.trim());
    throw fail("tailscale 的输出不是 JSON", { code: codes.UNEXPECTED, en: "The output of tailscale is not JSON" });
  }
  if (status.BackendState === "NeedsLogin") throw fail("Tailscale 未登录", { code: codes.LOGIN, en: "Tailscale is not logged in" });
  if (status.BackendState !== "Running") throw fail("Tailscale 未连接", { en: "Tailscale is not connected" });
  return { hosts: hosts(status, values) };
}

serve({ "hosts.list": list });
