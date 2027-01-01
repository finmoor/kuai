// 整个网页的状态：登录着没有、连着没有、这台主机的会话列表、现在看哪一页。
// 列表的分组和状态由核心算（WebAssembly，见 crates/fr-web），这里只管把推来的事件交给它、通知界面重画。
import { computed, effect, signal } from "@preact/signals";
import init, { Host, ask_view, host_programs, plugins_turn, set_lang } from "./core/fr_web";
import wasmUrl from "./core/fr_web_bg.wasm?url";
import { whoami, type Guest, type Me } from "./api";
import { Conn, Disconnected, relang, type Ask, type AskForm } from "./conn";
import { lang, t, tf, tk } from "./i18n";
import { leaving } from "./leave";
import type { RunnerMark } from "./Runner";
import type { KindMark } from "./taskParts";
import { confirm, input } from "./ui";
import { applyZone, hostClock, turned, wallNow } from "./zone";

// ---------- 看的是哪台主机 ----------

/**
 * 登录的这台主机名单里的另一台（经它连）：地址以 `/h/<主机>` 开头，`<主机>` 是名单里的 id，再往后一台
 * 写 `sa>sb`。空的是登录的这台自己。换主机是换地址整页重开，一个标签页一台主机。
 */
export const via: string = decodeURIComponent(/^\/h\/([^/]+)/.exec(location.pathname)?.[1] ?? "");
export const base = via ? `/h/${encodeURIComponent(via)}` : "";

/** 换到另一台（空的是登录的这台）；`name` 记下来给标题栏写，`at`：到那台的哪一页。有会丢的先问。 */
export async function switchHost(chain: string, name: string, at?: string): Promise<void> {
  if (!(await leaving(tf("切换到 {name}？", { name }), t("切换")))) return;
  if (chain) sessionStorage.setItem(`kuai.host:${chain}`, name);
  if (at) return location.assign(`${chain ? `/h/${encodeURIComponent(chain)}` : ""}${at}`);
  // 同电脑版：回到那台上次看的页面；在管理此主机里换的留在同一个分栏
  const now = route.value;
  const page = now.page === "manage" ? `/manage/${now.section ?? ""}` : (localStorage.getItem(chain ? `kuai.lastpage:${chain}` : "kuai.lastpage") ?? "/");
  location.assign(`${chain ? `/h/${encodeURIComponent(chain)}` : ""}${page.startsWith("/") ? page : "/"}`);
}

const viaCalled = signal(sessionStorage.getItem(`kuai.host:${via}`) ?? "");

/** 经它连的那台叫什么：换过去时记下的，读到名单照名单里的（见 [`learnName`]）；都没有的写 id。 */
export function viaName(): string {
  return viaCalled.value || (via.split(">").pop() ?? "");
}

/** 从它上一台的名单 `store` 里记下经它连的那台现在的名字。 */
export function learnName(store: unknown): void {
  const { servers = [], found = [] } = store as { servers?: Server[]; found?: { servers?: Server[] }[] };
  const id = via.split(">").pop();
  const listed = [...servers, ...found.flatMap((one) => one.servers ?? [])].find((one) => one.id === id);
  const name = listed?.name || listed?.destination;
  if (!name) return;
  sessionStorage.setItem(`kuai.host:${via}`, name);
  viaCalled.value = name;
}

/** 存在浏览器里的东西各台分开记。 */
export function keyed(name: string): string {
  return via ? `${name}:${via}` : name;
}

/** 名单里的一台主机。 */
export interface Server {
  id: string;
  name: string;
  destination: string;
  disabled?: boolean;
  /** 它是哪台电脑（[`Hello.machine`]）；连上过才知道 */
  machine?: string;
  /** 它的主机编号，头一个是现在用的；连上过才知道 */
  codes?: string[];
  /** 跳板机：名单里另一台的 id */
  jump?: string;
  /** 用插件接入的（不经 SSH） */
  reach?: { plugin: string; id: string };
}

/** 提问是替哪台问的：`target` 是要连的那台的 id，`names` 是名单里各台的名字（另开的连接用，见 [`openOn`]）。 */
interface AskWho {
  target: string;
  names: Map<string, string>;
}

/** 插件做到一半要人填的，一个个来（PluginAsks.tsx 画）。 */
export interface PluginAsk {
  conn: Conn;
  /** 提问的编号 */
  id: number;
  /** 引起它的请求；不知道的是 0 */
  request: number;
  form: AskForm;
}
export const pluginAsks = signal<PluginAsk[]>([]);

/** 这条连接上的提问交给谁：弹对话框；问的那个请求结束了，对话框收掉。 */
function answerable(conn: Conn, who?: AskWho): void {
  conn.onAsk = (ask) => void asked(conn, ask, who);
  conn.onEnd = (request) => {
    const left = pluginAsks.value.filter((one) => one.conn !== conn || (request !== null && one.request !== request));
    if (left.length < pluginAsks.value.length) pluginAsks.value = left;
  };
}

