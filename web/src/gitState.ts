// Git 页的状态：打开着的仓库（订阅主题 `repo`）、选中的文件和它的改动、正在做的写操作。
// 仓库的状态由核心还原（crates/fr-web 的 git.rs），这里管订阅、请求和通知界面重画。
import { computed, signal } from "@preact/signals";
import { Diff, Repo, op_end, path_within } from "./core/fr_web";
import { ApiError, Disconnected, type Stream } from "./conn";
import { t, tf } from "./i18n";
import { call, connection, core, generation, go, keyed, tick, type Call } from "./state";
import { confirm, fail, notice, reason, say } from "./ui";
import { track } from "./gitActivity";
import { Slugs } from "./repoSlug";

// ---------- 这台主机上的仓库 ----------

export interface RepoItem {
  path: string;
  name: string;
  /** 在哪个工作区里；空的是未加入 */
  workspace: string;
  /** 在仓库列表里；假的是开过会话的别的目录 */
  listed: boolean;
}

/** 主机上登记的仓库（工作区里的、打开过的）。 */
export const repos = computed<RepoItem[]>(() => {
  void tick.value;
  const host = core();
  return host ? (JSON.parse(host.repos()) as RepoItem[]).filter((repo) => repo.listed) : [];
});

/** 名单里的这个仓库：Windows 上登记的是反斜杠，git 给的、会话里的是正斜杠，大小写也可能不同。 */
function known(path: string): RepoItem | undefined {
  const all = repos.value;
  return all.find((repo) => repo.path === path) ?? all.find((repo) => path_within(repo.path, path) === "");
}

/** 各台主机的写法分开记，刷新以后还在。 */
const slugs = new Map<string, Slugs>();

function slugsHere(): Slugs {
  const key = keyed("kuai.repo.slugs");
  let mine = slugs.get(key);
  if (!mine) {
    const saved = JSON.parse(sessionStorage.getItem(key) ?? "[]") as [string, string][];
    mine = new Slugs(saved, (list) => sessionStorage.setItem(key, JSON.stringify(list)));
    slugs.set(key, mine);
  }
  return mine;
}

/** 仓库在网址里怎么写，见 [`Slugs`]；名单里没有的写 `:` 加路径。 */
export function slugOf(path: string): string {
  const mine = known(path);
  return mine ? slugsHere().slugOf(repos.value, mine) : `:${path}`;
}

export function pathOf(slug: string): string | null {
  const path = slug.startsWith(":") ? slug.slice(1) : slugsHere().pathOf(repos.value, slug);
  return path === null ? null : (known(path)?.path ?? path);
}

export function nameOf(path: string): string {
  return known(path)?.name ?? path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? path;
}

/** 仓库的地址。 */
export function gitUrl(path: string, rest = ""): string {
  return `/git/${encodeURIComponent(slugOf(path))}${rest}`;
}

// ---------- 核心给的数据 ----------

export interface Counts {
  staged: number;
  unstaged: number;
  untracked: number;
  conflicted: number;
}

export type InProgress = "merge" | "rebase" | "cherry_pick" | "revert";

export interface HeadView {
  ready: boolean;
  label: string;
  /** 顶栏分支按钮上的字（同电脑版） */
  button: string;
  detached: boolean;
  branch?: string;
  head?: string;
  upstream?: string;
  ahead: number;
  behind: number;
  op?: InProgress;
  rebase?: {
    stopped?: string;
    amend?: string;
    step?: [number, number];
    branch?: string;
    orig_head?: string;
    split?: string[];
    moved?: [string, string][];
    curating?: boolean;
  };
  /** 整理停在要拆分的提交上、改动还没放回工作区 */
  split_pending?: boolean;
  counts: Counts;
  changes: number;
  files_truncated?: boolean;
  last?: { time: number; subject: string };
  fetched?: number;
  history: string;
  stash: string;
}

export type Area = "unstaged" | "staged";

export type Kind =
  | "added"
  | "modified"
  | "deleted"
  | "renamed"
  | "copied"
  | "type_changed"
  | "untracked"
  | "conflicted";

export interface FileRow {
  path: string;
  old_path?: string;
  name: string;
  dir: string;
  kind: Kind;
  letter: string;
  submodule?: boolean;
  partial?: boolean;
}

