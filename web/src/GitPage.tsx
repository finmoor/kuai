// Git 页的外壳：左栏（仓库、本地修改和所有提交、分支树、远程、标签、贮藏）、主区的顶栏（分支、获取、
// 拉取、推送、贮藏），下面是本地修改或提交历史。布局照桌面端。
import type { ComponentChildren } from "preact";
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { useKey } from "./keys";
import { ChangesPane, OpBanner } from "./GitChanges";
import { ActivityDialog } from "./ActivityDialog";
import { OutputPanel } from "./GitOutput";
import { NotesChip } from "./gitNotes";
import { activityOpen, lastPush, outputOpen, runningIn } from "./gitActivity";
import { branchWebItems, remoteBranchWebItems, webMenu } from "./gitWeb";
import { HistoryPane, scopeItems } from "./GitLog";
import { BlamePane } from "./GitBlame";
import { compareItems, ComparePane } from "./GitCompare";
import { RecoverPane } from "./RecoverPane";
import { CuratePane } from "./CuratePane";
import { NewTreeDialog, SubreposPane, WorktreesPane } from "./TreesPane";
import { lastRepo, NoRepo, rememberRepo, renameRepo } from "./RepoTabs";
import { customItems } from "./gitCustom";
import { entered, findSubrepos, hasTreesItem, leaveChild, newTreeAsk, openSubmodule, subrepos, treeHolding, updateSubmodules, worktrees } from "./gitTrees";
// 待推送的提交、拆分时把改动放回工作区：在 Git 页一直看着
import "./gitCurate";
import { MergePane } from "./MergePane";
import { applyFromClipboard, copyPatch, exportPatch, patchItems, pickPatchFile, type PatchSource } from "./gitPatch";
import { PatchDialog } from "./PatchDialog";
import { FixupDialog } from "./FixupDialog";
import { Icon } from "./icons";
import { DetailsButton, DetailsCard } from "./RepoDetails";
import { autoFetching, fetchBrief, useFetchClock } from "./gitFetch";
import { t, tf } from "./i18n";
import {
  busy,
  cancelBusy,
  gitUrl,
  head,
  nameOf,
  openRepo,
  pathOf,
  refs,
  changes,
  refsFilter,
  repoError,
  refreshRepo,
  repoPath,
  repos,
  selected,
  current,
  type Branch,
  type Node,
  type RefsView,
  type RemoteNode,
  type StashRow,
} from "./gitState";
import {
  addRemote,
  checkoutBranch,
  defaultRemote,
  deleteBranches,
  deleteTags,
  dropRef,
  pushBranches,
  pushTagsNamed,
  goneBranches,
  sweepGone,
  stagedStashOk,
  stashMode,
  upstreamRemote,
  editRemoteUrl,
  removeRemote,
  checkoutCommit,
  checkoutRemote,
  currentName,
  deleteBranch,
  deleteRemoteBranch,
  deleteRemoteTag,
  deleteTag,
  fastForward,
  fetch,
  forcePush,
  merge,
  newBranch,
  pull,
  pullAutostash,
  push,
  pushBranch,
  pushSetUpstream,
  pushTag,
  pushTags,
  rebase,
  renameBranch,
  setUpstream,
  stashApply,
  stashBranch,
  stashDrop,
  stashPop,
  stashPush,
  stashRename,
  togglePullAutostash,
} from "./gitActions";
import { generation, go, keyed, link, narrow, type Route } from "./state";
import { autofocus, Item, menu, Popup, type MenuEntry } from "./ui";

type GitRoute = Extract<Route, { page: "git" }>;

