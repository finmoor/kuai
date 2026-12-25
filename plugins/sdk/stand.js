// 测试插件用：起一个插件，站在 kuaid 那一头和它说话。不用拷进插件。
// Copyright (c) 2026 Finn，MIT 许可（SPDX-License-Identifier: MIT），全文在 Kuai 仓库的 plugins/sdk/LICENSE。
"use strict";

const childProcess = require("node:child_process");
const { after } = require("node:test");

const HELLO = { protocol: 4, kuaid: "0.0.0", os: { win32: "windows", darwin: "macos" }[process.platform] ?? "linux" };

/** 等它发来一条，最多等多久（毫秒）。 */
const WAIT = 60_000;

/** 还开着的。哪一条测试没过时来不及叫它退出，留着的话测试一直不结束。 */
const open = new Set();
after(() => open.forEach((child) => child.kill()));

/**
 * 起 `node …args`。`env` 是另加的环境变量；`answers` 是它问 kuaid 时怎么答：方法名 → 函数，收 `params`，回
 * `result`，抛错就是回错误。没写在 `answers` 里的自己用 `next` 等、用 `send` 答。
 */
function stand(args, { env = {}, answers = {} } = {}) {
  const child = childProcess.spawn(process.execPath, args, { env: { ...process.env, ...env }, stdio: ["pipe", "pipe", "pipe"] });
  const got = [];
  const waiters = [];
  let rest = "";
  let errors = "";
  const write = (bytes) => child.stdin.write(bytes);
  const send = (message) => write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  child.stdin.on("error", () => {});
  child.stderr.setEncoding("utf8").on("data", (text) => (errors += text));
  child.stdout.setEncoding("utf8").on("data", (text) => {
    const lines = (rest + text).split("\n");
    rest = lines.pop();
    for (const line of lines) {
      const message = JSON.parse(line);
      const answer = message.id !== undefined && Object.hasOwn(answers, message.method ?? "") && answers[message.method];
      if (answer) {
        try {
          send({ id: message.id, result: answer(message.params) ?? {} });
        } catch (err) {
          send({ id: message.id, error: { code: err.code ?? -32000, message: err.message } });
        }
        continue;
      }
      const at = waiters.findIndex((one) => one.wants(message));
      if (at >= 0) waiters.splice(at, 1)[0].resolve(message);
      else got.push(message);
    }
  });
  /** 等到它发来的、`wants` 认的那一条；太久没等到的报错，连同它写在日志里的。 */
  const next = (wants) =>
    new Promise((resolve, reject) => {
      const at = got.findIndex(wants);
      if (at >= 0) return resolve(got.splice(at, 1)[0]);
      const one = { wants, resolve: (message) => (clearTimeout(late), resolve(message)) };
      const late = setTimeout(() => {
        waiters.splice(waiters.indexOf(one), 1);
        reject(new Error(`等了 ${WAIT / 1000} 秒没等到。日志：\n${errors}`));
      }, WAIT).unref();
      waiters.push(one);
    });
  open.add(child);
  const closed = new Promise((resolve) => child.on("close", (code) => (open.delete(child), resolve(code))));
  let id = 0;
  const call = (method, params) => {
    const mine = ++id;
    send({ id: mine, method, params });
    return next((message) => message.id === mine && !message.method);
  };
  return {
    child,
    write,
    send,
    next,
    call,
    closed,
    /** 收到了、还没等过的 `method`。 */
    left: (method) => got.filter((message) => message.method === method),
    /** 它写在日志里的。 */
    errors: () => errors,
    /** 握手，`settings` 是设置里填的。 */
    hello: (settings) => call("initialize", { ...HELLO, ...(settings ? { settings } : {}) }),
    /** 叫它退出，回退出码。 */
    end() {
      child.stdin.end();
      return closed;
    },
  };
}

module.exports = { HELLO, stand };
