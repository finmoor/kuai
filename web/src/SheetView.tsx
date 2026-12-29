// 工作表（同电脑版 sheet_grid.rs）：照文件里的样子画底色、对齐、合并、列宽行高、冻结和隐藏；没有样子的（CSV）是普通
// 的表。拖着选几格，状态条上写求和。只画看得见的格子。
//
// 滚动的是外面的框，里面只有一层粘在框上的画布：滚到哪由这边算好位置再画，冻结的行列、行号、列名和内容分成几块，
// 各自裁掉伸出去的，合并的格子跨过冻结线时两块里各画一次。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { readable_color, sheet_tally } from "./core/fr_web";
import type { Sheet } from "./filesState";
import { copy, isNumber, oneLine } from "./Grid";
import { t } from "./i18n";
import { blockOf, copied, covered, cross, indexAt, starts, type At, type Block } from "./sheetMath";
import { light } from "./theme";
import { menu } from "./ui";

/** 没写高度的一行 */
const ROW = 26;
const [COL_MIN, COL_MAX] = [48, 320];
/** 看得见的之外再多画几格 */
const SPARE = 3;
/** 长文字最多往右伸过这么多个空格子 */
const REACH = 30;

/** 选中几格数字时状态条上写的：「求和 …… · 平均 …… · 计数 ……」 */
export const tally = signal("");

export interface SheetHandle {
  reveal(at: At): void;
  focus(): void;
}

interface Pick {
  from: At;
  to: At;
}

/** 从 `edges` 里取看得见的一段：[第一个, 最后一个 + 1)。 */
function span(edges: Float64Array, from: number, to: number): [number, number] {
  if (edges.length < 2 || to <= from) return [0, 0];
  return [indexAt(edges, from), Math.min(edges.length - 1, indexAt(edges, to) + 1)];
}

