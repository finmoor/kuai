// 主题：跟随系统、深色、浅色。存在这个浏览器里。
import { signal } from "@preact/signals";

export type Theme = "system" | "dark" | "light";

const KEY = "kuai.theme";
const saved = localStorage.getItem(KEY);

export const theme = signal<Theme>(saved === "dark" || saved === "light" ? saved : "system");

const system = window.matchMedia("(prefers-color-scheme: light)");

/** 现在画的是不是浅色。 */
export function isLight(): boolean {
  return theme.value === "light" || (theme.value === "system" && system.matches);
}

export function applyTheme(): void {
  document.documentElement.dataset.theme = isLight() ? "light" : "dark";
}

export function setTheme(next: Theme): void {
  if (next === "system") localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, next);
  theme.value = next;
  applyTheme();
}

system.addEventListener("change", applyTheme);
