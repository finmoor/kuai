// 表格（同电脑版 sheet_grid.rs）：文件预览里的工作表、看改动时两版合在一起的表格都用它。只画看得见的格子。
// 列宽照这一列最宽的一格量（哪一格由核心挑），超过 COL_MAX 的截断、停上去看全文。
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t } from "./i18n";
import { menu, type MenuEntry } from "./ui";

export const ROW = 26;
const COL_MAX = 320;
const COL_MIN = 48;
/** 看得见的上下、左右再多画几格，滚的时候不露白 */
const SPARE = 6;
/** 旧值、新值写在一格里时中间空多少 */
const GAP = 7;

export const isNumber = (text: string) => /^\s*[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d+)?\s*$/i.test(text);
export const oneLine = (text: string) => text.replace(/\r\n|[\r\n\t]/g, " ");
export const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 一格：第几行（画着的行里）、第几列。 */
export interface At {
  line: number;
  col: number;
}

export interface GridColumn {
  name: string;
  /** 照这几句里最宽的量；两个字的一句是旧值、新值写在一格里 */
  fit: (string | [string, string])[];
  class?: string;
}

export interface GridCell {
  /** 复制的、停上去看的 */
  text: string;
  /** 不照 `text` 画的 */
  node?: ComponentChildren;
  title?: string;
  number?: boolean;
  class?: string;
  /** 右键菜单；不给的是「复制」 */
  menu?: MenuEntry[];
}

/** 一行：行号（几列行号就几个）和各格；或折起来的一段，点了展开。 */
export type GridLine = { nums: (number | string)[]; class?: string; cell: (col: number) => GridCell } | { fold: string; open: () => void };

export interface GridHandle {
  /** 滚到看得见 */
  reveal(at: At, center?: boolean): void;
  scrollTo(top: number, left: number): void;
  focus(): void;
}