/** 这一页看的是哪个仓库（路径）。 */
function repoOf(at: GitRoute): string | null {
  return at.repo ? pathOf(at.repo) : lastRepo();
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

// ---------- 各种菜单 ----------

// ---------- 置顶的分支（同电脑版 sidebar.rs：按仓库记在这个浏览器里，按添加的先后列在「分支」最上面） ----------

const pinTick = signal(0);

function pinsKey(repo: string): string {
  return keyed(`kuai.git.pins:${repo}`);
}

export function pinnedBranches(repo: string): string[] {
  void pinTick.value;
  try {
    return JSON.parse(localStorage.getItem(pinsKey(repo)) ?? "[]") as string[];
  } catch {
    return [];
  }
}

/** 置顶、取消置顶；顺便清掉已经不存在的分支名。 */
function togglePin(repo: string, name: string, existing: string[]): void {
  const now = pinnedBranches(repo).filter((one) => existing.includes(one));
  const next = now.includes(name) ? now.filter((one) => one !== name) : [...now, name];
  localStorage.setItem(pinsKey(repo), JSON.stringify(next));
  pinTick.value += 1;
}

/** 所有本地分支的名字。 */
function localNames(nodes: Node[]): string[] {
  const out: string[] = [];
  const walk = (list: Node[]) => {
    for (const node of list) {
      if (node.branch) out.push(node.branch.name);
      if (node.children) walk(node.children);
    }
  };
  walk(nodes);
  return out;
}

/** 去掉置顶了的分支（空了的目录也去掉）。 */
function withoutPinned(nodes: Node[], pinned: Set<string>): Node[] {
  const out: Node[] = [];
  for (const node of nodes) {
    if (node.branch) {
      if (!pinned.has(node.branch.name)) out.push(node);
      continue;
    }
    const children = withoutPinned(node.children ?? [], pinned);
    if (children.length > 0) out.push({ ...node, children, count: localNames(children).length });
  }
  return out;
}

// ---------- 左栏多选（同电脑版 side_multi）：同类的本地分支、标签 Ctrl 加选、Shift 连选 ----------

const sideMulti = signal<{ kind: "branch" | "tag"; names: string[] } | null>(null);
/** Shift 连选从哪一个起 */
let sideAnchor: { kind: "branch" | "tag"; name: string } | null = null;

/** 左栏一行按下：带 Ctrl、Shift 时多选，回真表示这次是多选（不打开它）。`order` 是同类看得见的那些，按显示的顺序。 */
function pickSide(event: MouseEvent, kind: "branch" | "tag", name: string, order: () => string[]): boolean {
  const now = sideMulti.value?.kind === kind ? sideMulti.value.names : [];
  if (event.ctrlKey || event.metaKey) {
    const base = now.length ? now : sideAnchor?.kind === kind ? [sideAnchor.name] : [];
    const names = base.includes(name) ? base.filter((one) => one !== name) : [...base, name];
    sideMulti.value = names.length ? { kind, names } : null;
    sideAnchor = { kind, name };
    return true;
  }
  if (event.shiftKey && sideAnchor?.kind === kind) {
    const list = order();
    const [from, to] = [list.indexOf(sideAnchor.name), list.indexOf(name)];
    if (from >= 0 && to >= 0) {
      sideMulti.value = { kind, names: list.slice(Math.min(from, to), Math.max(from, to) + 1) };
      return true;
    }
  }
  sideMulti.value = null;
  sideAnchor = { kind, name };
  return false;
}

/** 选中的几个（两个以上、含右键的那一行）的菜单；不是多选时 null。 */
function multiMenu(kind: "branch" | "tag", name: string): MenuEntry[] | null {
  const now = sideMulti.value;
  if (!now || now.kind !== kind || now.names.length < 2 || !now.names.includes(name)) return null;
  const names = now.names;
  const count = names.length;
  const done = () => (sideMulti.value = null);
  return [
    ...(kind === "tag"
      ? [
          { text: tf("推送 {count} 个标签到 {remote}", { count, remote: defaultRemote() }), icon: "up", run: () => void pushTagsNamed(names) },
          { text: tf("删除 {count} 个本地标签…", { count }), icon: "trash", danger: true, run: () => void deleteTags(names).then(done) },
        ]
      : [
          { text: tf("推送 {count} 个分支…", { count }), icon: "up", run: () => void pushBranches(names) },
          { text: tf("删除 {count} 个分支…", { count }), icon: "trash", danger: true, run: () => void deleteBranches(names).then(done) },
        ]),
    { sep: true },
    { text: t("复制名称"), icon: "copy", run: () => void navigator.clipboard?.writeText(names.join("\n")) },
  ];
}

// ---------- 左栏选中的一行（同电脑版 sidebar.selected）：底部操作条、上下键跟着它 ----------

/** `b:` 本地分支、`rb:` 远程分支、`t:` 标签、`s:` 贮藏、`m:` 子模块、`f:` 目录、`r:` 远程；按仓库记 */
const sideSel = signal<{ repo: string; key: string } | null>(null);

function selectSide(repo: string, key: string): void {
  sideSel.value = { repo, key };
}

/** 行上标的属性：`data-side` 认行，`data-fold` 是能收展的目录，`data-enter` 回车等于双击。 */
function sideAttrs(key: string, chosen: string | null, extra?: { fold?: boolean; dbl?: boolean }) {
  return {
    "data-side": key,
    "data-fold": extra?.fold === undefined ? undefined : extra.fold ? "shut" : "open",
    "data-enter": extra?.dbl ? "dbl" : undefined,
    "aria-selected": key === chosen && !sideMulti.value ? true : undefined,
  };
}

/** 左栏的按键（同电脑版 sidebar_key）：↑↓ 换选中的行（跳过分组标题，目录只选中，别的等于单击），回车等于双击，←→ 收起、展开目录。 */
function sideKey(event: KeyboardEvent, repo: string): void {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const box = event.currentTarget as HTMLElement;
  const target = event.target as HTMLElement;
  if (target.closest("input, textarea")) return;
  const rows = [...box.querySelectorAll<HTMLElement>(".nr, .tr[data-side]")];
  const here = target.closest<HTMLElement>(".nr, .tr[data-side], .gh2");
  const at = here ? rows.indexOf(here) : rows.findIndex((row) => row.getAttribute("aria-selected"));
  const row = rows[at];
  switch (event.key) {
    case "ArrowDown":
    case "ArrowUp": {
      event.preventDefault();
      // 焦点在分组标题上：从它后面（前面）的第一行算起
      let next: HTMLElement | undefined;
      if (here?.classList.contains("gh2")) {
        const after = rows.filter((one) => here.compareDocumentPosition(one) & Node.DOCUMENT_POSITION_FOLLOWING);
        next = event.key === "ArrowDown" ? after[0] : rows[rows.length - after.length - 1];
      } else next = rows[at < 0 ? 0 : at + (event.key === "ArrowDown" ? 1 : -1)];
      if (!next) return;
      next.focus();
      next.scrollIntoView({ block: "nearest" });
      if (next.dataset.fold) selectSide(repo, next.dataset.side!);
      else next.click();
      return;
    }
    case "Enter":
      if (!row) return;
      event.preventDefault();
      if (row.dataset.enter === "dbl") row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
      else row.click();
      return;
    case "ArrowLeft":
    case "ArrowRight":
      if (row?.dataset.fold === (event.key === "ArrowLeft" ? "open" : "shut")) {
        event.preventDefault();
        row.click();
      }
      return;
  }
}

/** 本地分支按名字找（目录树里）。 */
function findBranch(nodes: Node[], name: string): Branch | undefined {
  for (const node of nodes) {
    if (node.branch?.name === name) return node.branch;
    const got = node.children && findBranch(node.children, name);
    if (got) return got;
  }
  return undefined;
}

/** 左栏底部：选中非当前的本地分支、贮藏时，写全名和常用的几个操作（同电脑版 render_side_actions）。 */
function SideActions(props: { chosen: string | null }) {
  const view = refs.value;
  const key = props.chosen;
  if (!view || !key || sideMulti.value) return null;
  const idle = !busy.value;
  let kind: string;
  let name: string;
  let buttons: ComponentChildren;
  if (key.startsWith("b:")) {
    const branch = findBranch(view.branches, key.slice(2));
    if (!branch || branch.current) return null;
    kind = t("分支");
    name = branch.name;
    buttons = (
      <>
        <button class="btn" disabled={!idle} title={t("git checkout（也可双击此行）")} onClick={() => void checkoutBranch(branch.name)}>
          {t("切换")}
        </button>
        <button class="btn" disabled={!idle} title={t("git branch -d")} onClick={() => void deleteBranch(branch)}>
          {t("删除…")}
        </button>
      </>
    );
  } else if (key.startsWith("s:")) {
    const stash = view.stashes.find((one) => one.selector === key.slice(2));
    if (!stash) return null;
    kind = t("贮藏");
    name = stash.title;
    buttons = (
      <>
        <button class="btn" disabled={!idle} title={t("git stash apply：恢复改动并保留贮藏")} onClick={() => void stashApply(stash)}>
          {t("应用")}
        </button>
        <button class="btn" disabled={!idle} title={t("git stash pop：恢复改动并删除此贮藏")} onClick={() => void stashPop(stash)}>
          {t("弹出")}
        </button>
        <button class="btn" disabled={!idle} title={t("git stash drop：不恢复改动")} onClick={() => void stashDrop(stash)}>
          {t("删除…")}
        </button>
      </>
    );
  } else return null;
  return (
    <div class="gacts">
      <div class="gact-h">
        <span class="k">{kind}</span>
        <span class="v">{name}</span>
      </div>
      <div class="gact-b">{buttons}</div>
    </div>
  );
}

/** 左栏里看得见的本地分支，按显示的顺序（Shift 连选用）。 */
function visibleBranches(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".gside [data-branch]")].map((el) => el.dataset.branch!);
}

// ---------- 拖分支到当前分支（同电脑版 drop_ref） ----------