export interface ChangesView {
  unstaged: FileRow[];
  staged: FileRow[];
  unstaged_total: number;
  staged_total: number;
  /** 过滤之前未跟踪的有几个 */
  untracked: number;
  conflicted: number;
  /** 改动的文件太多，只列了前面的：提交框下面写的那句话 */
  truncated?: string;
}

/** 停在一半的合并、变基、挑拣、还原（核心照电脑版写好的句子）。 */
export interface BannerView {
  op: InProgress;
  name: string;
  at?: string;
  step?: string;
  text: string;
  more?: string;
  go: string;
  can_go: boolean;
  can_skip: boolean;
  conflicts: number;
}

export interface Branch {
  name: string;
  target: string;
  current?: boolean;
  upstream?: string;
  ahead?: number;
  behind?: number;
  gone?: boolean;
}

export interface Node {
  name: string;
  full: string;
  children?: Node[];
  branch?: Branch;
  /** 标签树的叶子 */
  tag?: { name: string; target: string };
  count?: number;
}

export interface RemoteNode {
  name: string;
  url?: string;
  head?: string;
  /** 配置里有（没有的只能复制名字） */
  configured: boolean;
  /** 下面（过滤后）有几个远程分支 */
  count: number;
  children: Node[];
}

export interface StashRow {
  selector: string;
  target: string;
  time: number;
  title: string;
  message: string;
}

export interface RefsView {
  branches: Node[];
  remotes: RemoteNode[];
  tags: { name: string; target: string }[];
  stashes: StashRow[];
  submodules: string[];
  worktrees: { path: string; name: string; branch?: string; here: boolean }[];
  /** 标签按 `/` 排成的树 */
  tag_tree: Node[];
  /** 所有本地分支的名字（不过滤） */
  branch_names: string[];
  branch_total: number;
  tag_total: number;
  /** 过滤后的个数 */
  branch_count: number;
  remote_count: number;
}

export interface LineView {
  k: " " | "+" | "-";
  o?: number;
  n?: number;
  t: string;
  m?: [number, number][];
  nonl?: boolean;
}

export interface HunkView {
  range: string;
  section: string;
  changed: number;
  lines: LineView[];
}

export interface FileView {
  path: string;
  old_path?: string;
  status: string;
  binary: boolean;
  submodule: boolean;
  combined: boolean;
  added: number;
  removed: number;
  /** 太大，内容没给：要写的那句话 */
  omitted?: string;
  editable: boolean;
  meta: string[];
  hunks: HunkView[];
}

export interface DiffView {
  files: FileView[];
  truncated: boolean;
}

/** 一次写的结局（核心的 `OpEnd`）。 */
export interface OpEnd {
  ok: boolean;
  data?: Record<string, unknown>;
  title?: string;
  hint?: string;
  detail?: string;
  changed: boolean;
  cancelled: boolean;
  broken: boolean;
  push_unknown: boolean;
  stopped?: InProgress;
  kept_autostash: boolean;
  /** 写完变基停在一半（按清单停下修改、拆分，或改说明被钩子拒绝） */
  paused?: boolean;
  /** 这次操作（活动记录里「查看输出」） */
  op?: string;
}

export interface Operation {
  id: string;
  done?: boolean;
  items: {
    target: string;
    state: string;
    outcome?: string;
    message?: string;
    stderr?: string;
    progress?: string;
    steps?: { command: string; net?: boolean; done?: boolean; code?: number; ms?: number; stdout?: string; stderr?: string; said?: string }[];
  }[];
}

// ---------- 打开着的仓库 ----------

let repo: Repo | null = null;
let feed: Stream | null = null;
let again: number | undefined;
/** 订阅接连失败了几次（重订一次比一次等得久） */
let failures = 0;

/** 打开着哪个仓库（路径）；没开是空的。 */
export const repoPath = signal("");
/** 仓库的数据每变一次加一。自己写完、切回页面时也加：内容变了而改动类型没变的，主机不推。 */
export const rtick = signal(0);
/** 读不了的原因（目录没了、仓库打不开）。 */
export const repoError = signal<string | null>(null);

// ---------- 不是仓库的目录 ----------

