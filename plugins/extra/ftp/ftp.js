// 一条 FTP 连接：控制连接上一问一答，每传一次（列目录也算）另开一条数据连接，都是被动模式。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const tls = require("node:tls");

const { codes, fail } = require("./kuai.js");
const { facts, listed, stamped } = require("./list.js");
const { Names, why } = require("./text.js");

/** 连上、每句回答最多等这么久 */
const WAIT = 20000;
/** 内容都到了，服务器迟迟不说成了：最多再等这么久 */
const LAST = 15000;
/** 传完了，服务器可能还在写盘 */
const SETTLE = 120000;
/** 一点没多传就又断了，最多连着这么多次 */
const TRIES = 4;
/** 隔这么久报一次传到哪了 */
const TELL = 200;
/** 一个目录里最多看这么多个链接指向哪 */
const LINKS = 40;
/** `PWD`、`MKD` 的回答 */
const PATH = Buffer.from("257");

const coded = (code, message = code) => Object.assign(new Error(message), { code });
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** 写好了给人看的（`fail` 出来的），不是网络断了。 */
const told = (err) => typeof err.code === "number";

/** 服务器说不行：写成给人看的，`ftp` 是它的码。 */
function refused(reply) {
  return Object.assign(worded(reply), { ftp: reply.code });
}

function worded({ code, text }) {
  const said = text.replace(/\s+/g, " ").trim();
  if (code === 530 && /encrypt|tls|ssl/i.test(said)) return fail("服务器要求使用 TLS", { en: "The server requires TLS" });
  if (code === 530 || code === 332) return fail("用户名或密码不正确", { code: codes.LOGIN, en: "Incorrect username or password" });
  if (code === 552 || code === 452) return fail("服务器空间不足", { en: "The server is out of space" });
  if ([500, 501, 502, 504].includes(code)) return fail(said, { code: codes.UNSUPPORTED });
  // 553：这个名字不让写
  if (code === 553 || /denied|permission|not permitted|not allowed|privilege|access is|拒绝|权限/i.test(said)) return fail(said, { code: codes.DENIED });
  if (/no such|not found|cannot find|can't find|does(n't| not) exist|not exist|找不到|不存在/i.test(said)) {
    return fail(said, { code: codes.MISSING });
  }
  return fail(said || `FTP ${code}`);
}

const missing = () => fail("不存在", { code: codes.MISSING, en: "Not found" });
const denied = () => fail("权限不足", { code: codes.DENIED, en: "Permission denied" });
const exists = () => fail("目标已存在", { code: codes.EXISTS, en: "The target already exists" });

const base = (path) => path.slice(path.lastIndexOf("/") + 1);
/** 旁边的一个没人用的名字 */
const beside = (path, kind) => `${path}.${crypto.randomBytes(4).toString("hex")}.${kind}`;

class Ftp {
  /**
   * `to`：`{host, port, tls, user, password, encoding, dir}`，`tls` 是 `auto`、`explicit`、`implicit`、
   * `none`。`ask`：`password(wrong)` 回密码，`wrong` 是上次的不对，没有可用的就抛错；`trust({fingerprint,
   * name, reason})` 证书验证不了时问，不信就抛错；`learned(encoding)` 看出了文件名是什么编码。
   */
  constructor(to, ask) {
    this.to = to;
    this.ask = ask;
    this.names = new Names(to.encoding, ask.learned);
    this.tail = Promise.resolve();
    this.closed = false;
    this.reset();
  }

  reset() {
    this.socket = null;
    this.data = null;
    this.rest = Buffer.alloc(0);
    this.half = null;
    this.replies = [];
    this.waiter = null;
    this.gone = coded("ECONNRESET");
    this.secured = false;
    this.session = undefined;
    this.can = new Map();
  }

  // ---------- 一次一件 ----------

