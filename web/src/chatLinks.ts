// 对话回复里的链接：核心把问过确实在的路径改写成 `kuai:` 地址（`fr-web/src/links.rs`），这里去问主机、
// 点了打开。单击：仓库里的文件到文件页打开（带行号的跳到那一行），目录在文件页里展开，网址在新标签页
// 打开；右键出菜单。仓库外的按所在仓库（不在仓库里用所在目录）在文件页里打开。终端里 Ctrl+单击的
// 网址、路径（`termLink`）同样打开。
import type { Chat } from "./core/fr_web";
import { download, type FsStat, openInFiles } from "./filesState";
import { t, tf } from "./i18n";
import { repos } from "./gitState";
import { call } from "./state";
import { fail, menuAt, type MenuEntry } from "./ui";

interface LinkAsk {
  path: string;
  tries: { repo: string; path: string; confine: boolean }[];
}

type LinkOpen =
  | { kind: "url"; shown: string; url: string }
  | { kind: "repo"; shown: string; root: string; path: string; line: number | null; col: number | null; dir: boolean }
  | { kind: "outside"; shown: string; path: string; line: number | null; col: number | null; dir: boolean }
  | { kind: "ask"; shown: string; path: string };

/** 同时问几个路径 */
const WORKERS = 6;

/** 依次试，第一个在的；问不到的（没连着、读不了）算不在，同电脑版。 */
async function probe(ask: LinkAsk): Promise<{ at: number; dir: boolean }> {
  for (const [at, one] of ask.tries.entries()) {
    try {
      const params = one.confine ? one : { repo: one.repo, path: one.path };
      const stat = await call<FsStat>("fs.stat", params);
      if (stat.exists) return { at, dir: !!stat.dir };
    } catch {
      // 照不在算
    }
  }
  return { at: -1, dir: false };
}

