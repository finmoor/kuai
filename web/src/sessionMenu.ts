// 会话的菜单和动作（同电脑版 term_overview/menus.rs、lifecycle.rs、archive.rs）：左栏右键、顶栏「⋯」共用。
// 固定、收起存在浏览器里（按主机分开），同电脑版存在本机设置里。
import { signal } from "@preact/signals";
import { end_texts } from "./core/fr_web";
import { upload as uploadFiles } from "./attach";
import { gitUrl } from "./gitState";
import { HANDOFF_SIZE, canHandOff, handoffItems } from "./handoff";
import { t } from "./i18n";
import { hint } from "./keys";
import { dirOf, openDir } from "./openPath";
import { commandItems } from "./pluginCommands";
import { exportChat } from "./sessionExport";
import { splitEntry } from "./sessionSplit";
import { showsTalk } from "./termPrefs";
import { afterSession, madeOf } from "./worktreeAsk";
import { BROWSER_KEYS, pastePaths, termTools } from "./Term";
import { call, core, go, groups, narrow, route, rowOf, sessionActions, sessionInfo, sideHidden, termSize, via, type SessionGroup, type SessionRow } from "./state";
import { attempt, confirm, fail, input, reason, type MenuEntry } from "./ui";

// ---------- 固定、收起 ----------

interface SidePrefs {
  /** 固定的会话（id） */
  terms: string[];
  /** 固定的仓库、目录（路径） */
  repos: string[];
  /** 收起的仓库、目录（路径）；临时会话那一层是空串 */
  shut: string[];
}

const PREFS = `kuai.side:${via}`;

function loadPrefs(): SidePrefs {
  try {
    const saved = JSON.parse(localStorage.getItem(PREFS) ?? "{}") as Partial<SidePrefs>;
    return { terms: saved.terms ?? [], repos: saved.repos ?? [], shut: saved.shut ?? [] };
  } catch {
    return { terms: [], repos: [], shut: [] };
  }
}

export const sidePrefs = signal<SidePrefs>(loadPrefs());

function editPrefs(edit: (prefs: SidePrefs) => SidePrefs): void {
  sidePrefs.value = edit(sidePrefs.value);
  localStorage.setItem(PREFS, JSON.stringify(sidePrefs.value));
}

function flip(list: string[], one: string): string[] {
  return list.includes(one) ? list.filter((other) => other !== one) : [...list, one];
}

export function togglePinTerm(id: string): void {
  editPrefs((prefs) => ({ ...prefs, terms: flip(prefs.terms, id) }));
}

export function togglePinRepo(key: string): void {
  editPrefs((prefs) => ({ ...prefs, repos: flip(prefs.repos, key) }));
}

export function toggleShut(key: string): void {
  editPrefs((prefs) => ({ ...prefs, shut: flip(prefs.shut, key) }));
}

// ---------- 改名 ----------

/** 正在左栏里改名的会话 */
export const renaming = signal<string | null>(null);

export async function rename(id: string, name: string): Promise<void> {
  renaming.value = null;
  await attempt(() => call("session.set", { id, name: name.trim() }));
}

// ---------- 结束、归档、重启 ----------

/** 会话所在的那一组。 */
function groupWith(id: string): SessionGroup | undefined {
  return groups.value.find((group) => group.sessions.some((row) => row.id === id));
}

/** 结束、归档以后接着看哪一个（同电脑版）：同一组里下一条，末尾的用上一条；这一组没了再找别的组。 */
function neighbor(id: string): string | null {
  const all = groups.value;
  const at = all.findIndex((group) => group.sessions.some((row) => row.id === id));
  if (at < 0) return null;
  const rows = all[at].sessions;
  const index = rows.findIndex((row) => row.id === id);
  const near = rows[index + 1] ?? rows[index - 1];
  if (near) return near.id;
  const other = [...all.slice(at + 1), ...all.slice(0, at)].find((group) => group.sessions.length > 0);
  return other?.sessions[0]?.id ?? null;
}

