// `tailscale status --json` → 主机。
"use strict";

/** 连不了 SSH 的系统 */
const PHONES = new Set(["iOS", "android", "tvOS"]);
/** 借给别人当出口的节点，不是自己的主机 */
const EXITS = "tag:mullvad-exit-node";

/** 自己这台不列；把主机共享给别人以后，对方的电脑也在里面（`ShareeNode`），不列。`values`：`address` 是 `ip` 或 `name`；`tag` 只要带这个标签的。 */
function hosts(status, { address = "ip", tag = "" } = {}) {
  const wanted = tag.trim() && (tag.startsWith("tag:") ? tag.trim() : `tag:${tag.trim()}`);
  return Object.values(status.Peer ?? {})
    .filter((peer) => !PHONES.has(peer.OS) && !peer.Tags?.includes(EXITS) && !peer.ShareeNode)
    .filter((peer) => !wanted || peer.Tags?.includes(wanted))
    .map((peer) => {
      const dns = (peer.DNSName ?? "").replace(/\.$/, "");
      const ips = peer.TailscaleIPs ?? [];
      const ip = ips.find((one) => one.includes(".")) ?? ips[0] ?? "";
      return {
        id: peer.ID,
        // HostName 有的是 localhost，管理页面上看到的是 DNS 名的第一段
        name: dns.split(".")[0] || peer.HostName,
        address: (address === "name" && dns) || ip,
        note: [peer.OS, dns].filter(Boolean).join(" · "),
        state: peer.Online ? "on" : "off",
      };
    })
    .filter((host) => host.id && host.address)
    .sort((a, b) => (a.name < b.name ? -1 : 1));
}

module.exports = { hosts };
