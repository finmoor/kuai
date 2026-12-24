"use strict";

const assert = require("node:assert");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { test } = require("node:test");

const { stand } = require("../../sdk/stand.js");
const { codes } = require("./kuai.js");
const { Ftp } = require("./ftp.js");
const { facts, listed, stamped } = require("./list.js");
const { Names, encoder } = require("./text.js");
const { serve } = require("./test-server.js");

/** 起一个放着几样东西的服务器，连上去；`how` 见 test-server.js，`to` 是改了哪些要填的。 */
async function given(t, how = {}, to = {}, ask = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-ftp-"));
  const root = path.join(dir, "root");
  fs.mkdirSync(path.join(root, "www", "静态 文件"), { recursive: true });
  fs.writeFileSync(path.join(root, "www", "a.txt"), "hello");
  const server = await serve({ root, ...how });
  const trusted = [];
  const ftp = new Ftp(
    { host: "127.0.0.1", port: server.port, tls: "auto", user: "ops", password: "secret", encoding: "auto", ...to },
    {
      password: async (wrong) => {
        if (wrong) throw Object.assign(new Error("不对"), { code: codes.LOGIN });
        return to.password ?? "secret";
      },
      trust: async (cert) => trusted.push(cert),
      ...ask,
    },
  );
  t.after(async () => {
    await ftp.close();
    server.close();
    fs.rmSync(dir, { recursive: true, force: true });
  });
  const run = (work, signal) => ftp.run(signal, work);
  const real = (name) => path.join(root, name);
  return { ftp, run, server, real, trusted, local: path.join(dir, "local") };
}

const names = (entries) => entries.map((one) => (one.dir ? `${one.name}/` : one.name)).sort();

test("MLSD 的一行", () => {
  assert.deepEqual(facts("type=file;size=3;modify=20240131120001.5;UNIX.mode=0644; a b.txt"), {
    name: "a b.txt", dir: false, link: false, size: 3, mtime: Date.UTC(2024, 0, 31, 12, 0, 1), mode: 0o644,
  });
  assert.equal(facts("Type=dir;Perm=el; x; y").name, "x; y");
  assert.equal(facts("type=cdir;modify=20240131120000; ."), null);
  assert.equal(facts("type=OS.unix=slink:/srv;size=4; now").link, true);
  assert.equal(stamped(Date.UTC(2024, 0, 31, 12, 0, 1)), "20240131120001");
});

test("LIST 的一行：各家的样子", () => {
  const now = Date.UTC(2026, 1, 10);
  const one = (line) => {
    const { name, dir, link, size, mtime, mode } = listed(line, now);
    return [name, dir ? "d" : link ? "l" : "-", size, new Date(mtime).toISOString().slice(0, 16), mode.toString(8)];
  };
  assert.deepEqual(one("-rw-r--r--    1 1000     1000         1204 Jan 31 12:05 read me.md"), ["read me.md", "-", 1204, "2026-01-31T12:05", "644"]);
  // 不写年份、还没到的日子是去年的
  assert.deepEqual(one("drwxr-sr-x   12 ftp      ftp          4096 Dec 24 08:00 pub"), ["pub", "d", 4096, "2025-12-24T08:00", "2755"]);
  assert.deepEqual(one("lrwxrwxrwx 1 root root 7 Mar  3  2023 now -> v1.2/x"), ["now", "l", 7, "2023-03-03T00:00", "777"]);
  // 没有属组的、带 ACL 记号的、日在月前面的、ISO 的
  assert.deepEqual(one("-rwxr-x--T+  1 ops  88 31 Jan 2024 a"), ["a", "-", 88, "2024-01-31T00:00", "1750"]);
  assert.deepEqual(one("-rw-r----- 1 domain users 9 2024-01-31 12:05 b"), ["b", "-", 9, "2024-01-31T12:05", "640"]);
  assert.deepEqual(one("-rw-r--r-- 1 ops ops 9 1月 31 12:05 c"), ["c", "-", 9, "2026-01-31T12:05", "644"]);
  assert.deepEqual(one("01-31-24  12:05AM       <DIR>          Program Files"), ["Program Files", "d", 0, "2024-01-31T00:05", "0"]);
  assert.deepEqual(one("01-31-2024  03:05PM            1,204 c.txt"), ["c.txt", "-", 1204, "2024-01-31T15:05", "0"]);
  assert.equal(listed("total 12"), null);
});