/** 旁边没有会话了去哪：还停在这个仓库上（「此仓库暂无会话」，同电脑版），临时会话的回首页。 */
function emptyOf(id: string): string {
  const group = groupWith(id);
  return group?.kind === "repo" ? `/?${new URLSearchParams({ repo: group.key })}` : "/";
}

/** 行上的 × 是归档：在跑 AI 程序的会话（同电脑版 `closes_by_archive`）；别的是结束。 */
export function closesByArchive(row: SessionRow): boolean {
  return row.side.badge !== "exited" && row.side.badge !== "offline" && (row.tool.kind === "program" || row.tool.kind === "agent");
}

export async function archive(row: SessionRow): Promise<void> {
  const name = sessionActions(row.id)?.name ?? "";
  const next = neighbor(row.id);
  const empty = emptyOf(row.id);
  const made = madeOf(row.id);
  const done = await attempt(() => call("session.archive", { id: row.id, name }));
  if (done) {
    leaveTo(row.id, next, empty);
    void afterSession(row.id, made);
  }
}

/** 刚在这边结束、归档的：主机的列表里过一会儿才没有 */
let left = "";

/** 结束、归档的是正在看的：换到事先算好的相邻那一条（`next`），没有就回首页。 */
function leaveTo(id: string, next: string | null, empty: string): void {
  left = id;
  const at = route.value;
  if (at.page !== "session" || at.id !== id) return;
  go(next ? `/s/${encodeURIComponent(next)}` : empty, true);
}

/**
 * 结束、重启前要不要先问（同电脑版 `term_end::ask_first`）：程序已经退出的直接做；还在输出的先问；别的问
 * 主机里除了 shell 还有什么程序在跑，有就问（写出程序名），没有直接做；问不出来的也先问。
 */
async function askFirst(row: SessionRow, restart: boolean): Promise<boolean> {
  if (row.side.badge === "exited") return true;
  const repo = groupWith(row.id);
  const place = repo && repo.kind !== "scratch" ? repo.name : "";
  return askEnd(row.id, place, row.title, row.state === "running", restart);
}

/** 结束终端 `term` 前问一句（[`askFirst`] 的后半，定时任务的运行也用）：`place` 是仓库名，`running` 是还在输出。 */
export async function askEnd(term: string, place: string, name: string, running: boolean, restart = false): Promise<boolean> {
  const ask = async (programs: string[] | null) => {
    const texts = JSON.parse(end_texts(place, name, restart, programs ? JSON.stringify(programs) : undefined)) as {
      title: string;
      text: string;
      ok: string;
    };
    return confirm({ title: texts.title, body: texts.text, action: texts.ok, danger: true });
  };
  if (running) return ask(null);
  try {
    const got = await call<{ items: string[] }>("term.programs", { term });
    return got.items.length === 0 ? true : ask(got.items);
  } catch {
    return ask(null);
  }
}

export async function end(row: SessionRow): Promise<void> {
  if (!(await askFirst(row, false))) return;
  const next = neighbor(row.id);
  const empty = emptyOf(row.id);
  const made = madeOf(row.id);
  const done = await attempt(() => call("session.close", { id: row.id }));
  if (done) {
    leaveTo(row.id, next, empty);
    void afterSession(row.id, made);
  }
}

/** 重启终端：原来的结束以后在同一个位置开新的（同电脑版 `restart`）。 */
export async function restart(row: SessionRow, cols: number, rows: number): Promise<void> {
  if (!(await askFirst(row, true))) return;
  const host = core();
  if (!host) return;
  let open: { method: string; params: object };
  try {
    open = JSON.parse(host.restart(row.id, cols, rows)) as { method: string; params: object };
  } catch (err) {
    fail(reason(err));
    return;
  }
  if (!(await attempt(() => call("session.close", { id: row.id })))) return;
  let id = "";
  const opened = await attempt(async () => {
    const got = await call<{ term?: string; id?: string }>(open.method, open.params);
    id = got.term ?? got.id ?? "";
  });
  if (opened && id) go(`/s/${encodeURIComponent(id)}`, true);
}

