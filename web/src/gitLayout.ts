// 提交详情左栏、比较左栏的宽度（同电脑版 fr-git/src/repo/layout.rs 的 details_width，两处共用一个数）：存用户拖出来的，
// 没拖过的按窗宽三成、夹在 250～380；用的时候再按主区收一收：最窄 200，右边至少留 260。双击分隔条回到默认。
import { signal } from "@preact/signals";

const KEY = "kuai.git.detailsW";

/** 拖出来的宽度；没拖过是 null。 */
export const detailsSaved = signal<number | null>(Number(localStorage.getItem(KEY)) || null);

/** 主区宽 `main` 时左栏多宽。 */
export function detailsWidth(main: number): number {
  const want = detailsSaved.value ?? Math.min(380, Math.max(250, window.innerWidth * 0.3));
  return Math.round(Math.max(200, Math.min(want, main - 260)));
}

/** 拖分隔条时存；`null` 回到默认。 */
export function saveDetailsWidth(px: number | null): void {
  detailsSaved.value = px === null ? null : Math.round(px);
  if (px === null) localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, String(Math.round(px)));
}
