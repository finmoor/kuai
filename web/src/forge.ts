// 合并请求和检查（怎么配到分支和提交上、隔多久问、写什么，由核心的 `Forges` 算）：跟着打开的仓库换，该问的问
// 主机，收到了交回去重画。「管理此主机 › 托管平台」的清单、三处共用的几个对话框也在这里开。
import { computed, effect, signal } from "@preact/signals";
import { Disconnected } from "./conn";
import { Forges, forge_sites } from "./core/fr_web";
import { current, head, repoPath } from "./gitState";
import type { FormField, FormValues } from "./PluginForm";
import { call, can, connection, generation, keyed, link, machine, route, tick } from "./state";
import { fail, reason } from "./ui";
import { t } from "./i18n";
import { offsetAt } from "./zone";

export type RequestKind = "open" | "draft" | "merged" | "closed";
export type CheckKind = "none" | "pass" | "fail" | "running" | "skipped";
/** 「合并请求」页的一栏 */
export type Tab = "open" | "merged" | "closed";
export const TABS: Tab[] = ["open", "merged", "closed"];

/** 一个远程在哪种平台上（同核心 `ForgeSpot`）。 */
export interface ForgeSpot {
  remote: string;
  host: string;
  web: string;
  /** 不写 `https://` 的 */
  shown: string;
  /** 哪种平台；还没指定的是空的 */
  forge: string;
  name: string;
  /** 「合并请求」的叫法：句子里的、标题里的 */
  request: string;
  heading: string;
  page: boolean;
  checks: boolean;
  create: boolean;
}

/** 一个合并请求（同核心 `RequestLine`）。 */
export interface RequestLine {
  id: string;
  title: string;
  url: string;
  kind: RequestKind;
  state: string;
  source: string;
  target: string;
  head: string;
  author: string;
  updated: number;
  checks: CheckKind;
  checked: string;
  marked: boolean;
  review: string;
  review_tone: "ok" | "warn" | "";
  tip: string;
  current: boolean;
  fork: boolean;
}

export interface CheckLine {
  name: string;
  kind: CheckKind;
  note: string;
  url: string;
}

export interface CheckList {
  kind: CheckKind;
  count: string;
  tip: string;
  items: CheckLine[];
}

export interface ForgeMark {
  request: RequestLine | null;
  checks: CheckKind;
  tip: string;
  commit: string;
}

interface ForgeMarks {
  head: ForgeMark | null;
  branches: Record<string, ForgeMark>;
  remotes: Record<string, ForgeMark>;
  commits: Record<string, ForgeMark>;
}

export interface ForgeNotice {
  icon: string;
  title: string;
  text: string;
  fix: "none" | "pick" | "token" | "plugins" | "retry";
  button: string;
  banner: boolean;
}

export interface ForgeList {
  rows: RequestLine[];
  count: string;
  more: boolean;
  paging: boolean;
  loading: boolean;
  busy: boolean;
  notice: ForgeNotice | null;
  empty: string;
}

export interface ForgeCard {
  request: RequestLine | null;
  commit: string;
  checks: CheckList;
  known: boolean;
  reading: boolean;
  trouble: string;
}

const NONE: ForgeMarks = { head: null, branches: {}, remotes: {}, commits: {} };
/** 页面看得见时隔多久看一眼有没有该问的 */
const BEAT = 10_000;
/** 留着最近几个仓库读到的：换回来不用从头读 */
const KEPT = 6;

const books = new Map<string, Forges>();
/** 读到的、小牌变了就加一。 */
export const ftick = signal(0);

function bookOf(path: string): Forges {
  let book = books.get(path);
  if (!book) {
    book = new Forges(path);
    const picked = localStorage.getItem(pickedKey(path));
    if (picked) book.pick(picked);
  }
  // 最近用的排在最后
  books.delete(path);
  books.set(path, book);
  if (books.size > KEPT) books.delete(books.keys().next().value!);
  return book;
}

/** 打开着的仓库的；主机太旧、还没读到仓库是 null。 */
export function forges(): Forges | null {
  void ftick.value;
  return books.get(repoPath.value) ?? null;
}