async function run(chat: Chat, asks: LinkAsk[], alive: () => boolean): Promise<void> {
  let next = 0;
  const worker = async () => {
    while (next < asks.length) {
      const ask = asks[next++];
      const found = await probe(ask);
      if (!alive()) return;
      chat.link_found(ask.path, found.at, found.dir);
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

const norm = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();

/** 登记过的仓库照登记的写法（文件页里认得是哪个仓库）。 */
function known(root: string): string {
  return repos.value.find((repo) => norm(repo.path) === norm(root))?.path ?? root;
}

type Place = Extract<LinkOpen, { kind: "repo" | "outside" }>;

/** 在文件页里怎么开：所在 Git 仓库的根和相对它的路径（登记过的照登记的写法）；不在仓库里的，仓库外的
 *  文件用所在目录、目录用它自己，会话目录里的照核心给的。 */
async function scope(open: Place): Promise<{ root: string; path: string }> {
  const whole = full(open);
  const normal = whole.length > 1 ? whole.replace(/[\\/]+$/, "") : whole;
  const cut = Math.max(normal.lastIndexOf("/"), normal.lastIndexOf("\\"));
  // `/a.log`、`C:\a.log` 的上一级是根（`/`、`C:\`）
  const parent = cut < 0 ? normal : normal.slice(0, cut === 0 || normal[cut - 1] === ":" ? cut + 1 : cut);
  try {
    const found = await call<{ root?: string | null }>("repo.locate", { path: open.dir ? normal : parent });
    const root = found.root ? found.root.replace(/[\\/]+$/, "") : "";
    if (root && (norm(normal) === norm(root) || norm(normal).startsWith(`${norm(root)}/`))) {
      const rest = normal.slice(root.length).replace(/^[\\/]+/, "").replace(/\\/g, "/");
      return { root: known(found.root!), path: rest };
    }
  } catch {
    // 照不在仓库里算
  }
  if (open.kind === "repo") return { root: known(open.root), path: open.path };
  return open.dir ? { root: normal, path: "" } : { root: parent, path: normal.slice(cut + 1) };
}

/** 在文件页打开（文件，带行号的跳到那一行）、显示（目录）。 */
async function reveal(open: Place): Promise<void> {
  const { root, path } = await scope(open);
  openInFiles(root, path, { line: open.line ?? undefined, col: open.col ?? undefined, dir: open.dir || !path });
}

async function save(open: Place): Promise<void> {
  const { root, path } = await scope(open);
  await download(path, root);
}

/** 主机上的完整路径，照主机的写法（Windows 的盘符、网络路径用反斜杠）。 */
function full(open: Place): string {
  const path =
    open.kind === "outside" ? open.path : open.path ? `${open.root.replace(/[\\/]+$/, "")}/${open.path}` : open.root;
  return /^[A-Za-z]:[\\/]|^\\\\/.test(path) ? path.replace(/\//g, "\\") : path;
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

function entries(open: Exclude<LinkOpen, { kind: "ask" }>): MenuEntry[] {
  const head: MenuEntry[] = [{ text: open.shown, head: true }];
  if (open.kind === "url") {
    return [
      ...head,
      { text: t("在新标签页中打开"), icon: "ext", run: () => void window.open(open.url, "_blank", "noopener,noreferrer") },
      { text: t("复制链接"), icon: "copy", run: () => copy(open.url) },
    ];
  }
  const items: MenuEntry[] = [
    ...head,
    open.dir
      ? { text: t("在文件页中显示"), icon: "files", run: () => void reveal(open) }
      : { text: t("在文件页中打开"), icon: "files", run: () => void reveal(open) },
  ];
  if (!open.dir) items.push({ text: t("下载"), icon: "dl", run: () => void save(open) });
  items.push({ sep: true }, { text: t("复制路径"), icon: "copy", run: () => copy(full(open)) });
  if (open.kind === "repo" && open.path) items.push({ text: t("复制相对路径"), run: () => copy(open.path) });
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

/** 回复里的链接上单击、中键、右键。`alive`：对话还开着；`done`：问到了新的路径，重画。 */
export function linkEvent(chat: Chat, event: MouseEvent, alive: () => boolean, done: () => void): void {
  const anchor = (event.target as Element | null)?.closest?.(".md a[href]");
  if (!anchor) return;
  const href = anchor.getAttribute("href") ?? "";
  const open = opening(chat, href);
  if (!open) return;
  event.preventDefault();
  const at = event.type === "contextmenu" ? { x: event.clientX, y: event.clientY } : null;
  void follow(chat, href, open, at, alive, done);
}

async function follow(
  chat: Chat,
  href: string,
  open: LinkOpen,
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
  if (at) {
    menuAt(at.x, at.y, entries(open));
    return;
  }
  if (open.kind === "url") window.open(open.url, "_blank", "noopener,noreferrer");
  else await reveal(open);
}

/** 终端里认出来的链接（核心的 `links::TermLink`）：占哪几截（`row` 是缓冲区里的行号，`end` 不含）、依次试的几个
 *  写法。 */
export interface TermLink {
  pieces: { row: number; start: number; end: number }[];
  shown: string;
  targets: (
    | { kind: "url"; url: string }
    | { kind: "path"; shown: string; path: string; line: number | null; col: number | null; tries: LinkAsk["tries"] }
  )[];
}

/** 依次试几个写法：网址就是它；路径问主机在不在，不在的看下一个（接错了的退回只看那一行的）。 */
async function usable(link: TermLink): Promise<Exclude<LinkOpen, { kind: "ask" }> | null> {
  for (const target of link.targets) {
    if (target.kind === "url") return { kind: "url", shown: target.url, url: target.url };
    const found = await probe(target);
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
export async function termLink(link: TermLink, at?: { x: number; y: number }): Promise<void> {
  const open = await usable(link);
  if (!open) {
    fail(tf("无法打开：{path}", { path: link.shown }));
    return;
  }
  if (at) menuAt(at.x, at.y, entries(open));
  else if (open.kind === "url") window.open(open.url, "_blank", "noopener,noreferrer");
  else await reveal(open);
}
