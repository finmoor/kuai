// FTP 服务器的文件：一条连接（key）一个 Ftp，协议在 ftp.js。
"use strict";

const { askUser, codes, fail, load, progress, save, serve } = require("./kuai.js");
const { Ftp, why } = require("./ftp.js");
const { doubt } = require("./text.js");

const open = new Map();
/** 连接时问来的密码：这个插件退出前接着用，不存盘 */
const typed = new Map();

/** 要连的：地址去掉空白，端口没填的照加密方式。 */
function target(values) {
  const host = values.host.trim().replace(/^\[|\]$/g, "");
  const port = values.port ?? (values.tls === "implicit" ? 990 : 21);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw fail("端口须为 1～65535 的整数", { code: codes.BAD_PARAMS, en: "The port must be a whole number from 1 to 65535" });
  }
  // 去掉末尾的斜杠；填的就是根目录的留着
  const dir = (values.dir ?? "").trim().replace(/(?!^)\/+$/, "");
  return { ...values, host, port, user: (values.user ?? "").trim(), dir: dir && !dir.startsWith("/") ? `/${dir}` : dir };
}

/** 记着的各台服务器：用户信任过的证书、文件名是什么编码。 */
function remember(name, what) {
  const known = load("servers.json", {});
  save("servers.json", { ...known, [name]: { ...known[name], ...what } });
}

function make(values, by) {
  const to = target(values);
  const name = `${to.host}:${to.port}`;
  const known = load("servers.json", {})[name] ?? {};
  if (to.encoding === "auto" && known.encoding) to.encoding = known.encoding;
  const who = `${to.user}@${name}`;
  let asked = 0;
  const ftp = new Ftp(to, {
    async password(wrong) {
      if (wrong) typed.delete(who);
      const have = typed.get(who) ?? to.password;
      if (!wrong && have) return have;
      // 没人在场、问过几次了
      if (!by?.ask || asked >= 3) throw fail("用户名或密码不正确", { code: codes.LOGIN, en: "Incorrect username or password" });
      asked += 1;
      const { password } = await askUser(by, {
        title: by.lang === "en" ? `Sign in to ${name}` : `登录 ${name}`,
        fields: [{ id: "password", label: by.lang === "en" ? `Password for ${to.user}` : `${to.user} 的密码`, kind: "secret", required: true }],
        errors: wrong ? { password: by.lang === "en" ? "Incorrect username or password" : "用户名或密码不正确" } : undefined,
        confirm: by.lang === "en" ? "Sign in" : "登录",
      });
      typed.set(who, password);
      return password;
    },
    async trust({ fingerprint, name: owner, reason }) {
      const saved = load("servers.json", {})[name]?.cert;
      if (saved === fingerprint) return;
      const en = by?.lang === "en";
      const changed = saved && [
        "证书和上次连接时不同，可能有人在冒充此服务器。",
        "The certificate differs from the last connection. Someone may be impersonating this server.",
      ];
      const text = [
        changed?.[en ? 1 : 0],
        en ? `Issued to: ${owner || "unknown"} (${doubt(reason)[1]})` : `颁发给：${owner || "未知"}（${doubt(reason)[0]}）`,
        `SHA-256: ${fingerprint}`,
      ].filter(Boolean).join("\n");
      if (!by?.ask) throw fail(`无法验证 ${name} 的证书`, { en: `Could not verify the certificate of ${name}` });
      await askUser(by, {
        title: en ? `Could not verify the certificate of ${name}` : `无法验证 ${name} 的证书`,
        text,
        confirm: en ? "Trust and Connect" : "信任并连接",
      });
      remember(name, { cert: fingerprint });
    },
    learned: (encoding) => remember(name, { encoding }),
  });
  // 打开以后再连的（断了重连），那个请求已经答完，问不到人了
  ftp.quiet = () => (by = undefined);
  return ftp;
}

/** 网络断了的写成给人看的。 */
async function plain(ftp, signal, work) {
  try {
    return await ftp.run(signal, work);
  } catch (err) {
    if (signal.aborted || typeof err.code === "number") throw err;
    const { host, port } = ftp.to;
    const [zh, en] = err.said ? [err.said, err.said] : why(err);
    throw fail(`无法连接 ${host}:${port}：${zh}`, { en: `Could not connect to ${host}:${port}: ${en}` });
  }
}

const on = (work) => ({ key, ...params }, { signal }) => {
  const ftp = open.get(key);
  if (!ftp) throw fail("连接已关闭", { code: codes.STALE, en: "The connection is closed" });
  return plain(ftp, signal, () => work(ftp, params));
};

/** 登录提示里写着它是什么软件的那一行。 */
function banner(ftp) {
  const bare = (one) => one.replace(/^\d{3}[- ]/, "").replace(/^[-=*\s(]+|[-=*\s)]+$/g, "");
  const first = ftp.hello.split("\n").map(bare).find((one) => /\w/.test(one));
  return [first?.slice(0, 80), ftp.secured && ftp.protocol].filter(Boolean).join(" · ");
}

serve(
  {
    async "connect.test"({ values, by }, { signal }) {
      const ftp = make(values, by);
      try {
        return await plain(ftp, signal, async () => {
          await ftp.list(await ftp.home());
          return { message: banner(ftp) };
        });
      } finally {
        void ftp.close();
      }
    },
    async "connect.open"({ key, values, by }, { signal }) {
      const ftp = make(values, by);
      const root = await plain(ftp, signal, () => ftp.home());
      ftp.quiet();
      open.set(key, ftp);
      const can = ["write", "mkdir", "rename", "remove"];
      return { files: { root, can: ftp.unix() ? [...can, "chmod"] : can } };
    },
    "files.list": on(async (ftp, { path }) => ({ entries: await ftp.list(path) })),
    "files.stat": on(async (ftp, { path }) => {
      const found = await ftp.stat(path);
      if (!found) throw fail("不存在", { code: codes.MISSING, en: "Not found" });
      return found;
    }),
    "files.get": on((ftp, { path, to, limit }) => ftp.get(path, to, limit)),
    "files.put": on((ftp, { path, from, by, ...how }) => ftp.put(path, from, how, (done) => progress(by, { done }))),
    "files.mkdir": on((ftp, { path }) => ftp.mkdir(path)),
    "files.rename": on((ftp, { path, to, replace }) => ftp.rename(path, to, replace)),
    "files.chmod": on((ftp, { path, mode }) => ftp.chmod(path, mode)),
    "files.remove": on((ftp, { path, by }) => {
      let done = 0;
      return ftp.remove(path, () => progress(by, { done: (done += 1) }));
    }),
  },
  {
    on: {
      "connect.close": ({ key }) => {
        const ftp = open.get(key);
        open.delete(key);
        void ftp?.close();
      },
    },
    // 一条连接一次只做一件，不同的连接各做各的
    lanes: { watch: 8, act: 8 },
  },
);
