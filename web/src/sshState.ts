// SSH 页：主机、分组、终端的状态和动作。主机表在主机推来的 Store 里，整理由核心做（crates/fr-web/src/ssh.rs），
// 改走 `state.apply`。连接由这台主机的 kuaid 发起；密码、口令只写不读（能存、能删，读不出来）。
import { computed, signal } from "@preact/signals";
import { ssh_key } from "./core/fr_web";
import { lang, t, tf } from "./i18n";
import { askTargets, call, connection, core, go, hostName as currentHost, route, termSize, tick } from "./state";
import { attempt, confirm, fail, input, reason, say } from "./ui";

// ---------- 核心给的 ----------

export interface HostCard {
  id: string;
  name: string;
  address: string;
  color: string;
  live: number;
  route: string;
  pinned: boolean;
  /** 路径标记的提示 */
  tip: string;
}

export interface Section {
  group: string;
  title: string;
  hosts: HostCard[];
}

export interface TreeRow {
  id: string;
  name: string;
  depth: number;
  count: number;
  color: string;
  parent: boolean;
}

export interface HostsView {
  total: number;
  recent: number;
  loose: number;
  tree: TreeRow[];
  sections: Section[];
  direct?: string;
}

export type TermState = "connecting" | "connected" | "failed" | "lost" | "unknown";

export interface TermRow {
  term: string;
  host: string;
  number: number;
  label: string;
  named: boolean;
  state: TermState;
  reason: string;
  record?: string;
}

export interface TermHost {
  id: string;
  name: string;
  color: string;
  terms: TermRow[];
}

export interface RouteChoice {
  value: string | null;
  name: string;
  sub: string;
}

export interface Detail {
  id: string;
  name: string;
  color: string;
  live: number;
  rows: [string, string, string][];
  route: string | null;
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
  /** 上级的颜色；顶层是空的 */
  color: string;
}

export interface GroupView {
  /** `color` 是显示的颜色 */
  form: GroupForm;
  /** 设了自己的颜色 */
  own: boolean;
  parents: GroupChoice[];
  colors: string[];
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
  known: boolean;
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
  return host ? (JSON.parse(host.ssh_hosts(scope.value, search.value, origin())) as HostsView) : null;
});

export const ended = signal<Ended[]>([]);

