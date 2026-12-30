// 添加手机的逻辑（同电脑版 fr-app/src/phones.rs）：手机只登录这台主机，名单里的其他主机经它连接。手机连它的
// 地址、跳板机记在浏览器里（各台分开；电脑版记在设置里）。这台主机的网卡、`ssh -G` 网页看不到，请它的常驻进程
// 看（`pair.addresses`）。跳板机是名单里的主机（装着常驻进程，配对那一套它自己做，经登录的这台另开连接）或
// 远程页的主机（不装常驻进程，这台登录上去改它的 `authorized_keys`）。
import { pair_address } from "./core/fr_web";
import { t, tf } from "./i18n";
import { wire, type Via } from "./sshWire";
import { allServers, call, can, core, keyed, via } from "./state";
import { reason } from "./ui";

export interface Address {
  host: string;
  port: number;
  shown: string;
  with_port: string;
}

/** 读填的 `地址[:端口]`；读不懂是 null。 */
export function parseAddress(text: string): Address | null {
  return JSON.parse(pair_address(text)) as Address | null;
}

/** `host`、`port` 拼成地址（IPv6 加方括号）。 */
export function addressOf(host: string, port: number): Address {
  const bracketed = host.includes(":") ? `[${host}]` : host;
  return { host, port, shown: port === 22 ? host : `${bracketed}:${port}`, with_port: `${bracketed}:${port}` };
}

export interface Spot {
  host: string;
  port: number;
  name: string;
  open: boolean;
  private: boolean;
}
interface Resolved {
  host: string;
  port: number;
  private: boolean;
}
interface AddressesReply {
  local: Spot[];
  resolved: (Resolved | null)[];
  checked?: Resolved;
  open: boolean;
  /** 这台主机的 SSH 服务的主机密钥 */
  key?: string;
}

export interface Ticket {
  id: string;
  user: string;
  host_keys: string[];
  elevate?: unknown;
}

export interface PairState {
  id: string;
  batch: string;
  phase: "waiting" | "asked" | "allowed" | "done" | "denied" | "expired" | "failed";
  name?: string;
  key?: string;
  code?: string;
  reason?: string;
  expires: number;
}

export interface Phone {
  name: string;
  key: string;
  jump: boolean;
}

/** 临时密钥多久有效（秒，同 `fr_core::pair::TTL`） */
export const TTL = 600;

// ---------- 存在浏览器里的 ----------

/** 跳板机：`ssh` 是这台主机远程页的主机；没有是名单里的主机 `server`。`address` 是手机连它用的，空的同它的地址。 */
export interface JumpSetting {
  server: string;
  ssh?: string;
  address: string;
}

const ADDRESS = "kuai.phone.address";
const JUMP = "kuai.phone.jump";

/** 手机连这台主机的地址（`主机:端口`）；空的是自动选择。 */
export function savedAddress(): string {
  return localStorage.getItem(keyed(ADDRESS)) ?? "";
}

export function saveAddress(address: string): void {
  if (address) localStorage.setItem(keyed(ADDRESS), address);
  else localStorage.removeItem(keyed(ADDRESS));
}

export function savedJump(): JumpSetting | null {
  try {
    return JSON.parse(localStorage.getItem(keyed(JUMP)) ?? "null") as JumpSetting | null;
  } catch {
    return null;
  }
}

export function saveJump(jump: JumpSetting | null): void {
  if (jump) localStorage.setItem(keyed(JUMP), JSON.stringify(jump));
  else localStorage.removeItem(keyed(JUMP));
}

export function sameJump(a: JumpSetting | null, b: JumpSetting | null): boolean {
  return Boolean(a && b && a.server === b.server && (a.ssh ?? "") === (b.ssh ?? ""));
}

// ---------- 跳板机 ----------

interface StoreHost {
  id: string;
  name: string;
  destination: string;
  /** 用插件的连接方式连的（Telnet、FTP…） */
  connect?: object;
}

