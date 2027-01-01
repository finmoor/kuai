// 此主机上的插件（同电脑版 plugins_page.rs）：「插件」页、「AI 程序」页的提供方、左栏的数读的是同一份。
// 主机换了整页重开，不用按主机分。
import type { Span } from "./sync";
import { effect, signal, untracked } from "@preact/signals";
import { plugins_view } from "./core/fr_web";
import { Drop } from "./prefs";
import type { FormField, FormValues } from "./PluginForm";
import { call, can, go, link, pluginsTurn } from "./state";
import { fail, reason } from "./ui";

/** 启用前的确认框（同核心 `plugins::Confirm`）。 */
export interface Confirm {
  title: string;
  lead: string;
  points: string[];
  run: string;
  source: string;
  digest: string;
}
export interface PluginRow {
  name: string;
  version: string;
  source: string;
  /** 「常驻」；不是的是空的 */
  resident: string;
  /** 「有新版本」；没有是空的 */
  newer: string;
  /** 「设置」对话框；没有设置的是空的 */
  settings: { title: string; fields: FormField[]; values: FormValues; set: string[]; lacks: boolean } | null;
  /** 做什么 */
  about: string;
  program: string;
  groups: string;
  state: string;
  tone: "" | "ok" | "warn" | "bad";
  note: string;
  builtin: boolean;
  /** 用在哪几台主机上 */
  span: Span;
  /** 只装在这台主机上（从目录装的） */
  alone: boolean;
  /** 点名称打开介绍 */
  intro: boolean;
  /** 「启用」「重新确认」；没有 `confirm` 的点了就启用 */
  enable?: { label: string; primary: boolean; confirm?: Confirm } | null;
  disable: boolean;
  update: boolean;
  /** 卸载前的确认；`data` 是「同时删除它保存的数据」那一项的字，空的不出 */
  remove?: { title: string; body: string; data: string };
}
export interface Choice {
  picked: string;
  options: { value: string; label: string }[];
}
export interface GroupRow {
  group: string;
  label: string;
  by: string;
  why: string;
  missing: string;
  choice?: Choice;
}
export interface Provider {
  program: string;
  text: string;
  choice?: Choice;
  groups: GroupRow[];
}
export interface View {
  rows: PluginRow[];
  waiting: number;
  providers: Provider[];
}

/** 「AI 程序」页上标出来的那一组：从对话页「更换提供方」来的，离开那一页就清掉 */
export const pointed = signal<{ program: string; group: string } | null>(null);

/** 「更换提供方」：到「AI 程序」页，点开程序 `program`、标出「画面和操作」那一组。 */
export function swapProvider(program: string): void {
  pointed.value = { program, group: "screen" };
  go("/manage/programs");
}

/** 读到的；还没读过是 null。读到之前留着上次的。 */
export const plugins = signal<{ view?: View; error?: string } | null>(null);
/** 主机回的原样（页面打不开时，核心照它说原因） */
export const pluginsRaw = signal("");
/** 正在等主机做完一个改动：按钮灰着 */
export const pluginsBusy = signal(false);
let loading: Promise<void> | null = null;
/** 正在路上的那一份可能是改之前的，读完再读一遍 */
let again = false;

// 读到过以后，别处（电脑版、手机、命令行）装了、停用了插件：再读一遍
effect(() => {
  if (!pluginsTurn.value || !pluginsRaw.peek()) return;
  again ||= loading !== null;
  untracked(() => void loadPlugins());
});

/** 一个改动做完了，回的是整份。 */
function changed(got: unknown): void {
  again ||= loading !== null;
  take(got);
}

function take(got: unknown): void {
  pluginsRaw.value = JSON.stringify(got);
  plugins.value = { view: JSON.parse(plugins_view(pluginsRaw.value)) as View };
}

/** 这一端正在装、正在更新的，和没成的（同公用层 `StoreWork`）：插件库里写在那一行 */
export interface Work {
  name: string;
  /** 在装的是哪个插件源里的；更新的是空的 */
  source: string;
  update: boolean;
  /** 没成的原因；空的是正在做 */
  error: string;
}
export const works = signal<Work[]>([]);

/** 装、更新一个：别的按钮不用等它。 */
async function work(it: Omit<Work, "error">, method: string, params: object): Promise<void> {
  const others = () => works.value.filter((one) => one.name !== it.name);
  if (works.value.some((one) => one.name === it.name && !one.error)) return;
  works.value = [...others(), { ...it, error: "" }];
  try {
    changed(await call(method, params));
    works.value = others();
  } catch (err) {
    works.value = [...others(), { ...it, error: reason(err) }];
    void loadPlugins();
  }
}

/** 装插件源 `source` 里的 `name`。 */
export function installPlugin(name: string, source: string): Promise<void> {
  return work({ name, source, update: false }, "plugin.add", { store: name, source });
}

/** 有开着的连接时先问一句，见 `updateAsked`。 */
export function updatePlugin(name: string): Promise<void> {
  return work({ name, source: "", update: true }, "plugin.update", { name });
}

/** 一起更新：都先转起来，一个一个做。 */
export async function updatePlugins(names: string[]): Promise<void> {
  const mine = names.filter((name) => !works.value.some((one) => one.name === name && !one.error));
  const waiting = (name: string): Work => ({ name, source: "", update: true, error: "" });
  works.value = [...works.value.filter((one) => !mine.includes(one.name)), ...mine.map(waiting)];
  for (const name of mine) {
    const others = () => works.value.filter((one) => one.name !== name);
    works.value = others();
    await updatePlugin(name);
  }
}

/** 问主机（它顺带核对一遍各个插件的文件变没变）。 */
export function loadPlugins(): Promise<void> {
  if (link.value.phase !== "live" || !can("plugins")) return Promise.resolve();
  loading ??= call("plugin.list", {})
    .then(take, (err) => void (plugins.value = { error: reason(err) }))
    .finally(() => {
      loading = null;
      if (again) {
        again = false;
        return loadPlugins();
      }
    });
  return loading;
}

/** 让主机做一个改动（回的是改完以后的整份）；出错说原因，再读一遍。 */
export async function runPlugin(method: string, params: object): Promise<void> {
  if (pluginsBusy.value) return;
  pluginsBusy.value = true;
  try {
    changed(await call(method, params));
  } catch (err) {
    fail(reason(err));
    void loadPlugins();
  } finally {
    pluginsBusy.value = false;
  }
}

/** 批量里的一个改动。回来时手上已经是改完以后的那一份；没成的返回原因。 */
export async function stepPlugin(method: string, params: object): Promise<string> {
  try {
    changed(await call(method, params));
    return "";
  } catch (err) {
    again ||= loading !== null;
    await loadPlugins();
    return reason(err);
  }
}

/** 提供方的下拉（同电脑版的下拉按钮）：选了就让主机改；`group` 空着是整家。 */
export function Pick(props: { program: string; group: string; choice: Choice }) {
  const { choice } = props;
  return (
    <span onClick={(event) => event.stopPropagation()}>
      <Drop
        text={choice.options.find((one) => one.value === choice.picked)?.label ?? ""}
        disabled={pluginsBusy.value}
        min={160}
        items={() =>
          choice.options.map((one) => ({
            text: one.label,
            on: one.value === choice.picked,
            run: () => void runPlugin("plugin.pick", { program: props.program, group: props.group, plugin: one.value }),
          }))
        }
      />
    </span>
  );
}
