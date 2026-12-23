// 工作树和子仓库（同电脑版 fr-git/src/repo/worktrees.rs、subs.rs）：两张总览表要读的、从总览进到一个工作树或
// 子仓库再回来、子模块的更新和打开。网页里「进去」就是打开那个目录的 Git 页，左栏顶上带「返回」。
import { signal } from "@preact/signals";
import { worktree_same_path } from "./core/fr_web";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
import { current, gitUrl, repoPath, write, writeCall, type HeadView, type Operation } from "./gitState";
import { confirm, fail, say } from "./ui";

/** 工作树总览的一行（核心的 `WorktreeView`）。 */
export interface TreeRow {
  path: string;
  head?: string;
  branch?: string;
  bare?: boolean;
  locked?: string;
  prunable?: string;
  main?: boolean;
  name: string;
  dir: string;
  short: string;
  made_by?: string;
  here: boolean;
}

/** 总览表上一个仓库的情况。 */
export interface Summary {
  branch?: string;
  head?: string;
  upstream: boolean;
  changes: number;
  ahead: number;
  behind: number;
  subject: string;
  time: number;
  error?: string;
}

/** 读几个仓库的情况（改动数、和上游差几个、最近提交）。 */
export async function summarize(paths: string[]): Promise<Record<string, Summary>> {
  const live = connection();
  if (!live || paths.length === 0) return {};
  const got = await live.call<{ items: { repo: string; head?: HeadView; error?: string }[] }>("repo.status", { repos: paths });
  const out: Record<string, Summary> = {};
  for (const item of got.items) {
    const head = item.head;
    out[item.repo] = head
      ? {
          branch: head.branch,
          head: head.head,
          upstream: !!head.upstream,
          changes: head.changes ?? 0,
          ahead: head.ahead ?? 0,
          behind: head.behind ?? 0,
          subject: head.last?.subject ?? "",
          time: head.last?.time ?? 0,
        }
      : { upstream: false, changes: 0, ahead: 0, behind: 0, subject: "", time: 0, error: item.error || t("读取失败") };
  }
  return out;
}

// ---------- 进去、回来 ----------

/** 从总览进去的：子目录 → 从哪个仓库的哪张总览进来的。最多两层（子仓库里再进它的工作树）。 */
export const entered = signal<Record<string, { root: string; kind: "worktree" | "subrepo" }>>({});

/** 进到一个工作树或子仓库：打开它的 Git 页（`then` 是去它的终端菜单、文件页时由调用方处理）。 */
export function enterChild(root: string, child: string, kind: "worktree" | "subrepo"): void {
  entered.value = { ...entered.value, [child]: { root, kind } };
  go(gitUrl(child));
}

/** 回到进来的那张总览。 */
export function leaveChild(path: string): boolean {
  const from = entered.value[path];
  if (!from) return false;
  go(gitUrl(from.root, from.kind === "worktree" ? "/worktrees" : "/subrepos"));
  return true;
}

// ---------- 工作树 ----------

/** 现在这个仓库的工作树。 */
export function worktrees(): TreeRow[] {
  const mine = current();
  return mine ? (JSON.parse(mine.worktrees()) as TreeRow[]) : [];
}

/** 这个分支在别的哪个工作树里检出着。 */
export function treeHolding(branch: string): TreeRow | undefined {
  return worktrees().find((tree) => !tree.here && tree.branch === branch);
}

/** 「新建工作树」对话框：`branch` 是预先选好的分支；本地还没有它的，带上从哪个远程分支新建（`from`）。 */
export const newTreeAsk = signal<{ branch?: string; from?: string } | null>(null);

/** 侧栏上有没有「工作树」这一项：从工作树总览进来的页面没有（都从那张表进）。 */
export function hasTreesItem(path: string): boolean {
  return entered.value[path]?.kind !== "worktree" && worktrees().length > 0;
}

/** 要检出的分支已经在别的工作树里检出了：问要不要进那个工作树（从工作树总览进来的页面只说明）。回 true 是
 * 这样处理了，不再检出。 */
export async function offerTreeHolding(branch: string): Promise<boolean> {
  const tree = treeHolding(branch);
  if (!tree) return false;
  const text = tree.main
    ? tf("分支 {branch} 已在主工作树中检出。", { branch })
    : tf("分支 {branch} 已在工作树 {name} 中检出。", { branch, name: tree.name });
  const root = repoPath.value;
  if (!hasTreesItem(root)) {
    fail(text);
    return true;
  }
  const ok = await confirm({ title: t("分支已在其他工作树中检出"), body: text, action: t("进入该工作树") });
  if (ok) enterChild(root, tree.dir, "worktree");
  return true;
}

