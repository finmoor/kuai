// 远程页的「文件」：两栏，下面是这台主机的传输队列（同电脑版 fr-ssh/src/ssh/files.rs）。右栏是这台主机；
// 左栏默认是网页连着的主机（电脑版的「本机」），可换成名单里的另一台电脑或别的 SSH 主机，各处记着上次看的目录。
// 同一台 kuaid 管着的两处由它传（`sftp.copy`）；另一台电脑的文件和 SSH 主机之间交给那台传，它的主机表里没有这台时
// 由网页在中间一块块传。浏览器所在的这台电脑：右键「下载到这台电脑…」、空白处「从这台电脑上传…」、拖进来上传。
// 「编辑」用网页的编辑器改，存回去前先看主机上那份。
//
// 键盘管最后点过的那一栏：上下移动（按住 Shift 选一段）、回车进目录或传到另一栏、退格上一级、Delete 删除、
// F2 重命名、F5 刷新、Ctrl+A 全选、Esc 取消选择。
import { signal } from "@preact/signals";
import { Fragment } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { human_size, Unsent } from "./core/fr_web";
import { dropped, pickFiles, type Picked } from "./filesState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { losable } from "./leave";
import { STREAM_FROM, ZIP_BYTES_MAX, ZIP_ITEMS_MAX, sink, writeZip, type ZipItem } from "./save";
import { SshEdit } from "./SshEdit";
import { WayMark } from "./RemoteParts";
import * as S from "./sshState";
import { ask, closePeers, peerRuns, place, siteName, wire, type Via } from "./sshWire";
import { core, generation, narrow, otherHosts, tick } from "./state";
import { autofocus, confirm, confirmAlt, copyText, fail, input, menu, type MenuEntry, Popup, reason } from "./ui";

interface Entry {
  name: string;
  dir?: boolean;
  link?: boolean;
  size: number;
  mtime: number;
  mode: number;
}

/** 对一处文件能做的，读以外的几样 */
type Can = "write" | "mkdir" | "rename" | "remove" | "chmod";

interface Listing {
  path: string;
  parent?: string | null;
  entries: Entry[];
  /** 插件连的可能少几样；没有这格的都能 */
  can?: Can[];
}

/** 一处：哪台 kuaid 管着（`via`）、它的哪台 SSH 主机（`host`；`null` 是那台电脑自己的文件）。 */
interface Site {
  via: Via;
  host: string | null;
}

/** 一栏（同电脑版 `Pane`）。 */
interface Pane extends Site {
  /** 列着的目录（kuaid 规范化后的）；一次也没读到时是空的 */
  path: string;
  /** 最近一次要列的目录（空的是主目录） */
  asked: string;
  parent: string | null;
  entries: Entry[];
  can?: Can[];
  load: "loading" | "ready" | "failed";
  error: string;
  picked: string[];
  /** 上一下点的那一行（按住 Shift 选一段从它算起） */
  anchor: string | null;
  /** 键盘上下移到的那一行 */
  cursor: string | null;
  /** 换了目录：滚到哪一行（居中），空的是回到顶上；`n` 每次加一 */
  scroll: { to: string | null; n: number };
}

type Side = "left" | "right";

/** 传输队列里的一项。 */
interface Job {
  id: number;
  /** 哪台 SSH 主机的队列（文件页、终端下面按它挑，同电脑版每台主机一份） */
  owner: string;
  /** 往右栏的主机、从这台电脑往外传：提示里写上传 */
  up: boolean;
  name: string;
  /** 「本机 → web-01:/srv/www」 */
  route: string;
  /** 「直传」「经 X」；空的不画 */
  via: string;
  done: number;
  size: number;
  files: number;
  state: "wait" | "run" | "done" | "fail" | "stop";
  error: string;
  /** 最近几次进度（时刻、已传字节）：算速度 */
  marks: [number, number][];
  /** 正在传的停下（`sftp.copy` 的流） */
  abort: (() => void) | null;
  work: (job: Job, update: (patch: Partial<Job>) => void) => Promise<void>;
  settled: () => void;
}

/** 一处同时传的最多这么多个，别的排着 */
const RUNNING_MAX = 2;
/** 队列里最多留这么多条传完的 */
const KEPT_MAX = 30;
/** 传成的在队列里留这么久 */
const DONE_KEPT = 15000;
/** 左栏选一处的弹层：多于这么多项才有搜索框（同电脑版 `SEARCH_FROM`） */
const SEARCH_FROM = 12;
/** 一页大概几行（PageUp、PageDown） */
const PAGE = 15;

/** 各项（改了就整个换掉，画的时候读快照） */
const all: Job[] = [];
const jobs = signal<Job[]>([]);
losable("transfers", () => all.filter((job) => job.state === "wait" || job.state === "run").length);
let nextJob = 1;

function publish(): void {
  jobs.value = all.map((job) => ({ ...job }));
}

/** 每台 SSH 主机的文件走到哪了：换到终端再回来接着（同电脑版每台主机一个 `FilesView`）。 */
interface Memo {
  left: Site & { path: string };
  right: string;
  follow: boolean;
  /** 左栏换来换去时各处上次看的目录 */
  dirs: Map<string, string>;
  /** 各处的主目录（列过一次才知道） */
  homes: Map<string, string>;
}

const memos = new Map<string, Memo>();

function memoOf(host: string): Memo {
  let memo = memos.get(host);
  if (!memo) {
    memo = { left: { via: null, host: null, path: "" }, right: "", follow: false, dirs: new Map(), homes: new Map() };
    memos.set(host, memo);
  }
  return memo;
}

/** 开着的文件栏有几个：都关了就关掉另开的连接 */
let mounted = 0;

function siteKey(site: Site): string {
  return JSON.stringify([site.via, site.host]);
}

function sameSite(a: Site, b: Site): boolean {
  return a.via === b.via && a.host === b.host;
}

function siteOf(pane: Pane): Site {
  return { via: pane.via, host: pane.host };
}

/** 还没列的一栏；`asked` 是要去的目录，空的是主目录。 */
function newPane(site: Site, asked = ""): Pane {
  return {
    ...site,
    path: "",
    asked,
    parent: null,
    entries: [],
    load: "loading",
    error: "",
    picked: [],
    anchor: null,
    cursor: null,
    scroll: { to: null, n: 0 },
  };
}

/** 目录读到了：能往里传、能在里面新建。 */
function ready(pane: Pane): boolean {
  return pane.load === "ready" && pane.path !== "";
}

/** 这一处让不让做 `what`：插件连的说了少哪几样，别的都能。 */
function can(pane: Pane, what: Can): boolean {
  return pane.can?.includes(what) ?? true;
}

/** 能往里传：目录读到了，也让写。 */
function writable(pane: Pane): boolean {
  return ready(pane) && can(pane, "write");
}

function entryIn(pane: Pane, name: string): Entry | undefined {
  return pane.entries.find((entry) => entry.name === name);
}

function joinPath(dir: string, name: string): string {
  if (!dir) return name;
  return dir.endsWith("/") ? `${dir}${name}` : `${dir}/${name}`;
}

/** 名字能不能拼到目标目录下面（主机回的不可信，同 `sftp_name_ok`）。 */
function nameOk(name: string): boolean {
  // eslint-disable-next-line no-control-regex
  return name !== "" && name !== "." && name !== ".." && !/[/\\\u0000-\u001f\u007f]/.test(name);
}

/** 新建、改名用的名字能不能用（同电脑版 `valid_name`）。 */
function validName(name: string): boolean {
  return name !== "" && !/[/\\]/.test(name) && name !== "." && name !== "..";
}

/** 路径拆成前面一截和最后一段（顶栏里后一段加粗，同电脑版 `split_path`）。 */
function splitPath(path: string): [string, string] {
  const trimmed = path.replace(/\/+$/, "");
  const at = trimmed.lastIndexOf("/");
  return at >= 0 && at + 1 < trimmed.length ? [path.slice(0, at + 1), trimmed.slice(at + 1)] : ["", path];
}

/** `path` 是 `parent` 里面直接的一项时，它的名字（到上一级时停在刚才那个目录上）。 */
function childName(parent: string, path: string): string | null {
  if (!path.startsWith(parent)) return null;
  let rest = path.slice(parent.length);
  if (!parent.endsWith("/")) {
    if (!rest.startsWith("/")) return null;
    rest = rest.slice(1);
  }
  return validName(rest) ? rest : null;
}

