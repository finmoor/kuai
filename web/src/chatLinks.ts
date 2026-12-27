// 对话回复里的链接：核心把问过确实在的路径、插件加的改写成 `kuai:` 地址（`fr-front/src/links.rs`），这里去问
// 主机、点了打开。单击：仓库里的文件到文件页打开（带行号的跳到那一行），目录在文件页里展开，网址在新标签页
// 打开，插件加的没写网址的交给插件（links.tsx）；右键出菜单，最下面是插件的命令。在哪个仓库里、不在仓库里怎么
// 打开见 openPath.ts。终端里 Ctrl+单击的（`termLink`）同样打开。
import { Disconnected } from "./conn";
import type { Chat } from "./core/fr_web";
import { download, type FsStat } from "./filesState";
import { openUrl } from "./hostUrl";
import { t, tf } from "./i18n";
import { openRule, ruleItems, urlItems, type RuleLink } from "./links";
import { locate, openPath } from "./openPath";
import { commandItems, commandsAt } from "./pluginCommands";
import { call } from "./state";
import { copyText, fail, menuAt, type MenuEntry } from "./ui";

interface LinkAsk {
  path: string;
  /** 问的时候换过几次工作树，原样交回核心 */
  moved: number;
  tries: { repo: string; path: string; confine: boolean }[];
}

type LinkOpen =
  | { kind: "url"; shown: string; url: string }
  | { kind: "repo"; shown: string; root: string; path: string; line: number | null; col: number | null; dir: boolean }
  | { kind: "outside"; shown: string; path: string; line: number | null; col: number | null; dir: boolean }
  | ({ kind: "rule" } & RuleLink)
  | { kind: "ask"; shown: string; path: string };

/** 链接在哪个会话里：插件的命令、插件打开的都对着它。只看的记录（归档、任务的运行）没有会话。 */
export interface LinkAt {
  session?: string;
  /** SSH 会话里的：不给插件的命令，本机网址是那台 SSH 主机的 */
  ssh?: boolean;
}

/** 同时问几个路径 */
const WORKERS = 6;

/** 依次试，第一个在的；读不了的算不在，断了线的往外抛。 */
async function probe(ask: Pick<LinkAsk, "tries">): Promise<{ at: number; dir: boolean }> {
  for (const [at, one] of ask.tries.entries()) {
    try {
      const params = one.confine ? one : { repo: one.repo, path: one.path };
      const stat = await call<FsStat>("fs.stat", params);
      if (stat.exists) return { at, dir: !!stat.dir };
    } catch (error) {
      if (error instanceof Disconnected) throw error;
    }
  }
  return { at: -1, dir: false };
}

async function run(chat: Chat, asks: LinkAsk[], alive: () => boolean): Promise<void> {
  let next = 0;
  const worker = async () => {
    while (next < asks.length) {
      const ask = asks[next++];
      const found = await probe(ask).catch(() => null);
      if (!alive()) return;
      if (found) chat.link_found(ask.path, ask.moved, found.at, found.dir);
      else chat.link_missed(ask.path, ask.moved);
    }
  };
  await Promise.all(Array.from({ length: Math.min(WORKERS, asks.length) }, worker));
}

/** 排行时记下的路径去问；都问到了 `done()` 重画。 */
export function askLinks(chat: Chat, alive: () => boolean, done: () => void): void {
  const asks = JSON.parse(chat.link_asks()) as LinkAsk[];
  if (asks.length === 0) return;
  void run(chat, asks, alive).then(() => alive() && done());
}

type Place = Extract<LinkOpen, { kind: "repo" | "outside" }>;

/** 会话开在的目录：里面的不在仓库里时按它打开。 */
const homeOf = (open: Place) => (open.kind === "repo" ? open.root : undefined);

/** 在文件页打开（文件，带行号的跳到那一行）、显示（目录）。 */
function reveal(open: Place): Promise<void> {
  return openPath(full(open), { line: open.line ?? undefined, col: open.col ?? undefined, dir: open.dir }, homeOf(open));
}

async function save(open: Place): Promise<void> {
  const { root, path } = await locate(full(open), false, homeOf(open));
  await download(path, root);
}

