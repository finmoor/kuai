// 到处用的小件：对话框（确认、输入）、出错时的一条提示、点外面就收起的菜单。
import { effect, signal } from "@preact/signals";
import { type ComponentChildren, createContext, render } from "preact";
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { ApiError, Disconnected } from "./conn";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { losable } from "./leave";
import { two, wallAt, wallNow } from "./zone";

// ---------- 提示 ----------

/** 屏幕下方的一条：出错了，或者刚做的事能撤销。 */
export interface Note {
  text: string;
  /** 粗体的一行（「推送失败」） */
  title?: string;
  /** 原话（git 的报错）：放在一个能滚动的小块里，带「复制全部」 */
  detail?: string;
  /** 带的按钮（「撤销」） */
  action?: { label: string; run: () => void };
  /** 几个按钮（「查看输出」「跳过钩子并提交…」） */
  actions?: { label: string; run: () => void }[];
  /** 不是出错：不用警告的颜色 */
  info?: boolean;
  /** 办成了：图标是正文色的勾 */
  done?: boolean;
  /** 不自己消失 */
  sticky?: boolean;
}

export const notice = signal<Note | null>(null);
let noticeTimer: number | undefined;

/** 出一条提示：带原话的不自己消失，带按钮的 10 秒，别的 6 秒。 */
export function say(note: Note): void {
  notice.value = note;
  window.clearTimeout(noticeTimer);
  if (note.sticky || note.detail) return;
  noticeTimer = window.setTimeout(() => (notice.value = null), note.action || note.actions?.length ? 10000 : 6000);
}

export function fail(text: string): void {
  say({ text });
}

/**
 * 复制，成了是真。浏览器只在 https、本机地址下给剪贴板接口，别的地址用老办法；都不行的提示原因。
 */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // 页面不在前台、不允许：试老办法
  }
  if (copyByHand(text)) return true;
  fail(window.isSecureContext ? t("浏览器不允许访问剪贴板") : t("此地址不支持复制，请改用 https 地址"));
  return false;
}

/** 选中一个看不见的输入框再复制。放在对话框里面：焦点出不了对话框。 */
function copyByHand(text: string): boolean {
  const had = document.activeElement as HTMLElement | null;
  const box = document.createElement("textarea");
  box.value = text;
  box.style.cssText = "position:fixed;top:0;opacity:0;pointer-events:none";
  (had?.closest('[role="dialog"]') ?? document.body).append(box);
  box.select();
  let done = false;
  try {
    done = document.execCommand("copy");
  } catch {
    // 没有这个办法
  }
  box.remove();
  had?.focus({ preventScroll: true });
  return done;
}

/** 接口报的错写成一句。 */
export function reason(err: unknown): string {
  if (err instanceof Disconnected) return t("主机未连接");
  // 这台电脑上的文件，浏览器读不到（它自己的话是英文）
  if (err instanceof DOMException && err.name === "NotFoundError") return t("文件已被删除或移走");
  if (err instanceof DOMException && err.name === "NotReadableError") return t("无法读取");
  if (err instanceof ApiError || err instanceof Error) return err.message;
  return String(err);
}

/** 做一件事，出错了提示。返回做成了没有。 */
export async function attempt(work: () => Promise<unknown>): Promise<boolean> {
  try {
    await work();
    return true;
  } catch (err) {
    fail(reason(err));
    return false;
  }
}

export function Notice() {
  const note = notice.value;
  if (!note) return null;
  const close = () => (notice.value = null);
  const buttons = [...(note.action ? [note.action] : []), ...(note.actions ?? [])];
  const plain = !note.detail && buttons.length === 0;
  return (
    <div class={`toast ${note.done ? "done" : note.info ? "info" : ""} ${plain ? "" : "rich"}`} role="alert" onClick={plain ? close : undefined}>
      <Icon name={note.done ? "circleCheck" : note.info ? "info" : "warn"} />
      <div class="tx">
        {note.title && <b>{note.title}</b>}
        {note.text && <span>{note.text}</span>}
        {note.detail && <pre>{note.detail}</pre>}
      </div>
      {buttons.map((button) => (
        <button
          key={button.label}
          class="btn"
          onClick={() => {
            close();
            button.run();
          }}
        >
          {button.label}
        </button>
      ))}
      {note.detail && (
        <button class="btn" onClick={() => void copyText(note.detail ?? "")}>
          {t("复制全部")}
        </button>
      )}
      {!plain && (
        <button class="ib" title={t("关闭")} onClick={close}>
          <Icon name="x" />
        </button>
      )}
    </div>
  );
}

// ---------- 对话框 ----------

/** 确认框里「会怎样」的一行（同电脑版 impact.rs 的 Row）：图标、名称、一句话，下面可以列几个提交。 */
export interface ImpactRow {
  tone: "plain" | "warn" | "bad" | "good";
  icon: string;
  key: string;
  text: string;
  commits?: { id: string; subject: string; pushed?: boolean; note?: string }[];
  /** 没列出来的还有几个 */
  more?: number;
}

interface Confirm {
  kind: "confirm";
  title: string;
  body?: string;
  /** 「会怎样」的几行，垫一层淡底 */
  impact?: ImpactRow[];
  action: string;
  danger?: boolean;
  /** 第三个按钮（在「取消」和 `action` 之间）：点它结果是 "alt" */
  alt?: string;
  /** `alt` 是破坏性的（红色） */
  altDanger?: boolean;
  done: (ok: boolean | "alt") => void;
}