/** 打开过的、不是 Git 仓库的目录（会话里点到的、会话开在的，见 openPath.ts）：文件页照用，Git 页给「初始化仓库」，
 *  标签上画文件夹（同电脑版 `RepoView::is_plain`）。 */
const PLAIN = "kuai.plain";
const plainDirs = signal<string[]>(
  (() => {
    try {
      return JSON.parse(sessionStorage.getItem(keyed(PLAIN)) ?? "[]") as string[];
    } catch {
      return [];
    }
  })(),
);

export function isPlain(path: string): boolean {
  return plainDirs.value.includes(path);
}

export function markPlain(path: string, on: boolean): void {
  if (isPlain(path) === on) return;
  plainDirs.value = on ? [...plainDirs.value, path] : plainDirs.value.filter((one) => one !== path);
  sessionStorage.setItem(keyed(PLAIN), JSON.stringify(plainDirs.value));
}

/** 认出来的仓库登记进这台主机的列表（没加入工作区的那一组），回登记的写法；登记不上照样打开。 */
export async function adoptRepo(path: string): Promise<string> {
  try {
    const store = await call<{ repos?: string[] }>("state.apply", { ops: [{ op: "add_repo", path }] });
    return store.repos?.find((one) => path_within(one, path) === "") ?? path;
  } catch (err) {
    console.warn("add_repo", err);
    return path;
  }
}

/** 目录 `dir` 自己就是仓库、列表里还没有的话登记进去（会话开在它里面、刚初始化的）。别的仓库的工作树、列表里的
 *  仓库里面的不登记。 */
export async function recognizeDir(dir: string): Promise<void> {
  if (repos.value.some((one) => path_within(one.path, dir) !== undefined)) return;
  const found = await call<{ root?: string | null; worktree?: boolean }>("repo.locate", { path: dir }).catch(() => null);
  if (found?.root && !found.worktree && path_within(found.root, dir) === "") await adoptRepo(dir);
}

/** 正在初始化 */
export const initing = signal(false);

/** Git 页的「初始化仓库」：在这个目录里 `git init`，成了接着订阅，读到了就是平常的仓库页。 */
export async function initHere(): Promise<void> {
  const path = repoPath.value;
  if (!path || initing.value) return;
  initing.value = true;
  try {
    await call("repo.init", { dir: path });
    if (repoPath.value === path) retryRepo();
  } catch (err) {
    fail(tf("初始化仓库失败：{err}", { err: reason(err) }));
  } finally {
    initing.value = false;
  }
}

function subscribe(path: string): void {
  window.clearTimeout(again);
  feed?.leave();
  feed = null;
  const live = connection();
  if (!live || !repo || repoPath.value !== path) return;
  const mine = repo;
  const what = JSON.parse(mine.subscribe()) as Call;
  const stream = live.stream(what.method, what.params, (head) => {
    if (repo !== mine) return;
    try {
      mine.event(JSON.stringify(head.result));
      repoError.value = null;
      failures = 0;
      rtick.value += 1;
      // 按普通目录打开的成了仓库（点了「初始化仓库」、在终端里 `git init`）
      if (isPlain(path)) {
        markPlain(path, false);
        void recognizeDir(path);
      }
    } catch (err) {
      console.error("repo", err);
    }
  });
  feed = stream;
  stream.done.then(
    () => undefined,
    (err: Error) => {
      if (repo !== mine || feed !== stream) return;
      feed = null;
      if (err instanceof Disconnected) return;
      // 仓库目录删了、换了的说原因，不是仓库的按普通目录显示；过一会儿再订，从 3 秒起每次翻倍，最多等
      // 1 分钟
      again = window.setTimeout(() => subscribe(path), Math.min(3000 * 2 ** failures, 60000));
      failures += 1;
      const told = (plain: boolean) => {
        // 换了仓库、已经重订了
        if (repo !== mine || feed) return;
        repoError.value = plain ? null : reason(err);
        if (!plain || isPlain(path)) return;
        markPlain(path, true);
        // 原来读到的（`.git` 删了的）不算了
        repo = new Repo(path);
        rtick.value += 1;
      };
      call<{ root?: string | null }>("repo.locate", { path }).then(
        (found) => told(!found.root),
        () => told(false),
      );
    },
  );
}

