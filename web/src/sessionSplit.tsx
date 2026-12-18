// 会话页的并排查看（同电脑版 term_overview/split.rs、fr-term 的 term_split.rs）：2～4 个终端排在一起，
// 格间距 6、格头 26；地址里是焦点格的那个会话，左栏点了不在并排里的就不并排了。对话会话不并排。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { AgentIcon, RowBadge } from "./SideList";
import { go, groups, rowOf, tick, type SessionRow } from "./state";
import { focusTerm, TermView } from "./Term";
import { menu, say, type MenuEntry } from "./ui";

/** 最多、至少几格 */
export const MAX_CELLS = 4;
const MIN_CELLS = 2;

/** 并排着的几个会话、放大着第几格；没在并排是 null。 */
export const split = signal<{ cells: string[]; zoom: number | null } | null>(null);

const url = (id: string) => `/s/${encodeURIComponent(id)}`;

/** 会话 `id` 在并排里。 */
export function inSplit(id: string): boolean {
  return !!split.value?.cells.includes(id);
}

function tooMany(): void {
  say({ text: tf("最多并排查看 {n} 个终端", { n: MAX_CELLS }), info: true });
}

/** 菜单里写的终端名字：太长的截短（同电脑版 `menu_name`）。 */
function menuName(name: string): string {
  const chars = Array.from(name);
  return chars.length > 24 ? `${chars.slice(0, 24).join("")}…` : name;
}

/** 能拿来并排的终端（同电脑版 `split_choices`）：按仓库分组，现在看着的那个仓库在前；`base` 是要和它并排的
 *  那个（不列它），并排着时列还没在并排里的。 */
function choices(base: string | null): { name: string; rows: SessionRow[] }[] {
  const taken = split.value?.cells ?? (base ? [base] : []);
  const here = base ? groups.value.find((group) => group.sessions.some((row) => row.id === base))?.key : undefined;
  const seen = new Set<string>();
  const out = groups.value
    .map((group) => {
      const rows = group.sessions.filter((row) => !row.chat && !taken.includes(row.id) && !seen.has(row.id));
      rows.forEach((row) => seen.add(row.id));
      return { key: group.key, name: group.name, rows };
    })
    .filter((group) => group.rows.length > 0);
  out.sort((a, b) => Number(b.key === here) - Number(a.key === here));
  return out;
}

/** 挑一个终端来并排的菜单（并排时的「添加」、右键的「并排查看 ▸」）：按仓库分组，行尾写状态。 */
function choiceMenu(base: string | null): MenuEntry[] {
  const list = choices(base);
  if (list.length === 0) return [{ text: t("没有其他终端"), disabled: true }];
  const items: MenuEntry[] = [];
  list.forEach((group, at) => {
    if (at > 0) items.push({ sep: true });
    items.push({ text: group.name, head: true });
    for (const row of group.rows) items.push({ text: row.title, trail: row.side.text, run: () => pair(base, row.id) });
  });
  return items;
}

/** 右键菜单里并排的那一项（同电脑版 `split_entry`）。`shown`：右边显示着的会话。 */
export function splitEntry(row: SessionRow, shown: string | null): MenuEntry | null {
  if (row.chat) return null;
  const now = split.value;
  if (now) {
    return now.cells.includes(row.id)
      ? { text: t("移出并排"), run: () => removeCell(row.id) }
      : { text: t("加入并排"), run: () => pair(null, row.id) };
  }
  const base = shown && shown !== row.id ? rowOf(shown) : undefined;
  if (base && !base.chat) return { text: tf("与「{name}」并排", { name: menuName(base.title) }), run: () => pair(base.id, row.id) };
  if (choices(row.id).length === 0) return null;
  return { text: t("并排查看"), children: choiceMenu(row.id), size: { min: 240 } };
}

/** 把 `id` 和 `base` 并排（并排着时是加一格），新加的那一格是焦点格（同电脑版 `split_pair`）。 */
export function pair(base: string | null, id: string): void {
  const now = split.value;
  if (now) {
    if (!now.cells.includes(id)) {
      if (now.cells.length >= MAX_CELLS) return tooMany();
      split.value = { cells: [...now.cells, id], zoom: null };
    } else split.value = { ...now, zoom: null };
    go(url(id), true);
    return;
  }
  if (!base || base === id) {
    go(url(id));
    return;
  }
  split.value = { cells: [base, id], zoom: null };
  go(url(id), true);
}

