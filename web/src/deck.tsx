// 会滑、会叠的一排（预设的卡片、工作区的标签）和一列（选项目）。位置、大小、弹簧由核心算（fr-front 的 deck.rs），
// 这里只把宽度、指针、滚动交进去，每帧照它给的画。系统关了动画的不走弹簧，直接到位。
import type { ComponentChildren } from "preact";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { DeckRows, DeckStrip } from "./core/fr_web";
import "./pick.css";

const calm = window.matchMedia("(prefers-reduced-motion: reduce)");
/** 不走动画：系统关了，或者页面没露着（那时浏览器不给帧） */
export const still = (): boolean => calm.matches || document.hidden;

/** 一样东西画在哪（核心的 `Place`）。 */
interface Spot {
  index: number;
  start: number;
  size: number;
  scale: number;
  alpha: number;
  ink: number;
  lift: number;
  z: number;
}
/** 核心给的一串数里一样占几个 */
const EACH = 9;

function spots(flat: Float32Array): Spot[] {
  const made: Spot[] = [];
  for (let at = 0; at + EACH <= flat.length; at += EACH) {
    const [index, start, size, scale, alpha, ink, lift, z] = flat.subarray(at, at + EACH);
    made.push({ index, start, size, scale, alpha, ink, lift, z });
  }
  return made;
}

/** 走帧：`run` 叫一声就画到停稳为止。 */
export function useFrames(now: { step: (dt: number) => boolean; settle: () => void; draw: () => void }): () => void {
  const latest = useRef(now);
  latest.current = now;
  const frame = useRef(0);
  useEffect(() => () => cancelAnimationFrame(frame.current), []);
  return useCallback(() => {
    if (still()) {
      cancelAnimationFrame(frame.current);
      frame.current = 0;
      latest.current.settle();
      return latest.current.draw();
    }
    if (frame.current) return;
    let last = 0;
    const tick = (at: number) => {
      const more = latest.current.step(last ? (at - last) / 1000 : 1 / 60);
      last = at;
      latest.current.draw();
      frame.current = more ? requestAnimationFrame(tick) : 0;
    };
    frame.current = requestAnimationFrame(tick);
  }, []);
}

function paint(el: HTMLElement, spot: Spot, across: boolean, shift = 0): void {
  const { style } = el;
  const to = `${(spot.start + shift).toFixed(2)}px`;
  if (across) style.width = `${(spot.size / spot.scale).toFixed(2)}px`;
  style.transform = `translate${across ? "X" : "Y"}(${to}) scale(${spot.scale.toFixed(4)})`;
  style.opacity = spot.alpha.toFixed(3);
  style.zIndex = `${spot.z}`;
  style.pointerEvents = spot.alpha < 0.05 ? "none" : "";
  style.setProperty("--ink", spot.ink.toFixed(3));
  style.setProperty("--lift", spot.lift.toFixed(3));
}

/** 组件用着的核心对象，走的时候放掉。 */
export function useDeck<T extends { free: () => void }>(make: () => T): T {
  const deck = useRef<T | null>(null);
  deck.current ??= make();
  useEffect(
    () => () => {
      deck.current?.free();
      deck.current = null;
    },
    [],
  );
  return deck.current;
}

export interface StripItem {
  key: string;
  text: string;
  icon?: ComponentChildren;
  count?: number;
  tip?: string;
  /** 选不了的原因 */
  off?: string;
}

/** 横着的一排：拖、滚轮、左右键都能滑，滑到边上的收成一摞，选中的框自己滑过去。`chips`：各照自己的宽度，不是就是
 *  卡片，放得下均分。`center`：`chips` 放得下时摆在中间。 */
