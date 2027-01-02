// 右侧栏要的、和对话连着的几样：mod 开着的面板（对话页推来的），程序读哪几份指令、记忆、MCP 服务（`chat.about`）。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import type { AboutView, PaneTab } from "./chat-types";
import { about_view, file_decode, file_encode } from "./core/fr_web";
import { readAll, type Decoded, type FsStat } from "./filesState";
import { ApiError } from "./conn";
import { t, tf } from "./i18n";
import { connection, core } from "./state";
import { fail, reason } from "./ui";

/** 开着的对话说的 */
interface TalkSide {
  panes: PaneTab[];
  /** 变了：上下文明细重算过，MCP 服务可能多了少了 */
  turn: string;
}

/** 正开着的对话各说了什么（会话编号 → 哪几样）；关了去掉。 */
export const talkSides = signal<Record<string, TalkSide>>({});

export function tellSide(id: string, side: TalkSide | null): void {
  const { [id]: _, ...rest } = talkSides.value;
  talkSides.value = side ? { ...rest, [id]: side } : rest;
}

/** 开着的弹窗（SideDialogs.tsx）；`id` 是会话 */
type SideDialog =
  | { kind: "rules"; id: string }
  | { kind: "memory"; id: string }
  /** 由 Kuai 管理的项目记忆：`name` 是项目，`title` 是会话的标题，`dir` 是它启动时的目录，`project` 是哪个项目（没有的照 `dir` 找），
   * `note` 是先看哪一条 */
  | { kind: "mind"; id: string; name: string; title: string; dir: string; project?: string; note?: string }
  | { kind: "server"; id: string; name: string }
  | { kind: "past"; id: string; program: string; cwd: string; query: string };
export const sideDialog = signal<SideDialog | null>(null);

// ---------- 指令、记忆、MCP 服务 ----------

/** 问到的（会话编号 → 画什么）；再问的时候手上的留着。 */
export const abouts = signal<Record<string, AboutView>>({});
let asked = 0;
const last: Record<string, number> = {};

/** 问一次。没问成的照手上的。 */
export async function askAbout(id: string): Promise<void> {
  const live = connection();
  if (!live) return;
  const turn = (last[id] = ++asked);
  try {
    const view = JSON.parse(about_view(JSON.stringify(await live.call("chat.about", { id })))) as AboutView;
    if (last[id] === turn) abouts.value = { ...abouts.value, [id]: view };
  } catch (err) {
    console.warn("chat.about", err);
  }
}

// ---------- 项目记忆 ----------

/** 会话所在项目的记忆（会话编号 → `memory.book` 回的，JSON）；空的是不在哪个项目里。没读到过的没有。 */
export const minds = signal<Record<string, string>>({});
const minding: Record<string, number> = {};

/** 会话 `id` 是在目录 `dir` 里启动的：读它那个项目的。没读成的照手上的。 */
export async function askMind(id: string, dir: string): Promise<void> {
  const live = connection();
  if (!live) return;
  const turn = (minding[id] = ++asked);
  const put = (book: string) => minding[id] === turn && (minds.value = { ...minds.value, [id]: book });
  try {
    put(JSON.stringify(await live.call("memory.book", { dir })));
  } catch (err) {
    if (err instanceof ApiError && err.code === "not_found") put("");
    else console.warn("memory.book", err);
  }
}

// ---------- 读写一份文字 ----------

/** 路径写给人看：主目录里的写 `~/…`。 */
export const homely = (path: string): string => core()?.spell(path) ?? path;

/** 弹窗里编辑着的一份文件（指令、记忆）。 */
export interface TextFile {
  state: "loading" | "ready" | "error";
  error: string;
  /** 主机上有它；没有的保存时新建 */
  exists: boolean;
  /** 编辑框里的 */
  text: string;
  /** 读到、存过的 */
  saved: string;
  dirty: boolean;
  /** 不能编辑的原因 */
  readonly: string;
  /** 别的程序改了、删了它 */
  conflict: "" | "changed" | "gone";
  saving: boolean;
  set: (text: string) => void;
  /** 放弃没存的 */
  revert: () => void;
  /** 照主机上的重读 */
  reload: () => void;
  /** `force`：不管主机上变没变。存成了是真 */
  save: (force?: boolean) => Promise<boolean>;
}

