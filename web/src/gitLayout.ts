// Git 页几块的宽高（同电脑版 fr-git/src/repo/layout.rs）：存用户拖出来的，没拖过的按默认；用的时候再按现在的地方收一收。
// 双击分隔条回到默认。
import { signal, type Signal } from "@preact/signals";

/** 右边窄于这么多时，提交列表和详情上下排 */
export const LOG_STACK_BELOW = 780;
/** 提交列表、旁边的详情各至少这么宽 */
export const LOG_LIST_MIN = 320;
export const LOG_PANE_MIN = 380;
/** 上下排时提交列表至少留这么高（三行） */
export const LOG_LIST_LOW = 102;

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

// 提交列表
const LIST = "kuai.git.logW";
const list = saved(LIST);
export function logWidth(main: number): number {
  return fit(list.value ?? main * 0.56, LOG_LIST_MIN, main - LOG_PANE_MIN);
}
export const saveLogWidth = (px: number | null): void => save(LIST, list, px);

// 上下排时的提交详情
const HEIGHT = "kuai.git.detailH";
const height = saved(HEIGHT);
/** 默认窗高四成；最矮 100。`room` 是列表和详情一共多高。 */
export function logDetailHeight(room: number): number {
  return fit(height.value ?? fit(window.innerHeight * 0.4, 150, 460), 100, room - LOG_LIST_LOW);
}
export const saveLogDetailHeight = (px: number | null): void => save(HEIGHT, height, px);
