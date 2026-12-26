// Git 页的各种操作：推拉、分支、标签、贮藏、改写历史。做法和问的话照电脑版（crates/fr-git 的 ops.rs、
// menus.rs、dialogs.rs）；真正的写在主机上做，这里问清楚、拼参数、说结果。
import { t, tf } from "./i18n";
import {
  banner,
  busy,
  changes,
  current,
  head,
  // 操作认所有的远程、分支：左栏过滤着时也一样
  allRefs as refs,
  report,
  repoPath,
  write,
  writeCall,
  type Branch,
  type Expect,
  type InProgress,
  type OpEnd,
  type StashRow,
} from "./gitState";
import { dropUndo, notifyWritten, rebaseUndoPoint, undoPoint } from "./gitCurate";
import { offerTreeHolding } from "./gitTrees";
import { choose, confirm, confirmAlt, fail, form, reason, say, type ImpactRow } from "./ui";
import { branch_name_from, first_remote_branch, merge_predict_text, push_summary } from "./core/fr_web";
import { aloneRow, countText, findRow, listAlone, listCommits, row, type Listed } from "./gitImpact";
import { activityOpen } from "./gitActivity";
import { rememberDeleted } from "./gitRecover";
import { connection, handshake } from "./state";

// ---------- 小件 ----------

function setting(name: string): boolean {
  return localStorage.getItem(`kuai.git.${name}`) === "1";
}

function setSetting(name: string, on: boolean): void {
  localStorage.setItem(`kuai.git.${name}`, on ? "1" : "0");
}

/** 拉取菜单里的「拉取前自动贮藏本地修改」。 */
export function pullAutostash(): boolean {
  return setting("pull_autostash");
}

export function togglePullAutostash(): void {
  setSetting("pull_autostash", !pullAutostash());
}

function remoteNames(): string[] {
  return (refs.value?.remotes ?? []).map((remote) => remote.name);
}

export function defaultRemote(): string {
  const names = remoteNames();
  return names.includes("origin") ? "origin" : (names[0] ?? "origin");
}

/** 远程分支的短名拆成（远程，分支）：远程名里可以有 `/`，取最长的那个。 */
export function splitRemote(name: string): [string, string] | null {
  const remote = remoteNames()
    .filter((remote) => name.startsWith(`${remote}/`))
    .sort((a, b) => b.length - a.length)[0];
  if (remote) return [remote, name.slice(remote.length + 1)];
  const at = name.indexOf("/");
  return at > 0 ? [name.slice(0, at), name.slice(at + 1)] : null;
}

function localBranches(): Branch[] {
  const out: Branch[] = [];
  const walk = (nodes: { branch?: Branch; children?: unknown[] }[]) => {
    for (const node of nodes) {
      if (node.branch) out.push(node.branch);
      if (node.children) walk(node.children as { branch?: Branch; children?: unknown[] }[]);
    }
  };
  walk(refs.value?.branches ?? []);
  return out;
}

function remoteBranches(): Branch[] {
  const out: Branch[] = [];
  const walk = (nodes: { branch?: Branch; children?: unknown[] }[]) => {
    for (const node of nodes) {
      if (node.branch) out.push(node.branch);
      if (node.children) walk(node.children as { branch?: Branch; children?: unknown[] }[]);
    }
  };
  for (const remote of refs.value?.remotes ?? []) walk(remote.children);
  return out;
}

/** 当前分支的名字；分离的 HEAD 时是「HEAD」（同电脑版 `current_label`）。 */
export function currentName(): string {
  return head.value?.branch || "HEAD";
}

/** 不是当前分支时从哪拉取（同电脑版）：它的上游（上游还在时）；没设上游就看默认远程上有没有同名的分支。 */
export function pullFrom(branch: Branch): string | null {
  if (branch.upstream && !branch.gone) return branch.upstream;
  const candidate = `${defaultRemote()}/${branch.name}`;
  return remoteBranches().some((one) => one.name === candidate) ? candidate : null;
}

/** 完整引用名现在指向哪个提交（本地分支、远程分支）；不知道是 undefined。 */
function refTarget(full: string): string | undefined {
  if (full.startsWith("refs/heads/")) return localBranches().find((one) => one.name === full.slice(11))?.target;
  if (full.startsWith("refs/remotes/")) return remoteBranches().find((one) => one.name === full.slice(13))?.target;
  return undefined;
}

/** 工作区里有没有已跟踪文件的改动（切换分支、拉取时会碍事的那种）。 */
function hasTrackedChanges(): boolean {
  const now = changes.value;
  if (!now) return false;
  return now.staged_total > 0 || now.unstaged.some((row) => row.kind !== "untracked");
}

const detached = () => fail(t("处于分离的 HEAD 状态，请先切换到分支。"));

