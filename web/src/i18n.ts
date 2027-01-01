// 界面文字和桌面端共用一份翻译，构建时只取网页用到的条目。
import { signal } from "@preact/signals";
import tables from "virtual:translations";
import { browserLanguage, known, type Lang } from "./languages";

export type { Lang } from "./languages";
const KEY = "kuai.lang";

export function langChoice(): Lang | "system" {
  const saved = localStorage.getItem(KEY);
  return known(saved) ? saved : "system";
}

const choice = langChoice();
/** 选的语言；跟随系统的是 `system` */
export const langPick = signal(choice);
export const lang = signal<Lang>(choice === "system" ? browserLanguage(navigator.language) : choice);
document.documentElement.lang = lang.value;

function apply(next: Lang): void {
  lang.value = next;
  document.documentElement.lang = next;
}

export function setLang(next: Lang): void {
  localStorage.setItem(KEY, next);
  langPick.value = next;
  apply(next);
}

export function setLangChoice(choice: Lang | "system"): void {
  if (choice !== "system") return setLang(choice);
  localStorage.removeItem(KEY);
  langPick.value = "system";
  apply(browserLanguage(navigator.language));
}

window.addEventListener("languagechange", () => {
  if (langChoice() === "system") apply(browserLanguage(navigator.language));
});

/** 同一句在不同场合有不同译法时，键中用 | 分隔。 */
export function t(text: string): string {
  const [source] = text.split("|");
  const current = lang.value;
  if (current === "zh-CN") return source;
  return tables[current][text] ?? tables.en[text] ?? source;
}

/** 先写在表里、显示时才 t 的句子，供构建脚本提取。 */
export function tk(text: string): string {
  return text;
}

export function sentences(...parts: string[]): string {
  const compact = lang.value.startsWith("zh") || lang.value === "ja";
  return parts.filter(Boolean).join(compact ? "" : " ");
}

export function tf(text: string, args: Record<string, string | number>): string {
  return t(text).replace(/\{(\w+)(?:\|([^|}]*)\|([^}]*))?\}/g, (whole, name: string, one?: string, many?: string) => {
    if (!(name in args)) return whole;
    if (one === undefined) return String(args[name]);
    const n = Number(args[name]);
    return n === 1 || (lang.value === "fr" && n === 0) ? one : (many ?? "");
  });
}