interface Read {
  exists: boolean;
  saved: string;
  readonly: string;
  stat?: FsStat;
  as: Pick<Decoded, "encoding" | "bom" | "crlf">;
}

/** 再大的不在弹窗里编辑（同电脑版 `READ_MAX`） */
const MOST = 4 << 20;
const FRESH: Read["as"] = { encoding: "utf8", bom: false, crlf: false };

/** 目录 `dir` 里的文件 `name`（空的不读）。 */
export function useTextFile(dir: string, name: string): TextFile {
  const [read, setRead] = useState<Read | null>(null);
  const [error, setError] = useState("");
  const [text, setText] = useState("");
  const [conflict, setConflict] = useState<TextFile["conflict"]>("");
  const [saving, setSaving] = useState(false);
  /** 读的是第几次：换了文件以后才到的不要 */
  const turn = useRef(0);

  const load = async () => {
    const mine = ++turn.current;
    setRead(null);
    setError("");
    setText("");
    setConflict("");
    if (!name) return;
    try {
      const got = await fetchText(dir, name);
      if (mine !== turn.current) return;
      if (typeof got === "string") return setError(got);
      setRead(got);
      setText(got.saved);
    } catch (err) {
      if (mine === turn.current) setError(tf("读取失败：{err}", { err: reason(err) }));
    }
  };
  useEffect(() => {
    void load();
    return () => void turn.current++;
  }, [dir, name]);

  const dirty = read !== null && text !== read.saved;
  const save = async (force = false): Promise<boolean> => {
    const live = connection();
    if (!read || saving) return false;
    if (!live) {
      fail(t("主机未连接"));
      return false;
    }
    const mine = turn.current;
    setSaving(true);
    try {
      const params: Record<string, unknown> = { repo: dir, path: name };
      if (conflict === "gone" || (!read.exists && conflict !== "changed")) params.create = true;
      else if (!force && read.stat) params.expect = { mtime: read.stat.mtime, size: read.stat.size, sum: read.stat.sum };
      const bytes = file_encode(text, read.as.encoding, read.as.bom, read.as.crlf);
      const done = await live.call<{ conflict?: boolean; stat: FsStat }>("fs.write", params, bytes);
      if (mine !== turn.current) return !done.conflict;
      if (done.conflict) {
        setConflict(done.stat.exists ? "changed" : "gone");
        return false;
      }
      setRead({ ...read, exists: true, saved: text, stat: done.stat });
      setConflict("");
      return true;
    } catch (err) {
      // 新建的时候别人已经建了它
      if (!read.exists && (await exists(dir, name))) setConflict("changed");
      else fail(tf("保存失败：{err}", { err: reason(err) }));
      return false;
    } finally {
      setSaving(false);
    }
  };
  return {
    state: error ? "error" : read ? "ready" : "loading",
    error,
    exists: read?.exists ?? false,
    text,
    saved: read?.saved ?? "",
    dirty,
    readonly: read?.readonly ?? "",
    conflict,
    saving,
    set: setText,
    revert: () => {
      setText(read?.saved ?? "");
      setConflict("");
    },
    reload: () => void load(),
    save,
  };
}

async function exists(dir: string, name: string): Promise<boolean> {
  const stat = await connection()
    ?.call<FsStat>("fs.stat", { repo: dir, path: name })
    .catch(() => null);
  return stat?.exists ?? false;
}

/** 还没有的当空的（`fs.read` 读它是出错，先问有没有）；打不开的给出原因。 */
async function fetchText(dir: string, name: string): Promise<Read | string> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  let stat = await live.call<FsStat>("fs.stat", { repo: dir, path: name });
  if (!stat.exists) return { exists: false, saved: "", readonly: "", as: FRESH };
  if (stat.dir) return t("无法打开目录");
  const unfit = t("无法读取：不是文本文件，或文件过大。");
  if (stat.size > MOST) return unfit;
  const got = JSON.parse(file_decode(await readAll(dir, name, stat.size, undefined, (now) => (stat = now)))) as Decoded;
  if (got.binary) return unfit;
  return { exists: true, saved: got.text, readonly: stat.readonly ? t("文件只读。") : (got.readonly ?? ""), stat, as: got };
}
