// 会话要人处理时发浏览器通知（默认关，要浏览器授权）。只发要处理的：等待确认、提问、出错这些，
// 有新回复不发。正在看的那个会话、页面在前台时不发。
import { signal } from "@preact/signals";
import type { Tool } from "./state";

/** 以前的键是 `kuai.notify`：那时开着的不带过来，提醒都从关着开始 */
const KEY = "kuai.notify.on";

/** 设置里开着没有。浏览器没授权的当没开。 */
export const notifying = signal(
  localStorage.getItem(KEY) === "1" && "Notification" in window && Notification.permission === "granted",
);

export function canNotify(): boolean {
  return "Notification" in window;
}

/** 开、关。开的时候问浏览器要授权；没给是 false。 */
export async function setNotifying(on: boolean): Promise<boolean> {
  if (on) {
    if (!canNotify()) return false;
    const permission = Notification.permission === "granted" ? "granted" : await Notification.requestPermission();
    if (permission !== "granted") return false;
  }
  localStorage.setItem(KEY, on ? "1" : "0");
  notifying.value = on;
  return true;
}

/** 核心给的一个待查看的会话（`WaitingRow` 里用得到的）。 */
export interface WaitingRow {
  session: string;
  task: string;
  run: string;
  notice: boolean;
  chat: boolean;
  tool: Tool;
  title: string;
  place: string;
  needs: boolean;
  text: string;
  preview: string;
  since: number;
  mark: string;
}

/** 通知过的：会话加这一次等待的印记。同一次停下只发一次。 */
const told = new Set<string>();
let primed = false;

/**
 * 列表变了：有新的要处理的就发。`viewing`：正在看的会话；`open`：点通知时去哪。
 * 头一次只记下现有的，不发（刚打开页面时已经停着的不算新的）。
 */
export function announce(rows: WaitingRow[], viewing: string | null, open: (row: WaitingRow) => void): void {
  const wanted = rows.filter((row) => row.needs || row.notice);
  const fresh = wanted.filter((row) => !told.has(`${row.session}@${row.mark}`));
  for (const row of wanted) told.add(`${row.session}@${row.mark}`);
  if (!primed) {
    primed = true;
    return;
  }
  if (!notifying.value) return;
  for (const row of fresh) {
    if (!document.hidden && row.session === viewing) continue;
    if (!document.hidden && document.hasFocus()) continue;
    const note = new Notification(`${row.title} · ${row.place}`, {
      body: [row.text, row.preview].filter(Boolean).join("\n"),
      tag: `kuai:${row.session}`,
      icon: "/icon.svg",
    });
    note.onclick = () => {
      window.focus();
      open(row);
      note.close();
    };
  }
}

/** 标签页图标右上角的数字（要处理的有几个）；0 是原来的图标。 */
export function badge(count: number): void {
  const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
  if (!link) return;
  const plain = link.dataset.plain ?? link.href;
  link.dataset.plain = plain;
  if (count <= 0) {
    if (link.href !== plain) link.href = plain;
    return;
  }
  const image = new Image();
  image.onload = () => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 64;
    const pen = canvas.getContext("2d");
    if (!pen) return;
    pen.drawImage(image, 0, 0, 64, 64);
    pen.fillStyle = "#e5484d";
    pen.beginPath();
    pen.arc(46, 18, 18, 0, Math.PI * 2);
    pen.fill();
    pen.fillStyle = "#fff";
    pen.font = "bold 26px system-ui, sans-serif";
    pen.textAlign = "center";
    pen.textBaseline = "middle";
    pen.fillText(count > 9 ? "9+" : String(count), 46, 20);
    link.href = canvas.toDataURL("image/png");
  };
  image.src = plain;
}
