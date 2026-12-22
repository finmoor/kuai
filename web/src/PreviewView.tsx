// 插件转出来的预览（同电脑版 preview.rs、sheet_grid.rs）：Word、PowerPoint 转的 Markdown 和 Markdown 预览同一套
// 排版；Excel 是表格，工作表在底部切换；纯文字原样；网页放进隔离的框，不联网、不跑脚本。
//
// 表格只画看得见的格子。列宽照这一列最宽的一格量（哪一格由核心挑），超过 COL_MAX 的截断、停上去看全文。
import type { ComponentChildren, RefObject } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { signal } from "@preact/signals";
import { pickSheet, type Doc, type Shown } from "./filesState";
import { FindBar, markRanges, type Find } from "./GitFind";
import { t } from "./i18n";
import { menu } from "./ui";

const ROW = 26;
const COL_MAX = 320;
const COL_MIN = 48;
/** 看得见的上下、左右再多画几格，滚的时候不露白 */
const SPARE = 6;
/** 最多记这么多处匹配（同 fr_core::diff_find） */
const MAX_HITS = 5000;

const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** Ctrl+F 请哪一份预览打开查找条（加一次一次）。 */
const asked = signal<{ shown: Shown; turn: number } | null>(null);

/** 打开查找条；纯文字、网页没有（用浏览器自己的）。 */
export function askFind(shown: Shown): boolean {
  if (shown.data.format !== "markdown" && shown.data.format !== "sheets") return false;
  asked.value = { shown, turn: (asked.value?.turn ?? 0) + 1 };
  return true;
}

export function PreviewView(props: { doc: Doc; shown: Shown; rendered: (text: string, box: RefObject<HTMLDivElement | null>) => ComponentChildren }) {
  const { doc, shown } = props;
  const { data } = shown;
  if (data.format === "sheets") return <Sheets doc={doc} shown={shown} at={shown.sheet} />;
  if (data.format === "markdown") return <Markdown shown={shown} rendered={props.rendered} />;
  if (data.format === "html") return <iframe class="pv-html" sandbox="" referrerpolicy="no-referrer" srcdoc={isolated(data.text ?? "")} title={doc.path} />;
  return (
    <pre class="pv-text" tabIndex={0}>
      {data.text}
    </pre>
  );
}

/** 网页里写上不许联网（脚本由 `sandbox` 挡着）。 */
function isolated(html: string): string {
  return `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src data:">${html}`;
}

/** 查找条的状态；`search` 照字找出各处。`done`：关掉以后焦点放哪。 */
function useSearch<H>(shown: Shown, scope: string, search: (needle: string, matchCase: boolean) => H[], deps: unknown[], done: () => void): Find<H> & { turn: number } {
  const [open, setOpen] = useState(false);
  const [needle, setNeedle] = useState("");
  const [matchCase, setMatchCase] = useState(false);
  const [at, setAt] = useState<number | null>(null);
  const [turn, setTurn] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const hits = useMemo(() => (open && needle ? search(needle, matchCase) : []), [open, needle, matchCase, ...deps]);
  const pos = at === null || hits.length === 0 ? null : Math.min(at, hits.length - 1);
  const jump = (next: number | null) => {
    setAt(next);
    setTurn((old) => old + 1);
  };
  const show = () => {
    setOpen(true);
    queueMicrotask(() => {
      input.current?.focus();
      input.current?.select();
    });
  };
  // 打开这一页之前请的不算
  const seen = useRef(asked.peek()?.turn ?? 0);
  const ask = asked.value;
  useEffect(() => {
    if (!ask || ask.shown !== shown || ask.turn === seen.current) return;
    seen.current = ask.turn;
    show();
  }, [ask]);
  return {
    open,
    scope,
    placeholder: t("查找…"),
    needle,
    matchCase,
    hits,
    pos,
    turn,
    input,
    show,
    close: () => {
      setOpen(false);
      setAt(null);
      done();
    },
    type: (text) => {
      setNeedle(text);
      jump(text ? 0 : null);
    },
    toggleCase: () => {
      setMatchCase((old) => !old);
      jump(needle ? 0 : null);
    },
    step: (by) => {
      if (hits.length === 0) return;
      jump(pos === null ? (by > 0 ? 0 : hits.length - 1) : (pos + by + hits.length) % hits.length);
    },
  };
}