/** 读失败后的「重试」：不等退避，马上重订。 */
export function retryRepo(): void {
  if (!repoPath.value) return;
  repoError.value = null;
  failures = 0;
  subscribe(repoPath.value);
}

/** 打开一个仓库（订阅它）；返回的函数是关掉。连接重新接上时再调一次。 */
export function openRepo(path: string): () => void {
  if (repoPath.value !== path || !repo) {
    feed?.leave();
    feed = null;
    repo = new Repo(path);
    repoPath.value = path;
    repoError.value = null;
    failures = 0;
    selected.value = null;
    diff.value = null;
    rtick.value += 1;
  }
  subscribe(path);
  // 切回页面：请主机重读一遍（监听不到的也读得到），看着的改动跟着重读
  const back = () => {
    if (document.visibilityState !== "visible" || repoPath.value !== path) return;
    // 不是仓库的：看看是不是初始化过了
    if (isPlain(path)) return retryRepo();
    connection()?.call("repo.refresh", { repo: path }).then(
      () => (rtick.value += 1),
      () => undefined,
    );
  };
  document.addEventListener("visibilitychange", back);
  window.addEventListener("focus", back);
  return () => {
    document.removeEventListener("visibilitychange", back);
    window.removeEventListener("focus", back);
    window.clearTimeout(again);
    feed?.leave();
    feed = null;
  };
}

/** 点了「刷新」（F5）就加一：提交历史、工作树、子仓库、找回提交跟着从头读。 */
export const reloads = signal(0);

/** 「刷新」：请主机重读仓库（监听不到的也读得到），看着的历史、清单跟着重读（同电脑版）。 */
export function refreshRepo(): void {
  const path = repoPath.value;
  if (!path) return;
  reloads.value += 1;
  connection()?.call("repo.refresh", { repo: path }).then(
    () => (rtick.value += 1),
    () => undefined,
  );
}

export const head = computed<HeadView | null>(() => {
  void rtick.value;
  return repo ? (JSON.parse(repo.head()) as HeadView) : null;
});

export const banner = computed<BannerView | null>(() => {
  void rtick.value;
  return repo ? (JSON.parse(repo.banner()) as BannerView | null) : null;
});

export const changesFilter = signal("");

export const changes = computed<ChangesView | null>(() => {
  void rtick.value;
  return repo ? (JSON.parse(repo.changes(changesFilter.value)) as ChangesView) : null;
});

export const refsFilter = signal("");

export const refs = computed<RefsView | null>(() => {
  void rtick.value;
  return repo ? (JSON.parse(repo.refs(refsFilter.value)) as RefsView) : null;
});

/** 不按左栏过滤框过滤的引用（操作、菜单里用：过滤着时也认得所有远程、分支）。 */
export const allRefs = computed<RefsView | null>(() => {
  void rtick.value;
  return repo ? (JSON.parse(repo.refs("")) as RefsView) : null;
});

/** 核心里的这个仓库（拼请求用）。 */
export function current(): Repo | null {
  return repo;
}

// ---------- 别的仓库的状态（左栏的数字） ----------

export interface RepoStatus {
  branch?: string;
  ahead: number;
  behind: number;
  changes: number;
  conflicted: number;
  op?: InProgress;
  error?: string;
}

export const statuses = signal<Record<string, RepoStatus>>({});

/** 读各仓库的头部。打开着的那个用订阅的，不靠这个。 */
export async function loadStatuses(extra: string[] = []): Promise<void> {
  const live = connection();
  // `extra`：找到的子仓库（标签上的改动点也算它们的，同电脑版 Brief::sub_changes）
  const list = [...repos.value.map((item) => item.path), ...extra.filter((path) => !repos.value.some((item) => item.path === path))];
  if (!live || list.length === 0) return;
  try {
    const got = await live.call<{ items: { repo: string; head?: HeadView; error?: string }[] }>("repo.status", {
      repos: list,
    });
    const next: Record<string, RepoStatus> = {};
    for (const item of got.items) {
      next[item.repo] = item.head
        ? {
            branch: item.head.branch,
            ahead: item.head.ahead ?? 0,
            behind: item.head.behind ?? 0,
            changes: item.head.changes ?? 0,
            conflicted: item.head.counts?.conflicted ?? 0,
            op: item.head.op,
          }
        : { ahead: 0, behind: 0, changes: 0, conflicted: 0, error: item.error };
    }
    statuses.value = next;
  } catch {
    // 读不到：左栏不写数字
  }
}

