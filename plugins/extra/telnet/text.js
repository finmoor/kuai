// 编码、自动登录、行编辑：不碰网络，单独测。
"use strict";

/** 从 UTF-8 编成 `name`：Node.js 只会解码，照解码的结果反着列一张表。 */
function encoder(name) {
  if (name === "utf-8") return (text) => Buffer.from(text, "utf8");
  if (name === "latin1") return (text) => Buffer.from(text, "latin1");
  const decoder = new TextDecoder(name);
  const table = new Map();
  for (let high = 0x81; high <= 0xfe; high += 1) {
    for (let low = 0x40; low <= 0xfe; low += 1) {
      const bytes = Buffer.from([high, low]);
      const text = decoder.decode(bytes);
      if ([...text].length === 1 && text !== "\ufffd" && !table.has(text)) table.set(text, bytes);
    }
    const one = Buffer.from([high]);
    const text = decoder.decode(one);
    if ([...text].length === 1 && text !== "\ufffd" && !table.has(text)) table.set(text, one);
  }
  return (text) =>
    Buffer.concat(
      [...text].map((char) => (char.codePointAt(0) < 0x80 ? Buffer.from(char) : (table.get(char) ?? Buffer.from("?")))),
    );
}

/** 边收边解：字拆在两段里的接得上。 */
function decoder(name) {
  if (name === "latin1") return (bytes) => bytes.toString("latin1");
  const inner = new TextDecoder(name);
  return (bytes) => inner.decode(bytes, { stream: true });
}

const LOGIN = /(?:login|user ?name|user|用户名|登录|账号)\s*[:：]\s*$/i;
const PASSWORD = /(?:password|passwd|passcode|密码|口令)[^\n]{0,40}[:：]\s*$/i;

/** 自动登录：看着屏幕上最后一行，提示来了各答一次。用户自己敲了键就不替他答。 */
class Login {
  constructor({ user = "", password = "" }) {
    this.left = { user, password };
    this.tail = "";
  }

  stop() {
    this.left = {};
  }

  /** 收到一段字：该答什么；不用答是空的。 */
  see(text) {
    if (!this.left.user && !this.left.password) return "";
    // eslint-disable-next-line no-control-regex
    this.tail = (this.tail + text.replace(/\x1b\[[0-9;?]*[a-z]/gi, "")).slice(-200);
    const line = this.tail.split(/[\r\n]/).pop();
    for (const [which, hint] of [["password", PASSWORD], ["user", LOGIN]]) {
      if (this.left[which] && hint.test(line)) {
        const said = this.left[which];
        this.left[which] = "";
        // 答了密码就不再答用户名：再问就是密码不对
        if (which === "password") this.stop();
        this.tail = "";
        return said;
      }
    }
    return "";
  }
}

/** 对方不回显、也不一个字一个字收的：这边攒成一行，能退格，回车时整行发。 */
class Line {
  constructor() {
    this.text = [];
  }

  /** 敲了 `text`：`show` 画在屏幕上，`send` 发出去。 */
  type(text) {
    let show = "";
    let send = "";
    for (const char of text) {
      if (char === "\r" || char === "\n") {
        show += "\r\n";
        send += `${this.text.join("")}\r`;
        this.text = [];
      } else if (char === "\x7f" || char === "\b") {
        const gone = this.text.pop();
        if (gone) show += wide(gone) ? "\b\b  \b\b" : "\b \b";
      } else if (char < " ") {
        // Ctrl+C 这些马上发
        send += char;
      } else {
        this.text.push(char);
        show += char;
      }
    }
    return { show, send };
  }
}

/** 占两格的字。 */
function wide(char) {
  return /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe6f\uff00-\uff60\uffe0-\uffe6]/.test(char) || char.length > 1;
}

const REASONS = {
  ECONNREFUSED: ["连接被拒绝", "Connection refused"],
  ENOTFOUND: ["无法解析主机名", "Could not resolve the host name"],
  EAI_AGAIN: ["无法解析主机名", "Could not resolve the host name"],
  EHOSTUNREACH: ["主机不可达", "Host unreachable"],
  ENETUNREACH: ["网络不可达", "Network unreachable"],
  ECONNRESET: ["连接被重置", "Connection reset"],
  ETIMEDOUT: ["连接超时", "Connection timed out"],
};

/** 连上了马上被关掉的。 */
const CLOSED = ["连接被对方关闭", "Connection closed by the other side"];

/** 网络的错怎么说：`[中文, 英文]`。 */
function why(err) {
  return REASONS[err.code] ?? [err.message, err.message];
}

module.exports = { CLOSED, Line, Login, decoder, encoder, why };
