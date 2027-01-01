// 快捷键（同电脑版 fr-ui keymap.rs）：表、按键的写法（同 GPUI：`ctrl-shift-b`）、改过的各台共用（look.ts），浏览器里存一份。
// 全局一个监听（抢在终端前面）按表把键分给登记了动作的那一项；登记的动作回 false 是这次不归它，接着往下找。
// 「终端中由程序处理」的键焦点在终端里时不接，交给终端里的程序；「不可修改」的由终端、输入框自己处理，只列出来。
import { signal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { tf, tk } from "./i18n";

export type KeyGroup = "window" | "page" | "new" | "hub" | "git" | "file" | "terminal";
/** 焦点在终端里时：照样接（keep）、交给程序（pass）；fixed 是终端、输入框自己处理的，不能改 */
export type KeyScope = "keep" | "pass" | "fixed";

export interface KeyEntry {
  id: string;
  group: KeyGroup;
  /** 名字、说明（中文原文，显示时翻译） */
  name: string;
  desc: string;
  defaults: string[];
  scope: KeyScope;
}

export const GROUPS: { key: KeyGroup; title: string; note?: string }[] = [
  { key: "window", title: tk("窗口") },
  { key: "page", title: tk("页面") },
  { key: "new", title: tk("新建终端"), note: tk("在当前仓库中运行对应程序") },
  { key: "hub", title: tk("会话页") },
  { key: "git", title: "Git" },
  { key: "file", title: tk("文件") },
  { key: "terminal", title: tk("终端中"), note: tk("由终端处理，不可修改") },
];

const row = (id: string, group: KeyGroup, name: string, desc: string, defaults: string[], scope: KeyScope): KeyEntry => ({ id, group, name, desc, defaults, scope });

/** 网页做了的那些，先后、默认的键同电脑版 `rows()`。 */
export const ENTRIES: KeyEntry[] = [
  row("tab.close", "window", tk("关闭"), tk("关闭设置或管理页；文件页中关闭当前文件"), ["ctrl-w"], "pass"),
  row("tab.next", "window", tk("下一个仓库"), tk("Git 页、文件页"), ["ctrl-tab"], "keep"),
  row("tab.prev", "window", tk("上一个仓库"), tk("Git 页、文件页"), ["ctrl-shift-tab"], "keep"),
  row("quick", "window", tk("快速打开"), tk("搜索仓库、命令、分支和文件"), ["ctrl-p"], "pass"),
  row("settings", "window", tk("打开设置"), "", ["ctrl-,"], "keep"),
  row("sidebar", "window", tk("收起或展开侧栏"), "", ["ctrl-shift-b"], "keep"),
  row("back", "window", tk("后退"), "", ["alt-left"], "pass"),
  row("forward", "window", tk("前进"), "", ["alt-right"], "pass"),
  row("refresh", "window", tk("刷新"), tk("刷新仓库状态和提交历史"), ["f5"], "pass"),
  row("page.changes", "page", tk("本地修改"), tk("Git 页"), ["ctrl-1"], "keep"),
  row("page.history", "page", tk("所有提交"), tk("Git 页"), ["ctrl-2"], "keep"),
  row("page.head", "page", tk("回到 HEAD"), "", ["ctrl-0"], "keep"),
  row("page.files", "page", tk("文件页"), "", ["ctrl-shift-e"], "keep"),
  row("page.terminal", "page", tk("当前仓库的会话"), tk("在会话页和之前的页面之间切换"), ["ctrl-`"], "keep"),
  row("page.hub", "page", tk("会话页"), "", ["ctrl-shift-a"], "keep"),
  row("page.ssh", "page", tk("远程页"), "", ["ctrl-shift-h"], "keep"),
  row("new.default", "new", tk("新建会话"), tk("在当前仓库中运行默认预设"), ["ctrl-shift-`"], "keep"),
  row("new.pick", "new", tk("选择仓库新建会话"), "", ["ctrl-shift-n"], "keep"),
  row("hub.prev", "hub", tk("上一个终端"), tk("焦点在终端中时也可用"), ["ctrl-shift-up"], "fixed"),
  row("hub.next", "hub", tk("下一个终端"), tk("焦点在终端中时也可用"), ["ctrl-shift-down"], "fixed"),
  row("hub.focus", "hub", tk("切换侧栏与终端焦点"), tk("会话页"), ["f6"], "keep"),
  row("hub.focus_back", "hub", tk("反向切换焦点"), tk("焦点在终端中时也可用"), ["shift-f6"], "keep"),
  row("hub.input", "hub", tk("进入输入"), tk("焦点在会话页侧栏中时"), ["enter"], "fixed"),
  row("hub.open_repo", "hub", tk("打开所在仓库"), tk("焦点在会话页侧栏中时"), ["ctrl-enter"], "pass"),
  row("hub.rename", "hub", tk("重命名终端"), tk("焦点在侧栏中时"), ["f2"], "pass"),
  row("hub.cell", "hub", tk("并排查看时切换窗格"), tk("焦点在终端中时也可用"), ["ctrl-alt-left", "ctrl-alt-right"], "fixed"),
  row("git.commit", "git", tk("提交"), tk("焦点在提交说明、文件列表或改动中时"), ["ctrl-enter"], "fixed"),
  row("git.fetch", "git", tk("获取"), tk("下载远程提交和分支，不改动当前分支"), ["ctrl-shift-f"], "pass"),
  row("git.pull", "git", tk("拉取"), tk("将远程提交合并到当前分支"), ["ctrl-shift-l"], "pass"),
  row("git.push", "git", tk("推送"), tk("将当前分支的新提交上传到远程"), ["ctrl-shift-p"], "pass"),
  row("git.stash", "git", tk("贮藏"), tk("将未提交的改动暂时收起"), ["ctrl-shift-s"], "pass"),
  row("git.branch", "git", tk("新建分支"), "", [], "pass"),
  row("git.find", "git", tk("查找"), tk("Git 页中搜索提交，文件页中查找打开的文件，对话中搜索内容"), ["ctrl-f"], "pass"),
  row("file.save", "file", tk("保存文件"), "", ["ctrl-s"], "pass"),
  row("file.preview", "file", tk("切换预览"), "", ["ctrl-shift-v"], "pass"),
  row("term.interrupt", "terminal", tk("中断"), tk("选中文字时为复制"), ["ctrl-c"], "fixed"),
  row("term.copy", "terminal", tk("复制"), "", ["ctrl-shift-c"], "fixed"),
  row("term.paste", "terminal", tk("粘贴"), tk("粘贴剪贴板中图片或文件的路径"), ["ctrl-v", "shift-insert"], "fixed"),
  row("term.scroll", "terminal", tk("向上、向下翻页"), "", ["shift-pageup", "shift-pagedown"], "fixed"),
];

/** 终端在用、可改的项不能占的（同电脑版 TERMINAL_RESERVED） */
const TERMINAL_RESERVED: [string, string][] = [["ctrl-shift-v", "term.paste"]];

/** 浏览器标签页里浏览器自己留着、网页拿不到的键（装成应用、在独立窗口里打开时能用） */
const BROWSER_RESERVED = new Set([
  "ctrl-w",
  "ctrl-t",
  "ctrl-n",
  "ctrl-shift-n",
  "ctrl-shift-t",
  "ctrl-shift-w",
  "ctrl-tab",
  "ctrl-shift-tab",
  ...Array.from({ length: 9 }, (_, at) => `ctrl-${at + 1}`),
]);

/** 在独立窗口里（装成了应用）：浏览器留着的键也给网页 */
export function standalone(): boolean {
  return window.matchMedia("(display-mode: standalone), (display-mode: window-controls-overlay)").matches;
}

/** 这个键在浏览器标签页里拿不到。 */
export function browserTakes(keys: string): boolean {
  return BROWSER_RESERVED.has(keys) && !standalone();
}

// ---------- 写法 ----------

interface Mods {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
}

/** 修饰键和键名（`ctrl--` 是 Ctrl+减号）。 */
export function split(keys: string): [Mods, string] {
  const mods: Mods = { ctrl: false, alt: false, shift: false };
  let rest = keys;
  for (;;) {
    const at = rest.indexOf("-");
    if (at <= 0 || at === rest.length - 1) break;
    const head = rest.slice(0, at);
    if (head === "ctrl" || head === "cmd") mods.ctrl = true;
    else if (head === "alt") mods.alt = true;
    else if (head === "shift") mods.shift = true;
    else break;
    rest = rest.slice(at + 1);
  }
  return [mods, rest];
}

/** 排成一种写法（ctrl、alt、shift 的先后），比较用。 */
export function norm(keys: string): string {
  const [mods, key] = split(keys);
  return `${mods.ctrl ? "ctrl-" : ""}${mods.alt ? "alt-" : ""}${mods.shift ? "shift-" : ""}${key}`;
}

const NAMED: Record<string, string> = {
  left: "←",
  right: "→",
  up: "↑",
  down: "↓",
  enter: "Enter",
  escape: "Esc",
  space: "Space",
  tab: "Tab",
  backspace: "Backspace",
  delete: "Delete",
  insert: "Insert",
  home: "Home",
  end: "End",
  pageup: "PageUp",
  pagedown: "PageDown",
};

/** 显示的写法：Ctrl+Shift+B（同电脑版 `display`）。 */
export function display(keys: string): string {
  const [mods, key] = split(keys);
  const parts = [mods.ctrl && "Ctrl", mods.shift && "Shift", mods.alt && "Alt"].filter(Boolean) as string[];
  parts.push(NAMED[key] ?? (/^f\d+$/.test(key) ? key.toUpperCase() : key.toUpperCase()));
  return parts.join("+");
}

const CODES: Record<string, string> = {
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Space: "space",
  Enter: "enter",
  NumpadEnter: "enter",
  Escape: "escape",
  Tab: "tab",
  Backspace: "backspace",
  Delete: "delete",
  Insert: "insert",
  Home: "home",
  End: "end",
  PageUp: "pageup",
  PageDown: "pagedown",
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "up",
  ArrowDown: "down",
};

/** 按下的是哪个组合（按键的位置认，不受输入法、键盘布局影响）；只按着修饰键是 null。 */
export function comboOf(event: KeyboardEvent): string | null {
  const code = event.code;
  let key: string | undefined;
  if (/^Key[A-Z]$/.test(code)) key = code.slice(3).toLowerCase();
  else if (/^Digit\d$/.test(code)) key = code.slice(5);
  else if (/^F\d{1,2}$/.test(code)) key = code.toLowerCase();
  else key = CODES[code];
  if (!key) return null;
  return `${event.ctrlKey || event.metaKey ? "ctrl-" : ""}${event.altKey ? "alt-" : ""}${event.shiftKey ? "shift-" : ""}${key}`;
}

// ---------- 改过的 ----------

const STORE = "kuai.keys";

function loadMap(): Record<string, string[]> {
  try {
    const saved = JSON.parse(localStorage.getItem(STORE) ?? "{}") as Record<string, unknown>;
    const out: Record<string, string[]> = {};
    for (const entry of ENTRIES) {
      const keys = saved[entry.id];
      if (entry.scope !== "fixed" && Array.isArray(keys)) out[entry.id] = keys.filter((one): one is string => typeof one === "string").map(norm);
    }
    return out;
  } catch {
    return {};
  }
}

/** 改过的：id → 现在的键（空的是去掉了）；和默认一样的不存 */
export const keymap = signal<Record<string, string[]>>(loadMap());

/** 这一项现在的键。 */
export function keysOf(entry: KeyEntry, map = keymap.value): string[] {
  return (map[entry.id] ?? entry.defaults).map(norm);
}

export function keysOfId(id: string): string[] {
  const entry = ENTRIES.find((one) => one.id === id);
  return entry ? keysOf(entry) : [];
}

/** 提示里写的键：「快速打开（Ctrl+P）」；没有键是空的。 */
export function hint(id: string): string {
  const keys = keysOfId(id)[0];
  return keys ? display(keys) : "";
}

/** 提示后面带上键：「设置（Ctrl+,）」；没有键原样。 */
export function withKey(text: string, id: string): string {
  const keys = hint(id);
  return keys ? tf("{what}（{keys}）", { what: text, keys }) : text;
}

export function changed(entry: KeyEntry, map = keymap.value): boolean {
  return entry.id in map;
}

/** 改成 `keys`（和默认一样就不存）。 */
export function setKeys(entry: KeyEntry, keys: string[]): void {
  const next = { ...keymap.value };
  if (keys.length === entry.defaults.length && keys.every((one, at) => one === norm(entry.defaults[at]))) delete next[entry.id];
  else next[entry.id] = keys;
  keymap.value = next;
  localStorage.setItem(STORE, JSON.stringify(next));
}

export function resetAll(): void {
  keymap.value = {};
  localStorage.removeItem(STORE);
}

/** 占着这个键的那一项。 */
export function ownerOf(keys: string, map = keymap.value): KeyEntry | undefined {
  return ENTRIES.find((entry) => keysOf(entry, map).includes(keys));
}

export type Check = { ok: true; terminal?: string } | { ok: false; why: string } | { ok: false; fixed: KeyEntry } | { ok: false; taken: KeyEntry };

/** `id` 这一项想用 `keys`：能不能用（同电脑版 `check`）。 */
export function check(id: string, keys: string): Check {
  const [mods, key] = split(keys);
  const fn = /^f\d+$/.test(key);
  if (!mods.ctrl && !mods.alt && !fn) return { ok: false, why: tk("需包含 Ctrl 或 Alt（F1–F12 除外）") };
  const other = ENTRIES.find((entry) => entry.id !== id && keysOf(entry).includes(keys));
  if (other) return other.scope === "fixed" ? { ok: false, fixed: other } : { ok: false, taken: other };
  const keeps = ENTRIES.find((entry) => entry.id === id)?.scope === "keep";
  const reserved = TERMINAL_RESERVED.find(([one]) => one === keys);
  if (keeps && reserved) {
    const owner = ENTRIES.find((entry) => entry.id === reserved[1]);
    if (owner) return { ok: false, fixed: owner };
  }
  const use = keeps ? terminalUse(keys) : null;
  return use ? { ok: true, terminal: use } : { ok: true };
}

/** 终端里的程序常用这个键做什么（同电脑版 `terminal_use`）；不常用是 null。 */
export function terminalUse(keys: string): string | null {
  const [mods, key] = split(keys);
  const letter = /^[a-z]$/.test(key);
  if (mods.alt && !mods.ctrl && !mods.shift && (letter || key === ".")) return tk("按词移动、删除");
  if (!(mods.ctrl && !mods.alt && !mods.shift && (letter || key === "\\"))) return null;
  const uses: Record<string, string> = {
    a: tk("移到行首"),
    b: tk("后退一个字符 · tmux 前缀键"),
    c: tk("中断"),
    d: tk("退出"),
    e: tk("移到行尾"),
    f: tk("前进一个字符"),
    g: tk("取消当前输入"),
    h: tk("退格"),
    j: tk("换行"),
    k: tk("删除到行尾"),
    l: tk("清屏"),
    n: tk("下一条命令"),
    p: tk("上一条命令"),
    q: tk("恢复输出"),
    r: tk("搜索历史"),
    s: tk("暂停输出"),
    t: tk("交换字符"),
    u: tk("删除到行首"),
    w: tk("删除一个词"),
    x: tk("Emacs 前缀键 · nano 退出键"),
    y: tk("粘贴删除的内容"),
    z: tk("挂起"),
    "\\": tk("强制退出程序"),
  };
  return uses[key] ?? null;
}

// ---------- 分给动作 ----------

type Run = (event: KeyboardEvent) => boolean | void;
const runs = new Map<string, Run[]>();

/** 设置页录键时：按什么都交给它，不分给动作 */
export const recording = { on: false };

/** 登记一项的动作（后登记的先问）；返回去掉它的函数。 */
export function onKey(id: string, run: Run): () => void {
  const list = runs.get(id) ?? [];
  list.push(run);
  runs.set(id, list);
  return () => {
    const now = runs.get(id) ?? [];
    runs.set(
      id,
      now.filter((one) => one !== run),
    );
  };
}

/** 组件开着时登记（用最新的闭包）。 */
export function useKey(id: string, run: Run): void {
  const latest = useRef(run);
  latest.current = run;
  useEffect(() => onKey(id, (event) => latest.current(event)), [id]);
}

/** 焦点在终端（或对话的输入框）里。上面盖着对话的（休眠的、归档的）看着的不是终端，不算。 */
function inTerminal(): boolean {
  const at = document.activeElement?.closest(".termwrap, .xterm");
  return !!at && !at.closest(".termwrap")?.querySelector(":scope > .tcover:not(:empty)");
}

/** 焦点在能打字的地方：Alt+←→ 归它（按词移动） */
function inText(): boolean {
  const el = document.activeElement as HTMLElement | null;
  if (!el) return false;
  if (el.closest(".xterm")) return false;
  return el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable;
}

window.addEventListener(
  "keydown",
  (event) => {
    if (recording.on || event.isComposing || event.defaultPrevented) return;
    const combo = comboOf(event);
    if (!combo) return;
    const term = inTerminal();
    const covered = !!document.querySelector(".dim");
    for (const entry of ENTRIES) {
      if (entry.scope === "fixed" || !keysOf(entry).includes(combo)) continue;
      // 对话框开着：底下的页面不动（再按一次收起命令面板的除外）
      if (covered && entry.id !== "quick") {
        if (!inText()) event.preventDefault();
        continue;
      }
      if (term && entry.scope === "pass") continue;
      if ((entry.id === "back" || entry.id === "forward") && inText()) continue;
      const list = runs.get(entry.id) ?? [];
      for (let at = list.length - 1; at >= 0; at--) {
        if (list[at](event) !== false) {
          event.preventDefault();
          event.stopPropagation();
          return;
        }
      }
    }
  },
  true,
);
