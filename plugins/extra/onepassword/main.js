// 从 1Password 取密码，用它的命令行 op。条目写成密钥引用：op://保管库/条目/字段。
"use strict";

const { codes, fail, progress, run, serve, settings } = require("./kuai.js");

/** 各类条目的密码在哪个字段；不在这里的不列（要用的照样能自己写 op://…） */
const FIELDS = { LOGIN: "password", PASSWORD: "password", DATABASE: "password", SERVER: "password", API_CREDENTIAL: "credential" };
/** 引用里能直接写的名字，别的写 ID */
const PLAIN = /^[A-Za-z0-9._-]+( +[A-Za-z0-9._-]+)*$/;
/** 列过一次，这么多毫秒里接着用：他正一个字一个字地打 */
const FRESH = 30_000;

/** 上次列的：`{at, items}` */
let listed;

/** op 说的错，去掉前面的级别和时间。 */
function said(stderr) {
  const lines = stderr.split("\n").filter((line) => line.startsWith("[ERROR]"));
  return (lines.at(-1) ?? stderr).replace(/^\[ERROR\] \S+ \S+ /, "").trim().replace(/:$/, "");
}

function trouble(stderr, code) {
  if (/no accounts? (configured|found)/i.test(stderr)) {
    return fail("op 未登录账号。请在 1Password 应用中启用命令行集成，或在插件的设置中填写服务账号令牌", {
      code: codes.LOGIN,
      en: "op is not signed in. Turn on CLI integration in the 1Password app, or set a service account token in the plugin's settings",
    });
  }
  return fail(said(stderr) || `op 的退出码是 ${code}`, said(stderr) ? {} : { en: `op exited with code ${code}` });
}

async function op(args, signal) {
  const token = settings.token?.trim();
  const account = settings.account?.trim();
  // 要等他在应用里点确认
  const { code, stdout, stderr } = await run(settings.command?.trim() || "op", [...args, ...(account && !token ? ["--account", account] : [])], {
    signal,
    timeout: 110_000,
    env: token ? { OP_SERVICE_ACCOUNT_TOKEN: token } : {},
  });
  if (code !== 0) throw trouble(stderr, code);
  return stdout;
}

/** 没人在场时，还没登录的不去惊动应用：它会弹出来等人确认。 */
async function ready(by, signal) {
  if (settings.token?.trim()) return;
  if (by?.ask) return progress(by, { text: by.lang === "en" ? "Waiting for 1Password" : "正在等待 1Password" });
  try {
    await op(["whoami"], signal);
  } catch (err) {
    if (err.code !== codes.OTHER) throw err;
    throw fail("1Password 未解锁", { code: codes.LOCKED, en: "1Password is locked" });
  }
}

async function get({ name, by }, { signal }) {
  if (!name.startsWith("op://")) {
    throw fail(`条目应写成 op://保管库/条目/字段：${name}`, { code: codes.BAD_PARAMS, en: `Write the item as op://vault/item/field: ${name}` });
  }
  await ready(by, signal);
  return { value: await op(["read", "--no-newline", name], signal) };
}

/** `op item list` 给的写成能挑的：名字写得进引用、不重名的用名字，别的用 ID。 */
function items(out) {
  const all = JSON.parse(out).filter((one) => FIELDS[one.category]);
  const same = (a, b) => a.toLowerCase() === b.toLowerCase();
  const vault = ({ id, name }) => (PLAIN.test(name) && all.every((one) => one.vault.id === id || !same(one.vault.name, name)) ? name : id);
  const title = (one) => {
    const twins = all.filter((other) => other.vault.id === one.vault.id && same(other.title, one.title));
    return PLAIN.test(one.title) && twins.length === 1 ? one.title : one.id;
  };
  return all.map((one) => ({
    name: `op://${vault(one.vault)}/${title(one)}/${FIELDS[one.category]}`,
    label: one.title,
    detail: [one.additional_information, one.vault.name].filter((text) => text && text !== "—").join(" · "),
  }));
}

async function list({ query, by }, { signal }) {
  if (!listed || Date.now() - listed.at > FRESH) {
    await ready(by, signal);
    listed = { at: Date.now(), items: items(await op(["item", "list", "--format", "json"], signal)) };
  }
  const words = (query ?? "").toLowerCase().split(/\s+/).filter(Boolean);
  const fits = (one) => words.every((word) => `${one.label} ${one.detail} ${one.name}`.toLowerCase().includes(word));
  return { items: listed.items.filter(fits).slice(0, 1000) };
}

if (require.main === module) serve({ "secret.get": get, "secret.list": list });

module.exports = { items, said };