/** 该问的都问主机。 */
function pump(path: string): void {
  const live = connection();
  const book = books.get(path);
  if (!book || !live || path !== repoPath.value) return;
  const asks = JSON.parse(book.asks(Date.now())) as { id: number; method: string; params: string }[];
  for (const ask of asks) {
    void live
      .call<unknown>(ask.method, JSON.parse(ask.params))
      .then(
        (got) => book.got(ask.id, JSON.stringify(got), Date.now()),
        (err) => book.failed(ask.id, err instanceof Disconnected ? "" : reason(err), Date.now()),
      )
      .then(() => {
        ftick.value += 1;
        if (live === connection()) pump(path);
      });
  }
  // 「正在读取…」画得出来
  if (asks.length > 0) ftick.value += 1;
}

/** 上次照着配小牌的引用、远程、平台 */
let matched = "";

// 引用、远程、指定的平台变了：小牌重新配，看看有没有该问的
effect(() => {
  void tick.value;
  void generation.value;
  const path = repoPath.value;
  const now = head.value;
  const mine = current();
  if (!mine || !path || !now?.ready || !can("forges") || link.value.phase !== "live") return;
  const seen = JSON.stringify([path, generation.value, now.history, now.branch, now.upstream, mine.web_remotes(machine())]);
  if (seen === matched) return;
  matched = seen;
  const book = bookOf(path);
  book.sync(mine, machine(), Date.now());
  // 不在这个 effect 里跟着自己重跑
  queueMicrotask(() => {
    ftick.value += 1;
    pump(path);
  });
});

/** Git 页看得见时才问 */
function beat(): void {
  if (document.visibilityState === "visible" && route.value.page === "git") pump(repoPath.value);
}
window.setInterval(beat, BEAT);
document.addEventListener("visibilitychange", beat);

/** 改了读到的（换远程、刷新、打开一栏）以后：重画，该问的马上问。 */
function moved(): void {
  ftick.value += 1;
  pump(repoPath.value);
}

export const marks = computed<ForgeMarks>(() => {
  const book = forges();
  return book ? (JSON.parse(book.marks()) as ForgeMarks) : NONE;
});

/** 看的是哪个远程的；没有托管平台是 null。 */
export const spot = computed<ForgeSpot | null>(() => {
  const book = forges();
  return book ? (JSON.parse(book.spot()) as ForgeSpot | null) : null;
});

/** 有合并请求的几个远程。 */
export function spots(): ForgeSpot[] {
  const book = forges();
  return book ? (JSON.parse(book.spots()) as ForgeSpot[]) : [];
}

function pickedKey(path: string): string {
  return keyed(`kuai.git.forge:${path}`);
}

/** 改看远程 `remote` 的，记在这个浏览器里。 */
export function pickRemote(remote: string): void {
  const mine = current();
  const book = forges();
  if (!book || !mine) return;
  localStorage.setItem(pickedKey(repoPath.value), remote);
  book.pick(remote);
  book.sync(mine, machine(), Date.now());
  moved();
}

/** 这一栏的；`filter` 是过滤框里写着的。 */
export function listOf(tab: Tab, filter: string): ForgeList | null {
  const book = forges();
  return book ? (JSON.parse(book.list(tab, filter, Date.now(), offsetAt(Date.now()))) as ForgeList) : null;
}

export function requestOf(id: string): RequestLine | null {
  const book = forges();
  return book ? (JSON.parse(book.request(id)) as RequestLine | null) : null;
}

/** 从 `source`（远程上的名字）到 `target` 打开着的那一个。 */
export function openRequest(source: string, target: string): RequestLine | null {
  const book = forges();
  return book ? (JSON.parse(book.open(source, target)) as RequestLine | null) : null;
}

export function cardOf(commit: string, request: string): ForgeCard | null {
  const book = forges();
  return book ? (JSON.parse(book.card(commit, request)) as ForgeCard) : null;
}

export function showTab(tab: Tab): void {
  forges()?.show(tab, Date.now());
  moved();
}