export function Grid(props: {
  columns: GridColumn[];
  /** 每列行号里最长的，量宽用 */
  nums: (number | string)[];
  count: number;
  line: (line: number) => GridLine;
  /** 头几行粘在上面，不跟着滚 */
  fixed?: number;
  /** 表尾那一行：没给全的说明 */
  tail?: string;
  /** 一行也没有时写什么 */
  none?: string;
  picked: At | null;
  onPick: (at: At | null) => void;
  handle?: { current: GridHandle | null };
  onScroll?: (top: number, left: number) => void;
  /** 换了一张：从头看起 */
  of: unknown;
}) {
  const { columns, count, picked } = props;
  const fixed = Math.min(props.fixed ?? 0, count);
  const box = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, left: 0, width: 0, height: 0 });
  const [widths, setWidths] = useState<{ nums: number[]; cols: number[] }>({ nums: [], cols: [] });

  // 列名是粗的，都照粗的量
  const measure = () => {
    const el = box.current;
    if (!el) return;
    const style = getComputedStyle(el);
    const pen = document.createElement("canvas").getContext("2d");
    if (!pen) return;
    pen.font = `600 ${style.fontSize} ${style.fontFamily}`;
    // 格子里的数字一样宽，照 0 量
    const long = (text: string) => pen.measureText(text.replace(/\d/g, "0")).width;
    const fit = (one: string | [string, string]) => Math.ceil(typeof one === "string" ? long(one) : long(one[0]) + GAP + long(one[1])) + 23;
    const least = props.nums.length > 1 ? 40 : 46;
    setWidths({
      nums: props.nums.map((one) => Math.max(least, fit(String(one)))),
      cols: columns.map((column) => Math.min(COL_MAX, Math.max(COL_MIN, ...[column.name, ...column.fit].map(fit)))),
    });
  };
  useLayoutEffect(measure, [columns, props.nums.join()]);
  const look = () => {
    const el = box.current;
    if (el) setView({ top: el.scrollTop, left: el.scrollLeft, width: el.clientWidth, height: el.clientHeight });
  };
  // 界面字号、字体换了要重量：那时用的是现在这一版的列
  const again = useRef(measure);
  again.current = measure;
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.scrollTo(0, 0);
    look();
    const watch = new ResizeObserver(() => {
      look();
      again.current();
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [props.of]);

  // 各列从哪开始（不算行号），最后一个是总宽
  const starts = useMemo(() => {
    const out = [0];
    for (const width of widths.cols) out.push(out[out.length - 1] + width);
    return out;
  }, [widths]);
  const lead = widths.nums.reduce((sum, one) => sum + one, 0);
  const cols = widths.cols.length === columns.length ? columns.length : 0;

  const reveal = (at: At, center = false) => {
    const el = box.current;
    if (!el) return;
    const [top, bottom] = [(at.line - fixed) * ROW, (at.line + 1 - fixed) * ROW];
    const room = el.clientHeight - ROW * (1 + fixed);
    if (at.line >= fixed && (top < el.scrollTop || bottom > el.scrollTop + room)) {
      if (center) el.scrollTop = top - (room - ROW) / 2;
      else el.scrollTop = top < el.scrollTop ? top : bottom - room;
    }
    const [left, right] = [starts[at.col] ?? 0, starts[at.col + 1] ?? 0];
    const wide = el.clientWidth - lead;
    if (left < el.scrollLeft) el.scrollLeft = left;
    else if (right > el.scrollLeft + wide) el.scrollLeft = right - wide;
  };
  useEffect(() => {
    const handle = props.handle;
    if (!handle) return;
    handle.current = { reveal, scrollTo: (top, left) => box.current?.scrollTo(left, top), focus: () => box.current?.focus({ preventScroll: true }) };
    return () => {
      handle.current = null;
    };
  });

  const pick = (at: At | null) => {
    props.onPick(at);
    if (at) reveal(at);
  };
  const cellAt = (at: At): GridCell | null => {
    const line = at.line < count ? props.line(at.line) : null;
    return line && !("fold" in line) ? line.cell(at.col) : null;
  };
  const keys = (event: KeyboardEvent) => {
    const primary = event.ctrlKey || event.metaKey;
    if (primary && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "c") {
      const text = picked && !getSelection()?.toString() ? cellAt(picked)?.text : "";
      if (text) {
        event.preventDefault();
        copy(text);
      }
      return;
    }
    if (primary || event.altKey || count === 0 || cols === 0) return;
    if (event.key === "Enter" && picked) {
      const line = props.line(picked.line);
      if ("fold" in line) {
        event.preventDefault();
        line.open();
      }
      return;
    }
    const page = Math.max(1, Math.floor(view.height / ROW) - 2);
    const now = picked ?? { line: 0, col: 0 };
    const to = { ...now };
    if (event.key === "ArrowUp") to.line -= 1;
    else if (event.key === "ArrowDown") to.line += 1;
    else if (event.key === "ArrowLeft") to.col -= 1;
    else if (event.key === "ArrowRight") to.col += 1;
    else if (event.key === "Home") to.col = 0;
    else if (event.key === "End") to.col = cols - 1;
    else if (event.key === "PageUp") to.line -= page;
    else if (event.key === "PageDown") to.line += page;
    else if (event.key === "Escape" && picked) {
      event.stopPropagation();
      return pick(null);
    } else return;
    event.preventDefault();
    if (!picked) return pick(now);
    pick({ line: Math.min(count - 1, Math.max(0, to.line)), col: Math.min(cols - 1, Math.max(0, to.col)) });
  };

  const first = Math.max(fixed, Math.floor(view.top / ROW) - SPARE);
  const last = Math.min(count, Math.ceil((view.top + view.height) / ROW) + SPARE);
  let from = 0;
  while (from < cols && starts[from + 1] <= view.left) from++;
  let to = from;
  while (to < cols && starts[to] < view.left + view.width) to++;
  const shown: number[] = [];
  for (let col = from; col < to; col++) shown.push(col);
  const total = lead + (starts[cols] ?? 0);
  const gap = <span class="gap" style={{ width: `${starts[from] ?? 0}px` }} />;
  // 行号粘在左边：第二列接着第一列
  const number = (at: number, text: ComponentChildren, click?: () => void) => (
    <span key={`n${at}`} class="rn" style={{ width: `${widths.nums[at] ?? 46}px`, left: `${widths.nums.slice(0, at).reduce((sum, one) => sum + one, 0)}px` }} onClick={click}>
      {text}
    </span>
  );

  const draw = (at: number) => {
    const line = props.line(at);
    const style = at < fixed ? { width: `${total}px`, top: `${(at + 1) * ROW}px` } : { top: `${(at + 1) * ROW}px` };
    if ("fold" in line) {
      return (
        <button key={at} class={`sg-r sg-fold ${picked?.line === at ? "sel" : ""}`} style={{ ...style, width: `${total}px` }} tabIndex={-1} onClick={line.open}>
          <span>
            <Icon name="unfold" />
            {line.fold}
          </span>
        </button>
      );
    }
    return (
      <div key={at} class={`sg-r ${at < fixed ? "head" : ""} ${line.class ?? ""}`} role="row" aria-rowindex={at + 2} style={style}>
        {line.nums.map((one, index) => number(index, one, () => pick({ line: at, col: 0 })))}
        {gap}
        {shown.map((col) => {
          const cell = line.cell(col);
          const on = picked?.line === at && picked.col === col;
          return (
            <span
              key={col}
              role="gridcell"
              aria-selected={on}
              class={`c ${(cell.number ?? isNumber(cell.text)) ? "n" : ""} ${columns[col].class ?? ""} ${cell.class ?? ""} ${on ? "sel" : ""}`}
              style={{ width: `${widths.cols[col]}px` }}
              onMouseEnter={(event) => {
                // 截断了的停上去看全文
                const el = event.currentTarget;
                el.title = cell.title ?? (el.scrollWidth > el.clientWidth ? cell.text : "");
              }}
              onClick={() => pick({ line: at, col })}
              onContextMenu={(event) => {
                pick({ line: at, col });
                menu(event, cell.menu ?? [{ text: t("复制"), icon: "copy", disabled: !cell.text, run: () => copy(cell.text) }]);
              }}
            >
              {cell.node ?? oneLine(cell.text)}
            </span>
          );
        })}
      </div>
    );
  };
  const lines: number[] = [];
  for (let at = 0; at < fixed; at++) lines.push(at);
  for (let at = first; at < last; at++) lines.push(at);

  return (
    <div
      class="sg"
      ref={box}
      tabIndex={0}
      role="grid"
      aria-rowcount={count + 1}
      aria-colcount={cols + 1}
      onScroll={() => {
        look();
        if (box.current) props.onScroll?.(box.current.scrollTop, box.current.scrollLeft);
      }}
      onKeyDown={keys}
    >
      {count === 0 ? (
        <div class="sg-none">{props.none}</div>
      ) : (
        <div class="sg-in" style={{ width: `${total}px`, height: `${(count + 1 + (props.tail ? 1 : 0)) * ROW}px` }}>
          <div class="sg-r sg-h" role="row" style={{ width: `${total}px` }}>
            {props.nums.map((_, index) => number(index, null))}
            {gap}
            {shown.map((col) => (
              <span key={col} role="columnheader" class={columns[col].class} style={{ width: `${widths.cols[col]}px` }}>
                {columns[col].name}
              </span>
            ))}
          </div>
          {lines.map(draw)}
          {props.tail && (
            <div class="sg-tail" style={{ top: `${(count + 1) * ROW}px` }}>
              <span>{props.tail}</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
