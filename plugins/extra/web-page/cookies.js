// 网页的 Cookie 由插件收着：页面在沙盒里存不了，几台设备看同一份，登录一次就行。
"use strict";

/** 都是一个网站的，不看域名。 */
class Cookies {
  constructor(saved = []) {
    this.all = saved;
  }

  /** 收一句 `Set-Cookie`；`script` 是网页的脚本写的，它不能写、也不能改只给服务器看的。 */
  take(line, path, { secure, script = false }, now = Date.now()) {
    const [pair, ...rest] = line.split(";");
    const at = pair.indexOf("=");
    const name = pair.slice(0, at).trim();
    if (at < 1 || !name) return;
    const more = new Map(rest.map((one) => one.split("=").map((part) => part.trim())).map(([key, value = ""]) => [key.toLowerCase(), value]));
    if (more.has("secure") && !secure) return;
    const hidden = more.has("httponly");
    const where = more.get("path")?.startsWith("/") ? more.get("path") : path.slice(0, path.lastIndexOf("/")) || "/";
    const old = this.all.find((one) => one.name === name && one.path === where);
    if (script && (hidden || old?.hidden)) return;
    const age = more.has("max-age") ? Number(more.get("max-age")) * 1000 + now : Date.parse(more.get("expires") ?? "");
    this.all = this.all.filter((one) => one !== old);
    if (!(age <= now)) this.all.push({ name, value: pair.slice(at + 1).trim(), path: where, until: Number.isNaN(age) ? 0 : age, hidden });
  }

  /** 去 `path` 该带的，路径长的在前；`script` 是脚本看得到的那几个。 */
  for(path, { script = false } = {}, now = Date.now()) {
    this.all = this.all.filter((one) => !one.until || one.until > now);
    const under = (one) => path === one.path || path.startsWith(one.path.endsWith("/") ? one.path : `${one.path}/`);
    return this.all.filter((one) => under(one) && !(script && one.hidden)).sort((a, b) => b.path.length - a.path.length);
  }

  header(path) {
    return this.for(path)
      .map((one) => `${one.name}=${one.value}`)
      .join("; ");
  }
}

module.exports = { Cookies };
