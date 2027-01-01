// 文件页的状态：目录树（一层层列）、打开着的文件、保存和冲突、上传下载。规矩（怎么打开、编码、名字、
// 过滤、改动标记）在核心里（crates/fr-web 的 files.rs），这里管请求和通知界面重画。
import { computed, signal } from "@preact/signals";
import { FileIndex, archive_ends, file_decode, file_encode, file_name_error, file_opener, file_opening, human_size, image_unsavable, is_pdf, preview_layout } from "./core/fr_web";
import { ApiError } from "./conn";
import { current, nameOf as nameOfRepo, repoPath, rtick, slugOf } from "./gitState";
import { subrepos } from "./gitTrees";
import { t, tf } from "./i18n";
import { losable } from "./leave";
import type { Heading } from "./Outline";
import { can, connection, go, machine, sideHidden, tick, toggleSide } from "./state";
import { MEMORY_MAX, STREAM_FROM, ZIP_BYTES_MAX, ZIP_ITEMS_MAX, sink, writeZip, type ZipItem } from "./save";
import { confirm, confirmAlt, fail, form, reason } from "./ui";

export interface FsEntry {
  name: string;
  dir?: boolean;
  link?: boolean;
  size?: number;
  mtime?: number;
  readonly?: boolean;
}

export interface FsStat {
  exists: boolean;
  dir?: boolean;
  size: number;
  mtime: number;
  /** 内容的散列：一次读完、整个写完时给 */
  sum?: number;
  readonly?: boolean;
}

export interface Opening {
  kind: "text" | "image" | "opaque";
  mime?: string;
  label?: string;
  limit: number;
  markdown: boolean;
  /** 网页、SVG：可以在浏览器中打开 */
  web: boolean;
  pdf?: boolean;
  /** 状态条上的语言名 */
  lang: string;
  /** 默认自动换行（文档、纯文本） */
  wrap: boolean;
}

/** 一张表：一行行的格子，每格是显示的字。 */
export interface Sheet {
  name?: string;
  rows?: string[][];
  /** 头一行是列名 */
  head?: boolean;
  /** 在文件里的样子（Excel） */
  look?: SheetLook;
}

/** 核心的 `preview::CellStyle`。 */
export interface CellStyle {
  number?: boolean;
  align?: "left" | "center" | "right";
  valign?: "top" | "middle";
  wrap?: boolean;
  indent?: number;
  bold?: boolean;
  italic?: boolean;
  underline?: boolean;
  strike?: boolean;
  /** 字号是默认的百分之几 */
  size?: number;
  color?: string;
  fill?: string;
}

/** 核心的 `preview::Look`：一格一格的和 `rows` 对着，末尾没有的不写。 */
export interface SheetLook {
  styles?: CellStyle[];
  /** 用 `styles` 里的第几个，从 1 起 */
  cells?: number[][];
  /** 照数字格式显示的字 */
  shown?: (string | null)[][];
  merges?: { row: number; col: number; rows: number; cols: number }[];
  widths?: number[];
  heights?: number[];
  hidden_rows?: number[];
  hidden_cols?: number[];
  freeze_rows?: number;
  freeze_cols?: number;
  hidden?: boolean;
}

/** `fs.preview` 的结果（fr_core::preview::Preview）。 */
export interface PreviewData {
  format: "text" | "markdown" | "sheets" | "html";
  text?: string;
  sheets?: Sheet[];
  /** 网页里的标题 */
  outline?: Heading[];
}

/** 预览里由核心写的字、各列最宽的一格（crates/fr-web 的 files.rs `PreviewLayout`）。 */
export interface PreviewLayout {
  note: string;
  sheets: { note: string; tail: string; rows: number; columns: { name: string; widest: string }[] }[];
}

/** 不能直接显示的文件由主机上的插件转出来的样子。 */
export interface Shown {
  data: PreviewData;
  layout: PreviewLayout;
  /** 显示着第几张表 */
  sheet: number;
}

export interface Decoded {
  binary: boolean;
  text: string;
  encoding: string;
  label: string;
  bom: boolean;
  crlf: boolean;
  readonly?: string;
}

/** 一次读这么多（主机的上限是 4 MiB） */
const READ = 4 << 20;
/** 上传每块这么大 */
const CHUNK = 512 << 10;
/** 一次最多上传这么多个文件 */
export const UPLOAD_MAX = 5000;

/** 文件页的地址。 */
export function filesUrl(repo: string, path = ""): string {
  const rest = path ? `/${path.split("/").map(encodeURIComponent).join("/")}` : "";
  return `/files/${encodeURIComponent(slugOf(repo))}${rest}`;
}

export function join(dir: string, name: string): string {
  return dir ? `${dir}/${name}` : name;
}

export function split(path: string): [dir: string, name: string] {
  const at = path.lastIndexOf("/");
  return at < 0 ? ["", path] : [path.slice(0, at), path.slice(at + 1)];
}

/** 主机上的完整路径（照仓库路径的分隔符拼）。 */
export function fullPath(repo: string, path: string): string {
  if (!path) return repo;
  const sep = repo.includes("\\") && !repo.includes("/") ? "\\" : "/";
  return repo.replace(/[\\/]+$/, "") + sep + path.split("/").join(sep);
}

/** 大小写成人看的（同电脑版 `human_size`）。 */
export function sizeText(size: number): string {
  return human_size(size);
}

function rpc<T = unknown>(method: string, params: object, payload?: Uint8Array): Promise<T> {
  const live = connection();
  if (!live) return Promise.reject(new Error(t("未连接")));
  return live.call<T>(method, params, payload);
}

// ---------- 目录树 ----------

/** 树、打开的文件每变一次加一。 */
export const ftick = signal(0);
let keeping: number | undefined;
export function bump(): void {
  ftick.value += 1;
  window.clearTimeout(keeping);
  keeping = window.setTimeout(keepDocs, 500);
}

const OPEN = "kuai.files.open";
/** 各仓库打开着的文件、正在看的（刷新页面后还在） */
const DOCS = "kuai.files.docs";
const PINS = "kuai.files.pins";
/** 不显示忽略项的仓库 */
const IGNORED = "kuai.files.hideIgnored";

function saved<T>(key: string, fallback: T): T {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? "null") as T | null) ?? fallback;
  } catch {
    return fallback;
  }
}

/** 一个仓库在文件页里的样子。换仓库时各留各的，切回来还在。 */
interface Space {
  repo: string;
  /** 列过的目录（"" 是仓库根）；目录在前、名字不分大小写地排好 */
  dirs: Map<string, FsEntry[]>;
  /** 列不出来的目录和原因 */
  broken: Map<string, string>;
  /** 头一次列、过了一会儿还没列完的 */
  slow: Set<string>;
  /** 展开过的压缩包，和列它时的样子（大小、修改时间）：没变的不重列 */
  stamps: Map<string, string>;
  open: Set<string>;
  ignored: Set<string>;
  docs: Doc[];
  /** 正在看的文件 */
  active: string;
  index: FileIndex | null;
  /** 文件清单是照哪一版仓库数据读的 */
  indexAt: number;
  indexing: boolean;
}

const spaces = new Map<string, Space>();

interface KeptDocs {
  active: string;
  docs: { path: string; keep: boolean }[];
}

function keepDocs(): void {
  const all = saved<Record<string, KeptDocs>>(DOCS, {});
  for (const here of spaces.values()) {
    if (!here.repo) continue;
    all[here.repo] = { active: here.active, docs: here.docs.slice(0, 30).map((doc) => ({ path: doc.path, keep: doc.keep })) };
  }
  const text = JSON.stringify(all);
  if (localStorage.getItem(DOCS) !== text) localStorage.setItem(DOCS, text);
}