export function moreOf(tab: Tab): void {
  forges()?.more(tab);
  moved();
}

/** 用户点的刷新、重试。 */
export function refreshRequests(): void {
  forges()?.refresh();
  moved();
}

export function refreshChecks(commit: string): void {
  forges()?.refresh_checks(commit);
  moved();
}

/** 正看着哪个提交的检查；空的是没有。 */
export function focusChecks(commit: string): void {
  forges()?.focus(commit);
  moved();
}

/** 刚创建了一个（`plugin.forge.create` 回的 `request`，原样交给核心）。 */
export function addCreated(request: object): void {
  forges()?.created(JSON.stringify(request), Date.now());
  moved();
}

// ---------- 托管平台 ----------

/** 能选的一种平台（同主机 `forge::Kind`）。 */
export interface ForgeKind {
  key: string;
  name: string;
  plugin?: string;
  request: string;
  features?: string[];
  fields?: FormField[];
}

/** 一个主机名（同主机 `forge::Site`）。 */
export interface ForgeSite {
  host: string;
  forge: string;
  name?: string;
  saved?: boolean;
  values?: FormValues;
  set?: string[];
  repos?: string[];
}

/** `plugin.forge.list` 回的。 */
export interface ForgeBoard {
  kinds: ForgeKind[];
  sites: ForgeSite[];
  /** 答的时候主机上几点，毫秒 */
  now: number;
  /** 这边的钟比主机的快多少，毫秒 */
  ahead: number;
}

/** 「托管平台」页的一行（同核心 `SiteLine`）。 */
export interface SiteLine {
  host: string;
  name: string;
  repos: string[];
  state: string;
  tone: "" | "warn" | "bad" | "mute";
  tip: string;
  fix: ForgeNotice["fix"];
  button: string;
  saved: boolean;
}

/** 读到的清单；还没读过是 null。读到之前留着上次的。 */
export const board = signal<{ now?: ForgeBoard; error?: string } | null>(null);
/** 正在逐个检查登录 */
export const checking = signal(false);

export function siteLines(now: ForgeBoard): SiteLine[] {
  return JSON.parse(forge_sites(JSON.stringify(now), Date.now() - now.ahead)) as SiteLine[];
}

async function ask(method: string, params: object): Promise<ForgeBoard> {
  const got = await call<ForgeBoard>(method, params);
  return { ...got, ahead: Date.now() - got.now };
}

/** 读清单；`check` 先把能登录的都试一次。 */
export async function loadForges(check = false): Promise<ForgeBoard | null> {
  if (link.value.phase !== "live" || !can("forges")) return null;
  if (check) checking.value = true;
  try {
    const now = await ask("plugin.forge.list", { check });
    board.value = { now };
    return now;
  } catch (err) {
    board.value = { now: board.value?.now, error: reason(err) };
    return null;
  } finally {
    if (check) checking.value = false;
  }
}

/** 指定 `host` 是哪种平台、填的值；没做成的抛出。 */
export async function setForge(host: string, forge: string, values: FormValues): Promise<void> {
  board.value = { now: await ask("plugin.forge.set", { host, forge, values }) };
  forges()?.refresh();
  moved();
}

export async function deleteForge(host: string): Promise<void> {
  board.value = { now: await ask("plugin.forge.delete", { host }) };
  forges()?.refresh();
  moved();
}

/** 开着的对话框：添加一个、改 `host` 的、头一次用到时问 `host` 是哪种平台。 */
export interface SiteDialog {
  kind: "add" | "edit" | "ask";
  host: string;
  board: ForgeBoard;
  done?: (forge: string | null) => void;
}
export const siteDialog = signal<SiteDialog | null>(null);

/** 打开一个对话框，等他做完：回指定的平台，取消是 null。 */
export async function openSite(kind: SiteDialog["kind"], host = ""): Promise<string | null> {
  const now = await loadForges();
  if (!now) {
    fail(board.value?.error ?? t("主机未连接"));
    return null;
  }
  return new Promise((done) => (siteDialog.value = { kind, host, board: now, done }));
}