/** 连另一台时 kuaid 问的：密码、口令、要不要信任主机密钥。 */
async function asked(conn: Conn, ask: Ask, who?: AskWho): Promise<void> {
  if (ask.kind === "form") {
    if (!ask.form) return conn.answer(ask.id, null);
    pluginAsks.value = [...pluginAsks.value, { conn, id: ask.id, request: ask.request ?? 0, form: ask.form }];
    return;
  }
  if (ask.kind === "host_key") {
    const ok = await confirm({
      title: t("确认主机密钥"),
      body: `${tf("首次连接 {host}，请核对密钥指纹。", { host: ask.host ?? "" })}\n${ask.key_type ?? ""} ${ask.fingerprint ?? ""}`,
      action: t("信任并连接"),
    });
    conn.answer(ask.id, ok ? "yes" : null);
    return;
  }
  // 认出是哪一种（主机登录密码、私钥口令、远程仓库的用户名或密码），标题和说明写清楚；原话照样列在下面
  const view = JSON.parse(ask_view(ask.prompt, ask.retry ?? false)) as {
    title: string;
    explain?: string;
    secret: boolean;
    wrong?: string;
  };
  // 写明是替哪台问的：跳板机问的尤其要写，不然会当成是要连的那台的密码。git 问的没有 `server`
  const target = via.split(">").pop() ?? "";
  // 远程页的主机：开连接时记下了要连哪台，不是它的就是跳板机
  const sshHost = ask.server ? sshName(ask.server) : undefined;
  const sshTarget = askTargets.get(ask.request);
  // `~/.ssh/config` 里配的跳板机不在名单里，写它的地址
  const host = !ask.server
    ? ask.host ? tf("跳板机：{name}", { name: ask.host }) : ""
    : who
      ? tf(ask.server === who.target ? tk("主机：{name}") : tk("跳板机：{name}"), { name: who.names.get(ask.server) ?? ask.server })
      : sshHost
      ? tf(!sshTarget || sshTarget === ask.server ? tk("主机：{name}") : tk("跳板机：{name}"), { name: sshHost })
      : ask.server === target
        ? tf("主机：{name}", { name: viaName() })
        : tf("跳板机：{name}", { name: servers.value.find((server) => server.id === ask.server)?.name ?? ask.server });
  const answer = await input({
    title: view.title,
    body: [host, view.explain ?? ""].filter(Boolean).join("\n") || undefined,
    bad: view.wrong,
    label: ask.prompt.trim(),
    raw: true,
    note: t("上方是 Git 或 SSH 的原始提示。输入不保存。"),
    value: "",
    action: t("确定"),
    secret: view.secret,
  });
  conn.answer(ask.id, answer);
}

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
  /** 会话号（`dev2-t001`）；旧版主机没有是空的 */
  number: string;
  /** 终端里的 AI 程序连着对话：能切换成对话来看 */
  talk: boolean;
  /** 休眠着，程序存的对话读得出、存下的画面往回翻得了：画面和对话能切换着看 */
  talk_saved: boolean;
  /** 从「新建对话」开的：先显示对话（没切过时），别的照设置 */
  chat_first: boolean;
  tool: Tool;
  /** 前面画的图标：预设的图标、程序的标志；空的照 `tool` 画 */
  icon: string;
  title: string;
  state: RowState;
  status: string;
  /** 左栏的样子（同电脑版会话页左栏，核心 `SideLook`） */
  side: SideLook;
  /** 在哪个运行环境里；在主机上的没有 */
  runner: RunnerMark | null;
}

/** 会话在左栏里的样子（同电脑版 `term_look::agent_icon`、`row_status`）。 */
export interface SideLook {
  /** 名字、图标：`fg` 照常，`half` 淡一半（休眠），`mute` 淡一档（结束了、主机没连着） */
  tone: "fg" | "half" | "mute";
  bold: boolean;
  /** 程序的标志、预设的图标，或 `sparkles`、`play`、`prompt`；空的画状态圆点 */
  icon: string;
  /** `#rrggbb`、`hue<n>`、`fg`；空的是次要文字色 */
  color: string;
  dot: "run" | "quiet" | "idle" | "unknown";
  badge: "offline" | "exited" | "proxy" | "trouble" | "ask" | "question" | "unread" | "running" | "waking" | "ago";
  text: string;
  /** 行尾画什么：`word` 写 `text`，`run` 筷子，`moon` 休眠，`logo` 程序图标 */
  cell: "word" | "run" | "moon" | "logo";
  /** 图标前面写的时间（最近一次干完活）；空的不写 */
  when: string;
  /** 有新回复：时间前面加蓝点 */
  fresh: boolean;
  /** 写字时的颜色；空的是次要文字 */
  tint: "wait" | "bad" | "";
  last: string;
  tip: string;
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
  /** `git --version` 的输出；没有 git 是空的 */
  git: string;
  os: string;
  /** Windows 上 sshd 配的默认 shell（终端里按它引用）；别的系统、旧版 kuaid 没有 */
  shell?: string;
  home: string;
  machine: string;
  root: boolean;
  capabilities: string[];
  /** 主机的时区和现在几点（核心的 `tasks::Clock`）；旧版 kuaid 没有 */
  clock?: unknown;
  /** 这台主机上插件带来的 AI 程序、哪些程序能开成对话：原样交给核心（`host_programs`） */
  programs?: unknown;
}

// ---------- 登录 ----------

export type Account = { phase: "loading" } | { phase: "guest"; guest: Guest } | { phase: "in"; me: Me };

export const account = signal<Account>({ phase: "loading" });

/** 正在看的这台主机的名字：登录的那台，或者经它连的那台。 */
export function hostName(): string {
  if (via) return viaName();
  const me = account.value;
  return me.phase === "in" ? me.me.host : "";
}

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
/** 主机上的插件变过几次（在哪一端改的都算） */
export const pluginsTurn = signal(0);
/** 每连上一次加一：终端、对话据此重新接上。 */
export const generation = signal(0);
/** 另一台主机连不上的原因（经登录的这台连它时）。 */
export const failure = signal<string | null>(null);
/** 不再自己重连了（另一台主机连了几次都不行）。 */
export const held = signal(false);
/**
 * 这个浏览器里各台主机连没连上（主机菜单逐台写状态，同电脑版 `machine_status`）：每个标签页把自己连的那台写进
 * localStorage（`kuai.link:<标签页>`，15 秒刷新一次，关掉删掉）；读的时候合起来，过了 40 秒没刷新的不算。
 */
