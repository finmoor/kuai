// 新建会话选仓库的转台（同电脑版）：K 用两根筷子夹着选中的那个，别的排在两边。有哪些、什么先后、什么颜色、画在哪、
// 弹簧走到哪都由核心算（fr-front 的 belt.rs），这里只把宽度、指针、滚轮、方向键交进去，逐帧画。系统关了动画的直接到位。
import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { Belt } from "./core/fr_web";
import { still, useDeck, useFrames } from "./deck";
import { Icon } from "./icons";
import "./belt.css";

/** 一块方块上面、下面的颜色。 */
interface Tint {
  top: string;
  bottom: string;
}

/** 转台、列表里的一个仓库（目录）、项目，或者临时会话（核心的 `belt::Tile`）。 */
export interface Tile extends Tint {
  /** 临时会话是空的 */
  path: string;
  name: string;
  /** 方块上的字；空的画对话的图标。颜色空着的是临时会话 */
  mono: string;
  /** 是一个项目：后面露出来的别的目录的颜色，最多两个 */
  more: Tint[];
}

/** 正中间那一块的边长（窄屏的小一号），和核心、belt.css 一致 */
const SIZE = 112;
const SLIM_SIZE = 100;

const tint = (one: Tint) => (one.top ? { "--a": one.top, "--b": one.bottom } : undefined);
const face = (tile: Tile) => tile.mono || <Icon name="messageSquare" />;
/** 一摞里后面的两张，各歪一点露出角 */
const behind = (tile: Tile, name?: string) => tile.more.map((one, at) => <i key={at} class={name} style={{ ...tint(one), "--r": at ? "-9deg" : "11deg" }} />);

/** 名称前面的小方块；项目是一摞。`size`：大一号、小一号，不写是列表里的。 */
export function Chip(props: { tile: Tile; size?: "m" | "s" }) {
  const { tile, size } = props;
  return (
    <span class={`bt-c ${size ?? ""} ${tile.more.length > 0 ? "pile" : ""}`} aria-hidden="true">
      {behind(tile)}
      <span class={`bt-m ${tile.top ? "" : "ico"}`} style={tint(tile)}>
        {face(tile)}
      </span>
    </span>
  );
}

/** `tiles` 换了（打开、加了目录）从中间展开。`at`：选着的目录（临时会话是空的）。`onPick` 的 `keys`：在转台上按键换的，
 *  焦点留在这里。`slim` 换了要重建（给个 `key`）。 */
