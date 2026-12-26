// 终端会话：kuaid 发来的是原始输出（接上时先发一段还原屏幕的），交给 xterm.js 画；键盘输入原样发回。
import { effect } from "@preact/signals";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type ITheme } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { upload } from "./attach";
import { termLink, type TermLink } from "./chatLinks";
import { bytes, type Stream } from "./conn";
import { useLinkWeb } from "./links";
import { t, tf } from "./i18n";
import { human_size, paste_paths, term_input_area, term_links, term_locate, term_palette, term_reply } from "./core/fr_web";
import { Icon } from "./icons";
import { restart } from "./sessionMenu";
import { call, connection, core, generation, handshake, machine, reconnect, rowOf, sessionInfo, tick, type Slept } from "./state";
import { attempt, copyText, fail, menu, reason, say } from "./ui";
import { SIZE, setTermPrefs, termPrefs, type TermPrefs } from "./termPrefs";
import { isLight, theme } from "./theme";

/** 终端流的第一条。`restore`：后面紧跟着的还原屏幕用的输出分几段、每段多少字节。 */
interface Opened {
  term: string;
  restore?: number[];
}

/** 终端流的最后一条：程序结束了。 */
export interface Exit {
  exit?: number | null;
  reason?: string | null;
}

/** 终端的颜色（同电脑版 `terminal/colors.rs`）：底色、字色、光标用界面主题的，选区是 --new 的 30%，16 个基本色由核心给。 */
function palette(): ITheme {
  const css = getComputedStyle(document.documentElement);
  const pick = (name: string) => css.getPropertyValue(name).trim();
  const light = isLight();
  const base = term_palette(!light);
  const names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"] as const;
  const colors: Record<string, string> = {};
  names.forEach((name, index) => {
    colors[name] = base[index];
    colors[`bright${name[0].toUpperCase()}${name.slice(1)}`] = base[index + 8];
  });
  return {
    background: pick("--bg"),
    foreground: pick("--fg"),
    cursor: pick("--fg"),
    cursorAccent: pick("--bg"),
    selectionBackground: `${pick("--new")}4d`,
    ...colors,
  };
}

/** 浏览器自己占着、终端里按不出来的键：从菜单发。键名同 `term.keys`。 */
/** 开着的终端（会话 id → 画面）：并排「同时输入」时按各自的模式编 */
const open = new Map<string, Terminal>();

/**
 * 把传到主机上的文件路径贴进终端 `id`（同电脑版 `paste_paths`）：每个路径一次粘贴，程序开着括号粘贴就照它，
 * Windows 主机照它的引号写法。终端不在眼前（没开着画面）是 false。
 */
export function pastePaths(id: string, paths: string[]): boolean {
  const target = open.get(id);
  if (!target || paths.length === 0) return false;
  const windows = handshake()?.os === "windows";
  connection()?.send("term.input", { term: id }, paste_paths(paths, target.modes.bracketedPasteMode, windows));
  return true;
}

/** 光标放进开着的终端 `id`（F6、换格子）；没开着是 false。 */
export function focusTerm(id: string): boolean {
  const target = open.get(id);
  target?.focus();
  return !!target;
}

/** 左栏上用 ↑↓ 换的会话：打开时不抢焦点，焦点留在左栏（Enter、→ 才进去，同电脑版） */
export const keepSide = { on: false };

/** 把在别的终端里敲的 `data` 送进终端 `id`：方向键、Home、End 照它的光标键模式写（应用模式是 ESC O，
 * 平时是 ESC [，同电脑版各按自己的模式编）。 */