function space(repo = repoPath.value): Space {
  let found = spaces.get(repo);
  if (!found) {
    // 上次打开着的：先列出来，用到时再读
    const was = repo ? saved<Record<string, KeptDocs>>(DOCS, {})[repo] : undefined;
    const restored = (was?.docs ?? []).map((one) => {
      const doc = blank(repo, one.path, one.keep);
      doc.state = "idle";
      return doc;
    });
    found = {
      repo,
      dirs: new Map(),
      broken: new Map(),
      slow: new Set(),
      stamps: new Map(),
      open: new Set(saved<Record<string, string[]>>(OPEN, {})[repo] ?? []),
      ignored: new Set(),
      docs: restored,
      active: was?.active && restored.some((doc) => doc.path === was.active) ? was.active : "",
      index: null,
      indexAt: -1,
      indexing: false,
    };
    spaces.set(repo, found);
  }
  return found;
}

const hideIgnored = signal<string[]>(saved(IGNORED, []));
/** 目录树里显示被忽略的（同电脑版：各仓库各自的，默认显示） */
export const showIgnored = computed(() => !hideIgnored.value.includes(repoPath.value));

export function toggleIgnored(): void {
  const repo = repoPath.value;
  const next = hideIgnored.value.filter((one) => one !== repo);
  if (showIgnored.value) next.push(repo);
  hideIgnored.value = next;
  localStorage.setItem(IGNORED, JSON.stringify(next));
}

/** 自动换行：各文件自己的，打开时按类型定（同电脑版 `files::wraps`）。 */
export function toggleWrap(doc: Doc): void {
  doc.wrap = !doc.wrap;
  bump();
}

function sorted(items: FsEntry[]): FsEntry[] {
  const key = (entry: FsEntry) => entry.name.toLowerCase();
  return items.sort((a, b) => Number(!!b.dir) - Number(!!a.dir) || (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0));
}

/** 头一次列一层，这么久（毫秒）还没列完的写「正在读取…」 */
const SLOW = 300;

/** 列一层目录；和上次一样就不重画。 */
async function list(dir: string, repo = repoPath.value): Promise<void> {
  const here = space(repo);
  const zip = isArchive(dir, here) ? dir : archiveOf(dir, here);
  if (zip) here.stamps.set(zip, stampOf(zip, here));
  const late = here.dirs.has(dir)
    ? undefined
    : window.setTimeout(() => {
        here.slow.add(dir);
        bump();
      }, SLOW);
  try {
    const { items } = await rpc<{ items: FsEntry[] }>("fs.list", { repo, path: dir });
    const next = sorted(items);
    const same = JSON.stringify(here.dirs.get(dir)) === JSON.stringify(next);
    here.dirs.set(dir, next);
    if (here.broken.delete(dir) || !same) bump();
    // 展开着的压缩包换了内容：里面的重列
    for (const [file, was] of here.stamps) {
      if (file === dir || split(file)[0] !== dir || stampOf(file, here) === was) continue;
      for (const one of here.open) if (one === file || one.startsWith(`${file}/`)) void list(one, repo);
    }
  } catch (err) {
    // 目录没了：收起来，下次不再列
    if (dir && here.dirs.has(dir)) {
      here.dirs.delete(dir);
      here.open.delete(dir);
    } else here.broken.set(dir, reason(err));
    bump();
  } finally {
    window.clearTimeout(late);
    if (here.slow.delete(dir)) bump();
  }
}

// ---------- 当目录打开的文件（压缩包） ----------

/** 主机上哪些后缀的文件当目录打开；插件变了跟着变 */
const ends = computed(() => {
  void tick.value;
  return archive_ends(machine());
});
const endings = computed(() => (JSON.parse(ends.value) as string[]).map((end) => `.${end}`));

/** 这个名字的文件当目录打开。 */
export function foldered(name: string): boolean {
  const low = name.toLowerCase();
  return endings.value.some((end) => low.length > end.length && low.endsWith(end)) && openerOf(name).kind === "files";
}

/** 上级列过、它是个真的目录（名字像压缩包的目录）。 */
function realDir(path: string, here: Space): boolean {
  const [dir, name] = split(path);
  return !!here.dirs.get(dir)?.some((entry) => entry.dir && entry.name === name);
}

/** `path` 在哪个压缩包里；不在的是空串，压缩包自己不算。里面的只读。 */
export function archiveOf(path: string, here = space()): string {
  for (let at = path.indexOf("/"); at > 0; at = path.indexOf("/", at + 1)) {
    const one = path.slice(0, at);
    if (foldered(split(one)[1]) && !realDir(one, here)) return one;
  }
  return "";
}

/** 是一个当目录打开的压缩包。 */
export function isArchive(path: string, here = space()): boolean {
  return foldered(split(path)[1]) && !realDir(path, here) && !archiveOf(path, here);
}

function stampOf(zip: string, here: Space): string {
  const [dir, name] = split(zip);
  const entry = here.dirs.get(dir)?.find((one) => one.name === name);
  return entry ? `${entry.size}:${entry.mtime}` : "";
}

async function loadIgnored(repo: string): Promise<void> {
  try {
    const { items } = await rpc<{ items: string[] }>("repo.files", { repo, kind: "ignored" });
    const next = new Set(items.map((path) => path.replace(/\/+$/, "")));
    const here = space(repo);
    if (next.size !== here.ignored.size || [...next].some((path) => !here.ignored.has(path))) {
      here.ignored = next;
      bump();
    }
  } catch {
    // 不是 Git 仓库：没有忽略这回事
  }
}

let refreshing: number | undefined;
let refreshAt = 0;

/** 重读树上列着的各层、被忽略的清单，核对打开着的文件。仓库有动静、切回页面时调。已经排着一次
 * 更早的就不再推后（仓库的事件一个接一个来时，不把「马上读」拖成「过一会儿读」）。 */
export function refresh(soon = false): void {
  const due = Date.now() + (soon ? 0 : 250);
  if (refreshing !== undefined && refreshAt <= due) return;
  window.clearTimeout(refreshing);
  refreshAt = due;
  refreshing = window.setTimeout(
    () => {
      refreshing = undefined;
      const repo = repoPath.value;
      if (!repo || !connection()) return;
      const here = space(repo);
      void list("", repo);
      for (const dir of here.open) {
        // 压缩包里的列过就等它自己变了再列（见 `list`）；没列过的照列（刚打开页面，展开着的是上次记下的）
        const packed = isArchive(dir, here) || archiveOf(dir, here) !== "";
        const done = packed && (here.dirs.has(dir) || (here.broken.has(dir) && !soon));
        if (!done && (here.dirs.has(dir) || dirShown(here, dir))) void list(dir, repo);
      }
      void loadIgnored(repo);
      for (const doc of here.docs) void check(doc);
    },
    soon ? 0 : 250,
  );
}

/** 这个目录的各级上级都展开着（它自己在树上看得见）。 */
function dirShown(here: Space, dir: string): boolean {
  const [parent] = split(dir);
  return !parent || (here.open.has(parent) && dirShown(here, parent));
}

function keepOpen(here: Space): void {
  const all = saved<Record<string, string[]>>(OPEN, {});
  all[here.repo] = [...here.open].slice(0, 200);
  localStorage.setItem(OPEN, JSON.stringify(all));
}

export function toggleDir(dir: string): void {
  const here = space();
  if (here.open.has(dir)) here.open.delete(dir);
  else {
    here.open.add(dir);
    void list(dir);
  }
  keepOpen(here);
  bump();
}

/** 把一个路径的各级上级目录展开（在树上找得到它）。 */
export function reveal(path: string): void {
  const here = space();
  let dir = split(path)[0];
  let changed = false;
  while (dir) {
    if (!here.open.has(dir)) {
      here.open.add(dir);
      changed = true;
    }
    if (!here.dirs.has(dir)) void list(dir);
    dir = split(dir)[0];
  }
  if (changed) {
    keepOpen(here);
    bump();
  }
}

/** 展开一个目录（已经展开的不动）。 */
export function expandDir(dir: string): void {
  const here = space();
  if (here.open.has(dir)) return;
  here.open.add(dir);
  void list(dir);
  keepOpen(here);
  bump();
}

/** 是列出来的目录（新建、上传落在哪：选中的是目录就在它里面）。 */
export function isDir(path: string): boolean {
  const [parent, name] = split(path);
  return (space().dirs.get(parent) ?? []).some((entry) => entry.dir && entry.name === name);
}

