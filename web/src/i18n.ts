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
// 网页写死的是中文：存着的、浏览器的是英文时改过来（样式里有 `:lang(en)`，读屏软件也照它念）
document.documentElement.lang = lang.value;

export function setLang(next: Lang): void {
  localStorage.setItem(KEY, next);
  lang.value = next;
  document.documentElement.lang = next;
}

/** 设置里选的：跟随系统（浏览器的语言）或者定了一种。 */
export function langChoice(): Lang | "system" {
  const saved = localStorage.getItem(KEY);
  return saved === "zh-CN" || saved === "en" ? saved : "system";
}

export function setLangChoice(choice: Lang | "system"): void {
  if (choice !== "system") return setLang(choice);
  localStorage.removeItem(KEY);
  lang.value = initial();
  document.documentElement.lang = lang.value;
}

/** 一句界面文字。同一句中文在两处英文不同的，后面用 `|` 带上是哪一处（「标准|速度」）。 */
export function t(text: string): string {
  if (lang.value === "en") return english[text] ?? text.split("|")[0];
  return text.split("|")[0];
}

/** 先写在表里、显示时才 `t` 的句子：原样返回，只是让英文表插件收进来（vite.config.ts）。 */
export function tk(text: string): string {
  return text;
}

/** 几句话接成一段：英文两句之间空一格，中文不空。空的不算（同 `fr_core::i18n::sentences`）。 */
export function sentences(...parts: string[]): string {
  return parts.filter(Boolean).join(lang.value === "en" ? " " : "");
}

/** 带 `{名字}` 的一句。英文里 `{n|file|files}` 照 `n` 是不是 1 选一个。 */
export function tf(text: string, args: Record<string, string | number>): string {
  return t(text).replace(/\{(\w+)(?:\|([^|}]*)\|([^}]*))?\}/g, (whole, name: string, one?: string, many?: string) => {
    if (!(name in args)) return whole;
    if (one === undefined) return String(args[name]);
    return Number(args[name]) === 1 ? one : (many ?? "");
  });
}