/** 终端标题里的当前目录：`用户名@主机名: 目录`、`用户名@主机名:目录`（同桌面端）。 */
function titleDir(title: string): string | null {
  const at = title.indexOf(":");
  if (at < 0) return null;
  const who = title.slice(0, at);
  const dir = title.slice(at + 1).trim();
  const named = who.includes("@") && !/\s/.test(who);
  return named && (dir === "~" || dir.startsWith("~/") || dir.startsWith("/")) ? dir : null;
}

/** 终端 `term` 现在在哪个目录（标题里认出来的）。 */
function termDir(term: string): string | null {
  const info = JSON.parse(core()?.session(term) ?? "null") as { title?: string } | null;
  return info?.title ? titleDir(info.title) : null;
}


/** 修改时间：「今天 10:12」「昨天 18:40」「11-30 22:10」，不是今年的写日期（同桌面端）。 */
function whenText(mtime: number): string {
  if (!mtime) return "";
  const at = new Date(mtime * 1000);
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const time = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  const day = (date: Date) => Math.floor((date.getTime() - date.getTimezoneOffset() * 60000) / 86400000);
  const days = day(now) - day(at);
  if (days === 0) return tf("今天 {time}", { time });
  if (days === 1) return tf("昨天 {time}", { time });
  if (at.getFullYear() === now.getFullYear()) return `${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${time}`;
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
}

/** 这一处叫什么。 */
function nameOf(site: Site): string {
  return siteName(site.via, site.host);
}

/** 同名确认框的正文：在哪、哪几个（多了只列前几个）。同名的目录是合并（同电脑版 `clash_text`）。 */
function clashText(where: string, clashes: string[]): string {
  let list = clashes
    .slice(0, 8)
    .map((name) => `  ${name}`)
    .join("\n");
  if (clashes.length > 8) list += `\n  ${tf("等 {count} 个文件", { count: clashes.length })}`;
  return tf("{place} 中以下 {count} 个同名项将被替换（同名目录合并）：\n\n{list}", { place: where, count: clashes.length, list });
}

/** 目标有同名的先问：覆盖（回问过的同名项）、只传新的（回空的），取消是 null。没有同名的直接回空的。 */
async function askClash(names: string[], there: Entry[], where: string, skip: string): Promise<{ names: string[]; overwrite: string[] } | null> {
  const clashes = names.filter((name) => there.some((entry) => entry.name === name));
  if (clashes.length === 0) return { names, overwrite: [] };
  const answer = await confirmAlt({ title: t("覆盖同名文件？"), body: clashText(where, clashes), action: skip, alt: t("覆盖") });
  if (answer === false) return null;
  if (answer === "alt") return { names, overwrite: clashes };
  const rest = names.filter((name) => !clashes.includes(name));
  return rest.length > 0 ? { names: rest, overwrite: [] } : null;
}

/**
 * 这台电脑上的文件传到 `to` 的目录 `dir`（列着 `there`）：拖进来、选的每一项（文件或目录）排一条，只覆盖问过的同名项
 * （同电脑版 `upload_into`）。`owner`：记在哪台 SSH 主机的队列里。传完（不管成没成）才回。
 */
async function sendFiles(owner: string, to: Site, dir: string, there: Entry[], picked: Picked[]): Promise<void> {
  if (picked.length === 0) return;
  const tops = [...new Set(picked.map((one) => one.rel.split("/")[0]))];
  const plan = await askClash(tops, there, `${nameOf(to)}:${dir}`, t("仅上传新文件"));
  if (!plan) return;
  const route = `${t("这台电脑")} → ${nameOf(to)}:${dir}`;
  const via = to.host ? relayed(to.via) : "";
  const done = plan.names.map((top) => {
    const group = picked.filter((one) => one.rel.split("/")[0] === top);
    const size = group.reduce((sum, one) => sum + (one.file?.size ?? 0), 0);
    const overwrite = plan.overwrite.includes(top);
    return enqueue({ owner, up: true, route, via, name: top, size }, async (job, update) =>
      uploadJob(job, update, await wire(to.via), to.host, dir, top, group, overwrite),
    );
  });
  await Promise.all(done);
}

/** 拖进终端 `term` 的文件：传到它所在的目录（认不出是主目录），同电脑版 upload.rs。 */
async function termUpload(host: string, term: string, data: DataTransfer): Promise<void> {
  // 拖放的数据只在这一刻能读：先取出来
  const picked = dropped(data);
  const dir = termDir(term) ?? "~";
  let listing: Listing;
  try {
    listing = await ask<Listing>(null, "sftp.list", place(host, dir));
  } catch (err) {
    fail(tf("无法上传：{err}", { err: reason(err) }));
    return;
  }
  await sendFiles(host, { via: null, host }, listing.path, listing.entries, await picked);
}

/**
 * 文件拖到 SSH 终端上：传到终端所在的目录。`handlers` 接在终端那一格上，`tip`（拖在上面时盖一句传到哪）放进
 * 终端里。`live`：终端连着。
 */
export function useTermDrop(host: string, term: string, live: boolean) {
  const [over, setOver] = useState(false);
  const files = (event: DragEvent) => event.dataTransfer?.types.includes("Files") ?? false;
  // 没有文件的连接方式（Telnet 这类）不接
  const able = S.headOf(host)?.way.views.some((one) => one.id === "files") ?? false;
  const handlers = {
    onDragOver: (event: DragEvent) => {
      if (!files(event)) return;
      event.preventDefault();
      if (!able) event.dataTransfer!.dropEffect = "none";
      else if (!over) setOver(true);
    },
    onDragLeave: (event: DragEvent) => {
      if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node)) setOver(false);
    },
    onDrop: (event: DragEvent) => {
      if (!files(event) || !event.dataTransfer) return;
      event.preventDefault();
      setOver(false);
      if (!able) return;
      if (!live) {
        fail(t("终端未连接，无法上传"));
        return;
      }
      void termUpload(host, term, event.dataTransfer);
    },
  };
  const tip =
    over && live ? (
      <div class="tdrop">
        <span>
          <Icon name="upload" />
          {tf("上传到 {place}", { place: `${S.hostName(host)}:${termDir(term) ?? "~"}` })}
        </span>
      </div>
    ) : null;
  return { handlers, tip };
}

/** 选一处的弹层里的图标：网页连着的主机、别的电脑、远程页的主机，同电脑版 `glyph`。 */
function Glyph(props: { site: Site }) {
  const { site } = props;
  if (site.host) return <WayMark way={S.headOf(site.host)?.way} />;
  return <Icon name={site.via === null ? "monitor" : "server"} />;
}

export function SshFiles(props: { host: string; term: string }) {
  // 换了主机是另一份（同电脑版每台主机一个）
  return <FilesView key={props.host} host={props.host} term={props.term} />;
}

