// 对话输入框里没发的草稿（按会话留着：切走再回来还在；刷新后字还在，附件不在），和别处往里接一段字、把没发成的放回来。
import { signal } from "@preact/signals";
import type { Draft } from "./attach";
import { losable } from "./leave";
import { keyed } from "./state";

export interface Kept {
  text: string;
  images: Draft[];
}

/** 会话的子任务 `sub` 的输入框按哪个编号存；没写 `sub` 的是会话自己的（同电脑版 `box_of`）。下面几处的「会话」都是它。 */
export const boxOf = (session: string, sub?: string) => (sub ? `${session}/${sub}` : session);

const drafts = new Map<string, Kept>();
losable("attached", () => [...drafts.values()].reduce((all, one) => all + one.images.length, 0));

const keyOf = (session: string) => keyed(`kuai.draft:${session}`);

export function draftOf(session: string): Kept | undefined {
  const text = drafts.has(session) ? null : sessionStorage.getItem(keyOf(session));
  return text ? { text, images: [] } : drafts.get(session);
}

/** 从有到没有、从没有到有，各加一：[`hasDraft`] 照它重算 */
const turned = signal(0);

/** 有没发的字、附件；变了用到它的组件重画。 */
export function hasDraft(session: string): boolean {
  void turned.value;
  return holds(draftOf(session));
}

const holds = (kept?: Kept) => !!kept && (kept.text.trim() !== "" || kept.images.length > 0);

export function keepDraft(session: string, change: Partial<Kept>): void {
  const before = draftOf(session);
  const next = { text: "", images: [] as Draft[], ...before, ...change };
  if (!next.text && next.images.length === 0) drafts.delete(session);
  else drafts.set(session, next);
  try {
    if (next.text) sessionStorage.setItem(keyOf(session), next.text);
    else sessionStorage.removeItem(keyOf(session));
  } catch {
    // 太长存不下：只在页面开着时有效
  }
  if (holds(before) !== holds(next)) turned.value++;
}

/** 开着的输入框登记的「接上一段字」（会话 id → 接上） */
export const chatAppend = new Map<string, (text: string) => void>();

/** 已有的字后面接一段（同电脑版 `chat::append`）：中间空一行。 */
export const joined = (now: string, text: string) => (now.trim() ? `${now.trimEnd()}\n\n${text}` : text);

/** 往会话的草稿后面接一段字：输入框没开着的先记着，打开时就在里面。 */
export function appendDraft(session: string, text: string): void {
  const open = chatAppend.get(session);
  if (open) return open(text);
  keepDraft(session, { text: joined(draftOf(session)?.text ?? "", text) });
}

/** 开着的输入框登记的「放回来」（会话 id → 放回） */
export const chatReturn = new Map<string, (text: string, images: Draft[]) => void>();

/** 没发成的放回来：在最前面，后来写的接在它后面。 */
export const ahead = (now: string, text: string) => (text && now.trim() ? `${text}\n${now}` : text || now);

/** 没发成的一句放回会话的草稿；输入框没开着的先记着。 */
export function returnDraft(session: string, text: string, images: Draft[]): void {
  const open = chatReturn.get(session);
  if (open) return open(text, images);
  const now = draftOf(session);
  keepDraft(session, { text: ahead(now?.text ?? "", text), images: [...images, ...(now?.images ?? [])] });
}