  /**
   * 排队做一件事，没连着的先连。对方收回了闲着的连接：重连再做一次。`signal` 触发就断开：停在半路上的
   * 连接说不清到了哪一步，下一件事重新连。
   */
  async run(signal, work) {
    const before = this.tail;
    let done;
    this.tail = new Promise((resolve) => (done = resolve));
    await before;
    const stop = () => this.lose(coded("ABORT_ERR"));
    this.signal = signal;
    signal?.addEventListener("abort", stop, { once: true });
    try {
      for (let again = false; ; again = true) {
        signal?.throwIfAborted();
        if (this.closed) throw coded("ECONNRESET");
        const fresh = Boolean(this.gone);
        if (fresh) await this.connect();
        try {
          return await work();
        } catch (err) {
          if (fresh || again || !this.gone || signal?.aborted) throw err;
        }
      }
    } finally {
      signal?.removeEventListener("abort", stop);
      done();
    }
  }

  /** 不用了：正在做的、排着的（收拾没传完的）做完就断开。 */
  async close() {
    await this.tail;
    this.closed = true;
    if (!this.gone) {
      this.socket.end(Buffer.from("QUIT\r\n"));
      this.gone = coded("ECONNRESET");
    }
  }

  // ---------- 控制连接 ----------

  /** 连上、登录。密码不对的换一个再连：多数服务器说完不对就断开。 */
  async connect() {
    for (let wrong = false; ; wrong = true) {
      const password = this.to.user ? await this.ask.password(wrong) : "anonymous@";
      try {
        return await this.enter(password);
      } catch (err) {
        if (err.code !== codes.LOGIN || !this.to.user) throw err;
      }
    }
  }

  async enter(password) {
    this.lose(coded("ECONNRESET"));
    this.reset();
    const { tls: way, encoding } = this.to;
    const raw = await dial(this.to.host, this.to.port);
    if (this.signal?.aborted) raw.destroy();
    this.signal?.throwIfAborted();
    raw.setKeepAlive(true, 30000);
    raw.setNoDelay(true);
    this.gone = null;
    try {
      if (way === "implicit") await this.upgrade(raw);
      else this.listen(raw);
      let hello = await this.next();
      // 120：过一会儿才行
      if (hello.code === 120) hello = await this.next(60000);
      if (hello.code >= 400) throw refused(hello);
      this.hello = hello.text;
      if (way === "auto" || way === "explicit") await this.startTls(raw);
      await this.login(password);
      await this.learn();
      if (this.secured) {
        await this.say("PBSZ 0");
        await this.command("PROT P");
      }
      if (this.can.has("UTF8") && (encoding === "auto" || encoding === "utf-8")) await this.say("OPTS UTF8 ON");
      await this.command("TYPE I");
    } catch (err) {
      const cause = this.gone && this.gone.code !== "ABORT_ERR" && !told(err) ? this.gone : err;
      this.lose(cause);
      throw cause;
    }
  }

  async startTls(raw) {
    const said = await this.say("AUTH TLS");
    if (said.code === 234 || said.code === 334) return this.upgrade(raw);
    if (this.to.tls === "explicit") throw fail("服务器不支持 TLS", { en: "The server does not support TLS" });
  }

  /** 换成加密的。换之前混进来的明文不要。 */
  async upgrade(raw) {
    raw.removeAllListeners("data");
    this.rest = Buffer.alloc(0);
    this.replies = [];
    const socket = await this.shake(raw);
    socket.on("session", (session) => (this.session = session));
    this.session ??= socket.getSession();
    const cert = socket.getPeerCertificate();
    this.fingerprint = cert.fingerprint256;
    this.protocol = socket.getProtocol();
    if (!socket.authorized) {
      await this.ask.trust({
        fingerprint: cert.fingerprint256,
        name: cert.subject?.CN ?? "",
        reason: String(socket.authorizationError ?? ""),
      });
    }
    this.secured = true;
    this.listen(socket);
  }

  shake(raw, session) {
    const { host } = this.to;
    return new Promise((resolve, reject) => {
      const late = setTimeout(() => socket.destroy(coded("ETIMEDOUT")), WAIT);
      // 证书自己看：不受信任的要问用户
      const socket = tls.connect({ socket: raw, host, servername: net.isIP(host) ? "" : host, rejectUnauthorized: false, session });
      const settle = (work) => (value) => {
        clearTimeout(late);
        work(value);
      };
      socket.once("secureConnect", settle(() => resolve(socket)));
      socket.once("error", settle(reject));
      socket.once("close", settle(() => reject(coded("ECONNRESET"))));
    });
  }