interface Input {
  kind: "input";
  title: string;
  /** 输入框上面的几句说明 */
  body?: string;
  /** 上次填的不对 */
  bad?: string;
  label?: string;
  /** `label` 是程序的原话：等宽显示 */
  raw?: boolean;
  /** 输入框下面的小字 */
  note?: string;
  value: string;
  action: string;
  /** 输的是密码：不显示 */
  secret?: boolean;
  /** 空着时的提示 */
  placeholder?: string;
  /** 输入框下面「路径」一行：放不下省略开头，带复制（同电脑版 `ask_name` 的 `path_row`） */
  path?: string;
  /** 空着不能确定（同电脑版 `ask_name` 的 `allow_empty` 为假） */
  required?: boolean;
  /** 边输入边看能不能用，写在输入框下面；不能用的确定不了 */
  check?: (value: string) => { ok: boolean; note: string };
  /** 对话框宽（像素） */
  width?: number;
  done: (value: string | null) => void;
}

/** 几样里选一样，下面可以带几个勾选。 */
interface Choose {
  kind: "choose";
  title: string;
  body?: string;
  impact?: ImpactRow[];
  options: { label: string; detail?: string }[];
  selected: number;
  checks?: { label: string; on: boolean }[];
  action: string;
  danger?: boolean;
  done: (picked: { index: number; checks: boolean[] } | null) => void;
}

/** 表单里的一栏：一行字、几行字，或者一个勾选。 */
export type Field =
  | { name: string; label?: string; placeholder?: string; value: string; area?: boolean; mono?: boolean }
  | { name: string; check: true; label: string; value: boolean; note?: string; warn?: boolean };

export type Values = Record<string, string | boolean>;

interface Form {
  kind: "form";
  title: string;
  body?: string;
  /** 输入框下面一行小字（同电脑版 Ask 的 hint） */
  note?: string;
  /** 对话框宽（像素） */
  width?: number;
  fields: Field[];
  action: string;
  danger?: boolean;
  /** 填得不对时的说明（写在按钮上面），对的是 null */
  validate?: (values: Values) => string | null;
  done: (values: Values | null) => void;
}

type Asked = Confirm | Input | Choose | Form;

const modal = signal<Asked | null>(null);
/** 已经开着一个时又来的（几台主机同时要密码）：关了一个再开下一个 */
const queued: Asked[] = [];
/** 开过几个：各个的格子从头填，不留上一个的 */
let nth = 0;

/** 打开一个对话框。上一件事的出错提示收掉：带原话的那种高，会盖住对话框的按钮；能撤销的留着。 */
function open(next: Asked): void {
  if (modal.value) return void queued.push(next);
  if (notice.value && !notice.value.action) notice.value = null;
  // 右键菜单（拖放、快捷键打开对话框时可能还开着）一起收掉
  context.value = null;
  nth++;
  modal.value = next;
}

/** 问一句「确定吗」。 */
export function confirm(ask: Omit<Confirm, "kind" | "done" | "alt">): Promise<boolean> {
  return new Promise((done) => open({ kind: "confirm", ...ask, done: (ok) => done(ok === true) }));
}

/** 问一句，三个按钮：取消是 false，`action` 是 true，`alt` 是 "alt"。 */
export function confirmAlt(ask: Omit<Confirm, "kind" | "done"> & { alt: string }): Promise<boolean | "alt"> {
  return new Promise((done) => open({ kind: "confirm", ...ask, done }));
}

/** 让人填一行字；取消是 null。 */
export function input(ask: Omit<Input, "kind" | "done">): Promise<string | null> {
  return new Promise((done) => open({ kind: "input", ...ask, done }));
}

/** 几样里选一样；取消是 null。 */
export function choose(ask: Omit<Choose, "kind" | "done">): Promise<{ index: number; checks: boolean[] } | null> {
  return new Promise((done) => open({ kind: "choose", ...ask, done }));
}

/** 填几栏；取消是 null。文字两头的空白去掉。 */
export function form(ask: Omit<Form, "kind" | "done">): Promise<Values | null> {
  return new Promise((done) => open({ kind: "form", ...ask, done }));
}

// ---------- 分隔条（同电脑版 layout.rs）：拖着调宽高，双击恢复默认 ----------

/** 主区（左栏右边）至少 `min` 宽：详情面板排在会话旁边、归档分两栏。 */
export function useWide(min: number): boolean {
  const main = () => document.querySelector(".col2")?.clientWidth || window.innerWidth;
  const [wide, setWide] = useState(() => main() >= min);
  useEffect(() => {
    const check = () => setWide(main() >= min);
    const watch = new ResizeObserver(check);
    const el = document.querySelector(".col2");
    if (el) watch.observe(el);
    check();
    return () => watch.disconnect();
  }, [min]);
  return wide;
}

/** 量一个元素多宽：返回的 ref 挂到元素上，还没量到是 0。 */
export function useWidth(): [number, (el: HTMLElement | null) => void] {
  const [width, setWidth] = useState(0);
  const watch = useRef<ResizeObserver | null>(null);
  const ref = useCallback((el: HTMLElement | null) => {
    watch.current?.disconnect();
    watch.current = null;
    if (!el) return;
    watch.current = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    watch.current.observe(el);
  }, []);
  useEffect(() => () => watch.current?.disconnect(), []);
  return [width, ref];
}

/** 把 `children` 画到别处的 `host` 里（各块自己的工具排在共用的表头里）；`host` 还没有时先不画，不给就画在原地。 */
export function Into(props: { host?: HTMLElement | null; children: ComponentChildren }) {
  const { host, children } = props;
  useLayoutEffect(() => {
    if (host) render(<>{children}</>, host);
  });
  useLayoutEffect(() => (host ? () => render(null, host) : undefined), [host]);
  return host === undefined ? <>{children}</> : null;
}

