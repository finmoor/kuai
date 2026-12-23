// 托管平台的网页（同电脑版 fr-git/src/repo/web.rs）：在浏览器新标签页打开仓库、分支、提交，创建合并请求（平台能在
// 这里创建的开 GitRequests 的框）。主机名是哪种平台在主机上指定，没指定的第一次用到时问。
import { signal } from "@preact/signals";
import { board, marks, openSite, spot, type ForgeSpot } from "./forge";
import { defaultRemote } from "./gitActions";
import { current, gitUrl, head, repoPath } from "./gitState";
import { t, tf } from "./i18n";
import { connection, go, machine } from "./state";
import { fail, say, type MenuEntry } from "./ui";

/** 有网页的几个远程。 */
function webRemotes(): ForgeSpot[] {
  const mine = current();
  return mine ? (JSON.parse(mine.web_remotes(machine())) as ForgeSpot[]) : [];
}

const webRemote = (remote: string) => webRemotes().find((one) => one.remote === remote);

/** 「合并请求」在这个仓库的平台上的叫法（还不知道是哪种平台时叫合并请求）。 */
export function requestName(): string {
  const remote = current()?.web_remote() ?? "";
  return spot.value?.request ?? webRemote(remote)?.request ?? t("合并请求");
}

/** 「合并请求」页；`id` 是选中哪一个。 */
export function requestUrl(repo: string, id = ""): string {
  return gitUrl(repo, `/requests${id ? `/${encodeURIComponent(id)}` : ""}`);
}

/** 在新标签页打开（只在点击里调，浏览器才不拦）。 */
function open(url: string): void {
  window.open(url, "_blank", "noopener");
}

/** 打开远程 `remote` 上的网页：`kind` 是 `repo`、`commit`、`branch`、`new_request`。 */
export async function openWeb(remote: string, kind: "repo" | "commit" | "branch" | "new_request", arg = ""): Promise<void> {
  const web = webRemote(remote);
  if (!web) {
    fail(tf("{remote} 不是托管平台的地址，无法打开网页。", { remote }));
    return;
  }
  if (kind === "repo") return open(web.web);
  const forge = web.forge || (await openSite("ask", web.host));
  if (!forge) return;
  const got = JSON.parse(current()?.web_page(machine(), remote, forge, kind, arg) ?? "null") as { url: string; fallback: boolean } | null;
  if (!got) return;
  open(got.url);
  if (got.fallback && kind === "new_request") say({ text: t("无法打开合并请求创建页，已打开仓库首页。"), info: true });
}

// ---------- 创建合并请求 ----------

/** 开着的创建框：从哪个本地分支，到哪个远程。 */
export const creating = signal<{ repo: string; remote: string; source: string } | null>(null);

/** 本地分支推到的远程和在远程上的名字；没推送过是 null。 */
function sourceOf(branch: string): [string, string] | null {
  return JSON.parse(current()?.request_source(branch) ?? "null") as [string, string] | null;
}

/** 在这里的框里创建（`here`），还是打开网页（`web`）；没推送过又只能打开网页的是空的。复刻来的仓库在网页上创建。 */
export function createWay(branch: string): "here" | "web" | "" {
  const source = sourceOf(branch);
  const at = webRemote(source?.[0] ?? defaultRemote());
  if (at?.create && (spot.value ?? at).web === at.web) return "here";
  return at && source ? "web" : "";
}

/** 从本地分支 `branch`（空的是当前分支）创建合并请求。 */
export async function createRequest(branch = head.value?.branch ?? ""): Promise<void> {
  const repo = repoPath.value;
  const source = sourceOf(branch);
  const remote = source?.[0] ?? defaultRemote();
  const at = webRemote(remote);
  if (!at) return fail(tf("{remote} 不是托管平台的地址，无法打开网页。", { remote }));
  let here = createWay(branch) === "here";
  if (!at.forge) {
    const forge = await openSite("ask", at.host);
    if (!forge) return;
    // 刚指定的还没推到这一端：照清单看它能不能创建
    const kind = board.value?.now?.kinds.find((one) => one.key === forge);
    here = kind?.features?.includes("create") ?? false;
    if (!here && source) {
      const got = JSON.parse(current()?.web_page(machine(), remote, forge, "new_request", source[1]) ?? "null") as { url: string } | null;
      return got ? open(got.url) : undefined;
    }
  }
  if (here) creating.value = { repo, remote, source: branch };
  else if (source) await openWeb(source[0], "new_request", source[1]);
  else fail(t("当前分支尚未推送"));
}