export type HostState = "live" | "connecting" | "failed" | "lost";
const TAB = Math.random().toString(36).slice(2, 10);
const LINK_KEY = `kuai.link:${TAB}`;
/** 别的标签页写了：菜单跟着重画 */
export const linkBeat = signal(0);

export function hostState(): HostState {
  const now = link.value;
  if (now.phase === "live") return "live";
  if (now.phase === "connecting") return "connecting";
  return held.value || failure.value ? "failed" : "lost";
}

function writeLink(): void {
  localStorage.setItem(LINK_KEY, JSON.stringify({ chain: via, state: hostState(), at: Date.now() }));
}
effect(writeLink);
window.setInterval(writeLink, 15_000);
window.addEventListener("pagehide", () => localStorage.removeItem(LINK_KEY));
window.addEventListener("storage", (event) => event.key?.startsWith("kuai.link:") && (linkBeat.value += 1));

/** 这台（`chain` 是经登录的这台连它的写法，空的是登录的这台）在这个浏览器里连成什么样；没有标签页连它是 null。 */
export function hostLink(chain: string): HostState | null {
  void linkBeat.value;
  void link.value;
  const rank: HostState[] = ["live", "connecting", "failed", "lost"];
  let best: HostState | null = null;
  for (let at = 0; at < localStorage.length; at++) {
    const key = localStorage.key(at);
    if (!key?.startsWith("kuai.link:")) continue;
    try {
      const one = JSON.parse(localStorage.getItem(key) ?? "") as { chain: string; state: HostState; at: number };
      if (one.chain !== chain || Date.now() - one.at > 40_000) continue;
      if (best === null || rank.indexOf(one.state) < rank.indexOf(best)) best = one.state;
    } catch {
      // 坏了的不算
    }
  }
  return best;
}

/** 页面打开以后 kuaid 换了版本：该刷新了。 */
export const updated = signal<string | null>(null);

let conn: Conn | null = null;
let host: Host | null = null;
let hello: Hello | null = null;
let retry: number | undefined;
/** 正在连的那一条 */
let dialing: Conn | null = null;
/** 第几次去连：又从头连了的，先前那次不再算 */
let tries = 0;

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

/** 远程页开着的连接：请求编号 → 要连的主机（问密码时分清是主机还是跳板机）。 */
export const askTargets = new Map<number, string>();

/** 远程页的主机 `id` 叫什么（自动列出的也认）；没有这台是 undefined。 */
export function sshName(id: string): string | undefined {
  const text = core()?.ssh_head(id);
  return text ? (JSON.parse(text) as { name: string }).name : undefined;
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
  /** 里面的 AI 程序 */
  talk?: { agent: { id: string } };
  no_sleep?: boolean;
  /** 会话现在的大小 */
  cols?: number;
  rows?: number;
  /** 休眠着、正在恢复。主机断开时也照它最后说的（`SessionRow.state` 那时一律是「不确定」） */
  slept?: Slept;
  alive?: boolean;
  /** 正在运行的程序；还不知道的没有 */
  programs?: string[] | null;
}

/** 休眠的说明（同电脑版 `TermSlept`）。 */
export interface Slept {
  reason: "idle" | "manual" | "restart" | string;
  freed?: number;
  at: number;
  waking?: boolean;
  failed?: string;
  typed?: string;
  enter?: boolean;
}

export function sessionInfo(id: string): TermInfo | null {
  const text = host?.session(id);
  return text ? (JSON.parse(text) as TermInfo) : null;
}

/** 这台主机的标识：插件带来的命令按它记。 */
export function machine(): string {
  return hello?.machine ?? "";
}

/** 登录的那台的机器标识；这一页还没直接连过它的是空的。 */
let loginAt = "";
export function loginMachine(): string {
  return loginAt;
}

/** 会话的「⋯」里有什么。 */
export interface SessionActions {
  /** 「不自动休眠」：列的话勾没勾着 */
  no_sleep?: boolean | null;
  /** 「休眠」 */
  sleep: boolean;
  /** 「继续」（休眠了的终端） */
  wake: boolean;
  dir: string;
  name: string;
  /** 「导出对话…」 */
  exports: boolean;
}

export function sessionActions(id: string): SessionActions | null {
  const text = host?.session_actions(id, hello?.capabilities ?? []);
  return text ? (JSON.parse(text) as SessionActions) : null;
}

/** 「概览」里谁在占着，见核心的 `Host.uses_view`；还没连上是 null。 */
export function usesView(uses: string, look: string): string | null {
  return host?.uses_view(uses, look, hello?.capabilities ?? []) ?? null;
}