/** 这台主机「远程」页的主机。 */
function sshHosts(): StoreHost[] {
  return (JSON.parse(core()?.store() ?? "{}") as { hosts?: StoreHost[] }).hosts ?? [];
}

/** 一台候选的跳板机：远程页的主机在前，名单里的主机在后（同电脑版的 `jump_choices`）。 */
export interface JumpChoice {
  jump: JumpSetting;
  name: string;
  destination: string;
  /** 「SSH 主机」「主机」 */
  kind: string;
}

export function jumpChoices(): JumpChoice[] {
  const choices: JumpChoice[] = [];
  if (can("ssh_pair")) {
    // 用插件连的（Telnet、FTP、VNC）不是 SSH 主机，当不了
    for (const host of sshHosts().filter((one) => !one.connect)) {
      choices.push({ jump: { server: "", ssh: host.id, address: "" }, name: host.name, destination: host.destination, kind: t("SSH 主机|类型") });
    }
  }
  // 手机只会用 SSH 连：用插件接入的不能当跳板机
  for (const server of allServers.value.filter((one) => !one.reach)) {
    choices.push({
      jump: { server: server.id, address: "" },
      name: server.name || server.destination,
      destination: server.destination,
      kind: t("主机"),
    });
  }
  return choices;
}

/** 跳板机：请谁做（`via`：远程页的主机由这台做，名单里的主机由它自己做）。 */
export interface Jumper {
  name: string;
  destination: string;
  via: Via;
  ssh?: string;
}

/** 设好的跳板机；删掉了的是 null。 */
export function jumperOf(jump: JumpSetting | null): Jumper | null {
  if (!jump) return null;
  if (jump.ssh) {
    const host = sshHosts().find((one) => one.id === jump.ssh);
    return host ? { name: host.name, destination: host.destination, via: null, ssh: host.id } : null;
  }
  const server = allServers.value.find((one) => one.id === jump.server);
  if (!server) return null;
  return { name: server.name || server.destination, destination: server.destination, via: via ? `${via}>${server.id}` : server.id };
}

async function on<T>(jumper: Jumper, method: string, params: object): Promise<T> {
  return (await wire(jumper.via)).call<T>(method, params);
}

/** 网页办不了要以管理员身份代写的（Windows 主机，`pair.wait` 等 UAC）。 */
export function adminOnly(): Error {
  return new Error(t("此主机须以管理员身份写入公钥，请在该主机上的 Kuai 中操作。"));
}

export const jumpCall = {
  check: (jumper: Jumper) =>
    jumper.ssh ? on<{ problem?: string; user: string }>(jumper, "ssh.pair.check", { host: jumper.ssh }) : on<{ problem?: string; user: string }>(jumper, "pair.check", {}),
  /** 经它试连这台的 `address`。`own` 是这台的主机密钥：连到的是另一台电脑（跳板机那边也有用这个内网地址的）不算连上。 */
  probe: async (jumper: Jumper, address: string, own?: string): Promise<void> => {
    let probed: { key?: string };
    try {
      probed = await (jumper.ssh ? on<{ key?: string }>(jumper, "ssh.pair.probe", { host: jumper.ssh, address }) : on<{ key?: string }>(jumper, "pair.probe", { address }));
    } catch (err) {
      // SSH 主机给的原因里已经写了「跳板机无法连接 …」
      if (jumper.ssh) throw err;
      throw new Error(tf("跳板机无法连接 {address}：{err}", { address, err: reason(err) }));
    }
    if (own && probed.key && probed.key !== own) throw new Error(tf("跳板机上的 {address} 是另一台电脑", { address }));
  },
  start: async (jumper: Jumper, start: object): Promise<Ticket> => {
    if (jumper.ssh) return on<Ticket>(jumper, "ssh.pair.start", { host: jumper.ssh, start });
    return startPair(await wire(jumper.via), start);
  },
  cancel: (jumper: Jumper, id: string) =>
    jumper.ssh ? on(jumper, "ssh.pair.cancel", { host: jumper.ssh, id }) : on(jumper, "pair.cancel", { id }),
  phones: (jumper: Jumper) =>
    jumper.ssh ? on<Phone[]>(jumper, "ssh.phone.list", { host: jumper.ssh }) : on<Phone[]>(jumper, "phone.list", {}),
  remove: async (jumper: Jumper, key: string): Promise<void> => {
    if (jumper.ssh) {
      await on(jumper, "ssh.phone.remove", { host: jumper.ssh, key });
      return;
    }
    const removed = await on<{ elevate?: unknown }>(jumper, "phone.remove", { key });
    if (removed.elevate) throw adminOnly();
  },
};