  async login(password) {
    let said = await this.say(`USER ${this.to.user || "anonymous"}`);
    if (said.code === 331) said = await this.say(`PASS ${password}`);
    if (said.code >= 300) throw refused(said);
  }

  /** 会哪些：`FEAT` 一行一样。 */
  async learn() {
    const said = await this.say("FEAT");
    if (said.code === 211) {
      for (const line of said.lines.slice(1, -1)) {
        const [name, ...rest] = line.trim().split(" ");
        this.can.set(name.toUpperCase(), rest.join(" "));
      }
    }
    const system = await this.say("SYST");
    this.system = system.code === 215 ? system.text : "";
  }

  listen(socket) {
    this.socket = socket;
    const gone = (err) => {
      if (this.socket === socket) this.lose(err ?? coded("ECONNRESET"));
    };
    socket.on("data", (chunk) => this.receive(chunk));
    socket.on("error", gone);
    socket.on("close", () => gone());
  }

  receive(chunk) {
    this.rest = Buffer.concat([this.rest, chunk]);
    for (let to = this.rest.indexOf(10); to >= 0; to = this.rest.indexOf(10)) {
      const raw = this.rest.subarray(0, to);
      this.rest = this.rest.subarray(to + 1);
      // 257 里是路径；别的是服务器自己的话
      const line = raw.subarray(0, 3).equals(PATH) ? this.names.decode(raw) : this.names.read(raw);
      this.line(line.replace(/\r$/, ""));
    }
    if (this.rest.length > 1 << 20) this.lose(coded("ECONNRESET"));
  }

  /** 回答的一行。`211-` 开头的有好几行，到 `211 ` 为止。 */
  line(line) {
    if (!this.half) {
      const start = /^(\d{3})([ -]?)(.*)$/.exec(line);
      if (!start) return;
      this.half = { code: Number(start[1]), lines: [start[3]] };
      if (start[2] === "-") return;
    } else {
      const last = line.startsWith(`${this.half.code} `);
      this.half.lines.push(last ? line.slice(4) : line);
      if (!last || this.half.lines.length > 10000) return;
    }
    const reply = { ...this.half, text: this.half.lines.join("\n") };
    this.half = null;
    // 421：对方要关了
    if (reply.code === 421) return this.lose(Object.assign(coded("ECONNRESET", reply.text), { said: reply.text }));
    if (this.waiter) this.waiter.resolve(reply);
    else this.replies.push(reply);
  }

  lose(err) {
    this.gone ??= err;
    this.socket?.destroy();
    this.data?.destroy();
    this.waiter?.reject(this.gone);
  }

  next(ms = WAIT) {
    if (this.replies.length) return Promise.resolve(this.replies.shift());
    if (this.gone) return Promise.reject(this.gone);
    return new Promise((resolve, reject) => {
      const late = setTimeout(() => this.lose(coded("ETIMEDOUT")), ms);
      const settle = (work) => (value) => {
        clearTimeout(late);
        this.waiter = null;
        work(value);
      };
      this.waiter = { resolve: settle(resolve), reject: settle(reject) };
    });
  }

  send(line) {
    if (/[\r\n\0]/.test(line)) throw fail("名称含有不支持的字符", { en: "The name contains unsupported characters" });
    if (this.gone) throw this.gone;
    this.socket.write(Buffer.concat([this.names.encode(line), Buffer.from("\r\n")]));
  }

  /** 说一句，等回答。 */
  async say(line) {
    this.replies = [];
    this.send(line);
    return this.next();
  }

  /** 同 `say`，说不行的抛错。 */
  async command(line) {
    const said = await this.say(line);
    if (said.code >= 400) throw refused(said);
    return said;
  }

  // ---------- 数据连接 ----------

