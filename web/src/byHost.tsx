// 设置里按主机列的几处（同电脑版 fr-app/src/by_host.rs）：记忆的项目、各程序自有的技能、自行配置的 MCP。上面一排主机，
// 「全部」一台一组，选一台只看它；只有一台时没有这一排。各台的内容另开一条连接直接问那台，读好了留着，换一台看不用重读；记忆
// 各台都有一份，别的主机的也问看着的这台，那台没连着照样看得到。
import { signal, type Signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect } from "preact/hooks";
import type { Conn } from "./conn";
import { Disconnected } from "./conn";
import { t } from "./i18n";
import { PickChip } from "./lay";
import { Btn, List, Nothing, Section } from "./prefs";
import { account, core, generation, loginMachine, quietOn, via } from "./state";
import { hostsBoard, useSync } from "./sync";
import { reason } from "./ui";

/** 一台主机上的一份：读、改都问那台。 */
export interface Desk {
  /** 主机回的那一份（原样的 JSON）；没读到过是空的 */
  readonly raw: string;
  call<T = unknown>(method: string, params?: object): Promise<T>;
  /** 换上主机回的 */
  take(got: unknown): void;
  load(): Promise<void>;
  /** 到那台的连接，断开时没有；登录要认住同一条 */
  link?(): Conn | null;
  can?(cap: string): boolean;
}

export interface Host {
  id: string;
  name: string;
  me: boolean;
  chain: string;
  live: boolean;
  /** 看不了时写什么 */
  note: string;
  /** 连不上，能再连一次 */
  down: boolean;
  desk: Desk | null;
}

/** 一台上的几行。 */
export interface Part {
  /** 一共几个（几个画成一行的照实数） */
  count: number;
  rows: ComponentChildren[];
  /** 这台标题右边的 */
  side?: ComponentChildren;
}

/** 选着哪台，空着是全部。几页共用，换页还在。 */
const pick = signal("");
/** 到别的主机的一条连接，几页共用。 */
class Peer {
  private conn: Conn | null = null;
  private caps: string[] = [];
  private gone = false;
  private timer = 0;
  private lists = new Map<string, Signal<string>>();
  readonly state = signal<"opening" | "live" | "down">("opening");

  constructor(private chain: string) {
    void this.open();
  }

  async open(): Promise<void> {
    this.state.value = "opening";
    try {
      const { conn, hello } = await quietOn(this.chain);
      if (this.gone) return conn.close();
      conn.onClose = () => {
        this.conn = null;
        this.state.value = "down";
      };
      this.conn = conn;
      this.caps = hello.capabilities;
      this.state.value = "live";
      // 那台上存的变了（会话里记了一条、别处改了设置）都推过来：头一份是现在的，之后的重读
      let heard = false;
      conn.stream("events.subscribe", { topics: ["state"] }, () => {
        if (heard) this.again();
        heard = true;
      }).done.catch(() => undefined);
    } catch {
      this.state.value = "down";
    }
  }

  /** 读过的几份再读；一下来好几个只读一次。 */
  private again(): void {
    clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.lists.forEach((_, method) => void this.desk(method).load()), 200);
  }

  can(cap: string): boolean {
    return this.caps.includes(cap);
  }

  close(): void {
    this.gone = true;
    this.conn?.close();
  }

  /** 读 `method` 的那一份。 */
  desk(method: string): Desk {
    const list = this.lists.get(method) ?? signal("");
    this.lists.set(method, list);
    const call: Desk["call"] = (name, params) => this.conn?.call(name, params ?? {}) ?? Promise.reject(new Disconnected());
    const take = (got: unknown) => void (list.value = JSON.stringify(got));
    return {
      get raw() {
        return list.value;
      },
      call,
      take,
      link: () => (this.state.value === "live" ? this.conn : null),
      can: (cap) => this.can(cap),
      load: () => call(method).then(take, (err) => console.warn(`${method}: ${reason(err)}`)),
    };
  }
}

const peers = new Map<string, Peer>();
/** 正开着几页、连的是哪一次 */
let users = 0;
let round = -1;
/** 没有页用了，多久以后断开（毫秒） */
const LINGER = 30_000;

function shut(): void {
  for (const peer of peers.values()) peer.close();
  peers.clear();
}

/** 共用设置的各台，看着的这台在前；还没读到、只有一台时是空的。`mine` 是这台的那一份，别的主机的用 `method` 读，要有能力 `cap`。
 *  `told` 是看着的这台答得了别的主机的：给机器标识，回那台的那一份、现在连不连得上。 */
