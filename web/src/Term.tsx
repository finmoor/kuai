// 终端会话：kuaid 发来的是原始输出（接上时先发一段还原屏幕的），交给 xterm.js 画；键盘输入原样发回。
import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type ITheme } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { bytes, type Stream } from "./conn";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, connection, generation } from "./state";
import { attempt } from "./ui";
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

function palette(): ITheme {
  const css = getComputedStyle(document.documentElement);
  const pick = (name: string) => css.getPropertyValue(name).trim();
  const light = isLight();
  return {
    background: pick("--term"),
    foreground: pick("--t-fg"),
    cursor: pick("--t-fg"),
    cursorAccent: pick("--term"),
    selectionBackground: light ? "rgba(47,91,216,.22)" : "rgba(138,170,255,.28)",
    // 16 色照桌面端的深浅两套
    black: light ? "#27272a" : "#1c1c1e",
    red: light ? "#dc2626" : "#f87171",
    green: light ? "#16a34a" : "#4ade80",
    yellow: light ? "#b45309" : "#fbbf24",
    blue: light ? "#2563eb" : "#60a5fa",
    magenta: light ? "#9333ea" : "#c084fc",
    cyan: light ? "#0891b2" : "#22d3ee",
    white: light ? "#52525b" : "#d4d4d4",
    brightBlack: light ? "#71717a" : "#8b8b8b",
    brightRed: light ? "#ef4444" : "#fca5a5",
    brightGreen: light ? "#22c55e" : "#86efac",
    brightYellow: light ? "#d97706" : "#fde68a",
    brightBlue: light ? "#3b82f6" : "#93c5fd",
    brightMagenta: light ? "#a855f7" : "#d8b4fe",
    brightCyan: light ? "#06b6d4" : "#67e8f9",
    brightWhite: light ? "#18181b" : "#fafafa",
  };
}

/** 浏览器自己占着、终端里按不出来的键：从菜单发。键名同 `term.keys`。 */
/** 开着的终端（会话 id → 画面）：并排「同时输入」时按各自的模式编 */
const open = new Map<string, Terminal>();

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

const BROWSER_KEYS = ["Ctrl+W", "Ctrl+T", "Ctrl+N", "Ctrl+Tab", "Ctrl+Shift+T", "Ctrl+Shift+N", "F5", "F11", "F12"];

function options() {
  return {
    fontFamily: '"Cascadia Mono", Consolas, "Microsoft YaHei UI", monospace',
    fontSize: Number(localStorage.getItem("kuai.term.size")) || 14,
    lineHeight: 1.2,
    scrollback: 10000,
    allowProposedApi: true,
    theme: palette(),
  };
}

/**
 * 一个开着的终端。`head`：顶栏怎么画，给它终端自己的两个按钮（发送按键、全屏）。
 * `asleep`：休眠了（程序结束了、画面留着），点「继续」恢复。
 * SSH 页的：`watch` 只看（已经结束的会话，看了 kuaid 也接着留），`onSsh` 收连接的样子，`onExit` 收退出码，
 * 结束的样子由外面画；`children` 盖在画面上（连接中、连不上、断开）。
 */
export function TermView(props: {
  id: string;
  asleep?: boolean;
  head: (buttons: ComponentChildren) => ComponentChildren;
  watch?: boolean;
  onSsh?: (brief: { host: string; connected?: boolean; reason?: string }) => void;
  onExit?: (exit: Exit) => void;
  children?: ComponentChildren;
  /** 终端右边的面板（SSH 终端的详情） */
  side?: ComponentChildren;
  /** 在这里敲的（送出去以后；并排「同时输入」用） */
  onTyped?: (data: string | Uint8Array) => void;
  /** 打开时不抢焦点（并排着的另几个） */
  quiet?: boolean;
}) {
  const id = props.id;
  const box = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const [ended, setEnded] = useState<string | null>(null);
  const [keys, setKeys] = useState(false);
  const round = generation.value;
  // 最新的回调（终端只建一次，回调跟着换）
  const typedRef = useRef(props.onTyped);
  typedRef.current = props.onTyped;

  // 终端本身只建一次；每连上一次重新接（画面由 kuaid 还原）
  useEffect(() => {
    const terminal = new Terminal({ ...options(), cursorBlink: true });
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(box.current!);
    fit.fit();
    term.current = terminal;
    open.set(id, terminal);
    const send = (data: string | Uint8Array) => {
      const payload = typeof data === "string" ? bytes(data) : data;
      connection()?.send("term.input", { term: id }, payload);
      typedRef.current?.(data);
    };
    const typed = terminal.onData(send);
    const binary = terminal.onBinary((data) => send(Uint8Array.from(data, (char) => char.charCodeAt(0))));
    const resized = terminal.onResize(({ cols, rows }) => {
      connection()?.send("term.resize", { term: id, cols, rows });
      // 新开的终端照这个大小开
      localStorage.setItem("kuai.term.view", `${cols}x${rows}`);
    });
    const watch = new ResizeObserver(() => fit.fit());
    watch.observe(box.current!);
    if (!props.quiet) terminal.focus();
    return () => {
      watch.disconnect();
      typed.dispose();
      binary.dispose();
      resized.dispose();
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
    if (!terminal || !conn) return;
    setEnded(null);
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
    const stream: Stream = conn.stream(
      "term.attach",
      { term: id, cols: terminal.cols, rows: terminal.rows, ...(props.watch ? { watch: true } : {}) },
      (head, payload) => {
        if (first) {
          first = false;
          terminal.reset();
          restore = ((head.result as Opened | undefined)?.restore ?? []).filter((size) => size > 0);
        }
        const brief = (head.result as { ssh?: Parameters<NonNullable<typeof props.onSsh>>[0] } | undefined)?.ssh;
        if (brief) props.onSsh?.(brief);
        draw(payload);
      },
    );
    stream.done.then(
      ({ head }) => {
        const exit = (head.result ?? {}) as Exit;
        if (props.onExit) {
          props.onExit(exit);
          return;
        }
        setEnded(
          exit.reason ||
            (exit.exit == null ? t("会话已结束") : tf("会话已结束 · 退出码 {code}", { code: exit.exit })),
        );
      },
      () => undefined,
    );
    return () => stream.cancel();
  }, [id, round]);

  const press = (key: string) => {
    setKeys(false);
    void connection()
      ?.call("term.keys", { term: id, keys: [key] })
      .catch(() => undefined);
    term.current?.focus();
  };

  return (
    <>
      {props.head(
        <>
          <button class={`ib ${keys ? "on" : ""}`} title={t("发送按键")} onClick={() => setKeys(!keys)}>
            <Icon name="kbd" />
          </button>
          <button class="ib" title={t("全屏")} onClick={() => void fullscreen(box.current!, term.current)}>
            <Icon name="full" />
          </button>
        </>,
      )}
      <div class="termrow">
      <div class="termwrap">
        <div class="term" ref={box} />
        {keys && (
          <div class="pop keypop">
            <h4>{t("发送按键")}</h4>
            <div class="keys">
              {BROWSER_KEYS.map((key) => (
                <button key={key} onClick={() => press(key)}>
                  {key}
                </button>
              ))}
            </div>
          </div>
        )}
        {ended && !props.asleep && <div class="ended">{ended}</div>}
        {props.children}
        {props.asleep && (
          <div class="ended">
            {t("已休眠")}
            <button class="btn" onClick={() => void attempt(() => call("term.wake", { id }))}>
              {t("继续")}
            </button>
          </div>
        )}
      </div>
      {props.side}
      </div>
    </>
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
