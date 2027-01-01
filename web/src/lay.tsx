// 各页共用的几样（同电脑版 fr-ui/src/lay.rs、history/view.rs 的 pane_bar）：尺寸都在 lay.css。
import type { ComponentChildren, Ref } from "preact";
import { useEffect, useRef } from "preact/hooks";
import { Icon } from "./icons";
import { t } from "./i18n";
import { narrow } from "./state";
import { menu, type MenuEntry, Switch, useWidth } from "./ui";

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

/** 筛选用的一块小牌：选中的有底，后面跟个数。 */
export function PickChip(props: { text: string; count?: number; on: boolean; faint?: boolean; tip?: string; onClick: () => void }) {
  return (
    <button class={`ly-pick ${props.on ? "on" : ""} ${props.faint ? "faint" : ""}`} aria-pressed={props.on} title={props.tip || undefined} onClick={props.onClick}>
      {props.text}
      {props.count !== undefined && <span>{props.count}</span>}
    </button>
  );
}

/** 占一页的页头：标题，后面一句小字，右边一排按钮（主按钮在最右）。`onBack` 是标题前的返回。 */
export function PageHead(props: { title: string; note?: string; onBack?: () => void; children?: ComponentChildren }) {
  return (
    <div class="ly-ph">
      {props.onBack && (
        <button class="ib" title={t("返回")} onClick={props.onBack}>
          <Icon name="left" />
        </button>
      )}
      <div class="ly-pht">
        <h2>{props.title}</h2>
        {props.note && <small>{props.note}</small>}
      </div>
      {props.children}
    </div>
  );
}

/** 要留意的一条：淡底，前面一个图标，后面一句话和按钮。 */
export function Strip(props: { icon: string; tone?: "warn" | "bad"; children: ComponentChildren }) {
  return (
    <div class={`ly-strip ${props.tone ?? ""}`}>
      <Icon name={props.icon} />
      {props.children}
    </div>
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
export function CreateButton(props: { text: string; title?: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button class="btn pri ly-create" title={props.title} disabled={props.disabled} onClick={props.onClick}>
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
  /** 自己画的图标 */
  lead?: ComponentChildren;
  /** 字淡一档：目录已经不在的 */
  gone?: boolean;
  /** 名字用次要的字色：停用的 */
  off?: boolean;
  children?: ComponentChildren;
}) {
  return (
    <div
      class={`ly-row ${props.on ? "on" : ""} ${props.gone ? "gone" : ""} ${props.off ? "off" : ""}`}
      onClick={props.onPick}
      onDblClick={props.onEnter}
      onContextMenu={props.menu && ((event) => menu(event, props.menu!()))}
    >
      {props.icon && <Icon name={props.icon} />}
      {props.lead}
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
export function MoreButton(props: { disabled?: boolean; items: () => MenuEntry[] }) {
  return (
    <button class="ib" disabled={props.disabled} title={t("更多")} onClick={(event) => menu(event.currentTarget, props.items())}>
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

// ---------- 占一页的表单 ----------

/** 占一页的表单：顶上标题、右边一排按钮（主按钮在最右），下面表单和 [`FormCard`] 并排，卡片放不下时排到表单下面。
 * 手机宽按钮在底下，`onBack` 是标题前的返回。 */
export function FormPage(props: {
  title: string;
  buttons: ComponentChildren;
  card: ComponentChildren;
  onBack: () => void;
  onKeyDown?: (event: KeyboardEvent) => void;
  children: ComponentChildren;
}) {
  const phone = narrow.value;
  return (
    <div class="ly-form">
      <PageHead title={props.title} onBack={phone ? props.onBack : undefined}>
        {!phone && props.buttons}
      </PageHead>
      <div class="ly-fscroll">
        <div class="ly-fbody">
          <div class="ly-fields" onKeyDown={props.onKeyDown}>
            {props.children}
          </div>
          {props.card}
        </div>
      </div>
      {phone && <div class="ly-ffoot">{props.buttons}</div>}
    </div>
  );
}

/** 表单的一行：左边名称，右边填的地方，下面可以带一句话、一个小按钮（`aside`）。没有名称的也让出那一列。 */
export function FormLine(props: { label?: string; aside?: ComponentChildren; children: ComponentChildren }) {
  return (
    <div class="ly-fr">
      <span class="ly-fl">{props.label}</span>
      <div class="ly-fb">
        {props.children}
        {props.aside}
      </div>
    </div>
  );
}

/** 一行开关，旁边一句小字。 */
export function SwitchLine(props: { label: string; note?: string; on: boolean; onChange: (on: boolean) => void }) {
  return (
    <FormLine label={props.label}>
      <span class="ly-fsw">
        <Switch small on={props.on} label={props.label} onChange={props.onChange} />
        {props.note && <FormNote>{props.note}</FormNote>}
      </span>
    </FormLine>
  );
}

/** 「高级选项」那一行：点了展开、收起，收着时旁边写改过的几项。 */
export function AdvancedHead(props: { open: boolean; summary?: string | null; onToggle: () => void }) {
  return (
    <div class="ly-adv">
      <button type="button" aria-expanded={props.open} onClick={props.onToggle}>
        {t("高级选项")}
        <Icon name={props.open ? "down" : "right"} />
      </button>
      {!props.open && props.summary && <span>{props.summary}</span>}
    </div>
  );
}

/** 表单里填的地方下面、旁边的一句小字。 */
export function FormNote(props: { children: ComponentChildren }) {
  return <p class="ly-fnote">{props.children}</p>;
}

/** 表单右边淡底的卡片（连接路径、主机要求）。`at` 变了（出了结果）滚到看得见。 */
export function FormCard(props: { at?: string; children: ComponentChildren }) {
  const box = useRef<HTMLDivElement>(null);
  const first = useRef(props.at);
  useEffect(() => {
    if (props.at !== first.current) box.current?.scrollIntoView({ block: "nearest" });
    first.current = props.at;
  }, [props.at]);
  return (
    <div class="ly-fcard" ref={box}>
      {props.children}
    </div>
  );
}

/** 卡片最上面一行：连到哪了（点，或者正在连的筷子）和一句话。 */
export function CardHead(props: { mark: "now" | "ok" | "bad"; text: string }) {
  return (
    <h4 class="ly-chead">
      {props.mark === "now" ? <i class="spin" /> : <i class={`ly-dot ${props.mark}`} />}
      <span>{props.text}</span>
    </h4>
  );
}

/** 卡片里的几行：左边名称（`tight` 是窄一点的那一列），右边一句。 */
export function CardRows(props: { rows: [string, string][]; tight?: boolean }) {
  return (
    <>
      {props.rows.map(([name, value]) => (
        <div key={name} class={`ly-crow ${props.tight ? "tight" : ""}`}>
          <span>{name}</span>
          <span>{value}</span>
        </div>
      ))}
    </>
  );
}
