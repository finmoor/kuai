// 提交在上、详情在下的几个算法（同电脑版 repo/layout.rs）：各占多高、拖到哪算哪种状态、清单里目录的合计、叠着的改动
// 各在哪。只有算法，不碰界面（单元测试 web/test/commitSplit.test.ts）。

/** 各占一块；详情占满，上面一条提交；列表占满，下面一条详情。 */
export type Mode = "half" | "max" | "min";

/** 中间的横条多高 */
export const BAR = 11;
/** 列表（三行）、详情（连同下面让开的 10）至少这么高 */
export const LIST_LOW = 102;
export const DETAIL_LOW = 170;
/** 实在放不下时详情剩这么高 */
const DETAIL_LEAST = 50;
/** 拖到离顶、离底不到这么多：详情占满、收起 */
const TO_MAX = 70;
const TO_MIN = 90;
/** 详情默认占一半 */
export const RATIO = 0.5;

const clamp = (value: number, low: number, high: number) => Math.max(low, Math.min(high, value));

/** 列表和详情能分的高。 */
const roomOf = (area: number) => Math.max(0, area - BAR);

/** `area` 高的一块里详情（连同下面让开的）多高。放不下两边的下限时先保列表，详情缩到一条那么高为止。 */
export function detailHeight(area: number, ratio: number): number {
  const room = roomOf(area);
  if (room < LIST_LOW + DETAIL_LOW) return Math.min(room, Math.max(DETAIL_LEAST, room - LIST_LOW));
  return clamp(Math.round(room * ratio), DETAIL_LOW, room - LIST_LOW);
}

/** 拖到离顶 `y`：哪种状态，详情占几成。`grab` 是按下时离横条中线多远；占满、收起时比例回到拖之前的 `start`。 */
export function dragTo(y: number, area: number, start: number, grab = 0): { mode: Mode; ratio: number } {
  if (y < TO_MAX) return { mode: "max", ratio: start };
  if (y > area - TO_MIN) return { mode: "min", ratio: start };
  const room = roomOf(area);
  if (room < LIST_LOW + DETAIL_LOW) return { mode: "half", ratio: start };
  const tall = clamp(room - (y - grab - BAR / 2), DETAIL_LOW, room - LIST_LOW);
  return { mode: "half", ratio: tall / room };
}

// ---------- 清单里目录的合计 ----------

export interface Sum {
  files: number;
  added: number;
  removed: number;
  /** 里面全是同一种改动时是它的字母，不是就空着 */
  letter: string;
}

/** 每一级目录（`a`、`a/b`……）里几个文件、增删几行、是不是同一种改动。 */
export function dirSums(files: { path: string; added?: number; removed?: number; letter: string }[]): Map<string, Sum> {
  const sums = new Map<string, Sum>();
  for (const file of files) {
    for (let cut = file.path.lastIndexOf("/"); cut > 0; cut = file.path.lastIndexOf("/", cut - 1)) {
      const dir = file.path.slice(0, cut);
      const sum = sums.get(dir);
      if (!sum) {
        sums.set(dir, { files: 1, added: file.added ?? 0, removed: file.removed ?? 0, letter: file.letter });
        continue;
      }
      sum.files += 1;
      sum.added += file.added ?? 0;
      sum.removed += file.removed ?? 0;
      if (sum.letter !== file.letter) sum.letter = "";
    }
  }
  return sums;
}

// ---------- 叠着的改动 ----------

/** 各段的顶在哪，最后一个是总高。 */
export function topsOf(heights: number[]): number[] {
  const tops = [0];
  for (const height of heights) tops.push(tops[tops.length - 1] + height);
  return tops;
}

/** 离顶 `y` 的是第几段：顶不低于它的最后一段。`tops` 见 [`topsOf`]，至少有一段。 */
export function segmentAt(tops: number[], y: number): number {
  let [low, high] = [0, tops.length - 2];
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if (tops[mid] <= y) low = mid;
    else high = mid - 1;
  }
  return Math.max(0, low);
}
