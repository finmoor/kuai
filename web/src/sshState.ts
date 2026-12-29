// 远程页：主机、分组、打开着的终端和视图。主机表在主机推来的 Store 里，整理由核心做（crates/fr-web/src/ssh.rs、
// 三端共用的 crates/fr-front/src/remote.rs），改走 `state.apply`。连接由这台主机的 kuaid 发起；密码、口令只写不读
// （能存、能删，读不出来）。
import { computed, effect, signal } from "@preact/signals";
import { Disconnected } from "./conn";
import { plugin_lack, ssh_key } from "./core/fr_web";
import { lang, t, tf, tk } from "./i18n";
import { pluginDialog } from "./PluginDialogs";
import type { FormCell, SecretRef, Typed } from "./PluginForm";
import { loadPlugins, pluginsRaw } from "./plugins";
import { introUrl } from "./PluginStore";
import { askTargets, call, connection, core, go, hostName as currentHost, keyed, link, route, sshName, termSize, tick } from "./state";
import { attempt, confirm, copyText, fail, input, reason, say } from "./ui";

// ---------- 核心给的 ----------

export type ViewId = "terminal" | "files" | "web";

/** 一种视图：`name` 是切换上写的字。 */
export interface WayView {
  id: ViewId;
  name: string;
}

/** 一台主机怎么连。SSH 的 `id`、`name` 是空的。 */
export interface HostWay {
  /** `插件/编号` */
  id: string;
  /** 写在地址后面的；缺插件的是空的 */
  name: string;
  icon: string;
  /** 第一个是默认的；打不开的是空的 */
  views: WayView[];
  /** 缺的插件的名字 */
  missing: string;
  /** 插件在，但网页里打不开：为什么、去哪开 */
  refuse: string;
}

/** 主机的样子（核心的 `remote::HostLook`）。 */
export interface HostLook {
  /** 系统标志；空的画连接方式的图标 */
  mark: string;
  system: string;
  hand: boolean;
  /** 小牌上写的 */
  way: string;
}

/** 按连接方式筛选的一项；`id` 是空的是全部。 */
export interface WayTab {
  id: string;
  name: string;
  count: number;
}

/** 手动选系统标志的一项；`id` 是空的是自动识别。 */
export interface MarkChoice {
  id: string;
  name: string;
  on: boolean;
}

/** 打开着的主机的顶栏。 */
export interface HostHead {
  id: string;
  name: string;
  address: string;
  /** 自己加的（能「编辑…」） */
  own: boolean;
  way: HostWay;
}

/** 自动列出主机的来源。 */
export interface RemoteSource {
  /** `插件/编号` */
  id: string;
  name: string;
  icon: string;
  count: number;
  /** 还没列过 */
  pending: boolean;
  error: string;
}

export interface HostCard {
  id: string;
  name: string;
  address: string;
  live: number;
  way: HostWay;
  look: HostLook;
  /** 哪个来源列出来的；自己加的是空的 */
  source: string;
  /** 来源说它没开着 */
  off: boolean;
  /** 固定的那条路径、经的那台电脑；自动直连的是空的 */
  route: string;
  /** 写全的路径 */
  tip: string;
}

/** 卡片最下面那一行写的（核心的 `hosts::Note`）。 */
export interface HostNote {
  /** 经哪台：跳板机、别的电脑 */
  by: string;
  tip: string;
  /** 上次什么时候连的 */
  ago: string;
}

export interface Section {
  group: string;
  /** 自动列出的一段：哪个来源 */
  source: string;
  title: string;
  hosts: HostCard[];
}

export interface TreeRow {
  id: string;
  name: string;
  depth: number;
  count: number;
  parent: boolean;
}

export interface HostsView {
  /** 自动列出的也算 */
  total: number;
  sources: RemoteSource[];
  recent: number;
  loose: number;
  tree: TreeRow[];
  /** 只有一种连接方式时是空的 */
  ways: WayTab[];
  /** 照哪种筛的 */
  way: string;
  sections: Section[];
  direct?: string;
}

export type TermState = "connecting" | "connected" | "failed" | "lost" | "unknown";

export interface TermRow {
  /** 会话的编号；没有终端的是空的 */
  term: string;
  host: string;
  number: number;
  view: ViewId;
  /** 起过名字的写名字，不然「终端 N」；默认不是终端的主机写连接方式 */
  label: string;
  named: boolean;
  state: TermState;
  reason: string;
  record?: string;
}

export interface TermHost {
  id: string;
  name: string;
  way: HostWay;
  /** 默认是终端：能再开几个 */
  many: boolean;
  terms: TermRow[];
}

export interface RouteChoice {
  value: string | null;
  name: string;
  sub: string;
}

/** 详情里的一行（核心的 `remote::RemoteRow`）。 */
export interface DetailRow {
  name: string;
  value: string;
  /** 沿用自哪个分组、来源；自己填的是空的 */
  from: string;
  /** 存着的密码：要看时读哪一格（SSH 主机的是空串）；别的是 null */
  secret: string | null;
  /** 「系统」一行，点了手动选标志 */
  pick: boolean;
}

export interface Detail {
  id: string;
  name: string;
  live: number;
  way: HostWay;
  look: HostLook;
  marks: MarkChoice[];
  /** 哪个来源列出来的（只读）；自己加的是空的 */
  source: string;
  rows: DetailRow[];
  route: string | null;
  /** 不能固定的（插件连的、自动列出的）是空的 */
  routes: RouteChoice[];
  stops: string[];
  /** `stops` 的第二站是经的那台电脑 */
  via: boolean;
  forwards: [string, string, string][];
  last: string;
}

export interface Choice {
  id: string;
  name: string;
}

/** 分组下拉里的一项：菜单里按 `depth` 缩进写 `name`，按钮上写 `path`。 */
export interface GroupChoice {
  id: string;
  name: string;
  path: string;
  depth: number;
}

export interface KeyChoice {
  id: string;
  name: string;
  encrypted: boolean;
}

export interface JumpChoice {
  id: string;
  name: string;
  address: string;
  via: string[];
}

/** 主机表单里留空时的说法（照选的分组）。 */
export interface Hints {
  user: string;
  key: string;
  jump: string;
  key_id: string;
  jump_id: string;
  routes: RouteChoice[];
}

/** 表单右边连接路径的一站。 */
export interface FormStop {
  name: string;
  note: string;
  kind: "origin" | "via" | "jump" | "target";
}

export interface HostForm {
  id: string;
  address: string;
  port: string;
  user: string;
  password_auth: boolean;
  key: string;
  name: string;
  group: string;
  jump: string;
  route: string;
  start_dir: string;
  run: string;
  note: string;
  forward_agent: boolean;
}

export interface FormView {
  form: HostForm;
  groups: GroupChoice[];
  keys: KeyChoice[];
  jumps: JumpChoice[];
  snippets: Choice[];
  hints: Hints;
}

export interface GroupForm {
  id: string;
  name: string;
  parent: string;
  color: string;
  user: string;
  key: string;
  jump: string;
  route: string;
}

export interface GroupHints {
  user: string;
  key: string;
  jump: string;
}

