// 看大图：盖住整页（同电脑版 fr-ui/src/enlarge.rs）。滚轮、双指、加减号缩放，拖着挪；单击图在适应窗口和
// 原始大小之间换，单击空白处、按 Esc 关掉。
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t } from "./i18n";

/** 四周留的空 */
const EDGE = 24;
/** 比原始大小最多放大几倍。小图能一直放到铺满 */
const MOST = 8;
/** 按一次加减号、按钮放大几倍 */
const STEP = 1.25;
/** 挪了这么多就不算单击 */
const SLOP = 4;
/** 手指横着滑这么多换一张 */
const SWIPE = 48;

interface Size {
  w: number;
  h: number;
}

/** 图画多大、中心离窗口中心多远。 */
interface Place {
  scale: number;
  x: number;
  y: number;
}

/** 适应窗口时画多大：放不下的缩小，不放大。 */
const fitted = (size: Size, room: Size) => Math.min(1, room.w / size.w, room.h / size.h);

const within = (value: number, most: number) => Math.min(Math.max(value, -most), most);

/** 从 `from` 缩放成 `scale`，（`x`、`y`）底下的那一点不动。回到适应窗口的是 null。 */
export function zoomed(from: Place | null, scale: number, x: number, y: number, size: Size, room: Size): Place | null {
  const fit = fitted(size, room);
  const now = from ?? { scale: fit, x: 0, y: 0 };
  const most = Math.max(MOST, room.w / size.w, room.h / size.h);
  const next = Math.min(scale, most);
  if (next <= fit * 1.001) return null;
  const times = next / now.scale;
  return moved({ scale: next, x: x - (x - now.x) * times, y: y - (y - now.y) * times }, 0, 0, size, room);
}

/** 挪一段；边不离开窗口的边。 */
export function moved(from: Place, dx: number, dy: number, size: Size, room: Size): Place {
  const over = (side: number, box: number) => Math.max(0, (side * from.scale - box) / 2);
  return { ...from, x: within(from.x + dx, over(size.w, room.w)), y: within(from.y + dy, over(size.h, room.h)) };
}