/** 记在这个浏览器里的一个尺寸（像素）；没调过是 `def`。 */
export function useSize(key: string, def: number): [number, (px: number) => void, () => void] {
  const [size, setSize] = useState(() => Number(localStorage.getItem(key)) || def);
  const set = (px: number) => {
    setSize(px);
    localStorage.setItem(key, String(Math.round(px)));
  };
  const reset = () => {
    setSize(def);
    localStorage.removeItem(key);
  };
  return [size, set, reset];
}

/**
 * 一条分隔条：`axis` 是横着拖（x）还是竖着拖（y），`invert` 时往左、往上拖是变大（它管的那块在后面）。
 * 拖到比 `min` 还小一截时叫 `onBelowMin`（侧栏拖到头就收起）。
 */
export function Sash(props: {
  axis: "x" | "y";
  value: number;
  min: number;
  max: number;
  invert?: boolean;
  onChange: (px: number) => void;
  onReset: () => void;
  onBelowMin?: () => void;
  /** 拖到多少以下算拖到头（`onBelowMin`），默认比最小值少 80 */
  collapseAt?: number;
}) {
  const start = (event: PointerEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const at = (e: PointerEvent) => (props.axis === "x" ? e.clientX : e.clientY);
    const from = at(event);
    const base = props.value;
    const move = (e: PointerEvent) => {
      const delta = at(e) - from;
      const next = base + (props.invert ? -delta : delta);
      if (props.onBelowMin && next < (props.collapseAt ?? props.min - 80)) {
        stop();
        // 收起：再展开时还是拖之前的宽度（同电脑版）
        props.onChange(base);
        props.onBelowMin();
        return;
      }
      props.onChange(Math.max(props.min, Math.min(props.max, next)));
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      document.body.classList.remove(`sashing-${props.axis}`);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    document.body.classList.add(`sashing-${props.axis}`);
  };
  return <div class={`sash ${props.axis}`} onPointerDown={start} onDblClick={props.onReset} />;
}

/** 「会怎样」那几行（同电脑版 rows_box）。 */
export function ImpactBox(props: { rows: ImpactRow[] }) {
  return (
    <div class="impact">
      {props.rows.map((row, at) => (
        <div key={at} class={`imp-row ${row.tone}`}>
          <Icon name={row.icon} />
          <span class="imp-k">{row.key}</span>
          <div class="imp-txt">
            <div>{row.text}</div>
            {(row.commits ?? []).map((one) => (
              <div key={one.id} class="imp-c">
                <code>{one.id.slice(0, 8)}</code>
                <span>{one.subject}</span>
                {one.pushed && <i>{t("已推送")}</i>}
                {one.note && <em>{one.note}</em>}
              </div>
            ))}
            {(row.more ?? 0) > 0 && <div class="imp-more">{tf("还有 {more} 个…", { more: row.more! })}</div>}
          </div>
        </div>
      ))}
    </div>
  );
}

/** 开着的对话框，后开的在后面：Esc 只关最上面那个。 */
const dialogs: object[] = [];

const FOCUSABLE = 'a[href], button, input, select, textarea, [contenteditable="true"], [tabindex="0"]';

/** 对话框的焦点：打开时放进来（里面自己放了的照它的），Tab 不出去，关掉还给原来的地方。`box` 要有 `tabIndex={-1}`。 */
export function useTrap(box: { current: HTMLElement | null }): void {
  useEffect(() => {
    const el = box.current!;
    const had = document.activeElement as HTMLElement | null;
    if (!el.contains(had)) el.focus({ preventScroll: true });
    const key = (event: KeyboardEvent) => {
      const at = document.activeElement;
      if (event.key !== "Tab" || event.defaultPrevented || !el.contains(at)) return;
      const all = [...el.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((one) => one.tabIndex >= 0 && !one.matches(":disabled") && one.getClientRects().length > 0);
      const [first, last] = [all[0], all[all.length - 1]];
      const edge = event.shiftKey ? at === first || at === el : at === last || !first;
      if (!edge) return;
      event.preventDefault();
      (event.shiftKey ? last : first)?.focus();
    };
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("keydown", key);
      const at = document.activeElement;
      if (had?.isConnected && had !== document.body && (!at || at === document.body || el.contains(at))) had.focus({ preventScroll: true });
    };
  }, []);
}

/** 填着的几样 `now` 和打开时不一样了。 */
export function useChanged(now: unknown): boolean {
  const text = JSON.stringify(now);
  const [first] = useState(text);
  return text !== first;
}

/** 关掉所在的对话框：改过的先问。 */
const Quit = createContext<() => void>(() => undefined);

/** 对话框里的「取消」。 */
export function Cancel(props: { disabled?: boolean }) {
  return (
    <button type="button" class="btn" disabled={props.disabled} onClick={useContext(Quit)}>
      {t("取消")}
    </button>
  );
}

export function Dialog(props: {
  title: string;
  onClose: () => void;
  children: ComponentChildren;
  wide?: boolean;
  /** 宽（像素），窗口窄时收；不给按 `wide` 或默认 */
  width?: number;
  /** false：不显示右上角的关闭、Esc 和点外面都不关（进行中的克隆这类） */
  closable?: boolean;
  /** 不画标题和关闭按钮（命令面板） */
  bare?: boolean;
  /** 填过东西（[`useChanged`]）：点外面不关，Esc、×、「取消」先问要不要放弃（同电脑版 leave.rs） */
  changed?: boolean;
  /** 点外面不关：要去别的窗口做完再回来的（登录） */
  pinned?: boolean;
  class?: string;
}) {
  // Esc、点外面用最新的关闭条件（不是打开时的）
  const latest = useRef(props);
  latest.current = props;
  const quit = useCallback(() => {
    const now = latest.current;
    if (now.closable === false) return;
    if (!now.changed) return now.onClose();
    const ask = { title: t("放弃修改？"), body: t("关闭将丢失未保存的修改。"), action: t("放弃修改"), danger: true };
    void confirm(ask).then((ok) => ok && latest.current.onClose());
  }, []);
  useEffect(() => losable("forms", () => (latest.current.changed ? 1 : 0)), []);
  const box = useRef<HTMLDivElement>(null);
  useTrap(box);
  useEffect(() => {
    const me = {};
    dialogs.push(me);
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || dialogs[dialogs.length - 1] !== me || latest.current.closable === false) return;
      event.stopPropagation();
      quit();
    };
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("keydown", key);
      dialogs.splice(dialogs.indexOf(me), 1);
    };
  }, []);
  const closable = props.closable !== false;
  return (
    <div class="dim" onMouseDown={(event) => closable && !props.changed && !props.pinned && event.target === event.currentTarget && props.onClose()}>
      <div
        class={`dlg ${props.wide ? "wide" : ""} ${props.class ?? ""}`}
        style={props.width ? { width: `${props.width}px` } : undefined}
        ref={box}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={props.title}
      >
        {!props.bare && (
          <h3>
            {props.title}
            {closable && (
              <button class="ib" title={t("关闭")} onClick={quit}>
                <Icon name="x" />
              </button>
            )}
          </h3>
        )}
        <Quit.Provider value={quit}>{props.children}</Quit.Provider>
      </div>
    </div>
  );
}