/** 上级列过、里面却没有它：目录没了（固定的目录画淡）。上级还没列的当它在。 */
export function dirKnown(dir: string): boolean {
  const [parent, name] = split(dir);
  const entries = space().dirs.get(parent);
  return !entries || entries.some((entry) => entry.dir && entry.name === name);
}

/** 它或它的哪个上级被忽略（树里不显示忽略项时找不到它）。 */
export function ignoredUp(path: string): boolean {
  const here = space();
  for (let at = path; at; at = split(at)[0]) if (here.ignored.has(at)) return true;
  return false;
}

/** 仓库里一个路径的样子（Markdown 预览里点的链接）。 */
export function statOf(path: string): Promise<FsStat> {
  return rpc<FsStat>("fs.stat", { repo: repoPath.value, path });
}

export function collapseAll(): void {
  const here = space();
  here.open.clear();
  keepOpen(here);
  bump();
}

export interface TreeRow {
  path: string;
  name: string;
  depth: number;
  dir: boolean;
  link: boolean;
  open: boolean;
  ignored: boolean;
  /** 子仓库的目录（不跟着仓库根的忽略规则变淡） */
  repo: boolean;
  size: number;
  /** 当目录打开的文件（压缩包） */
  zip: boolean;
  /** 在压缩包里：只读 */
  inside: boolean;
  /** 不是文件：上面那个目录正在读，或读不出来的原因 */
  note?: { text: string; bad: boolean };
}

/** 树上现在列着的行。 */
export function treeRows(): TreeRow[] {
  void ftick.value;
  const here = space();
  const nested = new Set(subrepos.value[here.repo]?.repos ?? []);
  const rows: TreeRow[] = [];
  const note = (dir: string, depth: number, text: string, bad: boolean) =>
    rows.push({ path: `${dir}/`, name: "", depth, dir: false, link: false, open: false, ignored: false, repo: false, size: 0, zip: false, inside: false, note: { text, bad } });
  const walk = (dir: string, depth: number, inherited: boolean, inside: boolean) => {
    for (const entry of here.dirs.get(dir) ?? []) {
      const path = join(dir, entry.name);
      const repo = !!entry.dir && nested.has(path);
      const ignored = !repo && (inherited || here.ignored.has(path));
      if (ignored && !showIgnored.value) continue;
      const zip = !entry.dir && !inside && foldered(entry.name);
      const open = (!!entry.dir || zip) && here.open.has(path);
      rows.push({ path, name: entry.name, depth, dir: !!entry.dir, link: !!entry.link, open, ignored, repo, size: entry.size ?? 0, zip, inside });
      if (!open) continue;
      walk(path, depth + 1, ignored, inside || zip);
      const why = here.broken.get(path);
      if (why !== undefined) note(path, depth + 1, why, true);
      else if (here.slow.has(path)) note(path, depth + 1, t("正在读取…"), false);
    }
  };
  walk("", 0, false, false);
  return rows;
}

/** 仓库根列不出来的原因。 */
export function treeError(): string | null {
  void ftick.value;
  return space().broken.get("") ?? null;
}

export function treeLoaded(): boolean {
  void ftick.value;
  return space().dirs.has("");
}

export interface Marks {
  /** 路径 → 改动种类的字母 */
  files: Record<string, string>;
  dirs: string[];
}

export const marks = computed<{ files: Marks["files"]; dirs: Set<string> }>(() => {
  void rtick.value;
  const repo = current();
  if (!repo) return { files: {}, dirs: new Set() };
  const got = JSON.parse(repo.marks()) as Marks;
  return { files: got.files, dirs: new Set(got.dirs) };
});

// ---------- 固定的目录 ----------

export const pins = signal<Record<string, string[]>>(saved(PINS, {}));

export function pinned(): string[] {
  return pins.value[repoPath.value] ?? [];
}

export function togglePin(dir: string): void {
  const repo = repoPath.value;
  const mine = pinned();
  const next = mine.includes(dir) ? mine.filter((path) => path !== dir) : [...mine, dir];
  pins.value = { ...pins.value, [repo]: next };
  localStorage.setItem(PINS, JSON.stringify(pins.value));
}

// ---------- 过滤 ----------

export const filter = signal("");

export interface Match {
  path: string;
  name: string;
  dir: string;
  /** 树上列着的被忽略的文件（画淡） */
  ignored?: boolean;
}

async function loadIndex(here: Space): Promise<void> {
  if (here.indexing) return;
  here.indexing = true;
  const at = rtick.value;
  try {
    const repo = here.repo;
    const { items } = await rpc<{ items: string[] }>("repo.files", { repo, kind: "all" });
    // 子仓库常被根仓库忽略，根仓库的清单里没有它们的文件：各读一遍
    const subs = await rpc<{ repos: string[] }>("repo.subrepos", { repo }).then(
      (found) => found.repos,
      () => [] as string[],
    );
    const lists = await Promise.all(
      subs.map((sub) =>
        rpc<{ items: string[] }>("repo.files", { repo: fullPath(repo, sub), kind: "all" }).then(
          (found) => found.items.map((path) => join(sub, path)),
          () => [] as string[],
        ),
      ),
    );
    here.index?.free();
    here.index = new FileIndex(JSON.stringify(items.concat(...lists)));
    here.indexAt = at;
  } catch (err) {
    // 不是 Git 仓库：只在树上列着的里面找
    console.warn("repo.files", err);
    here.index?.free();
    here.index = new FileIndex(JSON.stringify(treeRows().filter((row) => !row.dir && !row.note).map((row) => row.path)));
    here.indexAt = at;
  } finally {
    here.indexing = false;
    bump();
  }
}

/** 过滤框里的字筛出来的文件；`null` 是还在读清单。 */
export function matches(): Match[] | null {
  void ftick.value;
  const typed = filter.value.trim();
  if (!typed) return [];
  const here = space();
  if (!here.index || here.indexAt !== rtick.value) void loadIndex(here);
  if (!here.index) return null;
  // 同电脑版：清单之外，树上列着的文件（含被忽略的）也搜
  const shown = treeRows()
    .filter((row) => !row.dir && !row.note)
    .map((row) => [row.path, row.ignored]);
  return JSON.parse(here.index.filter(typed, JSON.stringify(shown))) as Match[];
}

// ---------- 打开着的文件 ----------

export interface Doc {
  repo: string;
  path: string;
  /** 假：预览着的（斜体），再点别的文件就被换掉 */
  keep: boolean;
  /** `idle`：刷新页面后恢复的，还没读 */
  state: "idle" | "loading" | "ready" | "error";
  error?: string;
  /** `text` 进编辑器；`image` 直接显示；`pdf` 另有一页画；`card` 不在这里显示（`label` 是原因） */
  kind: "text" | "image" | "pdf" | "card";
  label?: string;
  /** 卡片上多写的一句（大文件的上限） */
  note?: string;
  /** 主机上谁打开它 */
  by: OpenedBy;
  /** 插件转出来的：`card` 有它就画它，不画卡片；`text` 切到预览时画它 */
  shown?: Shown;
  /** `text` 的 `shown` 是照哪一版、由谁转的：没变的不重转 */
  shownOf?: string;
  /** `text`：正在转 */
  turning?: boolean;
  /** `text`：转不了的原因 */
  noview?: string;
  /** 自动换行 */
  wrap: boolean;
  markdown: boolean;
  /** 读进来时文件的样子（保存时拿去比） */
  stat?: FsStat;
  /** 读进来、保存过的文字 */
  text: string;
  encoding: string;
  encodingLabel: string;
  bom: boolean;
  crlf: boolean;
  /** 不能编辑的原因 */
  readonly?: string;
  /** 每读进来一次加一：编辑器看到它变了就换成 `text` */
  version: number;
  dirty: boolean;
  /** 别的程序改了磁盘上的文件，而这边有没保存的修改 */
  conflict: boolean;
  /** 磁盘上的文件没了 */
  gone: boolean;
  saving: boolean;
  /** Markdown、有插件能预览的文字：看预览 */
  preview: boolean;
  /** 看哪一面已经定了（切换过、跳到某一行）；没定的读进来时照这种后缀上次的 */
  picked: boolean;
  /** 图片的地址（`blob:`） */
  url?: string;
  /** PDF 有几页 */
  pages?: number;
  /** 图片的宽高 */
  dims?: { w: number; h: number };
  /** 图片在这里顺时针转了几个 90°，还没存 */
  turns?: number;
  /** 转了也存不回去的原因；能存的是空的 */
  fixed?: string;
  line: number;
  col: number;
  /** 编辑器要跳到的行列（别的页要的，跳完清掉）；`top`：那一行放到最上面 */
  goto?: { line: number; col: number; top?: boolean };
  /** 编辑器里最上面看得见的是第几行（大纲照它高亮） */
  top?: number;
  /** 状态条上写的语言名 */
  lang: string;
  /** 编辑器里现在的文字（保存时取） */
  read?: () => string;
  /** 告诉编辑器：这些文字已经存好了 */
  saved?: (text: string) => void;
  /** 不在仓库里的（SSH 主机上的文件）：自己存，`force` 同 [`save`] */
  write?: (force: boolean) => Promise<boolean>;
}

