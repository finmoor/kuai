// node --test plugins/extra/docker-shell/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { hosts, inspected, options, shell } = require("./docker.js");

test("打开 shell 的命令", () => {
  const auto = shell("docker", { container: "web" });
  assert.deepEqual(auto.slice(0, 7), ["docker", "exec", "-it", "--env", "TERM=xterm-256color", "web", "sh"]);
  assert.deepEqual(shell("podman", { container: "web", user: "app", dir: "/srv", shell: "zsh -l", context: "far" }), [
    "podman", "--context", "far", "exec", "-it", "--user", "app", "--workdir", "/srv", "--env", "TERM=xterm-256color", "web", "zsh", "-l",
  ]);
  assert.deepEqual(shell("docker", { container: "win" }, "windows"), ["docker", "exec", "-it", "win", "cmd"]);
});

test("容器的样子", () => {
  const said = (one) => inspected(JSON.stringify([one]));
  assert.deepEqual(said({ State: { Status: "running" }, Platform: "linux", Config: { Image: "nginx" } }), {
    status: "running",
    os: "linux",
    image: "nginx",
  });
  assert.equal(said({ State: {}, Platform: "windows" }).os, "windows");
});

test("列出来的写成主机、选项", () => {
  const lines = [
    { Names: "web/db,shop-db-1", Image: "postgres:17" },
    { Names: ["app"], Image: "app" },
  ];
  const text = `${lines.map((line) => JSON.stringify(line)).join("\n")}\n`;
  assert.deepEqual(hosts(text, { command: "podman", label: "x" }), [
    { id: "app", name: "app", note: "app", state: "on", connect: { id: "docker", values: { container: "app", command: "podman" } } },
    {
      id: "shop-db-1",
      name: "shop-db-1",
      note: "postgres:17",
      state: "on",
      connect: { id: "docker", values: { container: "shop-db-1", command: "podman" } },
    },
  ]);
  assert.deepEqual(hosts(""), []);
  assert.deepEqual(options(text, "SHOP"), [{ value: "shop-db-1", detail: "postgres:17" }]);
});
