// 定时任务的触发器（核心 `fr_core::tasks::Triggers`）：主机上有哪些、哪些任务的没生效。任务详情、编辑共用。
import { signal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import type { FormCell } from "./PluginForm";
import { call, can, core, generation, link } from "./state";
import { reason } from "./ui";

/** `task.triggers` 回的；内容只有核心认得，原样传。 */
export type Triggers = object;
/** 编辑框里的一栏（核心的 `TriggerDraft`）。 */
export interface TriggerDraft {
  key: string;
  choices: { key: string; name: string; cells: FormCell[] }[];
}

export const triggers = signal<{ now?: Triggers; error?: string } | null>(null);

/** 主机的常驻进程认得触发器。 */
export const hasTriggers = (): boolean => can("notify");

export function loadTriggers(): void {
  if (link.value.phase !== "live" || !hasTriggers()) return;
  void call<Triggers>("task.triggers", {}).then(
    (now) => (triggers.value = { now }),
    (err) => (triggers.value = triggers.value?.now ? triggers.value : { error: reason(err) }),
  );
}

/** 隔这么久再问一遍：触发器可能刚生效、刚失效 */
const AGAIN = 20_000;

/** 任务 `id` 的触发器写成的一句、没生效的原因；没挂的是 null。`on`：挂着。 */
export function useTrigger(id: string, on: boolean): { text: string; error: string } | null {
  const phase = link.value.phase;
  useEffect(() => {
    if (!on) return;
    loadTriggers();
    const timer = setInterval(loadTriggers, AGAIN);
    return () => clearInterval(timer);
  }, [id, on, phase, generation.value]);
  const now = triggers.value?.now;
  const host = core();
  return on && now && host ? (JSON.parse(host.task_trigger(id, JSON.stringify(now))) as { text: string; error: string } | null) : null;
}
