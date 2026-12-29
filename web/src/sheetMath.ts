// 工作表里和界面无关的算法：各行各列在哪、哪些格子被合并的盖住、选中哪一块、复制成什么。
export interface At {
  line: number;
  col: number;
}

/** 合并的格子（核心的 `preview::Merge`）。 */
export interface Merge {
  row: number;
  col: number;
  rows: number;
  cols: number;
}

/** 一块格子，两头都算。 */
export interface Block {
  top: number;
  left: number;
  bottom: number;
  right: number;
}

/** 各行（列）从哪开始，最后一个是总长。 */
export function starts(count: number, size: (at: number) => number): Float64Array {
  const out = new Float64Array(count + 1);
  for (let at = 0; at < count; at++) out[at + 1] = out[at] + size(at);
  return out;
}

/** `pos` 落在第几行（列）；隐藏的（长度是 0）不会是它。 */
export function indexAt(edges: Float64Array, pos: number): number {
  let [low, high] = [0, edges.length - 2];
  while (low < high) {
    const middle = (low + high + 1) >> 1;
    if (edges[middle] <= pos) low = middle;
    else high = middle - 1;
  }
  return Math.max(0, low);
}

/** 每一格归哪一块合并的格子：`merges` 里的第几个加一，0 是没合并。 */
export function covered(rows: number, cols: number, merges: Merge[]): Uint16Array {
  const out = new Uint16Array(rows * cols);
  merges.slice(0, 65535).forEach((one, index) => {
    for (let row = one.row; row < Math.min(rows, one.row + one.rows); row++) {
      out.fill(index + 1, row * cols + one.col, row * cols + Math.min(cols, one.col + one.cols));
    }
  });
  return out;
}

export const cross = (block: Block, one: Merge): boolean =>
  one.row <= block.bottom && one.row + one.rows - 1 >= block.top && one.col <= block.right && one.col + one.cols - 1 >= block.left;

/** 从 `from` 拖到 `to` 选中的一块：碰到合并的格子就整块算进来。 */
export function blockOf(from: At, to: At, merges: Merge[]): Block {
  const out = { top: Math.min(from.line, to.line), bottom: Math.max(from.line, to.line), left: Math.min(from.col, to.col), right: Math.max(from.col, to.col) };
  for (let grown = true; grown; ) {
    grown = false;
    for (const one of merges) {
      if (!cross(out, one)) continue;
      const next = {
        top: Math.min(out.top, one.row),
        left: Math.min(out.left, one.col),
        bottom: Math.max(out.bottom, one.row + one.rows - 1),
        right: Math.max(out.right, one.col + one.cols - 1),
      };
      if (next.top !== out.top || next.left !== out.left || next.bottom !== out.bottom || next.right !== out.right) {
        Object.assign(out, next);
        grown = true;
      }
    }
  }
  return out;
}

/** 复制出去的：一格的就是它的字；几格的用制表符、换行分开，格子里有这些的加引号（表格程序都这样认）。 */
export function copied(block: Block, text: (line: number, col: number) => string, hidden: (line: number, col: number) => boolean): string {
  if (block.top === block.bottom && block.left === block.right) return text(block.top, block.left);
  const lines: string[] = [];
  for (let line = block.top; line <= block.bottom; line++) {
    const cells: string[] = [];
    for (let col = block.left; col <= block.right; col++) {
      if (hidden(line, col)) continue;
      const one = text(line, col);
      cells.push(/[\t\r\n"]/.test(one) ? `"${one.replaceAll('"', '""')}"` : one);
    }
    if (cells.length) lines.push(cells.join("\t"));
  }
  return lines.join("\n");
}
