// 测试用的 FTP 服务器：把一个目录放出去。能学各家的样子：没有 MLSD、没有 EPSV、只认 GBK、改名不肯盖掉原来
// 的、传到一半断掉。也能单独运行：node test-server.js '{"root": "…"}'，第一行写出端口。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const net = require("node:net");
const path = require("node:path");
const tls = require("node:tls");

const { encoder } = require("./text.js");

const der = (tag, ...parts) => {
  const body = Buffer.concat(parts.map((part) => Buffer.from(part)));
  const size = body.length < 128 ? [body.length] : [0x82, body.length >> 8, body.length & 255];
  return Buffer.concat([Buffer.from([tag, ...size]), body]);
};

/** 自己签的证书，每次现做。 */
function certificate(name) {
  const { privateKey, publicKey } = crypto.generateKeyPairSync("ec", { namedCurve: "prime256v1" });
  const oid = (hex) => der(6, Buffer.from(hex, "hex"));
  const how = der(0x30, oid("2a8648ce3d040302"));
  const who = der(0x30, der(0x31, der(0x30, oid("550403"), der(0x0c, name))));
  const when = der(0x30, der(0x17, "240101000000Z"), der(0x17, "490101000000Z"));
  const serial = Buffer.from([1, ...crypto.randomBytes(7)]);
  const body = der(0x30, der(0xa0, der(2, [2])), der(2, serial), how, who, when, who, publicKey.export({ type: "spki", format: "der" }));
  const whole = der(0x30, body, how, der(3, [0], crypto.sign("sha256", body, privateKey)));
  return {
    key: privateKey.export({ type: "pkcs8", format: "pem" }),
    cert: `-----BEGIN CERTIFICATE-----\n${whole.toString("base64").match(/.{1,64}/g).join("\n")}\n-----END CERTIFICATE-----\n`,
  };
}

const two = (n) => String(n).padStart(2, "0");
const MONTHS = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" ");

/**
 * `how`：`root` 放出去的目录；`user`、`password`；`mlsd`、`epsv`、`utf8` 写 false 是没有；`dos` 列表写成
 * Windows 的样子；`encoding` 文件名的编码；`tls` 是 `explicit`、`implicit`；`strict` 数据连接要接着控制连接的
 * 会话；`keep` 改名不肯盖掉原来的；`stuck` 名字对得上这个正则的不许改名；`cut` 头一次传到这么多字节断开；`idle`
 * 多少毫秒没动静就断开；`hello` 欢迎词（字节）；`on(说的一句)` 回 `cut` 是不做、断开，`lost` 是做了不回话、断开，别的
 * 字是就回这句。
 */
