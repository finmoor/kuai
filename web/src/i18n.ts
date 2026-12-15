// 界面文字：中文原文就是键，英文和桌面端共用一份译文（见 vite.config.ts 的 english 插件）。
import { signal } from "@preact/signals";
import english from "virtual:english";

export type Lang = "zh-CN" | "en";

const KEY = "kuai.lang";

function initial(): Lang {
  const saved = localStorage.getItem(KEY);
  if (saved === "zh-CN" || saved === "en") return saved;
  return navigator.language.toLowerCase().startsWith("zh") ? "zh-CN" : "en";
}

/** 现在的语言。读它的组件跟着重画。 */
export const lang = signal<Lang>(initial());

export function setLang(next: Lang): void {
  localStorage.setItem(KEY, next);
  lang.value = next;
  document.documentElement.lang = next;
}

/** 一句界面文字。 */
export function t(text: string): string {
  return lang.value === "en" ? (english[text] ?? text) : text;
}

/** 带 `{名字}` 的一句。 */
export function tf(text: string, args: Record<string, string | number>): string {
  return t(text).replace(/\{(\w+)\}/g, (whole, name: string) =>
    name in args ? String(args[name]) : whole,
  );
}
