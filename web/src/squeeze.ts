// 标题栏放不下时怎么收（同电脑版 workspace/squeeze.rs）：快满的占用不写字 → 插件的页面只留图标、收进「更多页面」 → 更新小牌只留
// 图标 → 各页只留图标（正看着的留字）→ 能关的标签也只留图标 → 主机名让一让。时间一直在。长什么样在 shell.css 的 `sq1`～`sq5`。
import { signal } from "@preact/signals";
import { useLayoutEffect, useRef } from "preact/hooks";

/** 「更多页面」按钮多宽 */
export const MORE = 34;
/** 各页和右边之间至少空着的 */
const SPARE = 24;

/** 插件的页面各多宽：带名字、只有图标，连同格子之间的 2。 */
export const plugWides = signal<[full: number, icon: number][]>([]);
/** 插件的页面能占多宽 */
export const plugRoom = signal(Infinity);

/** 除了插件的页面、中间空着的，各占多少。会缩的（主机名）照它最窄的算。 */
function used(bar: HTMLElement): number {
  const css = getComputedStyle(bar);
  const gap = parseFloat(css.columnGap) || 0;
  let sum = parseFloat(css.paddingLeft) + parseFloat(css.paddingRight);
  for (const one of bar.children) {
    if (one.classList.contains("sp") || one.classList.contains("plugs")) continue;
    const own = getComputedStyle(one);
    if (own.display === "none") continue;
    const shrinks = one.classList.contains("hz") && own.flexShrink !== "0";
    sum += (shrinks ? parseFloat(own.minWidth) : one.getBoundingClientRect().width) + parseFloat(own.marginLeft) + parseFloat(own.marginRight) + gap;
  }
  return sum;
}

function squeeze(bar: HTMLElement): void {
  const plugs = plugWides.peek();
  const full = plugs.reduce((sum, [wide]) => sum + wide, 0);
  const least = plugs.length > 0 ? MORE : 0;
  let room = 0;
  for (let level = 0; level <= 5; level++) {
    for (let at = 1; at <= 5; at++) bar.classList.toggle(`sq${at}`, at <= level);
    room = bar.clientWidth - used(bar) - SPARE;
    if (room >= (level === 0 ? full : least)) break;
  }
  plugRoom.value = Math.max(0, room);
}

/** 标题栏挂上它：窗口宽度、里面的字、插件的页面变了就重新收。 */
export function useSqueeze() {
  const bar = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = bar.current;
    if (!el) return;
    let frame = 0;
    const later = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => squeeze(el));
    };
    const size = new ResizeObserver(later);
    size.observe(el);
    // 左栏的宽变了
    for (const one of el.querySelectorAll(".hz")) size.observe(one);
    const text = new MutationObserver(later);
    text.observe(el, { childList: true, subtree: true, characterData: true });
    const off = plugWides.subscribe(() => squeeze(el));
    return () => {
      cancelAnimationFrame(frame);
      size.disconnect();
      text.disconnect();
      off();
    };
  }, []);
  // 换了页：当场收，不闪一下
  useLayoutEffect(() => void (bar.current && squeeze(bar.current)));
  return bar;
}
