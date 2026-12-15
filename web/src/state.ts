// 整个网页的状态：登录着没有、连着没有、这台主机的会话列表、现在看哪一页。
// 列表的分组和状态由核心算（WebAssembly，见 crates/fr-web），这里只管把推来的事件交给它、通知界面重画。
import { computed, signal } from "@preact/signals";
import init, { Host, set_lang } from "./core/fr_web";
import wasmUrl from "./core/fr_web_bg.wasm?url";
import { whoami, type Guest, type Me } from "./api";
import { Conn } from "./conn";
import { lang } from "./i18n";

// ---------- 核心给的数据 ----------

export type Tool = { kind: "program"; id: string } | { kind: "agent" | "command" | "shell" };

export type RowState =
  | "running"
  | "waiting"
  | "failed"
  | "unread"
  | "quiet"
  | "idle"
  | "asleep"
  | "waking"
  | "exited"
  | "unknown";

export interface SessionRow {
  id: string;
  chat: boolean;
  tool: Tool;
  title: string;
  state: RowState;
  status: string;
}

export interface SessionGroup {
  key: string;
  kind: "repo" | "dir" | "scratch";
  name: string;
  workspace: string;
  sessions: SessionRow[];
}

/** 握手的结果里界面用得到的。 */
export interface Hello {
  version: string;
  build: string;
  os: string;
  home: string;
  machine: string;
  root: boolean;
  capabilities: string[];
}

// ---------- 登录 ----------

export type Account = { phase: "loading" } | { phase: "guest"; guest: Guest } | { phase: "in"; me: Me };

export const account = signal<Account>({ phase: "loading" });

// ---------- 连接 ----------

export type Link =
  /** 正在连（头一次） */
  | { phase: "connecting" }
  | { phase: "live" }
  /** 断了，在重连：第几次 */
  | { phase: "lost"; attempt: number };

export const link = signal<Link>({ phase: "connecting" });
/** 主机数据每变一次加一：读它的地方跟着重算。 */
export const tick = signal(0);
/** 每连上一次加一：终端、对话据此重新接上。 */
export const generation = signal(0);
/** 页面打开以后 kuaid 换了版本：该刷新了。 */
export const updated = signal<string | null>(null);

let conn: Conn | null = null;
let host: Host | null = null;
let hello: Hello | null = null;
let retry: number | undefined;

export function connection(): Conn | null {
  return conn?.open ? conn : null;
}

export function handshake(): Hello | null {
  return hello;
}

const SEEN = "kuai.seen";

function bump(): void {
  tick.value += 1;
  const seen = host?.seen();
  if (seen) localStorage.setItem(SEEN, seen);
}

/** 按仓库分好组的会话。 */
export const groups = computed<SessionGroup[]>(() => {
  void tick.value;
  void lang.value;
  return host ? (JSON.parse(host.groups()) as SessionGroup[]) : [];
});

/** 要人处理的、有新回复的各有几个。 */
export const counts = computed<{ needs: number; unread: number }>(() => {
  void tick.value;
  const [needs, unread] = host ? Array.from(host.counts()) : [0, 0];
  return { needs, unread };
});

/** 这个会话在列表里的那一行。 */
export function rowOf(id: string): SessionRow | undefined {
  for (const group of groups.value) {
    const row = group.sessions.find((row) => row.id === id);
    if (row) return row;
  }
  return undefined;
}

/** 在这个浏览器里看了这个会话。 */
export function see(id: string): void {
  host?.see(id);
  bump();
}

async function connect(attempt: number): Promise<void> {
  window.clearTimeout(retry);
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  let next: Conn;
  try {
    next = await Conn.open(`${scheme}://${location.host}/ws`);
  } catch {
    // 接不上：是被退出了登录，还是网关没开、隧道断了
    const who = await whoami();
    if (who && "guest" in who) {
      account.value = { phase: "guest", guest: who.guest };
      return;
    }
    return lost(attempt);
  }
  try {
    const shook = await next.call<Hello>("hello", {
      api: 1,
      client: `kuai-web/${__VERSION__}`,
      lang: lang.value,
    });
    if (hello && (hello.version !== shook.version || hello.build !== shook.build)) {
      updated.value = shook.version;
    }
    hello = shook;
    host = new Host(localStorage.getItem(SEEN) ?? undefined, shook.os, shook.machine, shook.root);
    conn = next;
    const topics = ["state", "sessions", "archives", "tasks"];
    const feed = next.stream("events.subscribe", { topics }, (head) => {
      try {
        host?.event(JSON.stringify(head.result));
        bump();
      } catch (err) {
        console.error("events", err);
      }
    });
    feed.done.catch(() => undefined);
    next.onClose = () => {
      host?.set_online(false);
      bump();
      lost(1);
    };
    link.value = { phase: "live" };
    generation.value += 1;
  } catch {
    next.close();
    lost(attempt);
  }
}

function lost(attempt: number): void {
  link.value = { phase: "lost", attempt };
  // 1、2、4、8 秒，之后每 15 秒一次
  const delay = Math.min(1000 * 2 ** (attempt - 1), 15000);
  retry = window.setTimeout(() => void connect(attempt + 1), delay);
}

/** 马上再连一次（横幅上的「立即重试」）。 */
export function reconnect(): void {
  const attempt = link.value.phase === "lost" ? link.value.attempt : 1;
  void connect(attempt);
}

/** 启动：装好核心，看登录着没有，登录着就连。 */
export async function start(): Promise<void> {
  await init({ module_or_path: wasmUrl });
  set_lang(lang.value);
  lang.subscribe((next) => set_lang(next));
  // 状态里的「6 分钟前」会变：隔半分钟重算一次
  window.setInterval(() => (tick.value += 1), 30000);
  await enter();
}

/** 登录以后（或者刚打开）：问一声，登录着就连上。 */
export async function enter(): Promise<void> {
  const who = await whoami();
  if (!who) {
    // 连网关都连不上：当成断了，接着试
    account.value = { phase: "loading" };
    retry = window.setTimeout(() => void enter(), 2000);
    return;
  }
  if ("guest" in who) {
    account.value = { phase: "guest", guest: who.guest };
    return;
  }
  account.value = { phase: "in", me: who.me };
  void connect(1);
}

// ---------- 现在看哪一页 ----------

export type Route =
  | { page: "home" }
  | { page: "session"; id: string }
  | { page: "new" }
  | { page: "tasks" }
  | { page: "archive" }
  | { page: "settings" };

function parse(path: string): Route {
  const parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  switch (parts[0]) {
    case "s":
      return parts[1] ? { page: "session", id: parts[1] } : { page: "home" };
    case "new":
      return { page: "new" };
    case "tasks":
      return { page: "tasks" };
    case "archive":
      return { page: "archive" };
    case "settings":
      return { page: "settings" };
    default:
      return { page: "home" };
  }
}

export const route = signal<Route>(parse(location.pathname));

window.addEventListener("popstate", () => (route.value = parse(location.pathname)));

/** 换一页。每一页有自己的网址，后退前进用浏览器的。 */
export function go(path: string, replace = false): void {
  if (path !== location.pathname) {
    if (replace) history.replaceState(null, "", path);
    else history.pushState(null, "", path);
  }
  route.value = parse(path);
}