function FilesView(props: { host: string; term: string }) {
  const host = props.host;
  const memo = memoOf(host);
  const way = S.headOf(host)?.way;
  /** 有终端的主机：右栏能跟着终端的目录走 */
  const shell = way?.views.some((one) => one.id === "terminal") ?? false;
  const [left, setLeft] = useState<Pane>(() => newPane({ via: memo.left.via, host: memo.left.host }, memo.left.path));
  const [right, setRight] = useState<Pane>(() => newPane({ via: null, host }, memo.right));
  const [follow, setFollow] = useState(memo.follow);
  const [active, setActive] = useState<Side>("right");
  /** 正在编辑的文件 */
  const [editing, setEditing] = useState<{ site: Site; path: string; side: Side } | null>(null);
  const setters = { left: setLeft, right: setRight };
  const latest = useRef({ left, right });
  const pane = (side: Side) => latest.current[side];
  /** 改一栏：马上记下（接着读的看得到），再重画 */
  const update = (side: Side, patch: Partial<Pane>) => {
    const next = { ...latest.current[side], ...patch };
    latest.current = { ...latest.current, [side]: next };
    setters[side](next);
  };
  const other = (side: Side): Side => (side === "left" ? "right" : "left");

  useEffect(() => {
    memo.left = { via: left.via, host: left.host, path: left.path || left.asked };
    memo.right = right.path || right.asked;
    memo.follow = follow;
  });
  useEffect(() => {
    mounted += 1;
    return () => {
      mounted -= 1;
      if (mounted === 0) closePeers();
    };
  }, []);

  // 每栏只认最后一次列的：先发的晚回来不能盖掉后发的
  const turns = useRef({ left: 0, right: 0 });
  /** 列出 `path`（空的是主目录）。进不去的目录留在原来的目录、说明原因；一次也没列出来的写原因、给「重试」。 */
  const load = async (side: Side, path: string) => {
    const turn = ++turns.current[side];
    update(side, { load: "loading", asked: path });
    const site = siteOf(pane(side));
    try {
      const listing = await ask<Listing>(site.via, "sftp.list", place(site.host, path));
      if (turn !== turns.current[side]) return;
      loaded(side, listing);
    } catch (err) {
      if (turn !== turns.current[side]) return;
      const now = pane(side);
      if (now.path && now.asked !== now.path) {
        update(side, { load: "ready", asked: now.path });
        fail(tf("无法打开目录：{err}", { err: reason(err) }));
      } else update(side, { load: "failed", error: reason(err) });
    }
  };
  const loaded = (side: Side, listing: Listing) => {
    const now = pane(side);
    const key = siteKey(now);
    if (now.asked === "") memo.homes.set(key, listing.path);
    memo.dirs.set(key, listing.path);
    const has = (name: string) => listing.entries.some((entry) => entry.name === name);
    let patch: Partial<Pane> = {
      path: listing.path,
      parent: listing.parent ?? null,
      entries: listing.entries,
      can: listing.can,
      load: "ready",
      error: "",
      picked: now.picked.filter(has),
    };
    if (now.path !== listing.path) {
      // 到上一级：停在刚才那个目录上，滚到中间；别的回到顶上
      const came = childName(listing.path, now.path);
      const found = came !== null && has(came);
      patch = {
        ...patch,
        picked: found ? [came] : [],
        anchor: found ? came : null,
        cursor: found ? came : null,
        scroll: { to: found ? came : null, n: now.scroll.n + 1 },
      };
    }
    update(side, patch);
  };
  const refresh = (side: Side) => {
    const now = pane(side);
    void load(side, now.path || now.asked);
  };
  /** 列着 `dir` 的那几栏重新列一遍（传完以后）。 */
  const refreshDir = (site: Site, dir: string) => {
    const trim = (path: string) => path.replace(/\/+$/, "") || "/";
    for (const side of ["left", "right"] as Side[]) {
      const now = pane(side);
      if (sameSite(now, site) && trim(now.path) === trim(dir)) refresh(side);
    }
  };

  // 先列出来（各自上次看的目录）
  useEffect(() => {
    void load("left", pane("left").asked);
    void load("right", pane("right").asked);
  }, []);

  // 右栏开着「跟随终端目录」的跟着终端走
  const beat = tick.value;
  const followed = useRef<string | null>(null);
  useEffect(() => {
    if (!follow || !props.term) return;
    const dir = termDir(props.term);
    if (!dir || dir === followed.current) return;
    followed.current = dir;
    // `~` 开头的是主目录下的：知道主目录在哪的拼出来比一比，不知道的交给 kuaid
    const home = memo.homes.get(siteKey({ via: null, host }));
    const path = dir.startsWith("~") && home ? joinPath(home, dir.slice(1).replace(/^\/+/, "")) : dir;
    if (path.replace(/(.)\/+$/, "$1") !== pane("right").path) void load("right", path);
  }, [beat, follow, props.term]);
  const toggleFollow = () => {
    followed.current = null;
    setFollow(!follow);
  };

  /** 左栏换一处：回到那一处上次看的目录。 */
  const setSource = (site: Site) => {
    if (sameSite(pane("left"), site)) return;
    turns.current.left += 1;
    update("left", { ...newPane(site), scroll: pane("left").scroll });
    void load("left", memo.dirs.get(siteKey(site)) ?? "");
  };

  const full = (side: Side, name: string) => joinPath(pane(side).path, name);
  /** 请这一栏那一处的 kuaid 做 */
  const on = (side: Side, method: string, params: { path: string; to?: string; mode?: number }) =>
    ask(pane(side).via, method, { ...place(pane(side).host, params.path), ...params });
  /** 只选 `name`（新建、改名以后；列表刷新时它不在就不选了）。 */
  const pickOnly = (side: Side, name: string) => update(side, { picked: [name], anchor: name, cursor: name });

  // ---------- 动作 ----------

  const mkdir = async (side: Side) => {
    const now = pane(side);
    if (!ready(now)) return;
    const dir = now.path;
    const name = (await input({ title: t("新建文件夹"), placeholder: t("文件夹名称"), value: "", action: t("新建"), path: dir }))?.trim();
    if (!name) return;
    if (!validName(name)) {
      fail(t("名称不能包含斜杠，也不能是 . 或 .."));
      return;
    }
    try {
      await on(side, "sftp.mkdir", { path: joinPath(dir, name) });
    } catch (err) {
      fail(tf("新建文件夹失败：{err}", { err: reason(err) }));
    }
    pickOnly(side, name);
    refresh(side);
  };

  const rename = async (side: Side, name: string) => {
    const dir = pane(side).path;
    const next = (await input({ title: t("重命名"), placeholder: t("新名称"), value: name, action: t("重命名"), path: joinPath(dir, name) }))?.trim();
    if (!next || next === name) return;
    if (!validName(next)) {
      fail(t("名称不能包含斜杠，也不能是 . 或 .."));
      return;
    }
    try {
      await on(side, "sftp.rename", { path: joinPath(dir, name), to: joinPath(dir, next) });
    } catch (err) {
      fail(tf("重命名失败：{err}", { err: reason(err) }));
    }
    pickOnly(side, next);
    refresh(side);
  };

  const chmod = async (side: Side, name: string) => {
    const entry = entryIn(pane(side), name);
    if (!entry) return;
    const path = full(side, name);
    const typed = await input({
      title: t("修改权限"),
      placeholder: t("例如 644"),
      value: (entry.mode & 0o7777).toString(8),
      action: t("修改"),
      path,
    });
    if (!typed) return;
    if (!/^[0-7]{3,4}$/.test(typed)) {
      fail(t("权限须为 3～4 位八进制数"));
      return;
    }
    try {
      await on(side, "sftp.chmod", { path, mode: parseInt(typed, 8) });
    } catch (err) {
      fail(tf("修改权限失败：{err}", { err: reason(err) }));
    }
    refresh(side);
  };

  const goTo = async (side: Side) => {
    const now = pane(side);
    const path = (await input({ title: t("前往目录"), placeholder: t("目录路径"), value: now.path || now.asked, action: t("前往") }))?.trim();
    if (path) void load(side, path);
  };

  const remove = async (side: Side, names: string[]) => {
    const now = pane(side);
    const where = nameOf(now);
    const dirs = names.some((name) => entryIn(now, name)?.dir);
    const ok = await confirm({
      title: names.length === 1 ? tf("删除 {name}？", { name: names[0] }) : tf("删除 {n} 项？", { n: names.length }),
      body: dirs
        ? tf("将从 {host} 永久删除所选项及目录内容，无法撤销。", { host: where })
        : tf("将从 {host} 永久删除，无法撤销。", { host: where }),
      action: t("删除"),
      danger: true,
    });
    if (!ok) return;
    const dir = now.path;
    for (const name of names) {
      try {
        await on(side, "sftp.remove", { path: joinPath(dir, name) });
      } catch (err) {
        fail(tf("删除失败：{err}", { err: reason(err) }));
        break;
      }
    }
    refresh(side);
  };

  /**
   * 两栏之间：所选的传到另一栏列着的目录。来源、目标在问同名的时候就定下（之后终端换了目录、跟着进了别处都不影响），
   * 只有问过的同名项覆盖（同电脑版 `transfer`）。同一台 kuaid 管着两头的交给它；另一台电脑的文件和 SSH 主机之间交给那台，
   * 它的主机表里没有这台时由网页在中间一块块传。
   */
  const transfer = async (side: Side, names: string[]) => {
    const [src, dst] = [pane(side), pane(other(side))];
    if (names.length === 0 || !ready(dst)) return;
    if (!can(dst, "write")) {
      fail(tf("{place} 不支持写入", { place: nameOf(dst) }));
      return;
    }
    if (sameSite(src, dst) && src.path === dst.path) {
      fail(t("两栏为同一目录，未传输"));
      return;
    }
    const bad = names.find((name) => !nameOk(name));
    if (bad) {
      fail(tf("无法传输 {name}：名称含有不支持的字符", { name: bad }));
      return;
    }
    const [from, to, dir] = [siteOf(src), siteOf(dst), dst.path];
    const items = names.flatMap((name) => {
      const entry = entryIn(src, name);
      return entry ? [{ name, entry, source: joinPath(src.path, name), target: joinPath(dir, name) }] : [];
    });
    const route = `${nameOf(from)} → ${nameOf(to)}:${dir}`;
    const plan = await askClash(
      items.map((item) => item.name),
      dst.entries,
      `${nameOf(to)}:${dir}`,
      t("跳过同名项"),
    );
    if (!plan) return;
    // 由谁传：两头归同一台 kuaid 的交给它（两头都是 SSH 主机时由它中转）
    let runner: Via | undefined = from.via === to.via ? from.via : undefined;
    let label = wayNow(from, to) ?? "";
    if (runner === undefined) {
      const [machine, server] = from.host === null ? [from, to] : [to, from];
      if (machine.via !== null && machine.host === null && server.host && server.via === null) {
        const runs = await peerRuns(machine.via, server.host).catch(() => null);
        if (runs !== null) {
          runner = machine.via;
          label = runs || t("直传");
        }
      }
    }
    if (runner === undefined) label = byBrowser();
    for (const item of items.filter((one) => plan.names.includes(one.name))) {
      const head = { owner: host, up: side === "left", route, via: label, name: item.name, size: item.entry.dir ? 0 : item.entry.size };
      const overwrite = plan.overwrite.includes(item.name);
      const source = place(from.host, item.source);
      const target = place(to.host, item.target);
      const by = runner;
      const done =
        by !== undefined
          ? enqueue(head, async (job, update) => copyJob(job, update, await wire(by), { from: source, to: target, overwrite, direct: true }))
          : enqueue(head, async (job, update) =>
              pumpJob(job, update, [await wire(from.via), source], [await wire(to.via), target], overwrite),
            );
      void done.then(() => refreshDir(to, dir));
    }
  };

  /** 所选的存到浏览器所在的这台电脑：一个文件原样，目录、几项打包成 zip。 */
  const download = async (side: Side, names: string[]) => {
    const src = pane(side);
    if (!ready(src) || names.length === 0) return;
    const from = siteOf(src);
    const dir = src.path;
    const route = `${nameOf(from)}:${dir} → ${t("这台电脑")}`;
    const single = names.length === 1 ? entryIn(src, names[0]) : undefined;
    const label = from.host ? relayed(from.via) : "";
    const entries = new Map(names.flatMap((name) => (entryIn(src, name) ? [[name, entryIn(src, name)!] as const] : [])));
    if (single && !single.dir) {
      const path = joinPath(dir, single.name);
      const out = await sink(single.name, single.size >= STREAM_FROM);
      if (!out) return;
      void enqueue({ owner: host, up: false, route, via: label, name: single.name, size: single.size }, async (job, update) => {
        try {
          await readFile(job, await wire(from.via), from.host, path, async (chunk) => {
            await out.write(chunk);
            update({ done: job.done + chunk.length });
          });
          await out.close();
        } catch (err) {
          await out.abort().catch(() => undefined);
          throw err;
        }
      });
      return;
    }
    const zipName = `${names.length === 1 ? names[0] : dir.split("/").filter(Boolean).pop() || "files"}.zip`;
    void enqueue({ owner: host, up: false, route, via: label, name: zipName, size: 0 }, async (job, update) => {
      const conn = await wire(from.via);
      // 先数清楚有多少：一层层列
      const items: { path: string; rel: string; entry: Entry }[] = [];
      const dirs: string[] = [];
      const unsent = new Unsent("");
      const walk = async (path: string, rel: string): Promise<void> => {
        const entries = await listed(conn, from.host, path, rel, unsent);
        for (const entry of entries) {
          const sub = rel ? `${rel}/${entry.name}` : entry.name;
          if (!unsent.name_ok(sub, entry.name)) continue;
          if (entry.dir && !entry.link) {
            dirs.push(sub);
            await walk(joinPath(path, entry.name), sub);
          } else if (!entry.dir) items.push({ path: joinPath(path, entry.name), rel: sub, entry });
          if (items.length + dirs.length > ZIP_ITEMS_MAX) throw new Error(t("文件过大"));
        }
      };
      // 只下一个目录：包里直接是它的内容（同文件页）
      if (single?.dir) await walk(joinPath(dir, single.name), "");
      else {
        for (const [name, entry] of entries) {
          if (entry.dir) {
            dirs.push(name);
            await walk(joinPath(dir, name), name);
          } else items.push({ path: joinPath(dir, name), rel: name, entry });
        }
      }
      const total = items.reduce((sum, item) => sum + item.entry.size, 0);
      if (total > ZIP_BYTES_MAX) throw new Error(t("文件过大"));
      update({ size: total });
      const out = await sink(zipName, total >= STREAM_FROM);
      if (!out) {
        update({ state: "stop" });
        return;
      }
      let opened = 0;
      const zip: ZipItem[] = [
        ...dirs.map((rel) => ({ path: `${rel}/`, mtime: 0, read: null })),
        ...items.map((item) => ({
          path: item.rel,
          mtime: item.entry.mtime * 1000,
          ready: async () => {
            try {
              opened = await openRead(conn, from.host, item.path);
              return true;
            } catch (err) {
              if (await gone(conn, from.host, dir)) throw err;
              unsent.add(item.rel, reason(err));
              return false;
            }
          },
          // 一块块读：读到一块交出去一块
          read: async function* () {
            const handle = opened;
            try {
              for (;;) {
                if (job.state === "stop") throw new Error("");
                const { payload } = await conn.fetch("sftp.read", { handle });
                if (payload.length === 0) break;
                update({ done: job.done + payload.length });
                yield payload;
              }
            } finally {
              await conn.call("sftp.close", { handle }).catch(() => undefined);
            }
            update({ files: job.files + 1 });
          },
        })),
      ];
      try {
        await writeZip(out, zip);
        await out.close();
      } catch (err) {
        await out.abort().catch(() => undefined);
        throw err;
      }
      settle(unsent, job);
    });
  };

  /** 浏览器所在的这台电脑的文件传到这一栏列着的目录。 */
  const upload = async (side: Side, picked: Picked[]) => {
    const to = pane(side);
    if (!ready(to) || !can(to, "write")) return;
    const [site, dir] = [siteOf(to), to.path];
    await sendFiles(host, site, dir, to.entries, picked);
    refreshDir(site, dir);
  };

  /** 双击、回车：只选了一个目录是进去；别的传到另一栏（同电脑版。窄屏只有一栏：下载到这台电脑）。 */
  const enter = (side: Side, names: string[]) => {
    const one = names.length === 1 ? entryIn(pane(side), names[0]) : undefined;
    if (one?.dir) void load(side, full(side, one.name));
    else if (narrow.value) void download(side, names);
    else void transfer(side, names);
  };

  // ---------- 菜单 ----------

  /** 一行的右键菜单（同电脑版 `row_menu`）：点在选中的里面是对选中的全部，不然只对它。 */
  const rowMenu = (side: Side, name: string): MenuEntry[] => {
    const now = pane(side);
    const entry = entryIn(now, name);
    if (!entry) return [];
    const names = now.picked.includes(name) ? now.picked : [name];
    const one = names.length === 1;
    const items: MenuEntry[] = [];
    if (!narrow.value) {
      items.push({
        text: side === "left" ? t("上传") : t("下载"),
        disabled: !writable(pane(other(side))),
        run: () => void transfer(side, names),
      });
    }
    // 网页才有：存到浏览器所在的这台电脑
    items.push({ text: t("下载到这台电脑…"), run: () => void download(side, names) });
    if (!entry.dir && can(now, "write")) {
      items.push({
        text: t("编辑"),
        disabled: !one,
        run: () => setEditing({ site: siteOf(now), path: full(side, name), side }),
      });
    }
    if (can(now, "rename")) items.push({ text: t("重命名…"), disabled: !one, run: () => void rename(side, name) });
    // Windows 上的文件没有权限位
    if (entry.mode && can(now, "chmod")) items.push({ text: t("权限…"), disabled: !one, run: () => void chmod(side, name) });
    items.push({ text: t("复制路径"), run: () => void copyText(names.map((n) => full(side, n)).join("\n")) });
    // 插件连的终端不能从指定的目录开始
    if (side === "right" && shell && !way?.id) {
      // 目录就是它，文件是它所在的目录
      const dir = entry.dir ? full(side, name) : now.path;
      items.push({ text: t("在终端中打开"), disabled: !one, run: () => S.newTerminal(host, dir) });
    }
    if (can(now, "remove")) items.push({ sep: true }, { text: t("删除…"), run: () => void remove(side, names) });
    return items;
  };

  /** 空白处的右键菜单（同电脑版 `blank_menu`；「从这台电脑上传…」是网页才有的）。 */
  const blankMenu = (side: Side): MenuEntry[] => {
    const now = pane(side);
    const items: MenuEntry[] = [];
    if (can(now, "mkdir")) items.push({ text: t("新建文件夹…"), disabled: !ready(now), run: () => void mkdir(side) });
    items.push({ text: t("刷新"), run: () => refresh(side) });
    if (can(now, "write")) items.push({ sep: true }, { text: t("从这台电脑上传…"), disabled: !ready(now), run: async () => upload(side, await pickFiles()) });
    return items;
  };

  if (editing) {
    return (
      <div class="sfiles">
        <SshEdit
          via={editing.site.via}
          host={editing.site.host}
          path={editing.path}
          site={nameOf(editing.site)}
          onClose={() => {
            setEditing(null);
            refresh(editing.side);
          }}
        />
        <JobList host={host} />
      </div>
    );
  }

  const sides: Side[] = narrow.value ? ["right"] : ["left", "right"];
  return (
    <div class="sfiles">
      <div class="sfpanes">
        {sides.map((side) => (
          <PaneView
            key={side}
            side={side}
            owner={host}
            pane={side === "left" ? left : right}
            active={active === side}
            otherReady={!narrow.value && writable(side === "left" ? right : left)}
            follow={side === "right" && shell ? follow : undefined}
            onFollow={toggleFollow}
            onActivate={() => setActive(side)}
            onSource={setSource}
            onOpen={(path) => void load(side, path)}
            onGo={() => void goTo(side)}
            onSelect={(patch) => update(side, patch)}
            onEnter={(names) => enter(side, names)}
            onSend={(names) => (narrow.value ? void download(side, names) : void transfer(side, names))}
            onRefresh={() => refresh(side)}
            onMkdir={() => void mkdir(side)}
            onUpload={async () => upload(side, await pickFiles())}
            onRename={(name) => void rename(side, name)}
            onRemove={(names) => void remove(side, names)}
            onMenu={(event, name) => menu(event, rowMenu(side, name))}
            onBlankMenu={(event) => menu(event, blankMenu(side))}
            onDropFiles={async (data) => upload(side, await dropped(data))}
            onDropRows={(from, names) => from !== side && void transfer(from, names)}
          />
        ))}
      </div>
      <JobList host={host} />
    </div>
  );
}