  /** 地址只用控制连接的那个：`PASV` 里写的常是内网地址。 */
  async passive() {
    const host = this.socket.remoteAddress ?? this.to.host;
    if (!this.old) {
      const said = await this.say("EPSV");
      const port = said.code === 229 && /\((.)\1\1(\d+)\1\)/.exec(said.text)?.[2];
      try {
        if (port) return await dial(host, Number(port));
      } catch (err) {
        if (this.gone) throw err;
      }
      // 不认得 EPSV、照它给的连不上（中间的防火墙不认得）：以后都用老的
      this.old = true;
    }
    const { text } = await this.command("PASV");
    const parts = /(\d+),(\d+),(\d+),(\d+),(\d+),(\d+)/.exec(text);
    if (!parts) throw fail(text);
    return dial(host, Number(parts[5]) * 256 + Number(parts[6]));
  }

  /** 开一条数据连接，说 `line`，内容交给 `work`；`last` 是传完后最多等多久服务器说成了。 */
  async transfer(line, work, { from = 0, last = LAST } = {}) {
    let data = await this.passive();
    this.data = data;
    data.on("error", () => {});
    // 服务器说完了没有
    let over = false;
    try {
      if (from) await this.command(`REST ${from}`);
      this.replies = [];
      this.send(line);
      let shaken;
      if (this.secured) {
        // 服务器要到开始传了才握手；多数要求接着控制连接的会话，不然当是别人
        shaken = this.shake(data, this.session);
        shaken.catch(() => {});
      }
      const said = await this.next();
      over = said.code >= 200;
      if (said.code >= 400) throw transient(said);
      if (shaken) {
        const plain = data;
        data = await shaken.catch((err) => {
          plain.destroy();
          throw Object.assign(err, { cut: true });
        });
        this.data = data;
        data.on("error", () => {});
        const { fingerprint256 } = data.getPeerCertificate();
        if (!data.isSessionReused() && fingerprint256 !== this.fingerprint) {
          throw fail("数据连接的证书和控制连接的不同", { en: "The data connection has a different certificate" });
        }
      }
      await work(data).catch((err) => {
        throw told(err) ? err : Object.assign(err, { cut: true });
      });
      if (over) return;
      const end = await this.next(last);
      over = true;
      if (end.code >= 400) throw transient(end);
    } catch (err) {
      data.destroy();
      // 传到一半的：把服务器说的那句收掉，后面的才对得上
      if (err.cut && !over && !this.gone) await this.next(3000).catch(() => {});
      throw err;
    } finally {
      this.data = null;
    }
  }

  /** 列目录的内容，一行一项。 */
  async lines(line) {
    const chunks = [];
    await this.transfer(line, async (data) => {
      for await (const chunk of data) chunks.push(chunk);
    });
    const whole = Buffer.concat(chunks);
    const lines = [];
    for (let from = 0; from < whole.length; ) {
      let to = whole.indexOf(10, from);
      if (to < 0) to = whole.length;
      const end = to > from && whole[to - 1] === 13 ? to - 1 : to;
      if (end > from) lines.push(this.names.decode(whole.subarray(from, end)));
      from = to + 1;
    }
    return lines;
  }

  // ---------- 文件 ----------