/** 关掉这个仓库、目录打开着的文件（关了它的标签）。 */
export function dropDocs(repo: string): void {
  const here = spaces.get(repo);
  if (!here) return;
  here.docs.forEach(release);
  here.docs = [];
  here.active = "";
  bump();
}

/** 这个仓库里有没保存的文件（移除仓库前查）。 */
export function unsavedIn(repo: string): boolean {
  return spaces.get(repo)?.docs.some((doc) => doc.dirty) ?? false;
}

export function docs(): Doc[] {
  void ftick.value;
  return space().docs;
}

export function activeDoc(): Doc | null {
  void ftick.value;
  const here = space();
  return here.docs.find((doc) => doc.path === here.active) ?? null;
}

/** 这个仓库上次看的文件。 */
export function activeOf(repo: string): string {
  return spaces.get(repo)?.active ?? "";
}

/** 核对正在看的文件。 */
export function checkActive(): void {
  const here = space();
  const doc = here.docs.find((one) => one.path === here.active);
  if (doc) void check(doc);
}

export function docOf(path: string): Doc | undefined {
  return space().docs.find((doc) => doc.path === path);
}

/** 分块读完工作区里的一个文件。`seen`：一次就读完的，这时它的样子（带内容的散列）。 */
export async function readAll(
  repo: string,
  path: string,
  size: number,
  progress?: (done: number) => void,
  seen?: (stat: FsStat) => void,
): Promise<Uint8Array> {
  const live = connection();
  if (!live) throw new Error(t("未连接"));
  const parts: Uint8Array[] = [];
  let done = 0;
  for (;;) {
    const { result, payload } = await live.fetch<FsStat>("fs.read", { repo, path, offset: done, len: READ });
    if (result.sum) seen?.(result);
    parts.push(payload);
    done += payload.length;
    progress?.(done);
    if (payload.length < READ || done >= size) break;
  }
  if (parts.length === 1) return parts[0];
  const whole = new Uint8Array(done);
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}

/** 文件开头的一段。 */
async function readPart(repo: string, path: string, len: number): Promise<Uint8Array> {
  const live = connection();
  if (!live) throw new Error(t("未连接"));
  return (await live.fetch<FsStat>("fs.read", { repo, path, offset: 0, len })).payload;
}

/** 主机上谁打开一个文件（同核心 `offers::OpenedBy`）：`files` 当目录打开（压缩包），`preview` 由插件转出来看，
 * 空的照普通文件。 */
export interface OpenedBy {
  kind: "files" | "preview" | "";
  /** `插件/编号` */
  key: string;
  /** 界面上写是哪个插件；随 Kuai 提供的是空的 */
  plugin: string;
  /** 能当文字打开的也先给预览看 */
  first: boolean;
  extension: string;
  /** 能打开它的几个，不止一个的能换 */
  choices: { key: string; label: string }[];
}

const NOBODY: OpenedBy = { kind: "", key: "", plugin: "", first: false, extension: "", choices: [] };

export function openerOf(path: string): OpenedBy {
  return JSON.parse(file_opener(machine(), path)) as OpenedBy;
}

/** 正在看的文件由谁打开（JSON）：插件变了、换了一个，跟着变。 */
export const openerKey = computed(() => {
  void tick.value;
  const doc = activeDoc();
  return doc ? file_opener(machine(), doc.path) : "";
});

/** 换了谁打开的：照新的来。 */
export function checkOpener(): void {
  const doc = activeDoc();
  if (doc?.state !== "ready") return;
  const now = openerOf(doc.path);
  if (JSON.stringify(now) === JSON.stringify(doc.by)) return;
  doc.by = now;
  if (doc.kind === "card") void load(doc);
  else if (viaPlugin(doc)) void render(doc);
  bump();
}

/** 换一个插件打开这种文件，记在主机上。 */
export async function pickOpener(extension: string, offer: string): Promise<void> {
  try {
    await rpc("plugin.opener.set", { extension, offer });
  } catch (err) {
    fail(tf("保存失败：{err}", { err: reason(err) }));
  }
}

/** 文字类的文件，切到了插件转出来的预览。 */
export function viaPlugin(doc: Doc): boolean {
  return doc.kind === "text" && doc.preview && doc.by.kind === "preview";
}

/** 有两面能切：Markdown、有插件能预览的文字。 */
export function twoSided(doc: Doc): boolean {
  return doc.kind === "text" && (doc.markdown || doc.by.kind === "preview");
}

const SIDES = "kuai.files.side";

/** 这种后缀先看哪一面：上次切到的，没切过的照插件说的。 */
function previewFirst(by: OpenedBy): boolean {
  return by.kind === "preview" && (saved<Record<string, boolean>>(SIDES, {})[by.extension] ?? by.first);
}

/** 请插件转出来，放进 `doc.shown`。转不了的回原因（没有插件能转的是空串），没问到的照样抛出去。 */
async function convert(doc: Doc): Promise<string> {
  const was = doc.shown?.sheet ?? 0;
  if (doc.by.kind !== "preview") {
    doc.shown = undefined;
    return "";
  }
  let data: PreviewData;
  try {
    data = await rpc<PreviewData>("fs.preview", { repo: doc.repo, path: doc.path, accept: ["html", "look"] });
  } catch (err) {
    doc.shown = undefined;
    if (!(err instanceof ApiError)) throw err;
    return err.code === "unsupported" ? "" : err.message;
  }
  const count = data.sheets?.length ?? 0;
  doc.shown = { data, layout: JSON.parse(preview_layout(JSON.stringify(data))) as PreviewLayout, sheet: was < count ? was : 0 };
  return "";
}

/** 文字类的预览：文件没变、还是那个插件的不重转。 */
export async function render(doc: Doc): Promise<void> {
  const version = () => `${doc.stat?.mtime}:${doc.stat?.size}:${doc.by.key}`;
  const now = version();
  if (doc.turning || (doc.shown && doc.shownOf === now)) return;
  doc.turning = true;
  doc.noview = undefined;
  bump();
  try {
    doc.noview = (await convert(doc)) || (doc.shown ? undefined : t("无法预览此文件"));
  } catch (err) {
    doc.noview = reason(err);
  }
  doc.shownOf = now;
  doc.turning = false;
  bump();
  // 转的时候文件又变了、换了插件
  if (viaPlugin(doc) && version() !== now) void render(doc);
}

/** 换一张工作表。 */
export function pickSheet(doc: Doc, at: number): void {
  if (!doc.shown || doc.shown.sheet === at) return;
  doc.shown.sheet = at;
  bump();
}

