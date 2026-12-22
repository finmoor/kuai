// node --test plugins/extra/tailscale-hosts/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { hosts } = require("./hosts.js");

const peer = (id, rest) => ({ [`nodekey:${id}`]: { ID: id, HostName: id, OS: "linux", Online: true, ...rest } });
const status = {
  BackendState: "Running",
  Peer: {
    ...peer("nWeb", { HostName: "localhost", DNSName: "web.tail1234.ts.net.", TailscaleIPs: ["fd7a:115c:a1e0::8", "100.64.0.8"], Tags: ["tag:server"] }),
    ...peer("nBox", { TailscaleIPs: ["fd7a:115c:a1e0::9"], OS: "windows", Online: false }),
    ...peer("nPhone", { TailscaleIPs: ["100.64.0.10"], OS: "iOS" }),
    ...peer("nExit", { TailscaleIPs: ["100.64.0.11"], Tags: ["tag:mullvad-exit-node"] }),
    ...peer("nNew", { TailscaleIPs: null }),
    ...peer("nFriend", { TailscaleIPs: ["100.64.0.12"], ShareeNode: true }),
  },
};

test("手机、别人的出口、别人的电脑、没有地址的不列；先用 IPv4", () => {
  assert.deepEqual(hosts(status), [
    { id: "nBox", name: "nBox", address: "fd7a:115c:a1e0::9", note: "windows", state: "off" },
    { id: "nWeb", name: "web", address: "100.64.0.8", note: "linux · web.tail1234.ts.net", state: "on" },
  ]);
  assert.deepEqual(hosts({}), []);
});

test("地址用名字、只要一个标签的", () => {
  for (const tag of ["tag:server", " server "]) {
    assert.deepEqual(
      hosts(status, { address: "name", tag }).map((host) => host.address),
      ["web.tail1234.ts.net"],
    );
  }
});