/** 打开一处的一个文件来读：返回句柄。 */
async function openRead(conn: Conn, host: string | null, path: string): Promise<number> {
  const opened = await conn.call<{ handle: number }>("sftp.open", place(host, path));
  return opened.handle;
}

/** 读整个文件，一块块交给 `each`。 */
async function readFile(job: Job, conn: Conn, host: string | null, path: string, each: (chunk: Uint8Array) => Promise<void>): Promise<void> {
  const handle = await openRead(conn, host, path);
  try {
    for (;;) {
      if (job.state === "stop") throw new Error("");
      const { payload } = await conn.fetch("sftp.read", { handle });
      if (payload.length === 0) break;
      await each(payload);
    }
  } finally {
    await conn.call("sftp.close", { handle }).catch(() => undefined);
  }
}

/** 上传一块的大小 */
const WRITE = 256 << 10;

/** 新建 `path` 来写，`fill` 写完了才放到位（照 `from` 设修改时间、权限）；没写完的删掉。 */
async function writeFile(conn: Conn, host: string | null, path: string, from: Entry, fill: (handle: number) => Promise<void>): Promise<void> {
  const opened = await conn.call<{ handle: number }>("sftp.open", { ...place(host, path), write: true });
  try {
    await fill(opened.handle);
  } catch (err) {
    await conn.call("sftp.close", { handle: opened.handle }).catch(() => undefined);
    throw err;
  }
  await conn.call("sftp.close", { handle: opened.handle, from });
}

