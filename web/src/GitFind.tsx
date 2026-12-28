// 在改动中搜索（同电脑版 diff_search.rs；找字、计数在核心 fr_core::diff_find）。
//
// 改动上方的搜索按钮或 Ctrl+F（焦点在改动里时）打开，输入就找，写「第几处 / 共几处」，Enter 下一处、
// Shift+Enter 上一处，可区分大小写，Esc 关掉。只搜这个文件显示出来的行。匹配的字用 CSS 自定义高亮
// 标出（不改改动的 DOM）；浏览器不支持时标出所在的行。

import type { RefObject } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { find_count_text, find_in_lines } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import type { FileView } from "./gitState";

/** 一处匹配：第几行（文件里各块的行排成一列），行里的起止（UTF-16）。 */
export interface Hit {
  row: number;
  start: number;
  end: number;
}

/** 交给改动正文的：哪些匹配，停在哪一处。 */
export interface FindMarks {
  hits: Hit[];
  pos: number | null;
  /** 每跳一次加一：同一处再跳也滚过去 */
  turn: number;
  /** 已经滚到过的那一处：正文滚出去、滚回来重新挂上时不再跳 */
  landed: { current: { hits: Hit[]; at: string } | null };
}

export interface Find<H = Hit> {
  open: boolean;
  /** 搜索条右边写搜的是哪些 */
  scope: string;
  /** 输入框里的占位字，不给是「在改动中搜索…」 */
  placeholder?: string;
  needle: string;
  matchCase: boolean;
  hits: H[];
  pos: number | null;
  marks?: FindMarks;
  input: RefObject<HTMLInputElement | null>;
  show: () => void;
  close: () => void;
  type: (text: string) => void;
  toggleCase: () => void;
  step: (by: 1 | -1) => void;
  /** 改动卡片上的按键：Ctrl+F 打开 */
  keys?: (event: KeyboardEvent) => void;
}

/** 一张改动卡片的搜索。`file` 换了（换文件、忽略空白）重新找，停的位置尽量留着。几个文件时各文件的行接着排。 */
export function useFind(file: FileView | FileView[] | null | undefined, scope = t("仅搜索此文件")): Find {
  const [open, setOpen] = useState(false);
  const [needle, setNeedle] = useState("");
  const [matchCase, setMatchCase] = useState(false);
  const [pos, setPos] = useState<number | null>(null);
  const [turn, setTurn] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const landed = useRef<{ hits: Hit[]; at: string } | null>(null);
  const hits = useMemo(() => {
    if (!open || !needle || !file) return [];
    const lines = ([] as FileView[]).concat(file).flatMap((one) => one.hunks.flatMap((hunk) => hunk.lines.map((line) => line.t)));
    const flat = find_in_lines(lines, needle, matchCase);
    const out: Hit[] = [];
    for (let at = 0; at + 2 < flat.length; at += 3) out.push({ row: flat[at], start: flat[at + 1], end: flat[at + 2] });
    return out;
  }, [open, needle, matchCase, file]);
  // 匹配变了：停的那处不超出
  useEffect(() => {
    setPos((old) => (hits.length === 0 ? null : old === null ? null : Math.min(old, hits.length - 1)));
  }, [hits]);
  const marks = useMemo(() => (open && hits.length > 0 ? { hits, pos, turn, landed } : undefined), [open, hits, pos, turn]);
  const jump = (next: number | null) => {
    setPos(next);
    setTurn((old) => old + 1);
  };
  const show = () => {
    setOpen(true);
    queueMicrotask(() => {
      input.current?.focus();
      input.current?.select();
    });
  };
  const close = () => {
    setOpen(false);
    setPos(null);
  };
  return {
    open,
    scope,
    needle,
    matchCase,
    hits,
    pos,
    marks,
    input,
    show,
    close,
    // 输入就找，停在第一处（同电脑版）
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
    keys: (event) => {
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "f") {
        event.preventDefault();
        event.stopPropagation();
        show();
      }
    },
  };
}

/** 改动上方的搜索按钮。 */
export function FindToggle(props: { find: Find }) {
  return (
    <button
      class={`ib ${props.find.open ? "on" : ""}`}
      aria-pressed={props.find.open}
      title={t("在改动中搜索（Ctrl+F）")}
      onClick={() => (props.find.open ? props.find.close() : props.find.show())}
    >
      <Icon name="search" />
    </button>
  );
}