/** 正在拖的分支（`dragover` 时读不到拖的数据，记在这里） */
let dragging: { name: string; full: string } | null = null;
/** 拖到了当前分支上：那一行和顶栏的分支名都标出来 */
const dropOver = signal(false);

function startDrag(event: DragEvent, name: string, full: string): void {
  dragging = { name, full };
  event.dataTransfer?.setData("text/plain", name);
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
}

function endDrag(): void {
  dragging = null;
  dropOver.value = false;
}

const dropTarget = {
  onDragOver: (event: DragEvent) => {
    if (!dragging || !head.value?.branch) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    dropOver.value = true;
  },
  onDragLeave: () => (dropOver.value = false),
  onDrop: (event: DragEvent) => {
    const got = dragging;
    endDrag();
    if (!got) return;
    event.preventDefault();
    void dropRef(got.name, got.full);
  },
};

export function branchMenu(branch: Branch): MenuEntry[] {
  const cur = currentName();
  const name = branch.name;
  const items: MenuEntry[] = [];
  if (!branch.current) {
    items.push({ text: tf("切换到 {name}", { name }), icon: "check", run: () => void checkoutBranch(name) });
    // 没在别的工作树里检出：可以另开一个工作树检出它
    if (hasTreesItem(repoPath.value) && !treeHolding(name)) {
      items.push({ text: t("在新工作树中检出…"), icon: "layers", run: () => (newTreeAsk.value = { branch: name }) });
    }
    items.push(
      { sep: true },
      { text: tf("合并 {name} 到 {cur}…", { name, cur }), icon: "merge", run: () => void merge(name, `refs/heads/${name}`) },
      { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(`refs/heads/${name}`, name, `refs/heads/${name}`) },
      { sep: true },
    );
    if (branch.upstream) {
      items.push({
        text: tf("拉取 {name}（仅快进，无需切换）", { name }),
        icon: "dl",
        run: () => void fastForward(branch),
      });
    }
  } else {
    items.push({ text: tf("拉取 {name}", { name }), icon: "dl", run: () => void pull() });
  }
  items.push({ text: tf("推送 {name}", { name }), icon: "ul", run: () => void pushBranch(branch) });
  if (branch.upstream) {
    items.push({ text: t("强制推送（--force-with-lease）…"), run: () => void forcePush(branch) });
  }
  const repo = repoPath.value;
  const pinned = pinnedBranches(repo).includes(name);
  const all = localNames(refs.value ? (JSON.parse(current()!.refs("")) as RefsView).branches : []);
  items.push(
    { sep: true },
    { text: pinned ? t("取消置顶") : t("置顶"), icon: "pin", run: () => togglePin(repo, name, all) },
    { text: t("重命名…"), icon: "pen", run: () => void renameBranch(name) },
  );
  if (!branch.current) {
    items.push({ text: t("删除…"), icon: "trash", danger: true, run: () => void deleteBranch(branch) });
  }
  items.push({ sep: true }, ...compareItems(repoPath.value, { rev: name, kind: "branch" }, !!branch.current));
  items.push({ sep: true }, ...scopeItems(repoPath.value, `refs/heads/${name}`, name, !branch.current));
  items.push(...branchWebItems(name));
  items.push({ sep: true }, { text: t("复制分支名"), icon: "copy", run: () => copy(name) }, ...customItems("branch", { branch: name }));
  return items;
}

export function remoteBranchMenu(branch: Branch): MenuEntry[] {
  const cur = currentName();
  const name = branch.name;
  const attached = !!head.value?.branch;
  return [
    { text: t("检出为本地分支"), icon: "check", run: () => void checkoutRemote(name) },
    ...(attached ? [{ text: tf("设为 {cur} 的上游", { cur }), run: () => void setUpstream(name) } as MenuEntry] : []),
    { sep: true },
    { text: tf("合并 {name} 到 {cur}…", { name, cur }), icon: "merge", run: () => void merge(name, `refs/remotes/${name}`) },
    { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(`refs/remotes/${name}`, name, `refs/remotes/${name}`) },
    { sep: true },
    { text: t("删除远程分支…"), icon: "trash", danger: true, run: () => void deleteRemoteBranch(name) },
    { sep: true },
    ...compareItems(repoPath.value, { rev: name, kind: "remote" }),
    { sep: true },
    ...scopeItems(repoPath.value, `refs/remotes/${name}`, name, true),
    ...remoteBranchWebItems(name),
    { sep: true },
    { text: t("复制分支名"), icon: "copy", run: () => copy(name) },
    ...customItems("branch", { branch: name }),
  ];
}

function remoteMenu(remote: RemoteNode): MenuEntry[] {
  return [
    { text: tf("从 {remote} 获取", { remote: remote.name }), icon: "dn", run: () => fetch({ remote: remote.name }) },
    { sep: true },
    { text: tf("修改 {remote} 的地址…", { remote: remote.name }), icon: "pen", run: () => void editRemoteUrl(remote.name) },
    { text: tf("删除远程 {remote}…", { remote: remote.name }), icon: "trash", danger: true, run: () => void removeRemote(remote.name) },
    { sep: true },
    { text: t("复制远程名称"), icon: "copy", run: () => copy(remote.name) },
    ...(remote.url ? [{ text: t("复制远程地址"), run: () => copy(remote.url!) } as MenuEntry] : []),
    { sep: true },
    { text: t("添加远程…"), icon: "plus", run: () => void addRemote() },
  ];
}

export function tagMenu(tag: { name: string; target: string }): MenuEntry[] {
  const remotes = refs.value?.remotes ?? [];
  const remote = remotes.find((one) => one.name === "origin")?.name ?? remotes[0]?.name;
  return [
    { text: t("检出此标签（分离 HEAD）"), icon: "check", run: () => void checkoutCommit(tag.name) },
    { sep: true },
    ...(remote ? [{ text: tf("推送到 {remote}", { remote }), icon: "ul", run: () => void pushTag(tag.name) } as MenuEntry] : []),
    { text: t("删除本地标签…"), icon: "trash", danger: true, run: () => void deleteTag(tag.name) },
    ...(remote
      ? [{ text: tf("从 {remote} 删除…", { remote }), icon: "trash", danger: true, run: () => void deleteRemoteTag(tag.name) } as MenuEntry]
      : []),
    { sep: true },
    ...compareItems(repoPath.value, { rev: tag.name, kind: "tag" }),
    { sep: true },
    ...scopeItems(repoPath.value, `refs/tags/${tag.name}`, tag.name, true),
    { sep: true },
    { text: t("复制标签名"), icon: "copy", run: () => copy(tag.name) },
  ];
}