/** `path` 现在是什么（没有是 null）。 */
async function statOf(conn: Conn, host: string | null, path: string): Promise<Entry | null> {
  return (await conn.call<{ entry: Entry | null }>("sftp.stat", place(host, path))).entry;
}

/**
 * 目标 `there` 已有时能不能放（同电脑版 transfer.rs 的 `relay`）：没问过覆盖的不放，文件、目录不能互相顶替。
 */
function placeable(there: Entry | null, dir: boolean, overwrite: boolean): void {
  if (!there) return;
  if (!overwrite) throw new Error(t("目标已存在"));
  if (dir && !there.dir) throw new Error(t("目标已存在同名文件"));
  if (!dir && there.dir) throw new Error(t("目标已存在同名目录"));
}

/** 目录 `path`（相对目标的 `rel`）建出来；已有的目录合并。建不成的记下，`lost` 说断了的不再往下传。 */
async function ensureDir(conn: Conn, host: string | null, path: string, rel: string, unsent: Unsent, lost: () => Promise<boolean>): Promise<void> {
  if (unsent.within_closed(rel)) return;
  try {
    const there = await statOf(conn, host, path);
    if (there && !there.dir) throw new Error(t("目标已存在同名文件"));
    if (!there) await conn.call("sftp.mkdir", place(host, path));
  } catch (err) {
    if (await lost()) throw err;
    unsent.close(rel, reason(err));
  }
}

/** 一处连不上了（`path` 是一直在的目录）。有一项没传成时看：断了的，后面的也不用传。 */
async function gone(conn: Conn, host: string | null, path: string): Promise<boolean> {
  return statOf(conn, host, path).then(
    () => false,
    () => true,
  );
}

/** 要传的目录里的一个目录 `rel` 列着什么；打不开的记下、当成空的。最外层的（`rel` 是空的）照常报错。 */
async function listed(conn: Conn, host: string | null, path: string, rel: string, unsent: Unsent): Promise<Entry[]> {
  try {
    return (await conn.call<Listing>("sftp.list", place(host, path))).entries;
  } catch (err) {
    if (!rel || (await gone(conn, host, path.slice(0, path.lastIndexOf("/")) || "/"))) throw err;
    unsent.add(rel, reason(err));
    return [];
  }
}

/** 传完了：有没传成的就是出错，写明是哪几项。 */
function settle(unsent: Unsent, job: Job): void {
  const left = unsent.outcome(job.files);
  if (left) throw new Error(left);
}

/** 这台电脑上的一项（文件，或目录连同里面的 `group`）传到 `dir` 下面的 `top`。`overwrite`：问过、可以覆盖。 */
async function uploadJob(
  job: Job,
  update: (patch: Partial<Job>) => void,
  conn: Conn,
  host: string | null,
  dir: string,
  top: string,
  group: Picked[],
  overwrite: boolean,
): Promise<void> {
  const folder = group.some((one) => one.rel.includes("/") || (!one.file && !one.error));
  // 只有它一项又读不到
  if (!folder && group[0]?.error) throw new Error(group[0].error);
  placeable(await statOf(conn, host, joinPath(dir, top)), folder, overwrite);
  const unsent = new Unsent(dir);
  const lost = async () => job.state === "stop" || (await gone(conn, host, dir));
  // 子目录先建出来
  const made = new Set<string>();
  for (const one of group) {
    // 空目录（拖进来的）自己也要建
    const parts = one.file || one.error ? one.rel.split("/").slice(0, -1) : one.rel.split("/");
    for (let at = 1; at <= parts.length; at++) {
      const sub = parts.slice(0, at).join("/");
      if (made.has(sub)) continue;
      made.add(sub);
      await ensureDir(conn, host, joinPath(dir, sub), sub, unsent, lost);
    }
  }
  let sent = 0;
  for (const one of group) {
    const file = one.file;
    if (one.error) unsent.add(one.rel, one.error);
    if (!file) continue;
    if (group.length > 1) update({ name: one.rel.split("/").pop() ?? one.rel });
    if (!unsent.name_ok(one.rel, one.rel.split("/").pop() ?? "") || !unsent.begin(one.rel)) continue;
    const from = { name: file.name, size: file.size, mtime: Math.floor(file.lastModified / 1000), mode: 0 };
    const written = writeFile(conn, host, joinPath(dir, one.rel), from, async (handle) => {
      for (let at = 0; at < file.size; at += WRITE) {
        if (job.state === "stop") throw new Error("");
        const chunk = new Uint8Array(await file.slice(at, at + WRITE).arrayBuffer());
        await conn.call("sftp.write", { handle }, chunk);
        sent += chunk.length;
        update({ done: sent });
      }
    });
    try {
      await written;
      update({ files: job.files + 1 });
    } catch (err) {
      if (!folder || (await lost())) throw err;
      unsent.add(one.rel, reason(err));
    }
  }
  if (group.length > 1) update({ name: top });
  settle(unsent, job);
}

