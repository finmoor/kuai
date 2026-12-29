// 程序的 mod 画的东西（同电脑版 fr-chat 的 mods.rs）：输入框上方的横条、右侧栏里的面板。树由核心拉平
//（fr-front 的 mods.rs），这里照着排：左右按格、上下按行；一格多宽、一行多高在样式里（mod.css）。
import type { CSSProperties } from "preact";
import { useMemo, useState } from "preact/hooks";
import type { ModNode, ModSpan, ModStyle, ModTree } from "./chat-types";
import { mod_color, mod_raster } from "./core/fr_web";
import { isLight } from "./theme";
import "./mod.css";

/** 空的一行比字的一行矮 */
const BLANK = 0.78;

const across = (cells: number) => (cells ? `calc(var(--cell) * ${cells})` : undefined);
const down = (rows: number) => (rows ? `calc(var(--line-h) * ${rows * BLANK})` : undefined);

/** 名字是什么颜色；空的、认不出的没有。`line`：画边用的。 */
export function modTone(name: string, line = false): string | undefined {
  switch (name) {
    case "":
      return undefined;
    case "muted":
      return "var(--mute)";
    case "border":
      return line ? "var(--line)" : "var(--f2)";
    case "accent":
      return "var(--act)";
    case "panel":
      return "var(--cur)";
    case "text":
      return "var(--fg)";
    case "ground":
      return "var(--bg)";
    default:
      return mod_color(name, !isLight()) || undefined;
  }
}

/** 只有框线、方块、几何图形、盲文点的字：各个一样宽才对得齐 */
const SHAPES = /^[\s\u2500-\u25ff\u2800-\u28ff]*$/;

const PLACE = { start: undefined, center: "center", end: "flex-end", between: "space-between", around: "space-around" } as const;

function boxStyle(style: ModStyle): CSSProperties {
  const { pad, margin } = style;
  const line = modTone(style.border, true);
  // 有边的左右各空一格
  const edge = line ? 1 : 0;
  return {
    flexDirection: style.column ? "column" : "row",
    flexWrap: style.wrap ? "wrap" : undefined,
    gap: style.column ? down(style.gap) : across(style.gap),
    width: style.width != null ? across(style.width) ?? 0 : style.share != null ? `${style.share}%` : undefined,
    height: style.height != null ? `calc(var(--line-h) * ${style.height})` : undefined,
    flexGrow: style.grow || undefined,
    flexShrink: style.firm ? 0 : undefined,
    justifyContent: PLACE[style.justify],
    alignItems: PLACE[style.align],
    paddingTop: down(pad.top),
    paddingRight: across(pad.right + edge),
    paddingBottom: down(pad.bottom),
    paddingLeft: across(pad.left + edge),
    marginTop: down(margin.top),
    marginRight: across(margin.right),
    marginBottom: down(margin.bottom),
    marginLeft: across(margin.left),
    background: modTone(style.back),
    border: line && `1px solid ${line}`,
    borderRadius: line && "6px",
  };
}

function spanStyle(span: ModSpan): CSSProperties {
  const own = modTone(span.color);
  return {
    color: !span.dim ? own : own ? `color-mix(in srgb, ${own} 75%, transparent)` : "var(--mute)",
    background: modTone(span.back),
    fontWeight: span.bold ? 600 : undefined,
    fontStyle: span.italic ? "italic" : undefined,
    textDecoration: [span.underline && "underline", span.strike && "line-through"].filter(Boolean).join(" ") || undefined,
  };
}

interface Piece {
  row: number;
  from: number;
  cells: number;
  top: number;
  high: number;
  /** 空的是方块 */
  text: string;
  color: string;
}

/** 等宽字一个字有多宽（字号的几分之几）。 */
function advance(): number {
  const pen = document.createElement("canvas").getContext("2d");
  if (!pen) return 0.6;
  pen.font = `100px ${getComputedStyle(document.documentElement).getPropertyValue("--mono")}`;
  return pen.measureText("0").width / 100;
}

/** 一格一格的图：方块画成矩形，别的字照字画。 */
function Raster(props: { columns: number; rows: ModSpan[][] }) {
  const { columns, rows } = props;
  const pieces = useMemo(() => JSON.parse(mod_raster(JSON.stringify(rows))) as Piece[], [rows]);
  const wide = Math.max(columns, 1);
  const [adv] = useState(advance);
  return (
    <div class="mod-ras" style={{ "--cols": wide, "--adv": adv, height: `calc(var(--line-h) * ${rows.length})` }}>
      <svg viewBox={`0 0 ${wide} ${rows.length * 1000}`} preserveAspectRatio="none" aria-hidden="true">
        {pieces.map((one, at) =>
          one.text ? null : (
            <rect key={at} x={one.from} y={one.row * 1000 + one.top} width={one.cells} height={one.high} style={{ fill: modTone(one.color) ?? "var(--fg)" }} />
          ),
        )}
      </svg>
      {pieces.map((one, at) =>
        one.text ? (
          <span key={at} style={{ left: `${(one.from / wide) * 100}%`, top: `calc(var(--line-h) * ${one.row})`, color: modTone(one.color) }}>
            <b>{one.text}</b>
          </span>
        ) : null,
      )}
    </div>
  );
}

function Node(props: { tree: ModTree; at: number }) {
  const { tree } = props;
  const node: ModNode | undefined = tree.nodes[props.at];
  switch (node?.kind) {
    case "box":
      return (
        <div class="mod-b" style={boxStyle(node.style)}>
          {node.kids.map((kid) => (
            <Node key={kid} tree={tree} at={kid} />
          ))}
        </div>
      );
    case "text":
      return (
        <div class={`mod-t ${node.cut ? "cut" : ""} ${node.spans.every((span) => SHAPES.test(span.text)) ? "even" : ""}`}>
          {node.spans.map((span, at) => (
            <span key={at} style={spanStyle(span)}>
              {span.text}
            </span>
          ))}
        </div>
      );
    case "raster":
      return <Raster columns={node.columns} rows={node.rows} />;
    case "bar": {
      const said = node.note || (node.fill === null ? "" : `${node.fill}%`);
      return (
        <div class="mod-p">
          <div>
            <span>{node.label}</span>
            {said && <small>{said}</small>}
          </div>
          <i>
            <i class={node.fill === null ? "all" : ""} style={{ width: `${Math.min(node.fill ?? 100, 100)}%`, background: modTone(node.color) }} />
          </i>
        </div>
      );
    }
    default:
      return null;
  }
}

const roots = (tree: ModTree) => tree.roots.map((at) => <Node key={at} tree={tree} at={at} />);

/** 输入框上方的横条：几个 mod 画了就有几行，放不下的横着滚。 */
export function ModBand(props: { tree: ModTree }) {
  if (props.tree.roots.length === 0) return null;
  return (
    <div class="mod band">
      <div>{roots(props.tree)}</div>
    </div>
  );
}

/** 终端里的一块画面，放不下的横着滚。 */
export function ModScreen(props: { tree: ModTree }) {
  return (
    <div class="mod screen">
      <div>{roots(props.tree)}</div>
    </div>
  );
}

/** 一个面板，画满所在的宽。 */
export function ModPane(props: { tree: ModTree }) {
  return (
    <div class="mod pane">
      <div>{roots(props.tree)}</div>
    </div>
  );
}
