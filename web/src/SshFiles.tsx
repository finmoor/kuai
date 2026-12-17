// SSH 页的「文件」：两栏，右边是这台 SSH 主机，左边默认是这台主机（网页连着的、发起连接的那台），可换成名单
// 里的另一台电脑或别的 SSH 主机（同电脑版 fr-ssh/src/ssh/files.rs）。同一台 kuaid 管着的两处由它传
// （`sftp.copy`）；另一台电脑的文件和 SSH 主机之间交给那台传，它的主机表里没有这台时由网页在中间一块块传。
// 这台电脑和主机之间：拖进来上传，「下载」存到这台电脑。「编辑」用网页的编辑器改，存回去前先看主机上那份。
//
// 键盘管最后点过的那一栏：上下移动（按住 Shift 选一段）、回车进目录或传到另一栏、退格上一级、Delete 删除、
// F2 重命名、F5 刷新、Ctrl+A 全选、Esc 取消选择。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { dropped, pickFiles, sizeText, type Picked } from "./filesState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { STREAM_FROM, ZIP_BYTES_MAX, ZIP_ITEMS_MAX, sink, writeZip, type ZipItem } from "./save";
import { SshEdit } from "./SshEdit";
import * as S from "./sshState";
import { ask, closePeers, peerRuns, place, siteName, wire, type Via } from "./sshWire";
import { core, narrow, otherHosts, tick } from "./state";
import { confirm, confirmAlt, fail, input, menu, Popup, reason, type MenuEntry } from "./ui";

interface Entry {
  name: string;
  dir?: boolean;
  link?: boolean;
  size: number;
  mtime: number;
  mode: number;
}

interface Listing {
  path: string;
  parent?: string | null;
  entries: Entry[];
}

/** 一处：哪台 kuaid 管着（`via`）、它的哪台 SSH 主机（`host`；`null` 是那台电脑自己的文件）。 */
interface Site {
  via: Via;
  host: string | null;
}

/** 一栏：在哪一处、哪个目录。 */
interface Pane extends Site {
  path: string;
  listing: Listing | null;
  error: string;
  loading: boolean;
  picked: string[];
}

type Side = "left" | "right";

/** 传输队列里的一项。 */
interface Job {
  id: number;
  /** 从哪到哪 */
  route: string;
  /** 「直传」「经 X」；直连的是空的 */
  via: string;
  name: string;
  done: number;
  size: number;
  files: number;
  state: "wait" | "run" | "done" | "fail" | "stop";
  error: string;
  cancel: () => void;
  /** 一头是哪台 SSH 主机（终端下面的进度按它挑） */
  host: string | null;
  /** 什么时候完的（传成的在终端下面留一会儿） */
  ended?: number;
}

const jobs = signal<Job[]>([]);
let nextJob = 1;
/** 传成的在终端下面留这么久 */
const DONE_KEPT = 15000;

/** 每台 SSH 主机的两栏走到哪了：换到终端再回来接着 */
const kept = new Map<string, { left: Site & { path: string }; right: string; follow: boolean }>();

/** 几台之间同一时刻只传一项：排着队 */
let queue: Promise<void> = Promise.resolve();

/** 开着的文件栏有几个：都关了就关掉另开的连接 */
let mounted = 0;

function joinPath(dir: string, name: string): string {
  return dir.endsWith("/") ? `${dir}${name}` : `${dir}/${name}`;
}

/** 名字能不能拼到目标目录下面（主机回的不可信，同 `sftp_name_ok`）。 */
function nameOk(name: string): boolean {
  // eslint-disable-next-line no-control-regex
  return name !== "" && name !== "." && name !== ".." && !/[/\\\u0000-\u001f\u007f]/.test(name);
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

/** 权限写成 `drwxr-xr-x`；Windows 上的（0）不写。 */
function modeText(entry: Entry): string {
  if (!entry.mode) return "";
  const bits = "rwxrwxrwx";
  let text = entry.link ? "l" : entry.dir ? "d" : "-";
  for (let at = 0; at < 9; at++) text += entry.mode & (1 << (8 - at)) ? bits[at] : "-";
  return text;
}

/** 这一处叫什么。 */
function nameOf(site: Site): string {
  return siteName(site.via, site.host);
}

/** 同名的先问：覆盖，还是跳过同名项。返回要传的名字和覆不覆盖；取消了是 null。 */
async function clash(names: string[], there: Entry[], where: string): Promise<{ names: string[]; overwrite: boolean } | null> {
  const taken = names.filter((name) => there.some((entry) => entry.name === name));
  if (taken.length === 0) return { names, overwrite: false };
  let list = taken.slice(0, 8).map((name) => `  ${name}`).join("\n");
  if (taken.length > 8) list += `\n  ${tf("等 {count} 个文件", { count: taken.length })}`;
  const answer = await confirmAlt({
    title: t("覆盖同名文件？"),
    body: tf("{place} 中以下 {count} 个同名项将被替换（同名目录合并）：\n\n{list}", { place: where, count: taken.length, list }),
    action: t("跳过同名项"),
    alt: t("覆盖"),
  });
  if (answer === false) return null;
  if (answer === "alt") return { names, overwrite: true };
  const rest = names.filter((name) => !taken.includes(name));
  return rest.length > 0 ? { names: rest, overwrite: false } : null;
}

/** 这台电脑上的文件传到 `to` 列着的目录 `listing`。`host`：队列里记哪台 SSH 主机。传完（不管成没成）才回。 */
async function sendFiles(to: Site, listing: Listing, picked: Picked[], host: string | null): Promise<void> {
  if (picked.length === 0) return;
  const dir = listing.path;
  const tops = [...new Set(picked.map((one) => one.rel.split("/")[0]))];
  const plan = await clash(tops, listing.entries, `${nameOf(to)}:${dir}`);
  if (!plan) return;
  const chosen = picked.filter((one) => plan.names.includes(one.rel.split("/")[0]));
  const size = chosen.reduce((sum, one) => sum + one.file.size, 0);
  const route = `${t("这台电脑")} → ${nameOf(to)}:${dir}`;
  const name = chosen.length === 1 ? chosen[0].rel : tf("{n} 个文件", { n: chosen.length });
  await enqueue({ route, via: to.host ? relayed(to.via) : "", name, size, host }, async (job, update) =>
    uploadJob(job, update, await wire(to.via), to.host, dir, chosen),
  );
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
    fail(tf("无法打开目录：{err}", { err: reason(err) }));
    return;
  }
  await sendFiles({ via: null, host }, listing, await picked, host);
}