/** 由一台的 kuaid 传一项：`sftp.copy` 一路报传到哪。 */
function copyJob(job: Job, update: (patch: Partial<Job>) => void, conn: Conn, params: object): Promise<void> {
  const stream = conn.stream("sftp.copy", params, (head) => {
    const step = head.result as { file?: string; done: number; total: number; files?: number; direct?: boolean };
    update({
      done: step.done,
      size: step.total,
      files: step.files ?? 0,
      ...(step.direct ? { via: t("直传") } : {}),
    });
  });
  job.abort = () => stream.cancel();
  return stream.done.then(({ head }) => {
    const result = head.result as { files?: number; bytes?: number } | undefined;
    update({ files: result?.files ?? job.files, done: result?.bytes ?? job.done, size: result?.bytes ?? job.size });
  });
}

/**
 * 两头归不同的 kuaid、哪边也接不了：网页在中间一块块传（目录连同里面的，同电脑版 transfer.rs 的 `relay`）。
 * 目标已有时 `overwrite` 是文件换掉、目录合并，不然报错。
 */
async function pumpJob(
  job: Job,
  update: (patch: Partial<Job>) => void,
  [src, from]: [Conn, { host?: string; path: string }],
  [dst, to]: [Conn, { host?: string; path: string }],
  overwrite: boolean,
): Promise<void> {
  const [fromHost, toHost] = [from.host ?? null, to.host ?? null];
  const root = await statOf(src, fromHost, from.path);
  if (!root) throw new Error(t("文件或目录不存在"));
  const target = await statOf(dst, toHost, to.path);
  placeable(target, !!root.dir, overwrite);
  const pump = async (source: string, dest: string, entry: Entry, each: (len: number) => void) =>
    writeFile(dst, toHost, dest, entry, (handle) =>
      readFile(job, src, fromHost, source, async (chunk) => {
        await dst.call("sftp.write", { handle }, chunk);
        each(chunk.length);
      }),
    );
  let sent = 0;
  if (!root.dir) {
    update({ size: root.size });
    await pump(from.path, to.path, root, (len) => update({ done: (sent += len) }));
    update({ files: 1 });
    return;
  }
  // 要传的：目录排在它里面的东西前面。指向目录的符号链接不跟（可能绕回来）
  const unsent = new Unsent(to.path);
  const lost = async () =>
    job.state === "stop" || (await gone(src, fromHost, from.path)) || (await gone(dst, toHost, to.path));
  const items: [string, Entry][] = [];
  const dirs = [""];
  while (dirs.length > 0) {
    const rel = dirs.pop()!;
    for (const entry of await listed(src, fromHost, joinPath(from.path, rel), rel, unsent)) {
      const child = joinPath(rel, entry.name);
      if (!unsent.name_ok(child, entry.name)) continue;
      if (entry.dir && entry.link) continue;
      if (entry.dir) dirs.push(child);
      items.push([child, entry]);
    }
  }
  items.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  if (!target) await dst.call("sftp.mkdir", place(toHost, to.path));
  update({ size: items.reduce((sum, [, entry]) => sum + (entry.dir ? 0 : entry.size), 0) });
  for (const [rel, entry] of items) {
    if (job.state === "stop") throw new Error("");
    const dest = joinPath(to.path, rel);
    if (entry.dir) {
      await ensureDir(dst, toHost, dest, rel, unsent, lost);
      continue;
    }
    if (!unsent.begin(rel)) continue;
    try {
      await pump(joinPath(from.path, rel), dest, entry, (len) => update({ done: (sent += len) }));
      update({ files: job.files + 1 });
    } catch (err) {
      if (await lost()) throw err;
      unsent.add(rel, reason(err));
    }
  }
  settle(unsent, job);
}

/** 经 `via` 那台中转（两台 SSH 主机之间、SSH 主机和这台电脑之间）。 */
function relayed(via: Via): string {
  return tf("经 {m}", { m: siteName(via, null) });
}

/** 由网页在中间传。 */
function byBrowser(): string {
  return tf("经 {m}", { m: t("这台电脑") });
}

/** `a`、`b` 两处之间怎么传（同电脑版 `way`）：「直传」「经 X」；要去那台电脑上看它的主机表才知道的是 null。 */
function wayNow(a: Site, b: Site): string | null {
  if (a.host && b.host) return relayed(a.via);
  const id = a.host ?? b.host;
  if (!id) return a.via === b.via ? t("直传") : byBrowser();
  if (a.via !== b.via) return null;
  // 那台电脑连这台主机时经别的电脑的，写经哪台
  const detail = S.detail(id);
  return detail?.via ? tf("经 {m}", { m: detail.stops[1] }) : t("直传");
}

/** 左栏那一处和右栏之间怎么传；还不知道的是空的。 */
function useWay(from: Site, to: Site): string {
  const [asked, setAsked] = useState("");
  const now = wayNow(from, to);
  const round = generation.value;
  useEffect(() => {
    setAsked("");
    const [machine, server] = from.host === null ? [from, to] : [to, from];
    if (now !== null || !server.host || machine.via === null) return;
    let gone = false;
    void peerRuns(machine.via, server.host).then(
      (runs) => !gone && setAsked(runs === null ? byBrowser() : runs || t("直传")),
      () => undefined,
    );
    return () => void (gone = true);
  }, [siteKey(from), siteKey(to), now === null, round]);
  return now ?? asked;
}

/** 「直传」「经 X」的小标记。 */
function WayTag(props: { way: string }) {
  if (!props.way) return null;
  return (
    <span class="sfq-w">
      <Icon name={props.way === t("直传") ? "zap" : "route"} />
      {props.way}
    </span>
  );
}

// ---------- 队列（同电脑版 `push_job`、`kick`、`finished`） ----------

function setJob(job: Job, patch: Partial<Job>): void {
  if (patch.done !== undefined && patch.done !== job.done) {
    // 留最近 3 秒的（至少两个）：算速度
    const now = Date.now();
    job.marks = [...job.marks, [now, patch.done]];
    while (job.marks.length > 2 && now - job.marks[0][0] >= 3000) job.marks.shift();
  }
  Object.assign(job, patch);
  publish();
}

/** 排进 `head.owner` 那台主机的队列。返回这一项完了（不管成没成）。 */
function enqueue(
  head: { owner: string; up: boolean; route: string; via: string; name: string; size: number },
  work: Job["work"],
): Promise<void> {
  return new Promise((settled) => {
    all.push({ id: nextJob++, ...head, done: 0, files: 0, state: "wait", error: "", marks: [], abort: null, work, settled });
    // 传完的留得太多就去掉最早的
    const kept = all.filter((job) => job.owner === head.owner && !live(job));
    for (const old of kept.slice(0, Math.max(0, kept.length - KEPT_MAX))) all.splice(all.indexOf(old), 1);
    publish();
    kick(head.owner);
  });
}

function live(job: Job): boolean {
  return job.state === "wait" || job.state === "run";
}

/** 排着的开始传（同时最多 `RUNNING_MAX` 个）。 */
function kick(owner: string): void {
  for (;;) {
    const mine = all.filter((job) => job.owner === owner);
    const next = mine.find((job) => job.state === "wait");
    if (!next || mine.filter((job) => job.state === "run").length >= RUNNING_MAX) return;
    void start(next);
  }
}

async function start(job: Job): Promise<void> {
  setJob(job, { state: "run" });
  try {
    await job.work(job, (patch) => setJob(job, patch));
    if (job.state === "run") setJob(job, { state: "done" });
  } catch (err) {
    if (job.state === "run") setJob(job, { state: "fail", error: reason(err) });
  }
  finish(job);
}

function finish(job: Job): void {
  job.abort = null;
  job.settled();
  // 传成的过一会儿自己从队列里去掉；失败、取消的留着
  if (job.state === "done") {
    window.setTimeout(() => {
      const at = all.indexOf(job);
      if (at >= 0) all.splice(at, 1);
      publish();
    }, DONE_KEPT);
  }
  kick(job.owner);
}

