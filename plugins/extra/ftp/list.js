// 目录列表：MLSD 的每样都写明，LIST 是各家照自己的样子画的（Unix 的 ls、Windows 的 dir）。
"use strict";

const MONTHS = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/** `20240131120000`、`20240131120000.123`，都是 UTC；读不出来是 0。 */
function stamp(text = "") {
  const parts = /^(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})/.exec(text);
  if (!parts) return 0;
  const [, year, month, day, hour, minute, second] = parts.map(Number);
  return Date.UTC(year, month - 1, day, hour, minute, second);
}

/** 反过来，`MFMT` 用。 */
function stamped(ms) {
  return new Date(ms).toISOString().slice(0, 19).replace(/\D/g, "");
}

/**
 * `MLSD`、`MLST` 的一行：`type=file;size=3;modify=20240131120000;UNIX.mode=0644; a.txt`。目录自己、上一级
 * 的不要，是 null。
 */
function facts(line) {
  const at = line.indexOf("; ") >= 0 ? line.indexOf("; ") + 1 : line.indexOf(" ");
  if (at < 0) return null;
  const known = new Map(
    line.slice(0, at).split(";").filter(Boolean).map((one) => {
      const eq = one.indexOf("=");
      return [one.slice(0, eq).trim().toLowerCase(), one.slice(eq + 1)];
    }),
  );
  const type = (known.get("type") ?? "").toLowerCase();
  if (type === "cdir" || type === "pdir") return null;
  return {
    name: line.slice(at + 1),
    dir: type === "dir",
    link: /^os\.unix=s(ym)?link/.test(type),
    size: Number(known.get("size") ?? known.get("sizd") ?? 0) || 0,
    mtime: stamp(known.get("modify")),
    mode: parseInt(known.get("unix.mode") ?? "0", 8) & 0o7777,
  };
}

/** `rwxr-sr-x` 这九个字写成数。 */
function bits(text) {
  let mode = 0;
  [...text].forEach((char, at) => {
    if ("rwxst".includes(char)) mode |= 0o400 >> at;
    if ("sStT".includes(char)) mode |= [0o4000, 0o2000, 0o1000][Math.floor(at / 3)];
  });
  return mode;
}

/** 日期的几种写法：`Jan 31 12:00`、`31 Jan 2023`、`1月 31 12:00`、`2024-01-31 12:00:00 +0800` */
const DATE = [
  String.raw`[A-Za-z]\S*\s+\d+\s+(?:\d+:\d+|\d{4})`,
  String.raw`\d+\s+[A-Za-z]\S*\s+(?:\d+:\d+|\d{4})`,
  String.raw`\d+月\s*\d+日?\s+(?:\d+:\d+|\d{4}年?)`,
  String.raw`\d{4}-\d\d-\d\d \d\d:\d\d(?::\d\d\S*(?: [-+]\d{4})?)?`,
].join("|");
const UNIX = new RegExp(String.raw`^([-ldbcpsD])([-rwxsStT]{9})\S*\s+\d+\s+(?:.*?\s)?(\d+)\s+(${DATE}) (.+)$`);
const DOS = /^(\d\d)-(\d\d)-(\d{2,4})\s+(\d\d):(\d\d)\s*([AP]M)?\s+(<\w+>|[\d,.]+)\s+(.+)$/i;

/** 只写时刻的是一年以内的。服务器的时区不知道，当 UTC。 */
function dated(text, now) {
  const iso = /^(\d{4})-(\d\d)-(\d\d) (\d\d):(\d\d)/.exec(text);
  if (iso) return Date.UTC(iso[1], iso[2] - 1, iso[3], iso[4], iso[5]);
  const parts = text.replace(/^(\d+)月\s*/, "$1月 ").split(/\s+/);
  const [name, day] = /^\d+$/.test(parts[0]) ? [parts[1], parts[0]] : parts;
  const month = name.endsWith("月") ? parseInt(name, 10) - 1 : MONTHS.indexOf(name.slice(0, 3).toLowerCase());
  if (month < 0) return 0;
  const clock = /^(\d+):(\d+)$/.exec(parts[2]);
  if (!clock) return Date.UTC(parseInt(parts[2], 10), month, parseInt(day, 10));
  const year = new Date(now).getUTCFullYear();
  const at = Date.UTC(year, month, parseInt(day, 10), Number(clock[1]), Number(clock[2]));
  // 不写年份的是过去一年里的
  return at > now + 86400000 ? Date.UTC(year - 1, month, parseInt(day, 10), Number(clock[1]), Number(clock[2])) : at;
}

/** `LIST` 的一行；认不出、不是文件目录的是 null。 */
function listed(line, now = Date.now()) {
  const unix = UNIX.exec(line);
  if (unix) {
    const [, kind, rights, size, date, rest] = unix;
    const link = kind === "l";
    const arrow = link ? rest.indexOf(" -> ") : -1;
    return {
      name: arrow >= 0 ? rest.slice(0, arrow) : rest,
      dir: kind === "d",
      link,
      size: Number(size),
      mtime: dated(date, now),
      mode: bits(rights),
    };
  }
  const dos = DOS.exec(line);
  if (!dos) return null;
  const [, month, day, short, hour, minute, half, size, name] = dos;
  const year = short.length === 4 ? Number(short) : Number(short) + (Number(short) < 70 ? 2000 : 1900);
  const clock = half ? (Number(hour) % 12) + (half.toUpperCase() === "PM" ? 12 : 0) : Number(hour);
  const dir = /^</.test(size);
  return {
    name,
    dir,
    link: /^<(?!dir)/i.test(size),
    size: dir ? 0 : Number(size.replace(/[,.]/g, "")),
    mtime: Date.UTC(year, Number(month) - 1, Number(day), clock, Number(minute)),
    mode: 0,
  };
}

module.exports = { facts, listed, stamped };
