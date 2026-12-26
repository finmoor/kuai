// 运行环境（插件带来的 `[[runner]]`：把程序放进容器这样的地方运行）：新建会话、预设、定时任务里选，会话、归档、
// 一次运行上标出来。画什么由核心算（fr-front 的 runner.rs）。
import { useEffect, useRef } from "preact/hooks";
import { plugin_lack } from "./core/fr_web";
import { tf } from "./i18n";
import { PluginForm, sourceOf, typedOf, type FormCell, type Typed } from "./PluginForm";
import { loadPlugins, pluginsRaw } from "./plugins";
import { Choice } from "./sessionParts";
import type { Lack } from "./sshState";
import { hostName } from "./state";
import { Lacking, Mark, type Filling, type KindMark } from "./taskParts";
import type { MenuEntry } from "./ui";
import "./runner.css";

/** 标在会话、归档、预设、任务上的：在哪种运行环境里、哪一个。 */
export interface RunnerMark {
  mark: KindMark;
  name: string;
  label: string;
  tip: string;
  key: string;
  plugin: string;
}

/** 「运行环境」这一项画什么（核心的 `runner::RunnerLook`）。 */
export interface RunnerLook {
  shown: boolean;
  /** 空的编号是主机 */
  choices: { key: string; name: string; mark: KindMark; gone: boolean }[];
  key: string;
  /** 预设选的是哪一种 */
  own: string;
  name: string;
  mark: KindMark;
  label: string;
  text: string;
  tip: string;
  cells: FormCell[];
  /** 只能在主机上运行的原因 */
  blocked: string;
  /** 选着，但放不进去 */
  problem: string;
  /** 哪一格没填对、哪里不对：开始、保存时才说 */
  missing: string;
  missing_at: string;
  note: string;
  plugin: string;
  gone: boolean;
}

/** 上次在各种运行环境里填的：换过去先填上。 */
export type Boxes = Record<string, Typed>;

/** 改选 `key`：和预设的一样就照预设（null）；上次填过的先填上。 */
export function pickRunner(key: string, look: RunnerLook, boxes: Boxes = {}): Filling | null {
  if (key === look.own) return null;
  return { key, values: {}, typed: boxes[key] };
}

/** 按过开始、保存（`tried`）还没填对的：写在那一格下面。 */
export const runnerErrors = (look: RunnerLook, tried: boolean) => (tried && look.missing ? { [look.missing_at]: look.missing } : undefined);

/** 光标放进 `root` 里没填对的那一格。 */
export function focusWrong(root: Element | null | undefined) {
  const row = root?.querySelector("[role=alert]")?.closest(".pfm-r");
  row?.querySelector<HTMLElement>("input, textarea, button")?.focus();
}

/** 选着的那一种要填的各格。`tried`：见 [`runnerErrors`]。 */
export function RunnerForm(props: { look: RunnerLook; now: Filling | null; tried: boolean; stack?: boolean; onChange: (now: Filling) => void }) {
  const { look } = props;
  if (look.cells.length === 0) return null;
  return (
    <PluginForm
      key={look.key}
      above={!props.stack}
      stack={props.stack}
      cells={look.cells}
      typed={props.now?.typed ?? typedOf(look.cells)}
      source={sourceOf("runner", look.key)}
      errors={runnerErrors(look, props.tried)}
      onChange={(typed) => props.onChange({ key: look.key, values: {}, typed })}
    />
  );
}

/** 下拉里的各项。 */
export const runnerItems = (look: RunnerLook, pick: (key: string) => void): MenuEntry[] =>
  look.choices.map((one) => ({
    text: one.name,
    lead: <Mark mark={one.mark} />,
    on: one.key === look.key,
    disabled: Boolean(look.blocked) && one.key !== "" && one.key !== look.key,
    run: () => one.key !== look.key && pick(one.key),
  }));

/** 新建会话页的「运行环境」一节：主机、各种运行环境；选着的那一种下面是要填的（插件不在的写缺什么），放不进去的写
 *  原因，不然写里面看得到哪些地方。`tried`：按过几次「开始」，没填对的光标放进那一格。 */
export function RunnerSection(props: { look: RunnerLook; now: Filling | null; tried: number; onPick: (key: string) => void; onChange: (now: Filling) => void; onLeave: (to: string) => void }) {
  const { look } = props;
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (props.tried === 0) return;
    root.current?.scrollIntoView({ block: "nearest" });
    focusWrong(root.current);
  }, [props.tried]);
  const note = look.key ? look.problem || look.note : look.blocked;
  return (
    <div ref={root}>
      <div class="ns-choices">
        {look.choices.map((one) => {
          const on = one.key === look.key;
          return (
            <Choice
              key={one.key}
              name={one.name}
              small={one.key ? (on ? look.label : "") : tf("直接在 {host} 上运行", { host: hostName() })}
              title={on && look.tip ? look.tip : undefined}
              on={on}
              disabled={Boolean(look.blocked) && one.key !== "" && !on}
              onClick={() => props.onPick(one.key)}
            />
          );
        })}
      </div>
      {(look.key || note) && (
        <div class="ns-env">
          {look.key &&
            (look.gone ? (
              <div class="ns-lack">
                <Lacking kind="runner" plugin={look.plugin} id={look.key} onLeave={props.onLeave} />
              </div>
            ) : (
              <RunnerForm look={look} now={props.now} tried={props.tried > 0} onChange={props.onChange} />
            ))}
          {note && <div class={`ns-pnote ${look.key && look.problem ? "bad" : ""}`}>{note}</div>}
        </div>
      )}
    </div>
  );
}

/** 用着的那一样插件（`kind` 是 `runner` 这样的种类）还在不在：不在的写缺什么、按钮做什么；在的、还没读到列表的是 null。 */
export function useLack(kind: string, of: { plugin: string; key: string } | null): Lack | null {
  const name = of?.plugin ?? "";
  useEffect(() => {
    if (name) void loadPlugins();
  }, [name]);
  if (!of || !pluginsRaw.value) return null;
  const lack = JSON.parse(plugin_lack(pluginsRaw.value, kind, name, of.key)) as Lack;
  return lack.text ? lack : null;
}

/** 小图标：会话、预设名字后面。悬停写是哪种、哪一个。 */
export function RunnerIcon(props: { runner: RunnerMark }) {
  return (
    <i class="rnr-i" title={props.runner.tip}>
      <Mark mark={props.runner.mark} />
    </i>
  );
}

/** 小牌：会话的标题栏、归档页的标题后面。窄的时候只留图标。 */
export function RunnerTag(props: { runner: RunnerMark }) {
  return (
    <span class="rnr-t" title={props.runner.tip}>
      <Mark mark={props.runner.mark} />
      <span>{props.runner.name}</span>
    </span>
  );
}