/** 取消正在传的、排着的；传完的从队列里去掉。 */
function closeJob(id: number): void {
  const job = all.find((one) => one.id === id);
  if (!job) return;
  if (!live(job)) {
    all.splice(all.indexOf(job), 1);
    publish();
    return;
  }
  const waiting = job.state === "wait";
  setJob(job, { state: "stop" });
  job.abort?.();
  if (waiting) finish(job);
}

/** 最近几秒的速度（字节每秒）。 */
function rate(job: Job): number | null {
  const [first, last] = [job.marks[0], job.marks[job.marks.length - 1]];
  if (!first || !last) return null;
  const span = (last[0] - first[0]) / 1000;
  return span >= 0.4 ? Math.floor((last[1] - first[1]) / span) : null;
}

/** 队列里一项右边写的：进度和速度、结果（同电脑版 `job_status`）。 */
function jobStatus(job: Job): string {
  switch (job.state) {
    case "wait":
      return t("等待中");
    case "run": {
      const moved = job.size > 0 ? `${Math.floor((job.done * 100) / job.size)}%` : human_size(job.done);
      const speed = rate(job);
      return speed !== null ? `${moved} · ${human_size(speed)}/s` : moved;
    }
    case "done":
      return job.files > 1
        ? tf("已完成 · {n} 个文件 · {size}", { n: job.files, size: human_size(job.done) })
        : tf("已完成 · {size}", { size: human_size(job.done) });
    case "fail":
      return tf("传输失败：{err}", { err: job.error });
    default:
      return t("已取消");
  }
}