export interface GroupView {
  form: GroupForm;
  /** 存着自己的颜色（界面上不用） */
  own: boolean;
  parents: GroupChoice[];
  count: number;
  keys: Choice[];
  jumps: Choice[];
  hints: GroupHints;
}

export type Leg = "idle" | "run" | "ok" | "bad";

export interface GraphRow {
  label: string;
  stops: { name: string; machine: boolean }[];
  links: Leg[];
  result: string;
  bad: boolean;
  dim: boolean;
}

/** kuaid 报的 SSH 连接的样子（`SshBrief`）。 */
export interface Brief {
  host: string;
  stage?: number;
  hops?: number;
  connected?: boolean;
  reason?: string;
  lost?: string;
  record?: string;
  route?: unknown[];
  /** 连上的时刻（Unix 秒） */
  since?: number;
}

/** 终端右边的详情面板开着（记在浏览器里，同电脑版） */
export const showDetail = signal(localStorage.getItem("kuai.ssh.detail") !== "0");
showDetail.subscribe((on) => localStorage.setItem("kuai.ssh.detail", on ? "1" : "0"));
/** 窄屏上详情盖在终端上（抽屉）：默认收起，不记 */
export const detailDrawer = signal(false);

/** 终端流最后的一条。 */
export interface Exit {
  exit?: number | null;
  reason?: string | null;
}

/** 这个浏览器看着结束的终端（kuaid 见有人看到了就不留，列表里没了）：照样列、照样画，见 ssh.rs 的 `Ended`。 */
interface Ended {
  key: string;
  term: string;
  name: string;
  brief: Brief;
}

export interface TermPage {
  term: string;
  host: string;
  number: number;
  label: string;
  named: boolean;
  name: string;
  address: string;
  path: string;
  state: TermState;
  reason: string;
  show_reason: boolean;
  lost?: string;
  record?: string;
  /** 自己加的（能「编辑…」） */
  own: boolean;
  way: HostWay;
  graph: GraphRow[];
}

interface Saved {
  id: string;
  op: object;
  moved: boolean;
}

// ---------- 主机页 ----------

/** 发起连接的这台（网页连着的主机）叫什么。 */
export function origin(): string {
  return currentHost();
}

/** 左边选中的：`all`、`recent`、`loose` 或分组的 id。不记（同电脑版，重开从「全部主机」起）。 */
export const scope = signal("all");
export const search = signal("");
/** 只看哪种连接方式（`HostLook.way`）；空的是全部。 */
export const wayPick = signal("");
/** 右边看着详情的主机 */
export const picked = signal<string | null>(null);
/** 分组面板：改哪个分组（新建是空的 id），在谁下面新建 */
export const grouping = signal<{ id: string; parent: string } | null>(null);
/** 收起来的分组（不记，同电脑版） */
export const folded = signal<string[]>([]);

export function setScope(next: string): void {
  scope.value = next;
  search.value = "";
}

/**
 * 点了左边树里的一项（同电脑版 `select_node`）：搜索框清空，选中的分组露出来（各级上级展开）；右边的详情
 * 不动。表单开着时回主机页（没连上的添加由表单离开时收尾）。
 */
export function selectNode(id: string): void {
  if (id !== "all" && id !== "recent" && id !== "loose") reveal(id);
  setScope(id);
}

/** 展开分组 `id` 的各级上级。 */
export function reveal(id: string): void {
  const tree = hostsView.value?.tree ?? [];
  const at = tree.findIndex((row) => row.id === id);
  if (at < 0) return;
  const up: string[] = [];
  for (let index = at - 1, depth = tree[at].depth - 1; index >= 0 && depth >= 0; index--) {
    if (tree[index].depth === depth) {
      up.push(tree[index].id);
      depth--;
    }
  }
  if (up.some((one) => folded.value.includes(one))) folded.value = folded.value.filter((one) => !up.includes(one));
}

export function toggleFold(id: string): void {
  folded.value = folded.value.includes(id) ? folded.value.filter((one) => one !== id) : [...folded.value, id];
}

export const hostsView = computed<HostsView | null>(() => {
  void tick.value;
  void lang.value;
  const host = core();
  return host ? (JSON.parse(host.ssh_hosts(scope.value, search.value, wayPick.value, origin())) as HostsView) : null;
});

/** 各台主机经哪台、上次什么时候连的，按 id。 */
export const hostNotes = computed<Record<string, HostNote>>(() => {
  void tick.value;
  void lang.value;
  const host = core();
  return host ? (JSON.parse(host.ssh_notes(origin(), Date.now() / 1000)) as Record<string, HostNote>) : {};
});

export const ended = signal<Ended[]>([]);

/**
 * 开着的文件、网页视图。终端在主机上，关了页面还在；这两种跟着这个页面。默认是终端的主机只有网页视图记在这里
 * （它的文件跟着终端）。
 */
export interface OpenView {
  host: string;
  view: "files" | "web";
  state: TermState;
  reason: string;
  /** 正在连接时插件报的进度 */
  note?: string;
  /** 网页视图：换票用的 `view`，开在主机的哪里（端口是 0 就是没了，画面留着） */
  web?: { view: string; port: number; path: string };
  /** 连上的时刻（Unix 秒） */
  since?: number;
  /** 页面重新打开过、和主机断过：看着它时再打开一次 */
  idle?: boolean;
}

const VIEWS = keyed("kuai.ssh.views");
function savedViews(): OpenView[] {
  try {
    const saved = JSON.parse(sessionStorage.getItem(VIEWS) ?? "[]") as [string, OpenView["view"]][];
    return saved.map(([host, view]) => ({ host, view, state: "lost", reason: "", idle: true }));
  } catch {
    return [];
  }
}
export const views = signal<OpenView[]>(savedViews());
views.subscribe((now) => sessionStorage.setItem(VIEWS, JSON.stringify(now.map(({ host, view }) => [host, view]))));

/** 左栏的终端和打开着的视图，按主机分。 */
export const termHosts = computed<TermHost[]>(() => {
  void tick.value;
  void lang.value;
  const host = core();
  if (!host) return [];
  // 和主机断着的时候不知道还连没连着
  const live = link.value.phase === "live";
  const open = views.value.map(({ host, view, state, reason }) => ({ host, view, state: live ? state : "unknown", reason }));
  return JSON.parse(host.ssh_terms(JSON.stringify(ended.value), JSON.stringify(open))) as TermHost[];
});

/**
 * 一个终端的流结束了（开连接的、终端页接着的）：远程的 shell 自己正常退出的不留（同电脑版），连不上、断了的
 * 记下。`brief` 是它最后报的样子。返回是不是正常退出。
 */
export function streamEnded(key: string, term: string, name: string, brief: Brief | null, exit: Exit): boolean {
  if (closing.has(term)) return true;
  const connected = brief?.connected ?? false;
  const why = exit.reason || brief?.reason || "";
  if (connected && !why && exit.exit != null && exit.exit !== 255) {
    forgetEnd(key);
    return true;
  }
  const gone: Ended = { key, term, name, brief: { ...(brief ?? { host: "" }), ...(why ? { reason: why } : {}) } };
  ended.value = [...ended.value.filter((one) => one.key !== key), gone];
  return false;
}