// ---------- 发送图片或文件 ----------

/** 选文件，传到主机（`~/.kuai/drop/`），路径贴进终端（同电脑版「发送图片或文件…」）。对话会话交给输入框附上。 */
export function sendFiles(row: SessionRow): void {
  const picker = document.createElement("input");
  picker.type = "file";
  picker.multiple = true;
  picker.onchange = () => void upload(row, [...(picker.files ?? [])]);
  picker.click();
}

/** 对话的输入框登记的「附上文件」（会话 id → 附上）。 */
export const chatAttach = new Map<string, (files: File[]) => void>();

/** 显示着的对话登记的「打开查找栏」（会话 id → 打开）。 */
export const chatFinds = signal<Record<string, () => void>>({});

async function upload(row: SessionRow, files: File[]): Promise<void> {
  if (files.length === 0) return;
  // 显示成对话的：附到对话的输入框
  const attach = row.talk && showsTalk(row) ? chatAttach.get(row.id) : undefined;
  if (attach) return attach(files);
  if (row.side.badge === "exited") return fail(t("终端未运行，无法发送。"));
  const slept = sessionInfo(row.id)?.slept;
  if (slept && !slept.waking) return fail(t("会话已休眠，请先点击「继续」。"));
  // 开着画面的：交给它（底下写进度，Esc 取消）
  const shown = termTools.get(row.id);
  if (shown) return shown.send(files);
  let paths: string[];
  try {
    paths = await uploadFiles(files);
  } catch (err) {
    fail(reason(err));
    return;
  }
  if (!pastePaths(row.id, paths)) fail(t("会话已休眠，未粘贴文件路径。"));
}

// ---------- 菜单 ----------

export interface MenuHooks {
  /** 左栏里改名（行内）；顶栏没有行内的，用对话框 */
  rename: () => void;
  /** 终端现在的大小（重启要用） */
  size: () => [number, number];
}

/**
 * 会话的菜单（同电脑版 `term_menu`）。四组：看（打开仓库或目录、固定）、这个会话（重命名、发送文件、定时任务、转交、导出）、
 * 运行（休眠或继续、不自动休眠、重启）、结束（归档、结束并删除）。
 */
export function sessionMenu(row: SessionRow, hooks: MenuHooks): MenuEntry[] {
  const group = groupWith(row.id);
  const pinned = sidePrefs.value.terms.includes(row.id);
  const actions = sessionActions(row.id);
  const items: MenuEntry[] = [];
  const dir = dirOf(row.id);
  if (group?.kind === "repo") items.push({ text: t("打开仓库"), run: () => go(gitUrl(group.key)) });
  else if (dir) items.push({ text: t("在文件页中打开"), run: () => void openDir(dir, true) });
  const at = route.value;
  const beside = splitEntry(row, at.page === "session" ? at.id : null);
  if (beside) items.push(beside);
  items.push({ text: pinned ? t("取消固定") : t("固定"), run: () => togglePinTerm(row.id) });
  const find = chatFinds.value[row.id];
  if (find) items.push({ text: t("在此对话中搜索…"), trail: hint("git.find"), run: find });
  items.push({ sep: true }, { text: t("重命名…"), trail: "F2", run: hooks.rename }, { text: t("发送图片或文件…"), run: () => sendFiles(row) });
  const query = new URLSearchParams({ from: row.id, repo: group?.kind === "repo" ? group.key : "" });
  items.push({ text: t("设为定时任务…"), run: () => go(`/tasks?new&${query}`) });
  if (canHandOff(row)) items.push({ text: t("转交"), children: handoffItems(row.id), size: HANDOFF_SIZE });
  if (actions?.exports) items.push({ text: t("导出对话…"), run: () => exportChat(row.id, row.title) });
  // 网页才有：浏览器占着的键从这里发，全屏后这些键直接进终端
  const tools = termTools.get(row.id);
  if (tools) {
    items.push({ text: t("发送按键"), children: BROWSER_KEYS.map((key) => ({ text: key, run: () => tools.press(key) })) });
    items.push({ text: t("全屏"), run: tools.fullscreen });
  }
  const running: MenuEntry[] = [];
  if (actions?.sleep) running.push({ text: t("休眠"), run: () => void attempt(() => call("session.sleep", { id: row.id })) });
  if (actions?.wake) running.push({ text: t("继续"), run: () => void attempt(() => call("term.wake", { id: row.id })) });
  if (actions && actions.no_sleep != null) {
    const on = actions.no_sleep;
    running.push({ text: t("不自动休眠"), on, run: () => void attempt(() => call("session.set", { id: row.id, no_sleep: !on })) });
  }
  running.push({ text: t("重启"), run: () => void restart(row, ...hooks.size()) });
  if (running.length > 0) items.push({ sep: true }, ...running);
  items.push(
    { sep: true },
    { text: t("归档"), run: () => void archive(row) },
    { text: t("结束并删除"), run: () => void end(row) },
    ...commandItems({ kind: "session", session: row.id }),
  );
  return items;
}

