// 插件转出来的预览（同电脑版 preview.rs、sheet_grid.rs）：PowerPoint 转的 Markdown 和 Markdown 预览同一套排版；
// Excel 是表格，工作表在底部切换；纯文字原样；网页（Word）放进隔离的框，不联网、不跑脚本。
import type { ComponentChildren, RefObject } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { signal } from "@preact/signals";
import type { Sheet, Shown } from "./filesState";
import { FindBar, markRanges, type Find } from "./GitFind";
import type { At } from "./Grid";
import { t, tf } from "./i18n";
import { useScrollNav, type Nav } from "./Outline";
import { SheetView, type SheetHandle } from "./SheetView";
import { light } from "./theme";

/** 最多记这么多处匹配（同 fr_core::diff_find） */
export const MAX_HITS = 5000;

/** Ctrl+F 请哪一份预览打开查找条（加一次一次）。 */
const asked = signal<{ shown: Shown; turn: number } | null>(null);

/** 打开查找条；纯文字没有（用浏览器自己的）。 */
export function askFind(shown: Shown): boolean {
  if (shown.data.format === "text") return false;
  asked.value = { shown, turn: (asked.value?.turn ?? 0) + 1 };
  return true;
}

export function PreviewView(props: {
  path: string;
  shown: Shown;
  onSheet: (at: number) => void;
  rendered: (text: string, box: RefObject<HTMLDivElement | null>) => ComponentChildren;
  /** 网页里的大纲 */
  nav?: Nav;
}) {
  const { shown } = props;
  const { data } = shown;
  if (data.format === "sheets") return <Sheets shown={shown} at={shown.sheet} onSheet={props.onSheet} />;
  if (data.format === "markdown") return <Markdown shown={shown} rendered={props.rendered} />;
  if (data.format === "html") return <Page shown={shown} path={props.path} nav={props.nav} />;
  return (
    <pre class="pv-text" tabIndex={0}>
      {data.text}
    </pre>
  );
}

/** 网页里写上不许联网（脚本由 `sandbox` 挡着），纸外面的底色、查找的颜色跟着界面。 */
function isolated(html: string): string {
  const root = getComputedStyle(document.documentElement);
  const color = (name: string) => root.getPropertyValue(name).trim();
  const style = `:root{--desk:color-mix(in srgb,${color("--fg")} 8%,${color("--bg")})}::highlight(kuai-find){background-color:rgb(255 196 0/.42)}::highlight(kuai-find-now){background-color:rgb(255 122 0/.6)}`;
  return `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src data:">${html}<style>${style}</style>`;
}

// ---------- 网页 ----------

/** 隔离的一页。`allow-same-origin` 只是让这边够得着它（滚到标题、查找），没有 `allow-scripts`，它自己的脚本不跑；链接
 *  在新标签页里打开。 */
function Page(props: { shown: Shown; path: string; nav?: Nav }) {
  const { shown, nav } = props;
  const html = shown.data.text ?? "";
  const frame = useRef<HTMLIFrameElement>(null);
  const [loaded, setLoaded] = useState(0);
  const isLight = light.value;
  const source = useMemo(() => isolated(html), [html, isLight]);
  const inside = () => frame.current?.contentDocument ?? null;
  const find = useSearch<Range>(shown, "", (needle, matchCase) => rangesOf(inside()?.body ?? null, needle, matchCase), [html, loaded], () => {});
  useEffect(() => {
    const now = find.pos !== null ? find.hits[find.pos] : undefined;
    // 高亮登记在框里那个窗口上
    const view = frame.current?.contentWindow as unknown as { CSS?: { highlights?: Map<string, unknown> }; Highlight?: new (...ranges: Range[]) => unknown } | null;
    const marks = view?.CSS?.highlights;
    if (!marks || !view?.Highlight) return;
    marks.set("kuai-find", new view.Highlight(...find.hits.filter((hit) => hit !== now)));
    marks.set("kuai-find-now", new view.Highlight(...(now ? [now] : [])));
  }, [find.hits, find.pos]);
  useEffect(() => {
    const now = find.pos !== null ? find.hits[find.pos] : undefined;
    now?.startContainer.parentElement?.scrollIntoView({ block: "center" });
  }, [find.turn]);
  useScrollNav(
    nav,
    () => inside()?.scrollingElement as HTMLElement | null,
    () => (nav?.rows ?? []).map((row) => inside()?.getElementById(row.id ?? "") ?? null),
    [loaded],
  );
  return (
    <div class="pv">
      <FindBar find={find} />
      <iframe
        ref={frame}
        class="pv-html"
        sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
        referrerpolicy="no-referrer"
        srcdoc={source}
        aria-label={props.path}
        onLoad={() => {
          setLoaded((old) => old + 1);
          forwardKeys(frame.current?.contentWindow ?? null);
        }}
      />
    </div>
  );
}

