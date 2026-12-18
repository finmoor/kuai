// 设置里对话的几项（同电脑版 fr-chat 的 `PREFS`）：用量重置后自动继续、恢复闲置的长对话时、自动压缩阈值。
// 每句话（`chat.send`）、新开的对话（`chat.open`）带给主机。存在这个浏览器里。
import { signal } from "@preact/signals";

export type Idle = "ask" | "compact" | "keep";

export interface ChatPrefs {
  /** 用量重置后自动继续 */
  auto: boolean;
  /** 恢复闲置的长对话时：每次询问、压缩后继续、保留全部 */
  idle: Idle;
  /** 自动压缩阈值（token），0 是跟随程序自己的设置 */
  compact_at: number;
}

const KEY = "kuai.chat.prefs";

function load(): ChatPrefs {
  const blank: ChatPrefs = { auto: true, idle: "ask", compact_at: 0 };
  try {
    return { ...blank, ...(JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<ChatPrefs>) };
  } catch {
    return blank;
  }
}

export const chatPrefs = signal<ChatPrefs>(load());

export function setChatPrefs(change: Partial<ChatPrefs>): void {
  chatPrefs.value = { ...chatPrefs.value, ...change };
  localStorage.setItem(KEY, JSON.stringify(chatPrefs.value));
}

export function setChatIdle(idle: Idle): void {
  setChatPrefs({ idle });
}

/** 给要发的话、新开的对话带上设置（同电脑版 `stamp_send`、`stamp_open`）。 */
export function stamped<T extends object>(params: T): T & { no_resume: boolean; idle: Idle; compact_at: number } {
  const prefs = chatPrefs.value;
  return { ...params, no_resume: !prefs.auto, idle: prefs.idle, compact_at: prefs.compact_at };
}

/** 核心给的一次调用：`chat.open`、`chat.send` 带上设置，别的原样。 */
export function stampCall<T extends { method: string; params: object }>(plan: T): T {
  return plan.method === "chat.open" || plan.method === "chat.send" ? { ...plan, params: stamped(plan.params) } : plan;
}