/** 读文件。`keepDraft`：磁盘变了自动重读的，读回来时这边已经开始改了就留着改的、当冲突问（同电脑版）。 */
async function load(doc: Doc, keepDraft = false): Promise<void> {
  const { repo, path } = doc;
  const before = doc.stat;
  try {
    const stat = await rpc<FsStat>("fs.stat", { repo, path });
    if (!stat.exists) throw new Error(t("文件不存在。"));
    if (stat.dir) throw new Error(tf("{path} 是目录", { path }));
    const how = JSON.parse(file_opening(path)) as Opening;
    doc.stat = stat;
    doc.gone = false;
    doc.conflict = false;
    doc.markdown = how.markdown;
    doc.by = openerOf(path);
    doc.note = undefined;
    if (how.pdf && is_pdf((await readPart(repo, path, 1024)))) {
      doc.kind = "pdf";
      doc.version += 1;
    } else if (how.kind === "opaque") {
      doc.kind = "card";
      doc.label = how.label;
    } else if (stat.size > how.limit) {
      doc.kind = "card";
      doc.label = t("大文件");
      doc.note = tf("编辑器文件大小上限：{limit}。", { limit: sizeText(how.limit) });
    } else {
      const bytes = await readAll(repo, path, stat.size, undefined, (now) => (doc.stat = now));
      if (how.kind === "image") {
        if (doc.url) URL.revokeObjectURL(doc.url);
        doc.kind = "image";
        doc.url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: how.mime }));
        doc.turns = 0;
        doc.dims = undefined;
        doc.fixed = archiveOf(path) || stat.readonly ? t("只读") : !can("fs_rotate") ? t("此主机的常驻进程版本过旧，请更新") : image_unsavable(bytes);
      } else {
        const decoded = JSON.parse(file_decode(bytes)) as Decoded;
        if (decoded.binary) {
          doc.kind = "card";
          doc.label = t("二进制文件");
        } else if (keepDraft && doc.dirty) {
          // 读的时候打了字：不盖掉，照旧的样子比，提示冲突
          doc.stat = before;
          doc.conflict = true;
        } else {
          doc.kind = "text";
          doc.text = decoded.text;
          doc.encoding = decoded.encoding;
          doc.encodingLabel = decoded.label;
          doc.bom = decoded.bom;
          doc.crlf = decoded.crlf;
          doc.readonly = decoded.readonly ?? (stat.readonly ? t("只读") : undefined);
          doc.dirty = false;
          doc.version += 1;
          if (!doc.picked) doc.preview = previewFirst(doc.by);
          doc.picked = true;
        }
      }
    }
    if (doc.kind === "card") {
      const why = await convert(doc);
      if (why) {
        doc.label = why;
        doc.note = undefined;
      }
    } else if (viaPlugin(doc)) void render(doc);
    doc.state = "ready";
    doc.error = undefined;
  } catch (err) {
    doc.state = "error";
    doc.error = reason(err);
  }
  bump();
}

export function blank(repo: string, path: string, keep: boolean): Doc {
  return {
    repo, path, keep, state: "loading", kind: "text", markdown: false, text: "", encoding: "utf8", encodingLabel: "UTF-8",
    bom: false, crlf: false, version: 0, dirty: false, conflict: false, gone: false, saving: false, preview: false, picked: false, line: 1, col: 1,
    lang: "", wrap: (JSON.parse(file_opening(path)) as Opening).wrap, by: NOBODY,
  };
}

/** 打开一个文件（只动状态，不换地址）。`keep` 假是预览：占着预览的那个标签。 */
export function show(path: string, keep: boolean, asPreview = false): void {
  const here = space();
  let doc = here.docs.find((one) => one.path === path);
  if (!doc) {
    doc = blank(here.repo, path, keep);
    doc.preview = doc.picked = asPreview;
    // 没改过的预览标签：新开的（要保留的也算）占它的位置（同电脑版）
    const preview = here.docs.findIndex((one) => !one.keep && !one.dirty);
    if (preview >= 0) {
      release(here.docs[preview]);
      here.docs[preview] = doc;
    } else here.docs.push(doc);
    void load(doc);
  } else {
    if (keep) doc.keep = true;
    if (asPreview) setPreview(doc, true);
    if (doc.state === "idle") {
      doc.state = "loading";
      void load(doc);
    }
  }
  here.active = path;
  reveal(path);
  bump();
}

/** 上次开着、还没读过的那个文件（重开页面以后）：显示着就读。 */
export function readActive(): void {
  const doc = activeDoc();
  if (doc?.state !== "idle") return;
  doc.state = "loading";
  void load(doc);
}

/** 别的页要文件页做的：打开文件后跳到的行列、要展开的目录。 */
let wanted: { repo: string; path: string; line?: number; col?: number; dir?: boolean } | null = null;

/** 别的页里的「在文件页中打开」：文件（`line`、`col` 跳到那里），目录（`dir`）在树里展开（左栏收着的展开：目录只在
 *  树里看得到）。 */
export function openInFiles(repo: string, path: string, at: { line?: number; col?: number; dir?: boolean } = {}): void {
  // 压缩包在树里展开
  if (foldered(split(path)[1])) at = { dir: true };
  wanted = { repo, path, ...at };
  if (at.dir && sideHidden.value) toggleSide();
  go(filesUrl(repo, at.dir ? "" : path));
}

/** 文件页换好了仓库 `repo`：照别的页要的做。 */
export function takeWanted(repo: string): { path: string; dir: boolean } | null {
  const want = wanted;
  if (!want || want.repo !== repo) return null;
  wanted = null;
  if (want.dir) {
    if (want.path) expandDir(want.path);
    return { path: want.path, dir: true };
  }
  const doc = docOf(want.path);
  if (doc) {
    // 同电脑版：从别的页打开的保留
    doc.keep = true;
    if (want.line) {
      doc.goto = { line: want.line, col: want.col ?? 1 };
      // 要跳到行的看源文件
      doc.preview = false;
      doc.picked = true;
    }
    bump();
  }
  return { path: want.path, dir: false };
}

/** 打开一个文件并换到它的地址。`asPreview`：Markdown、插件能预览的看预览（「打开预览」）。 */
export function openFile(path: string, keep = false, asPreview = false): void {
  show(path, keep, asPreview);
  go(filesUrl(repoPath.value, path));
}

function release(doc: Doc): void {
  if (doc.url) URL.revokeObjectURL(doc.url);
  doc.read = undefined;
  doc.saved = undefined;
}

/** 关掉一个标签；有没保存的修改先问。 */
export async function closeDoc(path: string): Promise<void> {
  const here = space();
  const doc = here.docs.find((one) => one.path === path);
  if (!doc) return;
  if (doc.dirty) {
    const ok = await confirm({
      title: tf("放弃对 {name} 的修改？", { name: split(path)[1] }),
      body: t("关闭将丢失未保存的修改。"),
      action: t("放弃修改"),
      danger: true,
    });
    if (!ok) return;
  }
  const at = here.docs.indexOf(doc);
  if (at < 0) return;
  here.docs.splice(at, 1);
  release(doc);
  if (here.active === path) {
    const next = here.docs[Math.min(at, here.docs.length - 1)];
    here.active = next?.path ?? "";
    if (here.repo === repoPath.value) go(filesUrl(here.repo, here.active), true);
  }
  bump();
}

/** 核对磁盘上的文件：变了而这边没改过的重新读，改过的提示冲突。 */
async function check(doc: Doc): Promise<void> {
  if (doc.state !== "ready" || doc.saving || !doc.stat) return;
  let now: FsStat;
  try {
    now = await rpc<FsStat>("fs.stat", { repo: doc.repo, path: doc.path });
  } catch {
    return;
  }
  if (doc.saving) return;
  if (!now.exists) {
    if (!doc.gone) {
      doc.gone = true;
      // 改着的文件被删了：同电脑版，当冲突问
      if (doc.dirty && doc.kind === "text") doc.conflict = true;
      bump();
    }
    return;
  }
  const same = now.mtime === doc.stat.mtime && now.size === doc.stat.size;
  if (same && !doc.gone) return;
  if (doc.dirty && doc.kind === "text") {
    if (!doc.conflict || doc.gone) {
      doc.conflict = true;
      doc.gone = false;
      bump();
    }
    return;
  }
  await load(doc, true);
}