/** 左栏的终端，按主机分。 */
export const termHosts = computed<TermHost[]>(() => {
  void tick.value;
  void lang.value;
  const host = core();
  return host ? (JSON.parse(host.ssh_terms(JSON.stringify(ended.value))) as TermHost[]) : [];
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
  const text = core()?.ssh_detail(id, origin(), Date.now() / 1000);
  return text ? (JSON.parse(text) as Detail) : null;
}

/** 终端页：会话名 `key`。 */
export function termPage(key: string): TermPage | null {
  void tick.value;
  const text = core()?.ssh_page(key, origin(), JSON.stringify(ended.value));
  return text ? (JSON.parse(text) as TermPage) : null;
}

/** Store 里的主机（只要 id 和名称的地方用）。 */
export function hostName(id: string): string {
  const store = JSON.parse(core()?.store() ?? "{}") as { hosts?: { id: string; name: string }[] };
  return store.hosts?.find((host) => host.id === id)?.name ?? id;
}

/** 主机 `id` 的颜色（所在分组的）。 */
export function hostColor(id: string): string {
  return detail(id)?.color ?? "";
}

export function termPath(host: string, n: number, files = false): string {
  return `/ssh/t/${encodeURIComponent(host)}/${n}${files ? "/files" : ""}`;
}

/** 新 id 用的：现在的毫秒数，和一个随机数（各台同时新建不撞号）。 */
function stamp(): [number, number] {
  return [Date.now(), Math.floor(Math.random() * 0x10000)];
}

export function apply(ops: object[]): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

/** 存着密码、口令的主机（只知道有没有，读不到内容）。 */
export const secrets = signal<string[]>([]);

export async function loadSecrets(): Promise<void> {
  try {
    const got = await call<{ items: string[] }>("ssh.secret.list");
    secrets.value = got.items;
  } catch {
    // 读不到：表单里按没存过写提示
  }
}

// ---------- 终端 ----------

/** 正在开、列表里还没有的终端：会话名 → 出的错（还在开是 null）。 */
export const opening = signal<Record<string, string | null>>({});
/** 正在开的终端的取消（会话名 → 放下这条流、结束已经有的会话） */
const cancels = new Map<string, () => void>();

/** 「取消」还没进列表的终端：不连了，回主机页。 */
export function cancelOpening(key: string): void {
  cancels.get(key)?.();
  setOpening(key, undefined);
  go("/ssh", true);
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
  const stream = live.stream("ssh.open", { host, key, cols, rows, ...(dir ? { dir } : {}) }, (head) => {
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

/** 「连接」「打开终端」（同电脑版 `connect_host`）：开着终端的显示序号最小的那个，它没连上、断开了就再连一次；
 * 没有就新开一个。 */
export function connectHost(id: string): void {
  const first = termHosts.value.find((one) => one.id === id)?.terms[0];
  if (!first) {
    startSsh(id, freeNumber(id));
    return;
  }
  if (first.state === "failed" || first.state === "lost") void reconnect(first);
  else go(termPath(id, first.number));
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

/** 主机 `id` 的第一个终端（没有就新开一个，不转过去）；连不上、断开了的再连一次。回它的序号。 */
export function wakeHost(id: string): number {
  const first = termHosts.value.find((one) => one.id === id)?.terms[0];
  if (!first) {
    startSsh(id, 1, undefined, undefined, false);
    return 1;
  }
  if (first.state === "failed" || first.state === "lost") {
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

/** 「并排打开」：选的各台的第一个终端排在一起（没有的开一个）。 */
export function openBeside(ids: string[]): void {
  const opened = ids.slice(0, SPLIT_MAX).map((id) => [id, wakeHost(id)] as const);
  if (opened.length === 0) return;
  split.value = opened.length >= 2 ? opened.map(([id, n]) => keyOf(id, n)) : [];
  broadcast.value = false;
  picks.value = [];
  go(termPath(opened[0][0], opened[0][1]));
}

/** 「全部连接」：选的各台都连上，留在主机页。 */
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
    .flatMap((host) => host.terms.find((row) => row.state === "connected")?.term ?? []);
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

/** 添加主机页的「连接」「重新连接」：连它的第一个终端，不转过去；上次没连上的先结束。 */
export async function probeHost(id: string): Promise<void> {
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
    const ok = await confirm({
      title: t("结束终端？"),
      body: tf("将断开与 {host} 的 SSH 连接，终止「{name}」中的程序。此操作无法撤销。", {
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
  leave(row);
}

/** 这个终端没了：到同一台的另一个，没有就到别的，都没有回主机页。 */
export function leave(row: Pick<TermRow, "term" | "host"> & Partial<Pick<TermRow, "number">>): void {
  // 看着的是别的终端：不跳（同电脑版，只有结束看着的那个才重选）
  const now = route.value;
  const here =
    now.page === "ssh" && (now.view === "term" || now.view === "files") && now.host === row.host && (row.number === undefined || (now.n ?? 1) === row.number);
  // 并排着的：拿出来，转到旁边那个
  if (row.number !== undefined) {
    const beside = unsplit(keyOf(row.host, row.number));
    const at = beside ? rowOf(beside) : null;
    if (at) {
      if (here) go(termPath(at.host, at.number), true);
      return;
    }
  }
  if (!here) return;
  const all = termHosts.value.flatMap((one) => one.terms).filter((other) => other.term !== row.term);
  const next = all.find((other) => other.host === row.host) ?? all[0];
  go(next ? termPath(next.host, next.number) : "/ssh", true);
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
    if (was) say({ text: tf("输出已保存到 {path}", { path: was }), info: true, action: { label: t("复制路径"), run: () => void navigator.clipboard?.writeText(was) } });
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
  const store = JSON.parse(host?.store() ?? "{}") as {
    hosts?: { id: string; name: string; destination: string }[];
  };
  const one = store.hosts?.find((item) => item.id === id);
  if (!host || !one) return;
  const lines = [one.destination];
  // 直接选它当跳板机的、经分组默认值或别的跳板机间接经过它的（同电脑版 `rerouted_without`）
  const users = JSON.parse(host.ssh_rerouted(id)) as string[];
  if (users.length > 0) {
    lines.push(tf("{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n", { names: users.join(t("、")) }).trim());
  }
  const count = termHosts.value.find((one) => one.id === id)?.terms.length ?? 0;
  if (count > 0) lines.push(tf("将结束 {n} 个终端。", { n: count }));
  const ok = await confirm({
    title: tf("移除主机 {name}？", { name: one.name }),
    body: lines.join("\n"),
    action: t("移除主机"),
    danger: true,
  });
  if (!ok) return;
  if (await apply([{ op: "remove_host", id }])) {
    if (picked.value === id) picked.value = null;
    void loadSecrets();
  }
}

/** 添加到一半不要了：存下的那台移除（连同它开着的终端、存着的密码，由主机一并清掉）。 */
export async function dropHost(id: string): Promise<void> {
  if (await apply([{ op: "remove_host", id }])) {
    if (picked.value === id) picked.value = null;
    void loadSecrets();
  }
}

/** 详情里改了连接路径：马上存（`null` 是不固定）。 */
export async function pinRoute(id: string, route: string | null): Promise<void> {
  const store = JSON.parse(core()?.store() ?? "{}") as { hosts?: ({ id: string } & Record<string, unknown>)[] };
  const host = store.hosts?.find((one) => one.id === id);
  if (!host) return;
  const next = { ...host };
  if (route) next.route = route;
  else delete next.route;
  await apply([{ op: "put_host", host: next }]);
}

/** 主机拖到分组上（`""` 是未分组）。 */
export async function moveHost(id: string, group: string): Promise<void> {
  const store = JSON.parse(core()?.store() ?? "{}") as { hosts?: ({ id: string; group?: string } & Record<string, unknown>)[] };
  const host = store.hosts?.find((one) => one.id === id);
  if (!host || (host.group ?? "") === group) return;
  const next = { ...host };
  if (group) next.group = group;
  else delete next.group;
  await apply([{ op: "put_host", host: next }]);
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
