// 提交图（同电脑版 fr-ui/src/graph_paint.rs）：一条分支一个颜色，当前分支沿第一父提交的那一条是筷子色；当前分支上有的
// 提交是实心的，别的是空心的。

const LANE = 14;
/** 图两边留的 */
const PAD = 4;
/** 最多画多少条泳道（同 `fr_core::graph::MAX_LANES`，再多的线段主机不给） */
const MAX_LANES = 40;
const RADIUS = 4;
const NODE_LINE = 1.8;

export interface GraphCell {
  lane: number;
  /** 节点的颜色编号 */
  color: number;
  /** 有画不下的 */
  clipped?: boolean;
  /** 线段 `[种类, 起点泳道, 终点泳道, 颜色]`：0 从行顶直通行底，1 从行顶汇入节点，2 从节点到行底 */
  segs?: [number, number, number, number][];
}

/** 颜色编号对应的样式名（log.css 的 `.c0`～`.c4`）。 */
export const laneTone = (color: number): string => `c${color % 5}`;

/** `lanes` 条泳道、最多 `room` 宽时画前几条。 */
export function lanesIn(lanes: number, room: number): number {
  const fit = Math.max(1, Math.floor((room - PAD * 2) / LANE));
  return Math.min(Math.min(Math.max(lanes, 1), MAX_LANES), fit);
}

/** 画 `lanes` 条泳道的那一列多宽。 */
export const graphWidth = (lanes: number): number => LANE * lanes + PAD * 2;

/** 当前分支在提交图里的样子，一行一个。 */
export interface Trunk {
  /** 从上面进到这一行时，当前分支沿第一父提交的那条线在哪条泳道 */
  enter: (number | undefined)[];
  /** 提交在那条线上 */
  on: boolean[];
  /** 提交在当前分支上（从 HEAD 走得到） */
  mine: boolean[];
}

export function trunkOf(rows: { id: string; parents: string[]; graph: GraphCell }[], head: string | undefined): Trunk {
  const count = rows.length;
  const trunk: Trunk = { enter: new Array<number | undefined>(count), on: new Array<boolean>(count).fill(false), mine: new Array<boolean>(count).fill(false) };
  const places = new Map(rows.map((row, at) => [row.id, at]));
  const start = head ? places.get(head) : undefined;
  if (start === undefined) return trunk;
  trunk.mine[start] = true;
  for (let row = start; row < count; row++) {
    if (!trunk.mine[row]) continue;
    for (const parent of rows[row].parents) {
      const at = places.get(parent);
      if (at !== undefined) trunk.mine[at] = true;
    }
  }
  let at = start;
  for (;;) {
    trunk.on[at] = true;
    const parent = rows[at].parents[0];
    if (!parent) return trunk;
    // 父提交总在后面；没取到的，线一直通到底
    const next = places.get(parent) ?? count;
    for (let row = at + 1; row <= Math.min(next, count - 1); row++) trunk.enter[row] = rows[at].graph.lane;
    if (next >= count || next <= at) return trunk;
    at = next;
  }
}

/** 一行的图：`height` 是行高，画前 `lanes` 条泳道；`square`：贮藏，节点画成方的。 */
export function Graph(props: { cell: GraphCell; trunk: Trunk; row: number; lanes: number; height: number; square?: boolean }) {
  const { cell, trunk, row, lanes, height } = props;
  const x = (lane: number) => LANE * (lane + 0.5) + PAD;
  const mid = height / 2;
  const width = graphWidth(lanes);
  const enter = trunk.enter[row];
  const on = trunk.on[row] ?? false;
  let clipped = !!cell.clipped || cell.lane >= lanes;
  const lines: { d: string; trunk: boolean; tone: string }[] = [];
  for (const [kind, from, to, color] of cell.segs ?? []) {
    if (from >= lanes || to >= lanes) {
      clipped = true;
      continue;
    }
    const [a, b] = [x(from), x(to)];
    lines.push({
      tone: laneTone(color),
      // 第一父提交沿用节点的泳道
      trunk: kind === 2 ? on && to === cell.lane : enter === from,
      d:
        kind === 0
          ? `M${a} 0V${height}`
          : kind === 1
            ? // 从上方别的泳道弯进节点：竖着出发，横着进入
              a === b
              ? `M${a} 0V${mid}`
              : `M${a} 0Q${a} ${mid} ${b} ${mid}`
            : // 从节点弯到下方别的泳道：横着出发，竖着到达
              a === b
              ? `M${a} ${mid}V${height}`
              : `M${a} ${mid}Q${b} ${mid} ${b} ${height}`,
    });
  }
  // 当前分支的那条最后画，在别的线上面
  lines.sort((a, b) => Number(a.trunk) - Number(b.trunk));
  const r = RADIUS - NODE_LINE / 2;
  const node = `n ${on ? "t" : laneTone(cell.color)} ${trunk.mine[row] ? "" : "o"}`;
  const cx = x(cell.lane);
  return (
    <svg class="lg-g" width={width} height={height} viewBox={`0 0 ${width} ${height}`} style={{ width: `${width}px`, height: `${height}px` }}>
      {lines.map((line, at) => (
        <path key={at} d={line.d} class={line.trunk ? "t" : line.tone} />
      ))}
      {cell.lane < lanes &&
        (props.square ? <rect x={cx - r} y={mid - r} width={r * 2} height={r * 2} rx="0.8" class={node} /> : <circle cx={cx} cy={mid} r={r} class={node} />)}
      {clipped && [3, 8, 13].map((right) => <circle key={right} cx={width - right} cy={mid} r="1.5" class="more" />)}
    </svg>
  );
}