/** 照磁盘上的重新读（丢掉没保存的修改）。 */
export function reload(doc: Doc): void {
  doc.dirty = false;
  void load(doc);
}

/** 留着这边的修改：记下磁盘上现在的样子，再保存时和它比。 */
export async function keepMine(doc: Doc): Promise<void> {
  doc.conflict = false;
  bump();
  try {
    const now = await rpc<FsStat>("fs.stat", { repo: doc.repo, path: doc.path });
    if (now.exists) doc.stat = now;
    else doc.gone = true;
    bump();
  } catch {
    // 下次保存时再比
  }
}

/** 保存；`force` 是不管磁盘上变没变都换掉。存成了是 true。 */
export async function save(doc: Doc, force = false): Promise<boolean> {
  if (doc.kind !== "text" || doc.state !== "ready" || doc.saving) return false;
  // 按钮、Ctrl+S 一样：改过的、或者被删了要重建的才写（同电脑版）
  if (!force && !doc.dirty && !doc.gone) return false;
  if (doc.write) return doc.write(force);
  if (doc.readonly) {
    fail(doc.readonly);
    return false;
  }
  const text = doc.read?.() ?? doc.text;
  const bytes = file_encode(text, doc.encoding, doc.bom, doc.crlf);
  doc.saving = true;
  bump();
  try {
    const params: Record<string, unknown> = { repo: doc.repo, path: doc.path };
    if (doc.gone) params.create = true;
    else if (!force && doc.stat) params.expect = { mtime: doc.stat.mtime, size: doc.stat.size, sum: doc.stat.sum };
    const done = await rpc<{ conflict?: boolean; stat: FsStat }>("fs.write", params, bytes);
    if (done.conflict) {
      doc.conflict = true;
      doc.gone = !done.stat.exists;
      return false;
    }
    doc.stat = done.stat;
    doc.text = text.includes("\r\n") ? text.replace(/\r\n/g, "\n") : text;
    doc.saved?.(text);
    doc.dirty = (doc.read?.() ?? text) !== text;
    doc.conflict = false;
    doc.gone = false;
    doc.keep = true;
    if (viaPlugin(doc)) void render(doc);
    return true;
  } catch (err) {
    fail(tf("保存失败：{err}", { err: reason(err) }));
    return false;
  } finally {
    doc.saving = false;
    bump();
    refresh();
  }
}

/** 图片照现在转的方向存回文件（JPEG 只改方向的标记，别的转像素，都不损失画质）。 */
export async function saveTurn(doc: Doc): Promise<void> {
  if (doc.kind !== "image" || !doc.turns || doc.fixed || doc.saving || !doc.stat) return;
  doc.saving = true;
  bump();
  try {
    const { mtime, size } = doc.stat;
    const done = await rpc<{ conflict?: boolean }>("fs.rotate", { repo: doc.repo, path: doc.path, turns: doc.turns, expect: { mtime, size } });
    if (done.conflict) fail(t("其他程序已修改此文件，旋转未保存。"));
    doc.keep = true;
    await load(doc);
  } catch (err) {
    fail(tf("保存失败：{err}", { err: reason(err) }));
  } finally {
    doc.saving = false;
    bump();
    refresh();
  }
}

/** 编辑器里的文字变了。 */
export function edited(doc: Doc, dirty: boolean): void {
  if (doc.dirty === dirty && doc.keep) return;
  doc.dirty = dirty;
  // 撤销回了保存的样子：冲突不用问了，磁盘上的下次核对时读回来（同电脑版）
  if (!dirty && doc.conflict && !doc.gone) doc.conflict = false;
  doc.keep = true;
  bump();
}

export function moved(doc: Doc, line: number, col: number): void {
  if (doc.line === line && doc.col === col) return;
  doc.line = line;
  doc.col = col;
  bump();
}

export function named(doc: Doc, lang: string): void {
  if (doc.lang === lang) return;
  doc.lang = lang;
  bump();
}

/** 换一面看。`chosen`：用户切的，同一种后缀的下次先看这一面。 */
export function setPreview(doc: Doc, on: boolean, chosen = false): void {
  doc.preview = on;
  doc.picked = true;
  if (chosen && doc.by.kind === "preview") {
    localStorage.setItem(SIDES, JSON.stringify({ ...saved<Record<string, boolean>>(SIDES, {}), [doc.by.extension]: on }));
  }
  if (viaPlugin(doc)) void render(doc);
  bump();
}

losable("edits", () => [...spaces.values()].reduce((all, here) => all + here.docs.filter((doc) => doc.dirty).length, 0));
losable("transfers", () => transfers.value.length);

/** 仓库 `repo`（文件页按它开的）有几个文件没保存。 */
export function dirtyIn(repo: string): number {
  return spaces.get(repo)?.docs.filter((doc) => doc.dirty).length ?? 0;
}

// ---------- 新建、重命名、删除 ----------

function taken(dir: string, name: string): boolean {
  const first = name.split("/")[0].toLowerCase();
  return (space().dirs.get(dir) ?? []).some((entry) => entry.name.toLowerCase() === first) && !name.includes("/");
}

async function askName(title: string, dir: string, value: string, action: string, nested: boolean, placeholder: string): Promise<string | null> {
  const got = await form({
    title,
    width: 520,
    note: nested ? (dir ? tf("位置：{dir}。名称中可用 / 创建上级目录。", { dir }) : t("位置：仓库根目录。名称中可用 / 创建上级目录。")) : undefined,
    fields: [{ name: "name", value, placeholder }],
    action,
    validate: (values) => {
      const name = String(values.name);
      if (name === value && value) return null;
      // 没填时按钮灰着，不先报错
      if (!name) return "";
      // 重命名只改大小写不算重名
      const same = !!value && name.toLowerCase() === value.toLowerCase();
      return file_name_error(name, nested) ?? (!same && taken(dir, name) ? tf("{name} 已存在", { name: name.split("/")[0] }) : null);
    },
  });
  return got ? String(got.name) : null;
}

export async function newFile(dir: string): Promise<void> {
  const repo = repoPath.value;
  const name = await askName(t("新建文件"), dir, "", t("新建"), true, t("文件名，例如 notes.md"));
  if (!name) return;
  const path = join(dir, name);
  try {
    await rpc("fs.write", { repo, path, create: true }, new Uint8Array());
    await relist(split(path)[0]);
    openFile(path, true);
  } catch (err) {
    fail(tf("新建失败：{err}", { err: reason(err) }));
  }
}

export async function newDir(dir: string): Promise<void> {
  const repo = repoPath.value;
  const name = await askName(t("新建文件夹"), dir, "", t("新建"), true, t("文件夹名"));
  if (!name) return;
  const path = join(dir, name);
  try {
    await rpc("fs.mkdir", { repo, path });
    await relist(split(path)[0]);
    const here = space(repo);
    here.open.add(path);
    reveal(join(path, "x"));
    void list(path, repo);
  } catch (err) {
    fail(tf("新建失败：{err}", { err: reason(err) }));
  }
}

/** 重读一个目录和它的各级上级（新建带目录的名字时，上面几层可能是刚建的）。 */
async function relist(dir: string): Promise<void> {
  const here = space();
  const level: string[] = [""];
  for (let at = dir; at; at = split(at)[0]) level.push(at);
  await Promise.all(level.filter((one) => one === "" || here.dirs.has(one) || here.open.has(one)).map((one) => list(one)));
}