test("文件名的编码：自动认出 GBK，之后发出去也用它", () => {
  let learned;
  const names = new Names("auto", (name) => (learned = name));
  assert.equal(names.decode(Buffer.from("说明.txt")), "说明.txt");
  assert.equal(names.decode(encoder("gbk")("说明.txt")), "说明.txt");
  assert.equal(learned, "gbk");
  assert.deepEqual(names.encode("说明"), encoder("gbk")("说明"));
});

for (const [name, how] of [["MLSD", {}], ["LIST", { mlsd: false, epsv: false }], ["Windows 的 LIST", { mlsd: false, dos: true }], ["GBK", { mlsd: false, utf8: false, encoding: "gbk" }]]) {
  test(`列出、建、改名、删：${name}`, async (t) => {
    const { ftp, run, real } = await given(t, how);
    await run(async () => {
      assert.equal(await ftp.home(), "/");
      assert.deepEqual(names(await ftp.list("/www")), ["a.txt", "静态 文件/"]);
      assert.deepEqual(names(await ftp.list("/www/静态 文件")), []);
      const found = await ftp.stat("/www/a.txt");
      assert.deepEqual([found.name, found.dir, found.size], ["a.txt", false, 5]);
      assert.ok(Math.abs(found.mtime - fs.statSync(real("www/a.txt")).mtimeMs) < 60000);
      assert.equal((await ftp.stat("/www/静态 文件")).dir, true);
      assert.equal(await ftp.stat("/www/none"), null);
      assert.equal(await ftp.stat("/none/none"), null);
      await ftp.mkdir("/www/新 目录");
      await assert.rejects(ftp.mkdir("/www/新 目录"), { code: codes.EXISTS });
      await ftp.rename("/www/a.txt", "/www/新 目录/b.txt", false);
      await assert.rejects(ftp.rename("/www/静态 文件", "/www/新 目录", false), { code: codes.EXISTS });
      await assert.rejects(ftp.list("/none"), { code: codes.MISSING });
      let gone = 0;
      await ftp.remove("/www", () => (gone += 1));
      assert.equal(gone, 4);
      assert.deepEqual(await ftp.list("/"), []);
      await assert.rejects(ftp.remove("/www", () => {}), { code: codes.MISSING });
    });
  });
}

test("取和放：内容、修改时间、权限；换掉原来的", async (t) => {
  const { ftp, run, real, local } = await given(t, { keep: true });
  const bytes = crypto.randomBytes(700000);
  fs.writeFileSync(local, bytes);
  const told = [];
  await run(async () => {
    const how = { replace: false, mtime: Date.UTC(2024, 0, 31), mode: 0o600 };
    await ftp.put("/www/b.bin", local, how, (done) => told.push(done));
    assert.equal(told.at(-1), bytes.length);
    assert.deepEqual(fs.readFileSync(real("www/b.bin")), bytes);
    assert.equal(fs.statSync(real("www/b.bin")).mtimeMs, how.mtime);
    if (process.platform !== "win32") assert.equal(fs.statSync(real("www/b.bin")).mode & 0o777, 0o600);
    await assert.rejects(ftp.put("/www/b.bin", local, how, () => {}), { code: codes.EXISTS });
    fs.writeFileSync(local, "");
    await ftp.put("/www/b.bin", local, { ...how, replace: true }, () => {});
    assert.equal(fs.statSync(real("www/b.bin")).size, 0);
    fs.writeFileSync(real("www/c.bin"), bytes);
    await ftp.get("/www/c.bin", local, 1 << 30);
    assert.deepEqual(fs.readFileSync(local), bytes);
    // 到了上限就停，连接还能接着用
    await ftp.get("/www/c.bin", local, 1000);
    assert.equal(fs.statSync(local).size, 1000);
    assert.equal((await ftp.stat("/www/c.bin")).size, bytes.length);
  });
  assert.deepEqual(fs.readdirSync(real("www")).sort(), ["a.txt", "b.bin", "c.bin", "静态 文件"]);
});