/** 本地分支的「创建合并请求…」：已经有打开着的改成查看它；开不了的灰着。 */
function requestItem(branch: string): MenuEntry {
  const request = requestName();
  const mine = marks.value.branches[branch]?.request;
  if (mine && (mine.kind === "open" || mine.kind === "draft")) {
    return { text: tf("查看{request} {id}", { request, id: mine.id }), run: () => go(requestUrl(repoPath.value, mine.id)) };
  }
  const way = createWay(branch);
  return {
    text: way ? tf("创建{request}…", { request }) : tf("创建{request}（尚未推送）", { request }),
    disabled: !way,
    run: () => void createRequest(branch),
  };
}

// ---------- 各处的菜单 ----------

/** 「更多」里的一组：各远程的网页、从当前分支创建合并请求。没有能开网页的远程时没有。 */
export function webMenu(): MenuEntry[] {
  const remotes = webRemotes();
  if (remotes.length === 0) return [];
  const items: MenuEntry[] = [{ sep: true }, { text: t("在浏览器中打开"), head: true }];
  for (const web of remotes) {
    items.push({ text: `${web.remote}  ·  ${web.shown}`, sub: true, run: () => void openWeb(web.remote, "repo") });
  }
  const branch = head.value?.branch;
  if (branch) items.push({ ...requestItem(branch), sub: true });
  return items;
}

/** 左栏一个远程的「在浏览器中打开」（同电脑版：认得出托管平台的才有）。 */
export function remoteWebItems(remote: string): MenuEntry[] {
  if (!webRemote(remote)) return [];
  return [{ text: t("在浏览器中打开"), run: () => void openWeb(remote, "repo") }, { sep: true }];
}

/** 本地分支右键菜单里的两项（没有能开网页的远程时没有）。 */
export function branchWebItems(branch: string): MenuEntry[] {
  if (webRemotes().length === 0) return [];
  const source = sourceOf(branch);
  return [
    { sep: true },
    requestItem(branch),
    { text: t("在网页上查看"), disabled: !source, run: () => source && void openWeb(source[0], "branch", source[1]) },
  ];
}

/** 远程分支右键菜单里的两项。 */
export function remoteBranchWebItems(name: string): MenuEntry[] {
  const parts = JSON.parse(current()?.split_remote_ref(name) ?? "null") as [string, string] | null;
  if (!parts || !webRemote(parts[0])) return [];
  const request = requestName();
  const mine = marks.value.remotes[name]?.request;
  const open = mine && (mine.kind === "open" || mine.kind === "draft");
  return [
    { sep: true },
    open
      ? { text: tf("查看{request} {id}", { request, id: mine.id }), run: () => go(requestUrl(repoPath.value, mine.id)) }
      : { text: tf("创建{request}…", { request }), run: () => void openWeb(parts[0], "new_request", parts[1]) },
    { text: t("在网页上查看"), run: () => void openWeb(parts[0], "branch", parts[1]) },
  ];
}

/** 提交右键菜单里的两项：在网页上查看、复制链接。没推送的灰着。复制链接要先知道是哪种平台。 */
export async function commitWebItems(id: string): Promise<MenuEntry[]> {
  const mine = current();
  const remote = mine?.web_remote() ?? "";
  const web = webRemote(remote);
  if (!mine || !web) return [];
  const on = await connection()
    ?.call<{ items: string[] }>("repo.branch.contains", { repo: repoPath.value, commit: id, remote: true })
    .then((got) => got.items)
    .catch(() => null);
  const unpushed = Array.isArray(on) && on.length === 0;
  const items: MenuEntry[] = [
    { sep: true },
    {
      text: unpushed ? t("在网页查看提交（尚未推送）") : t("在网页查看提交"),
      disabled: unpushed,
      run: () => void openWeb(remote, "commit", id),
    },
  ];
  const link = web.forge ? (JSON.parse(mine.web_page(machine(), remote, web.forge, "commit", id)) as { url: string; fallback: boolean } | null) : null;
  if (link && !link.fallback) {
    items.push({ text: t("复制提交链接"), disabled: unpushed, run: () => void navigator.clipboard?.writeText(link.url) });
  }
  return items;
}
