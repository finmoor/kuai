// 窗口的主机（标题栏主机菜单里的）：自己加的在前，插件自动列出的一个来源一段；各台怎么接入。算在核心里（fr-front 的
// servers.rs）。
import { computed, signal } from "@preact/signals";
import { server_menu } from "./core/fr_web";
import { Icon } from "./icons";
import { PluginMark } from "./pluginMark";
import { core, learnName, machine, quietOn, tick, via } from "./state";

/** 一种接入方式；SSH 的 `id` 是空的。 */
export interface ReachWay {
  id: string;
  name: string;
  icon: string;
}

/** 名单里的一台怎么接入。 */
export interface ServerWay extends ReachWay {
  /** 缺的插件的名字 */
  missing: string;
  /** 自动列出它的来源：名字、`插件/编号`；自己加的是空的 */
  source: string;
  source_id: string;
}

export interface ServerItem {
  id: string;
  name: string;
  way: ServerWay;
  disabled: boolean;
  /** 来源说它现在没开着 */
  off: boolean;
  /** 连过的：机器标识 */
  machine: string;
}

/** 一段：自己加的 `id` 是空的，来源的是 `插件/编号`。 */
export interface ServerGroup {
  id: string;
  name: string;
  /** 名字下面写的一句：正在列、没列成、一台也没有 */
  note: string;
  servers: ServerItem[];
}

/** 插件自动列出的（编号是 `插件.来源.它自己的`，自己加的没有点）：只读。`chain` 是从登录的这台算起的。 */
export function listedHost(chain: string): boolean {
  return chain.slice(chain.lastIndexOf(">") + 1).includes(".");
}

/** 接入方式的图标；缺插件的是断开的插头。 */
export function WayIcon(props: { way: ReachWay & { missing?: string } }) {
  const { way } = props;
  if (way.missing) return <Icon name="unplug" />;
  return way.id ? <PluginMark svg={way.icon} /> : <Icon name="server" />;
}

/** 现在看着的这台名单里的。 */
export const groupsHere = computed<ServerGroup[]>(() => {
  void tick.value;
  const host = core();
  return host ? (JSON.parse(server_menu(host.store(), machine())) as ServerGroup[]) : [];
});

/** 登录的这台名单里的：看着别的主机时另问一次。 */
export const groupsHome = signal<ServerGroup[]>([]);
/** 登录的这台的机器标识，同上 */
const homeMachine = signal("");

/** 只能经看着的这台连的（同电脑版 `relay_keys`）：是登录的这台、登录的这台名单里有的不算。 */
export const relaysHere = computed<ServerGroup[]>(() => {
  if (!via || !homeMachine.value) return [];
  const known = new Set([homeMachine.value, ...groupsHome.value.flatMap((group) => group.servers.map((one) => one.machine))]);
  const beyond = (one: ServerItem) => !one.machine || !known.has(one.machine);
  return groupsHere.value.map((group) => ({ ...group, servers: group.servers.filter(beyond) })).filter((group) => group.servers.length > 0);
});

export async function loadGroupsHome(): Promise<void> {
  try {
    const { conn, hello } = await quietOn("");
    try {
      const store = await conn.call("state.get", {});
      if (!via.includes(">")) learnName(store);
      homeMachine.value = hello.machine;
      groupsHome.value = JSON.parse(server_menu(JSON.stringify(store), hello.machine)) as ServerGroup[];
    } finally {
      conn.close();
    }
  } catch {
    // 没问到的：菜单照上次的列
  }
}