/** 目录里的文件和内容 */
const held = (dir) => Object.fromEntries(fs.readdirSync(dir, { withFileTypes: true }).filter((one) => one.isFile()).map((one) => [one.name, fs.readFileSync(path.join(dir, one.name), "utf8")]));

test("旁边不许新建的直接写；没开成的从头来，不接在旧内容后面", async (t) => {
  let once = "425 Can't open data connection";
  const on = (said) => {
    if (said !== "STOR /www/a.txt") return;
    const now = once;
    once = "";
    return now;
  };
  const { ftp, run, real, local } = await given(t, { fixed: true, on });
  fs.writeFileSync(real("www/a.txt"), "O".repeat(1000));
  fs.writeFileSync(local, "N".repeat(5000));
  await run(() => ftp.put("/www/a.txt", local, { replace: true }, () => {}));
  assert.equal(once, "");
  assert.deepEqual(held(real("www")), { "a.txt": "N".repeat(5000) });
});

test("换掉原来的：换不上的，原来的放回去；放不回去的说明在哪", async (t) => {
  for (const [stuck, left] of [
    [/kuaipart$/, { "a.txt": "hello" }],
    [/./, { "a.txt": "hello" }],
  ]) {
    const { ftp, run, real, local } = await given(t, { keep: true, stuck });
    fs.writeFileSync(local, "new");
    await assert.rejects(run(() => ftp.put("/www/a.txt", local, { replace: true }, () => {})), { code: codes.DENIED });
    assert.deepEqual(held(real("www")), left);
  }
  const { ftp, run, real, local } = await given(t, { keep: true, on: (said) => (/^RNTO \/www\/a.txt$/.test(said) ? "550 Busy" : undefined) });
  fs.writeFileSync(local, "new");
  const err = await run(() => ftp.put("/www/a.txt", local, { replace: true }, () => {})).catch((err) => err);
  const now = held(real("www"));
  const [old, fresh] = ["hello", "new"].map((text) => Object.keys(now).find((name) => now[name] === text));
  assert.equal(err.message, `替换失败：原文件已改名为「${old}」，新内容在「${fresh}」`);
  assert.equal(Object.keys(now).length, 2);
});

test("换掉原来的：停在哪一步都有一份在，断了的重连接着换好", async (t) => {
  const steps = ["RNFR part", "RNTO", "RNFR", "RNTO old", "RNFR part", "RNTO", "DELE old"];
  for (const way of ["cut", "lost", "stop"]) {
    for (let step = 0; step < steps.length; step += 1) {
      const stop = new AbortController();
      const seen = [];
      let hit = false;
      const on = (said) => {
        const brief = said.replace(/^(\S+) \/www\/a\.txt(?:\.\w+\.kuai(part|old))?$/, (_, verb, kind) => (kind ? `${verb} ${kind}` : verb));
        if (hit || !/^(RNFR|RNTO|DELE)/.test(brief)) return;
        seen.push(brief);
        if (seen.length <= step) return;
        hit = true;
        if (way === "stop") return void stop.abort();
        return way;
      };
      const { ftp, run, real, local } = await given(t, { keep: true, on });
      fs.writeFileSync(local, "new");
      const putting = run(() => ftp.put("/www/a.txt", local, { replace: true }, () => {}), stop.signal);
      const name = `${way} ${step}`;
      if (way !== "stop") await putting;
      // 已经换好、只差删掉旧的：不算没成
      else if (step === 6) await putting.catch(() => {});
      else await assert.rejects(putting, name);
      // 收拾完才算
      await run(() => ftp.list("/"));
      assert.deepEqual(seen, steps.slice(0, step + 1), name);
      const now = held(real("www"));
      assert.deepEqual(Object.keys(now), ["a.txt"], name);
      if (way !== "stop") assert.equal(now["a.txt"], "new", name);
    }
  }
});

