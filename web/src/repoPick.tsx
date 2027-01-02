// 选项目（同电脑版 fr-ui 的 pick.rs）：上面一排工作区，下面一列能搜的项目。选一个的点了就算，选几个的有「全选」。能放在
// 弹层、对话框里。分组、搜索怎么算对上由核心算（fr-front 的 pick.rs）。
import type { ComponentChildren } from "preact";
import { useCallback, useEffect, useMemo, useRef, useState } from "preact/hooks";
import { pick_flip, pick_shown, pick_tally } from "./core/fr_web";
import { type Cursor, Rolled, SlideRows, SlideStrip, Tick, useFlip } from "./deck";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { PickDrop } from "./pick";
import { autofocus, Dialog } from "./ui";

/** 能选的一个（核心的 `PickItem`）。`note` 是右边的小字。 */
export interface PickItem {
  id: string;
  name: string;
  note: string;
  groups: string[];
}

/** 核心的 `PickOffer`。`key` 空的是全部，`-` 是未加入工作区。 */
export interface PickOffer {
  tabs: { key: string; name: string; count: number }[];
  items: PickItem[];
}

interface Picking {
  offer: PickOffer;
  chosen: string[];
  onChange: (chosen: string[]) => void;
  /** 只选一个；`none`：还能不选，那一行写什么 */
  one?: boolean;
  none?: { text: string; note?: string };
  /** 打开时照哪一组列 */
  group?: string;
  onGroup?: (key: string) => void;
  /** 照什么分的组；不写的是工作区 */
  by?: string;
  /** 接在最下面的 */
  foot?: ComponentChildren;
  /** 工作区一排在外面（新建会话页的顶栏）：这里不摆，照 `group` 列 */
  outer?: boolean;
  /** 搜索不分组，别的组的在名称后面写出是哪个 */
  everywhere?: boolean;
  /** 名称前面画的 */
  lead?: (id: string) => ComponentChildren;
}

/** 「不选」那一行的键 */
const NONE = "\0";

export function ItemPick(props: Picking) {
  const { offer, chosen, one, none } = props;
  const { items } = offer;
  const [query, setQuery] = useState("");
  const [own, setGroup] = useState(props.group ?? "");
  const picked = props.outer ? (props.group ?? "") : own;
  const group = offer.tabs.some((tab) => tab.key === picked) ? picked : "";
  const [cursor, setCursor] = useState<Cursor>({ at: -1 });
  const search = useRef<HTMLInputElement | null>(null);
  // 打开就能打字；回调要是同一个，每次重画换一个会一直抢焦点
  const mount = useCallback((el: HTMLInputElement | null) => {
    search.current = el;
    autofocus(el);
  }, []);
  // 在外面换了组：搜索词清掉，接着能打字
  const was = useRef(picked);
  useEffect(() => {
    if (was.current === picked) return;
    was.current = picked;
    setQuery("");
    setCursor({ at: -1 });
    search.current?.focus();
  }, [picked]);
  const text = useMemo(() => JSON.stringify(items), [items]);
  const found = useMemo(() => pick_shown(text, props.everywhere && query.trim() ? "" : group, query, ""), [text, group, query]);
  // 「不选」排在最前面，搜索、看某一组时不列；搜索不分组的照名字列
  const lead = one && none ? 1 : 0;
  const all = useMemo(() => [...(lead ? [NONE] : []), ...items.map((item) => item.id)], [items, lead]);
  const word = query.trim().toLowerCase();
  const blank = props.everywhere ? !word || (none?.text.toLowerCase().includes(word) ?? false) : !group && !word;
  const show = useMemo(() => [...(lead && blank ? [0] : []), ...Array.from(found, (at) => at + lead)], [found, lead, blank]);
  /** 不在现在这一组里的，写它在哪 */
  const elsewhere = (item: PickItem): string | undefined => {
    if (!props.everywhere || !group || !word) return undefined;
    if (group === "-" ? item.groups.length === 0 : item.groups.includes(group)) return undefined;
    return offer.tabs.find((tab) => tab.key === (item.groups[0] ?? "-"))?.name;
  };
  const tally = JSON.parse(pick_tally(text, found, chosen)) as { on: number; total: number };
  const every = tally.total > 0 && tally.on === tally.total;
  /** 全选时依次打勾：各是第几个 */
  const late = useRef(new Map<string, number>());

  const flip = (index: number) => {
    const id = all[index];
    late.current.clear();
    if (one) props.onChange(id === NONE ? [] : [id]);
    else props.onChange(chosen.includes(id) ? chosen.filter((other) => other !== id) : [...chosen, id]);
  };
  const flipAll = () => {
    const turning = Array.from(found, (at) => items[at].id).filter((id) => chosen.includes(id) === every);
    late.current = new Map(turning.map((id, at) => [id, Math.min(at, 12)]));
    props.onChange(pick_flip(text, found, chosen));
  };
  const key = (event: KeyboardEvent) => {
    if (event.isComposing || show.length === 0) return;
    const way = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (way) {
      event.preventDefault();
      const from = cursor.at < 0 ? (way > 0 ? -1 : show.length) : cursor.at;
      setCursor({ at: Math.max(0, Math.min(show.length - 1, from + way)), keys: true });
    } else if (event.key === "Enter") {
      // 没移到哪一行的：搜过的是头一个
      const at = cursor.at >= 0 ? cursor.at : query.trim() ? 0 : -1;
      if (at < 0) return;
      event.preventDefault();
      flip(show[at]);
    }
  };
  const row = (index: number) => {
    const id = all[index];
    const item = id === NONE ? null : items[index - lead];
    const on = item ? chosen.includes(id) : chosen.length === 0;
    const note = item ? item.note : none?.note;
    const where = item ? elsewhere(item) : undefined;
    return (
      <button type="button" class={`rwb ${one && on ? "on" : ""}`} role={one ? "radio" : "checkbox"} aria-checked={on} tabIndex={-1} onClick={() => flip(index)}>
        {!one && <Tick on={on} late={late.current.get(id)} />}
        {props.lead?.(item ? id : "")}
        <b title={item?.name}>{item ? item.name : none?.text}</b>
        {where && <em>{where}</em>}
        {note && <small title={note}>{note}</small>}
      </button>
    );
  };
  const typed = query.trim();
  return (
    <div class="rpk">
      <div class="psrch">
        <Icon name="search" />
        <input
          ref={mount}
          value={query}
          aria-label={t("筛选项目")}
          placeholder={t("筛选项目")}
          spellcheck={false}
          onInput={(event) => {
            setQuery(event.currentTarget.value);
            setCursor({ at: -1 });
          }}
          onKeyDown={key}
        />
        {query && (
          <button type="button" class="ib" title={t("清除")} onClick={() => setQuery("")}>
            <Icon name="x" />
          </button>
        )}
      </div>
      {offer.tabs.length > 0 && !props.outer && (
        <SlideStrip
          chips
          label={props.by ?? t("工作区")}
          now={group}
          items={offer.tabs.map((tab) => ({ key: tab.key, text: tab.name, count: tab.count }))}
          onPick={(next) => {
            setGroup(next);
            setCursor({ at: -1 });
            props.onGroup?.(next);
          }}
        />
      )}
      {!one && (
        <button type="button" class="rpa" role="checkbox" aria-checked={every ? "true" : tally.on > 0 ? "mixed" : "false"} disabled={tally.total === 0} onClick={flipAll}>
          <Tick on={tally.on > 0} part={!every} />
          <span>{t("全选")}</span>
          <small>
            {tally.on > 0 ? (
              <Rolled n={tally.on} text={tf("已选 {n}/{total}", { n: tally.on, total: tally.total })} />
            ) : (
              <Rolled n={tally.total} text={tf("{n} 个项目", { n: tally.total })} />
            )}
          </small>
        </button>
      )}
      <SlideRows all={all} show={show} now={one ? (chosen[0] ?? (none ? NONE : undefined)) : undefined} cursor={cursor} onCursor={setCursor}>
        {row}
      </SlideRows>
      {show.length === 0 && <div class="rpn">{typed ? tf("未找到「{query}」", { query: typed }) : t("暂无项目|仓库")}</div>}
      {props.foot && <div class="rpfoot">{props.foot}</div>}
    </div>
  );
}

