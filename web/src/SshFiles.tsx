// SSH 页的「文件」：两栏，右边是这台 SSH 主机，左边默认是这台主机（网页连着的、发起连接的那台），可换成别的
// SSH 主机。两栏之间由这台主机传（`sftp.copy`）；这台电脑和主机之间：拖进来上传，「下载」存到这台电脑。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { dropped, pickFiles, sizeText, type Picked } from "./filesState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { STREAM_FROM, ZIP_BYTES_MAX, ZIP_ITEMS_MAX, sink, writeZip, type ZipItem } from "./save";
import * as S from "./sshState";
import { call, connection, core, narrow, tick } from "./state";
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

/** 一栏：在哪台（`null` 是这台主机）、哪个目录。 */
interface Pane {
  host: string | null;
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
  /** 「直传」「经 X」 */
  via: string;
  name: string;
  done: number;
  size: number;
  files: number;
  state: "wait" | "run" | "done" | "fail" | "stop";
  error: string;
  cancel: () => void;
}

const jobs = signal<Job[]>([]);
let nextJob = 1;

/** 每台 SSH 主机的两栏走到哪了：换到终端再回来接着 */
const kept = new Map<string, { left: { host: string | null; path: string }; right: string; follow: boolean }>();

/** 几台之间同一时刻只传一项：排着队 */
let queue: Promise<void> = Promise.resolve();

function place(host: string | null, path: string): { host?: string; path: string } {
  return host ? { host, path } : { path };
}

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

/** 这一项哪台（名称）。 */
function siteName(host: string | null): string {
  return host ? S.hostName(host) : S.origin();
}

