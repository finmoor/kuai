// 从会话到 Git、文件页：打开会话里点到的文件、目录，打开会话开在的目录（同电脑版 fr-app 的
// workspace/open_path.rs）。
//
// 点到的不一定在会话所在的仓库里（别的仓库、`/tmp` 里的日志），会话也不一定开在仓库里（「其他目录…」、
// 临时会话）。先问主机它在哪个仓库里（`repo.locate`）：在仓库里的打开那个仓库，列表里没有的登记进去；列表里的
// 仓库里面的子仓库、别的仓库的工作树只打开，不登记。不在仓库里的按普通目录打开：文件页照用，Git 页带
// 「初始化仓库」；不替用户 `git init`。
import { path_parent, path_within } from "./core/fr_web";
import { openInFiles } from "./filesState";
import { adoptRepo, gitUrl, isPlain, markPlain, repos } from "./gitState";
import { openedRepos } from "./RepoTabs";
import { call, go, groupOf, sessionInfo } from "./state";

/** 主机上的一个文件、目录在哪儿打开。 */
export interface Spot {
  /** 所在的仓库；不在仓库里的是按哪个目录打开 */
  root: string;
  /** 相对它的路径（就是它自己的是空的） */
  path: string;
  /** 不在仓库里 */
  plain: boolean;
  /** 是仓库，列表里还没有、该登记的 */
  fresh: boolean;
}

/** `full`（完整路径）在哪个仓库里。`home` 是会话开在的目录：不在仓库里的先看在不在它里面，再看打开着的普通
 *  目录，都不含它的就是它所在的目录（目录是它自己）。 */
export async function locate(full: string, dir: boolean, home?: string): Promise<Spot> {
  let found: { root?: string | null; worktree?: boolean } | null = null;
  try {
    found = await call("repo.locate", { path: dir ? full : path_parent(full) });
  } catch {
    // 目录没了、仓库打不开的：照它所在的目录打开，那一页写原因
  }
  const root = found?.root ?? "";
  const path = root ? path_within(root, full) : undefined;
  const opened = openedRepos();
  // 打开着的照它的写法：Windows 上同一个目录有几种（斜杠、大小写），写法不同就成了两份
  const same = (list: string[], one: string) => list.find((other) => path_within(other, one) === "");
  if (path !== undefined) {
    const listed = repos.value.map((repo) => repo.path);
    const known = same(listed, root);
    const fresh = !found?.worktree && !listed.some((repo) => path_within(repo, root) !== undefined);
    return { root: known ?? same(opened, root) ?? root, path, plain: false, fresh };
  }
  const holds = (one: string) => path_within(one, full) !== undefined;
  const open = opened.filter((one) => isPlain(one) && holds(one)).sort((a, b) => b.length - a.length)[0];
  const base = home && holds(home) ? home : (open ?? (dir ? full : path_parent(full)));
  return { root: same(opened, base) ?? base, path: path_within(base, full) ?? "", plain: found !== null, fresh: false };
}

/** 打开前：没登记过的仓库登记进列表；不是仓库的记下来，Git 页直接照普通目录画，不等订阅失败。回打开哪个。 */
async function settle(spot: Spot): Promise<string> {
  if (spot.plain) markPlain(spot.root, true);
  return spot.fresh ? await adoptRepo(spot.root) : spot.root;
}

/** 会话里点到的文件、目录：到文件页打开（文件，带行号的跳到那一行）、显示（目录）。 */
export async function openPath(full: string, at: { line?: number; col?: number; dir: boolean }, home?: string): Promise<void> {
  const spot = await locate(full, at.dir, home);
  openInFiles(await settle(spot), spot.path, { ...at, dir: at.dir || !spot.path });
}

/** 打开会话开在的目录 `dir`（不是登记过的仓库；可能后来在里面 `git init` 了，先问一次）：文件页或 Git 页。 */
export async function openDir(dir: string, files: boolean): Promise<void> {
  const spot = await locate(dir, true, dir);
  const root = await settle(spot);
  if (files) openInFiles(root, spot.path, { dir: true });
  else go(gitUrl(root));
}

/** 会话开在的目录；开在登记过的仓库里的是 null（照仓库打开）。 */
export function dirOf(session: string): string | null {
  const group = groupOf(session);
  if (!group || group.kind === "repo") return null;
  return group.kind === "dir" ? group.key : (sessionInfo(session)?.cwd ?? null);
}