/** 把一格移出并排；只剩一格时回到单个（同电脑版 `remove_cell`）。`focus`：现在的焦点格。 */
export function removeCell(id: string, focus = currentFocus()): void {
  const now = split.value;
  if (!now) return;
  const at = now.cells.indexOf(id);
  if (at < 0) return;
  const cells = now.cells.filter((one) => one !== id);
  const next = focus === id ? (cells[at] ?? cells[cells.length - 1]) : focus;
  split.value = cells.length < MIN_CELLS ? null : { cells, zoom: null };
  if (next && next !== focus) go(url(next), true);
}

/** 退出并排：回到单个，显示焦点格里的那个。 */
export function exitSplit(): void {
  split.value = null;
}

function currentFocus(): string | null {
  const path = location.pathname.match(/^\/s\/([^/]+)/);
  return path ? decodeURIComponent(path[1]) : null;
}

/** 正往格子里输入（焦点在某一格的终端里）。 */
function typing(): boolean {
  return !!document.activeElement?.closest(".sp-cell .termwrap");
}

/** 并排着的几个；`focus` 是焦点格的会话（地址里的）。 */
export function SessionSplit(props: { focus: string }) {
  void tick.value;
  const now = split.value!;
  const [typingNow, setTyping] = useState(typing());
  // 并排里的会话没了（结束、归档）：移出，剩一格回到单个
  const gone = now.cells.filter((id) => !rowOf(id));
  useEffect(() => {
    for (const id of gone) removeCell(id, props.focus);
  }, [gone.join(",")]);
  useEffect(() => {
    const update = () => setTyping(typing());
    // 格子里的终端比这里先拿到焦点
    update();
    document.addEventListener("focusin", update);
    document.addEventListener("focusout", update);
    return () => {
      document.removeEventListener("focusin", update);
      document.removeEventListener("focusout", update);
    };
  }, []);
  const cells = now.cells.filter((id) => rowOf(id));
  const focus = Math.max(0, cells.indexOf(props.focus));
  const shown = now.zoom !== null && now.zoom < cells.length ? [now.zoom] : cells.map((_, at) => at);
  const full = cells.length >= MAX_CELLS;
  const more = choices(null).length > 0;
  const target = rowOf(cells[focus] ?? "")?.title;
  // 点格子、放大：焦点格换成它，光标进去（同电脑版 `focus_cell`）
  const pick = (at: number) => {
    if (cells[at] !== props.focus) go(url(cells[at]), true);
    requestAnimationFrame(() => focusTerm(cells[at]));
  };
  const zoom = (at: number) => {
    split.value = { cells: now.cells, zoom: now.zoom === at ? null : at };
    pick(at);
  };
  const grid = shown.map((at) => (
    <Cell
      key={cells[at]}
      id={cells[at]}
      focused={at === focus}
      zoomed={now.zoom === at}
      onFocus={() => pick(at)}
      onZoom={() => zoom(at)}
      onClose={() => removeCell(cells[at], props.focus)}
    />
  ));
  return (
    <div class="sp-page">
      <div class="sp-bar">
        <Icon name="cols" />
        <span class="sp-title">{t("并排查看")}</span>
        <span class="sp-count">{tf("{n} 个", { n: cells.length })}</span>
        <span class="sp" />
        <span class={`sp-hint ${typingNow ? "on" : ""}`}>
          {typingNow ? tf("输入中 · {key} 回到侧栏", { key: "F6" }) : tf("按 {key} 或点击格子输入", { key: "F6" })}
        </span>
        <button
          class="btn bsm"
          disabled={full || !more}
          title={full ? tf("最多并排查看 {n} 个终端", { n: MAX_CELLS }) : !more ? t("没有其他终端可并排查看") : undefined}
          onClick={(event) => menu(event.currentTarget, choiceMenu(null), { min: 240 })}
        >
          <Icon name="plus" />
          {t("添加")}
          <Icon name="down" class="pcaret" />
        </button>
        <button class="btn bsm" title={t("仅显示焦点终端")} onClick={exitSplit}>
          <Icon name="max" />
          {t("退出并排")}
        </button>
      </div>
      <div class="sp-body">{layout(grid)}</div>
      <div class="sp-foot">
        <span>
          <b>F6</b>
          {t("在侧栏和窗格之间切换")}
        </span>
        <span>
          <b>Ctrl+Alt+←→</b>
          {t("换格子")}
        </span>
        <span>
          <b>{t("双击格头")}</b>
          {t("放大")}
        </span>
        <span class="sp" />
        {target && <span class="sp-target">{tf("输入目标：{name}", { name: target })}</span>}
      </div>
    </div>
  );
}

