// 悬停的提示：接过各处的 `title`，照自己的样子画（浏览器自己的样子各家不同，也慢）；没有提示、放不下被截断的字悬停
// 显示全文。触屏上没有悬停，不管。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";

/** 停多久才显示（毫秒） */
const DELAY = 420;

const tip = signal<{ text: string; box: DOMRect } | null>(null);

/** 暂时收着的 `title`：不收着浏览器会再显示一份 */
let held: { el: Element; text: string } | null = null;

function release(): void {
  // 期间换了新的 `title` 就用新的
  if (held && !held.el.hasAttribute("title")) held.el.setAttribute("title", held.text);
  held = null;
}

/** 只差不到一像素也会截断，`scrollWidth` 是取整的，看不出来。 */
function spill(el: HTMLElement): boolean {
  const range = document.createRange();
  range.selectNodeContents(el);
  return range.getBoundingClientRect().width > el.getBoundingClientRect().width + 0.05;
}

/** 这个元素自己写着字、放不下被截断了。 */
function clipped(target: Element): string {
  let el: Element | null = target;
  for (let up = 0; el && up < 3; up++, el = el.parentElement) {
    if (!(el instanceof HTMLElement) || el.matches("input, textarea, .term *, .cm-editor *")) return "";
    if (getComputedStyle(el).textOverflow === "ellipsis" && (el.scrollWidth > el.clientWidth || spill(el))) return el.innerText.trim();
  }
  return "";
}

/** 挂在外壳上：看着整个页面。 */
export function Tips() {
  useEffect(() => {
    if (!window.matchMedia("(hover: hover)").matches) return;
    let timer = 0;
    let at: Element | null = null;
    const clear = () => {
      window.clearTimeout(timer);
      tip.value = null;
    };
    const leave = () => {
      clear();
      release();
      at = null;
    };
    const over = (event: PointerEvent) => {
      if (event.pointerType !== "mouse" || !(event.target instanceof Element)) return;
      const target = event.target;
      const el = target.closest("[title]") ?? (held?.el.contains(target) ? held.el : null);
      const text = el === held?.el ? (el?.getAttribute("title") ?? held?.text ?? "") : (el?.getAttribute("title") ?? clipped(target));
      const next = el ?? (text ? target : null);
      if (next === at && (!el || !el.hasAttribute("title"))) return;
      leave();
      if (!next || !text) return;
      at = next;
      if (el) {
        held = { el, text };
        el.removeAttribute("title");
      }
      timer = window.setTimeout(() => {
        if (next.isConnected && event.buttons === 0) tip.value = { text, box: next.getBoundingClientRect() };
      }, DELAY);
    };
    const out = (event: PointerEvent) => !event.relatedTarget && leave();
    document.addEventListener("pointerover", over, true);
    document.addEventListener("pointerout", out, true);
    document.addEventListener("pointerdown", clear, true);
    document.addEventListener("keydown", clear, true);
    document.addEventListener("wheel", clear, { capture: true, passive: true });
    return () => {
      leave();
      document.removeEventListener("pointerover", over, true);
      document.removeEventListener("pointerout", out, true);
      document.removeEventListener("pointerdown", clear, true);
      document.removeEventListener("keydown", clear, true);
      document.removeEventListener("wheel", clear, true);
    };
  }, []);
  const now = tip.value;
  return now && <Tip key={`${now.box.x},${now.box.y},${now.text}`} text={now.text} box={now.box} />;
}

/** 在它下面居中，放不下的往上、往里挪。 */
function Tip(props: { text: string; box: DOMRect }) {
  const { box } = props;
  const el = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; top: number } | null>(null);
  useLayoutEffect(() => {
    const { width, height } = el.current!.getBoundingClientRect();
    const below = box.bottom + 7 + height <= window.innerHeight - 6;
    setPlace({
      left: Math.max(6, Math.min(box.left + box.width / 2 - width / 2, window.innerWidth - width - 6)),
      top: below ? box.bottom + 7 : Math.max(6, box.top - height - 6),
    });
  }, []);
  return (
    <div class="tip" role="tooltip" ref={el} style={place ? { left: `${place.left}px`, top: `${place.top}px` } : { left: 0, top: 0, visibility: "hidden" }}>
      {props.text}
    </div>
  );
}
