// 托管平台的网页（同电脑版 fr-git/src/repo/web.rs）：在浏览器新标签页打开仓库、分支、提交，创建拉取请求。
// 自己搭的平台在主机上指定过的照它，没有的第一次用到时问是哪种，记在浏览器里（按平台的主机名，各台 Kuai 主机
// 共用）。
import { hosting_forges } from "./core/fr_web";
import { current, head, repoPath } from "./gitState";
import { t, tf } from "./i18n";
import { connection, machine } from "./state";
import { choose, fail, say, type MenuEntry } from "./ui";

const PICKED = "kuai.git.hosting";

interface WebRemote {
  remote: string;
  base: string;
  host: string;
  known?: string;
}

interface ForgeRow {
  key: string;
  label: string;
  request: string;
}

function forges(): ForgeRow[] {
  return JSON.parse(hosting_forges(machine())) as ForgeRow[];
}

function saved(): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(PICKED) ?? "{}") as Record<string, string>;
  } catch {
    return {};
  }
}

function webRemotes(): WebRemote[] {
  const mine = current();
  return mine ? (JSON.parse(mine.web_remotes(machine())) as WebRemote[]) : [];
}

/** 这个主机名是哪种平台：主机上指定过的、公开的站点直接认，别的看记下的；没记过是 null。 */
function forgeOf(web: WebRemote): string | null {
  return web.known ?? saved()[web.host] ?? null;
}

/** 「合并请求」在默认远程的平台上的叫法（还不知道是哪种平台时叫合并请求）。 */
export function requestName(): string {
  const mine = current();
  const remote = mine?.web_remote() ?? "";
  const web = webRemotes().find((one) => one.remote === remote);
  const forge = (web && forgeOf(web)) ?? "other";
  return forges().find((row) => row.key === forge)?.request ?? t("合并请求");
}

/** 在新标签页打开（只在点击里调，浏览器才不拦）。 */
function open(url: string): void {
  window.open(url, "_blank", "noopener");
}

/** 问这个主机是哪种平台，记下来。取消是 null。 */
async function askForge(web: WebRemote): Promise<string | null> {
  const rows = forges();
  const picked = await choose({
    title: tf("{host} 使用哪种托管平台？", { host: web.host }),
    body: t("「其他」仅支持打开仓库首页。"),
    options: rows.map((row) => ({ label: row.label })),
    selected: 1,
    action: t("确定"),
  });
  if (!picked) return null;
  const forge = rows[picked.index]?.key ?? "other";
  localStorage.setItem(PICKED, JSON.stringify({ ...saved(), [web.host]: forge }));
  return forge;
}

/** 打开远程 `remote` 上的网页：`kind` 是 `repo`、`commit`、`branch`、`new_request`。 */
export async function openWeb(remote: string, kind: "repo" | "commit" | "branch" | "new_request", arg = ""): Promise<void> {
  const web = webRemotes().find((one) => one.remote === remote);
  if (!web) {
    fail(tf("{remote} 不是托管平台的地址，无法打开网页。", { remote }));
    return;
  }
  if (kind === "repo") return open(web.base);
  const forge = forgeOf(web) ?? (await askForge(web));
  if (!forge) return;
  const got = JSON.parse(current()?.web_page(machine(), remote, forge, kind, arg) ?? "null") as { url: string; fallback: boolean } | null;
  if (!got) return;
  open(got.url);
  if (got.fallback && kind === "new_request") say({ text: t("无法打开合并请求创建页，已打开仓库首页。"), info: true });
}

/** 「更多」里的一组：各远程的网页、从当前分支创建合并请求。没有能开网页的远程时没有。 */
export function webMenu(): MenuEntry[] {
  const remotes = webRemotes();
  if (remotes.length === 0) return [];
  const items: MenuEntry[] = [{ sep: true }, { text: t("在浏览器中打开"), head: true }];
  for (const web of remotes) {
    const shown = web.base.split("://").pop() ?? web.base;
    items.push({ text: `${web.remote}  ·  ${shown}`, sub: true, run: () => void openWeb(web.remote, "repo") });
  }
  const branch = head.value?.branch;
  if (branch) {
    const source = JSON.parse(current()?.request_source(branch) ?? "null") as [string, string] | null;
    const request = requestName();
    items.push({
      text: source ? tf("创建{request}…", { request }) : tf("创建{request}（尚未推送）", { request }),
      sub: true,
      disabled: !source,
      run: () => source && void openWeb(source[0], "new_request", source[1]),
    });
  }
  return items;
}

/** 左栏一个远程的「在浏览器中打开」（同电脑版：认得出托管平台的才有）。 */
export function remoteWebItems(remote: string): MenuEntry[] {
  if (!webRemotes().some((one) => one.remote === remote)) return [];
  return [{ text: t("在浏览器中打开"), run: () => void openWeb(remote, "repo") }, { sep: true }];
}

/** 本地分支右键菜单里的两项（没有能开网页的远程时没有）。 */
export function branchWebItems(branch: string): MenuEntry[] {
  const remotes = webRemotes();
  if (remotes.length === 0) return [];
  const source = JSON.parse(current()?.request_source(branch) ?? "null") as [string, string] | null;
  const request = requestName();
  return [
    { sep: true },
    {
      text: source ? tf("创建{request}…", { request }) : tf("创建{request}（尚未推送）", { request }),
      disabled: !source,
      run: () => source && void openWeb(source[0], "new_request", source[1]),
    },
    { text: t("在网页上查看"), disabled: !source, run: () => source && void openWeb(source[0], "branch", source[1]) },
  ];
}

/** 远程分支右键菜单里的两项。 */
export function remoteBranchWebItems(name: string): MenuEntry[] {
  const parts = JSON.parse(current()?.split_remote_ref(name) ?? "null") as [string, string] | null;
  if (!parts || !webRemotes().some((one) => one.remote === parts[0])) return [];
  const request = requestName();
  return [
    { sep: true },
    { text: tf("创建{request}…", { request }), run: () => void openWeb(parts[0], "new_request", parts[1]) },
    { text: t("在网页上查看"), run: () => void openWeb(parts[0], "branch", parts[1]) },
  ];
}

/** 提交右键菜单里的两项：在网页上查看、复制链接。没推送的灰着。复制链接要先知道是哪种平台。 */
export async function commitWebItems(id: string): Promise<MenuEntry[]> {
  const mine = current();
  const remote = mine?.web_remote() ?? "";
  const web = webRemotes().find((one) => one.remote === remote);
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
  const forge = forgeOf(web);
  const link = forge ? (JSON.parse(mine.web_page(machine(), remote, forge, "commit", id)) as { url: string; fallback: boolean } | null) : null;
  if (link && !link.fallback) {
    items.push({ text: t("复制提交链接"), disabled: unpushed, run: () => void navigator.clipboard?.writeText(link.url) });
  }
  return items;
}