/**
 * 文件拖到 SSH 终端上：传到终端所在的目录。`handlers` 接在终端那一格上，`tip`（拖在上面时盖一句传到哪）放进
 * 终端里。`live`：终端连着。
 */
export function useTermDrop(host: string, term: string, live: boolean) {
  const [over, setOver] = useState(false);
  const files = (event: DragEvent) => event.dataTransfer?.types.includes("Files") ?? false;
  const handlers = {
    onDragOver: (event: DragEvent) => {
      if (!files(event)) return;
      event.preventDefault();
      if (!over) setOver(true);
    },
    onDragLeave: (event: DragEvent) => {
      if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node)) setOver(false);
    },
    onDrop: (event: DragEvent) => {
      if (!files(event) || !event.dataTransfer) return;
      event.preventDefault();
      setOver(false);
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
          <Icon name="ul" />
          {tf("上传到 {place}", { place: `${S.hostName(host)}:${termDir(term) ?? "~"}` })}
        </span>
      </div>
    ) : null;
  return { handlers, tip };
}

export function SshFiles(props: { host: string; term: string }) {
  const host = props.host;
  const memo = kept.get(host);
  const fresh = (at: Site & { path: string }): Pane => ({
    ...at,
    listing: null,
    error: "",
    loading: false,
    picked: [],
  });
  const [left, setLeft] = useState<Pane>(fresh(memo?.left ?? { via: null, host: null, path: "" }));
  const [right, setRight] = useState<Pane>(fresh({ via: null, host, path: memo?.right ?? "" }));
  const [follow, setFollow] = useState(memo?.follow ?? true);
  const [active, setActive] = useState<Side>("right");
  /** 正在编辑的文件 */
  const [editing, setEditing] = useState<{ site: Site; path: string; side: Side } | null>(null);
  const panes = { left, right };
  const setters = { left: setLeft, right: setRight };
  const latest = useRef(panes);
  latest.current = panes;

  useEffect(() => {
    kept.set(host, {
      left: { via: left.via, host: left.host, path: left.listing?.path ?? left.path },
      right: right.listing?.path ?? right.path,
      follow,
    });
  });
  useEffect(() => {
    mounted += 1;
    return () => {
      mounted -= 1;
      if (mounted === 0) closePeers();
    };
  }, []);

  // 每栏只认最后一次列的：先发的晚回来不能盖掉后发的（开页时的主目录、跟着终端换的目录）
  const asks = useRef({ left: 0, right: 0 });
  const load = async (side: Side, path: string, at?: Site) => {
    const now = latest.current[side];
    const site = at ?? { via: now.via, host: now.host };
    const asked = ++asks.current[side];
    setters[side]({ ...now, ...site, path, loading: true, error: "", ...(at ? { listing: null, picked: [] } : {}) });
    try {
      const listing = await ask<Listing>(site.via, "sftp.list", place(site.host, path));
      if (asked !== asks.current[side]) return;
      const still = latest.current[side].picked.filter((name) => listing.entries.some((entry) => entry.name === name));
      setters[side]({ ...site, path: listing.path, listing, error: "", loading: false, picked: path === now.path && !at ? still : [] });
    } catch (err) {
      if (asked !== asks.current[side]) return;
      setters[side]({ ...latest.current[side], ...site, path, loading: false, error: tf("无法打开目录：{err}", { err: reason(err) }) });
    }
  };
  const refresh = (side: Side) => void load(side, latest.current[side].listing?.path ?? latest.current[side].path);

  // 先列出来；右边开着「跟随终端目录」的跟着终端走
  useEffect(() => {
    void load("left", left.path);
    void load("right", right.path);
  }, [host]);
  const beat = tick.value;
  const followed = useRef<string | null>(null);
  useEffect(() => {
    if (!follow || !props.term) return;
    const dir = termDir(props.term);
    if (dir && dir !== followed.current) {
      followed.current = dir;
      void load("right", dir);
    }
  }, [beat, follow, props.term]);

  const pane = (side: Side) => latest.current[side];
  const other = (side: Side): Side => (side === "left" ? "right" : "left");
  const full = (side: Side, name: string) => joinPath(pane(side).listing?.path ?? pane(side).path, name);
  const entryOf = (side: Side, name: string) => pane(side).listing?.entries.find((entry) => entry.name === name);
  /** 请这一栏那一处的 kuaid 做 */
  const on = (side: Side, method: string, params: { path: string; to?: string; mode?: number }) =>
    ask(pane(side).via, method, { ...place(pane(side).host, params.path), ...params });

  // ---------- 动作 ----------

  const mkdir = async (side: Side) => {
    const name = await input({ title: t("新建文件夹"), label: t("文件夹名称"), value: "", action: t("新建") });
    if (!name?.trim()) return;
    if (!nameOk(name.trim())) {
      fail(t("名称不能包含斜杠，也不能是 . 或 .."));
      return;
    }
    try {
      await on(side, "sftp.mkdir", { path: full(side, name.trim()) });
    } catch (err) {
      fail(tf("新建文件夹失败：{err}", { err: reason(err) }));
    }
    refresh(side);
  };

  const rename = async (side: Side, name: string) => {
    const next = await input({ title: t("重命名"), label: t("新名称"), value: name, action: t("重命名") });
    if (!next?.trim() || next.trim() === name) return;
    if (!nameOk(next.trim())) {
      fail(t("名称不能包含斜杠，也不能是 . 或 .."));
      return;
    }
    try {
      await on(side, "sftp.rename", { path: full(side, name), to: full(side, next.trim()) });
    } catch (err) {
      fail(tf("重命名失败：{err}", { err: reason(err) }));
    }
    refresh(side);
  };

  const chmod = async (side: Side, name: string) => {
    const entry = entryOf(side, name);
    const typed = await input({
      title: t("修改权限"),
      label: t("例如 644"),
      value: entry?.mode ? (entry.mode & 0o7777).toString(8) : "",
      action: t("修改"),
    });
    if (typed == null) return;
    if (!/^[0-7]{3,4}$/.test(typed.trim())) {
      fail(t("权限须为 3～4 位八进制数"));
      return;
    }
    try {
      await on(side, "sftp.chmod", { path: full(side, name), mode: parseInt(typed.trim(), 8) });
    } catch (err) {
      fail(tf("修改权限失败：{err}", { err: reason(err) }));
    }
    refresh(side);
  };

  const remove = async (side: Side, names: string[]) => {
    const site = nameOf(pane(side));
    const dirs = names.some((name) => entryOf(side, name)?.dir);
    const ok = await confirm({
      title: names.length === 1 ? tf("删除 {name}？", { name: names[0] }) : tf("删除 {n} 项？", { n: names.length }),
      body: dirs
        ? tf("将从 {host} 永久删除所选项及目录内容，无法撤销。", { host: site })
        : tf("将从 {host} 永久删除，无法撤销。", { host: site }),
      action: t("删除"),
      danger: true,
    });
    if (!ok) return;
    for (const name of names) {
      try {
        await on(side, "sftp.remove", { path: full(side, name) });
      } catch (err) {
        fail(tf("删除失败：{err}", { err: reason(err) }));
        break;
      }
    }
    refresh(side);
  };

  /**
   * 两栏之间：所选的传到另一栏的目录。同一台 kuaid 管着两头的交给它；另一台电脑的文件和 SSH 主机之间交给那台，
   * 它的主机表里没有这台时由网页在中间一块块传。
   */
  const transfer = async (side: Side, names: string[]) => {
    const [from, to] = [pane(side), pane(other(side))];
    if (!to.listing || names.length === 0) return;
    if (from.via === to.via && from.host === to.host && from.listing?.path === to.listing.path) {
      fail(t("两栏为同一目录，未传输"));
      return;
    }
    const bad = names.find((name) => !nameOk(name));
    if (bad) {
      fail(tf("无法传输 {name}：名称含有不支持的字符", { name: bad }));
      return;
    }
    const dir = to.listing.path;
    const plan = await clash(names, to.listing.entries, `${nameOf(to)}:${dir}`);
    if (!plan) return;
    // 由谁传：两头归同一台 kuaid 的交给它（两头都是 SSH 主机时由它中转）
    let runner: Via | undefined = from.via === to.via ? from.via : undefined;
    let label = runner !== undefined && from.host && to.host ? relayed(runner) : "";
    if (runner === undefined) {
      const [machine, server] = from.host === null ? [from, to] : [to, from];
      if (machine.via !== null && machine.host === null && server.host && server.via === null) {
        const runs = await peerRuns(machine.via, server.host).catch(() => null);
        if (runs !== null) {
          runner = machine.via;
          label = runs;
        }
      }
    }
    if (runner === undefined) label = tf("经 {m}", { m: t("这台电脑") });
    const route = `${nameOf(from)} → ${nameOf(to)}:${dir}`;
    for (const name of plan.names) {
      const source = place(from.host, full(side, name));
      const target = place(to.host, joinPath(dir, name));
      const entry = entryOf(side, name);
      const head = { route, via: label, name, size: entry?.dir ? 0 : (entry?.size ?? 0), host };
      const by = runner;
      const done =
        by !== undefined
          ? enqueue(head, async (job, update) =>
              copyJob(job, update, await wire(by), { from: source, to: target, overwrite: plan.overwrite, direct: true }),
            )
          : enqueue(head, async (job, update) =>
              pumpJob(job, update, [await wire(from.via), source], [await wire(to.via), target], !!entry?.dir),
            );
      void done.then(() => refresh(other(side)));
    }
  };

  /** 所选的存到这台电脑：一个文件原样，目录、几项打包成 zip。 */
  const download = async (side: Side, names: string[]) => {
    const from = pane(side);
    if (!from.listing || names.length === 0) return;
    const route = `${nameOf(from)}:${from.listing.path} → ${t("这台电脑")}`;
    const single = names.length === 1 ? entryOf(side, names[0]) : undefined;
    const label = from.host ? relayed(from.via) : "";
    if (single && !single.dir) {
      const path = full(side, single.name);
      const out = await sink(single.name, single.size >= STREAM_FROM);
      if (!out) return;
      void enqueue({ route, via: label, name: single.name, size: single.size, host: from.host }, async (job, update) => {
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
    const zipName = `${names.length === 1 ? names[0] : from.listing.path.split("/").filter(Boolean).pop() || "files"}.zip`;
    void enqueue({ route, via: label, name: zipName, size: 0, host: from.host }, async (job, update) => {
      const conn = await wire(from.via);
      // 先数清楚有多少：一层层列
      const items: { path: string; rel: string; entry: Entry }[] = [];
      const dirs: string[] = [];
      const walk = async (path: string, rel: string): Promise<void> => {
        const listing = await conn.call<Listing>("sftp.list", place(from.host, path));
        for (const entry of listing.entries) {
          if (!nameOk(entry.name)) continue;
          const sub = rel ? `${rel}/${entry.name}` : entry.name;
          if (entry.dir && !entry.link) {
            dirs.push(sub);
            await walk(joinPath(path, entry.name), sub);
          } else if (!entry.dir) items.push({ path: joinPath(path, entry.name), rel: sub, entry });
          if (items.length + dirs.length > ZIP_ITEMS_MAX) throw new Error(t("文件过大"));
        }
      };
      // 只下一个目录：包里直接是它的内容（同文件页）
      if (single?.dir) await walk(full(side, single.name), "");
      else {
        for (const name of names) {
          const entry = entryOf(side, name);
          if (!entry) continue;
          if (entry.dir) {
            dirs.push(name);
            await walk(full(side, name), name);
          } else items.push({ path: full(side, name), rel: name, entry });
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
      const zip: ZipItem[] = [
        ...dirs.map((rel) => ({ path: `${rel}/`, mtime: 0, read: null })),
        ...items.map((item) => ({
          path: item.rel,
          mtime: item.entry.mtime * 1000,
          // 一块块读：读到一块交出去一块
          read: async function* () {
            update({ name: item.rel.split("/").pop() ?? item.rel });
            const handle = await openRead(conn, from.host, item.path);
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
    });
  };

  const upload = async (side: Side, picked: Picked[]) => {
    const to = pane(side);
    if (!to.listing) return;
    await sendFiles(to, to.listing, picked, to.host);
    refresh(side);
  };

  /** 双击、回车：目录进去；文件传到另一栏（同电脑版。窄屏只有一栏：下载）。 */
  const enter = (side: Side, names: string[]) => {
    const one = names.length === 1 ? entryOf(side, names[0]) : undefined;
    if (one?.dir) void load(side, full(side, one.name));
    else if (narrow.value) void download(side, names);
    else void transfer(side, names);
  };

  // ---------- 菜单、拖放 ----------

  const rowMenu = (side: Side, name: string): MenuEntry[] => {
    const now = pane(side);
    const names = now.picked.includes(name) ? now.picked : [name];
    const entry = entryOf(side, name);
    const one = names.length === 1;
    const items: MenuEntry[] = [];
    if (!narrow.value) {
      items.push({
        text: tf("传到 {place}", { place: nameOf(pane(other(side))) }),
        icon: side === "left" ? "right" : "left",
        run: () => void transfer(side, names),
      });
    }
    items.push({ text: t("下载"), icon: "dl", run: () => void download(side, names) });
    if (one && entry && !entry.dir) {
      items.push({ text: t("编辑"), icon: "pen", run: () => setEditing({ site: { via: now.via, host: now.host }, path: full(side, name), side }) });
    }
    if (one && entry?.dir && now.host && now.via === null) {
      items.push({ text: t("在终端中打开"), icon: "term", run: () => S.newTerminal(now.host!, full(side, name)) });
    }
    items.push({ text: t("复制路径"), icon: "copy", run: () => void navigator.clipboard?.writeText(names.map((n) => full(side, n)).join("\n")) });
    items.push({ sep: true });
    if (one) {
      items.push({ text: t("重命名…"), icon: "pen", run: () => void rename(side, name) });
      // Windows 上的文件没有权限位
      if (entry?.mode) items.push({ text: t("权限…"), icon: "shield", run: () => void chmod(side, name) });
    }
    items.push({ text: t("删除…"), icon: "trash", danger: true, run: () => void remove(side, names) });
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
        <Queue />
      </div>
    );
  }

  const sides: Side[] = narrow.value ? ["right"] : ["left", "right"];
  return (
    <div class="sfiles">
      <div class="sf">
        {sides.map((side) => (
          <PaneView
            key={side}
            side={side}
            pane={panes[side]}
            active={active === side}
            fixed={side === "right"}
            follow={side === "right" ? follow : undefined}
            onFollow={() => setFollow(!follow)}
            onActivate={() => setActive(side)}
            onOpen={(path, at) => void load(side, path, at)}
            onPick={(picked) => setters[side]({ ...pane(side), picked })}
            onEnter={(names) => enter(side, names)}
            onRefresh={() => refresh(side)}
            onMkdir={() => void mkdir(side)}
            onUpload={async () => upload(side, await pickFiles())}
            onRename={(name) => void rename(side, name)}
            onRemove={(names) => void remove(side, names)}
            onMenu={(event, name) => menu(event, rowMenu(side, name))}
            onDropFiles={async (data) => upload(side, await dropped(data))}
            onDropRows={(from, names) => from !== side && void transfer(from, names)}
          />
        ))}
      </div>
      <Queue />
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

async function uploadJob(job: Job, update: (patch: Partial<Job>) => void, conn: Conn, host: string | null, dir: string, picked: Picked[]): Promise<void> {
  // 子目录先建出来（已有的不算错）
  const made = new Set<string>();
  for (const one of picked) {
    const parts = one.rel.split("/").slice(0, -1);
    for (let at = 1; at <= parts.length; at++) {
      const sub = parts.slice(0, at).join("/");
      if (made.has(sub)) continue;
      made.add(sub);
      await conn.call("sftp.mkdir", place(host, joinPath(dir, sub))).catch(() => undefined);
    }
  }
  let sent = 0;
  for (const one of picked) {
    update({ name: one.rel.split("/").pop() ?? one.rel });
    const from = { name: one.file.name, size: one.file.size, mtime: Math.floor(one.file.lastModified / 1000), mode: 0 };
    await writeFile(conn, host, joinPath(dir, one.rel), from, async (handle) => {
      for (let at = 0; at < one.file.size; at += WRITE) {
        if (job.state === "stop") throw new Error("");
        const chunk = new Uint8Array(await one.file.slice(at, at + WRITE).arrayBuffer());
        await conn.call("sftp.write", { handle }, chunk);
        sent += chunk.length;
        update({ done: sent });
      }
    });
    update({ files: job.files + 1 });
  }
}

/** 由一台的 kuaid 传一项：`sftp.copy` 一路报传到哪。 */
function copyJob(job: Job, update: (patch: Partial<Job>) => void, conn: Conn, params: object): Promise<void> {
  const stream = conn.stream("sftp.copy", params, (head) => {
    const step = head.result as { file?: string; done: number; total: number; files?: number; direct?: boolean };
    update({
      done: step.done,
      size: step.total,
      files: step.files ?? 0,
      ...(step.file ? { name: step.file } : {}),
      ...(step.direct ? { via: t("直传") } : {}),
    });
  });
  job.cancel = () => stream.cancel();
  return stream.done.then(({ head }) => {
    const result = head.result as { files?: number; bytes?: number } | undefined;
    update({ files: result?.files ?? job.files, done: result?.bytes ?? job.done, size: result?.bytes ?? job.size });
  });
}

/** 两头归不同的 kuaid、哪边也接不了：网页在中间一块块传（目录连同里面的）。 */
async function pumpJob(
  job: Job,
  update: (patch: Partial<Job>) => void,
  [src, from]: [Conn, { host?: string; path: string }],
  [dst, to]: [Conn, { host?: string; path: string }],
  dir: boolean,
): Promise<void> {
  const [fromHost, toHost] = [from.host ?? null, to.host ?? null];
  // 先数清楚：目录一层层列
  const files: { from: string; to: string; entry: Entry }[] = [];
  const dirs: string[] = [];
  const walk = async (path: string, target: string): Promise<void> => {
    dirs.push(target);
    const listing = await src.call<Listing>("sftp.list", place(fromHost, path));
    for (const entry of listing.entries) {
      if (!nameOk(entry.name)) continue;
      if (entry.dir && !entry.link) await walk(joinPath(path, entry.name), joinPath(target, entry.name));
      else if (!entry.dir) files.push({ from: joinPath(path, entry.name), to: joinPath(target, entry.name), entry });
    }
  };
  if (dir) await walk(from.path, to.path);
  else {
    const got = await src.call<{ entry: Entry | null }>("sftp.stat", place(fromHost, from.path));
    if (!got.entry) throw new Error(t("文件或目录不存在"));
    files.push({ from: from.path, to: to.path, entry: got.entry });
  }
  update({ size: files.reduce((sum, one) => sum + one.entry.size, 0) });
  for (const path of dirs) await dst.call("sftp.mkdir", place(toHost, path)).catch(() => undefined);
  let sent = 0;
  for (const one of files) {
    update({ name: one.entry.name });
    await writeFile(dst, toHost, one.to, one.entry, (handle) =>
      readFile(job, src, fromHost, one.from, async (chunk) => {
        await dst.call("sftp.write", { handle }, chunk);
        sent += chunk.length;
        update({ done: sent });
      }),
    );
    update({ files: job.files + 1 });
  }
}

/** 经 `via` 那台中转（两台 SSH 主机之间、SSH 主机和这台电脑之间）。 */
function relayed(via: Via): string {
  return tf("经 {m}", { m: siteName(via, null) });
}

/** 排进队列：一项一项传，前面的完了才开始。返回这一项完了（不管成没成）。 */
function enqueue(
  head: { route: string; via: string; name: string; size: number; host: string | null },
  work: (job: Job, update: (patch: Partial<Job>) => void) => Promise<void>,
): Promise<void> {
  const job: Job = {
    id: nextJob++,
    ...head,
    done: 0,
    files: 0,
    state: "wait",
    error: "",
    cancel: () => update({ state: "stop" }),
  };
  const update = (patch: Partial<Job>) => {
    Object.assign(job, patch);
    jobs.value = jobs.value.map((one) => (one.id === job.id ? { ...job } : one));
  };
  jobs.value = [...jobs.value, job];
  const run = queue.then(async () => {
    if (job.state === "stop") return;
    update({ state: "run" });
    const stop = job.cancel;
    job.cancel = () => {
      update({ state: "stop" });
      stop();
    };
    // 传的时候会被取消：每次现读
    const state = () => job.state as Job["state"];
    try {
      await work(job, update);
      if (state() === "run") update({ state: "done" });
    } catch (err) {
      if (state() !== "stop") update({ state: "fail", error: reason(err) });
    }
    update({ ended: Date.now() });
    // 终端下面的那条：传成的过一会儿收起
    window.setTimeout(() => (jobs.value = [...jobs.value]), DONE_KEPT + 100);
  });
  queue = run;
  return run;
}

/** 传输队列。`host`：终端下面那条，只列这台 SSH 主机的还在传的、没传成的（传成的留一会儿）。 */
export function Queue(props: { host?: string }) {
  const now = Date.now();
  const list = props.host
    ? jobs.value.filter(
        (job) =>
          job.host === props.host && job.state !== "stop" && (job.state !== "done" || (job.ended ?? now) > now - DONE_KEPT),
      )
    : jobs.value;
  if (list.length === 0) return null;
  const finished = list.some((job) => job.state !== "run" && job.state !== "wait");
  return (
    <div class={`squeue ${props.host ? "strip" : ""}`}>
      <div class="sqh">
        {t("传输")}
        <span class="sp" />
        {finished && (
          <button
            class="btn sm"
            onClick={() => (jobs.value = jobs.value.filter((job) => !list.includes(job) || job.state === "run" || job.state === "wait"))}
          >
            {t("移除")}
          </button>
        )}
      </div>
      {list.map((job) => {
        const pct = job.size > 0 ? Math.min(100, Math.round((job.done / job.size) * 100)) : 0;
        const state =
          job.state === "wait"
            ? t("等待中")
            : job.state === "stop"
              ? t("已取消")
              : job.state === "fail"
                ? tf("传输失败：{err}", { err: job.error })
                : job.state === "done"
                  ? job.files > 1
                    ? tf("已完成 · {n} 个文件 · {size}", { n: job.files, size: sizeText(job.done) })
                    : tf("已完成 · {size}", { size: sizeText(job.done) })
                  : `${job.name} · ${sizeText(job.done)}${job.size ? ` / ${sizeText(job.size)}` : ""}`;
        return (
          <div key={job.id} class="qi">
            <span class="rt" title={job.route}>
              {job.route}
            </span>
            {job.via && <span class="dz">{job.via}</span>}
            {job.state === "run" ? (
              <span class="bar">
                <i style={{ width: `${pct}%` }} />
              </span>
            ) : (
              <span class="sp" />
            )}
            <span class={`stt ${job.state === "done" ? "ok" : job.state === "fail" ? "bad" : ""}`} title={state}>
              {state}
            </span>
            {(job.state === "run" || job.state === "wait") && (
              <button class="ib" title={t("取消")} onClick={() => job.cancel()}>
                <Icon name="x" />
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** 一页大概几行（PageUp、PageDown） */
const PAGE = 15;

function PaneView(props: {
  side: Side;
  pane: Pane;
  active: boolean;
  fixed: boolean;
  follow?: boolean;
  onFollow: () => void;
  onActivate: () => void;
  onOpen: (path: string, at?: Site) => void;
  onPick: (picked: string[]) => void;
  onEnter: (names: string[]) => void;
  onRefresh: () => void;
  onMkdir: () => void;
  onUpload: () => void;
  onRename: (name: string) => void;
  onRemove: (names: string[]) => void;
  onMenu: (event: MouseEvent, name: string) => void;
  onDropFiles: (data: DataTransfer) => void;
  onDropRows: (from: Side, names: string[]) => void;
}) {
  const { pane, side } = props;
  const [typed, setTyped] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const anchor = useRef<string | null>(null);
  /** 键盘的光标在哪一行 */
  const [cursor, setCursor] = useState<string | null>(null);
  const rowsBox = useRef<HTMLDivElement>(null);
  const entries = pane.listing?.entries ?? [];
  const path = pane.listing?.path ?? pane.path;
  const pick = (event: MouseEvent, name: string) => {
    setCursor(name);
    if (event.shiftKey && anchor.current) {
      const names = entries.map((entry) => entry.name);
      const [a, b] = [names.indexOf(anchor.current), names.indexOf(name)].sort((x, y) => x - y);
      props.onPick(names.slice(a, b + 1));
      return;
    }
    anchor.current = name;
    if (event.ctrlKey || event.metaKey) {
      props.onPick(pane.picked.includes(name) ? pane.picked.filter((one) => one !== name) : [...pane.picked, name]);
    } else props.onPick([name]);
  };
  /** 光标挪到第 `to` 行：按住 Shift 是从起点选到它，不然只选它。 */
  const move = (to: number, extend: boolean) => {
    const names = entries.map((entry) => entry.name);
    const name = names[Math.max(0, Math.min(names.length - 1, to))];
    if (!name) return;
    setCursor(name);
    if (extend && anchor.current && names.includes(anchor.current)) {
      const [a, b] = [names.indexOf(anchor.current), names.indexOf(name)].sort((x, y) => x - y);
      props.onPick(names.slice(a, b + 1));
    } else {
      anchor.current = name;
      props.onPick([name]);
    }
    rowsBox.current?.querySelector<HTMLElement>(`[data-name="${CSS.escape(name)}"]`)?.scrollIntoView({ block: "nearest" });
  };
  const keys = (event: KeyboardEvent) => {
    const mod = event.ctrlKey || event.metaKey;
    const names = entries.map((entry) => entry.name);
    const at = cursor ? names.indexOf(cursor) : -1;
    const step: Record<string, number> = {
      ArrowDown: at < 0 ? 0 : at + 1,
      ArrowUp: at < 0 ? 0 : at - 1,
      PageDown: at < 0 ? 0 : at + PAGE,
      PageUp: at < 0 ? 0 : at - PAGE,
      Home: 0,
      End: names.length - 1,
    };
    if (event.key in step && !mod && !event.altKey) {
      event.preventDefault();
      move(step[event.key], event.shiftKey);
      return;
    }
    const picked = pane.picked;
    if (event.key === "Enter" && picked.length > 0) props.onEnter(picked);
    else if (event.key === "Backspace" && pane.listing?.parent) props.onOpen(pane.listing.parent);
    else if (event.key === "Delete" && picked.length > 0) props.onRemove(picked);
    else if (event.key === "F2" && picked.length === 1) props.onRename(picked[0]);
    else if (event.key === "F5") props.onRefresh();
    else if (event.key.toLowerCase() === "a" && mod) props.onPick(names);
    else if (event.key === "Escape" && picked.length > 0) {
      props.onPick([]);
      anchor.current = null;
      setCursor(null);
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };
  const hosts = (JSON.parse(core()?.store() ?? "{}") as { hosts?: { id: string; name: string }[] }).hosts ?? [];
  const machines = otherHosts();
  return (
    <div
      class={`pane ${props.active ? "act" : ""} ${over ? "dropon" : ""}`}
      onMouseDown={props.onActivate}
      onDragOver={(event) => {
        const types = event.dataTransfer?.types ?? [];
        if (!types.includes("Files") && !types.includes("text/x-kuai-sftp")) return;
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={(event) => {
        if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node)) setOver(false);
      }}
      onDrop={(event) => {
        event.preventDefault();
        setOver(false);
        const data = event.dataTransfer;
        if (!data) return;
        const rows = data.getData("text/x-kuai-sftp");
        if (rows) {
          const { from, names } = JSON.parse(rows) as { from: Side; names: string[] };
          props.onDropRows(from, names);
        } else if (data.types.includes("Files")) props.onDropFiles(data);
      }}
    >
      <div class="pbar">
        {props.fixed ? (
          <span class="site">
            <Icon name="server" />
            {nameOf(pane)}
          </span>
        ) : (
          <Popup
            align="left"
            class="sites"
            button={(open, toggle) => (
              <button class={`site ${open ? "on" : ""}`} onClick={toggle}>
                <Icon name={pane.host ? "server" : "monitor"} />
                {nameOf(pane)}
                <Icon name="down" class="cv" />
              </button>
            )}
          >
            {(close) => {
              const item = (key: string, icon: string, text: string, at: Site) => (
                <button
                  key={key}
                  class="mi"
                  onClick={() => {
                    close();
                    props.onOpen("", at);
                  }}
                >
                  <Icon name={icon} />
                  <span class="mt">{text}</span>
                  {pane.via === at.via && pane.host === at.host && <Icon name="check" class="tick" />}
                </button>
              );
              return (
                <>
                  {item("this", "monitor", S.origin(), { via: null, host: null })}
                  {machines.length > 0 && <h4>{t("经此主机连接")}</h4>}
                  {machines.map((one) => item(`m:${one.chain}`, "monitor", one.name, { via: one.chain, host: null }))}
                  {hosts.length > 0 && <h4>{t("SSH 主机")}</h4>}
                  {hosts.map((one) => item(`h:${one.id}`, "server", one.name, { via: null, host: one.id }))}
                </>
              );
            }}
          </Popup>
        )}
        <input
          class="pth"
          value={typed ?? path}
          title={t("目录路径")}
          onFocus={() => setTyped(path)}
          onBlur={() => setTyped(null)}
          onInput={(event) => setTyped(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && typed != null) {
              props.onOpen(typed.trim());
              (event.currentTarget as HTMLInputElement).blur();
            }
            if (event.key === "Escape") (event.currentTarget as HTMLInputElement).blur();
          }}
        />
        {props.follow !== undefined && (
          <button class={`ib ${props.follow ? "on" : ""}`} title={t("跟随终端目录")} onClick={props.onFollow}>
            <Icon name="link" />
          </button>
        )}
        <button class="ib" title={t("上一级")} disabled={!pane.listing?.parent} onClick={() => pane.listing?.parent && props.onOpen(pane.listing.parent)}>
          <Icon name="up" />
        </button>
        <button class="ib" title={t("刷新")} onClick={props.onRefresh}>
          <Icon name="refresh" />
        </button>
        <button class="ib" title={t("上传")} onClick={props.onUpload}>
          <Icon name="ul" />
        </button>
        <button class="ib" title={t("新建文件夹")} onClick={props.onMkdir}>
          <Icon name="folder" />
        </button>
      </div>
      <div class="frow h">
        <span class="ic" />
        <span class="nm">{t("名称")}</span>
        {!narrow.value && <span class="pm">{t("权限")}</span>}
        <span class="sz">{t("大小")}</span>
        {!narrow.value && <span class="tm">{t("修改时间")}</span>}
      </div>
      <div class="frows" tabIndex={0} ref={rowsBox} onKeyDown={keys}>
        {pane.loading && !pane.listing && (
          <div class="empty in">
            <i class="spin" />
          </div>
        )}
        {pane.error && <div class="empty in bad">{pane.error}</div>}
        {pane.listing && entries.length === 0 && !pane.error && <div class="empty in">{t("此目录为空")}</div>}
        {!pane.error &&
          entries.map((entry) => (
            <div
              key={entry.name}
              data-name={entry.name}
              class={`frow ${pane.picked.includes(entry.name) ? "on" : ""} ${cursor === entry.name ? "kc" : ""}`}
              draggable
              onDragStart={(event) => {
                const names = pane.picked.includes(entry.name) ? pane.picked : [entry.name];
                event.dataTransfer?.setData("text/x-kuai-sftp", JSON.stringify({ from: side, names }));
              }}
              onClick={(event) => pick(event, entry.name)}
              onDblClick={(event) => !event.ctrlKey && !event.shiftKey && props.onEnter([entry.name])}
              onContextMenu={(event) => {
                setCursor(entry.name);
                if (!pane.picked.includes(entry.name)) props.onPick([entry.name]);
                props.onMenu(event, entry.name);
              }}
            >
              <Icon name={entry.dir ? "folder" : "file"} class={entry.dir ? "fo" : ""} />
              <span class="nm" title={entry.name}>
                {entry.name}
              </span>
              {!narrow.value && <span class="pm">{modeText(entry)}</span>}
              <span class="sz">{entry.dir ? "—" : sizeText(entry.size)}</span>
              {!narrow.value && <span class="tm">{whenText(entry.mtime)}</span>}
            </div>
          ))}
      </div>
    </div>
  );
}