export function SlideStrip(props: { items: StripItem[]; now: string; label: string; chips?: boolean; center?: boolean; onPick: (key: string) => void }) {
  const { items, now, chips } = props;
  const shift = useRef(0);
  const box = useRef<HTMLDivElement>(null);
  const ring = useRef<HTMLElement>(null);
  const deck = useDeck(() => new DeckStrip());
  // 一个都没选着的：不画框，左右键从头一个起
  const found = items.findIndex((one) => one.key === now);
  const at = Math.max(0, found);
  const buttons = () => [...(box.current?.querySelectorAll<HTMLElement>(":scope > .dk") ?? [])];
  const draw = () => {
    const all = buttons();
    for (const spot of spots(deck.cells())) if (all[spot.index]) paint(all[spot.index], spot, true, shift.current);
    if (ring.current) paint(ring.current, spots(deck.ring())[0], true, shift.current);
  };
  const run = useFrames({ step: (dt) => deck.step(dt), settle: () => deck.settle(), draw });
  /** 照现在的宽度排，选着的露出来 */
  const fit = () => {
    const width = box.current?.clientWidth ?? 0;
    if (!width || items.length === 0) return;
    if (chips) {
      const sizes = buttons().map((one) => {
        one.style.width = "auto";
        // offsetWidth 四舍五入过：少零点几像素字就被截
        return one.offsetWidth + 1;
      });
      deck.fit_sizes(new Float32Array(sizes), width);
      shift.current = props.center ? Math.max(0, (width - sizes.reduce((sum, size) => sum + size, 0)) / 2) : 0;
    } else deck.fit_cards(items.length, width);
    deck.select(at);
    draw();
    run();
  };
  const latest = useRef(fit);
  latest.current = fit;
  useLayoutEffect(fit, [found, items.map((one) => `${one.key}\n${one.text}\n${one.count ?? ""}`).join("\n")]);
  useEffect(() => {
    const el = box.current!;
    let width = el.clientWidth;
    const watch = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      latest.current();
    });
    watch.observe(el);
    // preact 挂的是被动的，挡不住页面跟着滚
    const wheel = (event: WheelEvent) => {
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      if (!deck.wheel(event.deltaMode === 1 ? delta * 16 : delta)) return;
      event.preventDefault();
      run();
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      watch.disconnect();
      el.removeEventListener("wheel", wheel);
    };
  }, []);

  /** 按着：指针是哪个、上次什么时候；`moved`：这一下是拖，不是点 */
  const hold = useRef<{ id: number; at: number } | null>(null);
  const moved = useRef(false);
  const drop = () => {
    if (!hold.current) return;
    hold.current = null;
    if (deck.release()) run();
  };
  const step = (event: KeyboardEvent) => {
    const way = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (!way) return;
    let to = at + way;
    while (items[to]?.off) to += way;
    if (!items[to]) return;
    event.preventDefault();
    event.stopPropagation();
    props.onPick(items[to].key);
    buttons()[to]?.focus({ preventScroll: true });
  };
  return (
    <div
      class={`slide ${chips ? "tabs" : ""}`}
      role="radiogroup"
      aria-label={props.label}
      ref={box}
      onKeyDown={step}
      onPointerDown={(event) => {
        if (event.button) return;
        moved.current = false;
        hold.current = { id: event.pointerId, at: performance.now() };
        deck.press(event.clientX);
      }}
      onPointerMove={(event) => {
        const held = hold.current;
        if (!held) return;
        // 在外面松的手
        if (!event.buttons) return drop();
        const time = performance.now();
        const dragged = deck.drag(event.clientX, (time - held.at) / 1000);
        held.at = time;
        if (!dragged) return;
        if (!moved.current) event.currentTarget.setPointerCapture(held.id);
        moved.current = true;
        run();
      }}
      onPointerUp={drop}
      onPointerCancel={drop}
    >
      {items.map((one, index) => (
        <button
          key={one.key}
          type="button"
          role="radio"
          class={`dk ${one.key === now ? "on" : ""} ${one.off ? "off" : ""}`}
          aria-checked={one.key === now}
          aria-disabled={Boolean(one.off)}
          aria-label={one.text}
          tabIndex={index === at ? 0 : -1}
          title={one.off || one.tip}
          onClick={() => {
            if (moved.current || one.off) return;
            if (one.key !== now) return props.onPick(one.key);
            deck.select(index);
            run();
          }}
        >
          <span class="dkc">
            {one.icon}
            <span>{one.text}</span>
            {one.count !== undefined && <em>{one.count}</em>}
          </span>
        </button>
      ))}
      {found >= 0 && <i class="dkr" ref={ring} aria-hidden="true" />}
    </div>
  );
}

/** 一行多高 */
export const ROW = 34;
/** 多于这么多行的只画看得见的 */
const WHOLE = 120;

/** 停在显示着的第几行（-1 没有）；`keys`：键盘移过来的，要滚到看得见 */
export interface Cursor {
  at: number;
  keys?: boolean;
}

/** 竖着的一列：筛选时留下的滑到新位置，去掉的淡出，新来的依次进场；滚到边上的收成一摞，底板跟着鼠标滑。`all`：全部
 *  的键；`show`：显示第几个；`now`：单选的选着哪个键。滚动仍是系统的。 */
