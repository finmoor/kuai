// 到处用的小件：对话框（确认、输入）、出错时的一条提示、点外面就收起的菜单。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { ApiError, Disconnected } from "./conn";
import { Icon } from "./icons";
import { t } from "./i18n";

// ---------- 出错的提示 ----------

/** 屏幕下方的一条：只在出错时出现，几秒后自己消失。 */
export const notice = signal<string | null>(null);
let noticeTimer: number | undefined;

export function fail(text: string): void {
  notice.value = text;
  window.clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => (notice.value = null), 6000);
}

/** 接口报的错写成一句。 */
export function reason(err: unknown): string {
  if (err instanceof Disconnected) return t("主机未连接");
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
  const text = notice.value;
  if (!text) return null;
  return (
    <div class="toast" role="alert" onClick={() => (notice.value = null)}>
      <Icon name="warn" />
      <span>{text}</span>
    </div>
  );
}

// ---------- 对话框 ----------

interface Confirm {
  kind: "confirm";
  title: string;
  body?: string;
  action: string;
  danger?: boolean;
  done: (ok: boolean) => void;
}

interface Input {
  kind: "input";
  title: string;
  label?: string;
  value: string;
  action: string;
  /** 输的是密码：不显示 */
  secret?: boolean;
  done: (value: string | null) => void;
}

const modal = signal<Confirm | Input | null>(null);

/** 问一句「确定吗」。 */
export function confirm(ask: Omit<Confirm, "kind" | "done">): Promise<boolean> {
  return new Promise((done) => (modal.value = { kind: "confirm", ...ask, done }));
}

/** 让人填一行字；取消是 null。 */
export function input(ask: Omit<Input, "kind" | "done">): Promise<string | null> {
  return new Promise((done) => (modal.value = { kind: "input", ...ask, done }));
}

export function Dialog(props: { title: string; onClose: () => void; children: ComponentChildren; wide?: boolean }) {
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") props.onClose();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  return (
    <div class="dim" onMouseDown={(event) => event.target === event.currentTarget && props.onClose()}>
      <div class={`dlg ${props.wide ? "wide" : ""}`} role="dialog" aria-label={props.title}>
        <h3>
          {props.title}
          <button class="ib" title={t("关闭")} onClick={props.onClose}>
            <Icon name="x" />
          </button>
        </h3>
        {props.children}
      </div>
    </div>
  );
}

export function Modal() {
  const now = modal.value;
  const [text, setText] = useState("");
  useEffect(() => {
    if (now?.kind === "input") setText(now.value);
  }, [now]);
  if (!now) return null;
  const close = () => {
    modal.value = null;
    if (now.kind === "confirm") now.done(false);
    else now.done(null);
  };
  const ok = () => {
    modal.value = null;
    if (now.kind === "confirm") now.done(true);
    else now.done(now.secret ? text : text.trim());
  };
  return (
    <Dialog title={now.title} onClose={close}>
      {now.kind === "confirm" && now.body && <p class="dbody">{now.body}</p>}
      {now.kind === "input" && (
        <label class="dfield">
          {now.label && <span>{now.label}</span>}
          <input
            class="field"
            // 类型定义按 type 分了几种，写成变量就对不上：都当文本框的属性
            type={(now.secret ? "password" : "text") as "text"}
            autocomplete="off"
            value={text}
            ref={autofocus}
            onInput={(event) => setText(event.currentTarget.value)}
            onKeyDown={(event) => event.key === "Enter" && !event.isComposing && ok()}
          />
        </label>
      )}
      <div class="dbtns">
        <button class="btn" onClick={close}>
          {t("取消")}
        </button>
        <button class={`btn ${now.kind === "confirm" && now.danger ? "dgr" : "pri"}`} onClick={ok}>
          {now.action}
        </button>
      </div>
    </Dialog>
  );
}

/** 一出现就把光标放进去（搜索框、对话框里的输入框）。 */
export function autofocus(el: HTMLElement | null): void {
  if (el) requestAnimationFrame(() => el.focus());
}

// ---------- 菜单 ----------

/** 点按钮弹出的一块；点外面、按 Esc 收起。`align`：贴按钮的哪一边；`up`：往上弹。 */
export function Popup(props: {
  button: (open: boolean, toggle: () => void) => ComponentChildren;
  children: (close: () => void) => ComponentChildren;
  align?: "left" | "right";
  up?: boolean;
  class?: string;
}) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!open) return;
    const down = (event: MouseEvent) => {
      if (!box.current?.contains(event.target as Node)) setOpen(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("mousedown", down, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", down, true);
      window.removeEventListener("keydown", key);
    };
  }, [open]);
  return (
    <span class="popbox" ref={box}>
      {props.button(open, () => setOpen(!open))}
      {open && (
        <div class={`pop ${props.align ?? "right"} ${props.up ? "up" : ""} ${props.class ?? ""}`}>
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
  onClick: () => void;
}) {
  return (
    <button class={`mi ${props.danger ? "dgr" : ""}`} onClick={props.onClick}>
      {props.icon && <Icon name={props.icon} />}
      <span class="mt">{props.text}</span>
      {props.note && <span class="r">{props.note}</span>}
      {props.on && <Icon name="check" class="tick" />}
    </button>
  );
}

/** 开关。 */
export function Switch(props: { on: boolean; onChange: (on: boolean) => void; label?: string }) {
  return (
    <button
      class={`sw ${props.on ? "on" : ""}`}
      role="switch"
      aria-checked={props.on}
      aria-label={props.label}
      onClick={() => props.onChange(!props.on)}
    />
  );
}

/** 多久以前、哪天几点：照浏览器的时区写。`secs` 是 1970 年以来的秒数。 */
export function clock(secs: number): string {
  const at = new Date(secs * 1000);
  const now = new Date();
  const time = at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
  if (at.toDateString() === now.toDateString()) return time;
  const date = at.toLocaleDateString([], { month: "numeric", day: "numeric" });
  return `${date} ${time}`;
}