export function mirror(id: string, data: string | Uint8Array): void {
  const target = open.get(id);
  let out = data;
  if (typeof data === "string" && target) {
    out = target.modes.applicationCursorKeysMode
      ? data.replace(/\x1b\[([ABCDHF])/g, "\x1bO$1")
      : data.replace(/\x1bO([ABCDHF])/g, "\x1b[$1");
  }
  connection()?.send("term.input", { term: id }, typeof out === "string" ? bytes(out) : out);
}

export const BROWSER_KEYS = ["Ctrl+W", "Ctrl+T", "Ctrl+N", "Ctrl+Tab", "Ctrl+Shift+T", "Ctrl+Shift+N", "F5", "F11", "F12"];

/** 开着的终端的「发送按键」「全屏」（会话 id → 动作），会话的「⋯」菜单用。 */
export const termTools = new Map<string, { press: (key: string) => void; fullscreen: () => void; send: (files: File[]) => void }>();

/** 各终端的重新排（调字号以后）：见 `TermView` 里的 `layout` */
const fits = new WeakMap<Terminal, () => void>();

interface Size {
  cols: number;
  rows: number;
}

/** 照会话的大小画、地方不够时，字最小缩到多大（同电脑版 `MIN_WATCH_FONT`） */
const MIN_FONT = 8;
/** 刚把大小改成这边的，会话列表这么久里报的还是原来的，不算别处又改了（同电脑版 `CLAIM_WAIT`） */
const CLAIM_WAIT = 5000;
/** 仿真器自己回答程序的话（是什么终端、光标在哪、什么颜色），不是敲的 */
const REPLY = /^\x1b(?:\[(?:\??\d+;\d+R|0n|[?>][\d;]*c|\??[\d;]*\$y|[468];\d+;\d+t)|\]\d[\d;]*;[^\x07\x1b]*(?:\x07|\x1b\\)|P[^\x1b]*\x1b\\)$/;
/** 报给程序的焦点进出、鼠标，不算在这里打字 */
const REPORT = /^\x1b\[(?:[IO]$|<|M)/;

/** 调终端字号（`step` 为 0 是回到默认）：Ctrl+加减号在 9～24 之间调，Ctrl+0 回到默认（同电脑版）。 */
function zoom(step: number): void {
  const now = termPrefs.value.size;
  setTermPrefs({ size: step === 0 ? SIZE.def : Math.min(SIZE.max, Math.max(SIZE.min, now + step)) });
}

/** 终端设置里的几项（字号、行高、光标、回滚行数）。 */
function prefOptions(prefs: TermPrefs) {
  return {
    fontSize: prefs.size,
    lineHeight: prefs.lineHeight,
    cursorStyle: prefs.cursor,
    cursorBlink: prefs.blink,
    scrollback: prefs.scrollback,
  };
}

function options() {
  return {
    // 同电脑版的默认：Windows 是 Consolas，别的系统是 DejaVu Sans Mono
    fontFamily: 'Consolas, "DejaVu Sans Mono", "Microsoft YaHei UI", monospace',
    ...prefOptions(termPrefs.value),
    allowProposedApi: true,
    theme: palette(),
  };
}

// 设置改了：开着的终端立即跟着变，重新排
effect(() => {
  const now = prefOptions(termPrefs.value);
  for (const terminal of open.values()) {
    Object.assign(terminal.options, now);
    fits.get(terminal)?.();
  }
});

/** 终端底下的一句话（同电脑版 `notice`）：正在连、连不上、断开、程序结束（按 Enter 重试、重新连接、重启），
 *  正在传文件、刚取消。 */
type Notice = { kind: "connecting" | "failed" | "lost" | "exited" | "info"; text: string };

/** 一条发出去的消息（kuaid 在按回车时记下的，同电脑版 `TermMark`）：`at` 是毫秒。 */
interface Mark {
  text: string;
  at: number;
}

/** 刻度之间最宽、最窄；左边留白多宽；回到底部的按钮多大、离底多远；跳到消息后那一行亮多久（同电脑版 scroll.rs） */
const TICK_GAP = [9, 4] as const;
const GUTTER = 16;
const BUTTON = 30;
const BUTTON_GAP = 10;
const FLASH = 900;

/** 刻度怎么排（同电脑版 `Ticks`）：整列竖着居中，挤不下只画最近的。 */
function ticks(count: number, height: number) {
  const room = Math.max(0, height - 16);
  const step = count <= 1 ? 0 : Math.min(TICK_GAP[0], Math.max(TICK_GAP[1], room / (count - 1)));
  const fits = step > 0 ? Math.min(count, Math.floor(room / step) + 1) : count;
  const first = count - fits;
  const start = (height - step * Math.max(0, fits - 1)) / 2;
  const y = (index: number) => start + step * (index - first);
  const hit = (at: number): number | null => {
    if (count === 0) return null;
    const index = Math.min(count - 1, step > 0 ? Math.max(0, Math.round((at - start) / step)) + first : first);
    return Math.abs(y(index) - at) <= Math.max(step / 2, 5) ? index : null;
  };
  return { first, y, hit };
}

/** 发出的时刻：今天的写「14:05」，别的天「12-18 14:05」（同电脑版 `sent_at`）。 */
function sentAt(at: number): string {
  const when = new Date(at);
  const two = (n: number) => String(n).padStart(2, "0");
  const time = `${two(when.getHours())}:${two(when.getMinutes())}`;
  return when.toDateString() === new Date().toDateString() ? time : `${two(when.getMonth() + 1)}-${two(when.getDate())} ${time}`;
}

/** 终端第 `from` 到 `to` 行（缓冲区里的行号，不含 `to`）的字，交给核心认消息、输入区。 */
function readRows(terminal: Terminal, from: number, to: number): { text: string; wraps: boolean }[] {
  const buffer = terminal.buffer.active;
  const rows: { text: string; wraps: boolean }[] = [];
  for (let at = from; at < to; at++) {
    const line = buffer.getLine(at);
    const wraps = !!buffer.getLine(at + 1)?.isWrapped;
    rows.push({ text: line?.translateToString(!wraps) ?? "", wraps });
  }
  return rows;
}

/** 屏幕上的输入区（核心认的）：屏幕的第几行到第几行（不含 `end`），认不出是 null。 */
function inputArea(rows: { text: string; wraps: boolean }[], cursor: number): { start: number; end: number } | null {
  try {
    const area = term_input_area(JSON.stringify(rows), cursor, true);
    return area.length === 2 ? { start: area[0], end: area[1] } : null;
  } catch {
    return null;
  }
}

/** 往回翻着时固定在画面最下面的输入区（同电脑版 `fixed_area`）：屏幕上从第 `top` 行起的 `len` 行；输入区
 *  下面还空着几行的，刚往回翻的几行跟着往下挪，贴到底边才停住。 */
function fixedArea(terminal: Terminal): { top: number; len: number } {
  const buffer = terminal.buffer.active;
  const offset = buffer.baseY - buffer.viewportY;
  if (offset <= 0 || buffer.type === "alternate") return { top: 0, len: 0 };
  const rows = terminal.rows;
  const area = inputArea(readRows(terminal, buffer.baseY, buffer.baseY + rows), buffer.cursorY);
  if (!area) return { top: 0, len: 0 };
  const below = rows - area.end;
  return { top: area.start, len: rows - area.start - Math.min(below, offset) };
}

/** 256 色里第 `index` 个（前 16 个用主题的）。 */
function color256(index: number, base: string[]): string {
  if (index < 16) return base[index];
  if (index < 232) {
    const levels = [0, 95, 135, 175, 215, 255];
    const at = index - 16;
    return `rgb(${levels[Math.floor(at / 36)]},${levels[Math.floor(at / 6) % 6]},${levels[at % 6]})`;
  }
  const gray = 8 + (index - 232) * 10;
  return `rgb(${gray},${gray},${gray})`;
}

/** 认第 `y` 行的链接时连着看上下这么多行：折成几行的要接起来 */
const AROUND = 60;

/** 第 `y` 行（缓冲区里的行号）上的链接（核心认的网址、路径、插件加的）。有宽字的行带上每个字在第几格（`at`）。
 *  `web`：仓库的网页首页，插件加的用得到。 */
function linksOn(terminal: Terminal, y: number, id: string, web: string): TermLink[] {
  const buffer = terminal.buffer.active;
  const first = Math.max(0, y - AROUND);
  const rows = readRows(terminal, first, Math.min(buffer.length, y + AROUND + 1)).map((row, index) => {
    // 一个字占一格的：英文、制表线
    if (/^[\x20-\x7e\u2500-\u257f]*$/.test(row.text)) return row;
    const line = buffer.getLine(first + index);
    let text = "";
    const at: number[] = [];
    for (let x = 0; x < terminal.cols; x++) {
      const cell = line?.getCell(x);
      if (!cell || cell.getWidth() === 0) continue;
      for (const char of cell.getChars() || " ") {
        text += char;
        at.push(x);
      }
    }
    return { text, at, wraps: row.wraps };
  });
  try {
    const info = sessionInfo(id);
    const place = {
      root: core()?.session_root(id) ?? "",
      cwd: info?.cwd ?? "",
      home: handshake()?.home ?? "",
      host: machine(),
      program: info?.talk?.agent.id ?? "",
      web,
    };
    return JSON.parse(term_links(JSON.stringify(rows), first, terminal.cols, y, JSON.stringify(place))) as TermLink[];
  } catch {
    return [];
  }
}

/** 终端上鼠标所在的格子（缓冲区里的行号）；不在画面上是 null。 */
function cellAt(terminal: Terminal, screen: Element | null, event: MouseEvent): { x: number; y: number } | null {
  const box = screen?.getBoundingClientRect();
  if (!box || box.width === 0) return null;
  const x = Math.floor(((event.clientX - box.left) / box.width) * terminal.cols);
  const row = Math.floor(((event.clientY - box.top) / box.height) * terminal.rows);
  if (x < 0 || row < 0 || x >= terminal.cols || row >= terminal.rows) return null;
  return { x, y: terminal.buffer.active.viewportY + row };
}

/**
 * 一个开着的终端。`head`：顶栏怎么画，给它终端自己的两个按钮（发送按键、全屏）。
 * `asleep`：休眠了（程序结束了、画面留着），点「继续」恢复；恢复中的也算。
 * 远程页的：`watch` 只看（已经结束的会话，看了 kuaid 也接着留），`onSsh` 收连接的样子，`onExit` 收退出码，
 * 结束的样子由外面画；`children` 盖在画面上（连接中、连不上、断开）。
 *
 * 大小：平时接上就把会话改成这边放得下的。只看的、别处（电脑上、手机上）又改了大小的，照会话自己的大小画，
 * 放不下就把字缩小；在这里点一下、打字、改窗口大小，再改成这边的（同电脑版 `wants_size`、`claim`）。
 */
export function TermView(props: {
  id: string;
  asleep?: boolean;
  head: (buttons: ComponentChildren) => ComponentChildren;
  watch?: boolean;
  onSsh?: (brief: { host: string; connected?: boolean; reason?: string }) => void;
  /** 远程页的终端：远程主机上的本地地址（localhost:3000 这类）在这里打不开，复制下来提示去端口转发（同电脑版） */
  ssh?: boolean;
  onExit?: (exit: Exit) => void;
  children?: ComponentChildren;
  /** 终端右边的面板（SSH 终端的详情） */
  side?: ComponentChildren;
  /** 在这里敲的（送出去以后；并排「同时输入」用） */
  onTyped?: (data: string | Uint8Array) => void;
  /** 打开时不抢焦点（并排着的另几个） */
  quiet?: boolean;
  /** 不画框，铺满（定时任务的运行页，同电脑版 `RunPeek`）；输入时顶上一条主色细线 */
  bare?: boolean;
}) {
  const id = props.id;
  const box = useRef<HTMLDivElement>(null);
  const wrap = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const [note, setNote] = useState<Notice | null>(null);
  const [retry, setRetry] = useState(0);
  // 正在传文件（进度）、刚取消的那一句
  const [sending, setSending] = useState<string | null>(null);
  const [flash, setFlash] = useState<string | null>(null);
  const stop = useRef<AbortController | null>(null);
  // 发出去的消息、往回翻着、翻着时来了新输出、鼠标停在第几条的刻度上、刚跳到的那一行
  const [marks, setMarks] = useState<Mark[]>([]);
  const [view, setView] = useState({ top: 0, base: 0, alt: false });
  const [unseen, setUnseen] = useState(false);
  const [hovered, setHovered] = useState<number | null>(null);
  const [jumped, setJumped] = useState<number | null>(null);
  const [beat, setBeat] = useState(0);
  // 按住 Ctrl 指着的链接占哪几截（画线）
  const [lined, setLined] = useState<TermLink["pieces"] | null>(null);
  const round = generation.value;
  // 最新的回调、状态（终端只建一次，回调跟着换）
  const typedRef = useRef(props.onTyped);
  typedRef.current = props.onTyped;
  const noteRef = useRef(note);
  const sshRef = useRef(!!props.ssh);
  sshRef.current = !!props.ssh;
  const webRef = useRef("");
  webRef.current = useLinkWeb(id, "");
  noteRef.current = note;
  const watchRef = useRef(props.watch);
  watchRef.current = props.watch;
  const ownRef = useRef(!props.onExit);
  ownRef.current = !props.onExit;
  // 休眠着、没在恢复：敲的字不送出（同电脑版 `dormant`）
  const dormant = useRef(false);
  void tick.value;
  const info = sessionInfo(id);
  dormant.current = !!props.asleep && !info?.slept?.waking;
  // 会话现在的大小：列表里说的，不在列表里是 0
  const [cols, rows] = [info?.cols ?? 0, info?.rows ?? 0];
  const told = useRef<Size>({ cols, rows });
  told.current = { cols, rows };
  // 照会话自己的大小画时是它的大小；空着是照这边放得下的
  const grid = useRef<Size | null>(null);
  // 上一次改成这边的：什么时候、改之前列表里说的
  const claimed = useRef({ at: 0, cols: 0, rows: 0 });
  const mine = () => (claimed.current = { at: Date.now(), ...told.current });
  const [again, setAgain] = useState(0);
  // 跟着会话的大小重新接：不说「正在连接主机…」
  const follow = useRef(false);
  // 接着、程序还在
  const alive = useRef(false);

  /** 把文件传到主机，路径贴进终端（同电脑版 `send`）：底下写进度，Esc 取消。 */
  const sendFiles = async (files: File[]) => {
    if (files.length === 0 || stop.current) return;
    const now = noteRef.current;
    if (now && now.kind !== "info") return fail(t("终端未运行，无法发送。"));
    if (dormant.current) return fail(t("会话已休眠，请先点击「继续」。"));
    const ctl = new AbortController();
    stop.current = ctl;
    setFlash(null);
    try {
      const paths = await upload(
        files,
        (index, file, sent) => {
          const progress = file.size > 0 ? tf("：{sent} / {total}", { sent: human_size(sent), total: human_size(file.size) }) : "";
          setSending(
            files.length > 1
              ? tf("正在上传 {index}/{count} · {name}{progress}。按 Esc 取消。", { index: index + 1, count: files.length, name: file.name, progress })
              : tf("正在上传 {name}{progress}。按 Esc 取消。", { name: file.name, progress }),
          );
        },
        ctl.signal,
      );
      pastePaths(id, paths);
    } catch (err) {
      if (ctl.signal.aborted) setFlash(t("已取消上传。"));
      else fail(reason(err));
    } finally {
      stop.current = null;
      setSending(null);
      term.current?.focus();
    }
  };
  const sendRef = useRef(sendFiles);
  sendRef.current = sendFiles;

  /** 程序没在跑时按 Enter（同电脑版）：结束了是重启，连接断了是重新接上，连不上是再试。 */
  const revive = (kind: Notice["kind"]) => {
    const terminal = term.current;
    if (kind === "lost") reconnect();
    else if (kind === "failed") setRetry((n) => n + 1);
    else if (kind === "exited") {
      const row = rowOf(id);
      if (row && terminal) void restart(row, terminal.cols, terminal.rows);
    }
  };
  const reviveRef = useRef(revive);
  reviveRef.current = revive;

  // 终端本身只建一次；每连上一次重新接（画面由 kuaid 还原）
  useEffect(() => {
    const terminal = new Terminal(options());
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(box.current!);
    const layout = () => {
      const size = termPrefs.value.size;
      terminal.options.fontSize = size;
      box.current!.classList.remove("over");
      const own = grid.current;
      if (!own) return fit.fit();
      let room = fit.proposeDimensions();
      const share = room ? Math.min(1, room.cols / own.cols, room.rows / own.rows) : 1;
      for (let font = Math.ceil(size * share * 2) / 2; room && share < 1; font -= 0.5) {
        terminal.options.fontSize = Math.max(MIN_FONT, font);
        room = fit.proposeDimensions();
        if (font <= MIN_FONT || !room || (room.cols >= own.cols && room.rows >= own.rows)) break;
      }
      // 字小到头还放不下（手机上看宽的）：能横着滑
      if (room && (room.cols < own.cols || room.rows < own.rows)) box.current!.classList.add("over");
      terminal.resize(own.cols, own.rows);
    };
    const claim = () => {
      if (!grid.current || !alive.current || dormant.current) return;
      grid.current = null;
      layout();
    };
    if (props.watch && told.current.cols > 0) grid.current = told.current;
    layout();
    fits.set(terminal, layout);
    term.current = terminal;
    open.set(id, terminal);
    const send = (data: string | Uint8Array) => {
      if (noteRef.current && noteRef.current.kind !== "info") return;
      if (dormant.current) {
        say({ text: t("点击「继续」恢复会话"), info: true });
        return;
      }
      if (typeof data === "string") {
        // 只看的不答程序的话：正经接着它的那一头或者 kuaid 答，再答就重了（同电脑版）
        if (REPLY.test(data)) {
          if (watchRef.current) return;
        } else if (!REPORT.test(data)) claim();
      }
      const payload = typeof data === "string" ? bytes(data) : data;
      connection()?.send("term.input", { term: id }, payload);
      typedRef.current?.(data);
      // 往回翻着、输入区固定住时打字画面不动，按回车才回到底部（同电脑版 `type_in`）
      if (typeof data === "string" && data.includes("\r")) terminal.scrollToBottom();
    };
    const typed = terminal.onData(send);
    const binary = terminal.onBinary((data) => send(Uint8Array.from(data, (char) => char.charCodeAt(0))));
    const resized = terminal.onResize(({ cols, rows }) => {
      if (grid.current) return;
      mine();
      connection()?.send("term.resize", { term: id, cols, rows });
      // 新开的终端照这个大小开
      localStorage.setItem("kuai.term.view", `${cols}x${rows}`);
    });
    // 往回翻着（回到底部的按钮）、翻着时来了新输出（按钮上的蓝点）、全屏程序（没有往回翻的记录）
    // 往回翻着时输入区上面的字变了才算新输出（同电脑版 `watch_outside`）：开始往回翻时记下那时的样子
    let outside: string | null = null;
    const outsideNow = () => {
      const buffer = terminal.buffer.active;
      const rows = readRows(terminal, buffer.baseY, buffer.baseY + terminal.rows);
      const area = inputArea(rows, buffer.cursorY);
      return rows.slice(0, area ? area.start : rows.length).map((row) => row.text).join("\n");
    };
    const look = () => {
      const buffer = terminal.buffer.active;
      const back = buffer.viewportY < buffer.baseY;
      if (back && outside === null) outside = outsideNow();
      if (!back) outside = null;
      setView((was) =>
        was.top === buffer.viewportY && was.base === buffer.baseY && was.alt === (buffer.type === "alternate")
          ? was
          : { top: buffer.viewportY, base: buffer.baseY, alt: buffer.type === "alternate" },
      );
      if (buffer.viewportY >= buffer.baseY) setUnseen(false);
    };
    const scrolled = terminal.onScroll(look);
    const parsed = terminal.onWriteParsed(() => {
      const buffer = terminal.buffer.active;
      if (buffer.viewportY < buffer.baseY && outside !== null && outsideNow() !== outside) setUnseen(true);
      look();
    });
    const switched = terminal.buffer.onBufferChange(look);
    // 选中即复制（设置里开了，同电脑版 `copy_on_select`）
    const selecting = terminal.onSelectionChange(() => {
      if (termPrefs.value.copyOnSelect && terminal.hasSelection()) void navigator.clipboard?.writeText(terminal.getSelection());
    });
    // 没有剪贴板接口的（http 地址）松开时才复制：那个办法要挪焦点
    const lifted = () => {
      if (!navigator.clipboard && termPrefs.value.copyOnSelect && terminal.hasSelection()) void copyText(terminal.getSelection());
    };
    box.current!.addEventListener("mouseup", lifted);
    // 键（同电脑版 input.rs）：Ctrl+加减号、Ctrl+0 调字号；传文件时 Esc 取消；选着字时 Ctrl+C、任何时候
    // Ctrl+Shift+C 复制；Ctrl+V、Ctrl+Shift+V、Shift+Insert 交给浏览器粘贴；Alt+V 发剪贴板里的图片；
    // 程序没在跑时 Enter 重试、重新连接、重启，别的键不送
    terminal.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown") return true;
      const key = event.key.toLowerCase();
      const ctrl = (event.ctrlKey || event.metaKey) && !event.altKey;
      if (ctrl && !event.shiftKey && ["=", "+", "-", "0"].includes(key)) {
        event.preventDefault();
        zoom(key === "0" ? 0 : key === "-" ? -1 : 1);
        return false;
      }
      if (key === "escape" && stop.current) {
        stop.current.abort();
        return false;
      }
      if (ctrl && key === "c" && (event.shiftKey || terminal.hasSelection())) {
        event.preventDefault();
        void copyText(terminal.getSelection());
        terminal.clearSelection();
        return false;
      }
      // Ctrl+V 交给程序（设置里开了）：粘贴只用 Ctrl+Shift+V、Shift+Insert
      if (ctrl && key === "v" && !event.shiftKey && termPrefs.value.ctrlV) return true;
      if ((ctrl && key === "v") || (event.shiftKey && key === "insert")) return false;
      if (event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && event.code === "KeyV") {
        event.preventDefault();
        void clipImages().then((files) => {
          if (files.length > 0) void sendRef.current(files);
          else send("\x1bv");
        });
        return false;
      }
      const now = noteRef.current;
      if (now && now.kind !== "info") {
        if (event.shiftKey && (key === "pageup" || key === "pagedown")) return true;
        if (key === "enter" && now.kind !== "connecting" && !watchRef.current && ownRef.current) reviveRef.current(now.kind);
        return false;
      }
      return true;
    });
    // 链接：按住 Ctrl 单击打开（同电脑版），按着 Ctrl 时才画下划线。xterm 的一个链接只能是连着的一段，折成
    // 几行的一行给一截；线自己画（见 `Lined`），几截一起出
    let under: TermLink["pieces"] | null = null;
    // Ctrl 按没按着，照最近的那个事件：画面变了，xterm 会拿之前的鼠标事件再来一遍，那时按没按着不算数
    let ctrl = { on: false, at: 0 };
    const underline = (event?: Event, on = false) => {
      if (event && event.timeStamp >= ctrl.at) ctrl = { on, at: event.timeStamp };
      setLined(ctrl.on ? under : null);
      terminal.element?.classList.toggle("xterm-cursor-pointer", ctrl.on && under !== null);
    };
    const pressed = (event: MouseEvent | KeyboardEvent) => event.ctrlKey || event.metaKey;
    const provider = terminal.registerLinkProvider({
      provideLinks(y, callback) {
        callback(
          linksOn(terminal, y - 1, id, webRef.current).flatMap((link) =>
            link.pieces
              .filter((piece) => piece.row === y - 1)
              .map((piece) => ({
                range: { start: { x: piece.start + 1, y }, end: { x: piece.end, y } },
                text: link.shown,
                decorations: { underline: false, pointerCursor: false },
                activate: (event: MouseEvent) => {
                  if (pressed(event)) void termLink(link, { session: id, ssh: sshRef.current });
                },
                hover: (event: MouseEvent) => {
                  under = link.pieces;
                  underline(event, pressed(event));
                  if (link.tip) terminal.element!.title = link.tip;
                },
                leave: () => {
                  under = null;
                  underline();
                  terminal.element!.removeAttribute("title");
                },
              })),
          ),
        );
      },
    });
    // 停在链接上时按下、松开 Ctrl
    const held = (event: KeyboardEvent) => underline(event, pressed(event));
    const away = (event: Event) => underline(event);
    window.addEventListener("keydown", held, true);
    window.addEventListener("keyup", held, true);
    window.addEventListener("blur", away);
    // 粘贴里只有文件（截图）：传到主机
    const pasted = (event: ClipboardEvent) => {
      const files = [...(event.clipboardData?.files ?? [])];
      if (files.length === 0 || event.clipboardData?.getData("text/plain")) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      void sendRef.current(files);
    };
    box.current!.addEventListener("paste", pasted, true);
    // 点了画面（不是在选字）就是这边要用
    const pressedHere = (event: MouseEvent) => {
      if (event.button === 0) window.setTimeout(() => !terminal.hasSelection() && claim());
    };
    box.current!.addEventListener("mouseup", pressedHere);
    let shown = "";
    const watch = new ResizeObserver(([entry]) => {
      const now = `${Math.round(entry.contentRect.width)}x${Math.round(entry.contentRect.height)}`;
      const changed = shown !== "" && shown !== now;
      shown = now;
      if (changed && document.hasFocus() && box.current?.contains(document.activeElement)) claim();
      layout();
    });
    watch.observe(box.current!);
    if (!props.quiet && !keepSide.on) terminal.focus();
    keepSide.on = false;
    return () => {
      box.current?.removeEventListener("paste", pasted, true);
      box.current?.removeEventListener("mouseup", lifted);
      box.current?.removeEventListener("mouseup", pressedHere);
      window.removeEventListener("keydown", held, true);
      window.removeEventListener("keyup", held, true);
      window.removeEventListener("blur", away);
      watch.disconnect();
      typed.dispose();
      binary.dispose();
      resized.dispose();
      scrolled.dispose();
      parsed.dispose();
      switched.dispose();
      selecting.dispose();
      provider.dispose();
      terminal.dispose();
      if (open.get(id) === terminal) open.delete(id);
      term.current = null;
    };
  }, [id]);

  useEffect(() => {
    if (term.current) term.current.options.theme = palette();
  }, [theme.value]);

  useEffect(() => {
    const terminal = term.current;
    const conn = connection();
    if (!terminal) return;
    const own = !props.onExit;
    if (!conn) {
      if (own) setNote(props.watch ? { kind: "info", text: t("连接已断开") } : { kind: "lost", text: t("主机连接已断开，程序仍在运行。按 Enter 重新连接。") });
      return;
    }
    if (!follow.current) setNote(own ? { kind: "connecting", text: t("正在连接主机…") } : null);
    follow.current = false;
    if (!props.watch && !grid.current) mine();
    // 还原屏幕用的几段：一段收齐了才一起画（慢线路上照着一块块画，看到的是从头滚下来）
    let restore: number[] = [];
    let held: Uint8Array[] = [];
    let got = 0;
    const draw = (payload: Uint8Array) => {
      while (payload.length > 0 && restore.length > 0) {
        const want = restore[0] - got;
        const part = payload.subarray(0, want);
        held.push(part);
        got += part.length;
        payload = payload.subarray(part.length);
        if (got < restore[0]) return;
        // 第二段开头带着终端重置：前一段只是先垫上的屏幕
        for (const piece of held) terminal.write(piece);
        restore = restore.slice(1);
        held = [];
        got = 0;
      }
      if (payload.length > 0) terminal.write(payload);
    };
    let first = true;
    let gone = false;
    const stream: Stream = conn.stream(
      "term.attach",
      { term: id, cols: terminal.cols, rows: terminal.rows, ...(props.watch ? { watch: true } : {}) },
      (head, payload) => {
        const result = head.result as { marks?: Mark[]; ssh?: Parameters<NonNullable<typeof props.onSsh>>[0] } | undefined;
        // 发出去的消息（kuaid 记下的，有变就整份再发）
        if (result?.marks) {
          setMarks(result.marks);
          return;
        }
        if (first) {
          first = false;
          alive.current = true;
          terminal.reset();
          restore = ((head.result as Opened | undefined)?.restore ?? []).filter((size) => size > 0);
          setNote(null);
        }
        if (result?.ssh) props.onSsh?.(result.ssh);
        draw(payload);
      },
    );
    stream.done.then(
      ({ head }) => {
        if (gone) return;
        alive.current = false;
        const exit = (head.result ?? {}) as Exit;
        if (props.onExit) {
          props.onExit(exit);
          return;
        }
        const code = exit.exit;
        if (props.watch) setNote({ kind: "info", text: code == null ? t("程序已结束") : tf("退出码 {code}", { code }) });
        else
          setNote({
            kind: "exited",
            text: exit.reason || (code == null || code === 0 ? t("程序已结束。按 Enter 重启。") : tf("退出码 {code}。按 Enter 重启。", { code })),
          });
      },
      (err) => {
        if (gone) return;
        alive.current = false;
        if (!own) return;
        if (!connection()) setNote(props.watch ? { kind: "info", text: t("连接已断开") } : { kind: "lost", text: t("主机连接已断开，程序仍在运行。按 Enter 重新连接。") });
        else setNote(props.watch ? { kind: "info", text: reason(err) } : { kind: "failed", text: tf("{error} 按 Enter 重试。", { error: reason(err) }) });
      },
    );
    return () => {
      gone = true;
      alive.current = false;
      stream.cancel();
    };
  }, [id, round, retry]);

  // 会话的大小和这边画的不一样：别处改了，照它的重新接（刚改成这边的、列表还没跟上的等一等）
  useEffect(() => {
    const terminal = term.current;
    if (!terminal || cols === 0 || rows === 0 || !(props.watch || alive.current)) return;
    const now = grid.current ?? terminal;
    if (now.cols === cols && now.rows === rows) return;
    const last = claimed.current;
    const wait = last.at + CLAIM_WAIT - Date.now();
    if (!grid.current && wait > 0 && last.cols === cols && last.rows === rows) {
      const timer = window.setTimeout(() => setAgain((n) => n + 1), wait);
      return () => window.clearTimeout(timer);
    }
    grid.current = { cols, rows };
    fits.get(terminal)?.();
    follow.current = alive.current;
    setRetry((n) => n + 1);
  }, [id, cols, rows, again]);

  // 浏览器占着的键、全屏收在「⋯」里（顶栏照电脑版，没有这两个按钮）；「发送图片或文件…」传完贴进这里
  useEffect(() => {
    termTools.set(id, {
      press: (key: string) => {
        void connection()
          ?.call("term.keys", { term: id, keys: [key] })
          .catch(() => undefined);
        term.current?.focus();
      },
      fullscreen: () => void fullscreen(box.current!, term.current),
      send: (files: File[]) => void sendRef.current(files),
    });
    return () => void termTools.delete(id);
  }, [id]);

  // 刚取消的那一句过一会儿收起
  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(null), 4000);
    return () => window.clearTimeout(timer);
  }, [flash]);

  // 消息在哪一行按字找（同电脑版 `mark_lines`）：往回翻着、停在刻度上时 0.3 秒找一次，平时 3 秒
  const busy = view.top < view.base || hovered !== null;
  useEffect(() => {
    if (marks.length === 0 || view.alt) return;
    const timer = window.setInterval(() => setBeat((n) => n + 1), busy ? 300 : 3000);
    return () => window.clearInterval(timer);
  }, [marks.length, view.alt, busy]);
  const located = useRef<{ key: string; lines: (number | null)[] }>({ key: "", lines: [] });
  const terminal = term.current;
  let lines: (number | null)[] = [];
  if (terminal && marks.length > 0 && !view.alt) {
    const buffer = terminal.buffer.active;
    const key = `${beat}:${marks.length}:${marks[marks.length - 1]?.at}:${buffer.length}:${terminal.cols}`;
    if (located.current.key !== key) {
      try {
        const rows = readRows(terminal, 0, buffer.length);
        located.current = { key, lines: JSON.parse(term_locate(JSON.stringify(rows), marks.map((mark) => mark.text))) as (number | null)[] };
      } catch {
        located.current = { key, lines: [] };
      }
    }
    lines = located.current.lines;
  }

  // 往回翻着：固定住的输入区（打字画面不动，回车回到底部）
  const fixed = terminal && view.top < view.base && !view.alt ? fixedArea(terminal) : { top: 0, len: 0 };
  useEffect(() => {
    if (term.current) term.current.options.scrollOnUserInput = fixed.len === 0;
  }, [fixed.len]);

  const notice = sending ?? flash ?? (props.asleep ? null : note?.text ?? null);
  return (
    <>
      {props.head(null)}
      <div class="termrow">
        <div class="termcol">
          <div
            class={`termwrap ${props.bare ? "bare" : ""}`}
            ref={wrap}
            onContextMenu={(event) => terminal && rightClick(terminal, box.current, event, { id, ssh: !!props.ssh, web: webRef.current }, !note || note.kind === "info")}
            onDragOver={(event) => {
              if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
            }}
            onDrop={(event) => {
              const files = [...(event.dataTransfer?.files ?? [])];
              if (files.length === 0) return;
              event.preventDefault();
              void sendFiles(files);
            }}
          >
            <div class="term" ref={box} />
            {terminal && lined && <Lined terminal={terminal} box={box.current} wrap={wrap.current} pieces={lined} />}
            {terminal && !view.alt && (
              <Scrolling
                terminal={terminal}
                box={box.current}
                wrap={wrap.current}
                marks={marks}
                lines={lines}
                view={view}
                fixed={fixed}
                unseen={unseen}
                hovered={hovered}
                onHover={setHovered}
                jumped={jumped}
                onJump={(line) => {
                  terminal.scrollToLine(line);
                  setJumped(line);
                  window.setTimeout(() => setJumped((now) => (now === line ? null : now)), FLASH);
                }}
              />
            )}
            {notice && <div class="ended">{notice}</div>}
            {props.children}
          </div>
          {props.asleep && (
            <div class="slb">
              <SleepBanner id={id} />
            </div>
          )}
        </div>
        {props.side}
      </div>
    </>
  );
}

