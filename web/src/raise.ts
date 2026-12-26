// 会话恢复、从归档继续以后，连上对话之前接着画原来那份，不先露出终端和空白（同电脑版 `Raising`）。
import { useEffect, useRef, useState } from "preact/hooks";

/** 最多画这么久（毫秒），过了照实显示终端：程序没起来、认不出它连着哪个对话。 */
const LIMIT = 8000;

/** 最近看着的那份休眠、归档的对话：哪个会话的（归档的是 `archive:` 加编号），各行（`Chat.rows`），附图从哪取 */
export interface Kept {
  id: string;
  rows: string;
  of: object;
}

let kept: Kept | null = null;
/** 正在恢复的会话，从什么时候起 */
let rising = { id: "", at: 0 };

export function keepTalk(one: Kept): void {
  kept = one;
}

export function keptTalk(id: string | null): Kept | null {
  return id !== null && kept?.id === id ? kept : null;
}

/** 会话 `id` 有自己的内容可画了。 */
export function dropTalk(id: string): void {
  if (kept?.id === id) kept = null;
}

/** 从 `from`（归档）继续、新开了会话 `id`。 */
export function raiseFrom(from: string, id: string): void {
  if (kept?.id !== from) return;
  kept = { ...kept, id };
  rising = { id, at: Date.now() };
}

/** 会话 `id` 刚恢复、刚从归档继续，手上有原来那份可以画。`asleep`：休眠着；还不知道时是 null。 */
export function useRaising(id: string, asleep: boolean | null): boolean {
  const last = useRef({ id, asleep: false });
  if (asleep !== null) {
    if (last.current.id === id && last.current.asleep && !asleep) rising = { id, at: Date.now() };
    last.current = { id, asleep };
  }
  const on = asleep === false && rising.id === id && Date.now() - rising.at < LIMIT && !!keptTalk(id);
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!on) return;
    const timer = setTimeout(() => redraw((n) => n + 1), LIMIT);
    return () => clearTimeout(timer);
  }, [id, on]);
  return on;
}