/** 一台主机的传输队列（同电脑版 `render_queue`）：正在传的在最上面，接着是排着的，再是有了结果的。 */
function JobList(props: { host?: string }) {
  const list = jobs.value.filter((job) => props.host === undefined || job.owner === props.host);
  if (list.length === 0) return null;
  const order = (job: Job) => (job.state === "run" ? 0 : job.state === "wait" ? 1 : 2);
  const rows = [...list].sort((a, b) => order(a) - order(b));
  const busy = list.filter(live).length;
  return (
    <div class="sfq">
      <div class="sfq-h">
        <b>{t("传输")}</b>
        <span>{busy > 0 ? tf("{n} 项正在传输", { n: busy }) : t("全部完成")}</span>
        {list.length > busy && (
          <button class="btn sm ghost" onClick={() => list.filter((job) => !live(job)).forEach((job) => closeJob(job.id))}>
            {t("清除已完成")}
          </button>
        )}
      </div>
      <div class="sfq-rows">
        {rows.map((job) => {
          const status = jobStatus(job);
          const ratio = job.state === "run" && job.size > 0 ? Math.min(1, Math.max(0.01, job.done / job.size)) : null;
          return (
            <div key={job.id} class="sfq-l">
              <span class="sfq-n">{job.name}</span>
              <span class="sfq-r" title={`${job.up ? t("上传") : t("下载")} · ${job.route}`}>
                {job.route}
              </span>
              <WayTag way={job.via} />
              {ratio !== null && (
                <span class="sfq-b">
                  <i style={{ width: `${ratio * 100}%` }} />
                </span>
              )}
              <span class={`sfq-s ${job.state === "fail" ? "bad" : ""}`}>{status}</span>
              <button class="ib sfq-x" title={live(job) ? t("取消") : t("移除")} onClick={() => closeJob(job.id)}>
                <Icon name="x" />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 终端下面的传输队列：这台 SSH 主机的（同电脑版 `render_uploads`）。 */
export function Queue(props: { host?: string }) {
  return <JobList host={props.host} />;
}

// ---------- 一栏 ----------

/** 左栏可选的：网页连着的主机、名单里的各台电脑，远程页的各台有文件的主机（右栏那台除外），同电脑版 `sources`。 */
function sources(owner: string): { site: Site; address: string }[] {
  const list = [{ site: { via: null, host: null } as Site, address: "" }];
  for (const one of otherHosts()) list.push({ site: { via: one.chain, host: null }, address: "" });
  for (const one of S.fileHosts()) {
    if (one.id !== owner) list.push({ site: { via: null, host: one.id }, address: one.address });
  }
  return list;
}

/** 左栏换一处的弹层：电脑在上，下面是远程页的主机（多时可搜），右边写和右栏之间怎么传；同电脑版 `source_list`。 */
function SourceList(props: { current: Site; owner: string; onPick: (site: Site) => void }) {
  const [query, setQuery] = useState("");
  const listed = sources(props.owner);
  const search = listed.length > SEARCH_FROM;
  const words = search ? query.trim().toLowerCase() : "";
  const shown = listed.filter(
    ({ site, address }) => !words || nameOf(site).toLowerCase().includes(words) || address.toLowerCase().includes(words),
  );
  const first = shown.findIndex(({ site }) => site.host !== null);
  return (
    <>
      {search && (
        <div class="sfsq">
          <label class="gfilter">
            <Icon name="search" />
            <input value={query} placeholder={t("搜索主机")} ref={autofocus} onInput={(event) => setQuery(event.currentTarget.value)} />
            {query && (
              <button class="ib sfclr" title={t("清除")} onClick={() => setQuery("")}>
                <Icon name="x" />
              </button>
            )}
          </label>
        </div>
      )}
      <div class="sfsl">
        {shown.map(({ site }, at) => {
          const on = sameSite(site, props.current);
          return (
            <Fragment key={siteKey(site)}>
              {at === first && <div class={`sfsh ${at > 0 ? "mt" : ""}`}>{t("远程|标签")}</div>}
              <button class={`sfso ${on ? "on" : ""}`} onClick={() => props.onPick(site)}>
                <Glyph site={site} />
                <span class="sfsn">{nameOf(site)}</span>
                <span class="sfsw">{wayNow(site, { via: null, host: props.owner })}</span>
                <span class="sfck">{on && <Icon name="check" />}</span>
              </button>
            </Fragment>
          );
        })}
        {shown.length === 0 && <div class="sfsno">{t("没有匹配的主机")}</div>}
      </div>
    </>
  );
}

function PaneView(props: {
  side: Side;
  owner: string;
  pane: Pane;
  active: boolean;
  otherReady: boolean;
  follow?: boolean;
  onFollow: () => void;
  onActivate: () => void;
  onSource: (site: Site) => void;
  onOpen: (path: string) => void;
  onGo: () => void;
  onSelect: (patch: Partial<Pane>) => void;
  onEnter: (names: string[]) => void;
  onSend: (names: string[]) => void;
  onRefresh: () => void;
  onMkdir: () => void;
  onUpload: () => void;
  onRename: (name: string) => void;
  onRemove: (names: string[]) => void;
  onMenu: (event: MouseEvent, name: string) => void;
  onBlankMenu: (event: MouseEvent) => void;
  onDropFiles: (data: DataTransfer) => void;
  onDropRows: (from: Side, names: string[]) => void;
}) {
  const { pane, side } = props;
  const [over, setOver] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const rowsBox = useRef<HTMLDivElement>(null);
  // 按这一栏的宽度排：窄了先收起修改时间，再窄收起大小（同电脑版 `fit`）
  const [width, setWidth] = useState(Infinity);
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    const watch = new ResizeObserver(() => setWidth(el.getBoundingClientRect().width));
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  const fit = { time: width >= 400, size: width >= 250 };
  // 换了目录：停在刚才的目录上（居中）或回到顶上
  useEffect(() => {
    const box = rowsBox.current;
    if (!box || pane.scroll.n === 0) return;
    const to = pane.scroll.to;
    const row = to ? box.querySelector<HTMLElement>(`[data-name="${CSS.escape(to)}"]`) : null;
    box.scrollTop = row ? row.offsetTop - (box.clientHeight - row.offsetHeight) / 2 : 0;
  }, [pane.scroll.n]);

  const entries = pane.entries;
  const names = () => entries.map((entry) => entry.name);
  const pick = (event: MouseEvent, name: string) => {
    const all = names();
    if (event.shiftKey && pane.anchor && all.includes(pane.anchor)) {
      const [a, b] = [all.indexOf(pane.anchor), all.indexOf(name)].sort((x, y) => x - y);
      props.onSelect({ picked: all.slice(a, b + 1), cursor: name });
    } else if (event.ctrlKey || event.metaKey) {
      const picked = pane.picked.includes(name) ? pane.picked.filter((one) => one !== name) : [...pane.picked, name];
      props.onSelect({ picked, anchor: name, cursor: name });
    } else props.onSelect({ picked: [name], anchor: name, cursor: name });
  };
  /** 光标挪到第 `to` 行：按住 Shift 是从起点选到它，不然只选它。 */
  const move = (to: number, extend: boolean) => {
    const all = names();
    const name = all[Math.max(0, Math.min(all.length - 1, to))];
    if (!name) return;
    if (extend && pane.anchor && all.includes(pane.anchor)) {
      const [a, b] = [all.indexOf(pane.anchor), all.indexOf(name)].sort((x, y) => x - y);
      props.onSelect({ picked: all.slice(a, b + 1), cursor: name });
    } else props.onSelect({ picked: [name], anchor: name, cursor: name });
    rowsBox.current?.querySelector<HTMLElement>(`[data-name="${CSS.escape(name)}"]`)?.scrollIntoView({ block: "nearest" });
  };
  const keys = (event: KeyboardEvent) => {
    const mod = event.ctrlKey || event.metaKey;
    const all = names();
    const at = pane.cursor ? all.indexOf(pane.cursor) : -1;
    const step: Record<string, number> = {
      ArrowDown: at < 0 ? 0 : at + 1,
      ArrowUp: at < 0 ? 0 : at - 1,
      PageDown: at < 0 ? 0 : at + PAGE,
      PageUp: at < 0 ? 0 : at - PAGE,
      Home: 0,
      End: all.length - 1,
    };
    if (event.key in step && !mod && !event.altKey) {
      event.preventDefault();
      event.stopPropagation();
      move(step[event.key], event.shiftKey);
      return;
    }
    const picked = pane.picked;
    if (event.key === "Enter" && picked.length > 0) props.onEnter(picked);
    else if (event.key === "Backspace" && pane.parent) props.onOpen(pane.parent);
    else if (event.key === "Delete" && picked.length > 0 && can(pane, "remove")) props.onRemove(picked);
    else if (event.key === "F2" && picked.length === 1 && can(pane, "rename")) props.onRename(picked[0]);
    else if (event.key === "F5") props.onRefresh();
    else if (event.key.toLowerCase() === "a" && mod) props.onSelect({ picked: all });
    else if (event.key === "Escape" && picked.length > 0) props.onSelect({ picked: [], anchor: null, cursor: null });
    else return;
    event.preventDefault();
    event.stopPropagation();
  };
  const focus = () => rowsBox.current?.focus({ preventScroll: true });

  // 路径：上一级，前面一截淡；点它填路径前往
  const shown = pane.path || pane.asked;
  const [front, last] = splitPath(shown);
  const path = (
    <div class="sfpath">
      <button class="ib" title={t("上一级")} disabled={!pane.parent} onClick={() => pane.parent && props.onOpen(pane.parent)}>
        <Icon name="up" />
      </button>
      <button class="sfgo" title={shown} onClick={props.onGo}>
        <span class="sfpre">
          <bdi>{front}</bdi>
        </span>
        <span class="sfend">{last}</span>
      </button>
    </div>
  );
  const n = pane.picked.length;
  // 选了几项才有：「上传 2 项」；手机宽只有一栏，是存到这台电脑
  const send = n > 0 && (
    <button
      class="btn sm"
      title={narrow.value ? t("下载到这台电脑…") : undefined}
      disabled={!narrow.value && !props.otherReady}
      onClick={() => props.onSend(pane.picked)}
    >
      <Icon name={side === "left" ? "upload" : "download"} />
      {tf(side === "left" ? "上传 {n} 项" : "下载 {n} 项", { n })}
    </button>
  );
  const tools = (
    <>
      {props.follow !== undefined && (
        <button class={`ib ${props.follow ? "on" : ""}`} title={t("跟随终端目录")} onClick={props.onFollow}>
          <Icon name="link" />
        </button>
      )}
      {narrow.value && can(pane, "write") && (
        <button class="ib" title={t("从这台电脑上传…")} disabled={!ready(pane)} onClick={props.onUpload}>
          <Icon name="upload" />
        </button>
      )}
      {side === "right" && can(pane, "mkdir") && (
        <button class="ib" title={t("新建文件夹")} disabled={!ready(pane)} onClick={props.onMkdir}>
          <Icon name="folderPlus" />
        </button>
      )}
      <button class="ib" title={t("刷新")} onClick={props.onRefresh}>
        <Icon name="rotate" />
      </button>
    </>
  );
  const way = useWay(pane, { via: null, host: props.owner });
  const who =
    side === "right" ? (
      <span class="sfwho">{nameOf(pane)}</span>
    ) : (
      <>
        <Popup
          align="left"
          class="sfsrcs"
          button={(open, toggle) => (
            <button class={`sfsrc ${open ? "on" : ""}`} onClick={toggle}>
              <span>{nameOf(pane)}</span>
              <Icon name="down" />
            </button>
          )}
        >
          {(close) => (
            <SourceList
              current={pane}
              owner={props.owner}
              onPick={(site) => {
                close();
                props.onSource(site);
              }}
            />
          )}
        </Popup>
        <WayTag way={way} />
      </>
    );

  let body;
  if (pane.load === "failed") {
    body = (
      <div class="sfnote">
        <span>{pane.error}</span>
        <button class="btn sm" onClick={props.onRefresh}>
          {t("重试")}
        </button>
      </div>
    );
  } else if (entries.length === 0) {
    body =
      pane.load === "loading" ? (
        <div class="sfnote">
          <i class="spin" />
        </div>
      ) : (
        <div class="sfnote">{t("此目录为空")}</div>
      );
  } else {
    body = entries.map((entry) => (
      <div
        key={entry.name}
        data-name={entry.name}
        class={`sfr ${pane.picked.includes(entry.name) ? "on" : ""}`}
        draggable
        onDragStart={(event) => {
          const dragged = pane.picked.includes(entry.name) ? pane.picked : [entry.name];
          event.dataTransfer?.setData("text/x-kuai-sftp", JSON.stringify({ from: side, names: dragged }));
        }}
        onClick={(event) => {
          event.stopPropagation();
          focus();
          pick(event, entry.name);
        }}
        onDblClick={(event) => !event.ctrlKey && !event.metaKey && !event.shiftKey && props.onEnter([entry.name])}
        onContextMenu={(event) => {
          event.stopPropagation();
          // 右键点在没选中的行上：改成只选它，菜单是对它的
          if (!pane.picked.includes(entry.name)) props.onSelect({ picked: [entry.name], anchor: entry.name, cursor: entry.name });
          props.onMenu(event, entry.name);
        }}
      >
        <Icon
          name={entry.dir ? (entry.link ? "folderLink" : "folder") : entry.link ? "fileLink" : "file"}
        />
        <span class="sfn" title={entry.name}>
          {entry.name}
        </span>
        {fit.size && <span class="sfz">{entry.dir ? "" : human_size(entry.size)}</span>}
        {fit.time && <span class="sft">{whenText(entry.mtime)}</span>}
      </div>
    ));
  }

  return (
    <div
      ref={root}
      class={`sfp ${props.active ? "act" : ""} ${over ? "dropon" : ""}`}
      onMouseDown={props.onActivate}
      onDragOver={(event) => {
        const types = event.dataTransfer?.types ?? [];
        if (!types.includes("Files") && !types.includes("text/x-kuai-sftp")) return;
        event.preventDefault();
        if (can(pane, "write")) setOver(true);
        else event.dataTransfer!.dropEffect = "none";
      }}
      onDragLeave={(event) => {
        if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node)) setOver(false);
      }}
      onDrop={(event) => {
        event.preventDefault();
        setOver(false);
        const data = event.dataTransfer;
        if (!data || !can(pane, "write")) return;
        const rows = data.getData("text/x-kuai-sftp");
        if (rows) {
          const { from, names } = JSON.parse(rows) as { from: Side; names: string[] };
          props.onDropRows(from, names);
        } else if (data.types.includes("Files")) props.onDropFiles(data);
      }}
    >
      <div class="sfh">
        <div class="sfbar">
          {who}
          <span class="sp" />
          {send}
          {tools}
        </div>
        {path}
      </div>
      <div
        class={`sfl ${pane.load === "loading" && entries.length > 0 ? "sfl-wait" : ""}`}
        tabIndex={0}
        ref={rowsBox}
        onKeyDown={keys}
        onClick={() => {
          // 点空白处：不选了
          focus();
          props.onSelect({ picked: [], anchor: null, cursor: null });
        }}
        onContextMenu={(event) => props.onBlankMenu(event)}
      >
        {body}
      </div>
    </div>
  );
}