/** 按住 Ctrl 指着的链接画的线：折成几行的，几截一起画。 */
function Lined(props: { terminal: Terminal; box: HTMLElement | null; wrap: HTMLElement | null; pieces: TermLink["pieces"] }) {
  const { terminal, wrap } = props;
  const screen = props.box?.querySelector(".xterm-screen")?.getBoundingClientRect();
  const outer = wrap?.getBoundingClientRect();
  if (!screen || !wrap || !outer) return null;
  const left = screen.left - outer.left - wrap.clientLeft;
  const top = screen.top - outer.top - wrap.clientTop;
  const width = screen.width / terminal.cols;
  const height = screen.height / terminal.rows;
  const shown = props.pieces.map((piece) => ({ ...piece, row: piece.row - terminal.buffer.active.viewportY }));
  return (
    <>
      {shown
        .filter((piece) => piece.row >= 0 && piece.row < terminal.rows)
        .map((piece) => (
          <i
            key={piece.row}
            class="tmk-line"
            style={{ left: `${left + piece.start * width}px`, width: `${(piece.end - piece.start) * width}px`, top: `${top + (piece.row + 1) * height - 2}px` }}
          />
        ))}
    </>
  );
}

/** 固定住的输入区：屏幕上的那几行照原样画在画面最下面（字色、底色、粗细同终端），上边一条线。 */
function Pinned(props: { terminal: Terminal; fixed: { top: number; len: number }; left: number; top: number; width: number; cell: number }) {
  const { terminal } = props;
  const buffer = terminal.buffer.active;
  const base = term_palette(!isLight());
  const width = props.width / terminal.cols;
  const css = getComputedStyle(document.documentElement);
  const fg = css.getPropertyValue("--fg").trim();
  const bg = css.getPropertyValue("--bg").trim();
  const rows = [];
  for (let row = 0; row < props.fixed.len; row++) {
    const line = buffer.getLine(buffer.baseY + props.fixed.top + row);
    const cells = [];
    for (let x = 0; line && x < terminal.cols; x++) {
      const cell = line.getCell(x);
      if (!cell || cell.getWidth() === 0) continue;
      const pick = (palette: boolean, rgb: boolean, value: number, fallback: string) =>
        rgb ? `#${value.toString(16).padStart(6, "0")}` : palette ? color256(value, base) : fallback;
      let ink = pick(cell.isFgPalette(), cell.isFgRGB(), cell.getFgColor(), fg);
      let paper = pick(cell.isBgPalette(), cell.isBgRGB(), cell.getBgColor(), "");
      if (cell.isInverse()) [ink, paper] = [paper || bg, ink];
      const chars = cell.getChars();
      if (!chars.trim() && !paper) continue;
      cells.push(
        <span
          key={x}
          style={{
            left: `${x * width}px`,
            width: `${cell.getWidth() * width}px`,
            color: ink,
            background: paper || undefined,
            fontWeight: cell.isBold() ? 700 : undefined,
            fontStyle: cell.isItalic() ? "italic" : undefined,
            opacity: cell.isDim() ? 0.6 : undefined,
            textDecoration: cell.isUnderline() ? "underline" : undefined,
          }}
        >
          {cell.isInvisible() ? "" : chars}
        </span>,
      );
    }
    rows.push(
      <div key={row} class="tmk-row" style={{ top: `${row * props.cell}px`, height: `${props.cell}px`, lineHeight: `${props.cell}px` }}>
        {cells}
      </div>,
    );
  }
  return (
    <div
      class="tmk-pin"
      style={{
        left: `${props.left}px`,
        top: `${props.top}px`,
        width: `${props.width}px`,
        height: `${props.fixed.len * props.cell}px`,
        fontFamily: terminal.options.fontFamily,
        fontSize: `${terminal.options.fontSize}px`,
      }}
    >
      {rows}
    </div>
  );
}

