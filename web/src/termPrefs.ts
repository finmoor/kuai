// 终端设置（同电脑版 `TerminalSettings`、`TermAlerts`）：字号、行高、光标、回滚行数、选中即复制、右键、Ctrl+V，
// 会话行多一行最后一行字。各台共用（look.ts），浏览器里存一份，改了开着的终端立即跟着变。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";

export type TermCursor = "block" | "bar" | "underline";

export interface TermPrefs {
  size: number;
  lineHeight: number;
  cursor: TermCursor;
  blink: boolean;
  scrollback: number;
  copyOnSelect: boolean;
  /** 右键：选着字复制、没选粘贴；或者弹出菜单 */
  rightClick: "paste" | "menu";
  /** Ctrl+V 交给终端里的程序，粘贴改用 Ctrl+Shift+V、Shift+Insert */
  ctrlV: boolean;
  /** 会话行下面多一行屏幕上的最后一行字 */
  lastLine: boolean;
  /** 终端里的 AI 程序连着对话时，打开会话先显示终端还是对话 */
  sessionShow: "terminal" | "chat";
  /** Windows 主机上的终端用哪个 shell（`term.shells` 里的编号）；空的是自动 */
  shell: string;
}

export const SIZE = { def: 13, min: 9, max: 24 };
export const LINE_HEIGHTS = [1, 1.1, 1.25, 1.4, 1.6];
export const SCROLLBACKS = [1_000, 5_000, 10_000, 50_000, 100_000];
export const CURSORS: TermCursor[] = ["block", "bar", "underline"];

export const TERM_DEFAULTS: TermPrefs = {
  size: SIZE.def,
  lineHeight: 1.25,
  cursor: "block",
  blink: false,
  scrollback: 10_000,
  copyOnSelect: false,
  rightClick: "paste",
  ctrlV: false,
  lastLine: false,
  sessionShow: "chat",
  shell: "",
};

const KEY = "kuai.term.prefs2";

/** 离 `value` 最近的一档。 */
const nearest = (choices: number[], value: unknown, def: number) =>
  typeof value === "number" && Number.isFinite(value) ? choices.reduce((best, one) => (Math.abs(one - value) < Math.abs(best - value) ? one : best)) : def;

/** 读存着的（手改坏了的收回范围里、最近的一档，同电脑版 `normalize`）。 */
function load(): TermPrefs {
  let saved: Partial<TermPrefs> = {};
  try {
    saved = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<TermPrefs>;
  } catch {
    // 坏了的当没存
  }
  const size = typeof saved.size === "number" && Number.isFinite(saved.size) ? Math.min(SIZE.max, Math.max(SIZE.min, Math.round(saved.size))) : SIZE.def;
  return {
    size,
    lineHeight: nearest(LINE_HEIGHTS, saved.lineHeight, TERM_DEFAULTS.lineHeight),
    cursor: CURSORS.includes(saved.cursor as TermCursor) ? (saved.cursor as TermCursor) : TERM_DEFAULTS.cursor,
    blink: saved.blink === true,
    scrollback: nearest(SCROLLBACKS, saved.scrollback, TERM_DEFAULTS.scrollback),
    copyOnSelect: saved.copyOnSelect === true,
    rightClick: saved.rightClick === "menu" ? "menu" : "paste",
    ctrlV: saved.ctrlV === true,
    lastLine: saved.lastLine === true,
    sessionShow: saved.sessionShow === "terminal" ? "terminal" : "chat",
    shell: typeof saved.shell === "string" ? saved.shell : "",
  };
}

export const termPrefs = signal<TermPrefs>(load());

/** 连着对话的终端各自选的展示（这次打开页面期间记着）：true 是看对话。没选过的照设置。 */
const talkPicked = signal<Record<string, boolean>>({});

/** 正当终端看着的会话：后来认出它连着对话也不自己换过去。去看了别的再回来，照选的来。 */
const stays = signal<string | null>(null);

/** 这个终端现在显示成对话：没切过的，从「新建对话」开的是对话，别的照设置；正当终端看着的不换。 */
export function showsTalk(row: { id: string; chat_first: boolean }): boolean {
  return talkPicked.value[row.id] ?? ((row.chat_first || termPrefs.value.sessionShow === "chat") && stays.value !== row.id);
}

/** 当终端看着这么久的，连上对话也不自己换过去（毫秒） */
const STAY = 3000;
/** 最近显示成对话的会话：断线、常驻进程重启时一时认不出，认出来了照旧换回去 */
let talked: string | null = null;

/** 会话页显示着会话 `id`：成了对话（`chat`），还是终端。休眠着的盖着对话，恢复以后照旧。 */
export function useShown(id: string, chat: boolean, asleep: boolean): void {
  useEffect(() => {
    if (chat || asleep) talked = id;
    else if (talked !== id) talked = null;
    if (chat || talked) {
      if (chat) stays.value = null;
      return;
    }
    const timer = setTimeout(() => (stays.value = id), STAY);
    return () => clearTimeout(timer);
  }, [id, chat, asleep]);
  // 去看别的了
  useEffect(() => () => void (stays.value = null), [id]);
}

/** 刚开的终端里会起来一个 AI 程序：认出来以前不露出终端（同电脑版 `draw_veil`） */
const veil = signal<{ id: string; at: number } | null>(null);
/** 最多遮这么久；过了 `EMPTY` 还没有程序的（没装、命令写错）提前露出来（毫秒） */
const VEIL = 8000;
const EMPTY = 5000;

export function veilTerm(id: string): void {
  veil.value = { id, at: Date.now() };
}

/** 会话 `row` 现在遮着终端。`empty`：里面没有程序。 */
export function useVeil(row: { id: string; talk: boolean; chat_first: boolean }, empty: boolean): boolean {
  const now = veil.value;
  const mine = now?.id === row.id && !row.talk && showsTalk(row);
  const past = mine ? Date.now() - now.at : 0;
  const on = mine && past < VEIL && !(empty && past >= EMPTY);
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!on) return;
    const timer = setTimeout(() => redraw((n) => n + 1), (past < EMPTY ? EMPTY : VEIL) - past + 50);
    return () => clearTimeout(timer);
  });
  return on;
}

/** 顶栏的切换：在终端和对话之间换。 */
export function toggleTalk(row: { id: string; chat_first: boolean }): void {
  talkPicked.value = { ...talkPicked.value, [row.id]: !showsTalk(row) };
}

/** 显示成对话（从「搜索对话」来的）。 */
export function showTalk(id: string): void {
  talkPicked.value = { ...talkPicked.peek(), [id]: true };
}

/** 对话页的「切换到终端」，新开的会话选的是终端。 */
export function showTerminal(id: string): void {
  talkPicked.value = { ...talkPicked.value, [id]: false };
}

export function setTermPrefs(change: Partial<TermPrefs>): void {
  const next = { ...termPrefs.value, ...change };
  termPrefs.value = next;
  localStorage.setItem(KEY, JSON.stringify(next));
}