/** 表单里选一个项目的按钮：点了弹出来，选了就关。`text`：按钮上写的。 */
export function ItemDrop(props: Omit<Picking, "one" | "onChange"> & { label: string; text: string; disabled?: boolean; onPick: (id: string) => void }) {
  return (
    <PickDrop plain class="rp" label={props.label} title={props.text} disabled={props.disabled} text={<span class="tx">{props.text}</span>}>
      {(close) => (
        <ItemPick
          {...props}
          one
          onChange={([id = ""]) => {
            close();
            props.onPick(id);
          }}
        />
      )}
    </PickDrop>
  );
}

/** 选几个的对话框：勾了就算，「完成」只是关上。 */
export function ItemDialog(props: Picking & { title: string; onClose: () => void }) {
  return (
    <Dialog title={props.title} width={460} onClose={props.onClose}>
      <ItemPick {...props} />
      <div class="dbtns">
        <button class="btn pri" onClick={props.onClose}>
          {t("完成")}
        </button>
      </div>
    </Dialog>
  );
}

/** 选好的几个，一个一个小牌，点叉去掉。`empty`：一个都没有时写的；`warn`：那算没填好。`last`：最后一个去不掉的原因。 */
export function ItemNames(props: {
  items: PickItem[];
  chosen: string[];
  empty: string;
  warn?: boolean;
  last?: string;
  disabled?: boolean;
  children: ComponentChildren;
  onDrop: (id: string) => void;
}) {
  const list = props.chosen.flatMap((id) => props.items.find((item) => item.id === id) ?? []);
  const kept = list.length === 1 ? props.last : undefined;
  const box = useFlip(list.map((item) => item.id));
  return (
    <div class="nms">
      <span ref={box}>
        {list.map((item) => (
          <span key={item.id} data-k={item.id} class="nm1" title={item.note || undefined}>
            <span>{item.name}</span>
            <button type="button" title={kept ?? t("移除")} aria-label={`${t("移除")} ${item.name}`} disabled={props.disabled || Boolean(kept)} onClick={() => props.onDrop(item.id)}>
              <Icon name="x" />
            </button>
          </span>
        ))}
        {list.length === 0 && (
          <small key="" data-k="" class={props.warn ? "warn" : ""}>
            {props.empty}
          </small>
        )}
      </span>
      {props.children}
    </div>
  );
}
