// 新建、编辑定时任务各页共用的：表单里填的、核心算好的选项，和几个小控件（同电脑版 fr-tasks 的 editor.rs）。
import type { ComponentChildren } from "preact";
import { useEffect } from "preact/hooks";
import { plugin_lack } from "./core/fr_web";
import { tf } from "./i18n";
import { Icon } from "./icons";
import type { IconView } from "./ManagePresets";
import { pluginDialog } from "./PluginDialogs";
import type { FormCell, FormValues, Typed } from "./PluginForm";
import { PluginMark } from "./pluginMark";
import { loadPlugins, pluginsRaw } from "./plugins";
import { introUrl } from "./PluginStore";
import type { RunnerLook } from "./Runner";
import type { Lack } from "./sshState";
import type { Tool } from "./state";
import { menu, type MenuEntry, type MenuSize } from "./ui";

export type Kind = "once" | "hourly" | "daily" | "weekdays" | "weekly" | "cron" | "manual";
export type Page = "content" | "time" | "steps" | "rules";
export type When = "before" | "after";

/** 新建工作树这一步 */
export const WORKTREE = "kuai/worktree";
/** 运行命令 */
export const COMMAND = "kuai/command";

/** 一步、一种任务填到哪了（核心的 `task_edit::Filling`）。 */
export interface Filling {
  key: string;
  values: FormValues;
  typed?: Typed;
  /** 是哪一步：移动、删除别的时认得它 */
  uid?: number;
}

let uids = 0;
export const nextUid = (): number => ++uids;

/** 一条自动回答（核心的 `rules::Rule`）。 */
export interface Rule {
  on: string;
  match: string;
  do: string;
  text?: string;
}

/** 运行规则填到哪了（核心的 `task_edit::RulesDraft`）。 */
export interface RulesDraft {
  limited: boolean;
  wait: string;
  unit: string;
  stop: boolean;
  retry: boolean;
  times: string;
  every: string;
  answers: Rule[];
}

/** 表单里填的（核心的 `task_form::Draft`）。 */
export interface Draft {
  id: string;
  /** 打开时它是什么样（核心的 `tasks::Task`）；新建的是 null */
  base: object | null;
  /** 复制的是哪个任务（它的预设删了时还认得） */
  copy: string;
  name: string;
  prompt: string;
  repo: string;
  job: Filling;
  preset: string;
  model: string;
  effort: string;
  confirm: string;
  custom: boolean;
  command: string;
  kind: Kind;
  date: string;
  time: string;
  days: number[];
  cron: string;
  /** 上面的时间按哪个时区；空的是主机的 */
  zone: string;
  before: Filling[];
  after: Filling[];
  rules: RulesDraft;
  /** 在哪种运行环境里；null 是照预设（没有预设的是在主机上） */
  runner: Filling | null;
  missed: string;
  overlap: string;
  keep: number;
  notify_done: boolean;
  untrusted: boolean;
  trust_on_save: boolean;
  /** 挂着的触发器（核心的 `tasks::On`） */
  on: object | null;
}

export interface Choice<T> {
  id: T;
  name: string;
}

/** 图标：`name` 是界面自带的，`svg` 是插件自己的；都空着的画通用的 */
export interface KindMark {
  name: string;
  svg: string;
}

export interface KindChoice {
  key: string;
  name: string;
  mark: KindMark;
  plugin: string;
  /** 界面上写是哪个插件的；随 Kuai 提供的是空的，不写 */
  by: string;
  gone: boolean;
  blocked: string;
  at: number;
}

export interface StepRow {
  key: string;
  name: string;
  mark: KindMark;
  plugin: string;
  gone: boolean;
  text: string;
  code: boolean;
  problem: string;
  cells: FormCell[];
  note: string;
}

/** 跟着填的内容变的选项和说明（核心的 `task_form::Look`）。 */
export interface Look {
  briefs: Record<Page, string>;
  jobs: KindChoice[];
  job_cells: FormCell[];
  job_note: string;
  run_name: string;
  run_icon: IconView | null;
  run_text: string;
  run_code: boolean;
  before: StepRow[];
  after: StepRow[];
  add_before: KindChoice[];
  add_after: KindChoice[];
  asks: { id: string; name: string; example: string; code: boolean; answers: Choice<string>[] }[];
  units: Choice<string>[];
  wait_note: string;
  presets: { id: string; name: string; tool: Tool; gone: boolean; icon: IconView }[];
  repos: { path: string; name: string }[];
  model_note: string;
  confirm_tip: string;
  command: string;
  prompt_chip: string;
  prompt_via: string;
  place_note: string;
  /** 按谁的时区；一样的不用选，是空的 */
  zones: { value: string; label: string; offset: string }[];
  /** 换成另一边是几点；下次什么时候 */
  other_time: string;
  next_time: string;
  /** 表达式接下来几次；`mine` 是我这边怎么叫 */
  next: { mine: string; host: string }[];
  mine: string;
  schedule_problem: string;
  kinds: Choice<Kind>[];
  weekdays: Choice<number>[];
  missed: Choice<string>[];
  overlap: Choice<string>[];
  keeps: Choice<number>[];
  trust: { ask: object; text: string; after: string } | null;
  runner: RunnerLook;
  model_usable: boolean;
  model_problem: string;
  effort_items: Choice<string>[];
  effort_usable: boolean;
  effort_now: string;
  effort_tip: string;
  confirm_items: { id: string; name: string; usable: boolean }[];
  confirm_name: string;
  busy_note: string;
  stays: boolean;
  prompt_arg: boolean;
  cron_text: string;
}