export function forgetEnd(key: string): void {
  if (ended.value.some((one) => one.key === key)) ended.value = ended.value.filter((one) => one.key !== key);
}

/** 正在由这里结束的终端：收到的退出码不算断线 */
const closing = new Set<string>();

/** 分组表单里「连接路径」的选项：上级是 `parent`，现在固定的是 `current`。 */
export function groupRoutes(parent: string, current: string): RouteChoice[] {
  const text = core()?.ssh_group_routes(parent, current, origin());
  return text ? (JSON.parse(text) as RouteChoice[]) : [];
}

export function detail(id: string): Detail | null {
  const text = core()?.ssh_detail(id, origin(), Date.now() / 1000, JSON.stringify(storedOf(id)));
  return text ? (JSON.parse(text) as Detail) : null;
}

/** 主机 `id`（自动列出的也认）的名字、地址、颜色、怎么连；没有这台是 null。 */
export function headOf(id: string): HostHead | null {
  void tick.value;
  void lang.value;
  const text = core()?.ssh_head(id);
  return text ? (JSON.parse(text) as HostHead) : null;
}

/** 终端页：会话名 `key`。 */
export function termPage(key: string): TermPage | null {
  void tick.value;
  const text = core()?.ssh_page(key, origin(), JSON.stringify(ended.value));
  return text ? (JSON.parse(text) as TermPage) : null;
}

/** 主机叫什么（只要名称的地方用）。 */
export function hostName(id: string): string {
  return sshName(id) ?? id;
}

/** 主机 `host` 第 `n` 个终端的网址，或它的文件、网页。 */
export function termPath(host: string, n: number, view: ViewId = "terminal"): string {
  return `/ssh/t/${encodeURIComponent(host)}/${n}${view === "terminal" ? "" : `/${view}`}`;
}

/** 左栏那一行的网址。 */
export function rowPath(row: TermRow): string {
  return termPath(row.host, row.number, row.view);
}

/** 新 id 用的：现在的毫秒数，和一个随机数（各台同时新建不撞号）。 */
function stamp(): [number, number] {
  return [Date.now(), Math.floor(Math.random() * 0x10000)];
}

export function apply(ops: object[]): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

/** 主机存着的密码、口令：有没有、写成引用的取自哪条；内容要看时再读（`showSecret`）。 */
interface Kept {
  /** 存着的主机 */
  items: string[];
  /** 插件连的主机：存着哪几格 */
  fields?: Record<string, string[]>;
  /** 写成引用的，按主机、按格（SSH 的格是空串） */
  refs?: Record<string, Record<string, SecretRef>>;
}
const kept = signal<Kept>({ items: [] });
export const secrets = computed(() => kept.value.items);
/** 重新读过一次就换一个 */
export const secretsTurn = computed(() => kept.value);

/** 主机 `id` 存着的（核心的 `remote::Stored`）。 */
export function storedOf(id: string): { fields: string[]; refs: Record<string, SecretRef> } {
  const fields = kept.value.fields?.[id] ?? [];
  // SSH 主机自己的那格是空串
  return { fields: kept.value.items.includes(id) ? [...fields, ""] : fields, refs: kept.value.refs?.[id] ?? {} };
}

/** 主机 `id` 存着的密码、口令原文（插件连的主机的那一格 `field`）：点了「显示」「复制」才读。 */
export async function showSecret(id: string, field: string): Promise<string> {
  return (await call<{ secret: string }>("ssh.secret.show", { host: id, field })).secret;
}

export async function loadSecrets(): Promise<void> {
  try {
    kept.value = await call<Kept>("ssh.secret.list");
  } catch {
    // 读不到：表单里按没存过写提示
  }
}

// ---------- 终端 ----------

/** 正在开、列表里还没有的终端：会话名 → 出的错（还在开是 null）。 */
export const opening = signal<Record<string, string | null>>({});
/** 正在开的终端的取消（会话名 → 放下这条流、结束已经有的会话） */
const cancels = new Map<string, () => void>();

/** 「取消」还没进列表的终端：不连了，到 `to`（主机页，或这台主机默认的视图）。 */
export function cancelOpening(key: string, to = "/ssh"): void {
  cancels.get(key)?.();
  setOpening(key, undefined);
  go(to, true);
}

function setOpening(key: string, error: string | null | undefined): void {
  const next = { ...opening.value };
  if (error === undefined) delete next[key];
  else next[key] = error;
  opening.value = next;
}

/** 列表里有了：不再算正在开。 */
export function opened(key: string): void {
  if (key in opening.value) setOpening(key, undefined);
}

/** 主机 `host` 第 `n` 个终端的会话名。 */
export function keyOf(host: string, n: number): string {
  return ssh_key(host, n);
}

/** 等 kuaid 问密码、确认主机密钥最多这么久：问的跟着开连接的那条流，登录上、出错以后才放下 */
const ASK_WAIT = 10 * 60 * 1000;

/**
 * 由这台主机连 SSH 主机 `host`，会话名用它的第 `n` 个，转到这个终端（`show` 为 false 时不转，添加主机页
 * 在页里看连到哪了）。画面由终端页另外接上；这条流留到登录上、出错或结束，期间 kuaid 问的密码、主机密钥
 * 跟着它来。`name`：重新连接时接着用原来起的名字。
 */
export function startSsh(host: string, n: number, dir?: string, name?: string, show = true): void {
  const key = keyOf(host, n);
  if (show) go(termPath(host, n));
  const live = connection();
  if (!live) {
    setOpening(key, t("主机未连接"));
    return;
  }
  setOpening(key, null);
  forgetEnd(key);
  const { cols, rows } = termSize();
  let timer = 0;
  let dropped = false;
  let term = "";
  let last: Brief | null = null;
  const stream = live.stream("ssh.open", { host, key, cols, rows, quiet: true, ...(dir ? { dir } : {}) }, (head) => {
    const got = head.result as { term?: string; ssh?: Brief } | undefined;
    if (got?.term && !term && name) void call("session.set", { id: got.term, name }).catch(() => undefined);
    if (got?.term) term = got.term;
    if (got?.ssh) last = got.ssh;
    if (got?.ssh?.connected) drop();
  });
  // 登录上了就放下：画面由终端页接着，之后的退出码由它收
  const drop = () => {
    window.clearTimeout(timer);
    askTargets.delete(stream.id);
    if (dropped) return;
    dropped = true;
    stream.cancel();
  };
  askTargets.set(stream.id, host);
  timer = window.setTimeout(drop, ASK_WAIT);
  cancels.set(key, () => {
    drop();
    if (term) void call("session.close", { id: term }).catch(() => undefined);
  });
  stream.done.then(
    ({ head }) => {
      cancels.delete(key);
      const was = dropped;
      drop();
      if (!was) streamEnded(key, term, "", last, (head.result ?? {}) as Exit);
      setOpening(key, undefined);
    },
    (err: unknown) => {
      cancels.delete(key);
      const was = dropped;
      drop();
      if (!was) setOpening(key, reason(err));
    },
  );
}