function stashMenu(stash: StashRow): MenuEntry[] {
  return [
    { text: t("应用（保留贮藏）"), icon: "dl", run: () => void stashApply(stash) },
    { text: t("弹出（应用并删除）"), run: () => void stashPop(stash) },
    { sep: true },
    { text: t("重命名…"), icon: "pen", run: () => void stashRename(stash) },
    { text: t("转为分支…"), icon: "branch", run: () => void stashBranch(stash) },
    { sep: true },
    ...patchItems({ kind: "stash", id: stash.target }),
    { sep: true },
    { text: t("删除…"), icon: "trash", danger: true, run: () => void stashDrop(stash) },
  ];
}

// ---------- 左栏 ----------

const FOLD = "kuai.git.fold";

function folded(): Set<string> {
  try {
    return new Set(JSON.parse(localStorage.getItem(FOLD) ?? '["tags"]') as string[]);
  } catch {
    return new Set(["tags"]);
  }
}

/** 收起、展开的记在浏览器里（各节、各目录）。 */
function useFold(): [(key: string) => boolean, (key: string) => void] {
  const [shut, setShut] = useState(folded);
  return [
    (key) => shut.has(key),
    (key) => {
      const next = new Set(shut);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      localStorage.setItem(FOLD, JSON.stringify([...next]));
      setShut(next);
    },
  ];
}

function Tracking(props: { ahead?: number; behind?: number; gone?: boolean }) {
  if (props.gone) return <span class="ab gone" title={t("上游分支已删除")}>×</span>;
  if (!props.ahead && !props.behind) return null;
  return (
    <span class="ab">
      {props.ahead ? `↑${props.ahead}` : ""}
      {props.behind ? `↓${props.behind}` : ""}
    </span>
  );
}

/** 分支已经在别的工作树里检出了：行尾一个标记，提示里写是哪个。 */
function HeldMark(props: { branch: string }) {
  const tree = treeHolding(props.branch);
  if (!tree) return null;
  const tip = tree.main ? t("已在主工作树中检出") : tf("已在工作树 {name} 中检出", { name: tree.name });
  return (
    <span class="held" title={tip}>
      <Icon name="layers" />
    </span>
  );
}

/** 「分支」一组：置顶的在最上面（完整名字，不进目录树），隔一条线，其余的照树列（同电脑版）。 */
function PinnedBranches(props: {
  view: RefsView;
  repo: string;
  shut: (key: string) => boolean;
  toggle: (key: string) => void;
  filtering: boolean;
  chosen: string | null;
}) {
  const { view, repo } = props;
  const names = localNames(view.branches);
  const pinned = pinnedBranches(repo).filter((one) => names.includes(one));
  const tree = {
    nodes: view.branches,
    depth: 0,
    scope: "b",
    remote: false,
    repo,
    shut: props.shut,
    toggle: props.toggle,
    filtering: props.filtering,
    chosen: props.chosen,
  };
  if (pinned.length === 0) return <Tree {...tree} />;
  const branches = new Map<string, Branch>();
  const walk = (list: Node[]) => {
    for (const node of list) {
      if (node.branch) branches.set(node.branch.name, node.branch);
      if (node.children) walk(node.children);
    }
  };
  walk(view.branches);
  const top: Node[] = pinned.map((name) => ({ name, full: name, branch: branches.get(name) }));
  const rest = withoutPinned(view.branches, new Set(pinned));
  return (
    <>
      <Tree {...tree} nodes={top} />
      {rest.length > 0 && <div class="tsep" />}
      <Tree {...tree} nodes={rest} />
    </>
  );
}

function Tree(props: {
  nodes: Node[];
  depth: number;
  scope: string;
  remote: boolean;
  repo: string;
  shut: (key: string) => boolean;
  toggle: (key: string) => void;
  filtering: boolean;
  chosen: string | null;
}) {
  const { nodes, depth, scope, remote, shut, toggle, chosen } = props;
  return (
    <>
      {nodes.map((node) => {
        const branch = node.branch;
        if (!branch) {
          const key = `${scope}:${node.full}`;
          // 远程下面的目录默认收着（往往很多）；过滤时都展开
          const closed = !props.filtering && (remote ? !shut(`open:${key}`) : shut(key));
          return (
            <div key={key}>
              <button
                class="tr"
                {...sideAttrs(`f:${key}`, chosen, { fold: closed })}
                style={{ paddingLeft: `${10 + depth * 16}px` }}
                onClick={() => {
                  selectSide(props.repo, `f:${key}`);
                  toggle(remote ? `open:${key}` : key);
                }}
              >
                <Icon name={closed ? "right" : "down"} class="cv" />
                <span class="nm">{node.name}</span>
                {closed && <span class="n">{node.count}</span>}
              </button>
              {!closed && <Tree {...props} nodes={node.children ?? []} depth={depth + 1} />}
            </div>
          );
        }
        const items = () => (remote ? remoteBranchMenu(branch) : branchMenu(branch));
        const full = `${remote ? "refs/remotes/" : "refs/heads/"}${branch.name}`;
        const picked = !remote && sideMulti.value?.kind === "branch" && sideMulti.value.names.includes(branch.name);
        const side = `${remote ? "rb" : "b"}:${branch.name}`;
        return (
          <button
            key={branch.name}
            class={`tr ${branch.current ? "now" : ""} ${branch.current && dropOver.value ? "gdrop" : ""} ${picked ? "multi" : ""}`}
            data-branch={remote ? undefined : branch.name}
            {...sideAttrs(side, chosen, { dbl: true })}
            draggable={!branch.current}
            onDragStart={(event) => startDrag(event, branch.name, full)}
            onDragEnd={endDrag}
            {...(branch.current ? dropTarget : {})}
            style={{ paddingLeft: `${10 + depth * 16}px` }}
            title={branch.upstream ? `${branch.name} → ${branch.upstream}` : branch.name}
            onClick={(event) => {
              if (!remote && pickSide(event, "branch", branch.name, visibleBranches)) return;
              if (remote) sideMulti.value = null;
              selectSide(props.repo, side);
              go(gitUrl(props.repo, `/commit/${branch.target}`));
            }}
            onDblClick={() => void (remote ? checkoutRemote(branch.name) : checkoutBranch(branch.name))}
            onContextMenu={(event) => {
              const multi = !remote && multiMenu("branch", branch.name);
              if (!multi) selectSide(props.repo, side);
              menu(event, multi || items());
            }}
          >
            <Icon name={branch.current ? "check" : "branch"} class={branch.current ? "c-cur" : remote ? "c-rm" : "c-br"} />
            <span class="nm">{node.name}</span>
            {!remote && <HeldMark branch={branch.name} />}
            <Tracking ahead={branch.ahead} behind={branch.behind} gone={branch.gone} />
            <span
              class="dots"
              role="button"
              title={t("更多")}
              onClick={(event) => {
                event.stopPropagation();
                menu(event.currentTarget as HTMLElement, items());
              }}
            >
              <Icon name="more" />
            </span>
          </button>
        );
      })}
    </>
  );
}