/** 主机上的完整路径，照主机的写法（Windows 的盘符、网络路径用反斜杠）。 */
function full(open: Place): string {
  const path =
    open.kind === "outside" ? open.path : open.path ? `${open.root.replace(/[\\/]+$/, "")}/${open.path}` : open.root;
  return /^[A-Za-z]:[\\/]|^\\\\/.test(path) ? path.replace(/\//g, "\\") : path;
}

const copy = (text: string) => void copyText(text);

function entries(open: Exclude<LinkOpen, { kind: "ask" }>, at: LinkAt): MenuEntry[] {
  const session = at.ssh ? undefined : at.session;
  if (open.kind === "url") {
    return urlItems(open.url, session, at.ssh);
  }
  if (open.kind === "rule") return ruleItems(open, { session: at.session });
  const items: MenuEntry[] = [
    { text: open.shown, head: true },
    open.dir
      ? { text: t("在文件页中显示"), icon: "files", run: () => void reveal(open) }
      : { text: t("在文件页中打开"), icon: "files", run: () => void reveal(open) },
  ];
  if (!open.dir) items.push({ text: t("下载"), icon: "dl", run: () => void save(open) });
  items.push({ sep: true }, { text: t("复制路径"), icon: "copy", run: () => copy(full(open)) });
  if (open.kind === "repo" && open.path) items.push({ text: t("复制相对路径"), run: () => copy(open.path) });
  if (session && !open.dir) items.push(...commandItems({ kind: "file", path: full(open), line: open.line ?? undefined, session }));
  return items;
}

/** 认链接：核心认得的给要做什么，别的（`mailto:`、回复里写的 https 网址）是 null，照浏览器的。 */
function opening(chat: Chat, href: string): LinkOpen | null {
  const text = chat.link_open(href);
  if (!text) return null;
  const open = JSON.parse(text) as LinkOpen;
  // 回复里自己写的网址：浏览器的单击、右键菜单就够了
  if (open.kind === "url" && !href.startsWith("kuai:")) return null;
  return open;
}

/** 回复里的链接上单击、中键、右键；返回是不是点在链接上。`alive`：对话还开着；`done`：问到了新的路径，重画。 */
export function linkEvent(chat: Chat, event: MouseEvent, session: string | undefined, alive: () => boolean, done: () => void): boolean {
  const anchor = (event.target as Element | null)?.closest?.(".md a[href], a.sentfile");
  if (!anchor) return false;
  const href = anchor.getAttribute("href") ?? "";
  const open = opening(chat, href);
  const at = event.type === "contextmenu" ? { x: event.clientX, y: event.clientY } : null;
  if (open) {
    event.preventDefault();
    void follow(chat, href, open, session, at, alive, done);
  } else if (at && session && /^https?:/i.test(href) && commandsAt("link").length > 0) {
    // 回复里自己写的网址，有插件的命令可用
    event.preventDefault();
    menuAt(at.x, at.y, urlItems((anchor as HTMLAnchorElement).href, session));
  }
  return true;
}

async function follow(
  chat: Chat,
  href: string,
  open: LinkOpen,
  session: string | undefined,
  at: { x: number; y: number } | null,
  alive: () => boolean,
  done: () => void,
): Promise<void> {
  if (open.kind === "ask") {
    // 没问过、问过不在（可能后来有了）：现在问
    const text = chat.link_ask_now(open.path);
    if (text) {
      await run(chat, [JSON.parse(text) as LinkAsk], alive);
      if (!alive()) return;
      done();
    }
    const again = text ? opening(chat, href) : null;
    if (!again || again.kind === "ask") {
      fail(tf("无法打开：{path}", { path: open.shown }));
      return;
    }
    open = again;
  }
  if (at) menuAt(at.x, at.y, entries(open, { session }));
  else await go(open, { session });
}

/** 单击做的那件事。 */
async function go(open: Exclude<LinkOpen, { kind: "ask" }>, at: LinkAt): Promise<void> {
  if (open.kind === "url") openUrl(open.url, at.ssh);
  else if (open.kind === "rule") await openRule(open, { session: at.session });
  else await reveal(open);
}

/** 终端里认出来的链接（核心的 `links::TermLink`）：占哪几截（`row` 是缓冲区里的行号，`end` 不含）、依次试的几个
 *  写法。 */
export interface TermLink {
  pieces: { row: number; start: number; end: number }[];
  shown: string;
  /** 停在上面时的提示：插件加的写是哪个插件 */
  tip?: string;
  targets: (
    | { kind: "url"; url: string }
    | ({ kind: "rule" } & RuleLink)
    | { kind: "path"; shown: string; path: string; line: number | null; col: number | null; tries: LinkAsk["tries"] }
  )[];
}

/** 依次试几个写法：网址、插件加的就是它；路径问主机在不在，不在的看下一个（接错了的退回只看那一行的）。 */
async function usable(link: TermLink): Promise<Exclude<LinkOpen, { kind: "ask" }> | null> {
  for (const target of link.targets) {
    if (target.kind === "url") return { kind: "url", shown: target.url, url: target.url };
    if (target.kind === "rule") return target;
    const found = await probe(target).catch(() => ({ at: -1, dir: false }));
    const one = target.tries[found.at];
    if (!one) continue;
    const { shown, line, col } = target;
    return one.confine
      ? { kind: "repo", shown, root: one.repo, path: one.path, line, col, dir: found.dir }
      : { kind: "outside", shown, path: `${one.repo.replace(/[\\/]+$/, "")}/${one.path}`, line, col, dir: found.dir };
  }
  return null;
}

/** 终端里 Ctrl+单击（`at` 空着）、右键（`at` 是鼠标的位置，出菜单）链接：网址在新标签页打开，路径先问
 *  主机在不在，在的到文件页打开（同电脑版终端）。 */
export async function termLink(link: TermLink, where: LinkAt, at?: { x: number; y: number }): Promise<void> {
  const open = await usable(link);
  if (!open) {
    fail(tf("无法打开：{path}", { path: link.shown }));
    return;
  }
  if (at) menuAt(at.x, at.y, entries(open, where));
  else await go(open, where);
}
