// 界面上写的时间按我的时区（设置里选的，各台共用（look.ts），默认跟随系统），主机的不一样时附上主机的。换算在核心里
// （fr-core 的 zone.rs）；同电脑版 fr_ui::clock。
import { type ReadonlySignal, signal } from "@preact/signals";
import { host_said, set_host_clock, set_zone, zone_offset } from "./core/fr_web";
import { tf } from "./i18n";

const KEY = "kuai.zone";

/** 选的时区（IANA 的名字）；空的是跟随系统。 */
export const picked = signal(localStorage.getItem(KEY) ?? "");
/** 我的、主机的时区变了几次：写着时间的跟着重画 */
const turn = signal(0);
export const turned: ReadonlySignal<number> = turn;

/** 核心装好以后、系统的时区可能变了时调。 */
export function applyZone(): void {
  const system = Intl.DateTimeFormat().resolvedOptions().timeZone ?? "";
  if (set_zone(picked.value, system, -new Date().getTimezoneOffset())) turn.value += 1;
}

export function pickZone(name: string): void {
  if (name) localStorage.setItem(KEY, name);
  else localStorage.removeItem(KEY);
  picked.value = name;
  applyZone();
}

/** 握手里主机的钟；旧版的没有。 */
export function hostClock(clock: unknown): void {
  set_host_clock(clock ? JSON.stringify(clock) : "");
  turn.value += 1;
}

/** 那一刻我的时区比 UTC 快几分钟。 */
export function offsetAt(ms: number): number {
  void turn.value;
  return zone_offset(Math.floor(ms / 1000));
}

export interface Wall {
  year: number;
  month: number;
  day: number;
  /** 1970 年以来第几天：两个时刻差几天 */
  days: number;
  /** 「09:05」 */
  hm: string;
  /** 「09:05:07」 */
  hms: string;
}

export const two = (n: number) => String(n).padStart(2, "0");

/** 那一刻（毫秒）我这里是哪天几点。 */
export function wallAt(ms: number): Wall {
  const at = new Date(ms + offsetAt(ms) * 60_000);
  const hm = `${two(at.getUTCHours())}:${two(at.getUTCMinutes())}`;
  return {
    year: at.getUTCFullYear(),
    month: at.getUTCMonth() + 1,
    day: at.getUTCDate(),
    days: Math.floor(at.getTime() / 86_400_000),
    hm,
    hms: `${hm}:${two(at.getUTCSeconds())}`,
  };
}

export const wallNow = () => wallAt(Date.now());

/** 那一刻主机几点（「主机 12-30 17:00」）；和我这边一样的是空的。 */
export function hostSaid(secs: number): string {
  void turn.value;
  return host_said(secs);
}

/** `text` 是按我的时区写的 `secs`，后面附主机的：「… · 主机 …」。 */
export function beside(text: string, secs: number): string {
  return [text, hostSaid(secs)].filter(Boolean).join(" · ");
}

/** 同上，写在一句话中间的：「…（主机 …）」。 */
export function within(text: string, secs: number): string {
  const host = hostSaid(secs);
  return host ? tf("{text}（{host}）", { text, host }) : text;
}