export async function rename(path: string): Promise<void> {
  const repo = repoPath.value;
  const [dir, old] = split(path);
  const name = await askName(tf("重命名 {name}", { name: old }), dir, old, t("重命名"), false, t("新名称"));
  if (!name || name === old) return;
  const to = join(dir, name);
  try {
    await rpc("fs.rename", { repo, path, to });
  } catch (err) {
    fail(tf("重命名失败：{err}", { err: reason(err) }));
    return;
  }
  // 开着的文件、展开和固定的目录跟着改名
  const here = space(repo);
  const swap = (one: string) => (one === path ? to : one.startsWith(`${path}/`) ? to + one.slice(path.length) : one);
  for (const doc of here.docs) doc.path = swap(doc.path);
  const wasActive = here.active;
  here.active = swap(here.active);
  here.open = new Set([...here.open].map(swap));
  for (const [key, items] of [...here.dirs]) {
    if (swap(key) !== key) {
      here.dirs.delete(key);
      here.dirs.set(swap(key), items);
    }
  }
  if (pinned().some((one) => swap(one) !== one)) {
    pins.value = { ...pins.value, [repo]: pinned().map(swap) };
    localStorage.setItem(PINS, JSON.stringify(pins.value));
  }
  keepOpen(here);
  if (here.active !== wasActive) go(filesUrl(repo, here.active), true);
  await list(dir, repo);
  bump();
}