test("自动认编码：欢迎词是 GBK 的，不当成文件名也是", async (t) => {
  const learned = [];
  const hello = encoder("gbk")("220 欢迎使用\r\n");
  const { ftp, run } = await given(t, { hello }, {}, { learned: (name) => learned.push(name) });
  assert.deepEqual(names(await run(() => ftp.list("/www"))), ["a.txt", "静态 文件/"]);
  assert.deepEqual(learned, []);
  assert.equal(ftp.hello, "欢迎使用");
});

for (const way of ["取", "放"]) {
  test(`${way}到一半断了：重连接着传`, async (t) => {
    const { ftp, run, real, local, server } = await given(t, { cut: 300000 });
    const bytes = crypto.randomBytes(900000);
    fs.writeFileSync(way === "取" ? real("big.bin") : local, bytes);
    await run(() => (way === "取" ? ftp.get("/big.bin", local, 1 << 30) : ftp.put("/big.bin", local, {}, () => {})));
    assert.deepEqual(fs.readFileSync(way === "取" ? local : real("big.bin")), bytes);
    assert.ok(server.seen.some((said) => (way === "取" ? /^REST [1-9]/ : /^APPE /).test(said)));
  });
}

test("闲着被断开：下一件事自己重连", async (t) => {
  const { ftp, run, server } = await given(t);
  await run(() => ftp.list("/"));
  server.drop();
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal((await run(() => ftp.list("/"))).length, 1);
  // 断了还没看见的：说第一句时才知道
  await run(async () => {
    server.drop();
  });
  assert.equal((await run(() => ftp.list("/"))).length, 1);
});

test("叫停：停下，没传完的不留，之后还能用", async (t) => {
  const { ftp, run, real, local } = await given(t, { slow: 30 });
  fs.writeFileSync(local, crypto.randomBytes(4 << 20));
  const stop = new AbortController();
  const putting = run(() => ftp.put("/big.bin", local, {}, () => stop.abort()), stop.signal);
  await assert.rejects(putting);
  assert.deepEqual(names(await run(() => ftp.list("/"))), ["www/"]);
  assert.deepEqual(fs.readdirSync(real("")), ["www"]);
  await assert.rejects(run(() => ftp.list("/"), stop.signal));
});

for (const way of ["explicit", "implicit"]) {
  test(`TLS：${way}，数据连接接着控制连接的会话`, async (t) => {
    const { ftp, run, real, local, trusted, server } = await given(t, { tls: way, strict: true }, { tls: way === "implicit" ? way : "auto" });
    const bytes = crypto.randomBytes(500000);
    fs.writeFileSync(local, bytes);
    await run(async () => {
      assert.deepEqual(names(await ftp.list("/www")), ["a.txt", "静态 文件/"]);
      await ftp.put("/b.bin", local, {}, () => {});
      assert.deepEqual(fs.readFileSync(real("b.bin")), bytes);
      await ftp.get("/b.bin", local, 1 << 30);
      assert.deepEqual(fs.readFileSync(local), bytes);
    });
    assert.equal(trusted.length, 1);
    assert.equal(trusted[0].name, "ftp.test");
    assert.match(trusted[0].fingerprint, /^([0-9A-F]{2}:){31}[0-9A-F]{2}$/);
    assert.ok(server.seen.includes("PROT P"));
  });
}

