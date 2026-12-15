// 整个网页的状态：登录着没有、连着没有、这台主机的会话列表、现在看哪一页。
// 列表的分组和状态由核心算（WebAssembly，见 crates/fr-web），这里只管把推来的事件交给它、通知界面重画。
import { computed, signal } from "@preact/signals";
import init, { Host, set_lang } from "./core/fr_web";
import wasmUrl from "./core/fr_web_bg.wasm?url";
import { whoami, type Guest, type Me } from "./api";
import { Conn, Disconnected } from "./conn";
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

/** 主机有没有这项能力（握手时报的）。 */
export function can(capability: string): boolean {
  return hello?.capabilities.includes(capability) ?? false;
}

/** 核心里的这台主机；还没连上过是 null。 */
export function core(): Host | null {
  return host;
}

/** 调一个方法；没连着是 reject。 */
export function call<T = unknown>(method: string, params: object = {}): Promise<T> {
  const live = connection();
  if (!live) return Promise.reject(new Disconnected());
  return live.call<T>(method, params);
}

/** 核心说要调的一个方法（`{method, params}`）。 */
export interface Call {
  method: string;
  params: object;
}

/** 列表里的一个会话（`TermInfo` 里界面用得到的）。 */
export interface TermInfo {
  id: string;
  key: string;
  cwd: string;
  name: string;
  no_sleep?: boolean;
}

export function sessionInfo(id: string): TermInfo | null {
  const text = host?.session(id);
  return text ? (JSON.parse(text) as TermInfo) : null;
}

/** 会话的「⋯」里有什么。 */
export interface SessionActions {
  ai: boolean;
  no_sleep: boolean;
  dir: string;
  name: string;
}

export function sessionActions(id: string): SessionActions | null {
  const text = host?.session_actions(id, can("term_sleep"));
  return text ? (JSON.parse(text) as SessionActions) : null;
}

/** 主机现在所有会话的名字（开新会话排序号用）。 */
export async function listedKeys(): Promise<string> {
  const list = await call<{ items: { key: string }[] }>("session.list");
  return JSON.stringify(list.items.map((info) => info.key));
}

/** 开一个会话（核心给的 `chat.open` 或 `term.open`），返回它的编号。终端拿到编号就放下流，界面另外接上。 */
export function open(what: Call): Promise<string> {
  const live = connection();
  if (!live) return Promise.reject(new Disconnected());
  if (what.method !== "term.open") {
    return live.call<{ id: string }>(what.method, what.params).then((opened) => opened.id);
  }
  return new Promise((resolve, reject) => {
    let got = false;
    const stream = live.stream(what.method, what.params, (head) => {
      const term = (head.result as { term?: string } | undefined)?.term;
      if (term && !got) {
        got = true;
        stream.cancel();
        resolve(term);
      }
    });
    stream.done.then(
      () => !got && reject(new Error("no session")),
      (err: Error) => !got && reject(err),
    );
  });
}

/** 列表里出现这个会话再往下走（标题、图标照列表里的），最多等 5 秒。 */
export async function listed(id: string): Promise<void> {
  const until = Date.now() + 5000;
  while (Date.now() < until && !host?.session(id)) {
    await new Promise((done) => window.setTimeout(done, 100));
  }
}

/** 终端开多大：照上次终端页的大小，没开过的按窗口估。 */
export function termSize(): { cols: number; rows: number } {
  const saved = (localStorage.getItem("kuai.term.view") ?? "").split("x").map(Number);
  if (saved.length === 2 && saved[0] > 0 && saved[1] > 0) return { cols: saved[0], rows: saved[1] };
  return {
    cols: Math.max(80, Math.floor((window.innerWidth - 330) / 8.4)),
    rows: Math.max(24, Math.floor((window.innerHeight - 130) / 17)),
  };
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
  return groupOf(id)?.sessions.find((row) => row.id === id);
}

/** 这个会话在哪一组（仓库、目录、临时会话）。 */
export function groupOf(id: string): SessionGroup | undefined {
  return groups.value.find((group) => group.sessions.some((row) => row.id === id));
}

export interface ArchivedRow {
  id: string;
  chat: boolean;
  tool: Tool;
  title: string;
  ended: number;
  reason: string;
  term: string;
  cwd: string;
  resume: boolean;
}

export interface ArchiveGroup {
  key: string;
  kind: SessionGroup["kind"];
  name: string;
  rows: ArchivedRow[];
}

/** 归档，按仓库分组。 */
export const archives = computed<ArchiveGroup[]>(() => {
  void tick.value;
  void lang.value;
  return host ? (JSON.parse(host.archive_groups()) as ArchiveGroup[]) : [];
});

export function archiveOf(id: string): ArchivedRow | undefined {
  for (const group of archives.value) {
    const row = group.rows.find((row) => row.id === id);
    if (row) return row;
  }
  return undefined;
}

export type RunState =
  | "running"
  | "asking"
  | "done"
  | "ended"
  | "unknown"
  | "detached"
  | "skipped"
  | "failed"
  | "proxy";

export interface RunView {
  id: string;
  at: string;
  state: RunState;
  label: string;
  attention: boolean;
  took: string;
  last: string;
  term: string | null;
  screen: boolean;
  answer: boolean;
  can_continue: boolean;
  no_continue: string;
  chat: string | null;
}

export interface TaskView {
  id: string;
  name: string;
  prompt: string;
  enabled: boolean;
  schedule: string;
  place: string;
  program: string;
  tool: Tool;
  next: string;
  attention: number;
  runs: RunView[];
}

/** 定时任务。 */
export const tasks = computed<TaskView[]>(() => {
  void tick.value;
  void lang.value;
  return host ? (JSON.parse(host.tasks()) as TaskView[]) : [];
});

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
  | { page: "new"; dir?: string }
  | { page: "tasks"; task?: string; run?: string }
  | { page: "archive"; id?: string }
  | { page: "settings" };

function parse(address: string): Route {
  const [path, query = ""] = address.split("?");
  const parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  switch (parts[0]) {
    case "s":
      return parts[1] ? { page: "session", id: parts[1] } : { page: "home" };
    case "new":
      return { page: "new", dir: new URLSearchParams(query).get("dir") ?? undefined };
    case "tasks":
      return { page: "tasks", task: parts[1], run: parts[2] };
    case "archive":
      return { page: "archive", id: parts[1] };
    case "settings":
      return { page: "settings" };
    default:
      return { page: "home" };
  }
}

export const route = signal<Route>(parse(location.pathname + location.search));

window.addEventListener("popstate", () => (route.value = parse(location.pathname + location.search)));

/** 换一页。每一页有自己的网址，后退前进用浏览器的。 */
export function go(path: string, replace = false): void {
  if (path !== location.pathname + location.search) {
    if (replace) history.replaceState(null, "", path);
    else history.pushState(null, "", path);
  }
  route.value = parse(path);
}