export function BeltView(props: { tiles: Tile[]; at: string; slim: boolean; label: string; onPick: (path: string, keys: boolean) => void }) {
  const { tiles, slim } = props;
  const box = useRef<HTMLDivElement>(null);
  const deck = useDeck(() => new Belt(slim));
  const now = useRef(props);
  now.current = props;
  const index = Math.max(0, tiles.findIndex((one) => one.path === props.at));
  const draw = () => {
    const el = box.current;
    if (!el) return;
    const spots = deck.spots();
    el.querySelectorAll<HTMLElement>(":scope > .bt-i").forEach((item, at) => {
      if (spots.length < (at + 1) * 7) return;
      const [x, up, size, alpha, near, z, label] = spots.subarray(at * 7, at * 7 + 7);
      item.style.transform = `translateX(${x.toFixed(2)}px)`;
      item.style.opacity = alpha.toFixed(3);
      item.style.zIndex = `${z}`;
      item.style.visibility = alpha === 0 ? "hidden" : "";
      item.style.setProperty("--n", near.toFixed(3));
      item.style.setProperty("--w", `${label.toFixed(1)}px`);
      (item.firstElementChild as HTMLElement).style.transform = `translateY(${(-up).toFixed(2)}px) scale(${(size / (slim ? SLIM_SIZE : SIZE)).toFixed(4)})`;
    });
    const sticks = deck.sticks();
    el.querySelectorAll<SVGElement>(":scope > .bt-s").forEach((stick, at) => {
      const [x, y, turn] = sticks.subarray(at * 3, at * 3 + 3);
      stick.style.transform = `translateX(${x.toFixed(2)}px) rotate(${turn.toFixed(2)}deg) translateY(${y.toFixed(2)}px)`;
    });
  };
  const run = useFrames({ step: (dt) => deck.step(dt), settle: () => deck.settle(), draw });
  const pick = (at: number, keys: boolean) => now.current.onPick(now.current.tiles[at].path, keys);
  const paths = tiles.map((one) => one.path).join("\n");
  useLayoutEffect(() => {
    deck.resize(box.current!.clientWidth);
    deck.fill(tiles.length, index);
    draw();
    run();
  }, [paths]);
  useLayoutEffect(() => {
    deck.select(index);
    draw();
    run();
    // 在转台上按键换的：焦点跟着走
    const focused = document.activeElement;
    if (focused?.matches(".bt-i") && box.current!.contains(focused)) box.current!.querySelector<HTMLElement>(".bt-i.on")?.focus({ preventScroll: true });
  }, [index]);
  useEffect(() => {
    const el = box.current!;
    const watch = new ResizeObserver(() => {
      deck.resize(el.clientWidth);
      draw();
    });
    watch.observe(el);
    // preact 挂的是被动的，挡不住页面跟着滚
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      const to = deck.wheel(event.deltaMode === 1 ? delta * 16 : delta);
      if (to === undefined) return;
      pick(to, false);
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
    const to = deck.release();
    if (to !== undefined) pick(to, false);
    run();
  };
  return (
    <div
      class={`bt ${slim ? "slim" : ""}`}
      ref={box}
      role="radiogroup"
      aria-label={props.label}
      onPointerDown={(event) => {
        if (event.button || tiles.length < 2) return;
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
        // 关了动画的不走弹簧（走的话会跳回原处），照拖到的画
        if (still()) draw();
        else run();
      }}
      onPointerUp={drop}
      onPointerCancel={drop}
      onKeyDown={(event) => {
        const way = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
        if (!way) return;
        event.preventDefault();
        event.stopPropagation();
        pick(deck.turn(way), true);
        run();
      }}
    >
      <img class="bt-k" src="/icon.svg" alt="" draggable={false} />
      {tiles.map((one, at) => (
        <button
          key={one.path || "~temp"}
          type="button"
          role="radio"
          class={`bt-i ${one.path === props.at ? "on" : ""} ${one.more.length > 0 ? "pile" : ""}`}
          aria-checked={one.path === props.at}
          aria-label={one.name}
          // 名称就写在下面；重名的才要看路径，不然转过来的那块的提示会盖住中间的名称
          title={tiles.some((other) => other !== one && other.name === one.name) ? one.path : undefined}
          tabIndex={at === index ? 0 : -1}
          onClick={() => {
            if (moved.current) return void (moved.current = false);
            deck.select(at);
            run();
            pick(at, false);
          }}
        >
          <span class="bt-t">
            {behind(one, "bt-l")}
            <span class={`bt-f ${one.top ? "" : "ico"}`} style={tint(one)}>
              {face(one)}
            </span>
          </span>
          <span class="bt-n">{one.name}</span>
        </button>
      ))}
      {/* 左边的压着方块，右边的垫在下面 */}
      <Stick class="fore" long={slim ? 70 : 78} />
      <Stick long={slim ? 66 : 74} />
      <svg width="0" height="0" aria-hidden="true">
        <defs>
          <linearGradient id="btk" x1="0" y1="1" x2="0" y2="0">
            <stop stop-color="#4a31b4" />
            <stop offset="1" stop-color="#7a60de" />
          </linearGradient>
        </defs>
      </svg>
    </div>
  );
}

/** 一根筷子：上粗下尖，颜色同标志；上头藏在 K 后面。 */
function Stick(props: { class?: string; long: number }) {
  const long = props.long;
  return (
    <svg class={`bt-s ${props.class ?? ""}`} style={{ height: `${long}px` }} viewBox={`0 0 12 ${long}`} aria-hidden="true">
      <path d={`M1 0H11L8.6 ${long - 3}Q8.4 ${long} 6 ${long}Q3.6 ${long} 3.4 ${long - 3}Z`} />
    </svg>
  );
}