/** 打开它的仓库（Git 页）。 */
export function openRepo(key: string): void {
  go(gitUrl(key));
}

/** 左栏右键、顶栏「⋯」的菜单：改名在左栏里就地改，左栏收着（窄屏）时弹框。 */
export function rowMenu(row: SessionRow): MenuEntry[] {
  return sessionMenu(row, {
    rename: () => {
      if (sideHidden.value || narrow.value) {
        void input({ title: t("重命名会话"), label: t("留空使用默认名称"), value: row.title, action: t("重命名") }).then((name) => {
          if (name != null) void rename(row.id, name);
        });
        return;
      }
      go(`/s/${encodeURIComponent(row.id)}`);
      renaming.value = row.id;
    },
    size: () => {
      const size = termSize();
      return [size.cols, size.rows];
    },
  });
}

// ---------- 回到会话页时显示哪一个 ----------

const LAST = `kuai.session:${via}`;

/** 记下正在看的会话（回到会话页时接着看它）。 */
/** 看着的会话和它旁边的那一个：它没了（程序结束、在别处归档）时去旁边的（同电脑版） */
let seen: { id: string; next: string | null; empty: string } = { id: "", next: null, empty: "/" };

export function rememberSession(id: string): void {
  localStorage.setItem(LAST, id);
  seen = { id, next: neighbor(id), empty: emptyOf(id) };
}

/** 看着的会话 `id` 没了：去哪（旁边的会话，没有了是首页）；不是刚才看着的是 undefined。 */
export function goneTo(id: string): string | undefined {
  if (seen.id !== id) return undefined;
  return seen.next && rowOf(seen.next) ? `/s/${encodeURIComponent(seen.next)}` : seen.empty;
}

/** 仓库 `repo` 的第一个会话（刚结束的不算）。 */
export function firstOf(repo: string): string | null {
  const group = groups.value.find((group) => group.kind === "repo" && group.key === repo);
  return group?.sessions.find((row) => row.id !== left)?.id ?? null;
}

/** 回到会话页时显示哪一个（同电脑版）：上次看的还在就是它；不然先挑要人处理的，再挑第一条。 */
export function pickSession(): string | null {
  const rows = groups.value.flatMap((group) => group.sessions);
  const last = localStorage.getItem(LAST);
  if (last && rows.some((row) => row.id === last)) return last;
  const waiting = rows.find((row) => ["ask", "question", "trouble"].includes(row.side.badge));
  return (waiting ?? rows[0])?.id ?? null;
}
