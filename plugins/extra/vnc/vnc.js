// VNC 服务器的头几句：握手到登录为止。只在测试连接时用，画面由网页里的 noVNC 接着做。
"use strict";

const crypto = require("node:crypto");
const net = require("node:net");

/** 等对方回话最多这么久 */
const WAIT = 10_000;

const REASONS = {
  ECONNREFUSED: ["连接被拒绝", "Connection refused"],
  ENOTFOUND: ["无法解析主机名", "Could not resolve the host name"],
  EAI_AGAIN: ["无法解析主机名", "Could not resolve the host name"],
  EHOSTUNREACH: ["主机不可达", "Host unreachable"],
  ENETUNREACH: ["网络不可达", "Network unreachable"],
  ECONNRESET: ["连接被重置", "Connection reset"],
  EPIPE: ["连接已断开", "Connection closed"],
  ETIMEDOUT: ["连接超时", "Connection timed out"],
  ENOTVNC: ["该端口上不是 VNC 服务", "The port is not a VNC service"],
  ESHORT: ["服务器提前断开", "The server closed the connection"],
};

/** 出错的原因：`[中文, 英文]`。`said` 是服务器自己说的。 */
function why(err) {
  return err.said ? [err.said, err.said] : (REASONS[err.code] ?? [err.message, err.message]);
}

const coded = (code) => Object.assign(new Error(code), { code });

/** 连上，等到它报出版本。回 `{socket, head}`：`head` 是已经收到的，socket 停着没在读。 */
function dial({ host, port }, signal) {
  return new Promise((resolve, reject) => {
    const socket = net.connect({ host, port, noDelay: true });
    let head = Buffer.alloc(0);
    const stop = () => socket.destroy(coded("ABORT_ERR"));
    const done = (err) => {
      clearTimeout(late);
      signal?.removeEventListener("abort", stop);
      socket.removeAllListeners();
      socket.pause();
      if (!err) return resolve({ socket, head });
      socket.on("error", () => {});
      socket.destroy();
      reject(err);
    };
    const late = setTimeout(() => done(coded("ETIMEDOUT")), WAIT);
    signal?.addEventListener("abort", stop);
    socket.on("error", done);
    socket.on("close", () => done(coded(head.length ? "ENOTVNC" : "ESHORT")));
    socket.on("data", (chunk) => {
      head = Buffer.concat([head, chunk]);
      if (!"RFB ".startsWith(head.toString("latin1", 0, 4))) done(coded("ENOTVNC"));
      else if (head.length >= 12) done(/^RFB \d{3}\.\d{3}\n/.test(head.toString("latin1", 0, 12)) ? undefined : coded("ENOTVNC"));
    });
  });
}

/** 密码的每个字节倒着排位当密钥，加密服务器给的 16 字节。Node.js 的单 DES 要另开，三次一样的 3DES 就是它。 */
function answer(password, challenge) {
  const key = Buffer.alloc(8);
  Buffer.from(password, "latin1").copy(key, 0, 0, 8);
  for (let at = 0; at < 8; at += 1) {
    let turned = 0;
    for (let bit = 0; bit < 8; bit += 1) if (key[at] & (1 << bit)) turned |= 128 >> bit;
    key[at] = turned;
  }
  const des = crypto.createCipheriv("des-ede3-ecb", Buffer.concat([key, key, key]), null);
  des.setAutoPadding(false);
  return Buffer.concat([des.update(challenge), des.final()]);
}

/** 一句一句收发。 */
class Talk {
  constructor({ socket, head }) {
    this.socket = socket;
    this.got = head;
    socket.on("data", (chunk) => {
      this.got = Buffer.concat([this.got, chunk]);
      this.wake?.();
    });
    socket.on("error", (err) => this.end(err));
    socket.on("close", () => this.end(coded("ESHORT")));
    socket.resume();
  }

  end(err) {
    this.over ??= err;
    this.wake?.();
  }

  async read(size) {
    while (this.got.length < size) {
      if (this.over) throw this.over;
      await new Promise((resolve) => (this.wake = resolve));
    }
    const part = this.got.subarray(0, size);
    this.got = this.got.subarray(size);
    return part;
  }

  async word() {
    return (await this.read(4)).readUInt32BE();
  }

  async text() {
    return (await this.read(Math.min(await this.word(), 4096))).toString("utf8");
  }
}

/** 没登录上：`login` 是密码不对，`said` 是服务器说的原因。 */
function refused(said, login) {
  return Object.assign(new Error(said || "refused"), { said, login });
}

/**
 * 登录看看。回 `{name, version, checked}`：桌面的名字；`checked` 为假的是这种登录方式这里不会，密码对不对
 * 没看。要密码又没给的抛 `{needs: true}`。
 */
async function test(to, signal) {
  const line = await dial(to, signal);
  const { socket } = line;
  const stop = () => socket.destroy(coded("ABORT_ERR"));
  const late = setTimeout(() => socket.destroy(coded("ETIMEDOUT")), WAIT);
  signal?.addEventListener("abort", stop);
  try {
    const talk = new Talk(line);
    const said = (await talk.read(12)).toString("latin1");
    const minor = Number(said.slice(8, 11));
    // 3.889 这类是 macOS 自己的写法，照 3.8 说
    const version = minor >= 8 ? 8 : minor === 7 ? 7 : 3;
    socket.write(`RFB 003.00${version}\n`);
    let types;
    if (version === 3) types = [await talk.word()];
    else types = [...(await talk.read((await talk.read(1))[0]))];
    if (!types.length || types[0] === 0) throw refused(await talk.text());
    const way = types.includes(1) ? 1 : types.includes(2) ? 2 : 0;
    if (!way) return { version: `3.${version}`, name: "", checked: false };
    if (way === 2 && !to.password) throw Object.assign(refused("", true), { needs: true });
    if (version > 3) socket.write(Buffer.from([way]));
    if (way === 2) socket.write(answer(to.password, await talk.read(16)));
    if (way === 2 || version === 8) {
      if (await talk.word()) throw refused(version === 8 ? await talk.text() : "", way === 2);
    }
    // 和别人一起看，不把正连着的挤掉
    socket.write(Buffer.from([1]));
    await talk.read(20);
    return { version: `3.${version}`, name: await talk.text(), checked: true };
  } finally {
    clearTimeout(late);
    signal?.removeEventListener("abort", stop);
    socket.destroy();
  }
}

module.exports = { answer, dial, test, why };