/** 主机 `id` 的终端里空着的最小序号。 */
function freeNumber(id: string): number {
  const used = new Set(termHosts.value.find((one) => one.id === id)?.terms.map((row) => row.number));
  let n = 1;
  while (used.has(n)) n += 1;
  return n;
}

const stopped = (row: TermRow) => row.state === "failed" || row.state === "lost";

/** 主机默认打开哪种视图；没有这台、打不开的当终端。 */
export function firstView(way?: HostWay): ViewId {
  return way?.views[0]?.id ?? "terminal";
}

/** 主机 `id` 默认开成终端：能再开几个、并排、运行快捷命令。 */
export function opensTerm(id: string): boolean {
  const way = headOf(id)?.way;
  return !!way && !way.missing && !way.refuse && firstView(way) === "terminal";
}

/** 还没开着的主机 `id`：照默认的视图打开。缺插件、打不开的不动，回 false。 */
function openHost(id: string, show: boolean): boolean {
  const way = headOf(id)?.way;
  if (way && (way.missing || way.refuse)) return false;
  const view = firstView(way);
  if (view === "terminal") startSsh(id, freeNumber(id), undefined, undefined, show);
  else openView(id, view, show);
  return true;
}

/** 「连接」「打开」（同电脑版 `connect_host`）：开着的显示头一个（没连上、断开了的再连一次），没有就新开。缺插件的
 * 去安装、启用。 */
export function connectHost(id: string): void {
  const first = termHosts.value.find((one) => one.id === id)?.terms[0];
  if (first) {
    if (stopped(first)) void reopen(first);
    else go(rowPath(first));
    return;
  }
  if (openHost(id, true)) return;
  const way = headOf(id)?.way;
  if (way?.missing) void mend(way);
  else if (way?.refuse) say({ text: way.refuse, info: true });
}

/** 「重新连接」「重试」：没连上的、断开了的再来一次。 */
export async function reopen(row: TermRow): Promise<void> {
  if (row.view === "terminal") await reconnect(row);
  else openView(row.host, row.view);
}

// ---------- 缺插件 ----------

/** 缺插件的主机写什么、按钮做什么（核心的 `RemoteLack`）。 */
export interface Lack {
  /** 空的：刚启用，马上就能用了 */
  text: string;
  /** `install`：到插件库；`enable`：弹启用前的确认框；空的没有按钮 */
  action: "install" | "enable" | "";
  button: string;
}

/** 连接方式 `way` 缺插件的；插件列表还没读到时先不给按钮（没装还是停用了还不知道）。 */
export function lackOf(way: HostWay): Lack {
  void lang.value;
  const name = way.missing;
  if (!pluginsRaw.value) return { text: tf("需要插件「{name}」", { name }), action: "", button: "" };
  return JSON.parse(plugin_lack(pluginsRaw.value, "connect", name, way.id)) as Lack;
}

/** 「安装插件…」「启用插件」。 */
export async function mend(way: HostWay): Promise<void> {
  await loadPlugins();
  const { action } = lackOf(way);
  if (action === "install") go(introUrl("store", way.missing));
  else if (action === "enable") pluginDialog("enable", way.missing);
}

// ---------- 文件、网页视图 ----------

/** `plugin.connect.open` 的一块 */
interface ViewNow {
  view: string;
  web: { port: number; path: string };
  state: "up" | "down";
  text?: string;
  progress?: { text?: string };
}

/** 开着的视图的那条流：放下就是关 */
const streams = new Map<string, () => void>();

export function viewOf(host: string, view: ViewId): OpenView | undefined {
  return views.value.find((one) => one.host === host && one.view === view);
}

/** 改开着的一个视图；已经关了的不动。 */
function setView(host: string, view: OpenView["view"], patch: Partial<OpenView>): void {
  if (!viewOf(host, view)) return;
  views.value = views.value.map((one) => (one.host === host && one.view === view ? { ...one, ...patch } : one));
}

/** 视图的连接没了：网页的画面留着，端口记成 0。 */
function goneView(host: string, view: OpenView["view"], patch: Partial<OpenView>): void {
  const web = viewOf(host, view)?.web;
  setView(host, view, { note: undefined, ...(web ? { web: { ...web, port: 0 } } : {}), ...patch });
}

/**
 * 打开主机 `host` 的文件、网页视图，转到它（`show` 为 false 时不转）；开着的重新打开。网页视图的那条流一直留着，
 * 期间插件要问的跟着它来。文件不用一直连着：先列一次试通不通，之后由文件栏自己列。
 */
export function openView(host: string, view: OpenView["view"], show = true): void {
  if (show) go(termPath(host, 1, view));
  const key = `${view} ${host}`;
  streams.get(key)?.();
  const others = views.value.filter((one) => one.host !== host || one.view !== view);
  views.value = [...others, { host, view, state: "connecting", reason: "" }];
  const live = connection();
  if (!live) return setView(host, view, { state: "failed", reason: t("主机未连接") });
  let [dropped, was] = [false, false];
  const heard = (got: ViewNow) => {
    if (dropped) return;
    if (got.progress) return setView(host, view, { note: got.progress.text });
    const up = got.state === "up" && got.web.port !== 0;
    if (up) askTargets.delete(stream.id);
    const since = up ? (viewOf(host, view)?.since ?? now()) : undefined;
    was = true;
    setView(host, view, { state: up ? "connected" : "lost", reason: got.text ?? "", note: undefined, since, web: { view: got.view, ...got.web } });
  };
  const stream =
    view === "files"
      ? live.stream("sftp.list", { host, path: "" }, () => undefined)
      : live.stream("plugin.connect.open", { host, progress: true }, (head) => heard(head.result as ViewNow));
  askTargets.set(stream.id, host);
  const drop = () => {
    dropped = true;
    streams.delete(key);
    askTargets.delete(stream.id);
    stream.cancel();
  };
  streams.set(key, drop);
  const end = (patch: Partial<OpenView>) => {
    if (dropped) return;
    streams.delete(key);
    askTargets.delete(stream.id);
    goneView(host, view, patch);
  };
  stream.done.then(
    () => end(view === "files" ? { state: "connected", since: now() } : { state: "lost" }),
    (err: unknown) => {
      if (err instanceof Disconnected) end({ state: "lost", reason: "", idle: true });
      else end({ state: was ? "lost" : "failed", reason: reason(err) });
    },
  );
}

/** 现在（Unix 秒）。 */
function now(): number {
  return Math.floor(Date.now() / 1000);
}

/** 顶栏上换视图：换到终端、还没有终端的先开一个。 */
export function switchView(host: string, n: number, view: ViewId): void {
  const key = keyOf(host, n);
  if (view === "terminal" && !termPage(key) && !(key in opening.value)) startSsh(host, n, undefined, undefined, false);
  go(termPath(host, n, view), true);
}

/** 主机 `host` 开着的文件、网页都关了。 */
function dropViews(host: string): void {
  const mine = views.value.filter((one) => one.host === host);
  if (mine.length === 0) return;
  for (const { view } of mine) streams.get(`${view} ${host}`)?.();
  views.value = views.value.filter((one) => one.host !== host);
}

