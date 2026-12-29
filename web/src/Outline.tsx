// 大纲：文件页右边的一栏，列出这份 Markdown、Word 里的标题，点了跳过去，滚动时跟着高亮。标题由核心认
// （fr_core::outline），PDF 的在它自己那一页里（web/pdf）。
import { signal, type Signal } from "@preact/signals";
import type { RefObject } from "preact";
import { useEffect, useMemo, useRef } from "preact/hooks";
import { markdown_front, markdown_outline } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import { narrow } from "./state";

/** 一个标题（核心的 `fr_core::outline::Heading`）。 */
export interface Heading {
  level: number;
  text: string;
  /** 在原文的第几行，从 1 起 */
  line?: number;
  /** 排出来是第几个标题 */
  nth: number;
  /** 网页里的：元素的 `id` */
  id?: string;
}

/** 看着的内容和大纲之间：内容说现在看到第几个（`at`，-1 是还没到第一个），大纲点了请内容跳过去。 */
export interface Nav {
  rows: Heading[];
  at: Signal<number>;
  jump: { current: ((row: Heading) => void) | null };
}

const OPEN = "kuai.files.outline";
/** 宽屏上开着没有（记住）；窄屏上盖住内容，每次从收着开始 */
const wide = signal(localStorage.getItem(OPEN) !== "0");
const over = signal(false);

export const outlineOpen = (): boolean => (narrow.value ? over.value : wide.value);

export function toggleOutline(on = !outlineOpen()): void {
  if (narrow.value) over.value = on;
  else {
    wide.value = on;
    localStorage.setItem(OPEN, on ? "1" : "0");
  }
}

export const headingsOf = (text: string): Heading[] => JSON.parse(markdown_outline(text.slice(markdown_front(text)))) as Heading[];

/** 源文件里各标题在第几行：核心给的是去掉 front matter 以后的。 */
export function linesOf(text: string, rows: Heading[]): number[] {
  const front = text.slice(0, markdown_front(text)).split("\n").length - 1;
  return rows.map((row) => (row.line ?? 0) + front);
}

export function useNav(rows: Heading[]): Nav {
  const at = useMemo(() => signal(-1), []);
  const jump = useRef<((row: Heading) => void) | null>(null);
  return { rows, at, jump };
}

/** 照各标题的位置（离滚动框顶上多远）说看到第几个。 */
export function reached(tops: number[], line = 72): number {
  let at = -1;
  for (let index = 0; index < tops.length; index++) if (tops[index] <= line) at = index;
  return at;
}

/** 排出来的内容（`box`）和大纲接上：滚动时更新看到第几个，点了滚过去。`scroller` 是滚动的那个元素。 */
export function useScrollNav(nav: Nav | undefined, scroller: () => HTMLElement | null, headings: () => (Element | null)[], deps: unknown[]): void {
  useEffect(() => {
    const box = scroller();
    if (!nav || !box || nav.rows.length === 0) return;
    const list = headings();
    // 整页滚动的（框里的网页）：事件发在文档上，顶上就是 0
    const whole = box === box.ownerDocument.scrollingElement;
    const heard: EventTarget = whole ? box.ownerDocument : box;
    // 点了跳到的那一个可能到不了顶上（末尾的），别又照位置改掉
    let held = 0;
    const look = () => {
      if (Date.now() < held) return;
      const top = whole ? 0 : box.getBoundingClientRect().top;
      nav.at.value = reached(list.map((one) => (one ? one.getBoundingClientRect().top - top : Infinity)));
    };
    const jump = (row: Heading) => {
      const index = nav.rows.indexOf(row);
      list[index]?.scrollIntoView({ block: "start" });
      held = Date.now() + 200;
      nav.at.value = index;
    };
    nav.jump.current = jump;
    look();
    heard.addEventListener("scroll", look, { passive: true });
    return () => {
      heard.removeEventListener("scroll", look);
      // 换了一面的，那一面已经接上了
      if (nav.jump.current === jump) nav.jump.current = null;
    };
  }, [nav?.rows, ...deps]);
}

export function OutlinePane(props: { nav: Nav }) {
  const { nav } = props;
  const list = useRef<HTMLElement>(null);
  const at = nav.at.value;
  const least = Math.min(...nav.rows.map((row) => row.level));
  useEffect(() => {
    list.current?.querySelector(".on")?.scrollIntoView({ block: "nearest" });
  }, [at]);
  return (
    <>
      {narrow.value && <div class="ol-dim" onClick={() => toggleOutline(false)} />}
      <aside class="ol">
        <header>
          <span>{t("大纲")}</span>
          <button class="ib" title={t("关闭")} onClick={() => toggleOutline(false)}>
            <Icon name="x" />
          </button>
        </header>
        <nav ref={list as RefObject<HTMLElement>}>
          {nav.rows.map((row, index) => (
            <button
              key={index}
              class={index === at ? "on" : ""}
              style={{ paddingLeft: `${8 + (row.level - least) * 14}px` }}
              title={row.text}
              onClick={() => {
                nav.jump.current?.(row);
                if (narrow.value) toggleOutline(false);
              }}
            >
              <span>{row.text}</span>
            </button>
          ))}
        </nav>
      </aside>
    </>
  );
}