/** 在 `conn` 那台登记临时密钥（`pair.start`）。要以管理员身份代写的网页办不了：作废、报错。 */
export async function startPair(conn: { call<T>(method: string, params: object): Promise<T> }, start: object): Promise<Ticket> {
  const ticket = await conn.call<Ticket>("pair.start", start);
  if (ticket.elevate) {
    await conn.call("pair.cancel", { id: ticket.id }).catch(() => undefined);
    throw adminOnly();
  }
  return ticket;
}

/** 这台主机上的手机；要以管理员身份代写的移除网页办不了。 */
export async function removeHere(key: string): Promise<void> {
  const removed = await call<{ elevate?: unknown }>("phone.remove", { key });
  if (removed.elevate) throw adminOnly();
}

/** 跳板机候选的地址（这台主机的常驻进程解析，`~/.ssh/config` 里的别名也认）和是不是内网的。 */
export async function resolveAll(destinations: string[]): Promise<(Resolved | null)[]> {
  if (destinations.length === 0) return [];
  const reply = await call<AddressesReply>("pair.addresses", { resolve: destinations });
  return reply.resolved;
}

/** 检查跳板机：能登录、能写 `authorized_keys`。回账户或原因。 */
export async function checkJump(jumper: Jumper): Promise<{ ok: true; user: string } | { ok: false; why: string }> {
  try {
    const check = await jumpCall.check(jumper);
    return check.problem ? { ok: false, why: check.problem } : { ok: true, user: check.user };
  } catch (err) {
    return { ok: false, why: reason(err) };
  }
}

// ---------- 检查这台主机 ----------

/** 这台主机（手机登录的那台）检查得怎样（同电脑版的 `LocalCheck`）。 */
export interface HomeCheck {
  /** 手机连它用的地址 */
  address: Address | null;
  user: string;
  /** 地址是内网的 */
  private: boolean;
  state: "running" | "ok" | "bad";
  why: string;
  /** 经跳板机试连过、连上了 */
  viaJump: boolean;
  /** 毛病出在地址上：可以改地址 */
  addressTrouble: boolean;
}

export const RUNNING: HomeCheck = { address: null, user: "", private: false, state: "running", why: "", viaJump: false, addressTrouble: false };

/** 在 `candidates` 里挑：设了跳板机的经它一起试连，用先连上的；没设的用第一个（出网那块网卡的）。 */
async function pickLocal(candidates: Spot[], jump: Jumper | null, own?: string): Promise<{ spot: Spot | null; reached?: { ok: true } | { ok: false; why: string } }> {
  if (!jump || candidates.length === 0) return { spot: candidates[0] ?? null };
  const tries = candidates.map((spot, index) =>
    jumpCall.probe(jump, addressOf(spot.host, spot.port).with_port, own).then(() => index),
  );
  try {
    const index = await Promise.any(tries);
    return { spot: candidates[index], reached: { ok: true } };
  } catch {
    const tried = candidates.map((spot) => addressOf(spot.host, spot.port).with_port).join(t("、"));
    return { spot: candidates[0], reached: { ok: false, why: tf("跳板机无法连接此主机（{addresses}）", { addresses: tried }) } };
  }
}