  /** 刚登录时在哪个目录。 */
  async home() {
    if (this.to.dir) return this.to.dir;
    const said = await this.command("PWD");
    return /"((?:[^"]|"")*)"/.exec(said.text)?.[1].replaceAll('""', '"') || "/";
  }

  /** 550 只说不行、不说为什么的（vsftpd 全是这样）：看一眼是没有还是不许。 */
  blame(path) {
    return async (err) => {
      if (err.ftp !== 550 || err.code !== codes.OTHER || this.gone) throw err;
      throw (await this.stat(path)) ? denied() : missing();
    };
  }

  unix() {
    return !/windows|win32/i.test(this.system);
  }

  async list(path) {
    const entries = await this.entries(path).catch(this.blame(path));
    let left = LINKS;
    for (const one of entries) {
      if (one.link && left-- > 0) await this.follow(one, join(path, one.name));
    }
    return entries;
  }

  /** 一层里有什么；链接没看指向哪。先进去再列：带空格的路径、`-a` 放一起各家读法不一样。 */
  async entries(path, plain = false) {
    await this.command(`CWD ${path}`);
    const known = (one) => one && one.name !== "." && one.name !== ".." && one.name !== "";
    if (!plain && this.can.has("MLST")) return (await this.lines("MLSD")).map(facts).filter(known);
    if (this.unix() && !this.shy) {
      try {
        const lines = await this.lines("LIST -a");
        // 把 -a 当成文件名的什么也不列
        if (lines.length) return lines.map((line) => listed(line)).filter(known);
      } catch (err) {
        if (this.gone) throw err;
      }
      this.shy = true;
    }
    return (await this.lines("LIST")).map((line) => listed(line)).filter(known);
  }

  /** 链接指向的是目录还是文件、多大。 */
  async follow(one, path) {
    one.dir = (await this.say(`CWD ${path}`)).code < 300;
    one.size = one.dir ? 0 : ((await this.size(path)) ?? one.size);
  }

  async size(path) {
    const said = await this.say(`SIZE ${path}`);
    const size = said.code === 213 ? Number(said.text.trim()) : NaN;
    return Number.isSafeInteger(size) ? size : null;
  }

  /** 一项；没有是 null。 */
  async stat(path) {
    const name = path.slice(path.lastIndexOf("/") + 1);
    if (!name) return { name: "", dir: true, link: false, size: 0, mtime: 0, mode: 0 };
    let found;
    if (this.can.has("MLST")) {
      const said = await this.say(`MLST ${path}`);
      if (said.code === 550) return null;
      if (said.code >= 400) throw refused(said);
      const line = said.lines.slice(1, -1).find((one) => one.includes("="));
      found = line && facts(line.trimStart());
    }
    if (!found) {
      try {
        found = (await this.entries(path.slice(0, -name.length))).find((one) => one.name === name);
      } catch (err) {
        if (err.ftp === 550) return null;
        throw err;
      }
    }
    if (!found) return null;
    if (found.link) await this.follow(found, path);
    return { ...found, name };
  }

  /** 取一个文件写进 `to`，最多 `limit` 字节。传到一半断了的接着传。 */
  async get(path, to, limit) {
    const size = await this.size(path);
    const file = await fs.promises.open(to, "w");
    let at = 0;
    try {
      await this.keep(async () => {
        if (at && (await this.size(path)) !== size) throw fail("文件在传输时变了", { en: "The file changed during the transfer" });
        // 不会从中间接着传的从头来
        if (at && !this.can.has("REST")) at = 0;
        await this.transfer(
          `RETR ${path}`,
          async (data) => {
            for await (const chunk of data) {
              const part = chunk.subarray(0, limit - at);
              await file.write(part, 0, part.length, at);
              at += part.length;
              if (at >= limit) return;
            }
          },
          { from: at },
        ).catch(this.blame(path)).catch((err) => {
          // 内容都到了，只差服务器说一句（隔着的防火墙早把闲着的控制连接断了）
          if (at < limit && !(this.gone && size !== null && at >= size)) throw err;
        });
        if (size !== null && at < Math.min(size, limit)) throw Object.assign(coded("ECONNRESET"), { cut: true });
      }, () => at);
    } finally {
      await file.close();
    }
  }

  /** 断了重连接着做。一点没多传就又断的，过几次算了。 */
  async keep(work, at) {
    for (let left = TRIES, before = -1; ; ) {
      try {
        if (this.gone) await this.connect();
        return await work();
      } catch (err) {
        const cut = err.cut || (this.gone && !told(err));
        if (this.gone?.code === "ABORT_ERR" || !cut) throw err;
        const now = at();
        left = now > before ? TRIES : left - 1;
        before = Math.max(before, now);
        if (left <= 0) throw err;
        await sleep(1000 * (TRIES - left));
      }
    }
  }

  /**
   * 把 `from` 写到 `path`。先写在旁边的临时名里，写完再换上去；旁边不许新建的直接写。`tell(bytes)`：写了多少。
   */
  async put(path, from, { replace, mtime, mode }, tell) {
    if (!replace && (await this.stat(path))) throw exists();
    const { size } = await fs.promises.stat(from);
    const temp = beside(path, "kuaipart");
    let target = temp;
    let at = 0;
    // 开始传了没有，交出去了多少
    let begun = false;
    let sent = 0;
    let placing = false;
    try {
      await this.keep(async () => {
        // 断过的：看那边收到了多少，不知道就从头来。比交出去的还多：是直接写的那个文件原来的内容，还没清掉
        const there = begun ? ((await this.size(target)) ?? 0) : 0;
        at = there <= Math.min(sent, size) ? there : 0;
        const work = (data) => {
          begun = true;
          return pour(from, at, data, (now) => tell((at = now)), (now) => (sent = now));
        };
        const send = () => this.transfer(`${at ? "APPE" : "STOR"} ${target}`, work, { last: SETTLE });
        const beat = setInterval(() => tell(at), 5000);
        try {
          await send().catch(async (err) => {
            if (begun || ![550, 553].includes(err.ftp)) throw err;
            target = path;
            await send().catch(this.blame(path));
          });
        } finally {
          clearInterval(beat);
        }
        const now = await this.size(target);
        if (now !== null && now !== size) throw Object.assign(coded("ECONNRESET"), { cut: true });
      }, () => at);
      if (mode) await this.say(`SITE CHMOD ${mode.toString(8)} ${target}`);
      // vsftpd 用 MDTM 带着时间来设；别的把整句当成文件名，不要紧
      const set = ["MFMT", "MDTM"].find((one) => this.can.has(one));
      if (mtime && set) await this.say(`${set} ${stamped(mtime)} ${target}`);
      placing = target !== path;
      if (placing) await this.swap(target, path, { replace, spare: true });
    } catch (err) {
      if (placing) throw err;
      // 没传成的收拾掉：叫停的那条连接已经断了，另连一次
      const clean = () => this.say(`DELE ${target}`).catch(() => {});
      if (target === temp && !this.gone) await clean();
      else if (target === temp) void this.run(null, clean).catch(() => {});
      throw err;
    }
  }

  /**
   * 改名。`replace`：目标有了的换掉；`spare`：没换成的 `from` 不要了（传好的临时文件）。
   *
   * 有的服务器不肯直接换：旧的先挪到旁边，新的改上去了才删它，没成的挪回来。断了重连接着做，叫停了另连一次收拾：
   * 停在哪一步，旧的、新的总有一份在。
   */
  async swap(from, to, { replace, spare } = {}) {
    const aside = beside(to, "kuaiold");
    let away = false;
    let again = false;
    const move = async (one, other) => {
      const said = await this.say(`RNFR ${one}`);
      return said.code >= 400 ? said : this.say(`RNTO ${other}`);
    };
    const settle = async () => {
      if (away && !(await this.stat(to))) {
        const said = await move(aside, to);
        if (said.code >= 400) throw refused(said);
      }
      if (away) await this.say(`DELE ${aside}`);
      if (spare) await this.say(`DELE ${from}`);
    };
    try {
      await this.keep(async () => {
        // 断的那一下做没做成不知道：`from` 不在了就是改上去了
        if (again && !(await this.stat(from))) return;
        again = true;
        await this.command(`RNFR ${from}`).catch(this.blame(from));
        let said = await this.say(`RNTO ${to}`);
        if (said.code >= 400 && replace) {
          away = true;
          if ((await move(to, aside)).code < 400) said = await move(from, to);
        }
        if (said.code >= 400) throw said.code === 550 && refused(said).code === codes.OTHER ? denied() : refused(said);
      }, () => 0);
    } catch (err) {
      try {
        if (!this.gone) await this.keep(settle, () => 0);
      } catch (worse) {
        if (away && told(worse)) throw stranded(aside, spare && from);
      }
      if (this.gone) void this.run(null, settle).catch(() => {});
      throw err;
    }
    if (away) await this.keep(() => this.say(`DELE ${aside}`), () => 0).catch(() => {});
  }

  async rename(from, to, replace) {
    if (!replace && (await this.stat(to))) throw exists();
    await this.swap(from, to, { replace });
  }

  async mkdir(path) {
    // 有的服务器对已经有了的也说建好了
    if (await this.stat(path)) throw exists();
    const said = await this.say(`MKD ${path}`);
    if (said.code >= 400) throw refused(said).code === codes.OTHER ? denied() : refused(said);
  }

  async chmod(path, mode) {
    await this.command(`SITE CHMOD ${mode.toString(8).padStart(3, "0")} ${path}`).catch(this.blame(path));
  }

  /** 删掉，目录连里面的一起；链接只删它自己。`tick`：又删了一个。 */
  async remove(path, tick) {
    const found = await this.stat(path);
    if (!found) throw missing();
    const file = async (one) => {
      await this.command(`DELE ${one}`).catch(this.blame(one));
      tick();
    };
    const dir = async (one) => {
      const entries = await this.entries(one);
      // MLSD 可能把指向目录的链接写成目录：跟进去删的就是别处的东西
      const plain = entries.some((each) => each.dir) && this.can.has("MLST") && this.unix() ? await this.entries(one, true) : [];
      const links = new Set(plain.filter((each) => each.link).map((each) => each.name));
      for (const each of entries) {
        const child = join(one, each.name);
        if (each.dir && !each.link && !links.has(each.name)) await dir(child);
        else await file(child);
      }
      await this.say("CWD /");
      await this.command(`RMD ${one}`).catch(this.blame(one));
      tick();
    };
    const above = path.slice(0, path.lastIndexOf("/")) || "/";
    const hidden = found.dir && !found.link && this.can.has("MLST") && this.unix();
    const link = found.link || (hidden && (await this.entries(above, true)).some((one) => one.link && one.name === found.name));
    await (found.dir && !link ? dir(path) : file(path));
  }
}

