// 插件库里有哪些（`plugin.store.list`）：插件库、介绍、插件源、托管平台页读的是同一份，由主机去各个插件源取。
import { signal } from "@preact/signals";
import { plugin_store_failed } from "./core/fr_web";
import { loadPlugins } from "./plugins";
import { call, can, handshake, link } from "./state";
import { reason } from "./ui";
import { offsetAt } from "./zone";

/** 主机回的原样；还没读到过是空的 */
export const listing = signal("");
export const reading = signal(false);
/** 还没读到时交给核心的 */
export const NONE = '{"plugins":[]}';

/** 在取的路上插件源加了、移除了：那一份里没有，取完再要一遍 */
let again = false;

/** 各个源的内容是哪一份的。 */
function stamps(): string {
  const { sources = [] } = JSON.parse(listing.value || NONE) as { sources?: { url: string; fetched: number }[] };
  return JSON.stringify(sources.map((one) => [one.url, one.fetched]));
}

async function take(ask: { refresh?: boolean; kept?: boolean }): Promise<void> {
  const last = stamps();
  listing.value = JSON.stringify(await call("plugin.store.list", ask));
  // 有一个源换了一份：装着的有没有新版，主机照它又看了一遍
  if (stamps() !== last) void loadPlugins();
}

/** 读一遍；`refresh` 是让主机现在就去取，不管隔了多久。连不上主机的也写成没读成。 */
export async function loadListing(refresh: boolean): Promise<void> {
  if (link.value.phase !== "live" || !can("plugins") || reading.value) return;
  reading.value = true;
  try {
    // 头一次先画主机手上的，取新的可能要等一阵
    if (!listing.value) await take({ kept: true });
    await take({ refresh });
    if (again) await take({ kept: true });
  } catch (err) {
    listing.value = plugin_store_failed(listing.value, reason(err));
  } finally {
    again = false;
    reading.value = false;
  }
}

/** 插件源加了、移除了：主机手上已经是新的。 */
export async function sourcesChanged(): Promise<void> {
  again = reading.value;
  await take({ kept: true });
}

/** 核心要的：主机的系统、现在几点。 */
export function here(): string {
  return JSON.stringify({ os: handshake()?.os ?? "", now: Date.now(), zone: offsetAt(Date.now()) });
}

/** 认得托管平台 `forge`（平台的名字）的插件，和它在哪个插件源里（官方的是空的）；没有、还没读到是 null。 */
export function forgePlugin(forge: string): { name: string; source: string } | null {
  type Item = { name: string; source: string; official?: boolean; blocked?: string; offers?: { kind: string; name: string }[] };
  const { plugins = [] } = JSON.parse(listing.value || NONE) as { plugins?: Item[] };
  const one = plugins.find((it) => !it.blocked && it.offers?.some((offer) => offer.kind === "forge" && offer.name === forge));
  return one ? { name: one.name, source: one.official ? "" : one.source } : null;
}