/**
 * 检查这台主机：常驻进程能写 `authorized_keys`；手机连它的地址是填的，没填的在它 sshd 在听的地址里挑（经跳板机
 * 试连）；内网地址经跳板机（`jump`，检查过能用的）试连。
 */
export async function checkHome(jump: Jumper | null): Promise<HomeCheck> {
  let user = "";
  let problem: string | undefined;
  try {
    const check = await call<{ problem?: string; user: string }>("pair.check", {});
    user = check.user;
    problem = check.problem;
  } catch (err) {
    problem = reason(err);
  }
  const fine = !problem;
  const configured = savedAddress();
  let address: Address | null = null;
  let isPrivate = false;
  let reached: { ok: true } | { ok: false; why: string } | undefined;
  let silent = false;
  let own: string | undefined;
  // 填的地址以外还能用的
  let spare: Spot[] = [];
  try {
    if (configured) {
      const reply = await call<AddressesReply>("pair.addresses", { check: configured, local: Boolean(jump) });
      own = reply.key;
      spare = reply.local.filter((spot) => spot.open && addressOf(spot.host, spot.port).with_port !== configured);
      if (reply.checked) {
        address = addressOf(reply.checked.host, reply.checked.port);
        isPrivate = reply.checked.private;
        // 填的内网地址：自己连一下（公网的也许是端口转发，从里面连不一定通）
        silent = fine && isPrivate && !reply.open;
      }
    } else {
      const reply = await call<AddressesReply>("pair.addresses", { local: true });
      own = reply.key;
      const open = reply.local.filter((spot) => spot.open);
      if (open.length === 0) {
        const first = reply.local[0];
        if (first) {
          address = addressOf(first.host, first.port);
          isPrivate = first.private;
        }
        silent = fine;
      } else {
        const picked = await pickLocal(fine ? open : [], fine ? jump : null, own);
        const spot = picked.spot ?? open[0];
        address = addressOf(spot.host, spot.port);
        isPrivate = spot.private;
        reached = picked.reached;
      }
    }
  } catch (err) {
    problem ??= reason(err);
  }
  const done = (state: "ok" | "bad", why = "", viaJump = false, addressTrouble = false): HomeCheck => ({
    address,
    user,
    private: isPrivate,
    state,
    why,
    viaJump,
    addressTrouble,
  });
  if (problem) return done("bad", problem);
  if (!address) return done("bad", t("无法确定此主机的局域网地址"), false, true);
  if (silent) return done("bad", tf("无法连接此主机的 SSH 服务（{address}）", { address: address.with_port }), false, Boolean(configured));
  if (isPrivate && jump) {
    if (reached) return reached.ok ? done("ok", "", true) : done("bad", reached.why, false, true);
    // 连不上的各自要等到超时，不能一个接一个；有连得上的写在原因里，照着改就行
    const others = pickLocal(spare, jump, own);
    try {
      await jumpCall.probe(jump, address.with_port, own);
      return done("ok", "", true);
    } catch (err) {
      const { spot, reached: found } = await others;
      const why = spot && found?.ok ? tf("跳板机无法连接 {address}，可连接 {other}", { address: address.with_port, other: addressOf(spot.host, spot.port).with_port }) : reason(err);
      return done("bad", why, false, true);
    }
  }
  return done("ok");
}

/** 通过了的那行字：「SSH 服务正常 · gateway 可连接」。 */
export function passedText(check: HomeCheck, jump: string | null): string {
  const parts = [t("SSH 服务正常")];
  if (check.viaJump && jump) parts.push(tf("{name} 可连接", { name: jump }));
  return parts.join(" · ");
}

/** `账户@地址:端口` */
export function accountText(check: HomeCheck): string {
  if (!check.address) return "";
  return check.user ? `${check.user}@${check.address.with_port}` : check.address.with_port;
}
