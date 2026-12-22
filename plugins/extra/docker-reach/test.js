// node --test plugins/extra/docker-reach/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { containers, inspected, options, prefix } = require("./docker.js");

test("怎么进去", () => {
  assert.deepEqual(prefix("docker", { container: "web" }), ["docker", "exec", "-i", "web"]);
  assert.deepEqual(prefix("podman", { container: "web", user: "app", context: "far" }), [
    "podman", "--context", "far", "exec", "-i", "--user", "app", "web",
  ]);
});

test("容器的样子", () => {
  const said = (one) => inspected(JSON.stringify([one]));
  assert.deepEqual(said({ State: { Status: "running" }, Platform: "linux" }), { status: "running", os: "linux" });
  assert.deepEqual(said({ State: { Status: "Exited" } }), { status: "exited", os: "linux" });
  assert.equal(said({ State: {}, Platform: "windows" }).os, "windows");
});

test("列出来的写成主机", () => {
  const lines = [
    { Names: "web/db,shop-db-1", Image: "postgres:17", State: "exited" },
    { Names: ["app"], Image: "app", State: "running" },
  ];
  const text = `${lines.map((line) => JSON.stringify(line)).join("\n")}\n`;
  assert.deepEqual(containers(text, { command: "podman", stopped: true }), [
    { id: "app", name: "app", note: "app", state: "on", reach: { id: "docker", values: { container: "app", command: "podman" } } },
    {
      id: "shop-db-1",
      name: "shop-db-1",
      note: "postgres:17",
      state: "off",
      reach: { id: "docker", values: { container: "shop-db-1", command: "podman" } },
    },
  ]);
  assert.deepEqual(containers(""), []);
  assert.deepEqual(options(text, "SHOP"), [{ value: "shop-db-1", detail: "postgres:17" }]);
  assert.equal(options(text).length, 2);
});