/** 分段控件，窄了折行。 */
export function Seg<T>(props: { items: Choice<T>[]; on: T; disabled?: boolean; onPick: (id: T) => void }) {
  return (
    <span class={`seg te-seg ${props.disabled ? "off" : ""}`}>
      {props.items.map((item) => (
        <button
          key={String(item.id)}
          class={item.id === props.on ? "on" : ""}
          aria-pressed={item.id === props.on}
          disabled={props.disabled}
          onClick={() => item.id !== props.on && props.onPick(item.id)}
        >
          {item.name}
        </button>
      ))}
    </span>
  );
}

/** 小牌子：选中的底深一档。 */
export function Chip(props: { text: string; on?: boolean; mono?: boolean; title?: string; class?: string; onClick: () => void }) {
  return (
    <button
      class={`te-chip ${props.on ? "on" : ""} ${props.mono ? "mono" : ""} ${props.class ?? ""}`}
      title={props.title}
      onClick={props.onClick}
    >
      {props.text}
    </button>
  );
}

/** 下拉的小按钮（同电脑版 `Button::small().dropdown_caret(true)`）。 */
export function Drop(props: { label: string; name?: string; disabled?: boolean; items: () => MenuEntry[]; size?: MenuSize }) {
  return (
    <button
      class="btn h24 te-drop"
      disabled={props.disabled}
      title={props.label}
      aria-label={props.name && `${props.name} ${props.label}`}
      onClick={(event) => menu(event.currentTarget, props.items(), props.size)}
    >
      <span class="te-dl">{props.label}</span>
      <Icon name="down" class="pcaret" />
    </button>
  );
}

export function Check(props: { on: boolean; disabled?: boolean; children: ComponentChildren; onChange: (on: boolean) => void }) {
  return (
    <button class="pchk te-check" role="checkbox" aria-checked={props.on} disabled={props.disabled} onClick={() => props.onChange(!props.on)}>
      <span class={`pchk-b ${props.on ? "on" : ""}`}>{props.on && <Icon name="check" />}</span>
      <span>{props.children}</span>
    </button>
  );
}

export const Label = (props: { children: ComponentChildren }) => <div class="te-lb">{props.children}</div>;
export const Note = (props: { tone?: "bad" | "warn"; children: ComponentChildren }) => <div class={`te-note ${props.tone ?? ""}`}>{props.children}</div>;

/** 一行：左边名字 110 宽，右边是框，说明在框下面。 */
export function Line(props: { label: string; note?: string; children: ComponentChildren }) {
  return (
    <div class="te-orow">
      <div class="te-oline">
        <span class="te-olabel">{props.label}</span>
        <div class="te-octl">{props.children}</div>
      </div>
      {props.note && <div class="te-note te-onote">{props.note}</div>}
    </div>
  );
}

export const picks = <T,>(items: Choice<T>[], now: T, pick: (id: T) => void): MenuEntry[] =>
  items.map((one) => ({ text: one.name, on: one.id === now, run: () => pick(one.id) }));

export function Mark(props: { mark: KindMark }) {
  return props.mark.name ? <Icon name={props.mark.name} /> : <PluginMark svg={props.mark.svg} />;
}

/** 用着的那一样插件不在了：写缺什么，后面是「启用插件」「安装插件…」。`kind` 是 `job`、`runner`、`step`，`id` 是「插件/编号」。 */
export function Lacking(props: { kind: string; plugin: string; id: string; onLeave: (to: string) => void }) {
  useEffect(() => void loadPlugins(), []);
  const name = props.plugin;
  // 还没读到列表时不给按钮：没装还是停用了还不知道
  const lack: Lack = pluginsRaw.value
    ? (JSON.parse(plugin_lack(pluginsRaw.value, props.kind, name, props.id)) as Lack)
    : { text: tf("需要插件「{name}」", { name }), action: "", button: "" };
  return (
    <>
      <span class="ted-w" title={lack.text}>
        {lack.text}
      </span>
      {lack.action && (
        <button class="btn h24" onClick={() => (lack.action === "install" ? props.onLeave(introUrl("store", name)) : pluginDialog("enable", name))}>
          {lack.button}
        </button>
      )}
    </>
  );
}