/** 这台主机的 Kuai 版本；还没连上是空的。 */
export const hostVersion = () => hello?.version ?? "";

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
    // `quiet`：这条流不回答程序问终端的话，见 `TermOpen.quiet`
    const stream = live.stream(what.method, { ...(what.params as object), quiet: true }, (head) => {
      const term = (head.result as { term?: string } | undefined)?.term;
      if (term && !got) {
        got = true;
        stream.leave();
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

function bump(): void {
  tick.value += 1;
  tellSeen();
}

/** 这边看过、主机还不知道的告诉它：别的电脑、手机就不再提示没看。 */
function tellSeen(): void {
  if (!host || link.value.phase !== "live") return;
  const ids = host.tell_seen();
  if (ids.length > 0) call("session.seen", { ids }).catch(() => undefined);
}

/** 键盘、鼠标最近一次动的时刻：开着页面走开以后才做完的会话不算看过（同电脑版 `AWAY_AFTER`） */
let touched = Date.now();
const AWAY_AFTER = 180_000;

/** 人在不在这个页面前。 */
export function present(): boolean {
  return !document.hidden && Date.now() - touched < AWAY_AFTER;
}

for (const kind of ["pointermove", "pointerdown", "wheel", "keydown", "touchstart"]) {
  window.addEventListener(
    kind,
    () => {
      const back = !present();
      touched = Date.now();
      // 回来了：正看着的会话算看过
      if (back) bump();
    },
    { capture: true, passive: true },
  );
}

/** 我这里是哪天（1970 年以来第几天）：写着「昨天」的地方过了零点照它重写。 */
export const today = computed(() => {
  void tick.value;
  void turned.value;
  return wallNow().days;
});

/** 按仓库分好组的会话。 */
export const groups = computed<SessionGroup[]>(() => {
  void tick.value;
  void lang.value;
  void turned.value;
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
  tool: Tool;
  /** 程序的图标和它的颜色（`#rrggbb`；空的是文字的颜色，`mute` 是灰）；图标空的画终端 */
  icon: string;
  icon_color: string;
  title: string;
  ended: number;
  reason: string;
  term: string;
  cwd: string;
  resume: boolean;
  /** 存下的画面和程序存的对话能切换着看：照会话选的展示盖不盖对话 */
  talk_saved: boolean;
  /** 全屏的 AI 程序存下的只有最后一屏：总是盖上它自己存的对话 */
  transcript: boolean;
  /** 从「新建对话」开的：没切过时显示对话，别的照设置 */
  chat_first: boolean;
  /** 最后一句话 */
  last: string;
  /** 在哪个运行环境里，「继续对话」时也开在里面 */
  runner: RunnerMark | null;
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
  | "proxy"
  | "step_failed"
  | "run_failed"
  | "timeout"
  | "interrupted"
  | "stopped"
  | "quota";

// 以下几个见 fr-front `task_run`

/** 详情的一格 */
export interface Fact {
  label: string;
  value: string;
}

/** 「步骤」一行里的一块 */
export interface ChainStep {
  key: string;
  name: string;
  code: boolean;
  mark: KindMark;
  /** 是运行内容；`key` 是空的就是 AI 程序，画预设的图标 */
  core: boolean;
  tip: string;
  gone: boolean;
}

/** 一次运行里的一步，运行内容也算一步 */
export interface RunStep {
  index: number | null;
  part: "before" | "run" | "after";
  part_name: string;
  name: string;
  code: boolean;
  mark: KindMark;
  ai: boolean;
  state: "wait" | "busy" | "ask" | "ok" | "fail" | "skip";
  label: string;
  tone: string;
  text: string;
  /** 看输出时接在末尾的：失败的原因，命令的是退出码 */
  end: string;
  url: string;
  output: boolean;
  took: string;
}

export interface AnswerView {
  at: string;
  at_host: string;
  on: string;
  asked: string;
  said: string;
  denied: boolean;
  rules: string;
}

export interface RunView {
  id: string;
  at: string;
  /** 那时主机几点；一样的是空的 */
  at_host: string;
  state: RunState;
  label: string;
  going: boolean;
  attention: boolean;
  took: string;
  last: string;
  term: string | null;
  screen: boolean;
  /** 读得出它的对话 */
  answer: boolean;
  /** 存下的画面和对话能切换着看 */
  talk_saved: boolean;
  can_continue: boolean;
  no_continue: string;
  /** 「继续对话」开的对话，还算这次运行的：运行页原地是它 */
  chat: string | null;
  /** 还开着的会话（`chat`，没有就是 `term`）连着对话：能看对话页，也能看终端 */
  live_talk: boolean;
  /** 它休眠了，存下的画面和对话能切换着看 */
  live_saved: boolean;
  /** 那个对话转成了普通会话：在会话列表里 */
  moved_chat: string | null;
  // 以下见 fr-front `tasks::RunView`（运行记录表格、运行页）
  started: string;
  started_host: string;
  trigger: string;
  took_cell: string;
  tone: string;
  hollow: boolean;
  line: string;
  line_tone: string;
  tree: "" | "live" | "changed" | "kept" | "gone";
  tree_path: string;
  changes: number;
  action: "" | "open" | "cancel" | "session" | "view";
  session: string | null;
  elapsed: string;
  ended: boolean;
  ended_note: string;
  kept_tree: string | null;
  ai: boolean;
  /** 没设步骤的是空的；先看第 `look` 个 */
  steps: RunStep[];
  look: number;
  steps_text: string;
  runner: RunnerMark | null;
  link: string;
  link_url: string;
  failed: string;
  notice: string;
  retry: string;
  cancel: "" | "run" | "now" | "after" | "retry";
  /** 失败的那一步能重试 */
  redo: boolean;
  answers: AnswerView[];
  can_detach: boolean;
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
  // 以下见 fr-front `tasks::TaskView`（卡片、详情）
  icon: string;
  icon_color: string;
  manual: boolean;
  event: boolean;
  /** 主机那边几点、按谁的时区；和我这边一样的是空的 */
  schedule_host: string;
  schedule_by: string;
  /** 下一次是多久以后 */
  next_until: string;
  /** 那时主机几点；一样的是空的 */
  next_host: string;
  badge: string;
  badge_tone: string;
  badge_dot: boolean;
  running: boolean;
  in_task_dir: boolean;
  short_place: string;
  location: string;
  worktree: boolean;
  preset: string;
  model: string;
  custom: boolean;
  effort: string;
  confirm: string;
  check: string;
  command: string;
  command_line: string;
  prompt_chip: string;
  exits: boolean;
  stays: boolean;
  keep_note: string;
  empty_note: string;
  /** 「插件/编号」；空的是 AI 程序 */
  job: string;
  mark: KindMark;
  /** 用着的插件停用、卸载了的：`job`、`runner`、`step`，一个插件一条 */
  lost: { kind: string; key: string; plugin: string }[];
  facts: Fact[];
  rules: Fact[];
  chain: ChainStep[];
  runner: RunnerMark | null;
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

/** 这一次连上以后会话列表到了没有：到以前是空的，不能当会话都没了。 */
export const arrived = signal(false);
/** 这次连接收到过主机存着的那份（名单、共用的设置）没有；重连后没收到以前，手上的是旧的。 */
export const stated = signal(false);

/** 这一次连上用了多久（毫秒）。 */
export let connectMs = 0;

async function connect(attempt: number, redial = false): Promise<void> {
  window.clearTimeout(retry);
  // 先前那次还没连上的不要了：两条都连上时，后一条会把前一条挤断，又多连一次
  const mine = ++tries;
  dialing?.close();
  dialing = null;
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  let next: Conn;
  try {
    next = await Conn.open(`${scheme}://${location.host}/ws`);
  } catch {
    // 接不上：是被退出了登录，还是网关没开、隧道断了
    const who = await whoami();
    if (mine !== tries) return;
    if (who && "guest" in who) {
      account.value = { phase: "guest", guest: who.guest };
      return;
    }
    return lost(attempt);
  }
  if (mine !== tries) return next.close();
  dialing = next;
  try {
    answerable(next);
    next.onDown = (message) => {
      if (mine === tries) failure.value = message;
    };
    const began = performance.now();
    const shook = await next.call<Hello>("hello", {
      api: 1,
      client: `kuai-web/${__VERSION__}`,
      lang: lang.value,
      // 经登录的这台连它名单里的另一台；重连时不再问密码（要问的失败，等人点「重试」）
      ...(via ? { host: via, quiet: attempt > 1, ...(redial ? { redial: true } : {}) } : {}),
    });
    if (mine !== tries) return next.close();
    dialing = null;
    connectMs = Math.round(performance.now() - began);
    if (hello && (hello.version !== shook.version || hello.build !== shook.build)) {
      updated.value = shook.version;
    }
    // 重连的还是那台：接着用原来的，列表到了整份换掉；页面不先空一下，打开着的会话留在原处
    const same = hello?.machine === shook.machine && hello.os === shook.os && hello.root === shook.root ? host : null;
    hello = shook;
    if (!via) loginAt = shook.machine;
    hostClock(shook.clock);
    host_programs(shook.machine, JSON.stringify(shook.programs ?? {}), !via);
    pluginsTurn.value = plugins_turn();
    same?.set_online(true);
    host = same ?? new Host(shook.os, shook.machine, shook.home, shook.root, !via);
    arrived.value = false;
    stated.value = false;
    conn = next;
    const topics = ["state", "sessions", "archives", "tasks"];
    let renewed = -Infinity;
    const follow = () => {
      const feed = next.stream("events.subscribe", { topics }, (head) => {
        try {
          const topic = host?.event(JSON.stringify(head.result));
          if (topic === "state") stated.value = true;
          if (topic === "sessions") {
            arrived.value = true;
            pluginsTurn.value = plugins_turn();
          }
          bump();
        } catch (err) {
          console.error("events", err);
          // 主机换了新版、推来这个页面不认识的改动：重新订阅，拿一份整份。整份也读不了的不一直要
          if (performance.now() - renewed < 30000) return;
          renewed = performance.now();
          feed.leave();
          follow();
        }
      });
      feed.done.catch(() => undefined);
    };
    follow();
    next.onClose = () => {
      host?.set_online(false);
      bump();
      lost(1);
    };
    failure.value = null;
    held.value = false;
    link.value = { phase: "live" };
    generation.value += 1;
    // 直接开地址进来的不知道它叫什么：问一次上一台的名单
    if (via && !viaCalled.value) void storeOf(via.split(">").slice(0, -1).join(">")).then(learnName, () => undefined);
  } catch (err) {
    next.close();
    if (mine !== tries) return;
    dialing = null;
    // 另一台连不上的原因写在横幅上
    failure.value = via && err instanceof Error && !(err instanceof Disconnected) ? err.message : null;
    lost(attempt);
  }
}

function lost(attempt: number): void {
  link.value = { phase: "lost", attempt };
  // 另一台主机说了连不上的原因（要密码、地址不对）：试几次就停，等人点「重试」
  held.value = failure.value !== null && attempt >= 5;
  if (held.value) return;
  // 1、2、4、8 秒，之后每 15 秒一次
  const delay = Math.min(1000 * 2 ** (attempt - 1), 15000);
  retry = window.setTimeout(() => void connect(attempt + 1), delay);
}

/** 马上再连一次（横幅上的「重试」）：人点的，要密码就问。`redial`：到主机的 ssh 也重新建（「重新连接」）。 */
export function reconnect(redial = false): void {
  held.value = false;
  window.clearTimeout(retry);
  // 连着的（「重新连接」）：关掉旧的，不让它的断开再排一次重连
  if (conn) {
    conn.onClose = null;
    conn.close();
    conn = null;
    host?.set_online(false);
  }
  link.value = { phase: "connecting" };
  void connect(1, redial);
}

/**
 * 另一台主机（`chain`：经登录的这台连的那台，`a>b` 是再经 a；空的是登录的这台）存的主机状态：另开一条连接
 * 问一次、问完关掉。要输密码、确认主机密钥的不问，直接报错。
 */
export async function storeOf(chain: string): Promise<unknown> {
  const { conn: other } = await quietOn(chain);
  try {
    return await other.call("state.get", {});
  } finally {
    other.close();
  }
}

/** 同 [`openOn`]，但不问人：要输密码、确认主机密钥的直接报错。用完 `close`。 */
export async function quietOn(chain: string): Promise<{ conn: Conn; hello: Hello }> {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  const other = await Conn.open(`${scheme}://${location.host}/ws`);
  try {
    other.onAsk = (ask) => other.answer(ask.id, null);
    const shook = await other.call<Hello>("hello", {
      api: 1,
      client: `kuai-web/${__VERSION__}`,
      lang: lang.value,
      ...(chain ? { host: chain, quiet: true } : {}),
    });
    host_programs(shook.machine, JSON.stringify(shook.programs ?? {}), !chain);
    return { conn: other, hello: shook };
  } catch (err) {
    other.close();
    throw err;
  }
}

/** 经这台能连的主机（`chain`：从登录的这台算起）和它们的名字：登录的这台（看的不是它时）、这台名单上的。 */
export function otherHosts(): { chain: string; name: string }[] {
  const login = account.value.phase === "in" ? account.value.me.host : "";
  const listed = servers.value.map((server) => ({
    chain: via ? `${via}>${server.id}` : server.id,
    name: server.name || server.destination,
  }));
  return via ? [{ chain: "", name: login }, ...listed] : listed;
}

/** 看着的这台主机存的（名单、名称）。 */
const stored = computed<{ servers?: Server[]; called?: string; label?: string; quota_off?: boolean; codes?: string[]; look?: Record<string, Record<string, unknown>> }>(() => {
  void tick.value;
  return host ? JSON.parse(host.store()) : {};
});

/** 这台主机名单里的主机，停用的也在。 */
export const allServers = computed<Server[]>(() => stored.value.servers ?? []);

/** 这台主机的编号，头一个是现在用的；旧版没有。 */
export const ownCodes = computed<string[]>(() => stored.value.codes ?? []);

/** 各台共用的界面设置，见 look.ts。 */
export const sharedLook = computed(() => stored.value.look ?? {});

/** 这台主机上关了查询额度。 */
export const quotaOff = computed(() => stored.value.quota_off === true);

/** 给这台主机起的名称；没起是空的。 */
export const hostLabel = computed(() => stored.value.label ?? "");

// 登录的这台改了名称：标题栏、标签页跟着换
effect(() => {
  const called = via ? "" : stored.value.called;
  const now = account.peek();
  if (called && now.phase === "in" && now.me.host !== called) account.value = { ...now, me: { ...now.me, host: called } };
});

/** 经这台能连的主机（名单里没停用的）。 */
export const servers = computed<Server[]>(() => allServers.value.filter((server) => !server.disabled));

/**
 * 另开一条连接到 `chain`（经登录的这台连的那台，`a>b` 是再经 a；空的是登录的这台），提问照常弹框。用完
 * `close`。「管理此主机 → 连接」用它改上一台主机名单里的这一台。
 */
export async function openOn(chain: string, who?: AskWho): Promise<{ conn: Conn; hello: Hello }> {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  const other = await Conn.open(`${scheme}://${location.host}/ws`);
  answerable(other, who);
  try {
    const shook = await other.call<Hello>("hello", {
      api: 1,
      client: `kuai-web/${__VERSION__}`,
      lang: lang.value,
      ...(chain ? { host: chain } : {}),
    });
    host_programs(shook.machine, JSON.stringify(shook.programs ?? {}), !chain);
    return { conn: other, hello: shook };
  } catch (err) {
    other.close();
    throw err;
  }
}

/** 启动：装好核心，看登录着没有，登录着就连。 */
export async function start(): Promise<void> {
  await init({ module_or_path: wasmUrl });
  set_lang(lang.value);
  applyZone();
  lang.subscribe((next) => {
    set_lang(next);
    relang(next);
  });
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
  /** `repo`：停在这个仓库上，它已经没有会话了（「此仓库暂无会话」） */
  | { page: "home"; repo?: string }
  /** `find`、`item`：从「搜索对话」来的，在这个对话里接着搜什么、先停在哪一条 */
  | { page: "session"; id: string; find?: string; item?: string }
  | { page: "new"; dir?: string }
  | { page: "tasks"; task?: string; run?: string; edit?: boolean; from?: string; repo?: string; copy?: string; find?: string; item?: string }
  | { page: "archive"; id?: string; find?: string; item?: string }
  /** 搜索对话：搜 `q`，只搜程序 `p`（空的是全部）；`talk` 是看着的外部对话（`程序/会话号`） */
  | { page: "search"; q: string; p: string; talk?: string; find?: string; item?: string }
  | { page: "settings"; section?: string }
  /** Git 页：`repo` 是仓库在网址里的写法（见 git.ts 的 `slugOf`）；没有是 Git 的首页（窄屏上的左栏） */
  /** `bare`：网址只到仓库（`/git/<仓库>`），看哪一页由 Git 页定（同电脑版：上次看的，没有按改动定） */
  /** `request`：「合并请求」页选中的那一个；`child`：「工作树」「子仓库」页选中的那一个 */
  | { page: "git"; repo?: string; view: GitView; commit?: string; file?: string; rev?: string; request?: string; child?: string; bare?: boolean }
  /** 文件页：`repo` 同 Git 页，`path` 是仓库里的文件（相对仓库根） */
  | { page: "files"; repo?: string; path?: string }
  /** 远程页：`host` 是主机的 id，`n` 是它的第几个终端 */
  | { page: "ssh"; view: SshView; host?: string; n?: number; group?: string }
  /** 插件的页面：`plugin/id` 是哪一个，`item` 是左栏选着的 */
  | { page: "plugin"; plugin: string; id: string; item?: string }
  /** 管理此主机：`section` 是哪一节，没有是左栏（窄屏）；`repo` 是看哪个仓库的工作树设置（同 Git 页）；`view`
   *  是「插件」页的哪一半，`plugin` 是看哪个插件的介绍，`source` 是第三方插件源里的（源的名字或地址）；MCP 的
   *  `view` 是「添加」那一页，`server` 是看哪个服务、技能 */
  | { page: "manage"; section?: ManageSection; repo?: string; view?: "store" | "installed" | "add"; plugin?: string; source?: string; server?: string };

/** Git 页的几种主区：本地修改、所有提交、比较、文件历史、逐行追溯、合并冲突、找回提交、整理、子仓库、工作树、合并请求 */
export type GitView = "changes" | "log" | "compare" | "file" | "blame" | "merge" | "recover" | "curate" | "subrepos" | "worktrees" | "requests";

export type ManageSection = "overview" | "repos" | "presets" | "programs" | "mcp" | "skills" | "memory" | "plugins" | "sources" | "forges" | "hosts" | "conn" | "daemon" | "web" | "add";
const MANAGE_SECTIONS: ManageSection[] = ["overview", "repos", "presets", "programs", "mcp", "skills", "memory", "plugins", "sources", "forges", "hosts", "conn", "daemon", "web", "add"];

export type SshView = "hosts" | "new" | "edit" | "forwards" | "snippets" | "keys" | "term" | "files" | "web";

/** 从「搜索对话」来的：`?find=<搜的字>&item=<停在哪一条>`。 */
function found(query: string): { find?: string; item?: string } {
  const ask = new URLSearchParams(query);
  const find = ask.get("find");
  return find ? { find, item: ask.get("item") ?? undefined } : {};
}

export function parse(address: string): Route {
  const [full, query = ""] = address.split("?");
  const path = base && full.startsWith(base) ? full.slice(base.length) : full;
  const parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  switch (parts[0]) {
    case "s":
      return parts[1] ? { page: "session", id: parts[1], ...found(query) } : home(query);
    case "new":
      return { page: "new", dir: new URLSearchParams(query).get("dir") ?? undefined };
    case "tasks": {
      // `/tasks?new` 新建（`&from=<会话>&repo=<仓库>`：「设为定时任务…」照会话填好；`&copy=<任务>`：复制为新任务），
      // `/tasks/<任务>?edit` 编辑
      const flag = query.split("&")[0];
      const params = new URLSearchParams(query);
      return {
        page: "tasks",
        task: parts[1],
        run: parts[2],
        edit: flag === "new" || flag === "edit",
        from: params.get("from") ?? undefined,
        repo: params.get("repo") ?? undefined,
        copy: params.get("copy") ?? undefined,
        ...found(query),
      };
    }
    case "archive":
      return { page: "archive", id: parts[1], ...found(query) };
    case "search": {
      // `/search?q=<字>&p=<程序>`；`/search/<程序>/<会话号>` 是一个外部对话
      const ask = new URLSearchParams(query);
      const talk = parts[1] && parts[2] ? `${parts[1]}/${parts[2]}` : undefined;
      return { page: "search", q: ask.get("q") ?? "", p: ask.get("p") ?? "", talk, ...found(query) };
    }
    case "settings":
      return { page: "settings", section: parts[1] };
    case "git":
      // `/git/<仓库>` 上次看的（见 Git 页），`/git/<仓库>/changes` 本地修改，`/git/<仓库>/log` 所有提交，`/git/<仓库>/commit/<提交>` 选中一个提交
      // `/git/<仓库>/file/<路径>?commit=<提交>` 文件历史，`/git/<仓库>/blame/<路径>?rev=<版本>` 逐行追溯；
      // `/merge/<路径>` 合并编辑器；`/requests/<编号>` 合并请求；`/compare`、`/recover`、`/curate`、`/subrepos`、
      // `/worktrees`（这两张后面可以跟选着哪一个）
      if (parts[2] === "commit") return { page: "git", repo: parts[1], view: "log", commit: parts[3] };
      if (parts[2] === "requests") return { page: "git", repo: parts[1], view: "requests", request: parts[3] };
      if (parts[2] === "file" || parts[2] === "blame" || parts[2] === "merge") {
        const ask = new URLSearchParams(query);
        return {
          page: "git",
          repo: parts[1],
          view: parts[2],
          file: parts.slice(3).join("/"),
          commit: ask.get("commit") ?? undefined,
          rev: ask.get("rev") ?? undefined,
        };
      }
      if (parts[1] && !parts[2]) return { page: "git", repo: parts[1], view: "changes", bare: true };
      return {
        page: "git",
        repo: parts[1],
        child: parts[2] === "subrepos" || parts[2] === "worktrees" ? parts[3] : undefined,
        view: (["changes", "log", "compare", "recover", "curate", "subrepos", "worktrees"] as GitView[]).find((one) => one === parts[2]) ?? "changes",
      };
    case "files":
      // `/files/<仓库>/<文件的路径>`
      return { page: "files", repo: parts[1], path: parts.slice(2).join("/") || undefined };
    case "x":
      // `/x/<插件>/<页面>?item=<左栏选着的>`
      return parts[1] && parts[2]
        ? { page: "plugin", plugin: parts[1], id: parts[2], item: new URLSearchParams(query).get("item") ?? undefined }
        : home(query);
    case "manage":
      // `/manage/<一节>`，`/manage/repos/<仓库>` 是它的工作树设置，`/manage/plugins/store` 是插件库、后面跟名字的
      // 是介绍（`?source=<插件源>`），`/manage/add` 是添加主机
      return {
        page: "manage",
        section: MANAGE_SECTIONS.find((one) => one === parts[1]),
        repo: parts[1] === "repos" ? parts[2] : undefined,
        ...(parts[1] === "plugins" && (parts[2] === "store" || parts[2] === "installed") ? { view: parts[2], plugin: parts[3], source: new URLSearchParams(query).get("source") ?? undefined }
          : {}),
        // `/manage/mcp/add`、`/manage/mcp/s/<编号>`；`/manage/skills/add`、`/manage/skills/s/<名称>`；`/manage/memory/s/<项目>`
        ...((parts[1] === "mcp" || parts[1] === "skills") && parts[2] === "add" ? { view: "add" as const } : {}),
        ...((parts[1] === "mcp" || parts[1] === "skills" || parts[1] === "memory") && parts[2] === "s" ? { server: parts[3] } : {}),
      };
    case "ssh":
      // `/ssh/new?group=<分组>`、`/ssh/edit/<主机>`、`/ssh/t/<主机>/<n>`（`/files` 是它的文件，`/web` 是它的网页）
      switch (parts[1]) {
        case "new":
          return { page: "ssh", view: "new", group: new URLSearchParams(query).get("group") ?? undefined };
        case "edit":
          return { page: "ssh", view: "edit", host: parts[2] };
        case "forwards":
        case "snippets":
        case "keys":
          return { page: "ssh", view: parts[1] };
        case "t":
          return { page: "ssh", view: parts[4] === "files" || parts[4] === "web" ? parts[4] : "term", host: parts[2], n: Number(parts[3]) || 1 };
        default:
          return { page: "ssh", view: "hosts" };
      }
    default:
      return home(query);
  }
}

function home(query: string): Route {
  const repo = new URLSearchParams(query).get("repo");
  return repo ? { page: "home", repo } : { page: "home" };
}

/** 插件的页面 `key`（`插件/编号`）的网址；`item` 是左栏先选着哪一项。 */
export function pluginUrl(key: string, item = ""): string {
  const [plugin, id = ""] = key.split("/");
  return `/x/${encodeURIComponent(plugin)}/${encodeURIComponent(id)}${item ? `?item=${encodeURIComponent(item)}` : ""}`;
}

export const route = signal<Route>(parse(location.pathname + location.search));

/** 窄屏（手机、平板竖屏）：一次只显示一栏。 */
const narrowQuery = window.matchMedia("(max-width: 760px)");
export const narrow = signal(narrowQuery.matches);

/** 左栏收起（标题栏最左的按钮、Ctrl+Shift+B，同电脑版）：各页共用一个开关，记在这个浏览器里。 */
export const sideHidden = signal(localStorage.getItem("kuai.side.hidden") === "1");

export function toggleSide(): void {
  sideHidden.value = !sideHidden.value;
  localStorage.setItem("kuai.side.hidden", sideHidden.value ? "1" : "0");
}

/** 管理此主机、设置是标题栏上一个能关的标签：关掉回到打开它之前看的那一页。 */
export function closeAdmin(): void {
  const back = sessionStorage.getItem("kuai.admin.from");
  go(back && !/\/(manage|settings)(\/|$)/.test(back) ? back : "/");
}

/** 会话页左栏要显示出来的仓库（仓库标签右键「查看会话」）：滚到它那一组、闪一下。 */
export const revealGroup = signal<string | null>(null);
narrowQuery.addEventListener("change", (event) => (narrow.value = event.matches));

/** 应用内的前后记录（同电脑版的后退、前进）：走过的网址和现在在第几个，存在这个标签页里；浏览器的后退、前进
 * 也认它（`history.state.i` 是第几个）。标题栏的箭头、Alt+←→ 看它知道去哪、能不能去。 */
export interface Trail {
  list: string[];
  at: number;
}
const TRAIL = "kuai.trail";
const here = () => location.pathname + location.search;

function startTrail(): Trail {
  try {
    const saved = JSON.parse(sessionStorage.getItem(TRAIL) ?? "null") as Trail | null;
    const at = (history.state as { i?: unknown } | null)?.i;
    if (saved && typeof at === "number" && saved.list[at] === here()) return { list: saved.list, at };
  } catch {
    // 坏了的从这一页重新记
  }
  // 地址里的 `#…` 留着：登录链接的登录码在里面，登录页还没读（见 Login.tsx）
  history.replaceState({ i: 0 }, "", here() + location.hash);
  return { list: [here()], at: 0 };
}

export const trail = signal<Trail>(startTrail());

function setTrail(next: Trail): void {
  trail.value = next;
  sessionStorage.setItem(TRAIL, JSON.stringify(next));
}

window.addEventListener("popstate", (event) => {
  const at = (event.state as { i?: unknown } | null)?.i;
  const now = trail.value;
  if (typeof at === "number" && at < now.list.length) {
    const list = [...now.list];
    list[at] = here();
    setTrail({ list, at });
  } else {
    // 不是这里记的（手改了网址）：接在后面
    const list = [...now.list.slice(0, now.at + 1), here()];
    history.replaceState({ i: list.length - 1 }, "", here());
    setTrail({ list, at: list.length - 1 });
  }
  route.value = parse(here());
});

/** 现在这一页的网址（不带 `/h/<主机>` 前缀，给 `go` 用）。 */
export function herePath(): string {
  return here().slice(base.length) || "/";
}

// 各台上次看的页面（换主机时回到那里；管理此主机、设置不算）
effect(() => {
  const now = route.value.page;
  if (now !== "manage" && now !== "settings") localStorage.setItem(keyed("kuai.lastpage"), herePath());
});

/** 后退一步、前进一步：没有就不动。 */
export function travel(back: boolean): boolean {
  const { list, at } = trail.value;
  if (!list[back ? at - 1 : at + 1]) return false;
  if (back) history.back();
  else history.forward();
  return true;
}

/** 换一页。每一页有自己的网址，后退前进用浏览器的。 */
export function go(path: string, replace = false): void {
  const address = base + path;
  // 进管理此主机、设置时记下从哪来（关掉标签回到那里）
  const now = route.value.page;
  if (now !== "manage" && now !== "settings") sessionStorage.setItem("kuai.admin.from", (location.pathname + location.search).slice(base.length) || "/");
  if (address !== here()) {
    const now = trail.value;
    if (replace) {
      const list = [...now.list];
      list[now.at] = address;
      history.replaceState({ i: now.at }, "", address);
      setTrail({ list, at: now.at });
    } else {
      const list = [...now.list.slice(0, now.at + 1), address];
      history.pushState({ i: list.length - 1 }, "", address);
      setTrail({ list, at: list.length - 1 });
    }
  }
  route.value = parse(address);
}