function Section(props: {
  id: string;
  title: string;
  count: number;
  shut: (key: string) => boolean;
  toggle: (key: string) => void;
  children: ComponentChildren;
  /** 标题的右键菜单 */
  menu?: () => MenuEntry[];
  /** 标题行尾的小按钮 */
  extra?: ComponentChildren;
}) {
  const closed = props.shut(props.id);
  const items = props.menu;
  return (
    <>
      <button class="gh2" onClick={() => props.toggle(props.id)} onContextMenu={items ? (event) => menu(event, items()) : undefined}>
        <Icon name={closed ? "right" : "down"} />
        {props.title}
        {props.extra}
        <span class="n">{props.count || ""}</span>
      </button>
      {!closed && props.children}
    </>
  );
}

export function GitSide(props: { at: GitRoute }) {
  const { at } = props;
  const path = repoOf(at);
  const [shut, toggle] = useFold();
  const round = generation.value;
  // 子仓库：打开时找一遍
  useEffect(() => {
    if (path && subrepos.value[path] === undefined) void findSubrepos(path);
  }, [path, round]);
  const from = path ? entered.value[path] : undefined;
  // 从总览进来的：Alt+← 回到那张总览
  useEffect(() => {
    if (!from) return;
    const key = (event: KeyboardEvent) => {
      if (event.altKey && event.key === "ArrowLeft" && path) {
        event.preventDefault();
        leaveChild(path);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [path, !!from]);
  // 离开提交历史（本地修改、比较等）就不再选中左栏的行
  useEffect(() => {
    if (at.view !== "log") sideSel.value = null;
  }, [at.view]);
  const view = refs.value;
  const now = head.value;
  const filtering = refsFilter.value.trim() !== "";
  const chosen = path && at.view === "log" && sideSel.value?.repo === path ? sideSel.value.key : null;
  // 底部操作条出来后列表变矮：选中的行别被它挡住
  useEffect(() => {
    if (chosen) document.querySelector(".gside [aria-selected]")?.scrollIntoView({ block: "nearest" });
  }, [chosen]);
  const subs = path && !from ? (subrepos.value[path]?.repos.length ?? 0) : 0;
  // 同电脑版：有工作树记录就有这一项，数字只数目录还在的（0 不写）
  const treesItem = !!(path && view && hasTreesItem(path));
  const trees = treesItem ? worktrees().filter((tree) => tree.prunable === undefined).length : 0;
  return (
    <div class="side gside">
      <div class="sbody" onKeyDown={path ? (event) => sideKey(event, path) : undefined}>
        {from && path && (
          <button
            class="gback"
            title={from.kind === "worktree" ? tf("返回 {name} 的工作树总览（Alt+←）", { name: nameOf(from.root) }) : tf("返回 {name} 的子仓库总览（Alt+←）", { name: nameOf(from.root) })}
            onClick={() => leaveChild(path)}
          >
            <Icon name="left" />
            {tf("返回 {name}", { name: nameOf(from.root) })}
          </button>
        )}
        {path && (
          <>
            <button class={`nr ${at.repo && at.view === "changes" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/changes"))}>
              <Icon name="fileDiff" />
              {t("本地修改")}
              <span class="n">{now?.ready && path === repoPath.value ? now.changes || "" : ""}</span>
            </button>
            <button
              class={`nr ${at.repo && !chosen && (at.view === "log" || at.view === "file" || at.view === "blame" || at.view === "curate") ? "on" : ""}`}
              onClick={() => {
                sideSel.value = null;
                go(gitUrl(path, "/log"));
              }}
            >
              <Icon name="commit" />
              {t("所有提交")}
            </button>
            <button class={`nr ${at.repo && at.view === "compare" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/compare"))}>
              <Icon name="compare" />
              {t("比较")}
            </button>
            {subs > 0 && (
              <button class={`nr ${at.repo && at.view === "subrepos" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/subrepos"))}>
                <Icon name="folderTree" />
                {t("子仓库")}
                <span class="n">{subs}</span>
              </button>
            )}
            {treesItem && (
              <button class={`nr ${at.repo && at.view === "worktrees" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/worktrees"))}>
                <Icon name="layers" />
                {t("工作树")}
                <span class="n">{trees || ""}</span>
              </button>
            )}
            <button class={`nr ${at.repo && at.view === "recover" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/recover"))}>
              <Icon name="archiveRestore" />
              {t("找回提交")}
            </button>
          </>
        )}
        {path && view && path === repoPath.value && (
          <>
            <label class="gfilter">
              <Icon name="search" />
              <input
                type="text"
                placeholder={t("过滤分支、标签…")}
                value={refsFilter.value}
                spellcheck={false}
                onInput={(event) => (refsFilter.value = event.currentTarget.value)}
              />
            </label>
            <Section
              id="branches"
              title={t("分支|分组")}
              count={view.branch_total}
              shut={shut}
              toggle={toggle}
              menu={() => [{ text: t("清理上游已删除的分支…"), icon: "trash", disabled: goneBranches().length === 0, run: () => void sweepGone() }]}
              extra={
                // 同电脑版：上游没了的本地分支有几个，点了清理
                goneBranches().length > 0 && (
                  <span
                    class="sweep"
                    role="button"
                    title={tf("清理 {n} 个上游已删除的分支…", { n: goneBranches().length })}
                    onClick={(event) => {
                      event.stopPropagation();
                      void sweepGone();
                    }}
                  >
                    {tf("清理 {n}", { n: goneBranches().length })}
                  </span>
                )
              }
            >
              <PinnedBranches view={view} repo={path} shut={shut} toggle={toggle} filtering={filtering} chosen={chosen} />
            </Section>
            {/* 没有远程也列这一组：右键可以添加（同电脑版） */}
            {(view.remotes.length > 0 || !filtering) && (
              <Section
                id="remotes"
                title={t("远程|分组")}
                count={view.remotes.length}
                shut={shut}
                toggle={toggle}
                menu={() => [{ text: t("添加远程…"), icon: "plus", run: () => void addRemote() }]}
              >
                {view.remotes.map((remote) => {
                  const key = `r:${remote.name}`;
                  const closed = !filtering && shut(key);
                  return (
                    <div key={remote.name}>
                      <button
                        class="tr"
                        title={remote.url}
                        {...sideAttrs(key, chosen, { fold: closed })}
                        onClick={() => {
                          selectSide(path, key);
                          toggle(key);
                        }}
                        onContextMenu={(event) => {
                          selectSide(path, key);
                          menu(event, remoteMenu(remote));
                        }}
                      >
                        <Icon name={closed ? "right" : "down"} class="cv" />
                        <Icon name="cloud" class="c-rm" />
                        <span class="nm">{remote.name}</span>
                      </button>
                      {!closed && (
                        <Tree nodes={remote.children} depth={1} scope={key} remote repo={path} shut={shut} toggle={toggle} filtering={filtering} chosen={chosen} />
                      )}
                    </div>
                  );
                })}
              </Section>
            )}
            {view.tag_total > 0 && (
              <Section id="tags" title={t("标签|分组")} count={view.tag_total} shut={(key) => !filtering && shut(key)} toggle={toggle}>
                {view.tags.map((tag) => (
                  <button
                    key={tag.name}
                    class={`tr ${sideMulti.value?.kind === "tag" && sideMulti.value.names.includes(tag.name) ? "multi" : ""}`}
                    {...sideAttrs(`t:${tag.name}`, chosen)}
                    onClick={(event) => {
                      if (pickSide(event, "tag", tag.name, () => view.tags.map((one) => one.name))) return;
                      selectSide(path, `t:${tag.name}`);
                      go(gitUrl(path, `/commit/${tag.target}`));
                    }}
                    onContextMenu={(event) => {
                      const multi = multiMenu("tag", tag.name);
                      if (!multi) selectSide(path, `t:${tag.name}`);
                      menu(event, multi || tagMenu(tag));
                    }}
                  >
                    <Icon name="tag" class="c-tag" />
                    <span class="nm">{tag.name}</span>
                  </button>
                ))}
              </Section>
            )}
            {view.stashes.length > 0 && (
              <Section id="stashes" title={t("贮藏|分组")} count={view.stashes.length} shut={shut} toggle={toggle}>
                {view.stashes.map((stash) => (
                  <button
                    key={stash.selector}
                    class="tr"
                    title={stash.message}
                    {...sideAttrs(`s:${stash.selector}`, chosen)}
                    onClick={() => {
                      // 同电脑版：在提交详情的位置看贮藏里的改动
                      sideMulti.value = null;
                      selectSide(path, `s:${stash.selector}`);
                      go(gitUrl(path, `/commit/${stash.target}`));
                    }}
                    onContextMenu={(event) => {
                      selectSide(path, `s:${stash.selector}`);
                      menu(event, stashMenu(stash));
                    }}
                  >
                    <Icon name="box" class="c-st" />
                    <span class="nm">{stash.title}</span>
                    <span
                      class="dots"
                      role="button"
                      title={t("更多")}
                      onClick={(event) => {
                        event.stopPropagation();
                        menu(event.currentTarget as HTMLElement, stashMenu(stash));
                      }}
                    >
                      <Icon name="more" />
                    </span>
                  </button>
                ))}
              </Section>
            )}
            {view.submodules.length > 0 && (
              <Section
                id="submodules"
                title={t("子模块|分组")}
                count={view.submodules.length}
                shut={shut}
                toggle={toggle}
                menu={() => [{ text: t("更新全部子模块"), icon: "refresh", run: () => void updateSubmodules() }]}
              >
                {view.submodules.map((sub) => {
                  const items = (): MenuEntry[] => [
                    { text: t("打开"), icon: "branch", run: () => void openSubmodule(path, sub) },
                    { text: t("更新此子模块"), icon: "refresh", run: () => void updateSubmodules(sub) },
                    { sep: true },
                    { text: t("复制路径"), icon: "copy", run: () => copy(sub) },
                  ];
                  return (
                    <button
                      key={sub}
                      class="tr"
                      title={sub}
                      {...sideAttrs(`m:${sub}`, chosen, { dbl: true })}
                      onClick={() => {
                        sideMulti.value = null;
                        selectSide(path, `m:${sub}`);
                      }}
                      onDblClick={() => void openSubmodule(path, sub)}
                      onContextMenu={(event) => {
                        selectSide(path, `m:${sub}`);
                        menu(event, items());
                      }}
                    >
                      <Icon name="cube" />
                      <span class="nm">{sub}</span>
                      <span
                        class="dots"
                        role="button"
                        title={t("更多")}
                        onClick={(event) => {
                          event.stopPropagation();
                          menu(event.currentTarget as HTMLElement, items());
                        }}
                      >
                        <Icon name="more" />
                      </span>
                    </button>
                  );
                })}
              </Section>
            )}
          </>
        )}
      </div>
      {path && path === repoPath.value && <SideActions chosen={chosen} />}
    </div>
  );
}

// ---------- 顶栏 ----------

/** 带下拉的按钮：左边直接做，右边的小箭头弹出几种做法。 */
function Split(props: {
  icon: string;
  text: string;
  count?: string;
  disabled?: boolean;
  /** 悬停提示（上次获取） */
  tip?: string;
  /** 图标上的点：过期、从未获取是黄的，失败是红的 */
  dot?: "stale" | "failed";
  /** 在后台做着（自动获取） */
  spin?: boolean;
  onClick: () => void;
  children: (close: () => void) => ComponentChildren;
}) {
  return (
    <span class="tb2">
      <button disabled={props.disabled} title={props.tip} onClick={props.onClick}>
        <span class="tbi">
          {props.spin ? <i class="spin" /> : <Icon name={props.icon} />}
          {props.dot && <i class={`tdot ${props.dot}`} />}
        </span>
        <span class="lb">{props.text}</span>
        {props.count && <span class="n">{props.count}</span>}
      </button>
      <Popup
        button={(open, toggle) => (
          <button class={`cv ${open ? "on" : ""}`} disabled={props.disabled} title={props.text} onClick={toggle}>
            <Icon name="down" />
          </button>
        )}
      >
        {props.children}
      </Popup>
    </span>
  );
}

function BranchPicker() {
  const now = head.value;
  const [filter, setFilter] = useState("");
  const list: Branch[] = [];
  const walk = (nodes: Node[]) => {
    for (const node of nodes) {
      if (node.branch) list.push(node.branch);
      if (node.children) walk(node.children);
    }
  };
  walk(refs.value?.branches ?? []);
  const needle = filter.trim().toLowerCase();
  const shown = list.filter((branch) => branch.name.toLowerCase().includes(needle));
  return (
    <Popup
      align="left"
      class="branches"
      button={(open, toggle) => (
        <button
          class={`brb ${open ? "on" : ""} ${dropOver.value ? "gdrop" : ""}`}
          title={now?.upstream ? `${now.label} → ${now.upstream}` : now?.label}
          onClick={toggle}
          {...dropTarget}
        >
          <Icon name="branch" />
          <span class="nm">{now?.ready ? now.label || t("暂无提交") : ""}</span>
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {(close) => (
        <>
          <input
            class="field srch"
            type="text"
            placeholder={t("过滤分支…")}
            value={filter}
            spellcheck={false}
            ref={autofocus}
            onInput={(event) => setFilter(event.currentTarget.value)}
          />
          <div class="mlist">
            {shown.map((branch) => (
              <Item
                key={branch.name}
                icon="branch"
                text={branch.name}
                on={branch.current}
                onClick={() => {
                  close();
                  void checkoutBranch(branch.name);
                }}
              />
            ))}
          </div>
          <div class="psep" />
          <Item
            icon="plus"
            text={t("新建分支…")}
            onClick={() => {
              close();
              void newBranch();
            }}
          />
        </>
      )}
    </Popup>
  );
}

function GitHead(props: { path: string; back: string; changes: boolean }) {
  const now = head.value;
  const doing = busy.value;
  const stashes = refs.value?.stashes ?? [];
  const off = !now?.ready || !!doing;
  // 工具栏的键（同电脑版，默认同 Fork）：Ctrl+1、Ctrl+2、Ctrl+0 换页，获取、拉取、推送、贮藏、新建分支
  useKey("page.changes", () => go(gitUrl(props.path, "/changes")));
  useKey("page.history", () => go(gitUrl(props.path, "/log")));
  useKey("page.head", () => (now?.head ? go(gitUrl(props.path, `/commit/${now.head}`)) : false));
  useKey("git.fetch", () => (off ? false : fetch()));
  useKey("git.pull", () => (off ? false : void pull()));
  useKey("git.push", () => (off ? false : void push()));
  useKey("git.stash", () => (off ? false : void stashPush()));
  useKey("git.branch", () => (off ? false : void newBranch()));
  const ahead = now?.ahead ? `↑${now.ahead}` : "";
  const behind = now?.behind ? `↓${now.behind}` : "";
  useFetchClock();
  const brief = fetchBrief(props.path);
  // 子仓库、工作树不在仓库列表里：不能改显示名
  const sub = !repos.value.some((one) => one.path === props.path);
  // F5：重读仓库（同电脑版「刷新」）
  useKey("refresh", () => refreshRepo());
  return (
    <div class="hd ghd">
      {/* 窄屏一次一栏，一次退一层：看着文件的改动时先回到文件列表 */}
      <button
        class="ib back"
        title={t("返回")}
        onClick={() => {
          if (props.changes && selected.value) selected.value = null;
          else go(props.back);
        }}
      >
        <Icon name="left" />
      </button>
      <BranchPicker />
      <span class="sp" />
      {doing && (
        <span
          class="busy"
          role="button"
          title={doing.progress ? `${doing.progress}\n${t("查看完整输出")}` : t("查看完整输出")}
          onClick={() => (outputOpen.value = outputOpen.value ? null : { repo: props.path })}
        >
          <i class="spin" />
          <span class="bt">{doing.progress || tf("正在{op}…", { op: doing.label })}</span>
          {doing.net && doing.op && (
            <button
              class="ib"
              title={t("取消")}
              onClick={(event) => {
                event.stopPropagation();
                cancelBusy();
              }}
            >
              <Icon name="x" />
            </button>
          )}
        </span>
      )}
      <NotesChip path={props.path} />
      <Split
        icon="dn"
        text={t("获取")}
        disabled={off}
        tip={brief ? [brief.title, brief.body].filter(Boolean).join("\n") : undefined}
        dot={brief && brief.level !== "fresh" ? brief.level : undefined}
        spin={autoFetching(props.path)}
        onClick={() => fetch()}
      >
        {(close) => (
          <>
            <Item text={t("获取全部远程")} onClick={() => (close(), fetch())} />
            <Item text={t("获取，并清理远程已删除的分支（--prune）")} onClick={() => (close(), fetch({ prune: true }))} />
            {/* 同电脑版：当前分支的上游、选一个远程（只有一个远程时和「获取全部」一样，不列） */}
            {upstreamRemote() ? (
              <Item text={tf("获取当前分支的上游（{remote}）", { remote: upstreamRemote()! })} onClick={() => (close(), fetch({ remote: upstreamRemote()! }))} />
            ) : (
              <Item text={t("获取当前分支的上游")} disabled onClick={() => {}} />
            )}
            {(refs.value?.remotes.length ?? 0) > 1 && (
              <>
                <div class="psep" />
                {refs.value!.remotes.map((one) => (
                  <Item key={one.name} text={tf("从 {remote} 获取", { remote: one.name })} onClick={() => (close(), fetch({ remote: one.name }))} />
                ))}
              </>
            )}
          </>
        )}
      </Split>
      <Split icon="dl" text={t("拉取")} count={behind} disabled={off} onClick={() => void pull()}>
        {(close) => (
          <>
            <Item text={t("拉取")} onClick={() => (close(), void pull())} />
            <Item text={t("拉取并变基（--rebase）")} onClick={() => (close(), void pull("rebase"))} />
            <Item text={t("仅快进（--ff-only）")} onClick={() => (close(), void pull("ff_only"))} />
            <div class="psep" />
            <Item
              text={t("拉取前自动贮藏本地修改")}
              on={pullAutostash()}
              onClick={() => {
                togglePullAutostash();
                close();
              }}
            />
          </>
        )}
      </Split>
      <Split icon="ul" text={t("推送")} count={ahead} disabled={off} onClick={() => void push()}>
        {(close) => (
          <>
            <Item text={t("推送")} onClick={() => (close(), void push())} />
            <Item text={t("推送并设置上游…")} onClick={() => (close(), pushSetUpstream())} />
            <Item text={t("强制推送（--force-with-lease）…")} onClick={() => (close(), void forcePush())} />
            <div class="psep" />
            <Item text={t("推送所有标签（--tags）")} onClick={() => (close(), void pushTags())} />
            <div class="psep" />
            <Item
              text={t("查看上次推送的输出")}
              disabled={!lastPush(props.path)}
              onClick={() => (close(), (outputOpen.value = { repo: props.path, op: lastPush(props.path)! }))}
            />
          </>
        )}
      </Split>
      <span class="vsep" />
      <Split icon="box" text={t("贮藏")} disabled={off} onClick={() => void stashPush()}>
        {(close) => (
          <>
            <Item text={t("贮藏…")} onClick={() => (close(), void stashPush())} />
            {/* 同电脑版：按暂存状态贮藏；没有已暂存的改动时和普通贮藏一样，不列 */}
            {(changes.value?.staged_total ?? 0) > 0 && (
              <>
                <Item
                  text={t("仅贮藏已暂存的改动…")}
                  disabled={!stagedStashOk()}
                  note={stagedStashOk() ? undefined : t("需要 git 2.35")}
                  onClick={() => (close(), void stashMode("staged"))}
                />
                <Item text={t("贮藏并保留已暂存改动…")} onClick={() => (close(), void stashMode("keep_index"))} />
              </>
            )}
            {stashes.length > 0 && (
              <Item text={t("弹出最近的贮藏…")} onClick={() => (close(), void stashPop(stashes[0], true))} />
            )}
          </>
        )}
      </Split>
      <span class="vsep" />
      <DetailsButton />
      {/* 活动、在浏览器中打开；窄屏上四个按钮不带下拉，别的做法也收在这里 */}
      <button
        class="ib more"
        title={t("更多")}
        onClick={(event) => {
          const running = runningIn(props.path);
          // 「本地修改」里的改动：导出、复制成补丁
          const list = changes.value;
          const unstagedAll: PatchSource | null =
            (list?.unstaged_total ?? 0) > 0
              ? { kind: "unstaged", untracked: (list?.unstaged ?? []).filter((one) => one.kind === "untracked").map((one) => one.path) }
              : null;
          const hasStaged = (list?.staged_total ?? 0) > 0;
          const narrowItems: MenuEntry[] = narrow.value
            ? [
                { text: t("获取，并清理远程已删除的分支（--prune）"), disabled: off, run: () => fetch({ prune: true }) },
                { sep: true },
                { text: t("拉取并变基（--rebase）"), disabled: off, run: () => void pull("rebase") },
                { text: t("仅快进（--ff-only）"), disabled: off, run: () => void pull("ff_only") },
                { text: t("拉取前自动贮藏本地修改"), on: pullAutostash(), run: togglePullAutostash },
                { sep: true },
                { text: t("推送并设置上游…"), disabled: off, run: pushSetUpstream },
                { text: t("强制推送（--force-with-lease）…"), disabled: off, run: () => void forcePush() },
                { text: t("推送所有标签（--tags）"), disabled: off, run: () => void pushTags() },
                ...(stashes.length > 0
                  ? [{ sep: true } as MenuEntry, { text: t("弹出最近的贮藏…"), disabled: off, run: () => void stashPop(stashes[0], true) } as MenuEntry]
                  : []),
                { sep: true },
              ]
            : [];
          menu(event.currentTarget, [
            ...narrowItems,
            {
              text: t("活动"),
              icon: "activity",
              trail: running > 0 ? String(running) : undefined,
              run: () => (activityOpen.value = { repo: props.path }),
            },
            ...webMenu(),
            { sep: true },
            { text: t("应用补丁…"), run: pickPatchFile },
            { text: t("从剪贴板应用补丁"), run: () => void applyFromClipboard() },
            {
              text: t("导出未暂存的改动为补丁…"),
              disabled: !unstagedAll,
              run: () => void exportPatch(unstagedAll!),
            },
            { text: t("复制未暂存的改动为补丁"), disabled: !unstagedAll, run: () => void copyPatch(unstagedAll!) },
            { text: t("导出已暂存的改动为补丁…"), disabled: !hasStaged, run: () => void exportPatch({ kind: "staged" }) },
            { text: t("复制已暂存的改动为补丁"), disabled: !hasStaged, run: () => void copyPatch({ kind: "staged" }) },
            { sep: true },
            { text: t("刷新"), icon: "refresh", trail: "F5", run: () => refreshRepo() },
            ...(sub
              ? []
              : [
                  {
                    text: t("重命名…"),
                    icon: "pen",
                    run: () => {
                      // 没起过名字（名字就是目录名）的输入框留空
                      const name = repos.value.find((one) => one.path === props.path)?.name ?? "";
                      void renameRepo(props.path, name === (props.path.split(/[\\/]/).pop() ?? "") ? "" : name);
                    },
                  } as MenuEntry,
                ]),
            { text: t("复制仓库路径"), icon: "copy", run: () => copy(props.path) },
          ]);
        }}
      >
        <Icon name="more" />
        {runningIn(props.path) > 0 && <span class="dotn" />}
      </button>
    </div>
  );
}

// ---------- 整页 ----------

/** 各仓库正在看 Git 页的哪一页（网址里仓库后面那段）：回到这个仓库接着看（同电脑版） */
const lastView = new Map<string, string>();

export function GitPage(props: { at: GitRoute }) {
  const { at } = props;
  const path = repoOf(at);
  const round = generation.value;
  const live = link.value.phase === "live";
  const now = head.value;
  // 网址只到仓库：上次看的那页；头一次看按改动定（有改动、还没有提交的看本地修改，不然看所有提交）
  const settled = !at.bare || !path ? null : lastView.get(path) ?? (now?.ready && path === repoPath.value ? (now.changes > 0 || !now.head ? "/changes" : "/log") : null);
  useEffect(() => {
    if (at.bare && path && settled) go(gitUrl(path, settled), true);
  }, [at.bare, path, settled]);
  useEffect(() => {
    if (!path || at.bare) return;
    const view = at.view === "file" || at.view === "blame" || at.view === "merge" ? "log" : at.view;
    lastView.set(path, `/${view}`);
  }, [path, at.view, at.bare]);
  // 宽屏上 `/git` 直接到上次看的仓库
  useEffect(() => {
    if (!at.repo && path && !narrow.value) go(gitUrl(path), true);
  }, [at.repo, path, narrow.value]);
  useEffect(() => {
    if (!path || !live) return;
    rememberRepo(path);
    return openRepo(path);
  }, [path, round, live]);
  // 标签页标题
  useEffect(() => {
    if (path) document.title = nameOf(path);
  });
  if (!path) {
    return <NoRepo asked={at.repo} />;
  }
  const error = repoError.value;
  return (
    <>
      {/* 窄屏一次一栏：看着提交时退回提交列表，别的退回左栏 */}
      <GitHead path={path} back={at.commit ? gitUrl(path, "/log") : "/git"} changes={at.view === "changes"} />
      <OpBanner />
      <ActivityDialog />
      <PatchDialog />
      <FixupDialog />
      {newTreeAsk.value && <NewTreeDialog repo={path} branch={newTreeAsk.value.branch} onClose={() => (newTreeAsk.value = null)} />}
      {/* 内容区：详情面板浮在它的右上角，在操作横幅下面（同电脑版） */}
      <div class="gbody">
      {error ? (
        <div class="empty">{error}</div>
      ) : at.bare ? (
        <div class="empty" />
      ) : at.view === "log" ? (
        <HistoryPane path={path} commit={at.commit} />
      ) : at.view === "file" && at.file ? (
        <HistoryPane key={at.file} path={path} commit={at.commit} file={at.file} />
      ) : at.view === "blame" && at.file ? (
        <BlamePane repo={path} path={at.file} rev={at.rev} />
      ) : at.view === "compare" ? (
        <ComparePane repo={path} />
      ) : at.view === "merge" && at.file ? (
        <MergePane repo={path} path={at.file} />
      ) : at.view === "recover" ? (
        <RecoverPane repo={path} />
      ) : at.view === "curate" ? (
        <CuratePane repo={path} />
      ) : at.view === "worktrees" ? (
        <WorktreesPane repo={path} />
      ) : at.view === "subrepos" ? (
        <SubreposPane repo={path} />
      ) : (
        <ChangesPane />
      )}
      <DetailsCard repo={path} sub={!repos.value.some((one) => one.path === path)} inside />
      </div>
      <OutputPanel repo={path} />
    </>
  );
}