/** 一个仓库现在的状态：打开着的照订阅的。 */
export function statusOf(path: string): RepoStatus | undefined {
  const now = head.value;
  if (path === repoPath.value && now?.ready) {
    return {
      branch: now.branch,
      ahead: now.ahead,
      behind: now.behind,
      changes: now.changes,
      conflicted: now.counts.conflicted,
      op: now.op,
    };
  }
  return statuses.value[path];
}

// ---------- 两栏各文件增删的行数 ----------

type LineCounts = Record<string, [number, number]>;

export const lineCounts = signal<{ staged: LineCounts; unstaged: LineCounts }>({ staged: {}, unstaged: {} });
let countsTimer: number | undefined;
let countsRound = 0;

/** 改动变了以后读一遍行数（攒一会儿再读）。 */
export function loadCounts(): void {
  window.clearTimeout(countsTimer);
  countsTimer = window.setTimeout(async () => {
    const live = connection();
    const mine = repo;
    if (!live || !mine) return;
    const round = ++countsRound;
    const asks = JSON.parse(mine.counts_ask()) as Call[];
    type Files = { items: { path: string; added?: number; removed?: number }[] };
    const read = async (ask: Call): Promise<LineCounts> => {
      const table: LineCounts = {};
      try {
        const got = await live.call<Files>(ask.method, ask.params);
        for (const file of got.items) {
          if (file.added !== undefined) table[file.path] = [file.added, file.removed ?? 0];
        }
      } catch {
        // 还没有提交的仓库比不了 HEAD：不写行数
      }
      return table;
    };
    const [staged, unstaged] = await Promise.all(asks.map(read));
    if (round === countsRound && repo === mine) lineCounts.value = { staged, unstaged };
  }, 250);
}

// ---------- 选中的文件和它的改动 ----------

export interface Picked {
  area: Area;
  path: string;
}

export const selected = signal<Picked | null>(null);
/** 打开本地修改后选中这个文件（会话页的详情面板点的）：列表到了就选它，先找未暂存的 */
export const wantedChange = signal<{ repo: string; path: string } | null>(null);

export interface DiffState {
  area: Area;
  path: string;
  /** 正在读 */
  loading: boolean;
  view: DiffView | null;
  error: string | null;
  /** 忽略空白时：不忽略的那份增加、删除了几行（算少显示了多少） */
  plain?: [number, number] | null;
  /** 选中以后重读过几次：二进制的补丁看不出内容变没变，比预览的照它重新比 */
  nth: number;
}

export const diff = signal<DiffState | null>(null);
/** 读来的那一份（按块按行写时用）。 */
let diffCore: Diff | null = null;
let diffRound = 0;

export function diffObject(): Diff | null {
  return diffCore;
}

/** 「本地修改」的改动显示整个文件（同电脑版，不记） */
export const diffWhole = signal(false);
/** 忽略空白（同电脑版，不记）：显示的补丁和文件对不上，这时不能按块、按行暂存 */
export const diffWs = signal(false);
/** 电脑版的「整个文件」：上下文给这么多行（`fr_core::patch::WHOLE_FILE`） */
export const WHOLE_FILE = 1_000_000;

export function toggleDiffWhole(): void {
  diffWhole.value = !diffWhole.value;
  if (selected.value) void loadDiff();
}

export function toggleDiffWs(): void {
  diffWs.value = !diffWs.value;
  if (selected.value) void loadDiff();
}

