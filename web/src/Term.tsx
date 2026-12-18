// 终端会话：kuaid 发来的是原始输出（接上时先发一段还原屏幕的），交给 xterm.js 画；键盘输入原样发回。
import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type ITheme } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { bytes, type Stream } from "./conn";
import { t, tf } from "./i18n";
import { human_size, paste_paths, term_palette } from "./core/fr_web";
import { Icon } from "./icons";
import { call, connection, generation, handshake, sessionInfo, tick } from "./state";
import { attempt, say } from "./ui";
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

/** 终端的颜色（同电脑版 `terminal/colors.rs`）：底色、字色、光标用界面主题的，选区是主色 40%，16 个基本色由核心给。 */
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
    background: pick("--main"),
    foreground: pick("--fg"),
    cursor: pick("--fg"),
    cursorAccent: pick("--main"),
    selectionBackground: light ? "rgba(47,91,216,.4)" : "rgba(59,108,240,.4)",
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
export const termTools = new Map<string, { press: (key: string) => void; fullscreen: () => void }>();

function options() {
  return {
    // 同电脑版的默认：Windows 是 Consolas，别的系统是 DejaVu Sans Mono；13 号，行高 1.25
    fontFamily: 'Consolas, "DejaVu Sans Mono", "Microsoft YaHei UI", monospace',
    fontSize: Number(localStorage.getItem("kuai.term.size")) || 13,
    lineHeight: 1.25,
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
  /** 不画框，铺满（定时任务的运行页，同电脑版 `RunPeek`）；输入时顶上一条主色细线 */
  bare?: boolean;
}) {
  const id = props.id;
  const box = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const [ended, setEnded] = useState<string | null>(null);
  const round = generation.value;
  // 最新的回调（终端只建一次，回调跟着换）
  const typedRef = useRef(props.onTyped);
  typedRef.current = props.onTyped;
  // 休眠着、没在恢复：敲的字不送出（同电脑版 `dormant`）
  const dormant = useRef(false);
  dormant.current = !!props.asleep && !(sessionInfo(id) as { slept?: { waking?: boolean } } | null)?.slept?.waking;

  // 终端本身只建一次；每连上一次重新接（画面由 kuaid 还原）
  useEffect(() => {
    const terminal = new Terminal({ ...options(), cursorBlink: false });
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(box.current!);
    fit.fit();
    term.current = terminal;
    open.set(id, terminal);
    const send = (data: string | Uint8Array) => {
      if (dormant.current) {
        say({ text: t("点击「继续」恢复会话"), info: true });
        return;
      }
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

  // 浏览器占着的键、全屏收在「⋯」里（顶栏照电脑版，没有这两个按钮）
  useEffect(() => {
    termTools.set(id, {
      press: (key: string) => {
        void connection()
          ?.call("term.keys", { term: id, keys: [key] })
          .catch(() => undefined);
        term.current?.focus();
      },
      fullscreen: () => void fullscreen(box.current!, term.current),
    });
    return () => void termTools.delete(id);
  }, [id]);

  return (
    <>
      {props.head(null)}
      <div class="termrow">
        <div class="termcol">
          {props.asleep && <SleepBanner id={id} />}
          <div class={`termwrap ${props.bare ? "bare" : ""}`}>
            <div class="term" ref={box} />
            {ended && !props.asleep && <div class="ended">{ended}</div>}
            {props.children}
          </div>
        </div>
        {props.side}
      </div>
    </>
  );
}

/** 休眠的说明（同电脑版 `TermSlept`）。 */
interface Slept {
  reason: "idle" | "manual" | "restart" | string;
  freed?: number;
  at: number;
  waking?: boolean;
  failed?: string;
  typed?: string;
  enter?: boolean;
}

/** 休眠时刻「12-18 14:05」（同电脑版 `when_text`）。 */
function whenText(at: number): string {
  const when = new Date(at * 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(when.getMonth() + 1)}-${two(when.getDate())} ${two(when.getHours())}:${two(when.getMinutes())}`;
}

/** 终端框上方的横幅（同电脑版 `sleep_banner`）：休眠着（「继续」）、恢复中、没接上（「查看输出」「重试」）。 */
function SleepBanner(props: { id: string }) {
  void generation.value;
  void tick.value;
  const [open, setOpen] = useState(false);
  const slept = (sessionInfo(props.id) as { slept?: Slept } | null)?.slept ?? { reason: "idle", at: 0 };
  const first = (text: string) => text.split("\n")[0] ?? "";
  const wake = () => void attempt(() => call("term.wake", { id: props.id }));
  if (slept.waking) {
    const typed = first(slept.typed ?? "");
    const detail = !typed ? "" : slept.enter ? tf("· 就绪后发送：{text}", { text: typed }) : tf("· 就绪后交给程序：{text}", { text: typed });
    return (
      <div class="sbn">
        <Icon name="loaderCircle" />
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
          <button class="btn bgh bsm" onClick={() => setOpen(!open)}>
            {open ? t("收起") : t("查看输出")}
          </button>
          <button class="btn pri bsm" onClick={wake}>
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
      <button class="btn pri bsm" title={t("恢复会话")} onClick={wake}>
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