export function Modal() {
  const now = modal.value;
  return now && <ModalBox key={nth} now={now} />;
}

function ModalBox(props: { now: Asked }) {
  const { now } = props;
  const [text, setText] = useState(now.kind === "input" ? now.value : "");
  const [picked, setPicked] = useState(now.kind === "choose" ? now.selected : 0);
  const [checks, setChecks] = useState(now.kind === "choose" ? (now.checks ?? []).map((check) => check.on) : []);
  const [values, setValues] = useState<Values>(now.kind === "form" ? Object.fromEntries(now.fields.map((field) => [field.name, field.value])) : {});
  /** 关掉这一个，再开排着的 */
  const shut = () => {
    modal.value = null;
    const next = queued.shift();
    if (next) open(next);
  };
  const close = () => {
    shut();
    if (now.kind === "confirm") now.done(false);
    else now.done(null);
  };
  const trimmed = (): Values =>
    Object.fromEntries(Object.entries(values).map(([name, value]) => [name, typeof value === "string" ? value.trim() : value]));
  const problem = now.kind === "form" ? (now.validate?.(trimmed()) ?? null) : null;
  const checked = now.kind === "input" ? now.check?.(text) : undefined;
  const ok = () => {
    if (problem || checked?.ok === false) return;
    if (now.kind === "input" && now.required && !text.trim()) return;
    shut();
    if (now.kind === "confirm") now.done(true);
    else if (now.kind === "input") now.done(now.secret ? text : text.trim());
    else if (now.kind === "choose") now.done({ index: picked, checks });
    else now.done(trimmed());
  };
  const danger = now.kind !== "input" && now.danger;
  // 破坏性的操作按回车不执行，要明确点那个按钮
  const enter = (event: KeyboardEvent) => event.key === "Enter" && !event.isComposing && !danger && ok();
  return (
    <Dialog title={now.title} onClose={close} width={now.kind === "input" || now.kind === "form" ? now.width : undefined}>
      {now.body && <p class="dbody">{now.body}</p>}
      {(now.kind === "confirm" || now.kind === "choose") && now.impact && now.impact.length > 0 && <ImpactBox rows={now.impact} />}
      {now.kind === "input" && now.bad && <p class="dbad">{now.bad}</p>}
      {now.kind === "input" && (
        <label class="dfield">
          {now.label && <span class={now.raw ? "mono" : undefined}>{now.label}</span>}
          <input
            class="field"
            // 类型定义按 type 分了几种，写成变量就对不上：都当文本框的属性
            type={(now.secret ? "password" : "text") as "text"}
            autocomplete="off"
            placeholder={now.placeholder}
            value={text}
            ref={autofocus}
            onInput={(event) => setText(event.currentTarget.value)}
            onKeyDown={enter}
          />
          {now.note && <small>{now.note}</small>}
          {checked && <small class={checked.ok ? undefined : "bad"}>{checked.note}</small>}
        </label>
      )}
      {now.kind === "input" && now.path && (
        <div class="dpath">
          <span>{t("路径")}</span>
          <span class="dpath-p" title={now.path}>
            <bdi>{now.path}</bdi>
          </span>
          <button class="ib" title={t("复制路径")} onClick={() => void copyText(now.path ?? "")}>
            <Icon name="copy" />
          </button>
        </div>
      )}
      {now.kind === "choose" && (
        <div class="dopts">
          {now.options.map((option, index) => (
            <button key={index} class={`dopt ${index === picked ? "on" : ""}`} onClick={() => setPicked(index)}>
              <i class="radio" />
              <span>
                <b>{option.label}</b>
                {option.detail && <small>{option.detail}</small>}
              </span>
            </button>
          ))}
          {(now.checks ?? []).map((check, index) => (
            <Check
              key={check.label}
              label={check.label}
              on={checks[index] ?? check.on}
              onChange={(on) => setChecks((all) => all.map((old, at) => (at === index ? on : old)))}
            />
          ))}
        </div>
      )}
      {now.kind === "form" && (
        <div class="dform">
          {now.fields.map((field, index) =>
            "check" in field ? (
              <Check
                key={field.name}
                label={field.label}
                note={field.note}
                warn={field.warn}
                on={values[field.name] === true}
                onChange={(on) => setValues((old) => ({ ...old, [field.name]: on }))}
              />
            ) : (
              <label key={field.name} class="dfield">
                {field.label && <span>{field.label}</span>}
                {field.area ? (
                  <textarea
                    class="field area"
                    placeholder={field.placeholder}
                    value={String(values[field.name] ?? "")}
                    onInput={(event) => { const value = event.currentTarget.value; setValues((old) => ({ ...old, [field.name]: value })); }}
                  />
                ) : (
                  <input
                    class={`field ${field.mono ? "mono" : ""}`}
                    type="text"
                    autocomplete="off"
                    spellcheck={false}
                    placeholder={field.placeholder}
                    value={String(values[field.name] ?? "")}
                    ref={index === 0 ? autofocus : undefined}
                    onInput={(event) => { const value = event.currentTarget.value; setValues((old) => ({ ...old, [field.name]: value })); }}
                    onKeyDown={enter}
                  />
                )}
              </label>
            ),
          )}
          {problem && <p class="dbad">{problem}</p>}
          {now.note && <p class="dnote2">{now.note}</p>}
        </div>
      )}
      <div class="dbtns">
        <button class="btn" onClick={close}>
          {t("取消")}
        </button>
        {now.kind === "confirm" && now.alt && (
          <button
            class={`btn ${now.altDanger ? "dgr" : ""}`}
            onClick={() => {
              shut();
              now.done("alt");
            }}
          >
            {now.alt}
          </button>
        )}
        <button
          class={`btn ${danger ? "dgr" : "pri"}`}
          disabled={problem !== null || checked?.ok === false}
          // 没有输入框的：回车就是主按钮
          ref={!danger && (now.kind === "confirm" || now.kind === "choose") ? focusOnce : undefined}
          onClick={ok}
        >
          {now.action}
        </button>
      </div>
    </Dialog>
  );
}

