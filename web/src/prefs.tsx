// 设置、「管理此主机」各页共用的几样（同电脑版 fr-ui/src/prefs.rs）：页头不动，下面一列自己滚；一组是一块淡底的圆角，
// 里面一项一行，左边名称和一句说明，右边控件。
import type { ComponentChildren, Ref, TargetedMouseEvent } from "preact";
import { Icon } from "./icons";
import { t } from "./i18n";
import { PageHead } from "./lay";
import { go, narrow } from "./state";
import { menu, type MenuEntry } from "./ui";
import "./prefs.css";

/** 占一页的。`wide`：仓库、插件、快捷键这几页宽一档；`back`：手机宽时标题前的返回到哪里，`onBack` 是一直有的返回；
 * `side` 是页头右边的按钮。 */
export function PrefPage(props: {
  title?: string;
  note?: string;
  side?: ComponentChildren;
  wide?: boolean;
  back?: string;
  onBack?: () => void;
  /** 自己画的页头，代替标题那一行 */
  head?: ComponentChildren;
  /** 页头下面不跟着滚的一行（分栏、搜索） */
  bar?: ComponentChildren;
  /** 浮在下面的一条（选了几项、能做什么） */
  foot?: ComponentChildren;
  class?: string;
  box?: Ref<HTMLDivElement>;
  children?: ComponentChildren;
}) {
  const { back } = props;
  return (
    <div class={`pf-page ${props.class ?? ""}`} ref={props.box}>
      {props.head ?? (
        <PageHead title={props.title ?? ""} note={props.note} onBack={props.onBack ?? (narrow.value && back ? () => go(back) : undefined)}>
          {props.side}
        </PageHead>
      )}
      {props.bar && <div class={`pf-bar ${props.wide ? "wide" : ""}`}>{props.bar}</div>}
      <div class="pf-scroll">
        <div class={`pf-col ${props.wide ? "wide" : ""}`}>{props.children}</div>
      </div>
      {props.foot}
    </div>
  );
}

/** 一组的标题，后面可以带个数、一句话（`note`），右边带按钮（`children`）。 */
export function Heading(props: { title: string; count?: number | string; note?: string; warn?: boolean; children?: ComponentChildren }) {
  return (
    <div class="pf-h">
      <span>{props.title}</span>
      {props.count !== undefined && <span>{props.count}</span>}
      {props.note && <small class={props.warn ? "warn" : ""}>{props.note}</small>}
      {props.children && (
        <>
          <span class="sp" />
          {props.children}
        </>
      )}
    </div>
  );
}

/** 标题加一块；和下一组隔开。 */
export function Section(props: { title?: string; count?: number | string; note?: string; warn?: boolean; side?: ComponentChildren; id?: string; children: ComponentChildren }) {
  return (
    <section class="pf-sec" id={props.id}>
      {props.title && (
        <Heading title={props.title} count={props.count} note={props.note} warn={props.warn}>
          {props.side}
        </Heading>
      )}
      {props.children}
    </section>
  );
}

/** 淡底的圆角一块：几行，行之间一条细线。 */
export function Card(props: { class?: string; children: ComponentChildren }) {
  return <div class={`pf-card ${props.class ?? ""}`}>{props.children}</div>;
}

/** 淡底的圆角一块，里面是一张表：行之间不画线，指着的那行变色（[`ListRow`]）。 */
export function List(props: { class?: string; children: ComponentChildren }) {
  return <div class={`pf-list ${props.class ?? ""}`}>{props.children}</div>;
}

/** 表里的一行。 */
export function ListRow(props: { class?: string; onClick?: () => void; menu?: () => MenuEntry[]; children: ComponentChildren }) {
  const { onClick } = props;
  // 能点的 Tab 停得到，Enter、空格同点一下；焦点在行里的按钮上时归那个按钮
  const press = (event: KeyboardEvent) => {
    if (event.target !== event.currentTarget || (event.key !== "Enter" && event.key !== " ")) return;
    event.preventDefault();
    onClick?.();
  };
  return (
    <div
      class={`pf-row ${onClick ? "click" : ""} ${props.class ?? ""}`}
      role={onClick && "button"}
      tabIndex={onClick && 0}
      onClick={onClick}
      onKeyDown={onClick && press}
      onContextMenu={props.menu && ((event) => menu(event, props.menu!()))}>
      {props.children}
    </div>
  );
}

/** 一行里的名字和下面一句小字。 */
export function Words(props: { title: ComponentChildren; small?: ComponentChildren; tone?: "bad" | "warn" }) {
  return (
    <span class="ly-words">
      <b>{props.title}</b>
      {props.small && <small class={props.tone}>{props.small}</small>}
    </span>
  );
}

/** 一项的名称和说明。 */
export function Name(props: { title: ComponentChildren; note?: ComponentChildren; tone?: "warn" | "bad" }) {
  return (
    <div class="pf-name">
      <b>{props.title}</b>
      {props.note && <small class={props.tone}>{props.note}</small>}
    </div>
  );
}

/** 一行：左边名称和一句说明，右边控件。`sub`：管的是上面那一项，缩进一截；`off`：灰着；`below`：控件在名称下面占满；`more`：
 * 接在这一行下面的几句。 */
