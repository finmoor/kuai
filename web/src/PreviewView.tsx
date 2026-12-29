// 插件转出来的预览（同电脑版 preview.rs、sheet_grid.rs）：Word、PowerPoint 转的 Markdown 和 Markdown 预览同一套
// 排版；Excel 是表格，工作表在底部切换；纯文字原样；网页放进隔离的框，不联网、不跑脚本。
import type { ComponentChildren, RefObject } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { signal } from "@preact/signals";
import type { Shown } from "./filesState";
import { FindBar, markRanges, type Find } from "./GitFind";
import { Grid, type At, type GridColumn, type GridHandle } from "./Grid";
import { t } from "./i18n";

/** 最多记这么多处匹配（同 fr_core::diff_find） */
export const MAX_HITS = 5000;

/** Ctrl+F 请哪一份预览打开查找条（加一次一次）。 */
const asked = signal<{ shown: Shown; turn: number } | null>(null);

/** 打开查找条；纯文字、网页没有（用浏览器自己的）。 */
export function askFind(shown: Shown): boolean {
  if (shown.data.format !== "markdown" && shown.data.format !== "sheets") return false;
  asked.value = { shown, turn: (asked.value?.turn ?? 0) + 1 };
  return true;
}

export function PreviewView(props: {
  path: string;
  shown: Shown;
  onSheet: (at: number) => void;
  rendered: (text: string, box: RefObject<HTMLDivElement | null>) => ComponentChildren;
}) {
  const { shown } = props;
  const { data } = shown;
  if (data.format === "sheets") return <Sheets shown={shown} at={shown.sheet} onSheet={props.onSheet} />;
  if (data.format === "markdown") return <Markdown shown={shown} rendered={props.rendered} />;
  if (data.format === "html") return <iframe class="pv-html" sandbox="" referrerpolicy="no-referrer" srcdoc={isolated(data.text ?? "")} aria-label={props.path} />;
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

/** 查找条的状态；`search` 照字找出各处。`shown`：[`askFind`] 请的是哪一份；`done`：关掉以后焦点放哪。 */
export function useSearch<H>(shown: Shown | null, scope: string, search: (needle: string, matchCase: boolean) => H[], deps: unknown[], done: () => void): Find<H> & { turn: number } {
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

/** 一张表里有 `needle` 的各格。 */
function cellsWith(rows: string[][], needle: string, matchCase: boolean): At[] {
  const want = matchCase ? needle : needle.toLowerCase();
  const out: At[] = [];
  for (let line = 0; line < rows.length; line++) {
    for (let col = 0; col < rows[line].length; col++) {
      const text = matchCase ? rows[line][col] : rows[line][col].toLowerCase();
      if (!text.includes(want)) continue;
      out.push({ line, col });
      if (out.length >= MAX_HITS) return out;
    }
  }
  return out;
}

function Sheets(props: { shown: Shown; at: number; onSheet: (at: number) => void }) {
  const { shown, at } = props;
  const sheet = shown.data.sheets?.[at];
  const layout = shown.layout.sheets[at];
  const rows = sheet?.rows ?? [];
  const names = shown.data.sheets ?? [];
  const grid = useRef<GridHandle>(null);
  const [picked, setPicked] = useState<At | null>(null);
  useEffect(() => setPicked(null), [layout]);
  const find = useSearch<At>(
    shown,
    names.length > 1 ? t("仅查找此工作表") : "",
    (needle, matchCase) => cellsWith(rows, needle, matchCase),
    [rows],
    () => grid.current?.focus(),
  );
  const hits = useMemo(() => new Set(find.hits.map((hit) => `${hit.line}:${hit.col}`)), [find.hits]);
  const now = find.pos !== null ? find.hits[find.pos] : undefined;
  useEffect(() => {
    if (!now) return;
    setPicked(now);
    grid.current?.reveal(now, true);
  }, [find.turn, find.hits]);
  const columns = useMemo<GridColumn[]>(() => (layout?.columns ?? []).map((column) => ({ name: column.name, fit: [column.widest] })), [layout]);
  return (
    <div class="pv">
      <FindBar find={find} />
      <Grid
        of={layout}
        handle={grid}
        columns={columns}
        nums={[rows.length]}
        count={rows.length}
        // 头一行是列名：留在上面不跟着滚
        fixed={sheet?.head ? 1 : 0}
        tail={layout?.tail}
        none={layout?.tail || t("此工作表为空")}
        picked={picked}
        onPick={setPicked}
        line={(line) => ({
          nums: [line + 1],
          cell: (col) => ({
            text: rows[line][col] ?? "",
            class: now?.line === line && now.col === col ? "now" : hits.has(`${line}:${col}`) ? "hit" : "",
          }),
        })}
      />
      {(names.length > 1 || names[0]?.name) && (
        <div class="sg-tabs" role="tablist">
          {names.map((one, index) => (
            <button key={index} role="tab" aria-selected={index === at} class={index === at ? "on" : ""} title={one.name} onClick={() => props.onSheet(index)}>
              <span>{one.name}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
