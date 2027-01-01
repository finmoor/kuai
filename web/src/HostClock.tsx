// 现在几点（标题栏的时间，见 HostStatus.tsx），设置里选时区（同电脑版 zone_pick.rs）。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { my_clock, system_zone, zone_choices, zone_label } from "./core/fr_web";
import { lang, t, tf } from "./i18n";
import { Icon } from "./icons";
import { Popup } from "./ui";
import { applyZone, picked, pickZone, turned } from "./zone";
import "./clock.css";

interface ClockRow {
  /** 「22:34」 */
  time: string;
  /** 「12-30 周三」 */
  day: string;
  /** 「上海 UTC+8」 */
  zone: string;
}
interface Choice {
  name: string;
  city: string;
  note: string;
  offset: string;
  time: string;
}

/** 到了第几分钟：写着现在几点的每到整分重画 */
export const minute = signal(0);
export const seconds = () => Math.floor(Date.now() / 1000);

/** 每到整分走一下，顺带重新读系统的时区；页面藏着时浏览器会拖慢，回来时补一下。 */
export function startClock(): void {
  let timer = 0;
  const beat = () => {
    window.clearTimeout(timer);
    applyZone();
    minute.value = Math.floor(Date.now() / 60_000);
    timer = window.setTimeout(beat, 60_000 - (Date.now() % 60_000) + 20);
  };
  document.addEventListener("visibilitychange", () => !document.hidden && beat());
  beat();
}

/** 我的时间；读了它的每到整分重画。 */
export function myClock(): ClockRow {
  void [minute.value, turned.value, lang.value];
  return JSON.parse(my_clock(seconds())) as ClockRow;
}

/** 设置里的「时区」：点开是能搜的列表。 */
export function ZoneDrop() {
  void [minute.value, turned.value, lang.value];
  const now = seconds();
  const label = zone_label(picked.value, now);
  const text = picked.value ? label : tf("跟随系统（{zone}）", { zone: label });
  return (
    <Popup
      class="zpop"
      button={(open, toggle) => (
        <button type="button" class={`btn h24 pf-drop ${open ? "on" : ""}`} aria-expanded={open} aria-label={tf("时区 {zone}", { zone: text })} onClick={toggle}>
          <span class="tx">{text}</span>
          <Icon name="down" />
        </button>
      )}
    >
      {(close) => <ZoneList close={close} />}
    </Popup>
  );
}

function ZoneList(props: { close: () => void }) {
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus({ preventScroll: true }), []);
  const now = seconds();
  const found = JSON.parse(zone_choices(query, now)) as Choice[];
  const pick = (name: string) => {
    pickZone(name);
    props.close();
  };
  const row = (one: Choice) => {
    const on = picked.value === one.name;
    return (
      <button key={one.name} class={`zrow ${on ? "on" : ""}`} role="option" aria-selected={on} onClick={() => pick(one.name)}>
        <span class="zn">
          <b>{one.city}</b>
          <small>{one.note}</small>
        </span>
        <em>{one.offset}</em>
        <em class="zt">{one.time}</em>
        {on ? <Icon name="check" /> : <i class="zg" />}
      </button>
    );
  };
  return (
    <>
      <label class="gfilter zq">
        <Icon name="search" />
        <input
          ref={input}
          value={query}
          placeholder={t("搜索城市或 UTC 偏移")}
          aria-label={t("搜索城市或 UTC 偏移")}
          spellcheck={false}
          onInput={(event) => setQuery(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Enter" && !event.isComposing && found[0] && pick(found[0].name)}
        />
      </label>
      <div class="zlist" role="listbox">
        {!query.trim() && (
          <>
            {row(JSON.parse(system_zone(now)) as Choice)}
            <div class="psep" />
          </>
        )}
        {found.map(row)}
        {found.length === 0 && <p class="ly-nt zno">{t("没有匹配的时区")}</p>}
      </div>
    </>
  );
}