export function useHosts(method: string, cap: string, mine: Desk, told?: (machine: string) => { desk: Desk; live: boolean }): Host[] {
  useSync();
  const now = generation.value;
  if (round !== now) {
    // 换了一台主机看、重连过：连接从头来
    shut();
    round = now;
  }
  const board = hostsBoard();
  const login = account.value.phase === "in" ? account.value.me.host : "";
  const hosts = (board?.shared ? board.hosts : []).map((line): Host => {
    const one = { id: line.machine || line.server, name: line.name, me: line.me };
    if (line.me) return { ...one, chain: via, live: true, note: "", down: false, desk: mine };
    // 名单里登录的那台，直接回到它，不绕一圈
    const home = loginMachine() ? line.machine === loginMachine() : line.name === login;
    const chain = via && home ? "" : via ? `${via}>${line.server}` : line.server;
    if (told) {
      const { desk, live } = line.machine ? told(line.machine) : { desk: null, live: false };
      return { ...one, chain, live, note: live ? "" : t("未连接"), down: false, desk };
    }
    let peer = peers.get(chain);
    if (!peer) peers.set(chain, (peer = new Peer(chain)));
    const state = peer.state.value;
    const old = state === "live" && !peer.can(cap);
    const note = { opening: t("正在连接…"), live: old ? t("需要更新 Kuai") : "", down: t("未连接") }[state];
    return { ...one, chain, live: note === "", note, down: state === "down", desk: note ? null : peer.desk(method) };
  });
  const read = hosts.filter((host) => !host.me && host.desk).map((host) => host.id);
  const turn = core()?.sync_turn() ?? 0;
  // 连上了、换了一份设置：再读
  useEffect(() => {
    for (const host of hosts) if (!host.me) void host.desk?.load();
  }, [method, read.join(), turn]);
  useEffect(() => {
    users++;
    return () => {
      users--;
      window.setTimeout(() => users === 0 && shut(), LINGER);
    };
  }, []);
  return hosts;
}

/** `part` 画一台上的（`null` 是看着的这台、没有别的主机时），还没读到的回 null；`rest` 是「全部」时列在末尾的一组。
 *  `stays`：哪台都没有时也画，写 `none`。 */
export function ByHost(props: {
  hosts: Host[];
  title: string;
  note?: string;
  none: string;
  stays?: boolean;
  top?: ComponentChildren;
  rest?: { title: string; part: Part } | false;
  part: (host: Host | null) => Part | null;
}) {
  const { hosts, rest } = props;
  const many = hosts.length > 1;
  const parts = many ? hosts.map((host) => ({ host, part: props.part(host) })) : [{ host: null, part: props.part(null) }];
  if (!props.stays && !rest && parts.every(({ part }) => !part?.count)) return null;
  const one = many ? parts.find(({ host }) => host?.id === pick.value) : undefined;
  const all = many && !one;
  const shown = one ? [one] : parts.filter(({ part }) => !all || part?.count);
  const total = shown.reduce((sum, { part }) => sum + (part?.count ?? 0), all && rest ? rest.part.count : 0);
  const chip = (id: string, name: string, host?: Host, count?: number) => (
    <PickChip key={id} text={name} count={count || undefined} on={id ? one?.host?.id === id : !one} faint={host && !host.live} tip={host?.note} onClick={() => (pick.value = id)} />
  );
  return (
    <Section title={props.title} count={total || undefined} note={props.note} side={all ? undefined : shown[0]?.part?.side}>
      {many && (
        <div class="byh" role="group" aria-label={t("主机")}>
          {chip("", t("全部"))}
          {parts.map(({ host, part }) => chip(host!.id, host!.name, host!, part?.count))}
        </div>
      )}
      {props.top}
      {shown.map(({ host, part }) => (
        <div key={host?.id ?? ""} class={all ? "byh-one" : undefined}>
          {all && <Head text={host!.name} note={host!.note} side={part?.side} />}
          <List>{part?.rows.length ? part.rows : <Absent host={host} read={part !== null} none={props.none} />}</List>
        </div>
      ))}
      {all && rest && (
        <div class="byh-one">
          <Head text={rest.title} />
          <List>{rest.part.rows}</List>
        </div>
      )}
      {shown.length === 0 && !(all && rest) && (
        <List>
          <Nothing>{props.none}</Nothing>
        </List>
      )}
    </Section>
  );
}

const Head = (props: { text: string; note?: string; side?: ComponentChildren }) => (
  <div class="byh-head">
    <b>{props.text}</b>
    {props.note && <small>{props.note}</small>}
    <i />
    {props.side}
  </div>
);

/** 没有的写没有，看不了的写原因，连不上的能再连。 */
function Absent(props: { host: Host | null; read: boolean; none: string }) {
  const { host } = props;
  const text = host?.note || (props.read ? props.none : t("正在读取…"));
  return (
    <div class="byh-none">
      <Nothing>{text}</Nothing>
      {host?.down && <Btn onClick={() => void peers.get(host.chain)?.open()}>{t("重新连接")}</Btn>}
    </div>
  );
}