/** 目录已经不在、又没锁定的工作树：清理会移除它们的记录。 */
export function staleTrees(): TreeRow[] {
  return worktrees().filter((tree) => tree.prunable !== undefined && tree.locked === undefined);
}

export async function pruneTrees(): Promise<void> {
  const stale = staleTrees();
  if (stale.length === 0) return say({ text: t("没有可清理的工作树。"), info: true });
  const ok = await confirm({
    title: t("清理工作树"),
    body: tf("将移除目录已不存在的工作树记录：\n{paths}", { paths: stale.map((tree) => tree.dir).join("\n") }),
    action: t("清理"),
  });
  if (!ok) return;
  const what = writeCall("repo.worktree.prune", {});
  if (what) await write(t("清理工作树"), what);
}

export async function lockTree(tree: TreeRow, lock: boolean): Promise<void> {
  const what = writeCall("repo.worktree.lock", { path: tree.dir, lock });
  if (what) await write(lock ? t("锁定工作树") : t("解除锁定"), what);
}

/** 移除一个工作树：目录会被删掉。`force`：有没提交的改动也删。 */
export async function removeTree(tree: TreeRow, force: boolean): Promise<boolean> {
  const what = writeCall("repo.worktree.delete", { path: tree.dir, force });
  if (!what) return false;
  const end = await write(t("移除工作树"), what);
  if (end.ok) {
    const next = { ...entered.value };
    delete next[tree.dir];
    entered.value = next;
  }
  return end.ok;
}

/** 新建工作树：`newBranch` 时新建分支 `branch`（从 `base`），否则检出已有的分支。做完回建在哪（kuaid 照 git
 * 列出来的写法回）。 */
export async function addTree(dir: string, branch: string, base: string | null): Promise<string | null> {
  const params = base === null ? { path: dir, branch } : { path: dir, new_branch: branch, ...(base ? { base } : {}) };
  const what = writeCall("repo.worktree.create", params);
  if (!what) return null;
  const end = await write(t("新建工作树"), what);
  return end.ok ? ((end.data?.path as string | undefined) ?? dir) : null;
}