// 主机在别处移除了：它开着的视图跟着关。自动列出的（编号带点）先等它的来源列出来，不关
effect(() => {
  void tick.value;
  const host = core();
  if (link.value.phase !== "live" || !host?.has_store()) return;
  for (const one of views.value) if (!one.host.includes(".") && !host.ssh_head(one.host)) dropViews(one.host);
});

/** 「关闭连接」（默认不是终端的主机，左栏只占一行）：连同它的终端。先离开它的页面：页面见视图没了会再打开。 */
export async function closeRow(row: Pick<TermRow, "term" | "host" | "number">): Promise<void> {
  leave(row);
  dropViews(row.host);
  forgetEnd(keyOf(row.host, row.number));
  if (!row.term || !listedTerm(row.term)) return;
  closing.add(row.term);
  await attempt(() => call("session.close", { id: row.term }));
}

/** 左栏的这一行是一个终端（「结束终端」）；不然是一条连接（「关闭连接」）。 */
export function isTerm(row: Pick<TermRow, "host" | "view">): boolean {
  return row.view === "terminal" && manyOf(row.host);
}

/** 左栏一行上的 ×、菜单里的那一项。 */
export function endRow(row: TermRow, name: string): Promise<void> {
  return isTerm(row) ? endTerm(row, name) : closeRow(row);
}

/** 关掉开着的文件、网页：主机默认是终端、还有终端的回到终端，别的连同它的终端一起关。 */
export async function closeView(host: string, n: number): Promise<void> {
  const row = rowOf(keyOf(host, n));
  if (!row || !isTerm(row)) return closeRow(row ?? { term: "", host, number: n });
  go(termPath(host, n), true);
  dropViews(host);
}

/** 终端连到一半「取消」：默认不是终端的主机回到它默认的视图，别的同结束。 */
export async function cancelTerm(row: TermRow, name: string): Promise<void> {
  if (manyOf(row.host)) return endTerm(row, name);
  go(termPath(row.host, 1, firstView(headOf(row.host)?.way)), true);
  forgetEnd(keyOf(row.host, row.number));
  if (!row.term || !listedTerm(row.term)) return;
  closing.add(row.term);
  await attempt(() => call("session.close", { id: row.term }));
}

/** 主机的终端能再开几个：默认是终端的（不认得的主机也是，只剩终端还在）。 */
export function manyOf(host: string): boolean {
  return termHosts.value.find((one) => one.id === host)?.many ?? opensTerm(host);
}

// ---------- 并排、多选（同电脑版 fr-ssh/src/ssh/split.rs） ----------

/** 用左栏的 ↑↓ 换的终端：打开时不抢焦点，焦点留在左栏（Enter、→ 才进去） */
export const side = { keep: false };

/** 最多并排几个 */
export const SPLIT_MAX = 4;
/** 并排着的几个终端（会话名），左栏选了其中一个时右边是并排的样子；不到两个是没在并排 */
export const split = signal<string[]>([]);
/** 「同时输入」：在一个里敲的字也送进其余几个 */
export const broadcast = signal(false);
/** 主机页按住 Ctrl 多选的几台 */
export const picks = signal<string[]>([]);

/** 会话名 `key` 的那一行（左栏里的）。 */
export function rowOf(key: string): TermRow | null {
  for (const host of termHosts.value) {
    const row = host.terms.find((one) => keyOf(one.host, one.number) === key);
    if (row) return row;
  }
  return null;
}

/** 右边现在是不是并排着：显示着的 `shown` 在并排的那几个里。 */
export function splitting(shown: string): boolean {
  return split.value.length >= 2 && split.value.includes(shown);
}

/** 把终端 `key` 和眼前的 `shown` 排在一起；已经在并排里的拿出来。回之后该显示哪个。 */
export function toggleSplit(shown: string, key: string): string {
  if (splitting(shown) && split.value.includes(key)) {
    const beside = unsplit(key);
    return shown === key ? (beside ?? shown) : shown;
  }
  // 眼前这个不在并排里：从它开始另排
  let next = splitting(shown) ? [...split.value] : [shown];
  if (!splitting(shown)) broadcast.value = false;
  if (next.length < SPLIT_MAX && !next.includes(key)) next.push(key);
  if (next.length < 2) next = [];
  split.value = next;
  return shown;
}

/** 终端 `key` 不在并排里了（移出、结束了）。回它旁边的那个；剩下不到两个就不算并排了。 */
export function unsplit(key: string): string | null {
  const at = split.value.indexOf(key);
  if (at < 0) return null;
  const next = split.value.filter((one) => one !== key);
  const beside = next[at] ?? next.at(-1) ?? null;
  if (next.length < 2) {
    split.value = [];
    broadcast.value = false;
  } else split.value = next;
  return beside;
}

export function endSplit(): void {
  split.value = [];
  broadcast.value = false;
}

/** 主机 `id` 打开着的头一个连到哪了（正在开、还没进列表的也算）；没开着是 null。 */
export function stateOf(id: string): { state: TermState; reason: string } | null {
  const first = termHosts.value.find((one) => one.id === id)?.terms[0];
  const asked = opening.value[keyOf(id, 1)];
  if (typeof asked === "string") return { state: "failed", reason: asked };
  if (first) return { state: first.state, reason: first.reason };
  return asked === null ? { state: "connecting", reason: "" } : null;
}

/** 主机 `id` 打开着的头一个（没有就照默认的打开，不转过去）；连不上、断开了的再连一次。回它的序号。 */
export function wakeHost(id: string): number {
  const first = termHosts.value.find((one) => one.id === id)?.terms[0];
  if (!first) {
    openHost(id, false);
    return 1;
  }
  if (stopped(first) && first.view !== "terminal") openView(id, first.view, false);
  else if (stopped(first)) {
    void (async () => {
      if (first.term && listedTerm(first.term)) {
        closing.add(first.term);
        await call("session.close", { id: first.term }).catch(() => undefined);
      }
      startSsh(first.host, first.number, undefined, first.named ? first.label : undefined, false);
    })();
  }
  return first.number;
}

/** 「并排打开」：选的各台的第一个终端排在一起（没有的开一个）。不开成终端的不算。 */
export function openBeside(ids: string[]): void {
  const opened = ids
    .filter(opensTerm)
    .slice(0, SPLIT_MAX)
    .map((id) => [id, wakeHost(id)] as const);
  if (opened.length === 0) return;
  split.value = opened.length >= 2 ? opened.map(([id, n]) => keyOf(id, n)) : [];
  broadcast.value = false;
  picks.value = [];
  go(termPath(opened[0][0], opened[0][1]));
}

/** 「全部连接」：选的各台都连上，留在主机页。缺插件的跳过。 */
export function connectAll(ids: string[]): void {
  for (const id of ids) wakeHost(id);
}

/** 按住 Ctrl 点卡片：加进多选，已经选了的去掉。选了两台以上右边是多选的面板。 */
export function togglePick(id: string): void {
  // 头一回：正看着详情的那台也算上
  let next = picks.value.length === 0 && picked.value ? [picked.value] : [...picks.value];
  next = next.includes(id) ? next.filter((one) => one !== id) : [...next, id];
  // 只剩一台：看它的详情
  picked.value = next.at(-1) ?? null;
  picks.value = next.length >= 2 ? next : [];
  grouping.value = null;
}