/** 读选中文件的改动。仓库变了以后再调一次：内容照新的换，滚到哪不动。 */
export async function loadDiff(): Promise<void> {
  const pick = selected.value;
  const live = connection();
  const mine = repo;
  if (!pick || !live || !mine) {
    diff.value = null;
    diffCore = null;
    return;
  }
  const round = ++diffRound;
  const same = diff.value?.area === pick.area && diff.value.path === pick.path;
  const nth = same && diff.value ? diff.value.nth + 1 : 0;
  let ask: Call;
  try {
    ask = JSON.parse(mine.diff_ask(pick.area, pick.path, diffWhole.value ? WHOLE_FILE : undefined)) as Call;
    if (diffWs.value) ask.params = { ...(ask.params as object), ignore_ws: true };
  } catch {
    // 这个文件不在这一栏了（暂存了、提交了）
    diff.value = null;
    diffCore = null;
    return;
  }
  if (!same) diff.value = { ...pick, loading: true, view: null, error: null, nth };
  try {
    // 忽略空白时另读一份不忽略的（同电脑版 read_patch）
    const plain = diffWs.value ? plainOf(live, ask) : Promise.resolve(null);
    const got = await live.fetch(ask.method, ask.params);
    if (round !== diffRound) return;
    diffCore = new Diff(JSON.stringify(ask.params), JSON.stringify(got.result), got.payload);
    const view = JSON.parse(diffCore.view()) as DiffView;
    diff.value = { ...pick, loading: false, view, error: null, nth };
    const counted = await plain;
    if (round === diffRound && counted && diff.value?.view === view) diff.value = { ...diff.value, plain: counted };
  } catch (err) {
    if (round !== diffRound) return;
    diffCore = null;
    diff.value = { ...pick, loading: false, view: null, error: reason(err), nth };
  }
}

/** 同一份改动不忽略空白时增加、删除了几行。 */
async function plainOf(live: NonNullable<ReturnType<typeof connection>>, ask: Call): Promise<[number, number] | null> {
  const params = { ...(ask.params as Record<string, unknown>) };
  delete params.ignore_ws;
  try {
    const got = await live.fetch(ask.method, params);
    const core = new Diff(JSON.stringify(params), JSON.stringify(got.result), got.payload);
    const view = JSON.parse(core.view()) as DiffView;
    core.free();
    return view.files.reduce<[number, number]>(([added, removed], one) => [added + one.added, removed + one.removed], [0, 0]);
  } catch {
    return null;
  }
}

// ---------- 写 ----------

/** 正在做的事（顶栏右边转圈的那一条）。 */
export const busy = signal<{ label: string; progress: string; op: string; net: boolean } | null>(null);
/** 小的写（暂存、取消暂存）在路上的几个，写着各是做什么。 */
export const writing = signal<string[]>([]);

/** 每个写做完（不论成败）都叫一遍：获取的成败、联网的时刻记在这里（见 gitFetch.ts）。 */
export const afterWrite: ((op: Operation) => void)[] = [];

export interface WriteOptions {
  /** 占着顶栏的那一条（获取、拉取、推送、提交）：一次只做一个 */
  live?: boolean;
  /** 是推送：断开、取消时结果未知 */
  push?: boolean;
  /** 没成时不出提示（调用方自己说） */
  quiet?: boolean;
  /** 随请求带上的字节：合并编辑器的结果、要应用的补丁 */
  payload?: Uint8Array;
}

function ended(end: Partial<OpEnd>): OpEnd {
  return { ok: false, changed: false, cancelled: false, broken: false, push_unknown: false, kept_autostash: false, ...end };
}

