// 从 KeePassXC 的数据库取密码，用它自带的 keepassxc-cli。主密码走标准输入，不进命令行参数。
"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { askUser, codes, fail, run, serve, settings } = require("./kuai.js");

/** 不在 PATH 里时，安装程序放在哪。 */
const PLACES = {
  win32: ["keepassxc-cli", "C:\\Program Files\\KeePassXC\\keepassxc-cli.exe"],
  darwin: ["keepassxc-cli", "/Applications/KeePassXC.app/Contents/MacOS/keepassxc-cli"],
};
/** 不列的：回收站里的、空的分组里的那一行 */
const SKIP = /^(Recycle Bin|回收站)\/|(^|\/)\[(empty|空)\]$/;
/** 列过一次，这么多毫秒里接着用：他正一个字一个字地打 */
const FRESH = 30_000;

/** 他输入的主密码，null 是只用密钥文件。留到插件退出（10 分钟没人用）；没解锁过是 undefined */
let word;
/** 正在问主密码：`{done, signal}` */
let asking;
/** 上次列的：`{at, names}` */
let listed;

function full(name, what, en) {
  const file = name.trim().replace(/^~(?=[\\/])/, () => os.homedir());
  if (!path.isAbsolute(file)) throw fail(`请填写${what}的完整路径：${name}`, { en: `Enter the full path of the ${en}: ${name}` });
  if (!fs.existsSync(file)) throw fail(`${what}不存在：${file}`, { code: codes.MISSING, en: `The ${en} does not exist: ${file}` });
  return file;
}

/** `keepassxc-cli <做什么> <选项> -- <数据库> <rest>`，用 `given` 解锁。 */
function cli([what, ...options], rest, given, signal) {
  if (!settings.file?.trim()) throw fail("请先在插件的设置中填写数据库", { en: "Set the database in the plugin's settings first" });
  const file = full(settings.file, "数据库", "database");
  if (settings.key?.trim()) options.push("--key-file", full(settings.key, "密钥文件", "key file"));
  if (given === null) options.push("--no-password");
  const command = settings.command?.trim() || (PLACES[process.platform] ?? "keepassxc-cli");
  // 密钥推导设得重的数据库，打开一次要好几秒
  return run(command, [what, ...options, "--", file, ...rest], { signal, timeout: 60_000, input: given === null ? "" : `${given}\n` });
}

/** `given` 能不能解锁：能是 null，不能是原因。 */
async function refused(given, signal) {
  const { code, stderr } = await cli(["ls"], [], given, signal);
  if (code === 0) return null;
  const lines = stderr.split("\n").map((line) => line.trim()).filter(Boolean);
  const wrong = /HMAC|credential|凭据/i.test(stderr);
  if (wrong) return { wrong, zh: "主密码或密钥文件不正确", en: "Incorrect password or key file" };
  const said = lines.at(-1)?.replace(/^(Error while reading the database: |读取数据库时出错：)/, "") ?? `keepassxc-cli: ${code}`;
  return { zh: said, en: said };
}

const unopened = ({ zh, en }) => fail(`无法打开数据库：${zh}`, { en: `Cannot open the database: ${en}` });

/** 请他输入主密码，到对了为止。 */
async function ask(by, signal) {
  const en = by.lang === "en";
  for (let why = null; ; ) {
    const { password } = await askUser(by, {
      title: en ? "Unlock KeePassXC" : "解锁 KeePassXC",
      text: path.basename(settings.file.trim()),
      fields: [{ id: "password", label: "主密码", label_en: "Database password", kind: "secret", required: true }],
      errors: why ? { password: en ? why.en : why.zh } : undefined,
      confirm: en ? "Unlock" : "解锁",
    });
    why = await refused(password, signal);
    if (!why) return password;
    if (!why.wrong) throw unopened(why);
  }
}

/** 解锁用的主密码；没人在场、又没解锁过的报 `LOCKED`。 */
async function unlocked(by, signal) {
  if (settings.password) return settings.password;
  if (word === undefined && settings.key?.trim() && !(await refused(null, signal))) word = null;
  while (word === undefined) {
    if (!by?.ask) throw fail("数据库未解锁", { code: codes.LOCKED, en: "The database is locked" });
    // 几个请求一起要的，只问一次
    asking ??= { signal, done: ask(by, signal).finally(() => (asking = undefined)) };
    const mine = asking;
    try {
      word = await mine.done;
    } catch (err) {
      // 是替别人问的、那边不等了：自己接着问
      if (mine.signal === signal || !mine.signal.aborted) throw err;
    }
  }
  return word;
}

/** 打开数据库做一件事，回它的输出；数据库打得开、事没做成的回 null。 */
async function read(what, rest, by, signal) {
  for (;;) {
    const given = await unlocked(by, signal);
    // 加了 -q，打不开时什么都不说，打开了的才说为什么没做成
    const { code, stdout } = await cli([...what, "-q"], rest, given, signal);
    if (code === 0) return stdout;
    const why = await refused(given, signal);
    if (!why) return null;
    if (settings.password || !why.wrong) throw unopened(why);
    // 主密码改过了：重新解锁
    word = undefined;
  }
}

async function get({ name, by }, { signal }) {
  const value = await read(["show", "-a", "Password"], [name], by, signal);
  if (value === null) throw fail(`未找到条目 ${name}`, { code: codes.MISSING, en: `Item ${name} was not found` });
  return { value: value.replace(/\r?\n$/, "") };
}

/** `ls -R -f` 列出来的 → 条目的路径 → 同一个路径有几条。 */
function entries(out) {
  const found = new Map();
  for (const line of out.split(/\r?\n/)) {
    // 以 / 结尾的是分组
    if (!line || line.endsWith("/") || SKIP.test(line)) continue;
    found.set(line, (found.get(line) ?? 0) + 1);
  }
  return found;
}

async function list({ query, by }, { signal }) {
  if (!listed || Date.now() - listed.at > FRESH) {
    listed = { at: Date.now(), names: entries((await read(["ls", "-R", "-f"], [], by, signal)) ?? "") };
  }
  const en = by?.lang === "en";
  const words = (query ?? "").toLowerCase().split(/\s+/).filter(Boolean);
  const items = [...listed.names]
    .filter(([name]) => words.every((one) => name.toLowerCase().includes(one)))
    .map(([name, count]) => {
      const at = name.lastIndexOf("/");
      const twice = count > 1 && (en ? `${count} items share this name; the first is used` : `有 ${count} 条同名，取第一条`);
      return { name, label: name.slice(at + 1), detail: [name.slice(0, Math.max(at, 0)), twice].filter(Boolean).join(en ? ", " : "，") };
    });
  return { items: items.slice(0, 1000) };
}

if (require.main === module) serve({ "secret.get": get, "secret.list": list });

module.exports = { entries };