/** 焦点在框里时按的快捷键：它自己没用掉的交给这边。 */
export function forwardKeys(from: Window | null): void {
  from?.addEventListener("keydown", (key) => {
    if (key.defaultPrevented) return;
    const { code, ctrlKey, metaKey, altKey, shiftKey } = key;
    const again = new KeyboardEvent("keydown", { key: key.key, code, ctrlKey, metaKey, altKey, shiftKey, cancelable: true, bubbles: true });
    if (!document.body.dispatchEvent(again)) key.preventDefault();
  });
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
        const range = box.ownerDocument.createRange();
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
  const walker = box.ownerDocument.createTreeWalker(box, NodeFilter.SHOW_TEXT);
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

/** 一张表里显示的字有 `needle` 的各格。 */
function cellsWith(sheet: Sheet | undefined, needle: string, matchCase: boolean): At[] {
  const want = matchCase ? needle : needle.toLowerCase();
  const out: At[] = [];
  const rows = sheet?.rows ?? [];
  for (let line = 0; line < rows.length; line++) {
    for (let col = 0; col < rows[line].length; col++) {
      const shown = sheet?.look?.shown?.[line]?.[col] ?? rows[line][col];
      if (!(matchCase ? shown : shown.toLowerCase()).includes(want)) continue;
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
  const names = shown.data.sheets ?? [];
  const grid = useRef<SheetHandle>(null);
  const find = useSearch<At>(
    shown,
    names.length > 1 ? t("仅查找此工作表") : "",
    (needle, matchCase) => cellsWith(sheet, needle, matchCase),
    [sheet],
    () => grid.current?.focus(),
  );
  const hits = useMemo(() => new Set(find.hits.map((hit) => `${hit.line}:${hit.col}`)), [find.hits]);
  const now = find.pos !== null ? find.hits[find.pos] : undefined;
  useEffect(() => {
    if (now) grid.current?.reveal(now);
  }, [find.turn, find.hits]);
  return (
    <div class="pv">
      <FindBar find={find} />
      <SheetView
        sheet={sheet ?? EMPTY}
        rows={layout?.rows ?? 0}
        columns={layout?.columns ?? NONE}
        handle={grid}
        tail={layout?.tail}
        none={layout?.tail || t("此工作表为空")}
        hits={hits}
        now={now}
      />
      {(names.length > 1 || names[0]?.name) && (
        <div class="sg-tabs" role="tablist">
          {names.map((one, index) => (
            <button
              key={index}
              role="tab"
              aria-selected={index === at}
              class={`${index === at ? "on" : ""} ${one.look?.hidden ? "off" : ""}`}
              title={one.look?.hidden ? tf("{name}（已隐藏）", { name: one.name ?? "" }) : one.name}
              onClick={() => props.onSheet(index)}
            >
              <span>{one.name}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

const EMPTY: Sheet = {};
const NONE: { name: string; widest: string }[] = [];