export async function remove(path: string, dir: boolean): Promise<void> {
  const repo = repoPath.value;
  const name = split(path)[1];
  const ok = await confirm({
    title: tf("删除 {name}？", { name }),
    body: dir ? t("将从主机永久删除目录及全部内容，无法撤销。") : t("将从主机上永久删除此文件，无法撤销。"),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return;
  try {
    // 同电脑版：目录连里面的一起删，符号链接只删链接
    await rpc("fs.remove", { repo, path });
  } catch (err) {
    fail(tf("删除失败：{err}", { err: reason(err) }));
    return;
  }
  const here = space(repo);
  const inside = (one: string) => one === path || one.startsWith(`${path}/`);
  // 删掉的文件开着而没改过的，标签一起关
  const closing = here.docs.filter((doc) => inside(doc.path) && !doc.dirty);
  for (const doc of closing) release(doc);
  here.docs = here.docs.filter((doc) => !closing.includes(doc));
  for (const doc of here.docs) if (inside(doc.path)) doc.gone = true;
  if (!here.docs.some((doc) => doc.path === here.active)) {
    here.active = here.docs[0]?.path ?? "";
    go(filesUrl(repo, here.active), true);
  }
  if (pinned().some(inside)) {
    pins.value = { ...pins.value, [repo]: pinned().filter((one) => !inside(one)) };
    localStorage.setItem(PINS, JSON.stringify(pins.value));
  }
  await list(split(path)[0], repo);
  bump();
}

// ---------- 上传、下载 ----------

export interface Transfer {
  id: number;
  up: boolean;
  /** 正在传的文件名 */
  name: string;
  /** 第几个、共几个 */
  at: number;
  total: number;
  /** 已传、总共的字节 */
  done: number;
  size: number;
  cancel: () => void;
}

export const transfers = signal<Transfer[]>([]);
let nextTransfer = 1;

function track(transfer: Transfer): (patch?: Partial<Transfer>) => void {
  transfers.value = [...transfers.value, transfer];
  return (patch) => {
    if (!patch) transfers.value = transfers.value.filter((one) => one.id !== transfer.id);
    else transfers.value = transfers.value.map((one) => (one.id === transfer.id ? Object.assign(transfer, patch) : one));
  };
}

export interface Picked {
  /** 相对目标目录的路径 */
  rel: string;
  /** 没有的是空目录（拖进来的），或者读不到（看 `error`） */
  file?: File;
  /** 这一项读不到（刚被删掉、没有权限）：原因 */
  error?: string;
}

interface Entry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
  file(done: (file: File) => void, fail: (err: unknown) => void): void;
  createReader(): { readEntries(done: (entries: Entry[]) => void, fail: (err: unknown) => void): void };
}

type Item2 = DataTransferItem & { webkitGetAsEntry(): unknown };

/** 拖进来的东西里的全部文件（目录一层层进去），超过 `max` 个就不再往下找。读不到的记着原因。 */
export async function dropped(data: DataTransfer, max = Infinity): Promise<Picked[]> {
  const roots: Entry[] = [];
  const loose: File[] = [];
  for (const item of Array.from(data.items)) {
    if (item.kind !== "file") continue;
    const entry = (item as Item2).webkitGetAsEntry?.() as Entry | null | undefined;
    if (entry) roots.push(entry);
    else {
      const file = item.getAsFile();
      if (file) loose.push(file);
    }
  }
  const found: Picked[] = loose.map((file) => ({ rel: file.name, file }));
  const walk = async (entry: Entry, dir: string): Promise<void> => {
    if (found.length > max) return;
    const rel = join(dir, entry.name);
    if (entry.isFile) {
      const file = await new Promise<File>((done, bad) => entry.file(done, bad)).catch(reason);
      found.push(typeof file === "string" ? { rel, error: file } : { rel, file });
      return;
    }
    const reader = entry.createReader();
    let any = false;
    for (;;) {
      const batch = await new Promise<Entry[]>((done, bad) => reader.readEntries(done, bad)).catch(reason);
      if (typeof batch === "string") {
        found.push({ rel, error: batch });
        return;
      }
      if (batch.length === 0) break;
      any = true;
      for (const child of batch) await walk(child, rel);
    }
    // 空目录也建出来（同电脑版）
    if (!any) found.push({ rel });
  };
  for (const root of roots) await walk(root, "");
  return found;
}

/** 选文件的对话框选出来的。 */
export function pickFiles(): Promise<Picked[]> {
  return new Promise((done) => {
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    input.onchange = () => done(Array.from(input.files ?? []).map((file) => ({ rel: file.name, file })));
    input.oncancel = () => done([]);
    input.click();
  });
}

/** 计划里哪些文件主机上已经有了：从 `dir` 往下一层层列，只进计划里有的目录。同名不分大小写。 */
async function existing(repo: string, dir: string, picked: Picked[]): Promise<Map<string, FsEntry>> {
  const found = new Map<string, FsEntry>();
  const walk = async (sub: string, rels: string[]): Promise<void> => {
    let items: FsEntry[];
    try {
      items = (await rpc<{ items: FsEntry[] }>("fs.list", { repo, path: join(dir, sub) })).items;
    } catch {
      return;
    }
    const byName = new Map(items.map((entry) => [entry.name.toLowerCase(), entry]));
    const deeper = new Map<string, string[]>();
    for (const rel of rels) {
      const rest = sub ? rel.slice(sub.length + 1) : rel;
      const [first, ...more] = rest.split("/");
      const entry = byName.get(first.toLowerCase());
      if (!entry) continue;
      if (more.length === 0) found.set(rel, entry);
      else if (entry.dir) deeper.set(join(sub, first), [...(deeper.get(join(sub, first)) ?? []), rel]);
    }
    for (const [next, inside] of deeper) await walk(next, inside);
  };
  await walk("", picked.map((one) => one.rel));
  return found;
}

/** 把这台电脑上的文件传到仓库的 `dir` 里。重名的先问。 */
export async function upload(dir: string, picked: Picked[]): Promise<void> {
  const repo = repoPath.value;
  if (picked.length === 0) return;
  if (picked.length > UPLOAD_MAX) {
    fail(tf("文件超过 {max} 个，请分批上传。", { max: UPLOAD_MAX }));
    return;
  }
  const wrong = (one: Picked) => one.error ?? file_name_error(one.rel, true);
  const bad = picked.find(wrong);
  if (bad) {
    fail(tf("{name} 上传失败：{err}", { name: bad.rel, err: wrong(bad) ?? "" }));
    return;
  }
  let stop = false;
  let uploadId = "";
  // 先列出主机上已有的（同电脑版「正在准备上传…」）
  const update = track({ id: nextTransfer++, up: true, name: "", at: 0, total: picked.length, done: 0, size: 0, cancel: () => (stop = true) });
  const have = await existing(repo, dir, picked);
  const isDir = new Set(picked.filter((one) => !one.file).map((one) => one.rel));
  const blocked = [...have].find(([rel, entry]) => entry.dir !== isDir.has(rel));
  if (blocked) {
    update();
    fail(tf("{path} 是目录", { path: join(dir, blocked[0]) }));
    return;
  }
  // 已有的空目录不用再建
  picked = picked.filter((one) => one.file || !have.has(one.rel));
  let overwrite = false;
  if (have.size > 0 && picked.some((one) => one.file && have.has(one.rel))) {
    const names = [...have.keys()].filter((rel) => !isDir.has(rel));
    let list = names.slice(0, 8).map((name) => `  ${name}`).join("\n");
    if (names.length > 8) list += `\n  ${tf("等 {count} 个文件", { count: names.length })}`;
    const answer = await confirmAlt({
      title: t("覆盖同名文件？"),
      body: tf("覆盖 {place} 中以下 {count} 个同名文件后无法恢复：\n\n{list}", { place: dir || nameOfRepo(repo), count: names.length, list }),
      action: t("仅上传新文件"),
      alt: t("覆盖"),
    });
    if (answer === false || stop) return update();
    overwrite = answer === "alt";
    if (!overwrite) picked = picked.filter((one) => !one.file || !have.has(one.rel));
  }
  if (picked.length === 0 || stop) return update();
  let count = 0;
  try {
    for (const [index, one] of picked.entries()) {
      if (stop) throw new Error("");
      update({ name: split(one.rel)[1], at: index + 1, total: picked.length, done: 0, size: one.file?.size ?? 0 });
      if (!one.file) {
        await rpc("fs.mkdir", { repo, path: join(dir, one.rel) });
        count += 1;
        continue;
      }
      const old = have.get(one.rel);
      const first: Record<string, unknown> = { repo, path: join(dir, one.rel), overwrite: overwrite && !!old };
      if (old && overwrite) first.expect = { mtime: old.mtime ?? 0, size: old.size ?? 0 };
      uploadId = "";
      let at = 0;
      do {
        if (stop) throw new Error("");
        const file = one.file;
        const chunk = new Uint8Array(await file.slice(at, at + CHUNK).arrayBuffer());
        at += chunk.length;
        const done = at >= file.size;
        const reply = await rpc<{ upload: string }>("fs.upload", uploadId ? { upload: uploadId, done } : { ...first, done }, chunk);
        uploadId = done ? "" : reply.upload;
        update({ done: at });
      } while (at < one.file.size);
      count += 1;
    }
  } catch (err) {
    if (uploadId) void rpc("fs.upload", { upload: uploadId, abort: true }).catch(() => undefined);
    if (!stop) fail(tf("{name} 上传失败：{err}", { name: picked[count]?.rel ?? "", err: reason(err) }));
  } finally {
    update();
    // 传完在树上露出目标目录（同电脑版）
    const here = space(repo);
    if (dir) {
      reveal(join(dir, "·"));
      here.open.add(dir);
    }
    refresh(true);
    for (const doc of here.docs) void check(doc);
    if (dir) requestAnimationFrame(() => document.querySelector(`.ftree [data-path="${CSS.escape(dir)}"]`)?.scrollIntoView({ block: "nearest" }));
  }
}

/** 把一个文件下载到这台电脑。`repo`：不是文件页开着的仓库时给。 */
export async function download(path: string, repo = repoPath.value): Promise<void> {
  const name = split(path)[1];
  let stat: FsStat;
  try {
    stat = await rpc<FsStat>("fs.stat", { repo, path });
    if (!stat.exists) throw new Error(t("文件不存在。"));
  } catch (err) {
    fail(tf("下载 {name} 失败：{err}", { name, err: reason(err) }));
    return;
  }
  const streaming = stat.size >= STREAM_FROM;
  if (!streaming && stat.size > MEMORY_MAX) {
    fail(tf("下载 {name} 失败：{err}", { name, err: t("文件过大") }));
    return;
  }
  const out = await sink(name, true);
  if (!out) return;
  void streaming;
  let stop = false;
  const update = track({ id: nextTransfer++, up: false, name, at: 1, total: 1, done: 0, size: stat.size, cancel: () => (stop = true) });
  try {
    const live = connection();
    if (!live) throw new Error(t("未连接"));
    let done = 0;
    for (;;) {
      if (stop) throw new Error("");
      const { payload } = await live.fetch("fs.read", { repo, path, offset: done, len: READ });
      await out.write(payload);
      done += payload.length;
      update({ done });
      if (payload.length < READ || done >= stat.size) break;
    }
    await out.close();
  } catch (err) {
    await out.abort().catch(() => undefined);
    if (!stop) fail(tf("下载 {name} 失败：{err}", { name, err: reason(err) }));
  } finally {
    update();
  }
}

/** 把一个目录打包成 zip（不压缩）下载到这台电脑。 */
export async function downloadDir(dir: string): Promise<void> {
  const repo = repoPath.value;
  const name = `${split(dir)[1] || split(repo.replace(/[\\/]+$/, "").replace(/\\/g, "/"))[1] || "files"}.zip`;
  // 先数清楚有多少：一层层列
  const files: { path: string; size: number; mtime: number }[] = [];
  const dirs: string[] = [];
  try {
    const walk = async (at: string): Promise<void> => {
      const { items } = await rpc<{ items: FsEntry[] }>("fs.list", { repo, path: at });
      for (const entry of items) {
        const path = join(at, entry.name);
        if (entry.dir && !entry.link) {
          dirs.push(path);
          await walk(path);
        } else if (!entry.dir) files.push({ path, size: entry.size ?? 0, mtime: entry.mtime ?? 0 });
        if (files.length > UPLOAD_MAX) throw new Error(tf("文件超过 {max} 个，请分批上传。", { max: UPLOAD_MAX }));
      }
    };
    await walk(dir);
  } catch (err) {
    fail(tf("下载 {name} 失败：{err}", { name, err: reason(err) }));
    return;
  }
  const total = files.reduce((sum, file) => sum + file.size, 0);
  // 不带 ZIP64：整个包得在 4 GB 以内，项数不过 65535
  if (total > ZIP_BYTES_MAX || files.length + dirs.length > ZIP_ITEMS_MAX) {
    fail(tf("下载 {name} 失败：{err}", { name, err: t("文件过大") }));
    return;
  }
  const streaming = total >= STREAM_FROM;
  if (!streaming && total > MEMORY_MAX) {
    fail(tf("下载 {name} 失败：{err}", { name, err: t("文件过大") }));
    return;
  }
  const out = await sink(name, streaming);
  if (!out) return;
  let stop = false;
  const update = track({ id: nextTransfer++, up: false, name, at: 0, total: files.length, done: 0, size: total, cancel: () => (stop = true) });
  const base = dir ? dir.length + 1 : 0;
  try {
    const live = connection();
    if (!live) throw new Error(t("未连接"));
    let sent = 0;
    const items: ZipItem[] = [
      ...dirs.map((sub) => ({ path: `${sub.slice(base)}/`, mtime: 0, read: null })),
      ...files.map((file, index) => ({
        path: file.path.slice(base),
        mtime: file.mtime,
        read: async function* () {
          update({ name: split(file.path)[1], at: index + 1 });
          let done = 0;
          for (;;) {
            if (stop) throw new Error("");
            const { payload } = await live.fetch("fs.read", { repo, path: file.path, offset: done, len: READ });
            done += payload.length;
            sent += payload.length;
            update({ done: sent });
            if (payload.length > 0) yield payload;
            if (payload.length < READ) break;
          }
        },
      })),
    ];
    await writeZip(out, items);
    await out.close();
  } catch (err) {
    await out.abort().catch(() => undefined);
    if (!stop) fail(tf("下载 {name} 失败：{err}", { name, err: reason(err) }));
  } finally {
    update();
  }
}

/** 读一个文件（Markdown 预览里的图片）：只认仓库里的。 */
export async function readInside(path: string, limit: number): Promise<Uint8Array | null> {
  const live = connection();
  if (!live) return null;
  try {
    const { result, payload } = await live.fetch<FsStat>("fs.read", { repo: repoPath.value, path, confine: true, whole: limit });
    if (!result.exists || result.size > limit) return null;
    return result.size <= payload.length ? payload : await readAll(repoPath.value, path, result.size);
  } catch {
    return null;
  }
}
