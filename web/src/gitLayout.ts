// Git 页几块的宽高（同电脑版 fr-git/src/repo/layout.rs）：存用户拖出来的，没拖过的按默认；用的时候再按现在的地方收一收。
// 双击分隔条回到默认。
import { signal, type Signal } from "@preact/signals";
import { type Mode, RATIO } from "./commitSplit";

function saved(key: string): Signal<number | null> {
  return signal<number | null>(Number(localStorage.getItem(key)) || null);
}

function save(key: string, at: Signal<number | null>, px: number | null): void {
  at.value = px === null ? null : Math.round(px);
  if (px === null) localStorage.removeItem(key);
  else localStorage.setItem(key, String(Math.round(px)));
}

const fit = (px: number, min: number, max: number) => Math.round(Math.max(min, Math.min(px, Math.max(min, max))));

// 比较左栏
const DETAILS = "kuai.git.detailsW";
const details = saved(DETAILS);
/** 比较的左栏：默认窗宽三成；最窄 200，右边至少留 260。`main` 是主区多宽，下同。 */
export function detailsWidth(main: number): number {
  return fit(details.value ?? fit(window.innerWidth * 0.3, 250, 380), 200, main - 260);
}
export const saveDetailsWidth = (px: number | null): void => save(DETAILS, details, px);

// 所有提交、文件历史、找回提交：列表和详情各占多高（比例存着，怎么摆这次运行里记着）
const RATIO_KEY = "kuai.git.logSplit";
/** 详情占几成 */
export const logRatio = signal(Number(localStorage.getItem(RATIO_KEY)) || RATIO);
export function saveLogRatio(ratio: number): void {
  logRatio.value = ratio;
  if (ratio === RATIO) localStorage.removeItem(RATIO_KEY);
  else localStorage.setItem(RATIO_KEY, ratio.toFixed(4));
}
export const detailMode = signal<Mode>("half");
/** 详情停在哪个标签 */
export const detailTab = signal<"commit" | "changes" | "tree">("changes");

/** 详情窄于这么多时不分左右 */
export const DETAIL_NARROW = 560;

// 「改动」「全部文件」左边的清单
const FILES = "kuai.git.filesW";
const files = saved(FILES);
export const FILES_MIN = 180;
export const filesMax = (main: number): number => main - 320;
export function filesWidth(main: number): number {
  return fit(files.value ?? Math.min(340, main * 0.4), FILES_MIN, filesMax(main));
}
export const saveFilesWidth = (px: number | null): void => save(FILES, files, px);

// 「提交」左边的说明
const MESSAGE = "kuai.git.messageW";
const message = saved(MESSAGE);
export const MESSAGE_MIN = 280;
export const messageMax = (main: number): number => main - 260;
export function messageWidth(main: number): number {
  return fit(message.value ?? Math.min(520, main * 0.5), MESSAGE_MIN, messageMax(main));
}
export const saveMessageWidth = (px: number | null): void => save(MESSAGE, message, px);
