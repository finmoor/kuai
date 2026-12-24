// 文件名的编码、网络的错怎么说：不碰网络，单独测。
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

/** 一台服务器的文件名怎么编。`auto`：先当 UTF-8，碰到不是的改用 GBK，从此都用它（`learned` 记下）。
 * 只照文件名、路径认：说自己「UTF-8」的服务器，盘上的老文件名也可能是 GBK。 */
class Names {
  constructor(name, learned = () => {}) {
    this.learned = learned;
    this.use(name === "auto" ? "utf-8" : name);
    this.sure = name !== "auto";
  }

  use(name) {
    this.name = name;
    this.sure = true;
    this.encode = encoder(name);
    this.decoder = name === "latin1" ? { decode: (bytes) => Buffer.from(bytes).toString("latin1") } : new TextDecoder(name);
  }

  /** 服务器自己的话（欢迎词、出错的原因）：和文件名不一定一个编码，不拿来认。 */
  read(bytes) {
    if (this.sure) return this.decoder.decode(bytes);
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    } catch {
      return new TextDecoder("gbk").decode(bytes);
    }
  }

  decode(bytes) {
    if (this.sure) return this.decoder.decode(bytes);
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    } catch {
      this.use("gbk");
      this.learned("gbk");
      return this.decoder.decode(bytes);
    }
  }
}

const REASONS = {
  ECONNREFUSED: ["连接被拒绝", "Connection refused"],
  ENOTFOUND: ["无法解析主机名", "Could not resolve the host name"],
  EAI_AGAIN: ["无法解析主机名", "Could not resolve the host name"],
  EHOSTUNREACH: ["主机不可达", "Host unreachable"],
  ENETUNREACH: ["网络不可达", "Network unreachable"],
  ECONNRESET: ["连接被重置", "Connection reset"],
  EPIPE: ["连接已断开", "Connection closed"],
  ETIMEDOUT: ["连接超时", "Connection timed out"],
};

const CERTS = {
  DEPTH_ZERO_SELF_SIGNED_CERT: ["自签名证书", "self-signed certificate"],
  SELF_SIGNED_CERT_IN_CHAIN: ["自签名证书", "self-signed certificate"],
  UNABLE_TO_GET_ISSUER_CERT: ["颁发机构不受信任", "unknown issuer"],
  UNABLE_TO_GET_ISSUER_CERT_LOCALLY: ["颁发机构不受信任", "unknown issuer"],
  UNABLE_TO_VERIFY_LEAF_SIGNATURE: ["颁发机构不受信任", "unknown issuer"],
  CERT_HAS_EXPIRED: ["证书已过期", "certificate has expired"],
  CERT_NOT_YET_VALID: ["证书尚未生效", "certificate is not yet valid"],
  ERR_TLS_CERT_ALTNAME_INVALID: ["证书中的名称与地址不符", "the name in the certificate does not match the address"],
};

/** 证书为什么不受信任：`[中文, 英文]`。 */
function doubt(code) {
  return CERTS[code] ?? [code, code];
}

/** 网络的错怎么说：`[中文, 英文]`。 */
function why(err) {
  return REASONS[err.code] ?? [err.message, err.message];
}

module.exports = { Names, doubt, encoder, why };