/** 剪贴板里的图片（Alt+V）：浏览器不让读、没有图片的是空的。 */
async function clipImages(): Promise<File[]> {
  try {
    const items = await navigator.clipboard.read();
    const files: File[] = [];
    for (const item of items) {
      const type = item.types.find((one) => one.startsWith("image/"));
      if (!type) continue;
      const blob = await item.getType(type);
      const stamp = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
      files.push(new File([blob], `image-${stamp}.${type.slice(6).replace("jpeg", "jpg")}`, { type }));
    }
    return files;
  } catch {
    return [];
  }
}

/** 右键（同电脑版）：点在链接上出链接的菜单；程序要了鼠标的交给程序（按着 Shift 照旧）；别处照设置，
 *  默认选着字复制、没选粘贴，或者弹出复制、粘贴的菜单。 */
function rightClick(terminal: Terminal, box: HTMLElement | null, event: MouseEvent, on: { id: string; ssh: boolean; web: string }, alive: boolean): void {
  event.preventDefault();
  if (terminal.modes.mouseTrackingMode !== "none" && !event.shiftKey) return;
  const at = cellAt(terminal, box?.querySelector(".xterm-screen") ?? null, event);
  const hit = at && linksOn(terminal, at.y, on.id, on.web).find((link) => link.pieces.some((piece) => piece.row === at.y && at.x >= piece.start && at.x < piece.end));
  if (hit) {
    void termLink(hit, { session: on.id, ssh: on.ssh }, { x: event.clientX, y: event.clientY });
    return;
  }
  // 设置里选了「显示菜单」：复制、粘贴
  if (termPrefs.value.rightClick === "menu") {
    menu(event, [
      { text: t("复制"), disabled: !terminal.hasSelection(), run: () => void copyOut(terminal) },
      { text: t("粘贴"), disabled: !alive, run: () => void pasteIn(terminal) },
    ]);
    return;
  }
  if (terminal.hasSelection()) {
    void copyOut(terminal);
    return;
  }
  void pasteIn(terminal);
}

