// SSH 页文件栏的文件在哪台：网页看着的这台（主连接），或名单里的另一台电脑（经登录的这台另开一条连接，
// 同标题栏的换主机）。左栏选了另一台电脑时用到，同电脑版 fr-ssh/src/ssh/transfer.rs 的 Site。
import type { Conn } from "./conn";
import { tf, t } from "./i18n";
import * as S from "./sshState";
import { connection, openOn, otherHosts } from "./state";

/** 哪台的 kuaid 管着：null 是网页看着的这台；别的是经登录的这台连的那台（`a>b` 是再经 a，空的是登录的这台） */
export type Via = string | null;

/** 那台存的主机表里用得到的（谁传、怎么写「经 X」） */
interface PeerStore {
  hosts?: { id: string; route?: string; group?: string; connect?: object }[];
  groups?: { id: string; parent?: string; route?: string }[];
  servers?: { name?: string; destination?: string; machine?: string }[];
}

interface Peer {
  conn: Conn;
  store: PeerStore;
}

const peers = new Map<string, Promise<Peer>>();

function peer(chain: string): Promise<Peer> {
  const got = peers.get(chain);
  if (got) return got;
  const opening = (async () => {
    const { conn } = await openOn(chain);
    conn.onClose = () => {
      if (peers.get(chain) === opening) peers.delete(chain);
    };
    const store = await conn.call<PeerStore>("state.get", {}).catch(() => ({}));
    return { conn, store };
  })();
  opening.catch(() => {
    if (peers.get(chain) === opening) peers.delete(chain);
  });
  peers.set(chain, opening);
  return opening;
}

/** `via` 那台的连接。 */
export async function wire(via: Via): Promise<Conn> {
  if (via === null) {
    const live = connection();
    if (!live) throw new Error(t("主机未连接"));
    return live;
  }
  return (await peer(via)).conn;
}

export async function ask<T = unknown>(via: Via, method: string, params: object): Promise<T> {
  return (await wire(via)).call<T>(method, params);
}

/** 关掉另开的连接（文件栏都关了）。 */
export function closePeers(): void {
  for (const got of peers.values()) void got.then((one) => one.conn.close(), () => undefined);
  peers.clear();
}

/** 电脑 `via` 叫什么。 */
export function peerName(via: string): string {
  return otherHosts().find((one) => one.chain === via)?.name ?? via.split(">").pop() ?? via;
}

/** 这一处叫什么：SSH 主机、另一台电脑，或这台。 */
export function siteName(via: Via, host: string | null): string {
  if (host) return S.hostName(host);
  return via === null ? S.origin() : peerName(via);
}

/**
 * 电脑 `via` 自己的文件和主机 `host` 之间能不能交给它传（它的主机表里有这台；关了同步的没有，插件连的要那台也
 * 装着插件，不交给它）。能的回队列里写的（它固定经另一台连的是「经 X」，别的是直连，空的）；不能的回 null。
 */
export async function peerRuns(via: string, host: string): Promise<string | null> {
  const { store } = await peer(via);
  const one = store.hosts?.find((item) => item.id === host);
  if (!one || one.connect) return null;
  // 主机没填的沿用分组的，再往上找
  let route = one.route;
  let group = one.group;
  const seen = new Set<string>();
  while (!route && group && !seen.has(group)) {
    seen.add(group);
    const found = store.groups?.find((item) => item.id === group);
    route = found?.route;
    group = found?.parent;
  }
  if (!route || route === "auto" || route === "direct") return "";
  const server = store.servers?.find((item) => item.machine === route);
  return tf("经 {m}", { m: server?.name || server?.destination || route });
}

/** 请求里的位置：SSH 主机的带上它。 */
export function place(host: string | null, path: string): { host?: string; path: string } {
  return host ? { host, path } : { path };
}