/** 名字合不合 git 的规矩；不合的是说明。 */
export function refNameError(name: string): string | null {
  if (name === "") return null;
  const bad =
    /[\s~^:?*[\\]/.test(name) ||
    name.includes("..") ||
    name.includes("//") ||
    /^[-/.]/.test(name) ||
    /[/.]$/.test(name) ||
    name.endsWith(".lock") ||
    name.includes("@{");
  return bad
    ? t("名称无效：不能包含空格、~ ^ : ? * [ \\、连续的两个点或斜杠，不能以 - / . 开头，也不能以 / . 结尾。")
    : null;
}

/**
 * 切换分支、检出之前：工作区有改动就先问怎么处理。返回要不要先贮藏；取消是 null。
 * `what` 是要做的事（「切换到 main」），`keep` 是「不贮藏」那一项的叫法。
 */
async function withLocalChanges(what: string, keep: string, pull = false): Promise<boolean | null> {
  if (!hasTrackedChanges()) return false;
  const count = (changes.value?.unstaged_total ?? 0) + (changes.value?.staged_total ?? 0);
  const picked = await choose({
    title: t("工作区有未提交的改动"),
    body: tf("执行「{what}」前，如何处理这 {count} 个文件的改动？", { what, count }),
    options: [
      {
        label: keep,
        detail: pull ? t("改动与拉取的内容冲突时不执行，原改动保留。") : t("改动与检出目标冲突时不执行，原改动保留。"),
      },
      {
        label: t("先贮藏，完成后恢复"),
        detail: pull
          ? t("贮藏已跟踪文件的改动（未跟踪文件不动），完成后自动恢复；恢复有冲突时贮藏保留在侧栏中。")
          : t("贮藏改动（含未跟踪文件），完成后自动恢复；恢复有冲突时贮藏保留在侧栏中。"),
      },
    ],
    selected: setting("stash_before_switch") ? 1 : 0,
    action: t("继续"),
  });
  if (!picked) return null;
  setSetting("stash_before_switch", picked.index === 1);
  return picked.index === 1;
}

/** 贮藏着切换做完了：放回改动有冲突、暂存的没放回暂存区、自动贮藏没删掉时说一声。 */
function afterStashed(label: string, end: OpEnd): void {
  if (!end.ok || !end.data) return;
  if (end.data.restore === "conflict") {
    say({
      title: tf("{label}已完成，恢复改动遇到冲突", { label }),
      text: t("请解决冲突并暂存；确认无遗漏后再删除侧栏中的自动贮藏。"),
      detail: typeof end.data.error === "string" ? end.data.error : undefined,
      sticky: true,
    });
  } else if (end.data.restore === "unstaged") {
    fail(t("原暂存改动已恢复到工作区，未重新暂存。"));
  }
  if (end.data.kept === true) fail(t("改动已恢复，自动贮藏删除失败。请在侧栏删除。"));
}

async function run(label: string, method: string, params: object, expect?: Expect, live = false): Promise<OpEnd | null> {
  const what = writeCall(method, params, expect);
  if (!what) return null;
  return write(label, what, { live });
}

// ---------- 获取、拉取、推送 ----------

export function fetch(options: { remote?: string; prune?: boolean } = {}): void {
  void run(t("获取"), "repo.remote.fetch", options, undefined, true);
}

/** 获取一个远程；写了 `commit` 的只取那一个提交。成了是 true。 */
export async function fetchFrom(remote: string, commit?: string): Promise<boolean> {
  const end = await run(t("获取"), "repo.remote.fetch", { remote, ...(commit ? { commit } : {}) }, undefined, true);
  return end?.ok ?? false;
}

/** 当前分支的上游在哪个远程（同电脑版 `upstream_remote`：远程名可能带斜杠，取最长的那个前缀）。 */
export function upstreamRemote(): string | null {
  const upstream = head.value?.upstream;
  if (!upstream) return null;
  const names = (refs.value?.remotes ?? []).map((one) => one.name).filter((name) => upstream.startsWith(`${name}/`));
  return names.sort((a, b) => b.length - a.length)[0] ?? null;
}

export type PullMode = "default" | "rebase" | "ff_only";

export async function pull(mode: PullMode = "default"): Promise<void> {
  const now = head.value;
  if (!now) return;
  let upstream: string | undefined;
  if (!now.upstream) {
    // 没有上游：远程上有同名分支就问要不要设成上游
    if (!now.branch) return detached();
    const candidate = `${defaultRemote()}/${now.branch}`;
    if (!remoteBranches().some((branch) => branch.name === candidate)) {
      fail(tf("{branch} 未设置上游，远程无同名分支。", { branch: now.branch }));
      return;
    }
    const ok = await confirm({
      title: t("设置上游并拉取？"),
      body: tf("{branch} 未设置上游，将设为 {candidate} 后拉取。", { branch: now.branch, candidate }),
      action: t("设置并拉取"),
    });
    if (!ok) return;
    upstream = candidate;
  }
  let autostash = pullAutostash() && hasTrackedChanges();
  if (!autostash) {
    const stash = await withLocalChanges(t("拉取"), t("不贮藏，直接拉取"), true);
    if (stash === null) return;
    autostash = stash;
  }
  const params = { ...(mode === "default" ? {} : { mode }), autostash, ...(upstream ? { upstream } : {}) };
  // 拉到的是现在这个分支：问的时候切了分支、HEAD 动了就不拉
  const point = undoPoint();
  const end = await run(t("拉取"), "repo.branch.pull", params, { head: true }, true);
  if (end) notifyWritten(t("已拉取"), point, end);
}

function pushTo(branch: string, remote: string, remoteBranch: string, setUpstream: boolean, lease?: string | null): object {
  const target = `refs/heads/${remoteBranch}`;
  return {
    to: [
      {
        remote,
        refs: [`refs/heads/${branch}:${target}`],
        set_upstream: setUpstream,
        ...(lease !== undefined ? { lease: { name: target, id: lease ?? "" } } : {}),
      },
    ],
  };
}

async function runPush(label: string, params: { to?: unknown[]; no_verify?: boolean }, expect?: Expect): Promise<boolean> {
  const what = writeCall("repo.push", params, expect);
  if (!what) return false;
  // 已经推出去的不提供撤销
  dropUndo();
  const end = await write(label, what, { live: true, push: true, quiet: true });
  if (end.ok) return true;
  // 装着 pre-push 钩子、又不像远程拒绝的：按钩子没通过报，可以只这次跳过钩子再推
  const repo = repoPath.value;
  const detail = end.detail || end.hint || "";
  if (!params.no_verify && !end.changed && !end.cancelled && !end.push_unknown && pushLooksLikeHook(detail)) {
    if ((await hooksPresent(repo, ["pre-push"])).length > 0) {
      // 推的还是钩子拦下的那些：现在就拼好（核对这时的分支、HEAD），之后动了就不推
      const branch = head.value?.branch ?? "";
      // 没写推到哪的是当前分支推到上游
      const upstream = head.value?.upstream ?? "";
      const remote = (upstream && splitRemote(upstream)?.[0]) || defaultRemote();
      const summary =
        push_summary(JSON.stringify(params), branch) ||
        (branch ? tf("{src} → {remote}", { src: branch, remote }) : tf("当前分支 → {remote}", { remote }));
      const retry = writeCall("repo.push", { ...params, no_verify: true }, { ...(expect ?? {}), head: true });
      say({
        text: t("pre-push 钩子未通过，未推送。"),
        sticky: true,
        actions: [
          ...(end.op ? [{ label: t("查看输出"), run: () => (activityOpen.value = { repo, op: end.op }) }] : []),
          {
            label: t("跳过钩子并推送…"),
            run: () =>
              void confirm({
                title: t("跳过钩子并推送？"),
                body: tf("仅本次跳过 pre-push 钩子（--no-verify），重新推送：{what}。", { what: summary }),
                action: t("跳过钩子并推送"),
              }).then((ok) => ok && retry && void write(label, retry, { live: true, push: true })),
          },
        ],
      });
      return false;
    }
  }
  report(end);
  return false;
}

/** 选远程推送 `branch`：`fresh` 是从没推送过的，否则是「推送并设置上游…」。 */
async function pushToRemote(branch: string, fresh: boolean): Promise<boolean> {
  const remotes = refs.value?.remotes ?? [];
  if (remotes.length === 0) {
    fail(t("未配置远程。"));
    return false;
  }
  const upstream = head.value?.upstream;
  const preferred = (!fresh && upstream ? splitRemote(upstream)?.[0] : undefined) ?? defaultRemote();
  const picked = await choose({
    title: fresh ? tf("推送新分支 {branch}？", { branch }) : tf("推送 {branch} 并设置上游", { branch }),
    body: fresh
      ? tf("将在所选远程创建与 {branch} 同名的分支。", { branch })
      : tf("将 {branch} 推送到所选远程的同名分支，并设为上游。", { branch }),
    options: remotes.map((remote) => ({ label: remote.name, detail: remote.url })),
    selected: Math.max(
      0,
      remotes.findIndex((remote) => remote.name === preferred),
    ),
    checks: [{ label: t("设为上游"), on: true }],
    action: t("推送"),
  });
  if (!picked) return false;
  const remote = remotes[picked.index]?.name;
  if (!remote) return false;
  return runPush(t("推送"), pushTo(branch, remote, branch, picked.checks[0] ?? true));
}

/** 推送当前分支；还没有上游的先确认推到哪个远程。 */
export async function push(): Promise<boolean> {
  const now = head.value;
  if (!now) return false;
  if (!now.branch) {
    detached();
    return false;
  }
  if (now.upstream) return runPush(t("推送"), {});
  return pushToRemote(now.branch, true);
}

export function pushSetUpstream(): void {
  const branch = head.value?.branch;
  if (!branch) return detached();
  void pushToRemote(branch, false);
}

export async function pushTags(): Promise<void> {
  await runPush(t("推送标签"), { to: [{ remote: defaultRemote(), tags: true }] });
}

/** 创建合并请求前推送：本地分支推成远程上的 `name`；没推送过的设为上游。 */
export function pushForRequest(branch: string, remote: string, name: string, fresh: boolean): Promise<boolean> {
  return runPush(t("推送"), pushTo(branch, remote, name, fresh));
}

/** 推送一个本地分支（侧栏的菜单）：有上游推到上游，没有的先选远程。 */
export async function pushBranch(branch: Branch): Promise<void> {
  if (branch.current) {
    await push();
    return;
  }
  const parts = branch.upstream ? splitRemote(branch.upstream) : null;
  if (!parts) {
    await pushToRemote(branch.name, true);
    return;
  }
  await runPush(t("推送"), pushTo(branch.name, parts[0], parts[1], false));
}

/**
 * 强制推送（`--force-with-lease`，同电脑版 force_push）：先获取那个远程，再列出远程会丢的、本地推上去的提交；
 * 推送时按获取后远程分支的位置比，本地分支确认后又动了也不推。
 */
export async function forcePush(branch?: Branch): Promise<void> {
  const mine = branch ?? localBranches().find((one) => one.current);
  if (!mine) return detached();
  const live = connection();
  if (!live) return;
  // 没有上游的推到默认远程的同名分支，并设为上游
  const parts = mine.upstream ? splitRemote(mine.upstream) : null;
  const [remote, remoteBranch] = parts ?? [defaultRemote(), mine.name];
  const to = `${remote}/${remoteBranch}`;
  // 后台的获取：不问密码（要密码的算失败，按上次获取的说）
  let fetchError: string | null = null;
  const fetching = writeCall("repo.remote.fetch", { remote, prune: false, background: true });
  if (fetching) {
    const end = await write(t("强制推送前获取"), fetching, { live: true, quiet: true });
    if (end.cancelled) return;
    if (!end.ok) fetchError = (end.detail || end.hint || end.title || "").split("\n")[0];
  }
  const local = `refs/heads/${mine.name}`;
  const found = await live
    .call<{ items: (string | null)[] }>("repo.rev.parse", { repo: repoPath.value, revs: [`refs/remotes/${to}`, local] })
    .then((got) => got.items, () => [null, null]);
  const [remoteId, localId] = [found[0] ?? null, found[1] ?? null];
  let lost: Listed = { commits: [], total: 0, pushed: 0 };
  let ours: Listed = { commits: [], total: 0, pushed: 0 };
  if (remoteId && localId) {
    [lost, ours] = await Promise.all([listCommits([`${localId}..${remoteId}`], true, false), listCommits([`${remoteId}..${localId}`], false, false)]);
  }
  // 数不出远程会丢哪些：不能显示成「无」再让人确认
  const err = lost.error ?? ours.error;
  if (err) {
    fail(tf("无法核实强制推送的影响，未推送：{err}", { err }));
    return;
  }
  const rows: ImpactRow[] = [];
  if (remoteId) {
    rows.push(
      lost.total === 0
        ? row("plain", "cloud", t("远程会丢"), t("无"))
        : row("bad", "cloud", t("远程会丢"), tf("将从 {to} 移除 {total} 个远程独有提交：", { total: lost.total, to }), lost),
    );
    if (ours.total > 0) rows.push(row("plain", "up", t("本地推上去"), tf("{total} 个提交", { total: ours.total }), ours));
  }
  rows.push(row("plain", "info", t("保护"), t("远程有新提交时拒绝推送（--force-with-lease）。")));
  if (lost.total > 0) rows.push(row("warn", "archiveRestore", t("怎么找回"), tf("移除的提交可从本地 {to} 的记录找回，其他协作者须自行恢复。", { to })));
  const ok = await confirm({
    title: tf("强制推送 {name}？", { name: mine.name }),
    body:
      (remoteId
        ? tf("用本地的 {name} 覆盖 {to}。", { name: mine.name, to })
        : tf("将本地 {name} 推送到 {to}，新建远程分支。", { name: mine.name, to })) +
      (fetchError === null ? t("已获取远程最新状态。") : tf("获取远程失败：{err}。以下基于上次获取的状态。", { err: fetchError })),
    impact: rows,
    action: t("强制推送"),
    danger: true,
  });
  if (!ok) return;
  await runPush(t("推送"), pushTo(mine.name, remote, remoteBranch, !parts, remoteId ?? null), {
    revs: localId ? [{ rev: local, id: localId }] : [],
  });
}

/** 快进不是当前的分支（不用切换）。 */
export async function fastForward(branch: Branch): Promise<void> {
  const from = pullFrom(branch);
  const parts = from ? splitRemote(from) : null;
  if (!parts) {
    fail(tf("{branch} 未设置上游，远程无同名分支。", { branch: branch.name }));
    return;
  }
  await run(t("拉取"), "repo.branch.fast_forward", { name: branch.name, remote: parts[0], branch: parts[1] }, undefined, true);
}

// ---------- 分支 ----------

async function switchTo(label: string, method: string, params: object): Promise<boolean> {
  const end = await run(label, method, params);
  if (!end) return false;
  afterStashed(label, end);
  return end.ok;
}

/**
 * 要切到 `target`：现在在分离的 HEAD 上，而且有不在任何分支、远程分支、标签上的提交时先问（同电脑版 detached.rs）：
 * 新建分支留住它们，或者直接切换。可以切是真。
 */
async function leaveDetached(target: string): Promise<boolean> {
  const now = head.value;
  if (!now || now.branch || !now.head || opState()) return true;
  const orphans = await listAlone("HEAD");
  if (orphans.total === 0 && !orphans.error) return true;
  const picked = await confirmAlt({
    title: tf("切换到 {target}？", { target }),
    body: t("切换后，分离的 HEAD 上的新提交将不属于任何分支。"),
    impact: [aloneRow(t("不在分支上"), orphans), row("good", "archiveRestore", t("怎么找回"), t("这些提交在「找回提交」中保留 30 天。"))],
    alt: t("直接切换"),
    action: t("新建分支并切换…"),
  });
  if (picked !== true) return picked === "alt";
  const got = await form({
    title: t("新建分支以保留提交"),
    fields: [{ name: "name", placeholder: t("分支名称，例如 feature/login"), value: branch_name_from(orphans.commits[0]?.subject ?? "", orphans.commits[0]?.id ?? now.head), mono: true }],
    note: tf("从当前 HEAD 新建分支，再切换到 {target}。", { target }),
    action: t("新建并切换"),
    validate: (values) => branchNameError(String(values.name)),
  });
  if (!got) return false;
  return (await run(t("新建分支"), "repo.branch.create", { name: String(got.name), start: "HEAD" }))?.ok ?? false;
}

export async function checkoutBranch(name: string): Promise<void> {
  if (head.value?.branch === name) return;
  if (await offerTreeHolding(name)) return;
  if (!(await leaveDetached(name))) return;
  const stash = await withLocalChanges(tf("切换到 {name}", { name }), t("保留改动并切换"));
  if (stash === null) return;
  await switchTo(t("切换分支"), "repo.branch.checkout", { target: name, ...(stash ? { stash } : {}) });
}

/** 检出远程分支：有跟踪它的同名本地分支就切过去，没有就新建一个跟踪它的。 */
export async function checkoutRemote(remote: string): Promise<void> {
  const parts = splitRemote(remote);
  if (!parts) return;
  const [remoteName, local] = parts;
  const same = localBranches().find((branch) => branch.name === local);
  let name = local;
  if (same?.upstream === remote) return checkoutBranch(local);
  if (!(await leaveDetached(remote))) return;
  if (same) {
    const tracking = same.upstream ? tf("跟踪 {upstream}", { upstream: same.upstream }) : t("未设置上游");
    const got = await form({
      title: tf("本地分支 {local} 已存在", { local }),
      body: tf("{local} {tracking}，未跟踪 {remote}。请另填名称，或取消后在侧栏双击该分支。", { local, tracking, remote }),
      fields: [{ name: "name", placeholder: t("新本地分支名称"), value: `${local}-${remoteName}`, mono: true }],
      action: t("新建并切换"),
      validate: (values) => branchNameError(String(values.name)),
    });
    if (!got) return;
    name = String(got.name);
  }
  const stash = await withLocalChanges(tf("切换到 {local}", { local: name }), t("保留改动并切换"));
  if (stash === null) return;
  await switchTo(t("切换分支"), "repo.branch.checkout", { target: name, track: remote, ...(stash ? { stash } : {}) });
}

function branchNameError(name: string): string | null {
  if (name === "") return "";
  const bad = refNameError(name);
  if (bad) return bad;
  return localBranches().some((branch) => branch.name === name) ? tf("分支 {name} 已存在", { name }) : null;
}

/** 新建分支：`start` 是起点（提交、分支），不给是当前 HEAD；`subject` 写在起点后面。`options`：默认的名字、
 * 「创建后切换」默认勾不勾（找回提交时不勾，当前分支不动）。 */
export async function newBranch(start?: string, subject?: string, options: { name?: string; checkout?: boolean } = {}): Promise<void> {
  const got = await form({
    title: t("新建分支"),
    body: start
      ? tf("起点：{id} {subject}", { id: start.slice(0, 8), subject: subject ?? "" })
      : t("起点：当前 HEAD"),
    fields: [
      { name: "name", placeholder: t("分支名称，例如 feature/login"), value: options.name ?? "", mono: true },
      { name: "checkout", check: true, label: t("创建后切换"), value: options.checkout ?? true },
    ],
    action: t("创建"),
    validate: (values) => branchNameError(String(values.name)),
  });
  if (!got) return;
  const name = String(got.name);
  const params: Record<string, unknown> = { name, ...(start ? { start } : {}) };
  if (got.checkout === true) {
    // 从别的提交新建并切换：工作区要换内容，有改动时先问；从当前 HEAD 新建不用问，改动原样留着（同电脑版）
    if (start) {
      const stash = await withLocalChanges(tf("切换到 {branch}", { branch: name }), t("保留改动并切换"));
      if (stash === null) return;
      if (stash) params.stash = true;
    }
    params.checkout = true;
  }
  await switchTo(t("新建分支"), "repo.branch.create", params);
}

export async function renameBranch(from: string): Promise<void> {
  const got = await form({
    title: tf("重命名 {old}", { old: from }),
    body: t("仅重命名本地分支，远程分支不变。"),
    fields: [{ name: "to", placeholder: t("新分支名称"), value: from, mono: true }],
    action: t("重命名"),
    validate: (values) => (values.to === from ? "" : branchNameError(String(values.to))),
  });
  if (!got) return;
  await run(t("重命名"), "repo.branch.rename", { from, to: String(got.to) });
}

/** 删除本地分支。先只删已经合并的；git 不肯删时，再问一次要不要强制删。 */
export async function deleteBranch(branch: Branch): Promise<void> {
  const name = branch.name;
  const ok = await confirm({
    title: t("删除分支？"),
    body: tf("删除本地分支 {name}，远程同名分支不受影响。", { name }),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return;
  // 确认期间又提交了的不删
  const expect: Expect = { revs: [{ rev: `refs/heads/${name}`, id: branch.target }] };
  const what = writeCall("repo.branch.delete", { names: [name] }, expect);
  if (!what) return;
  const end = await write(t("删除分支"), what, { quiet: true });
  if (end.ok) rememberDeleted(name, branch.target);
  if (end.ok || end.cancelled) return;
  if (end.changed || end.broken || !end.detail) return report(end);
  // 不肯删一般是没合并。不认 git 的话（跟着系统语言变）：数出只在这条分支上的，由人决定
  const only = await listAlone(`refs/heads/${name}`);
  // 同名的远程分支：`origin/name` 这样的
  const same = remoteBranches().map((one) => one.name).filter((one) => splitRemote(one)?.[1] === name);
  const force = await confirm({
    title: tf("强制删除分支 {name}？", { name }),
    body: only.total > 0 ? t("此分支有未合并到其他分支的提交。") : tf("删除 {name} 失败：{text}", { name, text: end.detail.trim() }),
    impact: [
      aloneRow(t("只在此分支"), only),
      row("plain", "cloud", t("远程"), same.length === 0 ? t("无同名分支。") : tf("{names} · 不受影响", { names: same.join(t("、")) })),
      ...(only.total > 0 ? [row("good", "archiveRestore", t("怎么找回"), tf("可在侧栏「找回提交」中从 {id} 按原名恢复分支。", { id: branch.target.slice(0, 8) }))] : []),
    ],
    action: t("强制删除"),
    danger: true,
  });
  if (!force) return;
  const forced = await run(t("删除分支"), "repo.branch.delete", { names: [name], force: true }, expect);
  if (forced?.ok) rememberDeleted(name, branch.target);
}

/** 上游已删除的本地分支（不算当前分支）。 */
export function goneBranches(): Branch[] {
  const mine = current();
  if (!mine) return [];
  const out: Branch[] = [];
  const walk = (nodes: { branch?: Branch; children?: unknown[] }[]) => {
    for (const node of nodes) {
      if (node.branch?.gone && !node.branch.current) out.push(node.branch);
      if (node.children) walk(node.children as { branch?: Branch; children?: unknown[] }[]);
    }
  };
  walk((JSON.parse(mine.refs("")) as { branches: { branch?: Branch; children?: unknown[] }[] }).branches);
  return out;
}

/** 清理上游已删除的分支（同电脑版 sweep.rs）：先逐个看它的提交在不在某个远程分支里，在的默认勾上，不在的标出
 * 有几个提交会丢；勾选后一起删（`-D`：合并请求常压成一个提交，`-d` 认不出来）。 */
export async function sweepGone(): Promise<void> {
  const gone = goneBranches();
  if (gone.length === 0) {
    say({ text: t("没有上游已删除的分支。") });
    return;
  }
  await sweepDialog(gone, t("清理上游已删除的分支"), t("仅删除本地分支。未并入远程分支的提交难以恢复。"), t("清理分支"));
}

/** 删除左栏选中的几个本地分支（同电脑版 delete_branches）：和清理上游已删除的分支用同一个对话框。当前分支删不了，不列。 */
export async function deleteBranches(names: string[]): Promise<void> {
  const picked = localBranches().filter((one) => !one.current && names.includes(one.name));
  if (picked.length === 0) {
    fail(t("无法删除当前分支。"));
    return;
  }
  const note =
    picked.length === names.length
      ? t("仅删除本地分支。未并入远程分支的提交难以恢复。")
      : t("仅删除本地分支；当前分支已排除。未并入远程分支的提交难以恢复。");
  await sweepDialog(picked, t("删除分支"), note, t("删除分支"));
}

/** 逐个看分支的提交在不在某个远程分支里，在的默认勾上，不在的标出有几个提交会丢；勾选后一起删（`-D`）。 */
async function sweepDialog(branches: Branch[], title: string, note: string, action: string): Promise<void> {
  const live = connection();
  if (!live) return;
  const repo = repoPath.value;
  const upstream = head.value?.upstream;
  const rows = await Promise.all(
    branches.map(async (branch) => {
      const full = `refs/heads/${branch.name}`;
      const count = await live
        .call<{ total: number }>("repo.impact", { repo, range: [full], unpushed: true, limit: 1 })
        .then((got) => got.total, () => null);
      if (count === 0) {
        const found = await live
          .call<{ items: string[] }>("repo.branch.contains", { repo, commit: full, remote: true })
          .then((got) => first_remote_branch(got.items.join("\n"), upstream ?? undefined), () => "");
        return { branch, merged: true, detail: found ? tf("已并入 {remote}", { remote: found }) : t("已并入远程分支") };
      }
      return {
        branch,
        merged: false,
        detail: count === null ? t("无法确认是否已并入远程分支") : tf("{n} 个提交未并入远程分支", { n: count }),
      };
    }),
  );
  const got = await form({
    title,
    note,
    fields: rows.map((row, ix) => ({ name: `b${ix}`, check: true as const, label: row.branch.name, note: row.detail, warn: !row.merged, value: row.merged })),
    action,
    danger: true,
    validate: (values) => (rows.some((_, ix) => values[`b${ix}`] === true) ? null : ""),
  });
  if (!got) return;
  const picked = rows.filter((_, ix) => got[`b${ix}`] === true).map((row) => row.branch);
  // 确认期间又提交了的不删
  const expect: Expect = { revs: picked.map((branch) => ({ rev: `refs/heads/${branch.name}`, id: branch.target })) };
  const end = await run(t("删除分支"), "repo.branch.delete", { names: picked.map((branch) => branch.name), force: true }, expect);
  if (end?.ok) for (const branch of picked) rememberDeleted(branch.name, branch.target);
}

export async function deleteRemoteBranch(name: string): Promise<void> {
  const parts = splitRemote(name);
  if (!parts) return;
  const [remote, branch] = parts;
  const ok = await confirm({
    title: t("删除远程分支？"),
    body: tf("将删除 {remote} 的分支 {branch}，协作者将无法访问；本地分支不受影响。", { remote, branch }),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return;
  // 只删确认时看到的那个位置：远程上又有人推了新提交的不删（--force-with-lease）
  const seen = remoteBranches().find((one) => one.name === name)?.target;
  const lease = seen ? { lease: { name: `refs/heads/${branch}`, id: seen } } : {};
  await runPush(t("删除远程分支"), { to: [{ remote, refs: [`:refs/heads/${branch}`], ...lease }] });
}

export async function setUpstream(remote: string): Promise<void> {
  await run(t("设置上游"), "repo.branch.upstream", { upstream: remote });
}

// ---------- 远程（同电脑版 menus.rs 的「远程、子模块」） ----------

/** 添加远程：添加后自动获取，获取失败仍保留。 */
export async function addRemote(): Promise<void> {
  const names = (refs.value?.remotes ?? []).map((one) => one.name);
  const got = await form({
    title: t("添加远程"),
    body: t("添加后自动获取；获取失败仍保留远程。"),
    fields: [
      { name: "name", placeholder: t("名称，例如 upstream"), value: "" },
      { name: "url", placeholder: t("地址，例如 https://example.com/team/project.git"), value: "", mono: true },
    ],
    action: t("添加"),
    validate: (values) => {
      const name = String(values.name).trim();
      if (!name) return "";
      if (!String(values.url).trim()) return t("请填写地址");
      if (/[\s/]/.test(name)) return t("远程名称不能包含空格和斜杠");
      return names.includes(name) ? tf("远程 {text} 已存在", { text: name }) : null;
    },
  });
  if (!got) return;
  await run(t("添加远程"), "repo.remote.create", { name: String(got.name).trim(), url: String(got.url).trim(), fetch: true }, undefined, true);
}

/** 修改远程的地址：先读出现在的地址填进去。推送单独配了地址（pushurl）时写明，可勾选把它删掉。 */
export async function editRemoteUrl(remote: string): Promise<void> {
  const live = connection();
  if (!live) return;
  const read = (key: string) =>
    live.call<{ items: string[] }>("repo.config.get", { repo: repoPath.value, key: `remote.${remote}.${key}` }).then(
      (got) => got.items,
      () => [] as string[],
    );
  const [urls, pushes] = await Promise.all([read("url"), read("pushurl")]);
  const push = pushes.join(t("、"));
  const got = await form({
    title: tf("修改 {remote} 的地址", { remote }),
    body: push ? tf("单独的推送地址：{push}", { push }) : t("获取和推送均使用此地址。"),
    fields: [
      { name: "url", placeholder: t("新地址"), value: urls[0] ?? "", mono: true },
      ...(push ? [{ name: "clear", check: true as const, label: t("推送也改用此地址"), value: false }] : []),
    ],
    action: t("修改"),
    validate: (values) => (String(values.url).trim() === "" ? "" : String(values.url).startsWith("-") ? t("地址不能以 - 开头。") : null),
  });
  if (!got) return;
  await run(t("修改远程"), "repo.remote.update", { name: remote, url: String(got.url).trim(), clear_push: got.clear === true });
}

/** 删除远程的本地配置和跟踪分支，远程仓库不受影响。 */
export async function removeRemote(remote: string): Promise<void> {
  const ok = await confirm({
    title: t("删除远程？"),
    body: tf("删除 {remote} 的本地配置和跟踪分支，远程仓库不受影响。", { remote }),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return;
  await run(t("删除远程"), "repo.remote.delete", { name: remote });
}

// ---------- 合并、变基、挑拣、还原、重置 ----------

/** 把 `rev`（分支、远程分支）合进当前分支。 */
/** 合并 `name`（`full` 是完整引用名）：先在对象库里试合一遍，写上会不会冲突（git 2.38 起）；确认时它又动了就不合并。 */
export async function merge(name: string, full = name): Promise<void> {
  const cur = currentName();
  const core = current();
  // 短名会被认成同名的标签、本地分支时交给 git 完整引用名
  const rev = core ? core.merge_rev(name, full) : name;
  const pinned = refTarget(full);
  const live = connection();
  const conflicts = live
    ? await live.call<{ conflicts?: string[] }>("repo.merge.preview", { repo: repoPath.value, rev }).then((got) => got.conflicts ?? null, () => null)
    : null;
  const picked = await choose({
    title: tf("合并 {name} 到 {cur}", { name, cur }),
    ...(conflicts ? { body: merge_predict_text(conflicts) } : {}),
    options: [
      { label: t("默认"), detail: t("优先快进，否则生成合并提交。") },
      { label: t("始终生成合并提交（--no-ff）"), detail: t("在提交历史中保留合并记录。") },
      { label: t("仅快进（--ff-only）"), detail: t("无法快进则不合并。") },
      { label: t("压缩合并（--squash）"), detail: t("改动压缩后放入暂存区，不记录合并关系，需自行提交。") },
    ],
    selected: 0,
    checks: [{ label: t("合并后暂不提交（--no-commit）"), on: false }],
    action: t("合并"),
  });
  if (!picked) return;
  const mode = [undefined, "no_ff", "ff_only", "squash"][picked.index];
  const noCommit = picked.checks[0] === true;
  if (mode === "ff_only" && noCommit) {
    fail(t("「仅快进」不能和「合并后暂不提交」同时选择，未合并。"));
    return;
  }
  const params = { rev, ...(mode ? { mode } : {}), ...(noCommit ? { no_commit: true } : {}) };
  const point = undoPoint();
  const end = await run(t("合并"), "repo.merge", params, { head: true, idle: true, ...(pinned ? { revs: [{ rev: full, id: pinned }] } : {}) });
  if (!end?.ok) return;
  // 改动只是放进了暂存区，还要人写说明提交：说一声；停在提交前：横幅里写着，不另提示
  if (end.data?.result === "squashed") say({ text: tf("已压缩合并 {name}，请填写说明后提交。", { name }), info: true });
  else if (end.data?.result !== "stopped") notifyWritten(tf("已合并 {name}", { name }), point, end);
}

/** 一个分支拖到了当前分支上（左栏那一行、顶栏的分支名，同电脑版 drop_ref）：问合并还是变基，再照右键菜单里那两项做
 * （各自还会再确认）。分离 HEAD、有操作停在一半时不做。 */
export async function dropRef(name: string, full: string): Promise<void> {
  const now = head.value;
  if (!now?.branch || now.op || busy.value) return;
  const cur = currentName();
  const picked = await choose({
    title: tf("{name} → {cur}", { name, cur }),
    body: t("选择并入方式："),
    options: [
      { label: tf("合并 {name} 到 {cur}", { name, cur }), detail: t("保留双方历史；无法快进时生成合并提交。") },
      { label: tf("将 {cur} 变基到 {name}", { cur, name }), detail: t("在其之上重新生成当前分支的新提交，历史保持线性；已推送的须强制推送。") },
    ],
    selected: 0,
    action: t("继续"),
  });
  if (!picked) return;
  if (picked.index === 0) await merge(name, full);
  else await rebase(full, name, full);
}

/** 把当前分支变基到 `onto`；`shown` 是给人看的写法，`full` 是分支的完整引用名（确认时它又动了就不变基）。 */
export async function rebase(onto: string, shown = onto, full?: string): Promise<void> {
  const cur = currentName();
  const pinned = full ? refTarget(full) : undefined;
  // 列出要重新生成的（同电脑版 confirm_rebase_onto）
  const moved = await listCommits([`${pinned ?? onto}..HEAD`], false, true);
  const rows: ImpactRow[] = [row("plain", "commit", t("重新生成|影响"), countText(moved), moved)];
  if (moved.pushed > 0) rows.push(row("warn", "up", t("已推送"), tf("{pushed} 个提交 · 变基后须强制推送。", { pushed: moved.pushed })));
  if (moved.total > 0) rows.push(row("good", "archiveRestore", t("怎么找回"), t("侧栏「找回提交」保留变基前的位置。")));
  if (hasTrackedChanges()) rows.push(row("plain", "archive", t("本地修改"), t("自动贮藏和恢复未提交的改动（--autostash）。")));
  const ok = await confirm({
    title: tf("将 {cur} 变基到 {shown}？", { cur, shown }),
    body: tf("{cur} 独有的提交将在 {shown} 之后重新生成。", { cur, shown }),
    impact: rows,
    action: t("变基"),
  });
  if (!ok) return;
  const point = undoPoint();
  const end = await run(t("变基"), "repo.rebase", { onto }, { head: true, idle: true, ...(pinned && full ? { revs: [{ rev: full, id: pinned }] } : {}) });
  if (end) notifyWritten(tf("已变基到 {shown}", { shown }), point, end);
}

export async function cherryPick(ids: string[], merge = false): Promise<void> {
  const point = undoPoint();
  const end = await run(t("挑拣"), "repo.cherry_pick", { ids, ...(merge ? { mainline: true } : {}) }, { head: true, idle: true });
  if (end) notifyWritten(tf("已挑拣 {id}", { id: ids[0].slice(0, 8) }), point, end);
}

export async function revert(ids: string[], merge = false): Promise<void> {
  const point = undoPoint();
  const end = await run(t("还原"), "repo.revert", { ids, ...(merge ? { mainline: true } : {}) }, { head: true, idle: true });
  if (end) notifyWritten(tf("已还原 {id}", { id: ids[0].slice(0, 8) }), point, end);
}

/** 把当前分支重置到 `target`（同电脑版 reset_to）：列出离开这个分支的提交；--hard 先记下工作区、暂存区，确认框
 * 开着时又有了新改动就不做。 */
export async function reset(target: string, mode: "soft" | "mixed" | "hard"): Promise<void> {
  const cur = currentName();
  const live = connection();
  if (!live) return;
  const shown = target.length === 40 ? target.slice(0, 7) : target;
  const title = {
    soft: tf("将 {cur} 重置到 {target}（soft）？", { cur, target: shown }),
    mixed: tf("将 {cur} 重置到 {target}（mixed）？", { cur, target: shown }),
    hard: tf("将 {cur} 重置到 {target}？", { cur, target: shown }),
  }[mode];
  const body = {
    soft: t("移出分支的提交改动将保留在暂存区，工作区不变（--soft）。"),
    mixed: t("改动保留在工作区，暂存区清空（--mixed）。"),
    hard: t("将丢弃工作区和暂存区改动（--hard），保留未跟踪文件。"),
  }[mode];
  let expect: Expect = { head: true, idle: true };
  if (mode === "hard") {
    try {
      const { token } = await live.call<{ token: string }>("repo.fingerprint", { repo: repoPath.value, tracked: ["."] });
      expect = { ...expect, staged: true, content: { tracked: ["."], untracked: [], token } };
    } catch (err) {
      fail(tf("无法核对文件内容，未执行：{err}", { err: reason(err) }));
      return;
    }
  }
  const leaving = await listCommits([`${target}..HEAD`], false, true);
  const from = head.value?.head?.slice(0, 7) ?? "?";
  const rows: ImpactRow[] = [row("plain", "branch", t("分支"), tf("{cur}：{from} → {target}", { cur, from, target: shown }))];
  if (leaving.total > 0) {
    const text = countText(leaving) + (leaving.pushed > 0 ? t("（重置后须强制推送）") : "");
    rows.push(row("warn", "commit", t("离开此分支"), text, leaving));
  }
  if (mode === "hard") {
    const now = changes.value;
    const worktree = now?.unstaged.filter((one) => one.kind !== "untracked").length ?? 0;
    const staged = now?.staged_total ?? 0;
    rows.push(
      worktree + staged === 0
        ? row("plain", "circleMinus", t("丢弃的改动"), t("无"))
        : row("bad", "circleMinus", t("丢弃的改动"), tf("工作区 {worktree} 个文件 · 暂存区 {staged} 个文件。未提交的改动无法找回。", { worktree, staged })),
    );
  }
  if (leaving.total > 0) rows.push(findRow());
  const ok = await confirm({ title, body, impact: rows, action: t("重置"), danger: mode === "hard" });
  if (!ok) return;
  const point = undoPoint();
  const end = await run(t("重置"), "repo.reset", { target, mode }, expect);
  if (end) notifyWritten(tf("{cur} 已重置到 {id}", { cur, id: target.slice(0, 8) }), point, end);
}

/** 检出一个提交、标签（分离 HEAD）。 */
export async function checkoutCommit(rev: string): Promise<void> {
  const shown = rev.length === 40 ? rev.slice(0, 7) : rev;
  if (!(await leaveDetached(shown))) return;
  const stash = await withLocalChanges(tf("检出 {rev}", { rev: shown }), t("保留改动并切换"));
  if (stash === null) return;
  await switchTo(t("检出"), "repo.branch.checkout", { target: rev, detach: true, ...(stash ? { stash } : {}) });
}

// ---------- 标签 ----------

export async function newTag(target: string, subject: string): Promise<void> {
  const tags = refs.value?.tags ?? [];
  const remote = remoteNames().length > 0 ? defaultRemote() : null;
  const got = await form({
    title: t("新建标签"),
    body: tf("目标提交：{id} {subject}", { id: target.slice(0, 7), subject }),
    fields: [
      { name: "name", placeholder: t("标签名称，例如 v1.0.0"), value: "", mono: true },
      { name: "message", placeholder: t("说明（留空为轻量标签）"), value: "" },
      ...(remote ? [{ name: "push", check: true as const, label: t("创建后推送"), value: false }] : []),
    ],
    action: t("创建"),
    validate: (values) => {
      const name = String(values.name);
      if (name === "") return "";
      return refNameError(name) ?? (tags.some((tag) => tag.name === name) ? tf("标签 {text} 已存在", { text: name }) : null);
    },
  });
  if (!got) return;
  const params = {
    name: String(got.name),
    target,
    ...(got.message ? { message: String(got.message) } : {}),
    ...(got.push === true && remote ? { push: remote } : {}),
  };
  const what = writeCall("repo.tag.create", params);
  if (what) await write(t("新建标签"), what, { live: got.push === true, push: got.push === true });
}

export async function deleteTag(name: string): Promise<void> {
  const ok = await confirm({
    title: t("删除本地标签？"),
    body: tf("将删除本地标签 {name}，远程标签不受影响。", { name }),
    action: t("删除"),
    danger: true,
  });
  if (ok) await run(t("删除标签"), "repo.tag.delete", { names: [name] });
}

/** 推送左栏选中的几个分支（同电脑版 push_branches）：有上游的推到上游，没有的推到默认远程的同名分支并设为上游。
 * 先说清各推到哪里，确认了再推。 */
export async function pushBranches(names: string[]): Promise<void> {
  if (remoteNames().length === 0) {
    fail(t("未配置远程。"));
    return;
  }
  const plan = new Map<string, { known: string[]; fresh: string[] }>();
  const lines: string[] = [];
  for (const branch of localBranches().filter((one) => names.includes(one.name))) {
    const parts = branch.upstream && !branch.gone ? splitRemote(branch.upstream) : null;
    const [remote, onRemote] = parts ?? [defaultRemote(), branch.name];
    const entry = plan.get(remote) ?? { known: [], fresh: [] };
    plan.set(remote, entry);
    const spec = `refs/heads/${branch.name}:refs/heads/${onRemote}`;
    if (parts) {
      lines.push(`${branch.name} → ${remote}/${onRemote}`);
      entry.known.push(spec);
    } else {
      lines.push(tf("{name} → {remote}/{name}（新分支，设为上游）", { name: branch.name, remote }));
      entry.fresh.push(spec);
    }
  }
  if (lines.length === 0) return;
  const to: object[] = [];
  for (const [remote, { known, fresh }] of plan) {
    if (known.length) to.push({ remote, refs: known });
    if (fresh.length) to.push({ remote, refs: fresh, set_upstream: true });
  }
  const ok = await confirm({ title: tf("推送 {count} 个分支？", { count: lines.length }), body: lines.join("\n"), action: t("推送") });
  if (ok) await runPush(t("推送"), { to });
}

/** 把左栏选中的几个标签推送到默认远程。 */
export async function pushTagsNamed(names: string[]): Promise<void> {
  if (remoteNames().length === 0) {
    fail(t("未配置远程。"));
    return;
  }
  await runPush(t("推送"), { to: [{ remote: defaultRemote(), refs: names.map((name) => `refs/tags/${name}`) }] });
}

/** 删除左栏选中的几个本地标签。 */
export async function deleteTags(names: string[]): Promise<void> {
  const count = names.length;
  const ok = await confirm({
    title: tf("删除 {count} 个标签？", { count }),
    body: tf("本地标签（{count} 个）：{shown}。远程同名标签不受影响。", { count, shown: names.join(t("、")) }),
    action: t("删除"),
    danger: true,
  });
  if (ok) await run(t("删除标签"), "repo.tag.delete", { names, force: false });
}

/** 从远程（默认的那个）删除标签，本地的留着。 */
export async function deleteRemoteTag(name: string): Promise<void> {
  const remote = defaultRemote();
  const ok = await confirm({
    title: t("从远程删除标签？"),
    body: tf("将删除 {remote} 上的标签 {name}，本地标签保留。", { remote, name }),
    action: t("删除"),
    danger: true,
  });
  if (ok) await runPush(t("删除标签"), { to: [{ remote, refs: [`:refs/tags/${name}`] }] });
}

export async function pushTag(name: string): Promise<void> {
  await runPush(t("推送标签"), { to: [{ remote: defaultRemote(), refs: [`refs/tags/${name}`] }] });
}

// ---------- 贮藏 ----------

/** 贮藏的编号是按位置排的，别处新建、删掉一条就指向别的了：核对编号还是这一条。 */
function stashExpect(stash: StashRow): Expect {
  return { revs: [{ rev: stash.selector, id: stash.target }] };
}

/** 贮藏改动；`paths` 是只贮藏这几个文件。 */
export async function stashPush(paths?: string[]): Promise<void> {
  const now = changes.value;
  if (!now || now.unstaged_total + now.staged_total === 0) {
    fail(t("没有可贮藏的改动"));
    return;
  }
  const untracked = now.unstaged.some((row) => row.kind === "untracked");
  const only = now.staged_total === 0 && now.unstaged.every((row) => row.kind === "untracked");
  const got = await form({
    title: t("贮藏改动"),
    body: paths
      ? t("仅贮藏所选文件时，未跟踪文件一并贮藏，其余改动保留在工作区。")
      : t("可在侧栏「贮藏」中恢复改动。"),
    fields: [
      { name: "message", placeholder: t("说明（可选）"), value: "" },
      ...(untracked && !paths
        ? [{ name: "untracked", check: true as const, label: t("包含未跟踪的文件"), value: only }]
        : []),
    ],
    action: t("贮藏"),
    validate: (values) => (only && !paths && values.untracked !== true ? t("仅有未跟踪文件，请勾选「包含未跟踪的文件」") : null),
  });
  if (!got) return;
  const params = {
    ...(got.message ? { message: String(got.message) } : {}),
    ...(got.untracked === true || paths ? { include_untracked: true } : {}),
    ...(paths ? { paths } : {}),
  };
  const end = await run(t("贮藏"), "repo.stash.push", params);
  if (end?.ok && end.data?.saved === false) fail(t("没有可贮藏的改动"));
}

/** 主机上的 git 够不够 `--staged`（2.35 起，同 fr_core::stash::STAGED_GIT）。 */
export function stagedStashOk(): boolean {
  const found = /(\d+)\.(\d+)/.exec(handshake()?.git ?? "");
  return !!found && (Number(found[1]) > 2 || (Number(found[1]) === 2 && Number(found[2]) >= 35));
}

/** 按暂存状态贮藏（同电脑版 stash_mode_dialog）：只贮藏已暂存的，或全都贮藏但留着已暂存的。 */
export async function stashMode(mode: "staged" | "keep_index"): Promise<void> {
  const now = changes.value;
  if (!now || now.staged_total === 0) {
    fail(t("没有已暂存的改动"));
    return;
  }
  if (mode === "staged" && !stagedStashOk()) {
    fail(t("仅贮藏已暂存的改动需要 git 2.35"));
    return;
  }
  const untracked = mode === "keep_index" && now.unstaged.some((row) => row.kind === "untracked");
  const got = await form({
    title: mode === "staged" ? t("仅贮藏已暂存的改动") : t("贮藏并保留已暂存改动"),
    body: mode === "staged" ? t("未暂存的改动保留在工作区。") : t("贮藏全部改动；已暂存的改动仍保留在工作区和暂存区。"),
    fields: [
      { name: "message", placeholder: t("说明（可选）"), value: "" },
      ...(untracked ? [{ name: "untracked", check: true as const, label: t("包含未跟踪的文件"), value: false }] : []),
    ],
    action: t("贮藏"),
  });
  if (!got) return;
  const params = {
    mode,
    ...(got.message ? { message: String(got.message) } : {}),
    ...(got.untracked === true ? { include_untracked: true } : {}),
  };
  const end = await run(t("贮藏"), "repo.stash.push", params);
  if (end?.ok && end.data?.saved === false) fail(t("没有可贮藏的改动"));
}

export async function stashPop(stash: StashRow, ask = false): Promise<void> {
  if (ask) {
    const ok = await confirm({
      title: t("弹出贮藏？"),
      body: tf("将应用并删除贮藏「{message}」（{selector}）。", { message: stash.title, selector: stash.selector }),
      action: t("弹出"),
    });
    if (!ok) return;
  }
  await run(t("弹出贮藏"), "repo.stash.pop", { stash: stash.selector }, stashExpect(stash));
}

export async function stashApply(stash: StashRow): Promise<void> {
  await run(t("应用贮藏"), "repo.stash.apply", { stash: stash.selector }, stashExpect(stash));
}

export async function stashDrop(stash: StashRow): Promise<void> {
  const ok = await confirm({
    title: t("删除贮藏？"),
    body: tf("将删除 {selector}（{message}），无法撤销。", { selector: stash.selector, message: stash.title }),
    action: t("删除"),
    danger: true,
  });
  if (ok) await run(t("删除贮藏"), "repo.stash.drop", { stash: stash.selector }, stashExpect(stash));
}

export async function stashRename(stash: StashRow): Promise<void> {
  const got = await form({
    title: t("重命名贮藏"),
    fields: [{ name: "message", placeholder: t("说明"), value: stash.title }],
    action: t("重命名"),
    validate: (values) => (values.message === "" ? "" : null),
  });
  if (got) await run(t("重命名贮藏"), "repo.stash.rename", { stash: stash.selector, message: String(got.message) }, stashExpect(stash));
}

export async function stashBranch(stash: StashRow): Promise<void> {
  const got = await form({
    title: t("将贮藏转为分支"),
    body: t("从贮藏的基准提交新建分支并切换，恢复改动后删除贮藏。"),
    fields: [{ name: "branch", placeholder: t("分支名称，例如 feature/login"), value: "", mono: true }],
    action: t("创建"),
    validate: (values) => branchNameError(String(values.branch)),
  });
  if (got) await run(t("将贮藏转为分支"), "repo.stash.branch", { stash: stash.selector, branch: String(got.branch) }, stashExpect(stash));
}

// ---------- 停在一半的操作、冲突 ----------

/** 写的时候带的：哪种操作、变基停在哪个提交（kuaid 核对还是界面上看着的这一步）。 */
function opState(): { op: InProgress; at?: string; name: string } | null {
  const now = banner.value;
  if (!now) return null;
  return { op: now.op, ...(now.at ? { at: now.at } : {}), name: now.name };
}

/** 接着做停在一半的操作。合并是提交：`message` 是提交说明。 */
export async function opContinue(message?: string): Promise<boolean> {
  const state = opState();
  if (!state) return false;
  const { name, ...op } = state;
  // 做完能撤销：变基回到开始前的位置（这时 HEAD 是分离的，开始前的位置记在变基目录里），别的回到现在的
  // HEAD（合并、挑拣、还原停下时 HEAD 还没动）
  const point = op.op === "rebase" ? rebaseUndoPoint() : undoPoint();
  const end = await run(tf("继续{name}", { name }), "repo.op.continue", { ...op, ...(message ? { message } : {}) }, { head: true }, true);
  // 又按清单停下了（下一处停下修改、拆分）：横幅里写着，不算完成
  if (end && !end.paused) notifyWritten(tf("{name}已完成", { name }), point, end);
  return end?.ok ?? false;
}

export async function opSkip(): Promise<void> {
  const state = opState();
  if (!state) return;
  const { name, ...op } = state;
  const ok = await confirm({
    title: t("跳过此提交？"),
    body:
      op.op === "rebase"
        ? tf("将丢弃此提交的改动（含已解决的冲突），{name}继续处理后续提交。", { name })
        : t("将丢弃此提交的改动和冲突解决结果。"),
    action: t("跳过"),
    danger: true,
  });
  if (ok) await run(t("跳过"), "repo.op.skip", op, { head: true });
}

export async function opAbort(): Promise<void> {
  const state = opState();
  if (!state) return;
  const { name, ...op } = state;
  const ok = await confirm({
    title: tf("中止{name}？", { name }),
    body: tf("恢复到{name}之前的状态，已解决的冲突将丢失。", { name }),
    action: t("中止"),
    danger: true,
  });
  if (ok) await run(tf("中止{name}", { name }), "repo.op.abort", op, { head: true });
}

/** 解决冲突时两边各叫什么：变基时 ours 是变基的目标，theirs 才是自己分支上正在重放的那个提交。 */
export function sideLabels(): [string, string] {
  switch (head.value?.op) {
    case "rebase":
      return [t("变基目标的版本"), t("重放提交的版本")];
    case "cherry_pick":
      return [t("当前分支的版本"), t("挑拣提交的版本")];
    case "revert":
      return [t("当前分支的版本"), t("还原后的版本")];
    default:
      return [t("当前分支的版本"), t("传入的版本")];
  }
}

/** 有冲突的文件整个采用一边。 */
export async function conflictTake(path: string, side: "ours" | "theirs"): Promise<void> {
  const [ours, theirs] = sideLabels();
  const which = side === "ours" ? ours : theirs;
  const ok = await confirm({
    title: tf("整个文件采用{which}？", { which }),
    body: tf("将覆盖 {path} 并标记为已解决；另一方的改动和手动编辑将丢失。", { path }),
    action: t("覆盖并标记为已解决"),
    danger: true,
  });
  if (ok) await run(t("解决冲突"), "repo.conflict.take", { path, side });
}

export function busyRepo(): boolean {
  return current() === null;
}

// ---------- 钩子（同电脑版 fr-git/src/repo/hooks.rs） ----------

/** 提交时会跑的钩子 */
export const COMMIT_HOOKS = ["pre-commit", "commit-msg"];

/** `names` 里的钩子哪几个装着（存在、能执行，按 `core.hooksPath`）。读不到按没有算。 */
export async function hooksPresent(repo: string, names: string[]): Promise<string[]> {
  const present = await connection()
    ?.call<{ items: string[] }>("repo.hooks", { repo, names })
    .then((got) => got.items)
    .catch(() => [] as string[]);
  return names.filter((name) => present?.includes(name));
}

/** 提交自己出的错（不是钩子）：git 的这些报错不跟着语言变。 */
export function commitFailedWithoutHook(detail: string): boolean {
  const own = [
    "index.lock",
    "nothing to commit",
    "nothing added to commit",
    "no changes added to commit",
    "empty commit message",
    "gpg failed to sign",
    "failed to write commit object",
    "cannot lock ref",
    "Unable to create",
    "cannot do a partial commit",
    "unmerged files",
    "could not read",
  ];
  return own.some((needle) => detail.includes(needle));
}

/** 推送没成像不像钩子拦的：远程拒绝、fatal 的不是。 */
export function pushLooksLikeHook(detail: string): boolean {
  const rejected = detail.includes("[rejected]") || detail.includes("[remote rejected]");
  const fatal = detail.split("\n").some((line) => line.trimStart().startsWith("fatal:"));
  return !rejected && !fatal;
}
