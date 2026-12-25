// 开着的插件页面、面板（`plugin.view.open`：一直不结束的流，内容一变就来一块）：各块画成什么由核心算
// （`PluginView`），按钮、表单、左栏的选择经这里交给插件。断了重连、插件退出后接着上次选的那一项。
import { useEffect, useRef, useState } from "preact/hooks";
import type { FileView } from "./chat-types";
import { ApiError, Disconnected } from "./conn";
import { link_by, PluginView, plugin_tabs, plugin_tabs_fit } from "./core/fr_web";
import type { FormCell, Typed } from "./PluginForm";
import { pluginWork, type Outcome, type ViewProgress } from "./pluginWork";
import { connection, generation, link, machine } from "./state";
import { reason } from "./ui";

/** 标题栏上的一个页面，会话详情里的一个面板（同公用层 `ViewTab`）；`icon` 是 SVG 的文字。 */
export interface ViewTab {
  key: string;
  plugin: string;
  /** 界面上写是哪个插件的；随 Kuai 提供的是空的，不写 */
  by: string;
  id: string;
  name: string;
  icon: string;
  /** 页面：放在标题栏上；不放的从快速打开、插件的命令打开 */
  bar: boolean;
}

/** `secret` 是密钥来源；`on` 是哪台主机上的（机器标识），不写的是现在看着的这台。 */
export function viewTabs(kind: "page" | "panel" | "secret", on = machine()): ViewTab[] {
  return JSON.parse(plugin_tabs(on, kind)) as ViewTab[];
}

/** 标题栏的标签怎么放：0 图标加名字、1 只有图标、2 收进「更多页面」。 */
export function fitTabs(full: number[], icon: number[], on: number, room: number, more: number): number[] {
  return [...plugin_tabs_fit(new Float32Array(full), new Float32Array(icon), on, room, more)];
}

export type ViewGoes = { to: "url"; url: string } | { to: "file"; path: string } | { to: "session"; session: string };

/** 左栏、列表里的一项。 */
export interface ViewItem {
  key: string;
  id: string;
  text: string;
  detail: string;
  status: "" | "ok" | "busy" | "warn" | "error";
  /** 状态点的提示 */
  state: string;
  icon: string;
  /** 它上面的分段标题 */
  head: string;
  children: ViewItem[];
  goes?: ViewGoes | null;
  tip: string;
}

export interface ViewButton {
  id: string;
  text: string;
  style: "" | "primary" | "danger";
  confirm?: { title: string; text: string; button: string } | null;
}

export type ViewShape =
  | { kind: "text"; text: string }
  | { kind: "plain"; text: string }
  | { kind: "code"; text: string; lang: string }
  | { kind: "diff"; files: FileView[] }
  | { kind: "image"; path: string; alt: string }
  | { kind: "table"; columns: { name: string; align: "" | "center" | "right" }[]; rows: { id: string; cells: string[]; buttons: ViewButton[] }[]; ops: boolean; none: string }
  | { kind: "pairs"; pairs: { name: string; value: string }[] }
  | { kind: "items"; items: ViewItem[]; none: string }
  | { kind: "form"; id: string; cells: FormCell[]; submit: string; single: boolean }
  | { kind: "buttons"; buttons: ViewButton[] }
  | { kind: "progress"; progress: ViewProgress }
  | { kind: "group"; title: string; open: boolean; blocks: ViewBlock[] };

export type ViewBlock = { key: string } & ViewShape;

/** 现在画什么（同公用层 `view::Drawn`）。 */
export interface Drawn {
  view: string;
  /** 插件退出了、正在第几次重新启动；0 是好的 */
  attempt: number;
  trying: string;
  title: string;
  item: string;
  side: ViewItem[];
  buttons: ViewButton[];
  blocks: ViewBlock[];
  web?: { port: number; path: string; height: number } | null;
  terminal: string;
}

/** 开着的一个。 */
export interface OpenView {
  drawn: Drawn | null;
  /** 收到过这一次打开的内容、插件也在运行：按钮能点 */
  ready: boolean;
  /** 没打开、中途断了的原因 */
  error: string;
  retry: () => void;
  /** 选左栏的一项 */
  select: (item: string) => Promise<void>;
  /** 执行一个按钮、交一张表单；取消了的是 null */
  act: (name: string, action: string, more: { item?: string; values?: object }) => Promise<Outcome | null>;
  /** 表单里写着的收成值；没填对的抛出 */
  collect: (form: string, typed: Typed) => object;
}

/**
 * 打开一个页面、面板；`ask` 是 null 的先不打开（收着的面板）。`session`：面板属于哪个会话。`item`：先选着左栏的哪一项。
 */
export function useView(ask: { kind: "page" | "panel"; key: string; session?: string; item?: string } | null): OpenView {
  const [state, setState] = useState<{ drawn: Drawn | null; ready: boolean; error: string }>({ drawn: null, ready: false, error: "" });
  const [turn, setTurn] = useState(0);
  const core = useRef<PluginView | null>(null);
  // 现在选着的：重开时接着它
  const item = useRef("");
  const live = link.value.phase === "live";
  const round = generation.value;
  const { kind = "page", key = "", session = "" } = ask ?? {};
  const first = ask?.item ?? "";
  useEffect(() => {
    item.current = first;
    setState({ drawn: null, ready: false, error: "" });
  }, [kind, key, session]);
  useEffect(() => {
    const conn = connection();
    if (!key || !conn || !live) return;
    const view = new PluginView();
    core.current = view;
    let left = false;
    setState((old) => ({ ...old, ready: false, error: "" }));
    const params = {
      [kind]: key,
      ...(session ? { target: { kind: "session", session } } : {}),
      ...(item.current ? { item: item.current } : {}),
    };
    const stream = conn.stream("plugin.view.open", params, (head) => {
      if (left) return;
      const drawn = JSON.parse(view.take(JSON.stringify(head.result))) as Drawn;
      item.current = drawn.item || item.current;
      setState({ drawn, ready: drawn.attempt === 0, error: "" });
    });
    stream.done.catch((err: unknown) => {
      // 断了的重连上再开
      if (left || err instanceof Disconnected) return;
      setState((old) => ({ ...old, ready: false, error: reason(err) }));
    });
    return () => {
      left = true;
      core.current = null;
      stream.cancel();
      view.free();
    };
  }, [kind, key, session, live, round, turn]);
  const now = useRef(state.drawn);
  now.current = state.drawn;
  return {
    ...state,
    retry: () => setTurn((n) => n + 1),
    select: async (id) => {
      const view = now.current?.view;
      if (!view) return;
      item.current = id;
      try {
        await connection()?.call("plugin.view.select", { view, item: id });
      } catch (err) {
        // 又选了别的：上一次的作废
        if (!(err instanceof ApiError && err.code === "cancelled") && !(err instanceof Disconnected)) throw err;
      }
    },
    act: (name, action, more) =>
      pluginWork<Outcome>({ name, by: link_by(key) }, "plugin.view.action", { view: now.current?.view ?? "", action, ...more }),
    collect: (form, typed) => {
      const got = JSON.parse(core.current?.submit(form, JSON.stringify(typed)) ?? "{}") as { ok?: object; error?: string };
      if (!got.ok) throw new Error(got.error);
      return got.ok;
    },
  };
}