/** 做一个写：等 kuaid 做完，没成的出提示。`label` 是这次做的事（「推送」）。 */
export async function write(label: string, what: Call, options: WriteOptions = {}): Promise<OpEnd> {
  const live = connection();
  if (!live) {
    fail(t("主机未连接"));
    return ended({ broken: true });
  }
  if (options.live) {
    if (busy.value) return ended({ cancelled: true });
    busy.value = { label, progress: "", op: "", net: false };
  } else {
    writing.value = [...writing.value, label];
  }
  let last: Operation | null = null;
  let failed: string | null = null;
  const seen = (op: Operation) => {
    last = op;
    track(label, op, !!options.push);
    if (!options.live) return;
    const item = op.items[0];
    busy.value = {
      label,
      progress: item?.progress ?? "",
      op: op.id,
      net: item?.steps?.some((step) => step.net) ?? false,
    };
  };
  try {
    const stream = live.stream(what.method, what.params, (head) => seen(head.result as Operation), options.payload);
    const { head } = await stream.done;
    seen(head.result as Operation);
  } catch (err) {
    // 接口直接拒了（参数不对、主机不认这个方法）是它的原话；断了的照最后一份算
    if (err instanceof ApiError) failed = err.message;
  } finally {
    if (options.live) busy.value = null;
    else writing.value = writing.value.filter((_, at) => at !== writing.value.indexOf(label));
    // 主机回话前已经把变了的推过来了；没变的（只改了文件内容）也要重读看着的改动
    rtick.value += 1;
  }
  if (last) for (const done of afterWrite) done(last);
  if (failed !== null) {
    if (!options.quiet) say({ title: tf("{label}失败", { label }), text: failed });
    return ended({ title: tf("{label}失败", { label }), hint: failed });
  }
  const end = { ...(JSON.parse(op_end(label, JSON.stringify(last), options.push ?? false)) as OpEnd), op: (last as Operation | null)?.id };
  // 遇到冲突停下了：不算失败，回到「本地修改」，怎么解决、继续，横幅里写着
  if (end.stopped && !end.ok && !end.changed && !end.cancelled) {
    go(gitUrl(repoPath.value, "/changes"));
    const name = banner.value?.name;
    if (name) say({ text: tf("{name}遇到冲突，已暂停。", { name }) });
    return { ...end, title: "", hint: "" };
  }
  if (!end.ok && !options.quiet) report(end);
  if (end.ok && end.kept_autostash) {
    say({
      title: t("自动贮藏未完整恢复"),
      text: t("改动仍在贮藏「autostash」中。请解决冲突并核对改动后再删除。"),
      sticky: true,
    });
  }
  return end;
}

/** 没成的结局说出来。取消的不说（除非推送可能已经到了远程）。 */
export function report(end: OpEnd): void {
  if (end.cancelled && !end.push_unknown) return;
  if (!end.title && !end.hint) return;
  say({ title: end.title || undefined, text: end.hint ?? "", detail: end.detail || undefined });
}

/** 取消正在做的（联网的一步）。 */
export function cancelBusy(): void {
  const now = busy.value;
  if (now?.op) connection()?.send("operation.cancel", { id: now.op });
}

/** 核心拼请求时出的错（填得不对）当提示说出来。 */
export function ask<T>(build: () => string): T | null {
  try {
    return JSON.parse(build()) as T;
  } catch (err) {
    fail(reason(err));
    return null;
  }
}

type Staging = { call?: Call; skipped: number };

async function staging(plan: Staging | null, label: string): Promise<void> {
  if (!plan) return;
  // 同电脑版：先说跳过了冲突的，再暂存其余的
  if (plan.skipped > 0) fail(tf("{skipped} 个冲突文件未暂存，请先解决冲突。", { skipped: plan.skipped }));
  if (plan.call) await write(label, plan.call);
}

/** 暂存这几个文件（空的什么都不做）。几个一起时冲突的跳过；只点名一个冲突文件是标记为已解决。 */
export async function stage(paths: string[], label = t("暂存")): Promise<void> {
  if (paths.length === 0) return;
  await staging(ask<Staging>(() => repo!.stage(JSON.stringify(paths))), label);
}

/** 「全部暂存」：冲突的跳过；藏着未跟踪的文件（`trackedOnly`）时未跟踪的也不暂存（同电脑版 stage_all）。 */
export async function stageAll(trackedOnly: boolean): Promise<void> {
  await staging(ask<Staging>(() => repo!.stage_all(trackedOnly)), t("暂存"));
}

export async function unstage(paths: string[]): Promise<void> {
  const what = ask<Call>(() => repo!.unstage(JSON.stringify(paths)));
  if (what) await write(t("取消暂存"), what);
}

interface DiscardPlan {
  title: string;
  body: string;
  done: string;
  fingerprint: Call;
  tracked: string[];
  untracked: string[];
}

/** 这个文件在工作区的状态：没有改动是 null；`untracked` 是未跟踪的。只看列出来的（太多时没列全）。 */
export function statusEntryOf(path: string): { untracked: boolean } | null {
  const now = changes.value;
  const row = [...(now?.unstaged ?? []), ...(now?.staged ?? [])].find((one) => one.path === path);
  return row ? { untracked: row.kind === "untracked" } : null;
}