test("登录不上、要求 TLS 却没有、没人听", async (t) => {
  const { server } = await given(t);
  const to = { host: "127.0.0.1", port: server.port, tls: "auto", user: "ops", encoding: "auto" };
  let asked = 0;
  const ask = {
    password: async (wrong) => {
      asked += 1;
      if (asked === 3) return "secret";
      assert.equal(wrong, asked > 1);
      return "bad";
    },
  };
  // 问到对的为止
  const again = new Ftp(to, ask);
  assert.equal(await again.run(null, () => again.home()), "/");
  await again.close();
  const plain = new Ftp({ ...to, tls: "explicit" }, { password: async () => "secret" });
  await assert.rejects(plain.run(null, () => plain.home()), /不支持 TLS/);
  server.close();
  const none = new Ftp(to, { password: async () => "secret" });
  await assert.rejects(none.run(null, () => none.home()), { code: "ECONNREFUSED" });
});

test("照协议走一遍：试连接、密码不对时问一次、列目录、下载、关了以后", async (t) => {
  const { server, local } = await given(t);
  const data = fs.mkdtempSync(path.join(os.tmpdir(), "kuai-ftp-data-"));
  const asked = [];
  const answers = {
    "host.ask": (params) => {
      asked.push(params);
      return { values: { password: "secret" } };
    },
  };
  const one = stand([path.join(__dirname, "main.js")], { env: { KUAI_PLUGIN_DATA: data }, answers });
  t.after(async () => {
    await one.end();
    fs.rmSync(data, { recursive: true, force: true });
  });
  await one.hello();
  const values = { host: "127.0.0.1", port: server.port, user: "ops", password: "bad", tls: "auto", encoding: "auto" };
  // 没人在场：不问，说密码不对
  const alone = await one.call("connect.test", { connect: "ftp", values, by: { lang: "zh-CN" } });
  assert.deepEqual([alone.error.code, alone.error.data.en], [codes.LOGIN, "Incorrect username or password"]);
  // 说是什么软件：不带回答的代码、两头的装饰
  const tested = await one.call("connect.test", { connect: "ftp", values: { ...values, password: "secret" }, by: { lang: "zh-CN" } });
  assert.match(tested.result?.message ?? JSON.stringify(tested.error), /^Test FTP 1\.0( · |$)/);
  const by = { lang: "zh-CN", ask: "a1" };
  const { files } = (await one.call("connect.open", { key: "c1", connect: "ftp", view: "files", values, by })).result;
  assert.equal(files.root, "/");
  assert.deepEqual(asked.map(({ ask, errors }) => [ask, errors]), [["a1", { password: "用户名或密码不正确" }]]);
  const { entries } = (await one.call("files.list", { key: "c1", path: "/www", by })).result;
  assert.deepEqual(names(entries), ["a.txt", "静态 文件/"]);
  assert.equal((await one.call("files.get", { key: "c1", path: "/www/a.txt", to: local, limit: 100, by })).error, undefined);
  assert.equal(fs.readFileSync(local, "utf8"), "hello");
  assert.equal((await one.call("files.stat", { key: "c1", path: "/none", by })).error.code, codes.MISSING);
  one.send({ method: "connect.close", params: { key: "c1" } });
  assert.equal((await one.call("files.list", { key: "c1", path: "/", by })).error.code, codes.STALE);
});

test("删目录不跟着链接走", { skip: process.platform === "win32" && "建符号链接要权限" }, async (t) => {
  for (const mlsd of [true, false]) {
    const { ftp, run, real } = await given(t, { mlsd });
    fs.mkdirSync(real("keep"));
    fs.writeFileSync(real("keep/x"), "x");
    fs.symlinkSync(real("keep"), real("www/link"));
    fs.symlinkSync(real("keep"), real("top"));
    await run(async () => {
      assert.ok(names(await ftp.list("/www")).includes("link/"));
      await ftp.remove("/www", () => {});
      await ftp.remove("/top", () => {});
    });
    assert.deepEqual(fs.readdirSync(real("")), ["keep"]);
    assert.deepEqual(fs.readdirSync(real("keep")), ["x"]);
  }
});
