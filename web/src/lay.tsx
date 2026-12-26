// Git、文件各页共用的几样（同电脑版 fr-ui/src/lay.rs、history/view.rs 的 pane_bar）：尺寸都在 lay.css。
import type { ComponentChildren, Ref } from "preact";
import { Icon } from "./icons";
import { t } from "./i18n";
import { narrow } from "./state";
import { menu, type MenuEntry, useWidth } from "./ui";

/** 列表、一块面里没有东西可列时居中写的一句话。 */
export function Note(props: { text: string; bad?: boolean; children?: ComponentChildren }) {
  return (
    <div class={`ly-note ${props.bad ? "bad" : ""}`}>
      <span>{props.text}</span>
      {props.children}
    </div>
  );
}

/** 过滤框；`search` 是搜索框（放大镜）。 */
export function FilterField(props: {
  value: string;
  placeholder: string;
  onInput: (text: string) => void;
  search?: boolean;
  class?: string;
  box?: Ref<HTMLInputElement>;
  onKeyDown?: (event: KeyboardEvent) => void;
}) {
  return (
    <label class={`gfilter ${props.class ?? ""}`}>
      <Icon name={props.search ? "search" : "listFilter"} />
      <input
        ref={props.box}
        type="text"
        placeholder={props.placeholder}
        value={props.value}
        spellcheck={false}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onKeyDown={props.onKeyDown}
      />
      {props.value && (
        <button class="gclear" title={t("清除")} onClick={() => props.onInput("")}>
          <Icon name="x" />
        </button>
      )}
    </label>
  );
}

// ---------- 列表加详情 ----------

/** 列表加一块圆角的详情：宽时左右两栏，右边窄于 `below` 上下排；手机宽一次一样，`picked` 是看着详情。`top` 是顶上
 * 的一行（下面可以跟横幅）。 */
export function ListPage(props: {
  top: ComponentChildren;
  list: ComponentChildren;
  detail: ComponentChildren;
  picked: boolean;
  /** 列表多宽（按整块的宽算） */
  wide?: (main: number) => number;
  below?: number;
  class?: string;
}) {
  const [main, ref] = useWidth();
  const phone = narrow.value;
  const stacked = !phone && main > 0 && main < (props.below ?? 700);
  return (
    <div class={`ly-page ${props.class ?? ""}`} ref={ref}>
      {!(phone && props.picked) && props.top}
      <div class={`ly-panes ${stacked ? "stack" : ""}`}>
        {!(phone && props.picked) && (
          <div class="ly-list" style={phone || stacked ? undefined : { flex: `0 0 ${props.wide?.(main) ?? 340}px` }}>
            {props.list}
          </div>
        )}
        {(!phone || props.picked) && (
          <div class="ly-pane">
            <div class="ly-sheet">{props.detail}</div>
          </div>
        )}
      </div>
    </div>
  );
}

/** 顶上的一行：左边一句话或分栏、过滤，右边按钮。 */
export function Top(props: { children: ComponentChildren }) {
  return <div class="ly-top">{props.children}</div>;
}

/** 顶上右边的主按钮（「创建…」「新建工作树…」）。 */
export function CreateButton(props: { text: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button class="btn pri ly-create" disabled={props.disabled} onClick={props.onClick}>
      <Icon name="plus" />
      {props.text}
    </button>
  );
}

/** 列表的一行：标题，下面一行小字，右边一两格（[`Cell`]）。点是选中，双击是 `onEnter`。 */
export function Row(props: {
  title: string;
  small: string;
  on: boolean;
  onPick: () => void;
  onEnter?: () => void;
  menu?: () => MenuEntry[];
  icon?: string;
  /** 字淡一档：目录已经不在的 */
  gone?: boolean;
  children?: ComponentChildren;
}) {
  return (
    <div
      class={`ly-row ${props.on ? "on" : ""} ${props.gone ? "gone" : ""}`}
      onClick={props.onPick}
      onDblClick={props.onEnter}
      onContextMenu={props.menu && ((event) => menu(event, props.menu!()))}
    >
      {props.icon && <Icon name={props.icon} />}
      <span class="ly-words">
        <b>{props.title}</b>
        <small>{props.small}</small>
      </span>
      {props.children}
    </div>
  );
}

/** 一行右边的那一格。 */
export function Cell(props: { tone?: "bad" | "warn"; class?: string; children?: ComponentChildren }) {
  return <span class={`ly-cell ${props.tone ?? ""} ${props.class ?? ""}`}>{props.children}</span>;
}

/** 详情：整块一起滚。换了一个（`at`）从头看起。 */
export function Info(props: { at: string; title: string; meta?: ComponentChildren; acts?: ComponentChildren; children?: ComponentChildren }) {
  return (
    <div class="ly-info" key={props.at}>
      <h2>{props.title}</h2>
      {props.meta && <div class="ly-meta">{props.meta}</div>}
      {props.acts && <div class="ly-acts">{props.acts}</div>}
      {props.children}
    </div>
  );
}

/** 详情里的「⋯」。 */
export function MoreButton(props: { items: () => MenuEntry[] }) {
  return (
    <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, props.items())}>
      <Icon name="more" />
    </button>
  );
}

/** 一段的标题，后面跟个数；右边可以有按钮。 */
export function Head(props: { text: string; count?: string | number; children?: ComponentChildren }) {
  return (
    <div class="ly-head">
      <span>{props.text}</span>
      {props.count !== undefined && props.count !== "" && <span>{props.count}</span>}
      {props.children}
    </div>
  );
}

/** 名称和值，一行一样；空的（`false`）不列。 */
export function Facts(props: { rows: ([string, ComponentChildren] | false)[] }) {
  return (
    <dl class="ly-facts">
      {props.rows.map(
        (row) =>
          row && (
            <div key={row[0]}>
              <dt>{row[0]}</dt>
              <dd>{row[1]}</dd>
            </div>
          ),
      )}
    </dl>
  );
}

/** 面里的一句话：正在读、没有、读不到。 */
export function Nt(props: { children: ComponentChildren }) {
  return <p class="ly-nt">{props.children}</p>;
}