/** 一张大图。`url` 空着的（还没取到、取不到）写 `children` 里的；别的画在图上面。 */
export function Enlarge(props: { url?: string; alt?: string; onClose: () => void; onTurn?: (step: 1 | -1) => void; children?: ComponentChildren }) {
  const now = useRef(props);
  now.current = props;
  const root = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState<Size>({ w: innerWidth - EDGE * 2, h: innerHeight - EDGE * 2 });
  const [size, setSize] = useState<Size | null>(null);
  const [at, setAt] = useState<Place | null>(null);
  const [held, setHeld] = useState(false);
  // 键、滚轮的监听只挂一次：要的都从这里取
  const seen = useRef({ size, room, at });
  seen.current = { size, room, at };
  const opened = useRef(Date.now());

  useLayoutEffect(() => {
    setSize(null);
    setAt(null);
  }, [props.url]);

  /** 缩放成现在的 `times` 倍；（`x`、`y`）是离中心多远。 */
  const zoom = (times: number, x = 0, y = 0) => {
    const { size, room } = seen.current;
    if (size) setAt((at) => zoomed(at, (at?.scale ?? fitted(size, room)) * times, x, y, size, room));
  };
  /** 适应窗口、原始大小之间换；本来就放得下的放大一倍。 */
  const swap = (x = 0, y = 0) => {
    const { size, room, at } = seen.current;
    if (!size) return;
    const fit = fitted(size, room);
    setAt(at ? null : zoomed(null, fit < 0.999 ? 1 : 2, x, y, size, room));
  };
  const fromCenter = (event: { clientX: number; clientY: number }) => {
    const box = root.current!.getBoundingClientRect();
    return [event.clientX - box.left - box.width / 2, event.clientY - box.top - box.height / 2] as const;
  };

  useEffect(() => {
    const el = root.current!;
    const key = (event: KeyboardEvent) => {
      const { onClose, onTurn } = now.current;
      if (event.key === "Escape") onClose();
      else if (onTurn && event.key === "ArrowLeft") onTurn(-1);
      else if (onTurn && event.key === "ArrowRight") onTurn(1);
      else if (event.key === "+" || event.key === "=") zoom(STEP);
      else if (event.key === "-") zoom(1 / STEP);
      else if (event.key === "0") setAt(null);
      else return;
      event.preventDefault();
      event.stopPropagation();
    };
    // 触控板上双指捏合来的是带 Ctrl 的滚轮，一次只有几个像素
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const gone = event.deltaMode === 1 ? event.deltaY * 33 : event.deltaY;
      const times = Math.exp(-gone * (event.ctrlKey ? 0.01 : 0.002));
      zoom(Math.min(Math.max(times, 0.7), 1.4), ...fromCenter(event));
    };
    const resized = new ResizeObserver(() => setRoom({ w: Math.max(1, el.clientWidth - EDGE * 2), h: Math.max(1, el.clientHeight - EDGE * 2) }));
    resized.observe(el);
    window.addEventListener("keydown", key, true);
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      resized.disconnect();
      window.removeEventListener("keydown", key, true);
      el.removeEventListener("wheel", wheel);
    };
  }, []);

  // 按着的手指（鼠标算一个）
  const fingers = useRef(new Map<number, { x: number; y: number }>());
  const press = useRef({ x: 0, y: 0, image: false, slid: false, many: false });
  const down = (event: PointerEvent) => {
    if (event.button !== 0 || (event.target as Element).closest("button")) return;
    const held = fingers.current;
    if (!held.size) press.current = { x: event.clientX, y: event.clientY, image: event.target instanceof HTMLImageElement, slid: false, many: false };
    held.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (held.size > 1) press.current.many = true;
    root.current!.setPointerCapture(event.pointerId);
    setHeld(true);
  };
  const move = (event: PointerEvent) => {
    const held = fingers.current;
    const before = held.get(event.pointerId);
    if (!before) return;
    const { size, room, at } = seen.current;
    const start = press.current;
    if (Math.hypot(event.clientX - start.x, event.clientY - start.y) > SLOP) start.slid = true;
    const [dx, dy] = [event.clientX - before.x, event.clientY - before.y];
    const other = [...held].find(([id]) => id !== event.pointerId)?.[1];
    held.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (!size) return;
    if (other) {
      const apart = (one: { x: number; y: number }) => Math.max(1, Math.hypot(one.x - other.x, one.y - other.y));
      const middle = fromCenter({ clientX: (event.clientX + other.x) / 2, clientY: (event.clientY + other.y) / 2 });
      zoom(apart({ x: event.clientX, y: event.clientY }) / apart(before), ...middle);
      setAt((at) => at && moved(at, dx / 2, dy / 2, size, room));
    } else if (at && start.slid) {
      setAt((at) => at && moved(at, dx, dy, size, room));
    }
  };
  const up = (event: PointerEvent) => {
    if (!fingers.current.delete(event.pointerId) || fingers.current.size) return;
    setHeld(false);
    const { x, image, slid, many } = press.current;
    if (event.type === "pointercancel" || many) return;
    const gone = event.clientX - x;
    if (slid) {
      if (event.pointerType === "touch" && !seen.current.at && Math.abs(gone) >= SWIPE) props.onTurn?.(gone > 0 ? -1 : 1);
      return;
    }
    // 双击缩略图打开的：第二下落在这里，不算
    if (Date.now() - opened.current < 350) return;
    if (image) swap(...fromCenter(event));
    else props.onClose();
  };

  const scale = at?.scale ?? (size ? fitted(size, room) : 1);
  const style = size
    ? { width: `${size.w * scale}px`, height: `${size.h * scale}px`, transform: `translate(calc(-50% + ${at?.x ?? 0}px), calc(-50% + ${at?.y ?? 0}px))` }
    : { visibility: "hidden" };
  const bar = (icon: string, title: string, go: () => void) => (
    <button title={title} onClick={go}>
      <Icon name={icon} />
    </button>
  );
  return (
    <div class={`zoom ${at ? "on" : ""} ${held ? "held" : ""}`} ref={root} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
      {props.url ? (
        <img
          key={props.url}
          src={props.url}
          alt={props.alt ?? ""}
          draggable={false}
          style={style}
          onLoad={({ currentTarget: image }) => setSize({ w: image.naturalWidth || 640, h: image.naturalHeight || 480 })}
        />
      ) : null}
      {props.children}
      <div class="zoom-bar">
        {size && bar("minus", t("缩小"), () => zoom(1 / STEP))}
        {size && (
          <button class="pct" title={at ? t("适应窗口") : t("原始大小")} onClick={() => swap()}>
            {Math.round(scale * 100)}%
          </button>
        )}
        {size && bar("plus", t("放大|图片"), () => zoom(STEP))}
        {bar("x", t("关闭"), props.onClose)}
      </div>
    </div>
  );
}