/** 最近一次能撤销的丢弃：本地修改里 Ctrl+Z 撤销它（同电脑版 undo_discard）。 */
let lastUndo: (() => void) | null = null;

/** 做完能撤销的写：出一条带「撤销」的提示。 */
export function undoable(done: string, end: OpEnd): void {
  const record = end.data?.overwritten;
  if (!end.ok || !record) return;
  const run = () => {
    if (lastUndo === run) lastUndo = null;
    const what = ask<Call>(() => repo!.undo_overwrite(JSON.stringify(record)));
    if (what) void write(t("撤销"), what);
  };
  lastUndo = run;
  say({ text: done, done: true, action: { label: t("撤销"), run } });
}

/** Ctrl+Z：撤销最近一次丢弃（提示还开着就收掉）。没有可撤销的返回 false。 */
export function undoLast(): boolean {
  const run = lastUndo;
  if (!run) return false;
  if (notice.value?.action?.run === run) notice.value = null;
  run();
  return true;
}

/** 丢弃这几个文件在工作区里的改动：先问，确认框开着时文件又被改了的不丢。 */
export async function discard(paths: string[]): Promise<void> {
  const live = connection();
  if (!repo || !live) return;
  const text = repo.discard_plan(JSON.stringify(paths));
  if (!text) return;
  const plan = JSON.parse(text) as DiscardPlan;
  let token: string;
  try {
    token = (await live.call<{ token: string }>(plan.fingerprint.method, plan.fingerprint.params)).token;
  } catch (err) {
    fail(tf("无法核对文件内容，未执行：{err}", { err: reason(err) }));
    return;
  }
  const ok = await confirm({ title: plan.title, body: plan.body, action: t("丢弃"), danger: true });
  if (!ok || !repo) return;
  const what = ask<Call>(() => repo!.discard(JSON.stringify({ tracked: plan.tracked, untracked: plan.untracked, token })));
  if (!what) return;
  undoable(plan.done, await write(t("丢弃"), what));
}

interface ApplyPlan {
  call: Call;
  count: number;
  confirm?: [string, string];
  done: string;
}

/** 暂存、取消暂存、丢弃整块（`hunk`）或选中的行。 */
export async function applyLines(
  action: "stage" | "unstage" | "discard",
  hunk: number | undefined,
  lines: [number, number][],
): Promise<boolean> {
  const mine = diffCore;
  if (!mine) return false;
  const plan = ask<ApplyPlan>(() => mine.apply(action, hunk, JSON.stringify(lines)));
  if (!plan) return false;
  if (plan.confirm) {
    const ok = await confirm({ title: plan.confirm[0], body: plan.confirm[1], action: t("丢弃"), danger: true });
    if (!ok) return false;
    // 确认框开着的这一会儿改动变了：补丁对不上了，不拿它去丢弃
    if (diffCore !== mine) {
      fail(t("改动已变化，请重新选择要丢弃的行。"));
      return false;
    }
  }
  const label = action === "stage" ? t("暂存") : action === "unstage" ? t("取消暂存") : t("丢弃");
  const end = await write(label, plan.call);
  if (action === "discard") undoable(plan.done, end);
  return end.ok;
}

/** 写前核对：HEAD 还是现在这样（`head: true`，或写明分支和提交），几个引用还指着原来的提交（`revs`，`id` 空着是
 * 应不存在），暂存的内容还是现在这样（`staged: true`，或 `expect_now` 定下的摘要），没有停在一半的操作（`idle`）。 */
export interface Expect {
  head?: boolean | { branch?: string; id?: string };
  revs?: { rev: string; id?: string }[];
  staged?: boolean | string;
  /** 这几个文件的内容还是 `repo.fingerprint` 读到时那样 */
  content?: { tracked: string[]; untracked: string[]; token: string };
  idle?: boolean;
}

/** 任意一个写（分支、标签、贮藏这些）：参数照 fr-core 里那个写的结构。 */
export function writeCall(method: string, params: object, expect?: Expect): Call | null {
  return ask<Call>(() => repo!.write(method, JSON.stringify(params), expect ? JSON.stringify(expect) : ""));
}

/** 连上以后、换了仓库以后要重读的：在页面里用 `generation` 触发。 */
export const round = computed(() => `${generation.value}:${repoPath.value}`);