/** 各台里能运行命令的那个终端（第一个连着的）。 */
export function liveTerms(ids: string[]): string[] {
  return termHosts.value
    .filter((host) => ids.includes(host.id))
    .flatMap((host) => host.terms.find((row) => row.view === "terminal" && row.state === "connected")?.term ?? []);
}

/** 「新建终端」：再开一个。 */
export function newTerminal(id: string, dir?: string): void {
  startSsh(id, freeNumber(id), dir);
}

/** 「重新连接」「重试」：结束的那个先忘掉（不然按名字开是接上它），再用同一个名字连。 */
export async function reconnect(row: Pick<TermRow, "term" | "host" | "number"> & Partial<Pick<TermRow, "named" | "label">>): Promise<void> {
  if (row.term && listedTerm(row.term)) {
    closing.add(row.term);
    await call("session.close", { id: row.term }).catch(() => undefined);
  }
  startSsh(row.host, row.number, undefined, row.named ? row.label : undefined);
}

/** 添加主机页的「连接」「重新连接」：连刚存下的 `id`，不转过去；上次没连上的终端先结束。 */
export async function probeHost(id: string, view: ViewId = "terminal"): Promise<void> {
  if (view !== "terminal") return openView(id, view, false);
  const row = termHosts.value.find((one) => one.id === id)?.terms.find((one) => one.number === 1);
  if (row?.term && listedTerm(row.term)) {
    closing.add(row.term);
    await call("session.close", { id: row.term }).catch(() => undefined);
  }
  startSsh(id, 1, undefined, undefined, false);
}

/** kuaid 的列表里还有这个会话。 */
function listedTerm(term: string): boolean {
  return core()?.session(term) != null;
}

/** 「结束终端」：连着的先问一句。结束后到同一台的另一个终端，没有就回主机页。 */
export async function endTerm(row: TermRow, hostName: string): Promise<void> {
  if (row.state === "connected") {
    const plugged = headOf(row.host)?.way.id;
    const ok = await confirm({
      title: t("结束终端？"),
      body: tf(plugged ? tk("将断开与 {host} 的连接，终止「{name}」中的程序。此操作无法撤销。") : tk("将断开与 {host} 的 SSH 连接，终止「{name}」中的程序。此操作无法撤销。"), {
        host: hostName,
        name: row.label,
      }),
      action: t("结束"),
      danger: true,
    });
    if (!ok) return;
  }
  forgetEnd(keyOf(row.host, row.number));
  if (row.term && listedTerm(row.term)) {
    closing.add(row.term);
    if (!(await attempt(() => call("session.close", { id: row.term })))) return;
  }
  // 最后一个终端结束了：它的网页一起关
  const rest = termHosts.value.find((one) => one.id === row.host)?.terms.filter((one) => one.number !== row.number);
  leave(row);
  if (!rest?.length) dropViews(row.host);
}

/** 这一行没了：到同一台的另一个，没有就到别的，都没有回主机页。 */
export function leave(row: Pick<TermRow, "host" | "number">): void {
  // 看着的是别的：不跳（同电脑版，只有结束看着的那个才重选）
  const now = route.value;
  const here =
    now.page === "ssh" && (now.view === "term" || now.view === "files" || now.view === "web") && now.host === row.host && (now.n ?? 1) === row.number;
  // 并排着的：拿出来，转到旁边那个
  const beside = unsplit(keyOf(row.host, row.number));
  const at = beside ? rowOf(beside) : null;
  if (at) {
    if (here) go(termPath(at.host, at.number), true);
    return;
  }
  if (!here) return;
  const all = termHosts.value.flatMap((one) => one.terms).filter((other) => other.host !== row.host || other.number !== row.number);
  const next = all.find((other) => other.host === row.host) ?? all[0];
  go(next ? rowPath(next) : "/ssh", true);
}

export async function renameTerm(row: TermRow): Promise<void> {
  const name = await input({
    title: t("重命名终端"),
    label: t("留空使用默认名称"),
    value: row.named ? row.label : "",
    action: t("重命名"),
  });
  if (name == null) return;
  await attempt(() => call("session.set", { id: row.term, name: name.trim() }));
}

/** 「记录输出」：输出写进这台主机上的一个文件。停下时说文件在哪。 */
export async function toggleRecord(row: TermRow): Promise<void> {
  const was = row.record;
  try {
    await call("term.record", { term: row.term, on: !was });
    if (was) say({ text: tf("输出已保存到 {path}", { path: was }), info: true, action: { label: t("复制路径"), run: () => void copyText(was) } });
  } catch (err) {
    fail(tf("无法记录输出：{err}", { err: reason(err) }));
  }
}

// ---------- 主机 ----------

/** 搜索框里按回车：`用户名@主机地址` 直接连（表里没有的先存一台）；只筛出一台时连它。 */
export async function searchEnter(): Promise<void> {
  const host = core();
  const text = search.value.trim();
  if (!host || !text) return;
  const [millis, salt] = stamp();
  const direct = host.ssh_direct(text, millis, salt);
  if (direct) {
    const { id, op } = JSON.parse(direct) as { id: string; op: object | null };
    if (op && !(await apply([op]))) return;
    search.value = "";
    connectHost(id);
    return;
  }
  const hosts = hostsView.value?.sections.flatMap((section) => section.hosts) ?? [];
  if (hosts.length === 1) {
    search.value = "";
    connectHost(hosts[0].id);
  }
}

export function formView(id: string, group: string): FormView | null {
  const host = core();
  return host ? (JSON.parse(host.ssh_form(id, group, currentHost())) as FormView) : null;
}

/** 选了分组 `group`、连接路径 `route` 时，用户名、密钥、跳板机、连接路径留空用什么；`id` 是改的那台。 */
export function hints(group: string, id: string, route: string): Hints {
  const text = core()?.ssh_hints(group, id, route, currentHost());
  return text ? (JSON.parse(text) as Hints) : { user: "", key: "", jump: "", key_id: "", jump_id: "", routes: [] };
}

/** 地址拆成用户名、主机、端口（同 fr-core `Target::parse`）：用户名以最后一个 @ 为界，方括号里的是 IPv6，只有一个冒号、后面全是数字才是端口。 */
function parseTarget(text: string): { user: string; host: string; port: string } {
  let rest = text.trim();
  if (rest.startsWith("ssh://")) rest = rest.slice(6).replace(/\/+$/, "");
  const at = rest.lastIndexOf("@");
  const user = at >= 0 ? rest.slice(0, at) : "";
  rest = at >= 0 ? rest.slice(at + 1) : rest;
  const bracket = rest.startsWith("[") ? rest.indexOf("]") : -1;
  if (bracket > 0) {
    const tail = rest.slice(bracket + 1);
    return { user, host: rest.slice(1, bracket), port: tail.startsWith(":") ? tail.slice(1) : "" };
  }
  const colon = rest.lastIndexOf(":");
  if (colon >= 0) {
    const [host, port] = [rest.slice(0, colon), rest.slice(colon + 1)];
    if (!host.includes(":") && /^\d+$/.test(port)) return { user, host, port };
  }
  return { user, host: rest, port: "" };
}