/** 按格数排（同电脑版 `grid`）：2 个左右分，3 个左边一大、右边两小，4 个四格。 */
function layout(cells: preact.JSX.Element[]) {
  if (cells.length <= 2) return <div class="sp-row">{cells}</div>;
  if (cells.length === 3) {
    return (
      <div class="sp-row">
        <div class="sp-col">{cells[0]}</div>
        <div class="sp-col">{cells.slice(1)}</div>
      </div>
    );
  }
  return (
    <div class="sp-col">
      <div class="sp-row">{cells.slice(0, 2)}</div>
      <div class="sp-row">{cells.slice(2)}</div>
    </div>
  );
}

/** 一格（同电脑版 `cell`）：格头（圆点、名字、仓库、状态、放大或还原、移出）和下面的终端；点格子换焦点，
 *  双击格头放大、还原。 */
function Cell(props: { id: string; focused: boolean; zoomed: boolean; onFocus: () => void; onZoom: () => void; onClose: () => void }) {
  const row = rowOf(props.id);
  const group = groups.value.find((one) => one.sessions.some((other) => other.id === props.id));
  if (!row) return null;
  return (
    <div class={`sp-cell ${props.focused ? "on" : ""}`} onMouseDown={props.onFocus}>
      <div
        class="sp-head"
        title={t("单击选中，双击放大或还原")}
        onDblClick={(event) => {
          event.stopPropagation();
          props.onZoom();
        }}
      >
        <AgentIcon look={row.side} />
        <span class="sp-name">{row.title}</span>
        <span class="sp-place">{group?.kind === "scratch" ? "" : group?.name}</span>
        <span class="sp" />
        <RowBadge look={row.side} />
        <button
          class="sp-tool"
          title={props.zoomed ? t("还原") : t("放大")}
          onMouseDown={(event) => event.stopPropagation()}
          onClick={props.onZoom}
        >
          <Icon name={props.zoomed ? "min" : "full"} />
        </button>
        <button class="sp-tool" title={t("从并排中移除")} onMouseDown={(event) => event.stopPropagation()} onClick={props.onClose}>
          <Icon name="x" />
        </button>
      </div>
      <TermView id={props.id} asleep={row.state === "asleep"} quiet={!props.focused} head={() => null} />
    </div>
  );
}

/** 并排时 Ctrl+Alt+方向键（输入时、在侧栏上都行）、输入时 Ctrl+Shift+↑↓ 在几格之间换（同电脑版 `on_key_first`）。
 *  换了的返回 true。 */
export function splitKey(event: KeyboardEvent): boolean {
  const now = split.value;
  const focus = currentFocus();
  if (!now || !focus || !now.cells.includes(focus)) return false;
  const cells = event.ctrlKey && event.altKey && !event.shiftKey && !event.metaKey;
  const hop = event.ctrlKey && event.shiftKey && !event.altKey && !event.metaKey && (event.key === "ArrowUp" || event.key === "ArrowDown");
  if (!cells && !(hop && typing())) return false;
  const forward = event.key === "ArrowRight" || event.key === "ArrowDown";
  if (!forward && event.key !== "ArrowLeft" && event.key !== "ArrowUp") return false;
  const n = now.cells.length;
  const at = now.cells.indexOf(focus);
  const next = now.cells[forward ? (at + 1) % n : (at + n - 1) % n];
  event.preventDefault();
  event.stopPropagation();
  const into = typing();
  go(url(next), true);
  if (into) requestAnimationFrame(() => focusTerm(next));
  return true;
}

/** 地址换了：看的不是并排里的会话就不并排了（同电脑版 `leave_split`）。 */
export function syncSplit(page: string, id: string | null): void {
  if (split.value && (page !== "session" || !id || !split.value.cells.includes(id))) split.value = null;
}
