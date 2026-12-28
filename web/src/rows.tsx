// 长列表：只画看得见的几行；和不用重画就不重画的一块。
import { Component, type ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";

/** 看得见的上下各多画几行 */
const SPARE = 12;

/**
 * 一样高的许多行，只画看得见的。`keep` 是要露出来的那一行，它的 `key` 变了就滚过去；`place` 记着滚到哪（换个地方画
 * 同一份时接着看）。
 */
export function Rows(props: { class: string; count: number; high: number; keep?: { key: string; index: number }; place?: { current: number }; draw: (index: number) => ComponentChildren }) {
  const { count, high, keep, place } = props;
  const box = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(place?.current ?? 0);
  const [height, setHeight] = useState(600);
  useLayoutEffect(() => {
    const el = box.current!;
    el.scrollTop = place?.current ?? 0;
    const measure = () => setHeight(el.clientHeight);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  useEffect(() => {
    const el = box.current;
    if (!el || !keep || keep.index < 0) return;
    const at = keep.index * high;
    if (at < el.scrollTop) el.scrollTop = at;
    else if (at + high > el.scrollTop + el.clientHeight) el.scrollTop = at + high - el.clientHeight;
    setTop(el.scrollTop);
  }, [keep?.key]);
  const first = Math.max(0, Math.min(count, Math.floor(top / high) - SPARE));
  const last = Math.min(count, Math.ceil((top + height) / high) + SPARE);
  const drawn: ComponentChildren[] = [];
  for (let index = first; index < last; index++) drawn.push(props.draw(index));
  return (
    <div
      class={props.class}
      ref={box}
      onScroll={(event) => {
        setTop(event.currentTarget.scrollTop);
        if (place) place.current = event.currentTarget.scrollTop;
      }}
    >
      <div style={{ paddingTop: `${first * high}px`, paddingBottom: `${(count - last) * high}px` }}>{drawn}</div>
    </div>
  );
}

/** `by` 里的都没变就不重画。 */
export class Still extends Component<{ by: unknown[]; draw: () => ComponentChildren }> {
  shouldComponentUpdate(next: { by: unknown[] }): boolean {
    const { by } = this.props;
    return next.by.length !== by.length || next.by.some((one, at) => one !== by[at]);
  }
  render(): ComponentChildren {
    return this.props.draw();
  }
}