export function SshFiles(props: { host: string; term: string }) {
  const host = props.host;
  const memo = kept.get(host);
  const fresh = (at: { host: string | null; path: string }): Pane => ({
    ...at,
    listing: null,
    error: "",
    loading: false,
    picked: [],
  });
  const [left, setLeft] = useState<Pane>(fresh(memo?.left ?? { host: null, path: "" }));
  const [right, setRight] = useState<Pane>(fresh({ host, path: memo?.right ?? "" }));
  const [follow, setFollow] = useState(memo?.follow ?? true);
  const [active, setActive] = useState<Side>("right");
  const panes = { left, right };
  const setters = { left: setLeft, right: setRight };
  const latest = useRef(panes);
  latest.current = panes;

  useEffect(() => {
    kept.set(host, { left: { host: left.host, path: left.listing?.path ?? left.path }, right: right.listing?.path ?? right.path, follow });
  });

  // 每栏只认最后一次列的：先发的晚回来不能盖掉后发的（开页时的主目录、跟着终端换的目录）
  const asks = useRef({ left: 0, right: 0 });
  const load = async (side: Side, path: string, at?: string | null) => {
    const now = latest.current[side];
    const site = at === undefined ? now.host : at;
    const ask = ++asks.current[side];
    setters[side]({ ...now, host: site, path, loading: true, error: "" });
    try {
      const listing = await call<Listing>("sftp.list", place(site, path));
      if (ask !== asks.current[side]) return;
      const kept = latest.current[side].picked.filter((name) => listing.entries.some((entry) => entry.name === name));
      setters[side]({ host: site, path: listing.path, listing, error: "", loading: false, picked: path === now.path ? kept : [] });
    } catch (err) {
      if (ask !== asks.current[side]) return;
      setters[side]({ ...latest.current[side], host: site, path, loading: false, error: tf("无法打开目录：{err}", { err: reason(err) }) });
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
    const info = JSON.parse(core()?.session(props.term) ?? "null") as { title?: string } | null;
    const dir = info?.title ? titleDir(info.title) : null;
    if (dir && dir !== followed.current) {
      followed.current = dir;
      void load("right", dir);
    }
  }, [beat, follow, props.term]);

  const pane = (side: Side) => latest.current[side];
  const other = (side: Side): Side => (side === "left" ? "right" : "left");
  const full = (side: Side, name: string) => joinPath(pane(side).listing?.path ?? pane(side).path, name);
  const entryOf = (side: Side, name: string) => pane(side).listing?.entries.find((entry) => entry.name === name);

  // ---------- 动作 ----------

  const mkdir = async (side: Side) => {
    const name = await input({ title: t("新建文件夹"), label: t("文件夹名称"), value: "", action: t("新建") });
    if (!name?.trim()) return;
    if (!nameOk(name.trim())) {
      fail(t("名称不能包含斜杠，也不能是 . 或 .."));
      return;
    }
    try {
      await call("sftp.mkdir", place(pane(side).host, full(side, name.trim())));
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
      await call("sftp.rename", { ...place(pane(side).host, full(side, name)), to: full(side, next.trim()) });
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
      await call("sftp.chmod", { ...place(pane(side).host, full(side, name)), mode: parseInt(typed.trim(), 8) });
    } catch (err) {
      fail(tf("修改权限失败：{err}", { err: reason(err) }));
    }
    refresh(side);
  };

  const remove = async (side: Side, names: string[]) => {
    const site = siteName(pane(side).host);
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
        await call("sftp.remove", place(pane(side).host, full(side, name)));
      } catch (err) {
        fail(tf("删除失败：{err}", { err: reason(err) }));
        break;
      }
    }
    refresh(side);
  };

  /** 同名的先问：覆盖，还是跳过同名项。返回要传的名字和覆不覆盖；取消了是 null。 */
  const clash = async (names: string[], there: Entry[], where: string): Promise<{ names: string[]; overwrite: boolean } | null> => {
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
  };

  /** 两栏之间：所选的传到另一栏的目录（由这台主机传，同一跳板机后的两台直接传）。 */
  const transfer = async (side: Side, names: string[]) => {
    const [from, to] = [pane(side), pane(other(side))];
    if (!to.listing || names.length === 0) return;
    if (from.host === to.host && from.listing?.path === to.listing.path) {
      fail(t("两栏为同一目录，未传输"));
      return;
    }
    const bad = names.find((name) => !nameOk(name));
    if (bad) {
      fail(tf("无法传输 {name}：名称含有不支持的字符", { name: bad }));
      return;
    }
    const dir = to.listing.path;
    const plan = await clash(names, to.listing.entries, `${siteName(to.host)}:${dir}`);
    if (!plan) return;
    const route = `${siteName(from.host)} → ${siteName(to.host)}:${dir}`;
    for (const name of plan.names) {
      const source = place(from.host, full(side, name));
      const target = place(to.host, joinPath(dir, name));
      const entry = entryOf(side, name);
      // 两头都不是这台主机：由它中转（同一跳板机后的两台改成直传时进度里会说）
      const relay = from.host && to.host ? relayed() : "";
      enqueue(route, relay, name, entry?.dir ? 0 : (entry?.size ?? 0), (job, update) =>
        copyJob(job, update, { from: source, to: target, overwrite: plan.overwrite, direct: true }),
      ).then(() => refresh(other(side)));
    }
  };

  /** 这台电脑上的文件传到 `side` 这一栏的目录。 */
  const upload = async (side: Side, picked: Picked[]) => {
    const to = pane(side);
    if (!to.listing || picked.length === 0) return;
    const dir = to.listing.path;
    const tops = [...new Set(picked.map((one) => one.rel.split("/")[0]))];
    const plan = await clash(tops, to.listing.entries, `${siteName(to.host)}:${dir}`);
    if (!plan) return;
    const chosen = picked.filter((one) => plan.names.includes(one.rel.split("/")[0]));
    const size = chosen.reduce((sum, one) => sum + one.file.size, 0);
    const route = `${t("这台电脑")} → ${siteName(to.host)}:${dir}`;
    const name = chosen.length === 1 ? chosen[0].rel : tf("{n} 个文件", { n: chosen.length });
    void enqueue(route, to.host ? relayed() : "", name, size, (job, update) => uploadJob(job, update, to.host, dir, chosen)).then(() =>
      refresh(side),
    );
  };

  /** 所选的存到这台电脑：一个文件原样，目录、几项打包成 zip。 */
  const download = async (side: Side, names: string[]) => {
    const from = pane(side);
    if (!from.listing || names.length === 0) return;
    const route = `${siteName(from.host)}:${from.listing.path} → ${t("这台电脑")}`;
    const single = names.length === 1 ? entryOf(side, names[0]) : undefined;
    if (single && !single.dir) {
      const path = full(side, single.name);
      const out = await sink(single.name, single.size >= STREAM_FROM);
      if (!out) return;
      void enqueue(route, from.host ? relayed() : "", single.name, single.size, async (job, update) => {
        try {
          await readFile(job, from.host, path, async (chunk) => {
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
    void enqueue(route, from.host ? relayed() : "", zipName, 0, async (job, update) => {
      // 先数清楚有多少：一层层列
      const items: { path: string; rel: string; entry: Entry }[] = [];
      const dirs: string[] = [];
      const walk = async (path: string, rel: string): Promise<void> => {
        const listing = await call<Listing>("sftp.list", place(from.host, path));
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
            const live = connection();
            if (!live) throw new Error(t("主机未连接"));
            const handle = await openRead(from.host, item.path);
            try {
              for (;;) {
                if (job.state === "stop") throw new Error("");
                const { payload } = await live.fetch("sftp.read", { handle });
                if (payload.length === 0) break;
                update({ done: job.done + payload.length });
                yield payload;
              }
            } finally {
              await call("sftp.close", { handle }).catch(() => undefined);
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

  // ---------- 菜单、拖放 ----------

  const rowMenu = (side: Side, name: string): MenuEntry[] => {
    const now = pane(side);
    const names = now.picked.includes(name) ? now.picked : [name];
    const entry = entryOf(side, name);
    const one = names.length === 1;
    const items: MenuEntry[] = [];
    if (!narrow.value) {
      items.push({
        text: tf("传到 {place}", { place: siteName(pane(other(side)).host) }),
        icon: side === "left" ? "right" : "left",
        run: () => void transfer(side, names),
      });
    }
    items.push({ text: t("下载"), icon: "dl", run: () => void download(side, names) });
    if (one && entry?.dir && now.host) {
      items.push({ text: t("在终端中打开"), icon: "term", run: () => S.newTerminal(now.host!, full(side, name)) });
    }
    items.push({ text: t("复制路径"), icon: "copy", run: () => void navigator.clipboard?.writeText(names.map((n) => full(side, n)).join("\n")) });
    items.push({ sep: true });
    if (one) {
      items.push({ text: t("重命名…"), icon: "pen", run: () => void rename(side, name) });
      items.push({ text: t("权限…"), icon: "shield", run: () => void chmod(side, name) });
    }
    items.push({ text: t("删除…"), icon: "trash", danger: true, run: () => void remove(side, names) });
    return items;
  };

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
            onRefresh={() => refresh(side)}
            onMkdir={() => void mkdir(side)}
            onUpload={async () => upload(side, await pickFiles())}
            onDownload={(names) => void download(side, names)}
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

/** 打开主机上的一个文件来读：返回句柄。 */
async function openRead(host: string | null, path: string): Promise<number> {
  const opened = await call<{ handle: number }>("sftp.open", place(host, path));
  return opened.handle;
}

/** 读整个文件，一块块交给 `each`。 */
async function readFile(job: Job, host: string | null, path: string, each: (chunk: Uint8Array) => Promise<void>): Promise<void> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  const handle = await openRead(host, path);
  try {
    for (;;) {
      if (job.state === "stop") throw new Error("");
      const { payload } = await live.fetch("sftp.read", { handle });
      if (payload.length === 0) break;
      await each(payload);
    }
  } finally {
    await call("sftp.close", { handle }).catch(() => undefined);
  }
}

/** 上传一块的大小 */
const WRITE = 256 << 10;

async function uploadJob(job: Job, update: (patch: Partial<Job>) => void, host: string | null, dir: string, picked: Picked[]): Promise<void> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  // 子目录先建出来（已有的不算错）
  const made = new Set<string>();
  for (const one of picked) {
    const parts = one.rel.split("/").slice(0, -1);
    for (let at = 1; at <= parts.length; at++) {
      const sub = parts.slice(0, at).join("/");
      if (made.has(sub)) continue;
      made.add(sub);
      await call("sftp.mkdir", place(host, joinPath(dir, sub))).catch(() => undefined);
    }
  }
  let sent = 0;
  for (const one of picked) {
    update({ name: one.rel.split("/").pop() ?? one.rel });
    const opened = await call<{ handle: number }>("sftp.open", { ...place(host, joinPath(dir, one.rel)), write: true });
    try {
      for (let at = 0; at < one.file.size; at += WRITE) {
        if (job.state === "stop") throw new Error("");
        const chunk = new Uint8Array(await one.file.slice(at, at + WRITE).arrayBuffer());
        await live.call("sftp.write", { handle: opened.handle }, chunk);
        sent += chunk.length;
        update({ done: sent });
      }
    } finally {
      const from = { name: one.file.name, size: one.file.size, mtime: Math.floor(one.file.lastModified / 1000), mode: 0 };
      await call("sftp.close", { handle: opened.handle, from }).catch(() => undefined);
    }
    update({ files: job.files + 1 });
  }
}

/** 两栏之间传一项：`sftp.copy` 一路报传到哪。 */
function copyJob(job: Job, update: (patch: Partial<Job>) => void, ask: object): Promise<void> {
  const live = connection();
  if (!live) return Promise.reject(new Error(t("主机未连接")));
  const stream = live.stream("sftp.copy", ask, (head) => {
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

/** 经这台主机中转。 */
function relayed(): string {
  return tf("经 {m}", { m: S.origin() });
}

/** 排进队列：一项一项传，前面的完了才开始（`via` 是经哪台中转，直接的是空的）。返回这一项完了（不管成没成）。 */
function enqueue(
  route: string,
  via: string,
  name: string,
  size: number,
  work: (job: Job, update: (patch: Partial<Job>) => void) => Promise<void>,
): Promise<void> {
  const job: Job = {
    id: nextJob++,
    route,
    via,
    name,
    done: 0,
    size,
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
  });
  queue = run;
  return run;
}

function Queue() {
  const list = jobs.value;
  if (list.length === 0) return null;
  const finished = list.some((job) => job.state !== "run" && job.state !== "wait");
  return (
    <div class="squeue">
      <div class="sqh">
        {t("传输")}
        <span class="sp" />
        {finished && (
          <button class="btn sm" onClick={() => (jobs.value = jobs.value.filter((job) => job.state === "run" || job.state === "wait"))}>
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

function PaneView(props: {
  side: Side;
  pane: Pane;
  active: boolean;
  fixed: boolean;
  follow?: boolean;
  onFollow: () => void;
  onActivate: () => void;
  onOpen: (path: string, host?: string | null) => void;
  onPick: (picked: string[]) => void;
  onRefresh: () => void;
  onMkdir: () => void;
  onUpload: () => void;
  onDownload: (names: string[]) => void;
  onMenu: (event: MouseEvent, name: string) => void;
  onDropFiles: (data: DataTransfer) => void;
  onDropRows: (from: Side, names: string[]) => void;
}) {
  const { pane, side } = props;
  const [typed, setTyped] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const anchor = useRef<string | null>(null);
  const entries = pane.listing?.entries ?? [];
  const path = pane.listing?.path ?? pane.path;
  const pick = (event: MouseEvent, name: string) => {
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
  const hosts = (JSON.parse(core()?.store() ?? "{}") as { hosts?: { id: string; name: string }[] }).hosts ?? [];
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
            {siteName(pane.host)}
          </span>
        ) : (
          <Popup
            align="left"
            class="sites"
            button={(open, toggle) => (
              <button class={`site ${open ? "on" : ""}`} onClick={toggle}>
                <Icon name={pane.host ? "server" : "monitor"} />
                {siteName(pane.host)}
                <Icon name="down" class="cv" />
              </button>
            )}
          >
            {(close) => (
              <>
                <button
                  class="mi"
                  onClick={() => {
                    close();
                    props.onOpen("", null);
                  }}
                >
                  <Icon name="monitor" />
                  <span class="mt">{S.origin()}</span>
                  {!pane.host && <Icon name="check" class="tick" />}
                </button>
                {hosts.length > 0 && <h4>{t("SSH 主机")}</h4>}
                {hosts.map((one) => (
                  <button
                    key={one.id}
                    class="mi"
                    onClick={() => {
                      close();
                      props.onOpen("", one.id);
                    }}
                  >
                    <Icon name="server" />
                    <span class="mt">{one.name}</span>
                    {pane.host === one.id && <Icon name="check" class="tick" />}
                  </button>
                ))}
              </>
            )}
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
      <div class="frows">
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
              class={`frow ${pane.picked.includes(entry.name) ? "on" : ""}`}
              draggable
              onDragStart={(event) => {
                const names = pane.picked.includes(entry.name) ? pane.picked : [entry.name];
                event.dataTransfer?.setData("text/x-kuai-sftp", JSON.stringify({ from: side, names }));
              }}
              onClick={(event) => pick(event, entry.name)}
              onDblClick={() => (entry.dir ? props.onOpen(joinPath(path, entry.name)) : props.onDownload([entry.name]))}
              onContextMenu={(event) => {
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