/** 一个勾选；`note` 是下面的一行小字（`warn` 要留神的）。 */
export function Check(props: { label: string; note?: string; warn?: boolean; on: boolean; onChange: (on: boolean) => void }) {
  return (
    <button type="button" class="dcheck" role="checkbox" aria-checked={props.on} onClick={() => props.onChange(!props.on)}>
      <i class={`cx ${props.on ? "on" : ""}`}>{props.on && <Icon name="check" />}</i>
      {props.note ? (
        <span>
          {props.label}
          <small class={props.warn ? "warn" : ""}>{props.note}</small>
        </span>
      ) : (
        props.label
      )}
    </button>
  );
}

/** 一出现就把光标放进去（搜索框、对话框里的输入框）。 */
export function autofocus(el: HTMLElement | null): void {
  if (el) requestAnimationFrame(() => el.focus());
}

/** 同上，马上放：刚打开就按回车也算数。 */
function focusOnce(el: HTMLElement | null): void {
  if (el) queueMicrotask(() => el.focus({ preventScroll: true }));
}

// ---------- 菜单 ----------

/** 点按钮弹出的一块；点外面、按 Esc 收起。`align`：贴按钮的哪一边（`center` 居中，只有 `float` 的能用）；`up`：往上弹。要从外面打开的给 `open`、`onOpen`。
 *  `float`：贴着按钮浮在最上层，不被滚动区裁掉；`up` 那边放不下就换另一边，内容变高了重新放，不盖住按钮。 */
