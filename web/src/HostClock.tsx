// 标题栏占用左边的钟：我的时间，正看着的主机的不一样时跟在后面（同电脑版 host_clock.rs）；设置里选时区（同 zone_pick.rs）。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { system_zone, two_clocks, zone_choices, zone_label } from "./core/fr_web";
import { lang, t, tf } from "./i18n";
import { Icon } from "./icons";
import { go } from "./state";
import { Popup } from "./ui";
import { applyZone, picked, pickZone, turned } from "./zone";
import "./clock.css";

interface ClockRow {
  who: string;
  time: string;
  day: string;
  zone: string;
}
interface ClockView {
  mine: ClockRow;
  /** 时区一样的没有 */
  host: ClockRow | null;
  host_time: string;
}
interface Choice {
  name: string;
  city: string;
  note: string;
  offset: string;
  time: string;
}

/** 到了第几分钟：写着现在几点的每到整分重画 */
const minute = signal(0);
const seconds = () => Math.floor(Date.now() / 1000);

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

function clocks(): ClockView {
  void [minute.value, turned.value, lang.value];
  return JSON.parse(two_clocks(seconds())) as ClockView;
}

const Row = (props: { icon: string; one: ClockRow }) => (
  <div class="ckr">
    <span>
      <Icon name={props.icon} />
      {props.one.who}
    </span>
    <b>{props.one.time}</b>
    <em>{props.one.day}</em>
    <small title={props.one.zone}>{props.one.zone}</small>
  </div>
);

/** 我的一行，主机的不一样时再一行。窄屏上写在占用弹层里。 */
export function ClockRows() {
  const now = clocks();
  return (
    <div class="ckrs">
      <Row icon="monitor" one={now.mine} />
      {now.host && <Row icon="server" one={now.host} />}
    </div>
  );
}

export function HostClock() {
  const now = clocks();
  const line = (title: string, one: ClockRow) => `${title}　${one.time} ${one.zone}`;
  const said = [line(t("我的时间"), now.mine), ...(now.host ? [line(t("主机时间"), now.host)] : [])].join("\n");
  return (
    <span class={`ckbox ${now.host ? "two" : ""}`}>
      <Popup
        class="p-clock"
        button={(open, toggle) => (
          <button class={`load clk ${open ? "on" : ""}`} aria-label={said} title={open ? undefined : said} onClick={toggle}>
            <span>
              <Icon name="monitor" />
              {now.mine.time}
            </span>
            {now.host && (
              <span class="ckh">
                <Icon name="server" />
                {now.host_time}
              </span>
            )}
          </button>
        )}
      >
        {(close) => (
          <>
            <ClockRows />
            <button
              class="mi"
              onClick={() => {
                close();
                go("/settings/general");
              }}
            >
              <span>{t("更改时区")}</span>
              <Icon name="right" />
            </button>
          </>
        )}
      </Popup>
    </span>
  );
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