export function SheetView(props: {
  sheet: Sheet;
  /** 核心给的：几行、各列的名字和最宽的一格、表尾的说明 */
  rows: number;
  columns: { name: string; widest: string }[];
  tail?: string;
  none: string;
  /** 查找到的（`行:列`）和停在的那一处 */
  hits: Set<string>;
  now?: At;
  handle: { current: SheetHandle | null };
}) {
  const { sheet, rows, columns } = props;
  const look = sheet.look;
  const cols = columns.length;
  const box = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, left: 0, width: 0, height: 0 });
  /** 界面字号的倍数，和量出来的列宽、行号宽 */
  const [sized, setSized] = useState<{ k: number; cols: number[]; lead: number } | null>(null);
  const [pick, setPick] = useState<Pick | null>(null);

  // ---------- 尺寸 ----------

  const measure = () => {
    const el = box.current;
    const pen = document.createElement("canvas").getContext("2d");
    if (!el || !pen) return;
    const style = getComputedStyle(el);
    const k = parseFloat(style.fontSize) / 13;
    pen.font = `600 ${style.fontSize} ${style.fontFamily}`;
    // 格子里的数字一样宽，照 0 量
    const wide = (text: string) => Math.ceil(pen.measureText(text.replace(/\d/g, "0")).width) + 23;
    const lead = Math.max(46, wide(String(rows)));
    setSized({ k, lead, cols: columns.map((one) => Math.min(COL_MAX, Math.max(COL_MIN, wide(one.name), wide(one.widest)))) });
  };
  const again = useRef(measure);
  again.current = measure;
  useLayoutEffect(measure, [columns, rows]);
  const track = () => {
    const el = box.current;
    if (el) setView({ top: el.scrollTop, left: el.scrollLeft, width: el.clientWidth, height: el.clientHeight });
  };
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.scrollTo(0, 0);
    setPick(null);
    track();
    const watch = new ResizeObserver(() => {
      track();
      again.current();
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [sheet]);

  const k = sized?.k ?? 1;
  const [rowsAt, colsAt] = useMemo(() => {
    const hidden = { rows: new Set(look?.hidden_rows), cols: new Set(look?.hidden_cols) };
    return [
      starts(rows, (at) => (hidden.rows.has(at) ? 0 : Math.round((look?.heights?.[at] || ROW) * k))),
      starts(sized ? cols : 0, (at) => (hidden.cols.has(at) ? 0 : look?.widths?.[at] ? Math.round(look.widths[at] * k) : sized!.cols[at])),
    ];
  }, [look, rows, cols, sized]);
  const merges = look?.merges ?? [];
  const owner = useMemo(() => covered(rows, cols, merges), [look, rows, cols]);
  const head = Math.round(ROW * k);
  const lead = sized?.lead ?? 46;
  // 冻结的占掉大半个框就不冻结：窄屏上会没地方看别的
  const fixed = (edges: Float64Array, want: number, room: number) => {
    const count = Math.min(want, edges.length - 1);
    return count > 0 && edges[count] <= room * 0.6 ? count : 0;
  };
  const frozenRows = fixed(rowsAt, look?.freeze_rows || (sheet.head ? 1 : 0), view.height - head);
  const frozenCols = fixed(colsAt, look?.freeze_cols ?? 0, view.width - lead);
  const [frozenHigh, frozenWide] = [rowsAt[frozenRows], colsAt[frozenCols]];
  const [high, wide] = [rowsAt[rowsAt.length - 1], colsAt[colsAt.length - 1]];
  const tailHigh = props.tail ? head : 0;

  // ---------- 格子 ----------

  const text = (line: number, col: number) => look?.shown?.[line]?.[col] ?? sheet.rows?.[line]?.[col] ?? "";
  const styleAt = (line: number, col: number) => look?.styles?.[(look.cells?.[line]?.[col] ?? 0) - 1];
  const empty = (line: number, col: number) => !text(line, col) && !owner[line * cols + col];
  // 没有底色的字色照界面的底色调到看得清
  const isLight = light.value;
  const dress = useMemo(() => {
    const root = getComputedStyle(document.documentElement);
    const [back, front] = ["--bg", "--fg"].map((name) => root.getPropertyValue(name).trim());
    return (look?.styles ?? []).map((one) => {
      const css: Record<string, string> = {};
      if (one.fill) css.background = one.fill;
      if (one.color) css.color = one.fill ? one.color : readable_color(one.color, back, front);
      else if (one.fill) css.color = "#000";
      if (one.bold) css.fontWeight = "600";
      if (one.italic) css.fontStyle = "italic";
      const lines = [one.underline && "underline", one.strike && "line-through"].filter(Boolean).join(" ");
      if (lines) css.textDecoration = lines;
      if (one.size) css.fontSize = `${one.size}%`;
      if (one.align === "center" || one.align === "right") css.justifyContent = one.align === "center" ? "center" : "flex-end";
      if (one.align === "center" || one.align === "right") css.textAlign = one.align;
      if (one.valign) css.alignItems = one.valign === "top" ? "flex-start" : "center";
      if (one.indent) css[one.align === "right" ? "paddingRight" : "paddingLeft"] = `${7 + one.indent * 9}px`;
      return css;
    });
  }, [look, isLight]);

  const block = useMemo(() => (pick ? blockOf(pick.from, pick.to, merges) : null), [pick, look]);
  const one = !!block && (owner[block.top * cols + block.left] ? merges[owner[block.top * cols + block.left] - 1].rows * merges[owner[block.top * cols + block.left] - 1].cols : 1) === (block.bottom - block.top + 1) * (block.right - block.left + 1);
  const hiddenAt = (line: number, col: number) => rowsAt[line] === rowsAt[line + 1] || colsAt[col] === colsAt[col + 1];
  const outText = () => (block ? (one ? text(block.top, block.left) : copied(block, text, hiddenAt)) : "");

  // 选中的数字：值取没套格式的
  useEffect(() => {
    if (!block || one) {
      tally.value = "";
      return;
    }
    const values: string[] = [];
    for (let line = block.top; line <= block.bottom; line++) {
      for (let col = block.left; col <= block.right; col++) {
        const value = sheet.rows?.[line]?.[col];
        if (value && !hiddenAt(line, col) && (look ? styleAt(line, col)?.number : isNumber(value))) values.push(value);
      }
    }
    tally.value = sheet_tally(JSON.stringify(values));
  }, [block, sheet]);
  useEffect(() => () => void (tally.value = ""), []);

  // ---------- 滚动、选择 ----------

  const reveal = (at: At, center = false) => {
    const el = box.current;
    if (!el) return;
    const along = (edges: Float64Array, index: number, frozen: number, room: number, now: number) => {
      if (index < frozen) return now;
      const [from, to] = [edges[index] - edges[frozen], edges[index + 1] - edges[frozen]];
      if (from >= now && to <= now + room) return now;
      if (center) return from - (room - (to - from)) / 2;
      return from < now ? from : to - room;
    };
    el.scrollTo(
      along(colsAt, at.col, frozenCols, view.width - lead - frozenWide, el.scrollLeft),
      along(rowsAt, at.line, frozenRows, view.height - head - frozenHigh, el.scrollTop),
    );
  };
  useEffect(() => {
    props.handle.current = {
      reveal: (at) => {
        setPick({ from: at, to: at });
        reveal(at, true);
      },
      focus: () => box.current?.focus({ preventScroll: true }),
    };
    return () => {
      props.handle.current = null;
    };
  });

  /** 指着哪一格；行号、列名上的是整行、整列。 */
  const under = (event: { clientX: number; clientY: number }): { at: At; zone: "cell" | "row" | "col" | "all" } | null => {
    const rect = box.current!.getBoundingClientRect();
    const [x, y] = [event.clientX - rect.left - lead, event.clientY - rect.top - head];
    const along = (pos: number, frozen: number, edges: Float64Array, scrolled: number) => indexAt(edges, pos < frozen ? Math.max(0, pos) : pos + scrolled);
    const at = { line: along(y, frozenHigh, rowsAt, view.top), col: along(x, frozenWide, colsAt, view.left) };
    if (y >= 0 && y + (y < frozenHigh ? 0 : view.top) > high) return null;
    return { at, zone: x < 0 && y < 0 ? "all" : x < 0 ? "row" : y < 0 ? "col" : "cell" };
  };
  const last = { line: Math.max(0, rows - 1), col: Math.max(0, cols - 1) };
  const picked = (found: { at: At; zone: string }): Pick => {
    if (found.zone === "all") return { from: { line: 0, col: 0 }, to: last };
    if (found.zone === "row") return { from: { line: found.at.line, col: 0 }, to: { line: found.at.line, col: last.col } };
    if (found.zone === "col") return { from: { line: 0, col: found.at.col }, to: { line: last.line, col: found.at.col } };
    return { from: found.at, to: found.at };
  };
  const drag = useRef<{ zone: string; from: At } | null>(null);
  const press = (event: PointerEvent) => {
    if (event.button !== 0 || rows === 0) return;
    const found = under(event);
    if (!found) return;
    box.current?.focus({ preventScroll: true });
    if (event.shiftKey && pick && found.zone === "cell") return setPick({ from: pick.from, to: found.at });
    setPick(picked(found));
    // 手指拖的是滚动
    if (event.pointerType === "touch" || found.zone === "all") return;
    drag.current = { zone: found.zone, from: found.at };
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
  };
  const slide = (event: PointerEvent) => {
    const { current: held } = drag;
    const el = box.current;
    if (!held || !el) return;
    // 拖出边：跟着滚
    const rect = el.getBoundingClientRect();
    el.scrollBy(
      held.zone === "row" ? 0 : Math.min(0, event.clientX - rect.left - lead) + Math.max(0, event.clientX - rect.left - el.clientWidth),
      held.zone === "col" ? 0 : Math.min(0, event.clientY - rect.top - head) + Math.max(0, event.clientY - rect.top - el.clientHeight),
    );
    const found = under({ clientX: Math.max(event.clientX, rect.left + lead), clientY: Math.min(Math.max(event.clientY, rect.top + head), rect.top + head + Math.max(1, high - 1)) });
    if (!found) return;
    const to = held.zone === "row" ? { line: found.at.line, col: last.col } : held.zone === "col" ? { line: last.line, col: found.at.col } : found.at;
    if (pick && (pick.to.line !== to.line || pick.to.col !== to.col)) setPick({ from: pick.from, to });
  };

  const keys = (event: KeyboardEvent) => {
    if (rows === 0 || cols === 0) return;
    const primary = event.ctrlKey || event.metaKey;
    const key = event.key.toLowerCase();
    if (primary && !event.altKey && !event.shiftKey && key === "a") {
      event.preventDefault();
      return setPick({ from: { line: 0, col: 0 }, to: last });
    }
    if (primary && !event.altKey && !event.shiftKey && key === "c") {
      const out = getSelection()?.toString() ? "" : outText();
      if (!out) return;
      event.preventDefault();
      return copy(out);
    }
    if (primary || event.altKey) return;
    if (event.key === "Escape" && pick) {
      event.stopPropagation();
      return setPick(null);
    }
    const page = Math.max(1, Math.floor((view.height - head - frozenHigh) / head) - 1);
    const step: Record<string, [number, number]> = {
      ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1], PageUp: [-page, 0], PageDown: [page, 0], Home: [0, -cols], End: [0, cols],
    };
    const by = step[event.key];
    if (!by) return;
    event.preventDefault();
    // 选中一块时从那一头接着走；合并的格子从它的边上出去
    const from = pick ? pick.to : { line: 0, col: 0 };
    const edge = pick && !event.shiftKey ? blockOf(from, from, merges) : { top: from.line, bottom: from.line, left: from.col, right: from.col };
    const move = (at: number, delta: number, count: number, edges: Float64Array) => {
      let to = Math.min(count - 1, Math.max(0, at + delta));
      // 跳过隐藏的
      while (delta && edges[to] === edges[to + 1] && to + Math.sign(delta) >= 0 && to + Math.sign(delta) < count) to += Math.sign(delta);
      return to;
    };
    const to = pick
      ? { line: move(by[0] > 0 ? edge.bottom : edge.top, by[0], rows, rowsAt), col: move(by[1] > 0 ? edge.right : edge.left, by[1], cols, colsAt) }
      : from;
    setPick({ from: event.shiftKey && pick ? pick.from : to, to });
    reveal(to);
  };

  // ---------- 画 ----------

  const cell = (line: number, col: number, width: number, height: number): ComponentChildren => {
    const value = text(line, col);
    const style = styleAt(line, col);
    const mark = props.now?.line === line && props.now.col === col ? "now" : props.hits.has(`${line}:${col}`) ? "hit" : "";
    if (!value && !style?.fill && !mark && !owner[line * cols + col]) return null;
    const right = !look && isNumber(value);
    // 放不下的字往右边的空格子里伸（数不伸）
    let reach = width;
    if (!style?.number && !style?.wrap && !right && (!style?.align || style.align === "left") && !owner[line * cols + col]) {
      for (let next = col + 1; next < Math.min(cols, col + REACH) && empty(line, next) && (next < frozenCols) === (col < frozenCols); next++) reach = colsAt[next + 1] - colsAt[col];
    }
    const css = dress[(look?.cells?.[line]?.[col] ?? 0) - 1];
    return (
      <div
        key={`${line}:${col}`}
        class={`xc ${right ? "n" : ""} ${sheet.head && line === 0 ? "head" : ""} ${owner[line * cols + col] ? "wide" : ""} ${mark}`}
        style={{ ...css, left: `${colsAt[col]}px`, top: `${rowsAt[line]}px`, width: `${width}px`, height: `${height}px` }}
        onMouseEnter={({ currentTarget }) => {
          const inner = currentTarget.firstElementChild;
          currentTarget.title = inner && (inner.scrollWidth > inner.clientWidth || inner.scrollHeight > currentTarget.clientHeight + 2) ? value : "";
        }}
      >
        <span class={style?.wrap ? "wrap" : ""} style={{ maxWidth: `${reach - 10}px` }}>
          {style?.wrap ? value : oneLine(value)}
        </span>
      </div>
    );
  };

  /** 一块：看得见的格子、格线、合并的、选中的框。`dx`、`dy` 是滚走了多少。 */
  const pane = (key: string, frame: { left: number; top: number; width: number; height: number }, dx: number, dy: number, limits: Block) => {
    if (frame.width <= 0 || frame.height <= 0) return null;
    const [firstRow, endRow] = span(rowsAt, dy, dy + frame.height);
    const [firstCol, endCol] = span(colsAt, dx, dx + frame.width);
    const [top, bottom] = [Math.max(limits.top, firstRow - SPARE), Math.min(limits.bottom + 1, endRow + SPARE)];
    const [left, right] = [Math.max(limits.left, firstCol - SPARE), Math.min(limits.right + 1, endCol + SPARE)];
    const [x, y, w, h] = [colsAt[left], rowsAt[top], colsAt[right] - colsAt[left], rowsAt[bottom] - rowsAt[top]];
    const out: ComponentChildren[] = [];
    for (let line = top; line < bottom; line++) {
      if (rowsAt[line] !== rowsAt[line + 1]) out.push(<i key={`r${line}`} class="xl" style={{ left: `${x}px`, top: `${rowsAt[line + 1] - 1}px`, width: `${w}px`, height: "1px" }} />);
    }
    for (let col = left; col < right; col++) {
      if (colsAt[col] !== colsAt[col + 1]) out.push(<i key={`c${col}`} class="xl" style={{ left: `${colsAt[col + 1] - 1}px`, top: `${y}px`, width: "1px", height: `${h}px` }} />);
    }
    for (let line = top; line < bottom; line++) {
      if (rowsAt[line] === rowsAt[line + 1]) continue;
      // 左边看不见的长文字可能伸进来
      let from = left;
      if (empty(line, left)) for (let col = left - 1; col >= Math.max(limits.left, left - REACH); col--) if (!empty(line, col)) { if (!owner[line * cols + col]) from = col; break; }
      for (let col = from; col < right; col++) {
        if (colsAt[col] === colsAt[col + 1] || owner[line * cols + col]) continue;
        out.push(cell(line, col, colsAt[col + 1] - colsAt[col], rowsAt[line + 1] - rowsAt[line]));
      }
    }
    const seen = { top, left, bottom: bottom - 1, right: right - 1 };
    for (const one of merges) {
      if (!cross(seen, one)) continue;
      const [width, height] = [colsAt[Math.min(cols, one.col + one.cols)] - colsAt[one.col], rowsAt[Math.min(rows, one.row + one.rows)] - rowsAt[one.row]];
      if (width > 0 && height > 0) out.push(cell(one.row, one.col, width, height));
    }
    if (block && cross(seen, { row: block.top, col: block.left, rows: block.bottom - block.top + 1, cols: block.right - block.left + 1 })) {
      const rect = { left: `${colsAt[block.left] - 1}px`, top: `${rowsAt[block.top] - 1}px`, width: `${colsAt[block.right + 1] - colsAt[block.left] + 1}px`, height: `${rowsAt[block.bottom + 1] - rowsAt[block.top] + 1}px` };
      out.push(<div key="sel" class={`xsel ${one ? "one" : ""}`} style={rect} />);
    }
    return (
      <div key={key} class="xp" style={{ left: `${frame.left}px`, top: `${frame.top}px`, width: `${frame.width}px`, height: `${frame.height}px` }}>
        <div style={{ transform: `translate(${-dx}px, ${-dy}px)` }}>{out}</div>
      </div>
    );
  };
  /** 行号、列名的一段。 */
  const names = (key: string, across: boolean, frame: { left: number; top: number; width: number; height: number }, gone: number, from: number, to: number) => {
    const edges = across ? colsAt : rowsAt;
    const [first, end] = span(edges, gone, gone + (across ? frame.width : frame.height));
    const out: ComponentChildren[] = [];
    for (let at = Math.max(from, first); at < Math.min(to, end); at++) {
      if (edges[at] === edges[at + 1]) continue;
      const on = !!block && (across ? at >= block.left && at <= block.right : at >= block.top && at <= block.bottom);
      const place = across ? { left: `${edges[at]}px`, top: "0", width: `${edges[at + 1] - edges[at]}px`, height: `${head}px` } : { left: "0", top: `${edges[at]}px`, width: `${lead}px`, height: `${edges[at + 1] - edges[at]}px` };
      out.push(<b key={at} class={on ? "on" : ""} style={place}>{across ? columns[at].name : at + 1}</b>);
    }
    return (
      <div key={key} class={`xp xh ${across ? "" : "rn"}`} style={{ left: `${frame.left}px`, top: `${frame.top}px`, width: `${frame.width}px`, height: `${frame.height}px` }}>
        <div style={{ transform: across ? `translateX(${-gone}px)` : `translateY(${-gone}px)` }}>{out}</div>
      </div>
    );
  };

  const draw = () => {
    const [roomWide, roomHigh] = [view.width - lead - frozenWide, view.height - head - frozenHigh];
    const [w, h] = [Math.min(roomWide, wide - frozenWide - view.left), Math.min(roomHigh, high - frozenHigh - view.top)];
    const [dx, dy] = [frozenWide + view.left, frozenHigh + view.top];
    const [x, y] = [lead + frozenWide, head + frozenHigh];
    const all = { top: 0, left: 0, bottom: rows - 1, right: cols - 1 };
    return (
      <>
        {pane("body", { left: x, top: y, width: w, height: h }, dx, dy, { ...all, top: frozenRows, left: frozenCols })}
        {frozenRows > 0 && pane("top", { left: x, top: head, width: w, height: frozenHigh }, dx, 0, { ...all, bottom: frozenRows - 1, left: frozenCols })}
        {frozenCols > 0 && pane("left", { left: lead, top: y, width: frozenWide, height: h }, 0, dy, { ...all, top: frozenRows, right: frozenCols - 1 })}
        {frozenRows > 0 && frozenCols > 0 && pane("both", { left: lead, top: head, width: frozenWide, height: frozenHigh }, 0, 0, { ...all, bottom: frozenRows - 1, right: frozenCols - 1 })}
        {names("cols", true, { left: x, top: 0, width: w, height: head }, dx, frozenCols, cols)}
        {frozenCols > 0 && names("fcols", true, { left: lead, top: 0, width: frozenWide, height: head }, 0, 0, frozenCols)}
        {names("rows", false, { left: 0, top: y, width: lead, height: h }, dy, frozenRows, rows)}
        {frozenRows > 0 && names("frows", false, { left: 0, top: head, width: lead, height: frozenHigh }, 0, 0, frozenRows)}
        <div class="xp xh" style={{ left: "0", top: "0", width: `${lead}px`, height: `${head}px` }}>
          <b style={{ left: "0", top: "0", width: `${lead}px`, height: `${head}px` }} />
        </div>
        {frozenRows > 0 && <i class="xl far" style={{ left: "0", top: `${y - 1}px`, width: `${lead + frozenWide + Math.max(0, w)}px`, height: "1px" }} />}
        {frozenCols > 0 && <i class="xl far" style={{ left: `${x - 1}px`, top: "0", width: "1px", height: `${head + frozenHigh + Math.max(0, h)}px` }} />}
        {props.tail && (
          <div class="xt" style={{ top: `${head + high - view.top}px`, height: `${head}px` }}>
            {props.tail}
          </div>
        )}
      </>
    );
  };

  return (
    <div
      class="xg"
      ref={box}
      tabIndex={0}
      role="grid"
      aria-rowcount={rows + 1}
      aria-colcount={cols + 1}
      onScroll={track}
      onKeyDown={keys}
      onPointerDown={press}
      onPointerMove={slide}
      onPointerUp={() => (drag.current = null)}
      onPointerCancel={() => (drag.current = null)}
      onContextMenu={(event) => {
        const found = rows ? under(event) : null;
        if (!found) return;
        // 点在选中的一块里：就复制它
        const { at } = found;
        const inside = !!block && at.line >= block.top && at.line <= block.bottom && at.col >= block.left && at.col <= block.right;
        const next = inside ? pick! : picked(found);
        if (!inside) setPick(next);
        const area = blockOf(next.from, next.to, merges);
        const out = () => (inside ? outText() : found.zone === "cell" ? text(area.top, area.left) : copied(area, text, hiddenAt));
        menu(event, [{ text: t("复制"), icon: "copy", disabled: !out(), run: () => copy(out()) }]);
      }}
    >
      {rows === 0 || cols === 0 ? (
        <div class="sg-none">{props.none}</div>
      ) : (
        <div style={{ width: `${lead + wide}px`, height: `${head + high + tailHigh}px` }}>
          <div class="xv" style={{ width: `${view.width}px`, height: `${view.height}px` }}>
            {sized && view.width > 0 && draw()}
          </div>
        </div>
      )}
    </div>
  );
}