export function Line(props: { title: ComponentChildren; note?: ComponentChildren; tone?: "warn" | "bad"; sub?: boolean; off?: boolean; below?: boolean; more?: ComponentChildren; children?: ComponentChildren }) {
  const line = (
    <div class={`pf-line ${props.below ? "below" : ""} ${props.sub ? "sub" : ""} ${props.off ? "off" : ""}`}>
      <Name title={props.title} note={props.note} tone={props.tone} />
      {props.children && <div class="pf-ctl">{props.children}</div>}
    </div>
  );
  if (!props.more) return line;
  return (
    <div>
      {line}
      <div class="pf-more">{props.more}</div>
    </div>
  );
}

/** 整行自己画的，四边让开和别的行一样多。 */
export function Free(props: { class?: string; children: ComponentChildren }) {
  return <div class={`pf-free ${props.class ?? ""}`}>{props.children}</div>;
}

/** 组里没有东西时写的一句。 */
export function Nothing(props: { children: ComponentChildren }) {
  return <div class="pf-none">{props.children}</div>;
}

/** 页首的一句说明。 */
export function Lead(props: { children: ComponentChildren }) {
  return <p class="pf-lead">{props.children}</p>;
}

/** 一组下面的一排按钮。 */
export function Acts(props: { children: ComponentChildren }) {
  return <div class="pf-acts">{props.children}</div>;
}

/** 页面里的按钮（组件库的 small）。 */
export function Btn(props: { icon?: string; tone?: "pri" | "dgr"; ghost?: boolean; busy?: boolean; title?: string; disabled?: boolean; onClick?: (event: TargetedMouseEvent<HTMLButtonElement>) => void; children: ComponentChildren }) {
  return (
    <button type="button" class={`btn h24 ${props.tone ?? ""} ${props.ghost ? "ghost" : ""}`} title={props.title} disabled={props.disabled} onClick={props.onClick}>
      {props.busy ? <i class="spin" /> : props.icon && <Icon name={props.icon} />}
      {props.children}
    </button>
  );
}

/** 页头上的「刷新」：在读时换成筷子。 */
export function RefreshButton(props: { busy: boolean; title?: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button class="ib pf-refresh" title={props.title ?? t("刷新")} disabled={props.disabled ?? props.busy} onClick={props.onClick}>
      {props.busy ? <i class="spin sm" /> : <Icon name="refresh" />}
    </button>
  );
}

/** 页头上的次要按钮。 */
export function Aside(props: { icon?: string; busy?: boolean; title?: string; disabled?: boolean; onClick?: (event: TargetedMouseEvent<HTMLButtonElement>) => void; children: ComponentChildren }) {
  return (
    <button class="btn h30" title={props.title} disabled={props.disabled} onClick={props.onClick}>
      {props.busy ? <i class="spin" /> : props.icon && <Icon name={props.icon} />}
      {props.children}
    </button>
  );
}

// ---------- 控件 ----------

/** 选项一共这么宽（汉字算 2）以内、不超过三个的并排成分段控件，不用下拉 */
const SEGS = 18;
const wide = (text: string) => [...text].reduce((sum, one) => sum + (one.charCodeAt(0) < 128 ? 1 : 2), 0);

/** 选一个：短的并排，长的是下拉。选项是（值，写什么）。 */
export function Choice<T extends string | number>(props: { label?: string; options: [T, string][]; value: T; disabled?: boolean; font?: (value: T) => string | undefined; onPick: (value: T) => void }) {
  const { options, value, onPick } = props;
  if (options.length <= 3 && options.reduce((sum, [, text]) => sum + wide(text), 0) <= SEGS && !props.disabled) {
    return (
      <span class="seg" aria-label={props.label}>
        {options.map(([key, text]) => (
          <button key={key} class={key === value ? "on" : ""} aria-pressed={key === value} onClick={() => onPick(key)}>
            {text}
          </button>
        ))}
      </span>
    );
  }
  const now = options.find(([key]) => key === value)?.[1] ?? String(value);
  const style = props.font?.(value) ? { fontFamily: `"${props.font(value)}"` } : undefined;
  return (
    <Drop
      label={props.label}
      text={<span style={style}>{now}</span>}
      disabled={props.disabled}
      items={() =>
        options.map(([key, text]): MenuEntry => ({ text, font: props.font?.(key), on: key === value, run: () => onPick(key) }))
      }
    />
  );
}

/** 点了出菜单的按钮：写着选着的，后面一个箭头。 */
export function Drop(props: { label?: string; icon?: ComponentChildren; text: ComponentChildren; disabled?: boolean; items: () => MenuEntry[]; min?: number }) {
  return (
    <button type="button" class="btn h24 pf-drop" aria-label={props.label} disabled={props.disabled} onClick={(event) => menu(event.currentTarget, props.items(), { end: true, min: props.min })}>
      {props.icon}
      <span class="tx">{props.text}</span>
      <Icon name="down" />
    </button>
  );
}

/** 加减：到头了按不动。 */
export function Stepper(props: { label: string; value: number; min: number; max: number; step?: number; disabled?: boolean; onChange: (value: number) => void }) {
  const { value, min, max, step = 1 } = props;
  const one = (icon: string, name: string, to: number) => (
    <button aria-label={`${props.label} ${name}`} disabled={props.disabled || to < min || to > max} onClick={() => props.onChange(to)}>
      <Icon name={icon} />
    </button>
  );
  return (
    <span class="pf-step">
      {one("minus", t("减小"), value - step)}
      <i>{value}</i>
      {one("plus", t("增大"), value + step)}
    </span>
  );
}
