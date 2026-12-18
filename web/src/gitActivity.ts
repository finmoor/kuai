// 活动记录（同电脑版 fr-git/src/repo/activity.rs）：这个浏览器里做过的每条会改仓库或联网的 git 命令，结果、用时、
// git 说了什么。只在内存里，按仓库各留最近 200 条；刷新页面就没了。其他电脑、其他浏览器做的看不到。
import { signal } from "@preact/signals";
import type { Operation } from "./gitState";

export interface Activity {
  /** 操作、项、第几步 */
  key: string;
  op: string;
  /** 开始的时间（毫秒） */
  at: number;
  /** 属于哪个操作：「拉取」「提交」 */
  label: string;
  command: string;
  state: "running" | "done" | "failed" | "cancelled";
  ms?: number;
  output: string;
  /** 是推送（「查看上次推送的输出」） */
  push?: boolean;
}

const MAX_ENTRIES = 200;
/** 这一页开始记的时候（毫秒） */
const started = Date.now();

/** 这个仓库里网页执行过的命令的开始、结束（Unix 秒），和从什么时候开始记的（之前的不知道是谁做的）。 */
export function spansOf(repo: string): { since: number; spans: [number, number][] } {
  const list = activity.value[repo] ?? [];
  const since = list.length >= MAX_ENTRIES ? Math.min(...list.map((one) => one.at)) : started;
  const spans = list.map((one): [number, number] => [Math.floor(one.at / 1000), Math.ceil((one.at + (one.ms ?? Date.now() - one.at)) / 1000)]);
  return { since: Math.floor(since / 1000), spans };
}
/** 一条记录里 git 的输出最多留这么多字（留末尾） */
const MAX_OUTPUT = 16 * 1024;

/** 各仓库的记录，新的在前。 */
export const activity = signal<Record<string, Activity[]>>({});
/** 打开着的活动记录：哪个仓库，展开哪个操作。 */
export const activityOpen = signal<{ repo: string; op?: string } | null>(null);

/** 太长只留末尾。 */
function tail(text: string): string {
  return text.length <= MAX_OUTPUT ? text : `…\n${text.slice(text.length - MAX_OUTPUT)}`;
}

/** 标准错误去掉用回车刷新掉的进度（每行只留最后一次刷新的样子）和空行。 */
function cleanStderr(stderr: string): string {
  return stderr
    .split("\n")
    .map((line) => line.replace(/\r+$/, "").split("\r").pop() ?? "")
    .filter((line) => line.trim() !== "")
    .join("\n");
}

interface Step {
  command: string;
  done?: boolean;
  code?: number;
  ms?: number;
  stdout?: string;
  stderr?: string;
  said?: string;
}

function outputOf(step: Step): string {
  if (step.said) return tail(cleanStderr(step.said).trimEnd());
  const parts = [cleanStderr(step.stderr ?? ""), (step.stdout ?? "").trimEnd()].filter(Boolean);
  return tail(parts.join("\n").trimEnd());
}

/** 记下操作 `op` 的每一步（同一步再来时换成新的）。`label` 是这次做的事，`push` 是推送。 */
export function track(label: string, op: Operation | null, push = false): void {
  if (!op) return;
  const all = { ...activity.value };
  let changed = false;
  op.items.forEach((item, index) => {
    const repo = item.target;
    const steps = (item.steps ?? []) as Step[];
    if (!repo || steps.length === 0) return;
    const list = [...(all[repo] ?? [])];
    const finished = !["waiting", "running"].includes(item.state);
    steps.forEach((step, at) => {
      const key = `${op.id}:${index}:${at}`;
      const state: Activity["state"] = step.done
        ? step.code === 0
          ? "done"
          : step.code === undefined || step.code === null
            ? "cancelled"
            : "failed"
        : finished
          ? item.state === "failed"
            ? "failed"
            : "cancelled"
          : "running";
      const old = list.findIndex((one) => one.key === key);
      const entry: Activity = {
        key,
        op: op.id,
        at: old >= 0 ? list[old].at : Date.now(),
        label,
        command: step.command,
        state,
        ms: step.done || finished ? step.ms : undefined,
        output: outputOf(step),
        ...(push ? { push } : {}),
      };
      if (old >= 0) list[old] = entry;
      else list.unshift(entry);
      changed = true;
    });
    all[repo] = list.slice(0, MAX_ENTRIES);
  });
  if (changed) activity.value = all;
}

/** 底部的输出开着：哪个仓库，看哪个操作（没给是最近的那个，跟着新的走）。 */
export const outputOpen = signal<{ repo: string; op?: string } | null>(null);

/** 最近一次推送是哪个操作。 */
export function lastPush(repo: string): string | null {
  return (activity.value[repo] ?? []).find((one) => one.push)?.op ?? null;
}

/** 有几条命令正在执行。 */
export function runningIn(repo: string): number {
  return (activity.value[repo] ?? []).filter((one) => one.state === "running").length;
}

/** 这次操作有没有记下输出（「查看输出」）。 */
export function hasOutput(repo: string, op: string): boolean {
  return (activity.value[repo] ?? []).some((one) => one.op === op);
}

export function elapsedText(ms: number): string {
  if (ms >= 10_000) return `${Math.floor(ms / 1000)} s`;
  if (ms >= 1000) return `${(ms / 1000).toFixed(1)} s`;
  return `${ms} ms`;
}