/** 地址里没有解释不了的部分（同 fr-core `Target::well_formed`）。 */
function wellFormed(text: string): boolean {
  let rest = text.trim();
  if (rest.startsWith("ssh://")) rest = rest.slice(6).replace(/\/+$/, "");
  rest = rest.slice(rest.lastIndexOf("@") + 1);
  if (/\s/.test(rest)) return false;
  const port = (value: string) => /^\d+$/.test(value);
  let shape: boolean;
  if (rest.startsWith("[")) {
    const end = rest.indexOf("]");
    const tail = end > 0 ? rest.slice(end + 1) : "x";
    shape = end > 1 && (tail === "" || (tail.startsWith(":") && port(tail.slice(1))));
  } else if (rest.includes("]")) shape = false;
  else {
    const colon = rest.indexOf(":");
    shape = colon < 0 || rest.slice(colon + 1).includes(":") || port(rest.slice(colon + 1));
  }
  // 主机名只认字母、数字和 . - _ :，开头不能是 -（同 `plain_host`）
  const host = parseTarget(text).host;
  return shape && host !== "" && !host.startsWith("-") && /^[\p{L}\p{N}._:-]+$/u.test(host);
}

/**
 * 粘贴进地址格的整串（同电脑版 `split_pasted`）：`用户名@地址:端口`、`ssh -p 端口 用户名@地址` 拆开；
 * 只是一个主机名的、拆不开的是 null。
 */
export function splitPasted(text: string): { user: string; host: string; port: string } | null {
  const trimmed = text.trim();
  let port: string | null = null;
  let destination = trimmed;
  if (trimmed.startsWith("ssh ")) {
    let found: string | null = null;
    const words = trimmed.slice(4).split(/\s+/).filter(Boolean);
    for (let at = 0; at < words.length; at++) {
      const word = words[at];
      if (word === "-p") {
        port = words[++at] ?? null;
        if (port === null) return null;
      } else if (word.startsWith("-p") && /^\d+$/.test(word.slice(2))) port = word.slice(2);
      else if (word.startsWith("-") || found !== null) return null;
      else found = word;
    }
    if (found === null) return null;
    destination = found;
  }
  if (destination === "" || !wellFormed(destination)) return null;
  const target = parseTarget(destination);
  if (port !== null) target.port = port;
  const split = target.user !== "" || target.port !== "" || destination !== trimmed;
  const portOk = target.port === "" || (/^\d+$/.test(target.port) && Number(target.port) > 0 && Number(target.port) < 65536);
  return split && target.host !== "" && portOk ? target : null;
}

export function formStops(form: HostForm): [string, string][] {
  const stops = JSON.parse(core()?.ssh_form_stops(JSON.stringify(form), origin()) ?? "[]") as FormStop[];
  return stops.map((stop) => [stop.name, stop.note]);
}

/**
 * 存表单：主机写进主机表；填了密码（口令）的交给这台主机保存。地址改了、没填新密码的，存着的清掉。
 * 返回主机的 id，或者填得不对的原因（写在表单上）；存不上的另外提示，原因是空的。
 */
/** 存下主机表单；`forget`：点了「清除」，存着的密码、口令删掉。 */
export async function saveHost(
  form: HostForm,
  secret: string,
  forget = false,
  base: HostForm | null = null,
): Promise<{ id: string } | { error: string }> {
  const host = core();
  if (!host) return { error: t("主机未连接") };
  const [millis, salt] = stamp();
  let saved: Saved;
  try {
    saved = JSON.parse(host.ssh_save(JSON.stringify(form), base ? JSON.stringify(base) : "", millis, salt)) as Saved;
  } catch (err) {
    return { error: reason(err) };
  }
  if (!(await apply([saved.op]))) return { error: "" };
  if (secret) {
    try {
      await call("ssh.secret.set", { host: saved.id, secret });
    } catch (err) {
      fail(tf("密码保存失败：{err}。连接时请重新输入。", { err: reason(err) }));
    }
  } else if (forget && secrets.value.includes(saved.id)) {
    await attempt(() => call("ssh.secret.delete", { host: saved.id }));
  } else if (saved.moved && secrets.value.includes(saved.id)) {
    const cleared = await attempt(() => call("ssh.secret.delete", { host: saved.id }));
    if (cleared) say({ text: t("地址已修改，保存的密码已清除。"), info: true });
  }
  void loadSecrets();
  return { id: saved.id };
}

/** 「复制主机」：照它再存一台，打开表单改。 */
export async function duplicateHost(id: string): Promise<void> {
  const [millis, salt] = stamp();
  const text = core()?.ssh_duplicate(id, millis, salt);
  if (!text) return;
  const saved = JSON.parse(text) as Saved;
  if (await apply([saved.op])) {
    picked.value = saved.id;
    go(`/ssh/edit/${encodeURIComponent(saved.id)}`);
  }
}

/** 「移除主机…」：写明经它连的、开着的终端会怎样。存着的密码、开着的终端由主机一并清掉。 */
export async function removeHost(id: string): Promise<void> {
  const host = core();
  const one = headOf(id);
  if (!host || !one) return;
  const lines = [one.address];
  // 直接选它当跳板机的、经分组默认值或别的跳板机间接经过它的（同电脑版 `rerouted_without`）
  const users = JSON.parse(host.ssh_rerouted(id)) as string[];
  if (users.length > 0) {
    lines.push(tf("{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n", { names: users.join(t("、")) }).trim());
  }
  const rows = termHosts.value.find((one) => one.id === id)?.terms ?? [];
  const count = rows.filter((row) => row.view === "terminal").length;
  if (count > 0) lines.push(tf("将结束 {n} 个终端。", { n: count }));
  else if (rows.length > 0) lines.push(t("将断开现有连接。"));
  const ok = await confirm({
    title: tf("移除主机 {name}？", { name: one.name }),
    body: lines.join("\n"),
    action: t("移除主机"),
    danger: true,
  });
  if (ok) await dropHost(id);
}

/** 移除主机，不再问；添加到一半不要了的也用它。它的终端、存着的密码由这台主机一并清掉。 */
export async function dropHost(id: string): Promise<void> {
  if (await apply([{ op: "remove_host", id }])) {
    if (picked.value === id) picked.value = null;
    dropViews(id);
    void loadSecrets();
  }
}

/** 主机表里自己加的一台，原样；`connect` 有的是插件连的。 */
type StoredHost = { id: string; name: string; group?: string; connect?: object } & Record<string, unknown>;

export function storedHosts(): StoredHost[] {
  return (JSON.parse(core()?.store() ?? "{}") as { hosts?: StoredHost[] }).hosts ?? [];
}

/** 只改主机的一项，别的原样（空的是去掉）。 */
async function patchHost(id: string, field: "route" | "group" | "name", value: string | null): Promise<void> {
  const host = storedHosts().find((one) => one.id === id);
  if (!host || (host[field] ?? "") === (value ?? "")) return;
  const next: StoredHost = { ...host, [field]: value };
  if (!value) delete next[field];
  await apply([{ op: "put_host", host: next }]);
}

