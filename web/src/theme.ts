// 主题：跟随系统、深色、浅色，没选过是深色（同电脑版）。各台共用（look.ts），浏览器里存一份。
import { signal } from "@preact/signals";

export type Theme = "system" | "dark" | "light";

const KEY = "kuai.theme";
const saved = localStorage.getItem(KEY);

export const theme = signal<Theme>(saved === "system" || saved === "light" ? saved : "dark");

const system = window.matchMedia("(prefers-color-scheme: light)");

/** 现在画的是不是浅色。 */
export function isLight(): boolean {
  return theme.value === "light" || (theme.value === "system" && system.matches);
}

/** 正画着的是不是浅色：照它算颜色的跟着变。 */
export const light = signal(isLight());

export function applyTheme(): void {
  document.documentElement.dataset.theme = isLight() ? "light" : "dark";
  light.value = isLight();
}

export function setTheme(next: Theme): void {
  localStorage.setItem(KEY, next);
  theme.value = next;
  applyTheme();
}

system.addEventListener("change", applyTheme);

// 界面、对话视图的字体和字号（同电脑版外观页「界面」「对话视图」，fonts.rs）：同样各台共用，改了立即生效。
// 字号写成 styles.css 里的 --k、--ck（各处写的是默认字号下的像素）；字体换掉 --ui、--chat-ui 的第一个。

/** 界面字号能选的、默认的（同电脑版 UI_SIZES、UI_SIZE） */
export const UI_SIZES = Array.from({ length: 8 }, (_, at) => 11 + at);
export const UI_SIZE = 13;
/** 对话视图的字号能选的（CHAT_SIZES）；正文在默认字号下多大（CHAT_BODY） */
export const CHAT_SIZES = Array.from({ length: 11 }, (_, at) => 12 + at);
const CHAT_BODY = 14;

export interface Look {
  /** 界面字体；空的是默认 */
  uiFont: string;
  uiSize: number;
  /** 对话视图的字体；空的是跟随界面 */
  chatFont: string;
  /** 对话视图的字号；0 是跟随界面（按界面字号换算） */
  chatSize: number;
}

const LOOK_KEY = "kuai.look";

function loadLook(): Look {
  let saved: Partial<Look> = {};
  try {
    saved = JSON.parse(localStorage.getItem(LOOK_KEY) ?? "{}") as Partial<Look>;
  } catch {
    // 坏了的当没存
  }
  const clamp = (value: unknown, list: number[], def: number) => (typeof value === "number" && list.includes(value) ? value : def);
  return {
    uiFont: typeof saved.uiFont === "string" ? saved.uiFont.trim() : "",
    uiSize: clamp(saved.uiSize, UI_SIZES, UI_SIZE),
    chatFont: typeof saved.chatFont === "string" ? saved.chatFont.trim() : "",
    chatSize: clamp(saved.chatSize, CHAT_SIZES, 0),
  };
}

export const look = signal<Look>(loadLook());

/** 字体名写进 CSS 的字体列表：加引号，排在默认的前面（没有的字由后面的补）。 */
const family = (name: string, rest: string) => (name ? `"${name.replace(/["\\]/g, "")}", ${rest}` : "");

export function applyLook(): void {
  const root = document.documentElement.style;
  const now = look.value;
  const k = now.uiSize / UI_SIZE;
  root.setProperty("--k", String(k));
  root.setProperty("--ck", String(now.chatSize ? now.chatSize / CHAT_BODY : k));
  const ui = getComputedStyle(document.documentElement).getPropertyValue("--ui-default").trim();
  if (now.uiFont) root.setProperty("--ui", family(now.uiFont, ui));
  else root.removeProperty("--ui");
  if (now.chatFont) root.setProperty("--chat-ui", family(now.chatFont, ui));
  else root.removeProperty("--chat-ui");
}

export function setLook(change: Partial<Look>): void {
  look.value = { ...look.value, ...change };
  localStorage.setItem(LOOK_KEY, JSON.stringify(look.value));
  applyLook();
}

/** 这台电脑上装了的常见字体（量字宽认：和退回的通用字体宽度不同就是装了）。浏览器不给列全部字体。 */
let installed: string[] | null = null;
export function fontChoices(): string[] {
  if (installed) return installed;
  const names = [
    "Segoe UI Variable Text",
    "Segoe UI",
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "DengXian",
    "SimSun",
    "SimHei",
    "KaiTi",
    "FangSong",
    "PingFang SC",
    "Hiragino Sans GB",
    "Noto Sans SC",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "HarmonyOS Sans SC",
    "MiSans",
    "Sarasa UI SC",
    "LXGW WenKai",
    "WenQuanYi Micro Hei",
    "Inter",
    "Roboto",
    "Noto Sans",
    "Open Sans",
    "Ubuntu",
    "Cantarell",
    "DejaVu Sans",
    "Liberation Sans",
    "Arial",
    "Calibri",
    "Tahoma",
    "Verdana",
    "Helvetica Neue",
    "Georgia",
    "JetBrains Mono",
    "Cascadia Code",
    "Consolas",
  ];
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx) return (installed = []);
  const sample = "mmmmmmmmmmlli 中文字体 WQ@#0";
  const width = (font: string) => {
    ctx.font = `32px ${font}`;
    return ctx.measureText(sample).width;
  };
  const bases = ["monospace", "serif", "sans-serif"].map((base) => [base, width(base)] as const);
  installed = names.filter((name) => bases.some(([base, w]) => width(`"${name}", ${base}`) !== w));
  return installed;
}