/** 工作树的目录按这边的写法：本机的 Windows 路径用反斜杠（git 给的都是正斜杠）。 */
export function treeDir(path: string): string {
  return repoPath.value.includes("\\") ? path.replace(/\//g, "\\") : path;
}

export function samePath(a: string, b: string): boolean {
  return worktree_same_path(a, b);
}

// ---------- 子仓库 ----------

/** 各仓库找到的子仓库（相对仓库根，正斜杠）；`truncated`：目录太多没找完。 */
export const subrepos = signal<Record<string, { repos: string[]; truncated?: boolean } | undefined>>({});

/** 找一遍仓库目录里面的仓库（工作树不算）。子仓库、进来的工作树里面不再找。 */
export async function findSubrepos(root: string): Promise<void> {
  const live = connection();
  if (!live) return;
  if (entered.value[root]) {
    subrepos.value = { ...subrepos.value, [root]: { repos: [] } };
    return;
  }
  try {
    const got = await live.call<{ repos: string[]; truncated?: boolean; worktrees?: string[] }>("repo.subrepos", { repo: root });
    const own = got.repos.filter((rel) => !(got.worktrees ?? []).includes(rel));
    subrepos.value = { ...subrepos.value, [root]: { repos: own, ...(got.truncated ? { truncated: true } : {}) } };
  } catch {
    subrepos.value = { ...subrepos.value, [root]: { repos: [] } };
  }
}

/** 子仓库的完整路径：分隔符跟着仓库的写法。 */
export function subPath(root: string, relative: string): string {
  const windows = root.includes("\\");
  const sep = windows ? "\\" : "/";
  return root.replace(/[\\/]+$/, "") + sep + (windows ? relative.replace(/\//g, "\\") : relative);
}

/** `path` 是不是独立的仓库：有自己的仓库根，不是外面那个（`outer`）。目录被删了、子模块没初始化时，
 * git 在里面会往上找到外面的仓库。 */
async function ownRepo(path: string, outer: string | null): Promise<boolean> {
  const live = connection();
  if (!live) return false;
  const inner = await live.call<{ root?: string }>("repo.locate", { path }).then(
    (got) => got.root ?? null,
    () => null,
  );
  return inner !== null && inner !== outer;
}

async function toplevel(path: string): Promise<string | null> {
  const live = connection();
  if (!live) return null;
  return live.call<{ root?: string }>("repo.locate", { path }).then(
    (got) => got.root ?? null,
    () => null,
  );
}

/** 全部获取、全部拉取：交给 kuaid 一起做，做完有失败的才说（逐个写原因）。拉取只做能快进的，没设上游、
 * 不在分支上的跳过。`progress` 报做完了几个。 */
export async function bulkSubs(
  root: string,
  pull: boolean,
  summaries: Record<string, Summary>,
  progress: (done: number, total: number) => void,
): Promise<void> {
  const live = connection();
  const found = subrepos.value[root]?.repos ?? [];
  if (!live || found.length === 0) return;
  const label = pull ? t("全部拉取") : t("全部获取");
  let noUpstream = 0;
  let detached = 0;
  const targets = found.filter((relative) => {
    if (!pull) return true;
    // 状态还没读到（或者读失败）的照样拉：kuaid 会说清楚为什么不行
    const summary = summaries[subPath(root, relative)];
    if (summary && !summary.error && !summary.branch) detached += 1;
    else if (summary && !summary.error && !summary.upstream) noUpstream += 1;
    else return true;
    return false;
  });
  if (targets.length === 0) return say({ text: t("没有可拉取的子仓库。"), info: true });
  const failed: [string, string][] = [];
  const skipped: [string, string][] = [];
  // 先核对每个子仓库还是独立的仓库：目录被删了、换成了普通文件夹时，「全部拉取」就成了拉取这个仓库
  const outer = await toplevel(root);
  const names: Record<string, string> = {};
  const repos: string[] = [];
  for (const relative of targets) {
    const path = subPath(root, relative);
    if (!(await ownRepo(path, outer))) {
      skipped.push([relative, t("并非独立仓库，已跳过。")]);
      continue;
    }
    names[path] = relative;
    repos.push(path);
  }
  const total = targets.length;
  progress(skipped.length, total);
  let items: Operation["items"] = [];
  if (repos.length > 0) {
    try {
      let op = await live.call<Operation>(pull ? "repo.pull" : "repo.fetch", { repos });
      const count = (next: Operation) => progress(skipped.length + next.items.filter((item) => finished(item.state)).length, total);
      if (!op.done) {
        const stream = live.stream("operation.wait", { id: op.id }, (head) => {
          op = head.result as Operation;
          count(op);
        });
        const { head } = await stream.done;
        op = head.result as Operation;
      }
      count(op);
      items = op.items;
    } catch (err) {
      const why = err instanceof Error ? err.message : String(err);
      for (const path of repos) failed.push([names[path], why]);
      repos.length = 0;
    }
  }
  for (const item of items) {
    const relative = names[item.target];
    if (relative === undefined) continue;
    delete names[item.target];
    const why = item.stderr ?? item.message ?? "";
    if (item.state === "done") continue;
    // 分叉了：要合并、变基的进到那个子仓库里做；算没成，逐个写原因
    if (item.state === "skipped" && item.outcome !== "diverged") skipped.push([relative, why]);
    else if (finished(item.state)) failed.push([relative, why]);
    // 和 kuaid 的连接断了：不知道做没做完
    else failed.push([relative, t("连接中断")]);
  }
  for (const relative of Object.values(names)) failed.push([relative, t("连接中断")]);
  // 全部成功、只是跳过了几个的不提示（总览表里看得到）；有失败的才说，逐个写原因
  if (failed.length === 0) return;
  let text = tf("{n} 个子仓库已完成", { n: total - failed.length - skipped.length });
  text += tf("，{n} 个失败", { n: failed.length });
  if (skipped.length) text += tf("，{n} 个已跳过", { n: skipped.length });
  if (noUpstream) text += tf("，{n} 个未设置上游，已跳过", { n: noUpstream });
  if (detached) text += tf("，{n} 个不在分支上，已跳过", { n: detached });
  const listed = [...failed, ...skipped].sort((a, b) => a[0].localeCompare(b[0]));
  say({ title: label, text, detail: listed.map(([path, why]) => `${path}\n${why.trim()}\n`).join("\n") });
}

function finished(state: string): boolean {
  return state !== "queued" && state !== "running";
}

// ---------- 子模块 ----------

/** 更新子模块（没检出的会检出）；`path` 不给是全部。 */
export async function updateSubmodules(path?: string): Promise<void> {
  const what = writeCall("repo.submodule.update", path ? { path } : {});
  if (what) await write(t("更新子模块"), what);
}

/** 打开子模块（相对仓库根）：它就是仓库目录下的另一个仓库。没初始化的子模块目录里没有自己的仓库，git 会往上找到
 * 这个仓库：问要不要初始化。 */
export async function openSubmodule(root: string, relative: string): Promise<void> {
  const full = subPath(root, relative);
  const outer = await toplevel(root);
  if (await ownRepo(full, outer)) return go(gitUrl(full));
  const ok = await confirm({
    title: t("初始化子模块？"),
    body: tf("子模块 {path} 尚未初始化。初始化将从远程获取内容。", { path: relative }),
    action: t("初始化"),
  });
  if (ok) await updateSubmodules(relative);
}