/** 改动上方的搜索条；没打开时没有。 */
export function FindBar(props: { find: Find<unknown> }) {
  const { find } = props;
  if (!find.open) return null;
  const any = find.hits.length > 0;
  return (
    <div class="dfind">
      <label class="f">
        <Icon name="search" />
        <input
          ref={find.input}
          type="text"
          placeholder={find.placeholder ?? t("在改动中搜索…")}
          value={find.needle}
          spellcheck={false}
          onInput={(event) => find.type(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.isComposing) {
              event.preventDefault();
              find.step(event.shiftKey ? -1 : 1);
            } else if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              find.close();
            }
          }}
        />
      </label>
      <span class="cnt">{find_count_text(find.hits.length, find.pos ?? -1, !!find.needle)}</span>
      <button class="ib" title={t("上一处（Shift+Enter）")} disabled={!any} onClick={() => find.step(-1)}>
        <Icon name="up" />
      </button>
      <button class="ib" title={t("下一处（Enter）")} disabled={!any} onClick={() => find.step(1)}>
        <Icon name="dn" />
      </button>
      <button class={`ib case ${find.matchCase ? "on" : ""}`} aria-pressed={find.matchCase} title={t("区分大小写")} onClick={find.toggleCase}>
        Aa
      </button>
      <span class="scope">{find.scope}</span>
      <button class="ib" title={t("关闭（Esc）")} onClick={find.close}>
        <Icon name="x" />
      </button>
    </div>
  );
}

const ALL = "kuai-find";
const NOW = "kuai-find-now";

/** 浏览器支持 CSS 自定义高亮（Chrome 105、Safari 17.2、Firefox 140 起）。 */
export const canHighlight = typeof CSS !== "undefined" && "highlights" in CSS;

/**
 * 把匹配的字标出来，停的那一处滚到中间。`view` 是改动正文的外框，行上有 `data-i`（第几行）。
 * 正文画完再标：`shown` 变了（显示其余行、着了色）重新标；`split` 变了（并排）再滚一次。
 */
export function useFindMarks(view: RefObject<HTMLElement | null>, marks: FindMarks | undefined, shown: unknown, split: boolean) {
  const me = useRef({});
  useEffect(() => {
    const box = view.current;
    if (!box || !marks) return;
    const cur = marks.pos !== null ? marks.hits[marks.pos] : undefined;
    const spot = `${marks.turn}|${split}`;
    const row = cur && (marks.landed.current?.hits !== marks.hits || marks.landed.current.at !== spot) ? box.querySelector<HTMLElement>(`[data-i="${cur.row}"]`) : null;
    if (row) {
      marks.landed.current = { hits: marks.hits, at: spot };
      row.scrollIntoView({ block: "center" });
    }
    if (!canHighlight) return;
    const all: Range[] = [];
    const now: Range[] = [];
    const rows = new Map<number, Hit[]>();
    for (const hit of marks.hits) {
      const list = rows.get(hit.row);
      if (list) list.push(hit);
      else rows.set(hit.row, [hit]);
    }
    for (const el of box.querySelectorAll<HTMLElement>("[data-i]")) {
      const list = rows.get(Number(el.dataset.i));
      const text = list && el.querySelector(".tx");
      if (!list || !text) continue;
      for (const hit of list) {
        const range = rangeOf(text, hit.start, hit.end);
        if (!range) continue;
        (hit === cur ? now : all).push(range);
      }
    }
    const key = me.current;
    parts.set(key, { all, now });
    publish();
    return () => {
      parts.delete(key);
      publish();
    };
  }, [marks, shown, split]);
}

/** 别处（文件预览）标的范围；`now` 是停着的那一处，都空着是不标了。 */
export function markRanges(key: object, all: Range[], now: Range[]): void {
  if (!canHighlight) return;
  if (all.length + now.length === 0) parts.delete(key);
  else parts.set(key, { all, now });
  publish();
}

/** 各段改动正文标的范围（一个提交的几个文件各一段），合起来交给浏览器。 */
const parts = new Map<object, { all: Range[]; now: Range[] }>();

function publish() {
  const registry = (CSS as unknown as { highlights: Map<string, unknown> }).highlights;
  const Make = (window as unknown as { Highlight: new (...ranges: Range[]) => unknown }).Highlight;
  const all = [...parts.values()].flatMap((one) => one.all);
  const now = [...parts.values()].flatMap((one) => one.now);
  if (all.length + now.length === 0) {
    registry.delete(ALL);
    registry.delete(NOW);
    return;
  }
  registry.set(ALL, new Make(...all));
  registry.set(NOW, new Make(...now));
}

/** 一行字里 `[start, end)`（UTF-16）对应的范围：字分在几段着色的 span 里，逐个文本节点数过去。 */
function rangeOf(root: Element, start: number, end: number): Range | null {
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  let offset = 0;
  let began = false;
  for (let node = walk.nextNode() as Text | null; node; node = walk.nextNode() as Text | null) {
    const size = node.data.length;
    if (!began && start < offset + size) {
      range.setStart(node, start - offset);
      began = true;
    }
    if (began && end <= offset + size) {
      range.setEnd(node, end - offset);
      return range;
    }
    offset += size;
  }
  return null;
}