/** 复制选着的字（复制完取消选中，焦点回终端）。 */
async function copyOut(terminal: Terminal): Promise<void> {
  await copyText(terminal.getSelection());
  terminal.clearSelection();
  terminal.focus();
}

/** 把剪贴板里的字粘进终端；浏览器不让读的说怎么办。 */
async function pasteIn(terminal: Terminal): Promise<void> {
  const denied = () => say({ text: t("浏览器不允许读取剪贴板，请按 Ctrl+V 粘贴。"), info: true });
  if (!navigator.clipboard?.readText) return denied();
  try {
    const text = await navigator.clipboard.readText();
    if (text) terminal.paste(text);
    terminal.focus();
  } catch {
    denied();
  }
}

/** 盖在终端上的：左边一列消息刻度和停上去的卡片、回到底部的按钮、刚跳到的那一行（同电脑版 scroll.rs）。 */
function Scrolling(props: {
  terminal: Terminal;
  box: HTMLElement | null;
  wrap: HTMLElement | null;
  marks: Mark[];
  lines: (number | null)[];
  view: { top: number; base: number };
  fixed: { top: number; len: number };
  unseen: boolean;
  hovered: number | null;
  onHover: (index: number | null) => void;
  jumped: number | null;
  onJump: (line: number) => void;
}) {
  const { terminal, marks, lines, view } = props;
  const screen = props.box?.querySelector(".xterm-screen")?.getBoundingClientRect();
  const outer = props.wrap?.getBoundingClientRect();
  if (!screen || !outer || screen.height === 0) return null;
  const left = screen.left - outer.left;
  const top = screen.top - outer.top;
  const track = screen.height;
  const cell = track / terminal.rows;
  // 找不到的不画（同电脑版 `shown`）；没找过的当作找得到
  const shown = marks.map((_, index) => index).filter((index) => index >= lines.length || lines[index] != null);
  const layout = ticks(shown.length, track);
  const back = view.top < view.base;
  // 现在看的那一条：往回翻着是画面顶上那一行以上最近的，在底下是最后一条（同电脑版 `current`）
  let current: number | null = null;
  for (let index = lines.length - 1; index >= 0; index--) {
    const line = lines[index];
    if (line != null && (!back || line <= view.top)) {
      current = index;
      break;
    }
  }
  const hovered = props.hovered;
  let card = null;
  if (hovered !== null && marks[hovered]) {
    const at = shown.indexOf(hovered);
    if (at >= layout.first) {
      const line = lines[hovered];
      let reply = "";
      if (line != null) {
        const next = lines.slice(hovered + 1).find((one) => one != null) ?? terminal.buffer.active.length;
        try {
          reply = term_reply(JSON.stringify(readRows(terminal, line, Math.max(line + 1, Math.min(next, line + 40)))), 2).join(" ");
        } catch {
          reply = "";
        }
      }
      card = (
        <div class="tmk-card" style={{ left: `${left + 4}px`, top: `${top + Math.min(Math.max(0, layout.y(at) - 14), Math.max(0, track - 120))}px` }}>
          <div class="tmk-h">{tf("第 {n} 条 · {time}", { n: hovered + 1, time: sentAt(marks[hovered].at) })}</div>
          <div class="tmk-t">{marks[hovered].text}</div>
          {reply && <div class="tmk-r">{reply}</div>}
        </div>
      );
    }
  }
  const pick = (event: MouseEvent) => {
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const at = layout.hit(event.clientY - box.top);
    props.onHover(at === null ? null : shown[at]);
  };
  const flashRow = props.jumped !== null ? props.jumped - view.top : -1;
  return (
    <>
      {marks.length > 0 && (
        <div
          class={`tmk-col ${hovered !== null ? "hot" : ""}`}
          style={{ left: `${left - GUTTER}px`, top: `${top}px`, height: `${track}px` }}
          onMouseMove={pick}
          onMouseLeave={() => props.onHover(null)}
          onMouseDown={(event) => {
            event.preventDefault();
            terminal.focus();
            const line = hovered !== null ? lines[hovered] : null;
            if (line != null) props.onJump(line);
          }}
        >
          {shown.slice(layout.first).map((index, at) => (
            <i
              key={index}
              class={hovered === index ? "on" : current === index ? "now" : ""}
              style={{ top: `${layout.y(at + layout.first) - 1}px` }}
            />
          ))}
        </div>
      )}
      {card}
      {flashRow >= 0 && flashRow < terminal.rows && (
        <div class="tmk-flash" style={{ left: `${left}px`, width: `${screen.width}px`, top: `${top + flashRow * cell}px`, height: `${cell}px` }} />
      )}
      {props.fixed.len > 0 && (
        <Pinned terminal={terminal} fixed={props.fixed} left={left} top={top + (terminal.rows - props.fixed.len) * cell} width={screen.width} cell={cell} />
      )}
      {back && (
        <button
          class="tmk-bottom"
          title={t("回到底部")}
          style={{ left: `${left + (screen.width - BUTTON) / 2}px`, top: `${top + Math.max(0, track - props.fixed.len * cell - BUTTON - BUTTON_GAP)}px` }}
          onMouseDown={(event) => {
            event.preventDefault();
            terminal.scrollToBottom();
            terminal.focus();
          }}
        >
          <Icon name="dn" />
          {props.unseen && <i />}
        </button>
      )}
    </>
  );
}

