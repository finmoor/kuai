// 自己画的几种图形：标志、一个套一个的圈（只表示 AI 用量）、竖条（只表示主机占用）。筷子是样式里的 `.spin`。
import type { ComponentChildren } from "preact";

/** 标志：分支线上夹着一双筷子。 */
export function Mark(props: { size: number }) {
  return (
    <svg class="mark" width={props.size} height={props.size} viewBox="0 0 48 48" aria-hidden="true">
      <path class="ln" d="M15 12V36" />
      <path class="y" d="M15 22.8 41.6 21.5a2.5 2.5 0 0 1 0 5L15 25.2Z" />
      <path class="x" d="M15 22.8 41.6 21.5a2.5 2.5 0 0 1 0 5L15 25.2Z" />
      <circle class="nd" cx="15" cy="8" r="4.2" />
      <circle class="nd" cx="15" cy="40" r="4.2" />
      <circle class="md" cx="15" cy="24" r="4.4" />
    </svg>
  );
}

/** 图标的颜色（核心的 `icon_color`）：`#rrggbb` 是各家自己的，`hue<n>` 是给预设挑的，`fg` 是黑白的标志；空的是次要文字的灰。 */
export const tint = (color: string): string => (color.startsWith("#") ? color : color ? `var(--${color})` : "var(--mute)");

/** 内圈的颜色：外圈的淡一档。 */
export const inner = (color: string): string => `color-mix(in srgb, ${color} 55%, transparent)`;

/** 已用多少的颜色：75% 起琥珀，用完红；不到的是空的。 */
export function usedTone(used: number): "" | "wait" | "bad" {
  return used >= 100 ? "bad" : used >= 75 ? "wait" : "";
}

/** 圈，从外到内：已用百分之几、平时的颜色；null 的那一圈空着不画。 */
export function Rings(props: { arcs: ([used: number, color: string] | null)[]; children?: ComponentChildren }) {
  const width = 3.6;
  return (
    <span class="rings">
      <svg class="arc" viewBox="0 0 48 48" style={{ strokeWidth: `${width}` }} aria-hidden="true">
        {props.arcs.map((arc, index) => {
          if (!arc) return null;
          const [used, color] = arc;
          const r = 24 - width / 2 - index * width * 1.5;
          const all = 2 * Math.PI * r;
          const tone = usedTone(used);
          const part = Math.min(100, used > 0 ? Math.max(3, used) : 0);
          return (
            <g key={index}>
              <circle cx="24" cy="24" r={r} stroke="var(--f2)" />
              {part > 0 && <circle cx="24" cy="24" r={r} stroke={tone === "wait" ? "var(--wdot)" : tone ? "var(--bad)" : color} stroke-dasharray={`${(all * part) / 100} ${all}`} />}
            </g>
          );
        })}
      </svg>
      {props.children}
    </span>
  );
}

/** 占用的是什么：各有各的颜色（同电脑版 `marks::Part`）。 */
export type Part = "cpu" | "mem" | "disk" | "gpu";

/** 一根竖条：用了百分之几，读不到的是空的；`high` 是快满了。 */
export function Bar(props: { part: Part; percent: number | null; high?: boolean }) {
  return <i class={`lvb p-${props.part} ${props.high ? "hot" : ""}`} style={{ "--v": `${props.percent === null ? 0 : Math.max(props.percent, 8)}%` }} />;
}
