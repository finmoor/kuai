// Telnet 协议（RFC 854、855、856、857、858、1073、1091、1572）：不碰网络，收字节、回字节，单独测。
"use strict";

const IAC = 255;
const DONT = 254;
const DO = 253;
const WONT = 252;
const WILL = 251;
const SB = 250;
const SE = 240;

const BINARY = 0;
const ECHO = 1;
const SGA = 3;
const TTYPE = 24;
const NAWS = 31;
const NEW_ENVIRON = 39;

/** 对方开了我们就跟着的；别的一律不要。 */
const WANTED = new Set([BINARY, ECHO, SGA]);

/** 一条子协商。里面的 255 要写两遍。 */
function sub(option, bytes) {
  return [IAC, SB, option, ...bytes.flatMap((byte) => (byte === IAC ? [IAC, IAC] : [byte])), IAC, SE];
}

class Telnet {
  /** `term` 是终端类型，`user` 是用户名（可以没有），`size` 是 `[列, 行]`。 */
  constructor({ term = "xterm-256color", user = "", size = [80, 24] } = {}) {
    this.names = [term.toUpperCase(), "XTERM", "VT100"].filter((name, at, all) => all.indexOf(name) === at);
    this.named = 0;
    this.user = user;
    this.size = size;
    /** 我们这边开着的、对方开着的 */
    this.ours = new Set();
    this.theirs = new Set();
    /** 我们先提的，等着对方回：回了不用再答 */
    this.asked = new Set();
    this.state = "data";
    this.verb = 0;
    this.option = 0;
    this.body = [];
    this.cr = false;
    this.spoken = false;
  }

  /** 对方替我们回显。 */
  get echoed() {
    return this.theirs.has(ECHO);
  }

  /** 一个字一个字地发；不是的攒成一行再发。 */
  get byChar() {
    return this.theirs.has(ECHO) || this.theirs.has(SGA);
  }

  /** 我们能做的。 */
  offers() {
    return [BINARY, SGA, TTYPE, NAWS, ...(this.user ? [NEW_ENVIRON] : [])];
  }

  /** 连上以后先提的：标准端口上的对面一定是 Telnet，别的端口等它先说。 */
  hello() {
    const reply = [];
    for (const option of [TTYPE, NAWS, ...(this.user ? [NEW_ENVIRON] : [])]) {
      reply.push(IAC, WILL, option);
      this.asked.add(`us${option}`);
    }
    reply.push(IAC, DO, SGA);
    this.asked.add(`him${SGA}`);
    return Buffer.from(reply);
  }

  /** 窗口大小变了：谈过的告诉对方。 */
  resize(size) {
    this.size = size;
    return Buffer.from(this.ours.has(NAWS) ? this.window() : []);
  }

  window() {
    const [cols, rows] = this.size.map((one) => Math.max(1, Math.min(65535, one)));
    return sub(NAWS, [cols >> 8, cols & 255, rows >> 8, rows & 255]);
  }

  /** 收到一段：`data` 是给终端的，`reply` 是要回给对方的。 */
  receive(chunk) {
    const data = [];
    const reply = [];
    for (const byte of chunk) this.step(byte, data, reply);
    return { data: Buffer.from(data), reply: Buffer.from(reply) };
  }

  step(byte, data, reply) {
    switch (this.state) {
      case "data":
        if (byte === IAC) this.state = "iac";
        else {
          // 不是二进制时回车后面跟着的 NUL 只是占位
          if (!(byte === 0 && this.cr && !this.theirs.has(BINARY))) data.push(byte);
          this.cr = byte === 13;
        }
        return;
      case "iac":
        this.state = "data";
        if (byte === IAC) data.push(IAC);
        else if (byte === SB) this.state = "option";
        else if (byte >= WILL) {
          this.verb = byte;
          this.state = "verb";
        }
        return;
      case "verb":
        this.state = "data";
        this.spoken = true;
        this.negotiate(this.verb, byte, reply);
        return;
      case "option":
        this.option = byte;
        this.body = [];
        this.state = "sub";
        return;
      case "sub":
        if (byte === IAC) this.state = "subiac";
        // 太长的不是正经的子协商
        else if (this.body.length < 4096) this.body.push(byte);
        return;
      default:
        if (byte === SE) {
          this.state = "data";
          this.told(this.option, this.body, reply);
        } else {
          this.body.push(byte);
          this.state = "sub";
        }
    }
  }

  /** 只在状态变了时回，不然两边会一直答下去。 */
  negotiate(verb, option, reply) {
    const him = verb === WILL || verb === WONT;
    const on = verb === WILL || verb === DO;
    const set = him ? this.theirs : this.ours;
    const asked = this.asked.delete(`${him ? "him" : "us"}${option}`);
    const fits = him ? WANTED.has(option) : this.offers().includes(option);
    if (on && !fits) {
      reply.push(IAC, him ? DONT : WONT, option);
      return;
    }
    if (on !== set.has(option)) {
      if (on) set.add(option);
      else set.delete(option);
      if (!asked) reply.push(IAC, him ? (on ? DO : DONT) : on ? WILL : WONT, option);
    }
    if (option === NAWS && !him && on) reply.push(...this.window());
  }

  /** 对方在子协商里问的。 */
  told(option, body, reply) {
    // 1 是 SEND，0 是 IS
    if (body[0] !== 1) return;
    if (option === TTYPE) {
      const name = this.names[Math.min(this.named, this.names.length - 1)];
      this.named += 1;
      reply.push(...sub(TTYPE, [0, ...Buffer.from(name, "latin1")]));
    } else if (option === NEW_ENVIRON && this.user) {
      reply.push(...sub(NEW_ENVIRON, [0, 0, ...Buffer.from("USER"), 1, ...Buffer.from(this.user)]));
    }
  }

  /** 键盘上来的写成要发的：`enter` 是回车键发什么。 */
  send(bytes, enter = "cr") {
    const ends = { cr: this.ours.has(BINARY) ? [13] : [13, 0], crlf: [13, 10], lf: [10] }[enter];
    const out = [];
    for (const byte of bytes) {
      if (byte === IAC) out.push(IAC, IAC);
      else if (byte === 13) out.push(...ends);
      else out.push(byte);
    }
    return Buffer.from(out);
  }
}

module.exports = { Telnet };
