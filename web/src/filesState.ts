// 文件页的状态：目录树（一层层列）、打开着的文件、保存和冲突、上传下载。规矩（怎么打开、编码、名字、
// 过滤、改动标记）在核心里（crates/fr-web 的 files.rs），这里管请求和通知界面重画。
import { computed, signal } from "@preact/signals";
import { FileIndex, file_decode, file_encode, file_name_error, file_opening } from "./core/fr_web";
import { current, nameOf as nameOfRepo, repoPath, rtick, slugOf } from "./gitState";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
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
  readonly?: boolean;
}

interface Opening {
  kind: "text" | "image" | "opaque";
  mime?: string;
  label?: string;
  limit: number;
  markdown: boolean;
}

interface Decoded {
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
const UPLOAD_MAX = 5000;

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

export function sizeText(size: number): string {
  if (size < 1024) return `${size} B`;
  if (size < 1 << 20) return `${(size / 1024).toFixed(size < 10 << 10 ? 1 : 0)} KB`;
  if (size < 1 << 30) return `${(size / (1 << 20)).toFixed(1)} MB`;
  return `${(size / (1 << 30)).toFixed(2)} GB`;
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
function bump(): void {
  ftick.value += 1;
  window.clearTimeout(keeping);
  keeping = window.setTimeout(keepDocs, 500);
}

const OPEN = "kuai.files.open";
/** 各仓库打开着的文件、正在看的（刷新页面后还在） */
const DOCS = "kuai.files.docs";
const PINS = "kuai.files.pins";
const IGNORED = "kuai.files.ignored";
const WRAP = "kuai.files.wrap";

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
      doc.preview = (JSON.parse(file_opening(one.path)) as Opening).markdown;
      return doc;
    });
    found = {
      repo,
      dirs: new Map(),
      broken: new Map(),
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

export const showIgnored = signal(localStorage.getItem(IGNORED) === "1");
export const wrap = signal(localStorage.getItem(WRAP) === "1");

export function toggleIgnored(): void {
  showIgnored.value = !showIgnored.value;
  localStorage.setItem(IGNORED, showIgnored.value ? "1" : "0");
}

export function toggleWrap(): void {
  wrap.value = !wrap.value;
  localStorage.setItem(WRAP, wrap.value ? "1" : "0");
}

function sorted(items: FsEntry[]): FsEntry[] {
  const key = (entry: FsEntry) => entry.name.toLowerCase();
  return items.sort((a, b) => Number(!!b.dir) - Number(!!a.dir) || (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0));
}

/** 列一层目录；和上次一样就不重画。 */
async function list(dir: string, repo = repoPath.value): Promise<void> {
  const here = space(repo);
  try {
    const { items } = await rpc<{ items: FsEntry[] }>("fs.list", { repo, path: dir });
    const next = sorted(items);
    const same = JSON.stringify(here.dirs.get(dir)) === JSON.stringify(next);
    here.dirs.set(dir, next);
    if (here.broken.delete(dir) || !same) bump();
  } catch (err) {
    // 目录没了：收起来，下次不再列
    if (dir && here.dirs.has(dir)) {
      here.dirs.delete(dir);
      here.open.delete(dir);
    } else here.broken.set(dir, reason(err));
    bump();
  }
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
      for (const dir of here.open) if (here.dirs.has(dir) || dirShown(here, dir)) void list(dir, repo);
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
  size: number;
}

/** 树上现在列着的行。 */
export function treeRows(): TreeRow[] {
  void ftick.value;
  const here = space();
  const rows: TreeRow[] = [];
  const walk = (dir: string, depth: number, inherited: boolean) => {
    for (const entry of here.dirs.get(dir) ?? []) {
      const path = join(dir, entry.name);
      const ignored = inherited || here.ignored.has(path);
      if (ignored && !showIgnored.value) continue;
      const open = !!entry.dir && here.open.has(path);
      rows.push({ path, name: entry.name, depth, dir: !!entry.dir, link: !!entry.link, open, ignored, size: entry.size ?? 0 });
      if (open) walk(path, depth + 1, ignored);
    }
  };
  walk("", 0, false);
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
  files: Record<string, [letter: string, color: string]>;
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
    here.index = new FileIndex(JSON.stringify(treeRows().filter((row) => !row.dir).map((row) => row.path)));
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
  return here.index ? (JSON.parse(here.index.filter(typed)) as Match[]) : null;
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
  /** `text` 进编辑器；`image` 直接显示；`card` 不在这里显示（`label` 是原因） */
  kind: "text" | "image" | "card";
  label?: string;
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
  /** Markdown：看预览 */
  preview: boolean;
  /** 图片的地址（`blob:`）和尺寸 */
  url?: string;
  line: number;
  col: number;
  /** 状态条上写的语言名 */
  lang: string;
  /** 编辑器里现在的文字（保存时取） */
  read?: () => string;
  /** 告诉编辑器：这些文字已经存好了 */
  saved?: (text: string) => void;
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

async function readAll(repo: string, path: string, size: number, progress?: (done: number) => void): Promise<Uint8Array> {
  const live = connection();
  if (!live) throw new Error(t("未连接"));
  const parts: Uint8Array[] = [];
  let done = 0;
  for (;;) {
    const { payload } = await live.fetch<FsStat>("fs.read", { repo, path, offset: done, len: READ });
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

async function load(doc: Doc): Promise<void> {
  const { repo, path } = doc;
  try {
    const stat = await rpc<FsStat>("fs.stat", { repo, path });
    if (!stat.exists) throw new Error(t("文件不存在"));
    if (stat.dir) throw new Error(tf("{path} 是目录", { path }));
    const how = JSON.parse(file_opening(path)) as Opening;
    doc.stat = stat;
    doc.gone = false;
    doc.conflict = false;
    doc.markdown = how.markdown;
    if (how.kind === "opaque") {
      doc.kind = "card";
      doc.label = how.label;
    } else if (stat.size > how.limit) {
      doc.kind = "card";
      doc.label = how.kind === "image" ? t("图片过大") : t("文件过大");
    } else {
      const bytes = await readAll(repo, path, stat.size);
      if (how.kind === "image") {
        if (doc.url) URL.revokeObjectURL(doc.url);
        doc.kind = "image";
        doc.url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: how.mime }));
      } else {
        const decoded = JSON.parse(file_decode(bytes)) as Decoded;
        if (decoded.binary) {
          doc.kind = "card";
          doc.label = t("二进制文件");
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
        }
      }
    }
    doc.state = "ready";
    doc.error = undefined;
  } catch (err) {
    doc.state = "error";
    doc.error = reason(err);
  }
  bump();
}

function blank(repo: string, path: string, keep: boolean): Doc {
  return {
    repo, path, keep, state: "loading", kind: "text", markdown: false, text: "", encoding: "utf8", encodingLabel: "UTF-8",
    bom: false, crlf: false, version: 0, dirty: false, conflict: false, gone: false, saving: false, preview: false, line: 1, col: 1,
    lang: "",
  };
}

/** 打开一个文件（只动状态，不换地址）。`keep` 假是预览：占着预览的那个标签。 */
export function show(path: string, keep: boolean): void {
  const here = space();
  let doc = here.docs.find((one) => one.path === path);
  if (!doc) {
    doc = blank(here.repo, path, keep);
    // Markdown 先看预览
    doc.preview = (JSON.parse(file_opening(path)) as Opening).markdown;
    const preview = here.docs.findIndex((one) => !one.keep && !one.dirty);
    if (!keep && preview >= 0) {
      release(here.docs[preview]);
      here.docs[preview] = doc;
    } else here.docs.push(doc);
    void load(doc);
  } else {
    if (keep) doc.keep = true;
    if (doc.state === "idle") {
      doc.state = "loading";
      void load(doc);
    }
  }
  here.active = path;
  reveal(path);
  bump();
}

/** 别的页里的「在文件页中打开」。 */
export function openInFiles(repo: string, path: string): void {
  go(filesUrl(repo, path));
}

/** 打开一个文件并换到它的地址。 */
export function openFile(path: string, keep = false): void {
  show(path, keep);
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
  await load(doc);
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
    else if (!force && doc.stat) params.expect = { mtime: doc.stat.mtime, size: doc.stat.size };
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

/** 编辑器里的文字变了。 */
export function edited(doc: Doc, dirty: boolean): void {
  if (doc.dirty === dirty && doc.keep) return;
  doc.dirty = dirty;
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

export function setPreview(doc: Doc, on: boolean): void {
  doc.preview = on;
  bump();
}

/** 有没保存的修改（关页面前要问）。 */
export function anyDirty(): boolean {
  for (const here of spaces.values()) if (here.docs.some((doc) => doc.dirty)) return true;
  return false;
}

// ---------- 新建、重命名、删除 ----------

function taken(dir: string, name: string): boolean {
  const first = name.split("/")[0].toLowerCase();
  return (space().dirs.get(dir) ?? []).some((entry) => entry.name.toLowerCase() === first) && !name.includes("/");
}

async function askName(title: string, dir: string, value: string, action: string, nested: boolean): Promise<string | null> {
  const got = await form({
    title,
    body: dir ? tf("位置：{dir}", { dir }) : t("位置：仓库根目录"),
    fields: [{ name: "name", value, mono: true }],
    action,
    validate: (values) => {
      const name = String(values.name);
      if (name === value && value) return null;
      // 没填时按钮灰着，不先报错
      if (!name) return "";
      return file_name_error(name, nested) ?? (taken(dir, name) ? tf("{name} 已存在", { name }) : null);
    },
  });
  return got ? String(got.name) : null;
}

export async function newFile(dir: string): Promise<void> {
  const repo = repoPath.value;
  const name = await askName(t("新建文件"), dir, "", t("创建"), true);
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
  const name = await askName(t("新建文件夹"), dir, "", t("创建"), true);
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
    fail(tf("无法创建文件夹：{err}", { err: reason(err) }));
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
  const name = await askName(tf("重命名 {name}", { name: old }), dir, old, t("重命名"), false);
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
  file: File;
}

interface Entry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
  file(done: (file: File) => void, fail: (err: unknown) => void): void;
  createReader(): { readEntries(done: (entries: Entry[]) => void, fail: (err: unknown) => void): void };
}

type Item2 = DataTransferItem & { webkitGetAsEntry(): unknown };

/** 拖进来的东西里的全部文件（目录一层层进去）。 */
export async function dropped(data: DataTransfer): Promise<Picked[]> {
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
    if (found.length > UPLOAD_MAX) return;
    const rel = join(dir, entry.name);
    if (entry.isFile) {
      found.push({ rel, file: await new Promise<File>((done, bad) => entry.file(done, bad)) });
      return;
    }
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise<Entry[]>((done, bad) => reader.readEntries(done, bad));
      if (batch.length === 0) break;
      for (const child of batch) await walk(child, rel);
    }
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
  const bad = picked.find((one) => file_name_error(one.rel, true));
  if (bad) {
    fail(tf("{name} 上传失败：{err}", { name: bad.rel, err: file_name_error(bad.rel, true) ?? "" }));
    return;
  }
  const have = await existing(repo, dir, picked);
  const blocked = [...have].find(([, entry]) => entry.dir);
  if (blocked) {
    fail(tf("{path} 是目录", { path: join(dir, blocked[0]) }));
    return;
  }
  let overwrite = false;
  if (have.size > 0) {
    const names = [...have.keys()];
    let list = names.slice(0, 8).map((name) => `  ${name}`).join("\n");
    if (names.length > 8) list += `\n  ${tf("等 {count} 个文件", { count: names.length })}`;
    const answer = await confirmAlt({
      title: t("覆盖同名文件？"),
      body: tf("覆盖 {place} 中以下 {count} 个同名文件后无法恢复：\n\n{list}", { place: dir || nameOfRepo(repo), count: names.length, list }),
      action: t("仅上传新文件"),
      alt: t("覆盖"),
    });
    if (answer === false) return;
    overwrite = answer === "alt";
    if (!overwrite) picked = picked.filter((one) => !have.has(one.rel));
    if (picked.length === 0) return;
  }
  let stop = false;
  let uploadId = "";
  const total = picked.reduce((sum, one) => sum + one.file.size, 0);
  const update = track({
    id: nextTransfer++, up: true, name: picked[0].rel, at: 1, total: picked.length, done: 0, size: total,
    cancel: () => (stop = true),
  });
  let sent = 0;
  let count = 0;
  try {
    for (const [index, one] of picked.entries()) {
      update({ name: split(one.rel)[1], at: index + 1 });
      const old = have.get(one.rel);
      const first: Record<string, unknown> = { repo, path: join(dir, one.rel), overwrite: overwrite && !!old };
      if (old && overwrite) first.expect = { mtime: old.mtime ?? 0, size: old.size ?? 0 };
      uploadId = "";
      let at = 0;
      do {
        if (stop) throw new Error("");
        const chunk = new Uint8Array(await one.file.slice(at, at + CHUNK).arrayBuffer());
        at += chunk.length;
        const done = at >= one.file.size;
        const reply = await rpc<{ upload: string }>("fs.upload", uploadId ? { upload: uploadId, done } : { ...first, done }, chunk);
        uploadId = done ? "" : reply.upload;
        sent += chunk.length;
        update({ done: sent });
      } while (at < one.file.size);
      count += 1;
    }
  } catch (err) {
    if (uploadId) void rpc("fs.upload", { upload: uploadId, abort: true }).catch(() => undefined);
    if (!stop) fail(tf("{name} 上传失败：{err}", { name: picked[count]?.rel ?? "", err: reason(err) }));
  } finally {
    update();
    const here = space(repo);
    if (dir) here.open.add(dir);
    refresh(true);
    for (const doc of here.docs) void check(doc);
  }
}

interface Sink {
  write(chunk: Uint8Array): Promise<void>;
  close(): Promise<void>;
  abort(): Promise<void>;
}

interface SavePicker {
  showSaveFilePicker?: (options: { suggestedName: string }) => Promise<{
    createWritable(): Promise<{ write(data: BufferSource): Promise<void>; close(): Promise<void>; abort(): Promise<void> }>;
  }>;
}

/** 存到这台电脑：能选位置的浏览器边下边写，别的攒在内存里，最后交给浏览器下载。取消了是 null。 */
async function sink(name: string, stream: boolean): Promise<Sink | null> {
  const picker = (window as unknown as SavePicker).showSaveFilePicker;
  if (stream && picker) {
    try {
      const handle = await picker({ suggestedName: name });
      const out = await handle.createWritable();
      return { write: (chunk) => out.write(chunk as BufferSource), close: () => out.close(), abort: () => out.abort() };
    } catch (err) {
      if ((err as Error).name === "AbortError") return null;
      // 这个环境不让用（不是安全的地址）：走下面的
    }
  }
  const parts: Uint8Array[] = [];
  return {
    write: async (chunk) => void parts.push(chunk),
    close: async () => {
      const url = URL.createObjectURL(new Blob(parts as BlobPart[]));
      const link = document.createElement("a");
      link.href = url;
      link.download = name;
      link.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
    },
    abort: async () => undefined,
  };
}

/** 攒在内存里下载的上限 */
const MEMORY_MAX = 2 * 1024 ** 3;
/** 这么大以上的才问存到哪（边下边写） */
const STREAM_FROM = 64 << 20;

const CRC = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc(state: number, bytes: Uint8Array): number {
  let c = state;
  for (let at = 0; at < bytes.length; at++) c = CRC[(c ^ bytes[at]) & 0xff] ^ (c >>> 8);
  return c >>> 0;
}

/** 把一个文件下载到这台电脑。 */
export async function download(path: string): Promise<void> {
  const repo = repoPath.value;
  const name = split(path)[1];
  let stat: FsStat;
  try {
    stat = await rpc<FsStat>("fs.stat", { repo, path });
    if (!stat.exists) throw new Error(t("文件不存在"));
  } catch (err) {
    fail(tf("下载 {name} 失败：{err}", { name, err: reason(err) }));
    return;
  }
  const streaming = stat.size >= STREAM_FROM;
  if (!streaming && stat.size > MEMORY_MAX) {
    fail(tf("下载 {name} 失败：{err}", { name, err: t("文件过大") }));
    return;
  }
  const out = await sink(name, streaming);
  if (!out) return;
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
  if (total > 0xf000_0000 || files.length + dirs.length > 65000) {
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
  const encoder = new TextEncoder();
  const base = dir ? dir.length + 1 : 0;
  const central: Uint8Array[] = [];
  let offset = 0;
  let count = 0;
  const stamp = (mtime: number): [time: number, date: number] => {
    const when = new Date(mtime || Date.now());
    return [
      (when.getHours() << 11) | (when.getMinutes() << 5) | (when.getSeconds() >> 1),
      (Math.max(when.getFullYear() - 1980, 0) << 9) | ((when.getMonth() + 1) << 5) | when.getDate(),
    ];
  };
  // 一项：本地文件头（大小、校验写在数据后面的描述里）+ 数据 + 描述；目录没有数据
  const entry = async (rel: string, mtime: number, body: (() => AsyncGenerator<Uint8Array>) | null) => {
    const nameBytes = encoder.encode(rel);
    const [time, date] = stamp(mtime);
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true);
    local.setUint16(6, body ? 0x0808 : 0x0800, true);
    local.setUint16(10, time, true);
    local.setUint16(12, date, true);
    local.setUint16(26, nameBytes.length, true);
    const start = offset;
    await out.write(new Uint8Array(local.buffer));
    await out.write(nameBytes);
    offset += 30 + nameBytes.length;
    let sum = 0xffffffff;
    let size = 0;
    if (body) {
      for await (const chunk of body()) {
        sum = crc(sum, chunk);
        size += chunk.length;
        await out.write(chunk);
      }
      offset += size;
      const tail = new DataView(new ArrayBuffer(16));
      tail.setUint32(0, 0x08074b50, true);
      tail.setUint32(4, (sum ^ 0xffffffff) >>> 0, true);
      tail.setUint32(8, size, true);
      tail.setUint32(12, size, true);
      await out.write(new Uint8Array(tail.buffer));
      offset += 16;
    }
    const head = new DataView(new ArrayBuffer(46));
    head.setUint32(0, 0x02014b50, true);
    head.setUint16(4, 20, true);
    head.setUint16(6, 20, true);
    head.setUint16(8, body ? 0x0808 : 0x0800, true);
    head.setUint16(12, time, true);
    head.setUint16(14, date, true);
    head.setUint32(16, body ? (sum ^ 0xffffffff) >>> 0 : 0, true);
    head.setUint32(20, size, true);
    head.setUint32(24, size, true);
    head.setUint16(28, nameBytes.length, true);
    head.setUint32(38, body ? 0 : 0x10, true);
    head.setUint32(42, start, true);
    central.push(new Uint8Array(head.buffer), nameBytes);
    count += 1;
  };
  try {
    const live = connection();
    if (!live) throw new Error(t("未连接"));
    for (const sub of dirs) await entry(`${sub.slice(base)}/`, 0, null);
    let sent = 0;
    for (const [index, file] of files.entries()) {
      update({ name: split(file.path)[1], at: index + 1 });
      await entry(file.path.slice(base), file.mtime, async function* () {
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
      });
    }
    const size = central.reduce((sum, part) => sum + part.length, 0);
    for (const part of central) await out.write(part);
    const end = new DataView(new ArrayBuffer(22));
    end.setUint32(0, 0x06054b50, true);
    end.setUint16(8, count, true);
    end.setUint16(10, count, true);
    end.setUint32(12, size, true);
    end.setUint32(16, offset, true);
    await out.write(new Uint8Array(end.buffer));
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