async function serve(how) {
  const { root, user = "ops", password = "secret", encoding = "utf-8" } = how;
  const encode = encoder(encoding);
  const decoder = new TextDecoder(encoding);
  const context = how.tls && tls.createSecureContext(certificate("ftp.test"));
  const seen = [];
  const sockets = new Set();
  let cut = how.cut ?? 0;

  const client = (raw) => {
    let socket;
    let cwd = "/";
    let passive = null;
    let secured = false;
    let from = null;
    let start = 0;
    let named = "";
    let rest = Buffer.alloc(0);
    const real = (name) => path.join(root, path.posix.join("/", name.startsWith("/") ? name : path.posix.join(cwd, name)));
    let mute = false;
    const say = (text) => !mute && socket.write(encode(`${text}\r\n`));

    const wrap = (plain) => {
      const safe = new tls.TLSSocket(plain, { isServer: true, secureContext: context });
      safe.on("error", () => {});
      return safe;
    };

    /** 开数据连接，交给 `work`；`work` 回 false 是断了，回一句是最后说这句。 */
    const transfer = async (work) => {
      const plain = await passive;
      passive = null;
      if (!plain) return say("425 Use PASV first");
      say("150 Here it comes");
      let data = plain;
      if (secured) {
        data = wrap(plain);
        const reused = await new Promise((resolve) => {
          data.once("secure", () => resolve(data.isSessionReused()));
          data.once("close", () => resolve(false));
        });
        if (how.strict && !reused) {
          data.destroy();
          return say("425 TLS session was not reused");
        }
      }
      const done = await work(data).catch(() => false);
      if (done === false) {
        data.destroy();
        plain.destroy();
        // 整条都断了，像拔了网线
        return socket.destroy();
      }
      say(done ?? "226 Done");
    };

    const line = (name, full) => {
      const own = fs.lstatSync(full);
      const link = own.isSymbolicLink();
      const time = own.mtime;
      if (how.dos) {
        const hour = time.getUTCHours();
        const clock = `${two(hour % 12 || 12)}:${two(time.getUTCMinutes())}${hour < 12 ? "AM" : "PM"}`;
        const size = own.isDirectory() ? "<DIR>         " : String(own.size).padStart(20);
        return `${two(time.getUTCMonth() + 1)}-${two(time.getUTCDate())}-${two(time.getUTCFullYear() % 100)}  ${clock} ${size} ${name}`;
      }
      const recent = Date.now() - time < 180 * 86400000;
      const date = `${MONTHS[time.getUTCMonth()]} ${two(time.getUTCDate())} ${recent ? `${two(time.getUTCHours())}:${two(time.getUTCMinutes())}` : ` ${time.getUTCFullYear()}`}`;
      const kind = link ? "l" : own.isDirectory() ? "d" : "-";
      return `${kind}rw-r--r--    1 ops      ops      ${String(own.size).padStart(8)} ${date} ${name}${link ? ` -> ${fs.readlinkSync(full)}` : ""}`;
    };
    // 链接写成它指向的，有的服务器就是这样
    const fact = (name, full) => {
      const meta = fs.statSync(full);
      const time = meta.mtime.toISOString().replace(/\D/g, "").slice(0, 14);
      return `type=${meta.isDirectory() ? "dir" : "file"};size=${meta.size};modify=${time};UNIX.mode=0${(meta.mode & 0o777).toString(8)}; ${name}`;
    };
    const list = (make) => transfer(async (data) => {
      const names = fs.readdirSync(real(cwd));
      const whole = encode(names.map((name) => `${make(name, path.join(real(cwd), name))}\r\n`).join(""));
      await new Promise((resolve) => data.end(whole, resolve));
    });

    const does = {
      USER: (arg) => {
        named = arg;
        say(arg === "anonymous" && !how.anonymous ? "530 Not allowed" : "331 Password please");
      },
      PASS: (arg) => {
        if (named === "anonymous" || (named === user && arg === password)) return say("230 Welcome");
        say("530 Login incorrect.");
        socket.end();
      },
      AUTH: () => {
        if (how.tls !== "explicit") return say("502 Not implemented");
        say("234 Go ahead");
        socket.removeAllListeners("data");
        secured = true;
        attach(wrap(raw));
      },
      PBSZ: () => say("200 OK"),
      PROT: () => say("200 OK"),
      SYST: () => say(how.dos ? "215 Windows_NT" : "215 UNIX Type: L8"),
      FEAT: () => {
        const names = ["SIZE", "MFMT", "REST STREAM", how.utf8 !== false && "UTF8", how.mlsd !== false && "MLST type*;size*;modify*;"];
        say(`211-Features:\r\n${names.filter(Boolean).map((one) => ` ${one}\r\n`).join("")}211 End`);
      },
      OPTS: () => say("200 OK"),
      TYPE: () => say("200 OK"),
      PWD: () => say(`257 "${cwd.replaceAll('"', '""')}" is current`),
      CWD: (arg) => {
        const full = real(arg);
        if (!fs.existsSync(full) || !fs.statSync(full).isDirectory()) return say("550 Failed to change directory.");
        cwd = arg;
        say("250 OK");
      },
      EPSV: () => (how.epsv === false ? say("500 What?") : listen((port) => `229 Extended (|||${port}|)`)),
      // 地址写成内网里不通的，像 NAT 后面的服务器
      PASV: () => listen((port) => `227 Passive (10,255,255,1,${port >> 8},${port & 255})`),
      MLSD: () => list(fact),
      LIST: () => list(line),
      MLST: (arg) => {
        const full = real(arg);
        if (how.mlsd === false) return say("500 What?");
        if (!fs.existsSync(full)) return say("550 No such file");
        say(`250-Listing\r\n ${fact(arg, full)}\r\n250 End`);
      },
      SIZE: (arg) => {
        const full = real(arg);
        if (!fs.existsSync(full) || fs.statSync(full).isDirectory()) return say("550 No such file");
        say(`213 ${fs.statSync(full).size}`);
      },
      REST: (arg) => {
        start = Number(arg);
        say("350 OK");
      },
      RETR: (arg) => {
        const full = real(arg);
        if (!fs.existsSync(full)) return say("550 No such file");
        const at = start;
        start = 0;
        return transfer(async (data) => {
          const file = fs.createReadStream(full, { start: at, highWaterMark: 64 * 1024 });
          let sent = 0;
          for await (const chunk of file) {
            if (cut && sent + chunk.length > cut) {
              cut = 0;
              await new Promise((resolve) => setTimeout(resolve, 50));
              return false;
            }
            sent += chunk.length;
            if (!data.write(chunk)) await new Promise((resolve) => {
              const go = () => (data.off("drain", go), data.off("close", go), resolve());
              data.on("drain", go).on("close", go);
            });
            if (data.destroyed) return "426 Aborted";
            if (how.slow) await new Promise((resolve) => setTimeout(resolve, how.slow));
          }
          await new Promise((resolve) => data.end(resolve));
        });
      },
      STOR: (arg, flags = "w") => {
        if (how.fixed && /kuaipart$/.test(arg)) return say("553 Could not create file");
        return transfer(async (data) => {
          const file = fs.openSync(real(arg), flags);
          let got = 0;
          try {
            for await (const chunk of data) {
              fs.writeSync(file, chunk);
              got += chunk.length;
              if (cut && got > cut) {
                cut = 0;
                return false;
              }
              if (how.slow) await new Promise((resolve) => setTimeout(resolve, how.slow));
            }
          } finally {
            fs.closeSync(file);
          }
        });
      },
      APPE: (arg) => does.STOR(arg, "a"),
      MFMT: (arg) => {
        const [, time, name] = /^(\d{14}) (.*)$/.exec(arg);
        const [year, month, day, hour, minute, second] = time.match(/^\d{4}|\d\d/g).map(Number);
        const at = new Date(Date.UTC(year, month - 1, day, hour, minute, second));
        fs.utimesSync(real(name), at, at);
        say("213 OK");
      },
      SITE: (arg) => {
        const [, mode, name] = /^CHMOD (\d+) (.*)$/.exec(arg) ?? [];
        if (!mode) return say("504 What?");
        fs.chmodSync(real(name), parseInt(mode, 8));
        say("200 OK");
      },
      RNFR: (arg) => {
        from = real(arg);
        if (how.stuck?.test(arg)) return say("550 Permission denied");
        say(fs.existsSync(from) ? "350 Go on" : "550 No such file");
      },
      RNTO: (arg) => {
        const to = real(arg);
        if (how.keep && fs.existsSync(to)) return say("550 File exists");
        fs.renameSync(from, to);
        say("250 OK");
      },
      MKD: (arg) => {
        if (fs.existsSync(real(arg))) return say("257 Created");
        fs.mkdirSync(real(arg));
        say(`257 "${arg}" created`);
      },
      DELE: (arg) => {
        const full = real(arg);
        if (!fs.lstatSync(full, { throwIfNoEntry: false })) return say("550 No such file");
        fs.unlinkSync(full);
        say("250 OK");
      },
      RMD: (arg) => {
        if (fs.readdirSync(real(arg)).length) return say("550 Not empty");
        fs.rmdirSync(real(arg));
        say("250 OK");
      },
      QUIT: () => {
        say("221 Bye");
        socket.end();
      },
    };

    const listen = (make) => {
      const server = net.createServer({ pauseOnConnect: true }).listen(0, "127.0.0.1", () => say(make(server.address().port)));
      passive = new Promise((resolve) => {
        server.once("connection", (one) => {
          server.close();
          sockets.add(one);
          one.on("error", () => {});
          resolve(one);
        });
      });
    };

    const attach = (next) => {
      socket = next;
      let idle;
      const wake = () => {
        clearTimeout(idle);
        if (how.idle) idle = setTimeout(() => socket.destroy(), how.idle);
      };
      socket.on("error", () => {});
      socket.on("close", () => clearTimeout(idle));
      socket.on("data", async (chunk) => {
        wake();
        rest = Buffer.concat([rest, chunk]);
        for (let to = rest.indexOf(10); to >= 0; to = rest.indexOf(10)) {
          const said = decoder.decode(rest.subarray(0, to)).replace(/\r$/, "");
          rest = rest.subarray(to + 1);
          const [, verb, arg] = /^(\S+) ?(.*)$/.exec(said) ?? [];
          if (!verb) continue;
          seen.push(verb === "PASS" ? "PASS" : said);
          const work = does[verb.toUpperCase()];
          const then = how.on?.(said);
          mute = then === "lost";
          if (then && !mute && then !== "cut") {
            say(then);
            continue;
          }
          if (then !== "cut") await (work ? work(arg) : say("500 What?"));
          if (then) return socket.destroy();
        }
      });
      wake();
    };
    raw.on("error", () => {});
    if (how.tls === "implicit") secured = true;
    attach(how.tls === "implicit" ? wrap(raw) : raw);
    if (how.hello) socket.write(how.hello);
    else say("220-----\r\n220-(Test FTP 1.0)\r\n220 Ready");
  };

  const server = net.createServer((socket) => {
    sockets.add(socket);
    client(socket);
  });
  await new Promise((resolve) => server.listen(how.port ?? 0, "127.0.0.1", resolve));
  return {
    port: server.address().port,
    /** 收到的命令，密码不记 */
    seen,
    /** 都断开，还接着听 */
    drop: () => sockets.forEach((one) => one.destroy()),
    close() {
      server.close();
      sockets.forEach((one) => one.destroy());
    },
  };
}

if (require.main === module) {
  serve(JSON.parse(process.argv[2])).then(({ port }) => console.log(port));
}

module.exports = { serve };