const join = (dir, name) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);

/** 没换成，原来的也放不回去：说明两份各在哪。 */
function stranded(old, fresh) {
  const [zh, en] = fresh ? [`，新内容在「${base(fresh)}」`, `; the new content is in “${base(fresh)}”`] : ["", ""];
  return fail(`替换失败：原文件已改名为「${base(old)}」${zh}`, { en: `Could not replace the file: the original was renamed to “${base(old)}”${en}` });
}

/** 数据连接断了、没开成（425、426、451）：能再来一次的。 */
function transient(said) {
  return [425, 426, 451].includes(said.code) ? Object.assign(coded("ECONNRESET", said.text), { cut: true }) : refused(said);
}

/** 把文件从 `at` 起倒进数据连接。`tell`：传到哪了；`gave`：交给连接的到哪了（可能还没发出去）。 */
async function pour(from, at, data, tell, gave) {
  let last = 0;
  const file = fs.createReadStream(from, { start: at, highWaterMark: 256 * 1024 });
  const broken = new Promise((_, reject) => {
    data.once("error", reject);
    data.once("close", () => reject(coded("ECONNRESET")));
  });
  broken.catch(() => {});
  try {
    for await (const chunk of file) {
      at += chunk.length;
      gave(at);
      if (!data.write(chunk)) await Promise.race([new Promise((resolve) => data.once("drain", resolve)), broken]);
      const now = Date.now();
      if (now - last >= TELL) {
        last = now;
        tell(at - data.writableLength);
      }
    }
  } finally {
    file.destroy();
  }
  const sent = new Promise((resolve) => data.end(resolve));
  await Promise.race([sent, broken]);
  tell(at);
}

function dial(host, port) {
  return new Promise((resolve, reject) => {
    const socket = net.connect({ host, port });
    const late = setTimeout(() => socket.destroy(coded("ETIMEDOUT")), WAIT);
    socket.once("error", (err) => {
      clearTimeout(late);
      reject(err);
    });
    socket.once("connect", () => {
      clearTimeout(late);
      resolve(socket);
    });
  });
}

module.exports = { Ftp, why };