/** 休眠时刻「12-18 14:05」（同电脑版 `when_text`）。 */
function whenText(at: number): string {
  const when = new Date(at * 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(when.getMonth() + 1)}-${two(when.getDate())} ${two(when.getHours())}:${two(when.getMinutes())}`;
}

/** 画面下面的横幅，在对话输入框的位置（同电脑版 `sleep_banner`）：休眠着（「继续」）、恢复中、没接上（「查看输出」「重试」）。 */
function SleepBanner(props: { id: string }) {
  void generation.value;
  void tick.value;
  const [open, setOpen] = useState(false);
  const slept: Slept = sessionInfo(props.id)?.slept ?? { reason: "idle", at: 0 };
  const first = (text: string) => text.split("\n")[0] ?? "";
  const wake = () => void attempt(() => call("term.wake", { id: props.id }));
  if (slept.waking) {
    const typed = first(slept.typed ?? "");
    const detail = !typed ? "" : slept.enter ? tf("· 就绪后发送：{text}", { text: typed }) : tf("· 就绪后交给程序：{text}", { text: typed });
    return (
      <div class="sbn">
        <i class="spin" />
        <span class="sbt">{t("正在恢复…")}</span>
        <span class="sbd">{detail}</span>
      </div>
    );
  }
  if (slept.failed) {
    return (
      <>
        <div class="sbn">
          <Icon name="triangleAlert" class="warn" />
          <span class="sbt">{t("恢复失败")}</span>
          <span class="sbd">{tf("· {why}", { why: first(slept.failed) })}</span>
          <button class="btn ghost sm" onClick={() => setOpen(!open)}>
            {open ? t("收起") : t("查看输出")}
          </button>
          <button class="btn pri sm" onClick={wake}>
            {t("重试")}
          </button>
        </div>
        {open && <div class="sbw">{slept.failed}</div>}
      </>
    );
  }
  const when = whenText(slept.at);
  const detail =
    slept.reason === "restart"
      ? tf("· {when} 重启时结束", { when })
      : slept.freed != null
        ? tf("· {when} 休眠 · 释放 {size}", { when, size: human_size(slept.freed) })
        : tf("· {when} 休眠", { when });
  return (
    <div class="sbn">
      <Icon name="moon" />
      <span class="sbt">{t("已休眠")}</span>
      <span class="sbd">{slept.at ? detail : ""}</span>
      <button class="btn pri sm" title={t("恢复会话")} onClick={wake}>
        {t("继续")}
      </button>
    </div>
  );
}

/** 存下来的一屏（归档、定时任务跑完的画面）：只看，能往回翻。`bytes` 还没读到是 null。`children` 盖在画面上。 */
export function StillTerm(props: { bytes: Uint8Array | null; cols: number; rows: number; children?: ComponentChildren }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!props.bytes) return;
    const terminal = new Terminal({
      ...options(),
      cols: props.cols,
      rows: props.rows,
      disableStdin: true,
      cursorInactiveStyle: "none",
    });
    terminal.open(box.current!);
    terminal.write(props.bytes);
    return () => terminal.dispose();
  }, [props.bytes, props.cols, props.rows, theme.value]);
  return (
    <div class="termwrap still">
      <div class="term" ref={box} />
      {!props.bytes && (
        <div class="empty in">
          <i class="spin" />
        </div>
      )}
      {props.children}
    </div>
  );
}

/** 全屏：浏览器占着的键（Ctrl+W、Ctrl+T）也进终端（支持键盘锁定的浏览器），长按 Esc 退出。 */
async function fullscreen(box: HTMLElement, terminal: Terminal | null): Promise<void> {
  const wrap = box.parentElement!;
  try {
    await wrap.requestFullscreen();
    const keyboard = (navigator as Navigator & { keyboard?: { lock?: () => Promise<void> } }).keyboard;
    await keyboard?.lock?.();
  } catch {
    // 不让全屏的浏览器：照旧
  }
  terminal?.focus();
}
