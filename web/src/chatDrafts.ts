// 对话输入框里没发的草稿（按会话留着：切走再回来还在，页面开着时有效），和别处往里接一段字。
import type { Draft } from "./attach";

export interface Kept {
  text: string;
  images: Draft[];
}

const drafts = new Map<string, Kept>();

export const draftOf = (session: string): Kept | undefined => drafts.get(session);

export function keepDraft(session: string, change: Partial<Kept>): void {
  const next = { text: "", images: [] as Draft[], ...drafts.get(session), ...change };
  if (!next.text && next.images.length === 0) drafts.delete(session);
  else drafts.set(session, next);
}

/** 开着的输入框登记的「接上一段字」（会话 id → 接上） */
export const chatAppend = new Map<string, (text: string) => void>();

/** 已有的字后面接一段（同电脑版 `chat::append`）：中间空一行。 */
export const joined = (now: string, text: string) => (now.trim() ? `${now.trimEnd()}\n\n${text}` : text);

/** 往会话的草稿后面接一段字：输入框没开着的先记着，打开时就在里面。 */
export function appendDraft(session: string, text: string): void {
  const open = chatAppend.get(session);
  if (open) return open(text);
  keepDraft(session, { text: joined(drafts.get(session)?.text ?? "", text) });
}