// ---------- Markdown ----------

const BLOCKS = "p,li,h1,h2,h3,h4,h5,h6,td,th,pre,blockquote";

/** 排好的字里有 `needle` 的各处。一段里跨着粗体、斜体的也找得到，跨段的不算。 */
function rangesOf(box: HTMLElement | null, needle: string, matchCase: boolean): Range[] {
  if (!box) return [];
  const fold = (text: string) => (matchCase ? text : text.toLowerCase());
  const want = fold(needle);
  const out: Range[] = [];
  let nodes: Text[] = [];
  let block: Element | null = null;
  const flush = () => {
    const whole = nodes.map((node) => node.data).join("");
    const hay = fold(whole);
    // 小写以后长短变了的（个别语言的字）位置对不上，这一段不找
    if (hay.length === whole.length) {
      for (let at = hay.indexOf(want); at >= 0 && out.length < MAX_HITS; at = hay.indexOf(want, at + want.length)) {
        const range = document.createRange();
        let from = 0;
        for (const node of nodes) {
          const to = from + node.length;
          if (at >= from && at < to) range.setStart(node, at - from);
          if (at + want.length > from && at + want.length <= to) range.setEnd(node, at + want.length - from);
          from = to;
        }
        out.push(range);
      }
    }
    nodes = [];
  };
  const walker = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    const own = node.parentElement?.closest(BLOCKS) ?? null;
    if (own !== block) flush();
    block = own;
    nodes.push(node);
  }
  flush();
  return out;
}

function Markdown(props: { shown: Shown; rendered: (text: string, box: RefObject<HTMLDivElement | null>) => ComponentChildren }) {
  const { shown } = props;
  const text = shown.data.text ?? "";
  const box = useRef<HTMLDivElement>(null);
  const key = useRef({});
  const find = useSearch<Range>(shown, "", (needle, matchCase) => rangesOf(box.current, needle, matchCase), [text], () => {});
  useEffect(() => {
    const now = find.pos !== null ? find.hits[find.pos] : undefined;
    markRanges(
      key.current,
      find.hits.filter((hit) => hit !== now),
      now ? [now] : [],
    );
    return () => markRanges(key.current, [], []);
  }, [find.hits, find.pos]);
  useEffect(() => {
    const now = find.pos !== null ? find.hits[find.pos] : undefined;
    now?.startContainer.parentElement?.scrollIntoView({ block: "center" });
  }, [find.turn]);
  return (
    <div class="pv">
      <FindBar find={find} />
      {props.rendered(text, box)}
    </div>
  );
}

// ---------- 表格 ----------

const isNumber = (text: string) => /^\s*[-+]?(\d+\.?\d*|\.\d+)(e[-+]?\d+)?\s*$/i.test(text);
const oneLine = (text: string) => text.replace(/\r\n|[\r\n\t]/g, " ");

interface Cell {
  row: number;
  col: number;
}