export function SlideRows(props: {
  all: string[];
  show: number[];
  now?: string;
  cursor: Cursor;
  onCursor: (cursor: Cursor) => void;
  children: (index: number) => ComponentChildren;
}) {
  const { all, show, now, cursor } = props;
  const box = useRef<HTMLDivElement>(null);
  const plate = useRef<HTMLElement>(null);
  const ring = useRef<HTMLElement>(null);
  const rows = useRef(new Map<number, HTMLElement>());
  const deck = useDeck(() => new DeckRows(ROW));
  const whole = all.length <= WHOLE;
  const [seen, setSeen] = useState<number[]>([]);
  const drawn = useRef("");
  const draw = () => {
    const el = box.current;
    if (!el) return;
    const top = el.scrollTop;
    deck.scrolled(el.clientHeight, top);
    const cells = spots(deck.cells());
    const here = new Set(cells.map((one) => one.index));
    if (!whole && drawn.current !== [...here].join()) {
      drawn.current = [...here].join();
      setSeen([...here]);
    }
    for (const [index, row] of rows.current) {
      if (here.has(index)) continue;
      // 滚出去的留在原位：按 Tab 走到它时系统会滚过去；筛掉的不占地方
      const place = show.indexOf(index);
      row.style.visibility = place < 0 ? "hidden" : "";
      row.style.opacity = "0";
      row.style.transform = `translateY(${Math.max(place, 0) * ROW}px)`;
    }
    for (const one of cells) {
      const row = rows.current.get(one.index);
      if (!row) continue;
      row.style.visibility = "";
      paint(row, one, false, top);
    }
    paint(plate.current!, spots(deck.plate())[0], false, top);
    paint(ring.current!, spots(deck.ring())[0], false, top);
  };
  const run = useFrames({ step: (dt) => deck.step(dt), settle: () => deck.settle(), draw });
  const picked = now === undefined ? -1 : show.findIndex((index) => all[index] === now);
  const first = useRef(true);
  useLayoutEffect(() => {
    const el = box.current!;
    deck.scrolled(el.clientHeight, el.scrollTop);
    deck.show(all, new Uint32Array(show));
    deck.pick(picked < 0 ? undefined : picked);
    if (first.current && picked > 0) el.scrollTop = deck.reveal(picked);
    first.current = false;
    draw();
    run();
  }, [all.join("\n"), show.join()]);
  useLayoutEffect(() => {
    deck.pick(picked < 0 ? undefined : picked);
    run();
  }, [picked]);
  useLayoutEffect(() => {
    deck.hover(cursor.at < 0 ? undefined : cursor.at);
    if (cursor.keys && cursor.at >= 0) box.current!.scrollTop = deck.reveal(cursor.at);
    run();
  }, [cursor.at]);
  // 刚画出来的几行摆到位
  useLayoutEffect(draw, [seen]);
  const latest = useRef(draw);
  latest.current = draw;
  useEffect(() => {
    const watch = new ResizeObserver(() => latest.current());
    watch.observe(box.current!);
    return () => watch.disconnect();
  }, []);
  return (
    <div class="rpl" ref={box} onScroll={draw} onMouseLeave={() => props.onCursor({ at: -1 })}>
      <div style={{ height: `${show.length * ROW}px` }}>
        {(whole ? all.map((_, index) => index) : seen.filter((index) => index < all.length)).map((index) => (
          <div
            key={all[index]}
            class="rw"
            ref={(el) => void (el ? rows.current.set(index, el) : rows.current.delete(index))}
            onMouseMove={() => {
              const at = show.indexOf(index);
              if (at !== cursor.at) props.onCursor({ at });
            }}
          >
            {props.children(index)}
          </div>
        ))}
        <i class="rwp" ref={plate} aria-hidden="true" />
        <i class="rwp rwr" ref={ring} aria-hidden="true" />
      </div>
    </div>
  );
}

/** 勾：一笔画出来；`late` 是第几个，全选时从上往下依次画。`part`：选着一部分。 */
export function Tick(props: { on: boolean; late?: number; part?: boolean }) {
  return (
    <i class={`tk ${props.on ? "on" : ""}`} style={{ "--d": `${(props.late ?? 0) * 22}ms` }} aria-hidden="true">
      <svg viewBox="0 0 16 16">
        <path d={props.part ? "M4.5 8h7" : "M3.8 8.4l2.7 2.7 5.6-6"} pathLength={1} />
      </svg>
    </i>
  );
}

/** `text` 里的数 `n` 变了滚一下：变大往上，变小往下。 */
export function Rolled(props: { text: string; n: number }) {
  const { text, n } = props;
  const was = useRef(n);
  const way = n >= was.current ? 1 : -1;
  useEffect(() => void (was.current = n), [n]);
  const at = text.indexOf(`${n}`);
  if (at < 0) return <>{text}</>;
  return (
    <>
      {text.slice(0, at)}
      <span class="roll">
        <span key={n} style={{ "--w": way }}>
          {n}
        </span>
      </span>
      {text.slice(at + `${n}`.length)}
    </>
  );
}

/** 一排小牌（带 `data-k`）：新来的弹进来，少了一个其余的补位。 */
export function useFlip(keys: string[]) {
  const box = useRef<HTMLSpanElement>(null);
  const was = useRef<Map<string, [number, number]> | null>(null);
  useLayoutEffect(() => {
    const list = [...(box.current?.children ?? [])] as HTMLElement[];
    const old = was.current;
    was.current = new Map(list.map((one) => [one.dataset.k ?? "", [one.offsetLeft, one.offsetTop]]));
    if (!old || still()) return;
    const easing = "cubic-bezier(.2, .9, .25, 1.12)";
    let late = 0;
    for (const one of list) {
      const from = old.get(one.dataset.k ?? "");
      const [x, y] = [one.offsetLeft, one.offsetTop];
      if (!from) {
        const delay = Math.min(late++, 8) * 22;
        one.animate([{ opacity: 0, transform: "translateY(6px) scale(.8)" }, { opacity: 1, transform: "none" }], { duration: 260, delay, easing, fill: "backwards" });
      } else if (from[0] !== x || from[1] !== y) {
        one.animate([{ transform: `translate(${from[0] - x}px, ${from[1] - y}px)` }, { transform: "none" }], { duration: 280, easing });
      }
    }
  }, [keys.join("\n")]);
  return box;
}