export function Popup(props: {
  button: (open: boolean, toggle: () => void) => ComponentChildren;
  children: (close: () => void) => ComponentChildren;
  align?: "left" | "right" | "center";
  up?: boolean;
  float?: boolean;
  class?: string;
  /** 点在它里面（CSS 选择器）不关 */
  keep?: string;
  open?: boolean;
  onOpen?: (open: boolean) => void;
}) {
  const [own, setOwn] = useState(false);
  const open = props.open ?? own;
  const setOpen = props.onOpen ?? setOwn;
  const box = useRef<HTMLSpanElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const side = props.align ?? "right";
  // 伸出窗口左右边的往里挪
  useLayoutEffect(() => {
    const el = panel.current;
    if (!el) return;
    if (props.float) {
      const lay = () => {
        const at = box.current!.getBoundingClientRect();
        const { style } = el;
        style.maxHeight = style.overflowY = "";
        const [wide, high] = [el.offsetWidth, el.offsetHeight];
        const [over, under] = [at.top - 12, window.innerHeight - at.bottom - 12];
        const up = props.up ? high <= over || over >= under : high > under && over > under;
        const left = side === "left" ? at.left : side === "right" ? at.right - wide : at.left + (at.width - wide) / 2;
        style.left = `${Math.max(8, Math.min(left, window.innerWidth - wide - 8))}px`;
        style.right = "auto";
        style.top = up ? "auto" : `${at.bottom + 4}px`;
        style.bottom = up ? `${window.innerHeight - at.top + 4}px` : "auto";
        const room = Math.max(120, up ? over : under);
        if (high > room) {
          style.maxHeight = `${room}px`;
          style.overflowY = "auto";
        }
      };
      lay();
      const watch = new ResizeObserver(lay);
      watch.observe(el);
      // 里面自己滚的不算
      const slid = (event: Event) => !el.contains(event.target as Node) && lay();
      window.addEventListener("resize", lay);
      window.addEventListener("scroll", slid, true);
      return () => {
        watch.disconnect();
        window.removeEventListener("resize", lay);
        window.removeEventListener("scroll", slid, true);
      };
    }
    // 居中只用在 `float` 上
    const edge = side === "left" ? "left" : "right";
    const fit = () => {
      el.style[edge] = "";
      const { left, right } = el.getBoundingClientRect();
      const move = Math.max(Math.min(0, window.innerWidth - 8 - right), 8 - left);
      if (move < 0 || left < 8) el.style[edge] = `${edge === "left" ? move : -move}px`;
    };
    fit();
    const watch = new ResizeObserver(fit);
    watch.observe(el);
    return () => watch.disconnect();
  }, [open, side]);
  useEffect(() => {
    if (!open) return;
    const down = (event: MouseEvent) => {
      const at = event.target as Element;
      // 弹层里打开的菜单挂在页面根上，也算里面
      if (!box.current?.contains(at) && !at.closest?.(".rmenu") && !(props.keep && at.closest?.(props.keep))) setOpen(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || context.value) return;
      // 里面还开着一层（选单、列表）：先关它
      const inner = (event.target as Element).closest?.('[aria-expanded="true"]');
      if (inner && panel.current?.contains(inner)) return;
      // 这一下只关弹层：不关它所在的对话框，不回上一页
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    };
    window.addEventListener("mousedown", down, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("mousedown", down, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [open]);
  return (
    <span class="popbox" ref={box}>
      {props.button(open, () => setOpen(!open))}
      {open && (
        <div class={`pop ${props.float ? "float" : `${side} ${props.up ? "up" : ""}`} ${props.class ?? ""}`} ref={panel}>
          {props.children(() => setOpen(false))}
        </div>
      )}
    </span>
  );
}

/** 菜单里的一项。 */
export function Item(props: {
  icon?: string;
  text: string;
  note?: string;
  on?: boolean;
  danger?: boolean;
  /** 淡着（停用的主机这类） */
  dim?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button class={`mi ${props.danger ? "dgr" : ""} ${props.dim ? "faint" : ""}`} disabled={props.disabled} onClick={props.onClick}>
      {props.icon && <Icon name={props.icon} />}
      <span class="mt">{props.text}</span>
      {props.note && <span class="r">{props.note}</span>}
      {props.on && <Icon name="check" class="tick" />}
    </button>
  );
}

/** 右键菜单（触屏上是长按，或行尾的「⋯」）里的一项。 */
export type MenuEntry =
  | { sep: true }
  | {
      text: string;
      icon?: string;
      danger?: boolean;
      /** 缩进一级（上一项的几种做法） */
      sub?: boolean;
      /** 打着勾 */
      on?: boolean;
      /** 只是一行说明，点不了；`tail` 画在右边 */
      head?: boolean;
      /** 淡着，还能点（停用的、没开着的主机） */
      dim?: boolean;
      /** 一段小字说明（转交菜单最下面那行），点不了 */
      note?: boolean;
      /** 灰着，点不了 */
      disabled?: boolean;
      /** 行尾一段弱化的字（个数） */
      trail?: string;
      /** 名称下面一行小字（连接路径的上次结果，主机的系统） */
      desc?: ComponentChildren;
      /** 用这种字体写（选字体的） */
      font?: string;
      /** 名称后面带个勾（主机菜单里当前这台，行尾留给占用） */
      mark?: boolean;
      /** 子菜单：悬停或点这一项时在旁边弹出（窄屏上就地展开） */
      children?: MenuEntry[];
      /** 图标的位置画这个（色块、状态点这些），代替 `icon` */
      lead?: ComponentChildren;
      /** 行尾（勾前面）再画的（状态点、图钉） */
      tail?: ComponentChildren;
      /** 子菜单的宽高（同 `MenuSize`） */
      size?: MenuSize;
      run?: () => void;
    };

/** 菜单的最小宽、最大高（像素，同电脑版 `min_w`、`max_h`）；`end` 是贴着按钮右边弹出。 */
export interface MenuSize {
  min?: number;
  max?: number;
  end?: boolean;
}

const context = signal<{ x: number; y: number; items: MenuEntry[]; size?: MenuSize; from?: HTMLElement } | null>(null);

/** 菜单从哪个按钮弹出来的：开着时那个按钮画成打开的样子（同电脑版）。 */
let opener: HTMLElement | null = null;
effect(() => {
  const from = context.value?.from ?? null;
  if (from === opener) return;
  opener?.removeAttribute("data-open");
  from?.setAttribute("data-open", "");
  opener = from;
});

/** 右键菜单里的线条图标不画；带程序、预设标志的那一组（新建终端、转交）照旧，字才对得齐。 */
function unmarked(items: MenuEntry[]): MenuEntry[] {
  const marks = items.some((item) => !("sep" in item) && item.lead);
  return items.map((item) => ("sep" in item ? item : { ...item, icon: marks ? item.icon : undefined, children: item.children && unmarked(item.children) }));
}

/** 几处拼起来的菜单：头尾的、挨着的分隔线不要。 */
function spaced(items: MenuEntry[]): MenuEntry[] {
  const line = (item?: MenuEntry) => !item || "sep" in item;
  const kept = items.filter((item, at) => !line(item) || !line(items[at - 1]));
  if (line(kept.at(-1))) kept.pop();
  return kept.map((item) => ("sep" in item || !item.children ? item : { ...item, children: spaced(item.children) }));
}

/** 在鼠标的位置（右键菜单），或一个按钮下面弹出菜单。 */
export function menu(at: MouseEvent | HTMLElement, items: MenuEntry[], size?: MenuSize): void {
  if (items.length === 0) return;
  if (at instanceof HTMLElement) {
    const box = at.getBoundingClientRect();
    context.value = { x: size?.end ? box.right : box.left, y: box.bottom + 4, items: spaced(items), size, from: at };
    return;
  }
  at.preventDefault();
  menuAt(at.clientX, at.clientY, items);
}

/** 关掉开着的菜单（菜单里不是菜单项的按钮用）。 */
export function closeMenu(): void {
  context.value = null;
}

/** 在页面的这一点弹出右键菜单。 */
export function menuAt(x: number, y: number, items: MenuEntry[]): void {
  if (items.length > 0) context.value = { x, y, items: spaced(unmarked(items)) };
}

/** 主要用手指点的。 */
export function touch(): boolean {
  return window.matchMedia("(pointer: coarse)").matches;
}

/** 窄屏、触屏：子菜单不往旁边弹，就地展开成缩进的几行。 */
export function inlineSubmenus(): boolean {
  return window.innerWidth < 640 || touch();
}

/** 子菜单就地展开：带子菜单的一项变成一行说明，下面跟着缩进的几项。 */
function flatten(items: MenuEntry[]): MenuEntry[] {
  return items.flatMap((item) =>
    "sep" in item || !item.children
      ? [item]
      : [{ text: item.text, head: true } as MenuEntry, ...flatten(item.children).map((child) => ("sep" in child || child.head ? child : { ...child, sub: true }))],
  );
}

/** 菜单里的几行。`hover` 是鼠标移到第几项上（带子菜单的弹出它）。 */
function MenuRows(props: { items: MenuEntry[]; close: () => void; hover: (index: number, row: HTMLElement) => void; open?: number }) {
  // 没有一项带图标的：不留图标的位置
  const icons = props.items.some((item) => !("sep" in item) && (item.icon || item.lead));
  return (
    <>
      {props.items.map((item, index) =>
        "sep" in item ? (
          <div key={index} class="psep" />
        ) : item.head ? (
          <h4 key={index} class={item.tail ? "tool" : ""}>
            {item.tail ? <span>{item.text}</span> : item.text}
            {item.tail}
          </h4>
        ) : item.note ? (
          <div key={index} class="menunote">
            {item.text}
          </div>
        ) : (
          <button
            key={index}
            class={`mi ${item.danger ? "dgr" : ""} ${item.dim ? "faint" : ""} ${item.sub ? "sub" : ""} ${item.desc ? "two" : ""} ${item.children ? "hasub" : ""} ${props.open === index ? "open" : ""}`}
            disabled={item.disabled}
            onMouseEnter={(event) => {
              // 悬停也算选中：接着按方向键从这一项走（同电脑版）
              event.currentTarget.focus({ preventScroll: true });
              props.hover(index, event.currentTarget);
            }}
            onClick={(event) => {
              if (item.children) return props.hover(index, event.currentTarget);
              props.close();
              item.run?.();
            }}
          >
            {item.lead ?? (item.icon ? <Icon name={item.icon} /> : icons && <span class="noic" />)}
            {item.desc ? (
              <span class="mt">
                <span>
                  {item.text}
                  {item.mark && <Icon name="check" />}
                </span>
                <small>{item.desc}</small>
              </span>
            ) : (
              <span class="mt" style={item.font ? { fontFamily: `"${item.font}"` } : undefined}>
                {item.text}
              </span>
            )}
            {item.tail}
            {item.trail && (
              <span class="trail">
                {item.trail}
              </span>
            )}
            {item.on && <Icon name="check" class="tick" />}
            {item.children && <Icon name="right" class="more" />}
          </button>
        ),
      )}
    </>
  );
}

/** 放不下的往回挪：贴着 `x`、`y` 放，`flip` 是右边放不下时改放到哪（子菜单翻到左边）。 */
function fit(el: HTMLElement, x: number, y: number, flip?: number): { left: number; top: number } {
  const size = el.getBoundingClientRect();
  const left = x + size.width > window.innerWidth - 8 && flip !== undefined ? flip - size.width : x;
  return {
    left: Math.max(8, Math.min(left, window.innerWidth - size.width - 8)),
    top: Math.max(8, Math.min(y, window.innerHeight - size.height - 8)),
  };
}

/** 菜单的大小限制（最窄、最高）。 */
function sized(size?: MenuSize) {
  return {
    ...(size?.min ? { minWidth: `${size.min}px` } : {}),
    ...(size?.max ? { maxHeight: `min(${size.max}px, calc(100vh - 16px))`, overflowY: "auto" as const } : {}),
  };
}

/** 一层菜单和它弹出的下一层（同电脑版：子菜单里还能再有子菜单）。`at` 是这层贴在哪：
 *  顶层贴着点的位置，子菜单贴着打开它的那一行。 */
function MenuLevel(props: {
  items: MenuEntry[];
  close: () => void;
  size?: MenuSize;
  at: { x: number; y: number; end?: boolean } | DOMRect;
  /** 键盘打开的子菜单：选中第一项 */
  focusFirst?: boolean;
}) {
  const box = useRef<HTMLDivElement>(null);
  // 键盘打开子菜单时，子菜单画好后选中它的第一项
  const [keyed, setKeyed] = useState(false);
  const byKey = useRef(false);
  const [place, setPlace] = useState<{ left: number; top: number } | null>(null);
  // 弹出的子菜单：第几项的，贴着那一行
  const [sub, setSub] = useState<{ index: number; row: DOMRect } | null>(null);
  const at = props.at;
  const start = at instanceof DOMRect ? { x: at.right - 2, y: at.top - 7 } : at;
  // 画出来以后量一下，放不下的往回挪
  useEffect(() => {
    setPlace(null);
    setSub(null);
    const el = box.current;
    if (!el) return;
    if (at instanceof DOMRect) setPlace(fit(el, at.right - 2, at.top - 7, at.left + 2));
    else setPlace(fit(el, at.end ? at.x - el.getBoundingClientRect().width : at.x, at.y));
  }, [at, props.items]);
  // 摆好、看得见了才能选中（藏着的拿不到焦点）
  useEffect(() => {
    if (place && props.focusFirst && box.current) rowsOf(box.current)[0]?.focus({ preventScroll: true });
  }, [place !== null]);
  // 方向键（同电脑版 popup_menu）：上下换项，右进子菜单，左回上一层；回车、空格点选中的那项
  const onKey = (event: KeyboardEvent) => {
    const el = box.current;
    if (!el) return;
    const mine = el.contains(event.target as Node);
    if (!mine) {
      // 从子菜单冒上来的「←」：收起子菜单，回到打开它的那一项
      if (event.key === "ArrowLeft" && sub) {
        event.preventDefault();
        event.stopPropagation();
        const index = sub.index;
        setSub(null);
        (el.querySelectorAll<HTMLElement>(":scope > .mi")[props.items.slice(0, index).filter((item) => !("sep" in item) && !item.head && !item.note).length])?.focus({ preventScroll: true });
      }
      return;
    }
    const rows = rowsOf(el);
    const now = rows.indexOf(document.activeElement as HTMLButtonElement);
    const step = (delta: number) => {
      event.preventDefault();
      event.stopPropagation();
      if (rows.length === 0) return;
      const next = now < 0 ? (delta > 0 ? 0 : rows.length - 1) : (now + delta + rows.length) % rows.length;
      rows[next].focus({ preventScroll: true });
      rows[next].scrollIntoView({ block: "nearest" });
    };
    if (event.key === "ArrowDown") step(1);
    else if (event.key === "ArrowUp") step(-1);
    else if (event.key === "ArrowRight") {
      const row = rows[now];
      if (!row?.classList.contains("hasub")) return;
      event.preventDefault();
      event.stopPropagation();
      byKey.current = true;
      row.click();
      byKey.current = false;
    }
  };
  const icons = props.items.some((item) => !("sep" in item) && (item.icon || item.lead));
  const opened = sub ? props.items[sub.index] : undefined;
  const children = opened && !("sep" in opened) ? opened.children : undefined;
  return (
    <div class="mlv" onKeyDown={onKey}>
      <div
        class={`pop rmenu ${icons ? "" : "flat"}`}
        ref={box}
        style={{ left: `${place?.left ?? start.x}px`, top: `${place?.top ?? start.y}px`, visibility: place ? "visible" : "hidden", ...sized(props.size) }}
      >
        <MenuRows
          items={props.items}
          close={props.close}
          open={children ? sub?.index : undefined}
          hover={(index, row) => {
            const item = props.items[index];
            if (sub?.index === index) return;
            setKeyed(byKey.current);
            setSub(!("sep" in item) && item.children ? { index, row: row.getBoundingClientRect() } : null);
          }}
        />
      </div>
      {children && sub && (
        <MenuLevel items={children} close={props.close} size={opened && !("sep" in opened) ? opened.size : undefined} at={sub.row} focusFirst={keyed} />
      )}
    </div>
  );
}

/** 一层菜单里能选的几项。 */
function rowsOf(el: HTMLElement): HTMLButtonElement[] {
  return [...el.querySelectorAll<HTMLButtonElement>(":scope > .mi")].filter((row) => !row.disabled);
}

export function ContextMenu() {
  const now = context.value;
  const wrap = useRef<HTMLDivElement>(null);
  const close = () => (context.value = null);
  useEffect(() => {
    if (!now) return;
    const down = (event: Event) => {
      if (!wrap.current?.contains(event.target as Node)) close();
    };
    const key = (event: KeyboardEvent) => {
      // Esc 只收菜单，不再往下传（开着的对话框不跟着关）
      if (event.key === "Escape") {
        event.stopPropagation();
        return close();
      }
      // 焦点还在页面上时按上下：选中菜单的第一项、最后一项（别让页面也跟着动）
      if ((event.key === "ArrowDown" || event.key === "ArrowUp") && !wrap.current?.contains(document.activeElement)) {
        const top = wrap.current?.querySelector<HTMLElement>(".pop.rmenu");
        const rows = top ? rowsOf(top) : [];
        if (rows.length === 0) return;
        event.preventDefault();
        event.stopPropagation();
        rows[event.key === "ArrowDown" ? 0 : rows.length - 1].focus({ preventScroll: true });
      }
    };
    window.addEventListener("mousedown", down, true);
    window.addEventListener("keydown", key, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", down, true);
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  }, [now]);
  // 同一次弹出只算一回（每画一次都新算，子菜单会一直被收起）
  const level = useMemo(
    () => now && { items: inlineSubmenus() ? flatten(now.items) : now.items, at: { x: now.x, y: now.y, end: now.size?.end } },
    [now],
  );
  if (!now || !level) return null;
  return (
    <div ref={wrap} onContextMenu={(event) => event.preventDefault()}>
      <MenuLevel items={level.items} close={close} size={now.size} at={level.at} />
    </div>
  );
}

/** 开关。 */
export function Switch(props: { on: boolean; onChange: (on: boolean) => void; label?: string; disabled?: boolean; small?: boolean }) {
  return (
    <button
      type="button"
      class={`sw ${props.on ? "on" : ""} ${props.small ? "small" : ""}`}
      role="switch"
      aria-checked={props.on}
      aria-label={props.label}
      disabled={props.disabled}
      onClick={() => props.onChange(!props.on)}
    />
  );
}

/** 哪天几点，按我的时区写。`secs` 是 1970 年以来的秒数。 */
export function clock(secs: number): string {
  const at = wallAt(secs * 1000);
  return at.days === wallNow().days ? at.hm : `${two(at.month)}-${two(at.day)} ${at.hm}`;
}

/** 点了外面、按了 Esc 就关上。`inside`：点在这些里面不算。 */
export function useDismiss(open: boolean, inside: string, close: () => void): void {
  useEffect(() => {
    if (!open) return;
    const down = (event: MouseEvent) => {
      if (!(event.target as HTMLElement).closest(inside)) close();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // 这一下只收起它：不关对话框，不回上一页
      event.stopPropagation();
      close();
    };
    document.addEventListener("mousedown", down, true);
    document.addEventListener("keydown", key, true);
    return () => {
      document.removeEventListener("mousedown", down, true);
      document.removeEventListener("keydown", key, true);
    };
  }, [open, inside]);
}