/** 详情里改了连接路径：马上存（`null` 是不固定）。 */
export function pinRoute(id: string, route: string | null): Promise<void> {
  return patchHost(id, "route", route);
}

/** 手动选系统标志；空的是改回自动识别。 */
export async function markHost(id: string, mark: string): Promise<void> {
  await apply([{ op: "mark_host", id, mark }]);
}

/** 主机拖到分组上（`""` 是未分组）。 */
export function moveHost(id: string, group: string): Promise<void> {
  return patchHost(id, "group", group);
}

/** 「重命名…」：缺插件的主机打不开表单，只能改名称、分组。 */
export async function renameHost(id: string): Promise<void> {
  const host = storedHosts().find((one) => one.id === id);
  if (!host) return;
  const name = await input({ title: t("重命名主机"), label: t("名称"), value: host.name, action: t("重命名") });
  if (name?.trim()) await patchHost(id, "name", name.trim());
}

/** 有文件视图的主机（自动列出的也算）：文件页左右两栏能选的。 */
export function fileHosts(): HostCard[] {
  void tick.value;
  void lang.value;
  const text = core()?.ssh_hosts("all", "", "", origin());
  const all = text ? (JSON.parse(text) as HostsView).sections.flatMap((section) => section.hosts) : [];
  return all.filter((host) => host.way.views.some((view) => view.id === "files"));
}

// ---------- 插件的连接方式 ----------

/** 「添加主机」能选的一种连接方式（核心的 `RemoteWay`）；SSH 的编号、图标是空的，排在最前。 */
export interface RemoteWay {
  id: string;
  name: string;
  icon: string;
  views: WayView[];
  jump: boolean;
}

export function remoteWays(): RemoteWay[] {
  void tick.value;
  void lang.value;
  return JSON.parse(core()?.remote_ways() ?? "[]") as RemoteWay[];
}

/** 插件连的主机的表单（核心的 `RemoteForm`）。 */
export interface PlugForm {
  id: string;
  way: string;
  typed: Typed;
  name: string;
  group: string;
  jump: string;
  note: string;
}

export interface PlugView {
  form: PlugForm;
  /** 连接方式的名字 */
  name: string;
  icon: string;
  cells: FormCell[];
  /** 名称留空时用什么 */
  name_hint: string;
  /** 能选跳板机 */
  jump: boolean;
  /** 有哪几种视图，写成一句 */
  views: string;
  plugin: string;
}

/** 连接方式 `way` 的表单：`id` 是改的那台，空的是新建、放进分组 `group`。插件没了的是 null。 */
export function plugView(way: string, id: string, group: string): PlugView | null {
  void tick.value;
  void lang.value;
  const text = core()?.remote_form(way, id, group, JSON.stringify(storedOf(id)));
  return text ? (JSON.parse(text) as PlugView) : null;
}

/** 存下插件连的主机。密码类写在主机里一起交，由这台主机收走。回主机的 id，或填得不对的原因。 */
export async function savePlug(form: PlugForm, base: PlugForm | null): Promise<{ id: string } | { error: string }> {
  const host = core();
  if (!host) return { error: t("主机未连接") };
  const [millis, salt] = stamp();
  let saved: Saved;
  try {
    const text = host.remote_save(JSON.stringify(form), base ? JSON.stringify(base) : "", JSON.stringify(storedOf(form.id)), millis, salt);
    saved = JSON.parse(text) as Saved;
  } catch (err) {
    return { error: reason(err) };
  }
  try {
    await call("state.apply", { ops: [saved.op] });
  } catch (err) {
    return { error: reason(err) };
  }
  await loadSecrets();
  return { id: saved.id };
}

/** 「测试连接」：照填着的连一次，不存。`done` 是插件说的一句；填得不对的抛原因。 */
export function testPlug(form: PlugForm): { done: Promise<string>; cancel: () => void } {
  const [ask, live] = [core()?.remote_test(JSON.stringify(form), JSON.stringify(storedOf(form.id))), connection()];
  if (!ask || !live) throw new Error(t("主机未连接"));
  const stream = live.stream("plugin.connect.test", JSON.parse(ask) as object, () => undefined);
  // 途中插件要问的写明是哪台：新建的还没有编号，写填着的名称、地址
  askTargets.set(stream.id, form.id || (plugStops(form).at(-1)?.[0] ?? ""));
  const over = () => void askTargets.delete(stream.id);
  const done = stream.done.then(({ head }) => (head.result as { message?: string } | undefined)?.message ?? "");
  done.then(over, over);
  return {
    done,
    cancel: () => {
      over();
      stream.cancel();
    },
  };
}

/** 表单旁边的连接路径。 */
export function plugStops(form: PlugForm): [string, string][] {
  const stops = JSON.parse(core()?.remote_stops(JSON.stringify(form), origin()) ?? "[]") as FormStop[];
  return stops.map((stop) => [stop.name, stop.note]);
}

/** 自动列出的主机 `id` 另存一份，回新的那台；没存上是 null。 */
export async function keepHost(id: string, name: string, group: string): Promise<string | null> {
  const text = core()?.remote_keep(id, name, group, ...stamp());
  if (!text) return null;
  const saved = JSON.parse(text) as Saved;
  return (await apply([saved.op])) ? saved.id : null;
}

// ---------- 分组 ----------

export function groupView(id: string, parent: string): GroupView | null {
  const host = core();
  return host ? (JSON.parse(host.ssh_group_form(id, parent)) as GroupView) : null;
}

/** 存分组；新建的选中它。 */
/** 存下分组表单，回新建的（或改的）分组 id；没存成是 null。`quiet`：不切到它（主机表单里就地新建的）。 */
export async function saveGroup(form: GroupForm, quiet = false): Promise<string | null> {
  const host = core();
  if (!host) return null;
  const [millis, salt] = stamp();
  let saved: [string, object];
  try {
    saved = JSON.parse(host.ssh_group_save(JSON.stringify(form), millis, salt)) as [string, object];
  } catch (err) {
    fail(reason(err));
    return null;
  }
  if (!(await apply([saved[1]]))) return null;
  if (!form.id && !quiet) setScope(saved[0]);
  if (form.parent && folded.value.includes(form.parent)) toggleFold(form.parent);
  return saved[0];
}

/** 「删除分组…」：写明子分组、主机移到哪。 */
export async function removeGroup(id: string): Promise<void> {
  const text = core()?.ssh_group_removal(id);
  if (!text) return;
  const [title, body] = JSON.parse(text) as [string, string];
  const ok = await confirm({ title, body, action: t("删除分组"), danger: true });
  if (!ok) return;
  // 删的是选着的子分组：回到它的上级（同电脑版）
  const tree = hostsView.value?.tree ?? [];
  const at = tree.findIndex((row) => row.id === id);
  const parent = at > 0 ? tree.slice(0, at).reverse().find((row) => row.depth === tree[at].depth - 1)?.id : undefined;
  if (await apply([{ op: "remove_group", id }])) {
    if (scope.value === id) setScope(parent ?? "all");
    if (grouping.value?.id === id) grouping.value = null;
  }
}