function Sheets(props: { doc: Doc; shown: Shown; at: number }) {
  const { doc, shown, at } = props;
  const sheet = shown.data.sheets?.[at];
  const layout = shown.layout.sheets[at];
  const rows = sheet?.rows ?? [];
  const names = shown.data.sheets ?? [];
  const grid = useRef<HTMLDivElement>(null);
  const [picked, setPicked] = useState<Cell | null>(null);
  const [view, setView] = useState({ top: 0, left: 0, width: 0, height: 0 });
  const [widths, setWidths] = useState<number[]>([]);
  const find = useSearch<Cell>(
    shown,
    names.length > 1 ? t("仅查找此工作表") : "",
    (needle, matchCase) => {
      const want = matchCase ? needle : needle.toLowerCase();
      const out: Cell[] = [];
      for (let row = 0; row < rows.length; row++) {
        for (let col = 0; col < rows[row].length; col++) {
          const text = matchCase ? rows[row][col] : rows[row][col].toLowerCase();
          if (!text.includes(want)) continue;
          out.push({ row, col });
          if (out.length >= MAX_HITS) return out;
        }
      }
      return out;
    },
    [rows],
    () => grid.current?.focus(),
  );
  const hits = useMemo(() => new Set(find.hits.map((hit) => `${hit.row}:${hit.col}`)), [find.hits]);

  // 列宽：第一个是行号那一列。头一行是粗的，都照粗的量
  const measure = () => {
    const box = grid.current;
    if (!box) return;
    const style = getComputedStyle(box);
    const pen = document.createElement("canvas").getContext("2d");
    if (!pen) return;
    pen.font = `600 ${style.fontSize} ${style.fontFamily}`;
    const fit = (text: string) => Math.ceil(pen.measureText(text).width) + 22;
    setWidths([
      Math.max(46, fit(String(rows.length))),
      ...(layout?.columns ?? []).map((column) => Math.min(COL_MAX, Math.max(COL_MIN, fit(column.widest), fit(column.name)))),
    ]);
  };
  useLayoutEffect(measure, [layout]);
  const look = () => {
    const box = grid.current;
    if (box) setView({ top: box.scrollTop, left: box.scrollLeft, width: box.clientWidth, height: box.clientHeight });
  };
  useLayoutEffect(() => {
    const box = grid.current;
    if (!box) return;
    // 换了一张：从头看起
    box.scrollTo(0, 0);
    setPicked(null);
    look();
    const watch = new ResizeObserver(() => {
      look();
      // 界面字号、字体换了
      measure();
    });
    watch.observe(box);
    return () => watch.disconnect();
  }, [layout]);

  // 各列从哪开始（不算行号那一列），最后一个是总宽
  const starts = useMemo(() => {
    const out = [0];
    for (const width of widths.slice(1)) out.push(out[out.length - 1] + width);
    return out;
  }, [widths]);
  const lead = widths[0] ?? 46;
  const cols = widths.length > 0 ? widths.length - 1 : 0;

  /** 选中一格，滚到看得见。 */
  const pick = (cell: Cell, center = false) => {
    setPicked(cell);
    const box = grid.current;
    if (!box) return;
    const [top, bottom] = [cell.row * ROW, (cell.row + 1) * ROW];
    const room = box.clientHeight - ROW;
    if (top < box.scrollTop || bottom > box.scrollTop + room) {
      if (center) box.scrollTop = top - (room - ROW) / 2;
      else box.scrollTop = top < box.scrollTop ? top : bottom - room;
    }
    const [left, right] = [starts[cell.col] ?? 0, starts[cell.col + 1] ?? 0];
    const wide = box.clientWidth - lead;
    if (left < box.scrollLeft) box.scrollLeft = left;
    else if (right > box.scrollLeft + wide) box.scrollLeft = right - wide;
  };
  useEffect(() => {
    if (find.pos !== null && find.hits[find.pos]) pick(find.hits[find.pos], true);
  }, [find.turn, find.hits]);

  const text = (cell: Cell) => rows[cell.row]?.[cell.col] ?? "";
  const keys = (event: KeyboardEvent) => {
    const primary = event.ctrlKey || event.metaKey;
    if (primary && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "c") {
      if (picked && text(picked)) {
        event.preventDefault();
        copy(text(picked));
      }
      return;
    }
    if (primary || event.altKey || rows.length === 0 || cols === 0) return;
    const page = Math.max(1, Math.floor(view.height / ROW) - 2);
    const now = picked ?? { row: 0, col: 0 };
    const to = { ...now };
    if (event.key === "ArrowUp") to.row -= 1;
    else if (event.key === "ArrowDown") to.row += 1;
    else if (event.key === "ArrowLeft") to.col -= 1;
    else if (event.key === "ArrowRight") to.col += 1;
    else if (event.key === "Home") to.col = 0;
    else if (event.key === "End") to.col = cols - 1;
    else if (event.key === "PageUp") to.row -= page;
    else if (event.key === "PageDown") to.row += page;
    else if (event.key === "Escape" && picked) return setPicked(null);
    else return;
    event.preventDefault();
    if (!picked) return pick(now);
    pick({ row: Math.min(rows.length - 1, Math.max(0, to.row)), col: Math.min(cols - 1, Math.max(0, to.col)) });
  };

  const firstRow = Math.max(0, Math.floor(view.top / ROW) - SPARE);
  const lastRow = Math.min(rows.length, Math.ceil((view.top + view.height) / ROW) + SPARE);
  let firstCol = 0;
  while (firstCol < cols && starts[firstCol + 1] <= view.left) firstCol++;
  let lastCol = firstCol;
  while (lastCol < cols && starts[lastCol] < view.left + view.width) lastCol++;
  const shownCols: number[] = [];
  for (let col = firstCol; col < lastCol; col++) shownCols.push(col);
  const shownRows: number[] = [];
  for (let row = firstRow; row < lastRow; row++) shownRows.push(row);
  const total = lead + (starts[cols] ?? 0);
  const current = find.pos !== null ? find.hits[find.pos] : undefined;

  return (
    <div class="pv">
      <FindBar find={find} />
      <div class="sg" ref={grid} tabIndex={0} role="grid" aria-rowcount={rows.length + 1} aria-colcount={cols + 1} onScroll={look} onKeyDown={keys}>
        {rows.length === 0 ? (
          <div class="sg-none">{layout?.tail || t("此工作表为空")}</div>
        ) : (
          <div class="sg-in" style={{ width: `${total}px`, height: `${(rows.length + 1 + (layout?.tail ? 1 : 0)) * ROW}px` }}>
            <div class="sg-r sg-h" role="row" style={{ width: `${total}px` }}>
              <span class="rn" style={{ width: `${lead}px` }} />
              <span class="gap" style={{ width: `${starts[firstCol] ?? 0}px` }} />
              {shownCols.map((col) => (
                <span key={col} role="columnheader" style={{ width: `${widths[col + 1]}px` }}>
                  {layout?.columns[col].name}
                </span>
              ))}
            </div>
            {shownRows.map((row) => (
              <div key={row} class={`sg-r ${row === 0 ? "first" : ""}`} role="row" aria-rowindex={row + 2} style={{ top: `${(row + 1) * ROW}px` }}>
                <span class="rn" style={{ width: `${lead}px` }} onClick={() => pick({ row, col: 0 })}>
                  {row + 1}
                </span>
                <span class="gap" style={{ width: `${starts[firstCol] ?? 0}px` }} />
                {shownCols.map((col) => {
                  const value = rows[row][col] ?? "";
                  const now = current?.row === row && current.col === col;
                  const mark = now ? "now" : hits.has(`${row}:${col}`) ? "hit" : "";
                  const on = picked?.row === row && picked.col === col;
                  return (
                    <span
                      key={col}
                      role="gridcell"
                      aria-selected={on}
                      class={`c ${isNumber(value) ? "n" : ""} ${mark} ${on ? "sel" : ""}`}
                      style={{ width: `${widths[col + 1]}px` }}
                      onMouseEnter={(event) => {
                        // 截断了的停上去看全文
                        const el = event.currentTarget;
                        el.title = el.scrollWidth > el.clientWidth ? value : "";
                      }}
                      onClick={() => pick({ row, col })}
                      onContextMenu={(event) => {
                        pick({ row, col });
                        menu(event, [{ text: t("复制"), icon: "copy", disabled: !value, run: () => copy(value) }]);
                      }}
                    >
                      {oneLine(value)}
                    </span>
                  );
                })}
              </div>
            ))}
            {layout?.tail && (
              <div class="sg-tail" style={{ top: `${(rows.length + 1) * ROW}px` }}>
                <span>{layout.tail}</span>
              </div>
            )}
          </div>
        )}
      </div>
      <div class="sg-tabs" role="tablist">
        {names.map((one, index) => (
          <button key={index} role="tab" aria-selected={index === at} class={index === at ? "on" : ""} title={one.name} onClick={() => pickSheet(doc, index)}>
            {one.name}
          </button>
        ))}
      </div>
    </div>
  );
}
