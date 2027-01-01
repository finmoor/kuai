// Git 页的外壳：左栏（几个去处、分支树、远程、标签、贮藏、子模块）、主区的顶栏（分支、获取、拉取、推送、贮藏），
// 下面是本地修改或提交历史。布局照电脑版。
import type { ComponentChildren } from "preact";
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { hint, useKey } from "./keys";
import { ChangesPane, editAuthor, OpBanner } from "./GitChanges";
import { ActivityDialog } from "./ActivityDialog";
import { OutputPanel } from "./GitOutput";
import { NotesChip } from "./gitNotes";
import { activityOpen, lastPush, outputOpen, runningIn } from "./gitActivity";
import { branchWebItems, remoteBranchWebItems, remoteWebItems, requestUrl, webMenu } from "./gitWeb";
import { forges, spot } from "./forge";
import { CardPop, CreateRequest, HeadMark, RequestsPane, SideMark } from "./GitRequests";
import { HistoryPane, hiddenRefs, historyPick, onlyRef, scopeItems } from "./GitLog";
import { BlamePane } from "./GitBlame";
import { compareItems, ComparePane } from "./GitCompare";
import { pickingFile } from "./GitFilePicker";
import { RecoverPane } from "./RecoverPane";
import { CuratePane } from "./CuratePane";
import { NewTreeDialog, SubreposPane, WorktreesPane } from "./TreesPane";
import { isHome } from "./DirBrowser";
import { lastRepo, NoRepo, rememberRepo, renameRepo } from "./RepoTabs";
import { customItems } from "./gitCustom";
import { commandItems } from "./pluginCommands";
import { entered, findSubrepos, hasTreesItem, leaveChild, newTreeAsk, openSubmodule, subrepos, treeHolding, updateSubmodules, worktrees } from "./gitTrees";
// 待推送的提交、拆分时把改动放回工作区：在 Git 页一直看着
import { openCurate } from "./gitCurate";
import { MergePane } from "./MergePane";
import { applyFromClipboard, patchItems, pickPatchFile } from "./gitPatch";
import { PatchDialog } from "./PatchDialog";
import { FixupDialog } from "./FixupDialog";
import { Icon } from "./icons";
import { DetailsCard, detailsOpen } from "./RepoDetails";
import { autoFetching, fetchBrief, useFetchClock } from "./gitFetch";
import { startDefault } from "./termMenu";
import { t, tf } from "./i18n";
import {
  busy,
  cancelBusy,
  gitUrl,
  head,
  initHere,
  initing,
  isPlain,
  nameOf,
  openRepo,
  pathOf,
  refs,
  changes,
  refsFilter,
  repoError,
  retryRepo,
  refreshRepo,
  repoPath,
  repos,
  selected,
  current,
  writing,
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
  pullFrom,
  fetch,
  forcePush,
  merge,
  newBranch,
  newTag,
  pull,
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
} from "./gitActions";
import { pullAutostash, setPullAutostash } from "./gitFlags";
import { generation, go, hostName, keyed, link, narrow, sideHidden, toggleSide, type Route } from "./state";
import { copyText, menu, type MenuEntry } from "./ui";

type GitRoute = Extract<Route, { page: "git" }>;

/** 这一页看的是哪个仓库（路径）。 */
function repoOf(at: GitRoute): string | null {
  return at.repo ? pathOf(at.repo) : lastRepo();
}

/** 看的是不是仓库的目录：没有分支、提交可列，不画左栏（同电脑版）。 */
export function gitBare(at: Route): boolean {
  const path = at.page === "git" ? repoOf(at) : null;
  return !!path && isPlain(path);
}

const copy = (text: string) => void copyText(text);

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

/** 置顶、取消置顶；给了 `existing`（所有本地分支）时顺便清掉已经不存在的分支名。 */
export function togglePin(repo: string, name: string, existing?: string[]): void {
  const now = pinnedBranches(repo).filter((one) => !existing || existing.includes(one));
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
          { text: tf("推送 {count} 个标签到 {remote}", { count, remote: defaultRemote() }), run: () => void pushTagsNamed(names) },
          { text: tf("删除 {count} 个本地标签…", { count }), run: () => void deleteTags(names).then(done) },
        ]
      : [
          { text: tf("推送 {count} 个分支…", { count }), run: () => void pushBranches(names) },
          { text: tf("删除 {count} 个分支…", { count }), run: () => void deleteBranches(names).then(done) },
        ]),
    { sep: true },
    { text: t("复制名称"), run: () => void copyText(names.join("\n")) },
  ];
}

// ---------- 左栏选中的一行（同电脑版 sidebar.selected）：上下键跟着它 ----------

/** `b:` 本地分支、`rb:` 远程分支、`t:` 标签、`s:` 贮藏、`m:` 子模块、`f:` 目录、`r:` 远程、`+` 添加远程；按仓库记 */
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

/** 左栏的按键（同电脑版 sidebar_key）：↑↓ 换选中的行（跳过分组标题；目录、「添加远程」只选中，别的等于单击），回车等于双击，
 *  ←→ 收起、展开目录。 */
function sideKey(event: KeyboardEvent, repo: string): void {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const box = event.currentTarget as HTMLElement;
  const target = event.target as HTMLElement;
  if (target.closest("input, textarea")) return;
  const rows = [...box.querySelectorAll<HTMLElement>(".nr, .tr[data-side]")];
  const here = target.closest<HTMLElement>(".nr, .tr[data-side], .sec");
  const at = here ? rows.indexOf(here) : rows.findIndex((row) => row.getAttribute("aria-selected"));
  const row = rows[at];
  switch (event.key) {
    case "ArrowDown":
    case "ArrowUp": {
      event.preventDefault();
      // 焦点在分组标题上：从它后面（前面）的第一行算起
      let next: HTMLElement | undefined;
      if (here?.classList.contains("sec")) {
        const after = rows.filter((one) => here.compareDocumentPosition(one) & Node.DOCUMENT_POSITION_FOLLOWING);
        next = event.key === "ArrowDown" ? after[0] : rows[rows.length - after.length - 1];
      } else next = rows[at < 0 ? 0 : at + (event.key === "ArrowDown" ? 1 : -1)];
      if (!next) return;
      next.focus();
      next.scrollIntoView({ block: "nearest" });
      if (next.dataset.fold || next.dataset.side === "+") selectSide(repo, next.dataset.side!);
      else next.click();
      return;
    }
    case "Enter":
      if (!row && !here) return;
      event.preventDefault();
      if (!row) return here!.click();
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
    items.push({ text: tf("切换到 {name}", { name }), run: () => void checkoutBranch(name) });
    // 没在别的工作树里检出：可以另开一个工作树检出它
    if (hasTreesItem(repoPath.value) && !treeHolding(name)) {
      items.push({ text: t("在新工作树中检出…"), run: () => (newTreeAsk.value = { branch: name }) });
    }
    items.push(
      { sep: true },
      { text: tf("合并 {name} 到 {cur}…", { name, cur }), run: () => void merge(name, `refs/heads/${name}`) },
      { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(`refs/heads/${name}`, name, `refs/heads/${name}`) },
      { sep: true },
    );
    // 别的分支不用切过去：有上游（或默认远程上有同名分支）时只在能快进时更新（同电脑版 pull_from）
    if (pullFrom(branch)) {
      items.push({
        text: tf("拉取 {name}（仅快进，无需切换）", { name }),
        run: () => void fastForward(branch),
      });
    }
  } else {
    items.push({ text: tf("拉取 {name}", { name }), run: () => void pull() });
  }
  items.push(
    { text: tf("推送 {name}", { name }), run: () => void pushBranch(branch) },
    { text: t("强制推送（--force-with-lease）…"), run: () => void forcePush(branch) },
  );
  const repo = repoPath.value;
  const pinned = pinnedBranches(repo).includes(name);
  const all = localNames(refs.value ? (JSON.parse(current()!.refs("")) as RefsView).branches : []);
  items.push({ sep: true }, { text: t("重命名…"), run: () => void renameBranch(name) });
  if (!branch.current) {
    items.push({ text: t("删除…"), run: () => void deleteBranch(branch) });
  }
  items.push({ text: pinned ? t("取消置顶") : t("置顶"), run: () => togglePin(repo, name, all) });
  items.push({ sep: true }, ...compareItems(repoPath.value, { rev: name, kind: "branch" }, !!branch.current));
  items.push({ sep: true }, ...scopeItems(repoPath.value, `refs/heads/${name}`, name, !branch.current));
  items.push(...branchWebItems(name));
  items.push({ sep: true }, { text: t("复制分支名"), run: () => copy(name) }, ...customItems("branch", { branch: name }));
  items.push(...commandItems({ kind: "branch", path: repo, branch: name }));
  return items;
}

export function remoteBranchMenu(branch: Branch): MenuEntry[] {
  const cur = currentName();
  const name = branch.name;
  return [
    { text: t("检出为本地分支"), run: () => void checkoutRemote(name) },
    { text: tf("设为 {cur} 的上游", { cur }), run: () => void setUpstream(name) },
    { sep: true },
    { text: tf("合并 {name} 到 {cur}…", { name, cur }), run: () => void merge(name, `refs/remotes/${name}`) },
    { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(`refs/remotes/${name}`, name, `refs/remotes/${name}`) },
    { sep: true },
    { text: t("删除远程分支…"), run: () => void deleteRemoteBranch(name) },
    { sep: true },
    ...compareItems(repoPath.value, { rev: name, kind: "remote" }),
    { sep: true },
    ...scopeItems(repoPath.value, `refs/remotes/${name}`, name, true),
    ...remoteBranchWebItems(name),
    { sep: true },
    { text: t("复制分支名"), run: () => copy(name) },
    ...customItems("branch", { branch: name }),
    ...commandItems({ kind: "branch", path: repoPath.value, branch: name }),
  ];
}

/** 一个远程（同电脑版 RemoteRoot）：认得出托管平台的先「在浏览器中打开」；配置里有的能获取、改地址、删除，
 *  只剩远程分支名字里还带着的只能复制名字。 */
function remoteMenu(remote: RemoteNode): MenuEntry[] {
  return [
    ...remoteWebItems(remote.name),
    ...(remote.configured
      ? [
          { text: tf("从 {remote} 获取", { remote: remote.name }), run: () => fetch({ remote: remote.name }) },
          { text: tf("修改 {remote} 的地址…", { remote: remote.name }), run: () => void editRemoteUrl(remote.name) },
          { text: tf("删除远程 {remote}…", { remote: remote.name }), run: () => void removeRemote(remote.name) },
          { sep: true } as MenuEntry,
        ]
      : []),
    { text: t("复制远程名称"), run: () => copy(remote.name) },
  ];
}

export function tagMenu(tag: { name: string; target: string }): MenuEntry[] {
  const remote = refs.value?.remotes.length ? defaultRemote() : undefined;
  return [
    { text: t("检出此标签（分离 HEAD）"), run: () => void checkoutCommit(tag.name) },
    { sep: true },
    ...(remote ? [{ text: tf("推送到 {remote}", { remote }), run: () => void pushTag(tag.name) } as MenuEntry] : []),
    { text: t("删除本地标签…"), run: () => void deleteTag(tag.name) },
    ...(remote
      ? [{ text: tf("从 {remote} 删除…", { remote }), run: () => void deleteRemoteTag(tag.name) } as MenuEntry]
      : []),
    { sep: true },
    ...compareItems(repoPath.value, { rev: tag.name, kind: "tag" }),
    { sep: true },
    ...scopeItems(repoPath.value, `refs/tags/${tag.name}`, tag.name, true),
    { sep: true },
    { text: t("复制标签名"), run: () => copy(tag.name) },
  ];
}


/** 一个贮藏（同电脑版）：先导出、复制成补丁，再应用、弹出，最后重命名、转为分支、删除。 */
export function stashMenu(stash: StashRow): MenuEntry[] {
  return [
    ...patchItems({ kind: "stash", id: stash.target }),
    { sep: true },
    { text: t("应用（保留贮藏）"), run: () => void stashApply(stash) },
    { text: t("弹出（应用并删除）"), run: () => void stashPop(stash) },
    { sep: true },
    { text: t("重命名…"), run: () => void stashRename(stash) },
    { text: t("转为分支…"), run: () => void stashBranch(stash) },
    { text: t("删除…"), run: () => void stashDrop(stash) },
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

/** 在提交列表里藏起来的、单独看的引用：行尾标一下（同电脑版 mark）。 */
function RefMarks(props: { hidden: boolean; only: boolean }) {
  return (
    <>
      {props.hidden && <Icon name="eyeOff" />}
      {props.only && <Icon name="listFilter" />}
    </>
  );
}

/** 引用在提交列表里藏着、单独看着没有。 */
function refLook(repo: string, full: string): { hidden: boolean; only: boolean } {
  return {
    hidden: hiddenRefs(repo).includes(full),
    only: onlyRef.value?.repo === repo && onlyRef.value.full === full,
  };
}

/** 分支已经在别的工作树里检出了：行尾一个标记，提示里写是哪个。 */
function HeldMark(props: { branch: string }) {
  const tree = treeHolding(props.branch);
  if (!tree) return null;
  const tip = tree.main ? t("已在主工作树中检出") : tf("已在工作树 {name} 中检出", { name: tree.name });
  return (
    <span title={tip}>
      <Icon name="folderGit" />
    </span>
  );
}

/** 「分支」一组：置顶的在最上面（完整名字，不进目录树），其余的照树列（同电脑版）。 */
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
      <Tree {...tree} nodes={top} pinned />
      <Tree {...tree} nodes={rest} />
    </>
  );
}

/** 左栏的目录树每深一层往右缩进多少：和上一层的名字对齐（箭头 13 加间距 10） */
const STEP = 23;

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
  /** 这几行是置顶的（行尾画图钉） */
  pinned?: boolean;
  /** 分支很多的远程：目录先收着，展开的才记 */
  lazy?: boolean;
}) {
  const { nodes, depth, scope, remote, shut, toggle, chosen } = props;
  return (
    <>
      {nodes.map((node) => {
        const branch = node.branch;
        if (!branch) {
          const key = `${scope}:${node.full}`;
          const fold = props.lazy ? `open:${key}` : key;
          // 过滤时都展开
          const closed = !props.filtering && shut(fold) !== !!props.lazy;
          return (
            <div key={key}>
              <button
                class="tr"
                {...sideAttrs(`f:${key}`, chosen, { fold: closed })}
                style={{ paddingLeft: `${10 + depth * STEP}px` }}
                onClick={() => {
                  selectSide(props.repo, `f:${key}`);
                  toggle(fold);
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
        const look = refLook(props.repo, full);
        const picked = !remote && sideMulti.value?.kind === "branch" && sideMulti.value.names.includes(branch.name);
        const side = `${remote ? "rb" : "b"}:${branch.name}`;
        return (
          <button
            key={branch.name}
            class={`tr ${remote ? "far" : ""} ${branch.current ? "now" : ""} ${branch.current && dropOver.value ? "gdrop" : ""} ${picked ? "multi" : ""} ${look.hidden ? "hid" : ""} ${branch.gone ? "gone" : ""}`}
            data-branch={remote ? undefined : branch.name}
            {...sideAttrs(side, chosen, { dbl: true })}
            draggable={!branch.current}
            onDragStart={(event) => startDrag(event, branch.name, full)}
            onDragEnd={endDrag}
            {...(branch.current ? dropTarget : {})}
            style={{ paddingLeft: `${10 + depth * STEP}px` }}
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
            <span class="nm">{node.name}</span>
            {remote ? (
              <span class="tl">
                <SideMark branch={branch.name} remote />
                <RefMarks {...look} />
              </span>
            ) : (
              <span class="tl">
                {props.pinned && <Icon name="pin" />}
                <RefMarks {...look} />
                <HeldMark branch={branch.name} />
                <SideMark branch={branch.name} remote={false} />
                {!!branch.ahead && <span>↑{branch.ahead}</span>}
                {!!branch.behind && <span>↓{branch.behind}</span>}
                {branch.gone && <span title={t("上游分支已删除")}>{t("已删除")}</span>}
                {branch.current && <Icon name="check" />}
              </span>
            )}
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

/** 一个远程的分支多于这么多：下面的目录先收着，不一下子画出几千行 */
const LAZY_REMOTE = 300;

/** 左栏的一组（同电脑版 render_side_head）：箭头在字后面，收起时才写有几个，悬停出清理、新建。过滤时都展开，清掉过滤
 *  回到原来的开合。 */
function Section(props: {
  id: string;
  title: string;
  count: number;
  shut: (key: string) => boolean;
  toggle: (key: string) => void;
  filtering: boolean;
  children: ComponentChildren;
  /** 标题的右键菜单 */
  menu?: () => MenuEntry[];
  /** 行尾的小按钮 */
  acts?: { icon: string; title: string; run: () => void }[];
}) {
  const closed = !props.filtering && props.shut(props.id);
  const items = props.menu;
  return (
    <>
      <div
        class="sec"
        role="button"
        tabIndex={0}
        aria-expanded={!closed}
        data-sect={props.id}
        onClick={() => !props.filtering && props.toggle(props.id)}
        onContextMenu={items ? (event) => menu(event, items()) : undefined}
      >
        <span class="nm">{props.title}</span>
        {closed && props.count > 0 && <em>{props.count}</em>}
        <Icon name={closed ? "right" : "down"} class={closed ? "" : "rcv"} />
        <span class="sp" />
        <span class="acts">
          {props.acts?.map((act) => (
            <button
              key={act.icon}
              class="ib"
              title={act.title}
              onClick={(event) => {
                event.stopPropagation();
                act.run();
              }}
            >
              <Icon name={act.icon} />
            </button>
          ))}
        </span>
      </div>
      {!closed && props.children}
    </>
  );
}

/** 标签按 `/` 排成的树（同电脑版：带 `/` 的标签也进目录）。 */
function TagTree(props: { nodes: Node[]; depth: number; repo: string; shut: (key: string) => boolean; toggle: (key: string) => void; filtering: boolean; chosen: string | null; order: () => string[] }) {
  const { nodes, depth, repo, shut, toggle, chosen } = props;
  return (
    <>
      {nodes.map((node) => {
        const tag = node.tag;
        if (!tag) {
          const key = `tg:${node.full}`;
          const closed = !props.filtering && shut(key);
          return (
            <div key={key}>
              <button
                class="tr"
                {...sideAttrs(`f:${key}`, chosen, { fold: closed })}
                style={{ paddingLeft: `${10 + depth * STEP}px` }}
                onClick={() => {
                  selectSide(repo, `f:${key}`);
                  toggle(key);
                }}
              >
                <Icon name={closed ? "right" : "down"} class="cv" />
                <span class="nm">{node.name}</span>
                {closed && <span class="n">{node.count}</span>}
              </button>
              {!closed && <TagTree {...props} nodes={node.children ?? []} depth={depth + 1} />}
            </div>
          );
        }
        const look = refLook(repo, `refs/tags/${tag.name}`);
        return (
          <button
            key={tag.name}
            class={`tr ${sideMulti.value?.kind === "tag" && sideMulti.value.names.includes(tag.name) ? "multi" : ""} ${look.hidden ? "hid" : ""}`}
            title={tag.name}
            {...sideAttrs(`t:${tag.name}`, chosen)}
            style={{ paddingLeft: `${10 + depth * STEP}px` }}
            onClick={(event) => {
              if (pickSide(event, "tag", tag.name, props.order)) return;
              selectSide(repo, `t:${tag.name}`);
              go(gitUrl(repo, `/commit/${tag.target}`));
            }}
            onContextMenu={(event) => {
              const multi = multiMenu("tag", tag.name);
              if (!multi) selectSide(repo, `t:${tag.name}`);
              menu(event, multi || tagMenu(tag));
            }}
          >
            <Icon name="tag" />
            <span class="nm">{node.name}</span>
            <span class="tl">
              <RefMarks {...look} />
            </span>
          </button>
        );
      })}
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
  // 过滤时：有贮藏、子模块的仓库照样列这两组
  const all = useMemo(() => (filtering && current() ? (JSON.parse(current()!.refs("")) as RefsView) : view), [filtering, view]);
  const subs = path && !from ? (subrepos.value[path]?.repos.length ?? 0) : 0;
  // 同电脑版：有工作树记录就有这一项，数字只数目录还在的（0 不写）
  const treesItem = !!(path && view && hasTreesItem(path));
  const trees = treesItem ? worktrees().filter((tree) => tree.prunable === undefined).length : 0;
  // 分支下拉里的「全部 N 个分支…」：展开「分支」一组，滚到它
  useEffect(() => {
    const ask = revealSection.value;
    if (!ask) return;
    if (shut(ask.id)) toggle(ask.id);
    requestAnimationFrame(() => {
      const el = document.querySelector<HTMLElement>(`.gside [data-sect="${ask.id}"]`);
      el?.scrollIntoView({ block: "start" });
      el?.focus();
    });
  }, [revealSection.value]);
  const navOn = (on: boolean) => `nr ${on ? "on" : ""}`;
  // 打开着的合并请求有几个
  const opened = forges()?.count() ?? "";
  const tagNames = () => (view?.tags ?? []).map((one) => one.name);
  return (
    <div class="side gside">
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
      {/* 同电脑版：上面导航那几行和过滤框固定，下面的引用单独滚 */}
      <div class="gside-k" onKeyDown={path ? (event) => sideKey(event, path) : undefined}>
        {path && (
          <div class="gnav">
            <button class={navOn(!!at.repo && at.view === "changes")} onClick={() => go(gitUrl(path, "/changes"))}>
              <Icon name="pencil" />
              <span class="nt">{t("本地修改")}</span>
              {now?.ready && path === repoPath.value && ((changes.value?.conflicted ?? 0) > 0 ? <span class="n w">{t("冲突")}</span> : now.changes > 0 && <span class="n">{now.changes}</span>)}
            </button>
            <button
              class={navOn(!!at.repo && !chosen && (at.view === "log" || at.view === "file" || at.view === "blame" || at.view === "curate"))}
              onClick={() => {
                sideSel.value = null;
                go(gitUrl(path, "/log"));
              }}
            >
              <Icon name="commit" />
              <span class="nt">{t("所有提交")}</span>
            </button>
            <button class={navOn(!!at.repo && at.view === "compare")} onClick={() => go(gitUrl(path, "/compare"))}>
              <Icon name="arrowLR" />
              <span class="nt">{t("比较")}</span>
            </button>
            {spot.value?.page && (
              <button class={navOn(!!at.repo && at.view === "requests")} onClick={() => go(requestUrl(path))}>
                <Icon name="pr" />
                <span class="nt">{spot.value.heading}</span>
                {forges()?.blocked() ? <Icon name="triangleAlert" class="px-off" /> : opened !== "" && opened !== "0" && <span class="n">{opened}</span>}
              </button>
            )}
            {subs > 0 && (
              <button class={navOn(!!at.repo && at.view === "subrepos")} onClick={() => go(gitUrl(path, "/subrepos"))}>
                <Icon name="layers" />
                <span class="nt">{t("子仓库")}</span>
                <span class="n">{subs}</span>
              </button>
            )}
            {treesItem && (
              <button class={navOn(!!at.repo && at.view === "worktrees")} onClick={() => go(gitUrl(path, "/worktrees"))}>
                <Icon name="folderGit" />
                <span class="nt">{t("工作树")}</span>
                {trees > 0 && <span class="n">{trees}</span>}
              </button>
            )}
            <button class={navOn(!!at.repo && at.view === "recover")} onClick={() => go(gitUrl(path, "/recover"))}>
              <Icon name="fileClock" />
              <span class="nt">{t("找回提交")}</span>
            </button>
          </div>
        )}
        {path && view && path === repoPath.value && (
          <div class="gfw">
            <label class="gfilter">
              <Icon name="listFilter" />
              <input
                type="text"
                placeholder={t("过滤分支、标签…")}
                value={refsFilter.value}
                spellcheck={false}
                onInput={(event) => (refsFilter.value = event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Escape" && refsFilter.value) {
                    event.stopPropagation();
                    refsFilter.value = "";
                  }
                }}
              />
              {filtering && (
                <button class="gclear" title={t("清除")} onClick={() => (refsFilter.value = "")}>
                  <Icon name="x" />
                </button>
              )}
            </label>
          </div>
        )}
        <div class="sbody gref">
          {path && view && path === repoPath.value && (
            <>
              <Section
                id="branches"
                title={t("分支|分组")}
                count={filtering ? view.branch_count : view.branch_total}
                shut={shut}
                toggle={toggle}
                filtering={filtering}
                menu={() => [
                  { text: t("新建分支…"), run: newBranchHere },
                  { text: t("清理上游已删除的分支…"), disabled: goneBranches().length === 0, run: () => void sweepGone() },
                ]}
                acts={[
                  ...(goneBranches().length > 0
                    ? [{ icon: "brushCleaning", title: tf("清理 {n} 个上游已删除的分支…", { n: goneBranches().length }), run: () => void sweepGone() }]
                    : []),
                  { icon: "plus", title: t("新建分支…"), run: newBranchHere },
                ]}
              >
                <PinnedBranches view={view} repo={path} shut={shut} toggle={toggle} filtering={filtering} chosen={chosen} />
              </Section>
              <Section
                  id="remotes"
                  title={t("远程|分组")}
                  count={view.remote_count}
                  shut={shut}
                  toggle={toggle}
                  filtering={filtering}
                  menu={() => [
                    { text: t("添加远程…"), run: () => void addRemote() },
                    { text: t("获取全部远程"), run: () => fetch() },
                  ]}
                  acts={[{ icon: "plus", title: t("添加远程…"), run: () => void addRemote() }]}
                >
                  {view.remotes.length === 0 && !filtering && (
                    <button class="tr" {...sideAttrs("+", chosen)} onClick={() => void addRemote()}>
                      <Icon name="plus" />
                      <span class="nm">{t("添加远程…")}</span>
                    </button>
                  )}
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
                          <span class="nm">{remote.name}</span>
                          {closed && <span class="n">{remote.count}</span>}
                        </button>
                        {!closed && (
                          <Tree nodes={remote.children} depth={1} scope={key} remote lazy={remote.count > LAZY_REMOTE} repo={path} shut={shut} toggle={toggle} filtering={filtering} chosen={chosen} />
                        )}
                      </div>
                    );
                  })}
              </Section>
              <Section
                id="tags"
                title={t("标签|分组")}
                count={filtering ? view.tags.length : view.tag_total}
                shut={shut}
                toggle={toggle}
                filtering={filtering}
                acts={[{ icon: "plus", title: t("新建标签…"), run: () => now?.head && void newTag(now.head, "") }]}
              >
                <TagTree nodes={view.tag_tree} depth={0} repo={path} shut={shut} toggle={toggle} filtering={filtering} chosen={chosen} order={tagNames} />
              </Section>
              {all!.stashes.length > 0 && (
                <Section id="stashes" title={t("贮藏|分组")} count={view.stashes.length} shut={shut} toggle={toggle} filtering={filtering}>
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
                      <Icon name="stash" />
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
              {all!.submodules.length > 0 && (
                <Section
                  id="submodules"
                  title={t("子模块|分组")}
                  count={view.submodules.length}
                  shut={shut}
                  toggle={toggle}
                  filtering={filtering}
                  menu={() => [{ text: t("更新全部子模块"), run: () => void updateSubmodules() }]}
                >
                  {view.submodules.map((sub) => {
                    const items = (): MenuEntry[] => [
                      { text: t("打开"), run: () => void openSubmodule(path, sub) },
                      { text: t("更新此子模块"), run: () => void updateSubmodules(sub) },
                      { sep: true },
                      { text: t("复制路径"), run: () => copy(sub) },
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
                        <Icon name="pkg" />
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
      </div>
    </div>
  );
}

// ---------- 顶栏 ----------

/** 写操作做了这么久才把按钮换成「正在…」：一闪而过的不换（同电脑版 BUSY_AFTER） */
const BUSY_AFTER = 250;

/** 顶栏该写着的那件事：做了一会儿还没完的写操作。 */
function useDoing(): { label: string; progress: string; op: string; net: boolean } | null {
  const now = busy.value ?? (writing.value.length > 0 ? { label: writing.value[0], progress: "", op: "", net: false } : null);
  const on = !!now;
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!on) return;
    const timer = window.setTimeout(() => setLate(true), BUSY_AFTER);
    return () => {
      window.clearTimeout(timer);
      setLate(false);
    };
  }, [on]);
  return late ? now : null;
}

/** 顶栏上的分体按钮（同电脑版 head.rs render_act）：左边直接做，右边的小箭头弹出几种做法，整块右键也弹。 */
function Split(props: {
  icon: string;
  text: string;
  /** 待拉取、待推送几个 */
  num?: number;
  enabled: boolean;
  /** 只留图标（顶栏右边窄于 760） */
  bare: boolean;
  /** 提示：第一行、第二行 */
  tip: [string, string];
  /** 图标上的点：过期、从未获取是黄的，失败是红的 */
  dot?: "stale" | "failed";
  /** 后台在自动获取 */
  spin?: boolean;
  onClick: () => void;
  menu: () => MenuEntry[];
}) {
  const tip = props.bare ? [props.tip[0] ? `${props.text}（${props.tip[0]}）` : props.text, props.tip[1]] : props.tip;
  return (
    <span class="tb2" onContextMenu={(event) => menu(event, props.menu())}>
      <button
        class="tbm"
        aria-label={props.text}
        disabled={!props.enabled}
        title={tip.filter(Boolean).join("\n") || undefined}
        // 刚开始做、按钮还没换掉的那一会儿再点不算
        onClick={() => !busy.value && props.onClick()}
      >
        <span class="tbi">
          {props.spin ? <i class="spin sm" /> : <Icon name={props.icon} />}
          {props.dot && <i class={`tdot ${props.dot}`} />}
        </span>
        {!props.bare && <span>{props.text}</span>}
        {!!props.num && <b>{props.num}</b>}
      </button>
      <button class="cv" aria-label={t("更多")} onClick={(event) => menu(event.currentTarget, props.menu(), { end: true })}>
        <Icon name="down" />
      </button>
    </span>
  );
}

/** 提示里带上键：「上次获取：12:03（Ctrl+Shift+F）」（同电脑版 with_key）。 */
function withKeyText(text: string, key: string): string {
  if (!key) return text;
  return text ? `${text}（${key}）` : key;
}

/** 新建分支：在提交历史里选了提交就从它建，不然从 HEAD（同电脑版 new_branch_dialog）。 */
function newBranchHere(): void {
  const pick = historyPick.value;
  void (pick && pick.repo === repoPath.value ? newBranch(pick.id, pick.subject) : newBranch());
}

/** 左栏「分支」一节要展开、滚到眼前（分支下拉里的「全部 N 个分支…」）。 */
const revealSection = signal<{ id: string; at: number } | null>(null);

function revealBranches(): void {
  if (sideHidden.value) toggleSide();
  revealSection.value = { id: "branches", at: Date.now() };
}

/** 分支下拉里最多列这么多个，再多的到左栏看（同电脑版 BRANCH_MENU_MAX） */
const BRANCH_MENU_MAX = 100;

/** 顶栏的分支按钮（同电脑版 render_branch_button）：点开切换分支、新建分支；左栏的分支拖到这里是合并或变基。 */
function BranchPicker(props: { onAll: () => void; onNew: () => void }) {
  const now = head.value;
  const list: Branch[] = [];
  const walk = (nodes: Node[]) => {
    for (const node of nodes) {
      if (node.branch) list.push(node.branch);
      if (node.children) walk(node.children);
    }
  };
  walk(refs.value?.branches ?? []);
  // 没有分支（分离的 HEAD、空仓库）时写清楚是哪种情况；还没读到写「…」
  const [label, onBranch] = !now?.ready
    ? ["…", false]
    : now.branch
      ? [now.branch, true]
      : now.head
        ? [tf("分离的 HEAD（{head}）", { head: now.head.slice(0, 8) }), false]
        : [t("暂无提交"), false];
  const open = (event: MouseEvent) => {
    const items: MenuEntry[] = [];
    if (list.length === 0) items.push({ text: t("暂无分支"), disabled: true });
    for (const branch of list.slice(0, BRANCH_MENU_MAX)) {
      items.push({ text: branch.name, on: branch.current, run: () => void checkoutBranch(branch.name) });
    }
    if (list.length > BRANCH_MENU_MAX) items.push({ text: tf("全部 {n} 个分支…", { n: list.length }), run: props.onAll });
    items.push({ sep: true }, { text: t("新建分支…"), run: props.onNew });
    menu(event.currentTarget as HTMLElement, items, { min: 260, max: 480 });
  };
  return (
    <button
      class={`brb ${dropOver.value ? "gdrop" : ""} ${now?.ready && !now.branch && now.head ? "loose" : ""}`}
      title={now?.upstream && onBranch ? `${label} → ${now.upstream}` : label}
      onClick={open}
      {...dropTarget}
    >
      <Icon name="gitBranch" />
      <span class="nm">{label}</span>
      <Icon name="down" class="cv" />
    </button>
  );
}

/** 顶栏（同电脑版 head.rs）：左边分支，紧挨着获取、拉取、推送、贮藏，最右新建会话和「⋯」。做着写操作时四个按钮换成
 *  「正在…」和取消（只有联网的那一步能取消），点它看完整输出。 */
function GitHead(props: { path: string; back: string; changes: boolean }) {
  const { path } = props;
  const now = head.value;
  // 不是仓库的目录没有分支
  const plain = isPlain(path);
  const doing = useDoing();
  const stashes = refs.value?.stashes ?? [];
  // 读状态失败时主区是带「重试」的说明，顶栏的操作也先停用
  const ready = !!now?.ready && !repoError.value;
  const off = !ready || !!busy.value;
  // 工具栏的键（同电脑版，默认同 Fork）：Ctrl+1、Ctrl+2、Ctrl+0 换页，获取、拉取、推送、贮藏、新建分支
  useKey("page.changes", () => go(gitUrl(path, "/changes")));
  useKey("page.history", () => go(gitUrl(path, "/log")));
  useKey("page.head", () => (now?.head ? go(gitUrl(path, `/commit/${now.head}`)) : false));
  useKey("git.fetch", () => (off ? false : fetch()));
  useKey("git.pull", () => (off ? false : void pull()));
  useKey("git.push", () => (off ? false : void push()));
  useKey("git.stash", () => (off ? false : void stashPush()));
  useKey("git.branch", () => (off ? false : newBranchHere()));
  const hasChanges = (now?.changes ?? 0) > 0;
  const toggleOutput = () => (outputOpen.value = outputOpen.value ? null : { repo: path });
  // 顶栏右边窄于 760 时四个按钮只留图标（同电脑版 LABELS_MIN），窄于 480 时合并请求的小牌也只留图标
  const bar = useRef<HTMLDivElement>(null);
  const [bare, setBare] = useState(false);
  const [tight, setTight] = useState(false);
  useLayoutEffect(() => {
    const el = bar.current;
    if (!el) return;
    const watch = new ResizeObserver(() => {
      const { width } = el.getBoundingClientRect();
      setBare(width < 760);
      setTight(width < 480);
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  useFetchClock();
  const brief = fetchBrief(path);
  // F5：重读仓库（同电脑版「刷新」）
  useKey("refresh", () => refreshRepo());
  const newSession = () => go(`/new?dir=${encodeURIComponent(path)}`);
  const fetchMenu = (): MenuEntry[] => [
    { text: t("获取全部远程"), run: () => fetch() },
    { text: t("获取，并清理远程已删除的分支（--prune）"), run: () => fetch({ prune: true }) },
    // 当前分支的上游、选一个远程（只有一个远程时和「获取全部」一样，不列）
    upstreamRemote()
      ? { text: tf("获取当前分支的上游（{remote}）", { remote: upstreamRemote()! }), run: () => fetch({ remote: upstreamRemote()! }) }
      : { text: t("获取当前分支的上游"), disabled: true },
    ...((refs.value?.remotes.length ?? 0) > 1
      ? [{ sep: true } as MenuEntry, ...refs.value!.remotes.map((one) => ({ text: tf("从 {remote} 获取", { remote: one.name }), run: () => fetch({ remote: one.name }) }))]
      : []),
  ];
  const pullMenu = (): MenuEntry[] => [
    { text: t("拉取"), run: () => void pull() },
    { text: t("拉取并变基（--rebase）"), run: () => void pull("rebase") },
    { text: t("仅快进（--ff-only）"), run: () => void pull("ff_only") },
    { sep: true },
    { text: t("拉取前自动贮藏本地修改"), on: pullAutostash.value, run: () => setPullAutostash(!pullAutostash.value) },
  ];
  const pushMenu = (): MenuEntry[] => [
    { text: t("推送"), run: () => void push() },
    { text: t("推送并设置上游…"), run: pushSetUpstream },
    { text: t("强制推送（--force-with-lease）…"), run: () => void forcePush() },
    { sep: true },
    { text: t("推送所有标签（--tags）"), run: () => void pushTags() },
    { sep: true },
    {
      text: t("查看上次推送的输出"),
      disabled: !lastPush(path),
      run: () => (outputOpen.value = { repo: path, op: lastPush(path)! }),
    },
  ];
  const stashesMenu = (): MenuEntry[] => [
    { text: t("贮藏…"), disabled: !hasChanges, run: () => void stashPush() },
    // 按暂存状态贮藏；没有已暂存的改动时和普通贮藏一样，不列
    ...((changes.value?.staged_total ?? 0) > 0
      ? [
          {
            text: t("仅贮藏已暂存的改动…"),
            disabled: !stagedStashOk(),
            trail: stagedStashOk() ? undefined : t("需要 git 2.35"),
            run: () => void stashMode("staged"),
          } as MenuEntry,
          { text: t("贮藏并保留已暂存改动…"), run: () => void stashMode("keep_index") } as MenuEntry,
        ]
      : []),
    ...(stashes.length > 0 ? [{ text: t("弹出最近的贮藏…"), run: () => void stashPop(stashes[0], true) } as MenuEntry] : []),
  ];
  /** 「⋯」（同电脑版 head_menu）：刷新、详情，在别处打开，补丁、整理、清理、作者，活动、新窗口、路径、改名 */
  const moreMenu = (): MenuEntry[] => {
    const count = runningIn(path);
    const web = webMenu().slice(1);
    // 子仓库、工作树不在仓库列表里：不能改显示名
    const listed = repos.value.find((one) => one.path === path);
    return [
      // 窄屏上四个按钮不带小箭头，新建会话的按钮也收在这里
      ...(narrow.value
        ? [
            { text: t("新建会话"), icon: "squarePen", run: newSession } as MenuEntry,
            ...(plain
              ? []
              : [
                  { text: t("获取"), icon: "refresh", children: fetchMenu() },
                  { text: t("拉取"), icon: "arrowDownToLine", children: pullMenu() },
                  { text: t("推送"), icon: "arrowUpFromLine", children: pushMenu() },
                  { text: t("贮藏"), icon: "stash", children: stashesMenu() },
                ]),
            { sep: true } as MenuEntry,
          ]
        : []),
      { text: t("刷新"), icon: "refresh", trail: hint("refresh") || undefined, run: () => refreshRepo() },
      { text: t("仓库详情"), icon: "info", run: () => (detailsOpen.value = !detailsOpen.value) },
      { sep: true },
      { text: t("在此新建终端"), icon: "term", run: () => startDefault(path) },
      ...(web.length > 0 ? [{ text: t("打开"), icon: "ext", children: web.map((item) => ("sep" in item ? item : { ...item, sub: false })) } as MenuEntry] : []),
      { sep: true },
      ...(plain
        ? []
        : [
            {
              text: t("应用补丁"),
              icon: "filePlus",
              children: [
                { text: t("应用补丁…"), run: pickPatchFile },
                { text: t("从剪贴板应用补丁"), run: () => void applyFromClipboard() },
              ],
            } as MenuEntry,
            { text: t("文件历史…"), icon: "fileClock", disabled: !ready || !now.head, run: () => (pickingFile.value = path) } as MenuEntry,
            { text: t("整理待推送的提交…"), icon: "listOrdered", disabled: !ready || !now.ahead, run: () => openCurate() } as MenuEntry,
            { text: t("清理上游已删除的分支…"), icon: "brushCleaning", disabled: goneBranches().length === 0, run: () => void sweepGone() } as MenuEntry,
            { text: t("设置提交作者…"), icon: "pencil", run: () => void editAuthor() } as MenuEntry,
            { sep: true } as MenuEntry,
          ]),
      { text: t("活动"), icon: "activity", trail: count > 0 ? String(count) : undefined, run: () => (activityOpen.value = { repo: path }) },
      {
        text: t("在新窗口打开"),
        icon: "ext",
        run: () => window.open(gitUrl(path), "_blank", `popup,width=${window.outerWidth},height=${window.outerHeight}`),
      },
      { text: t("复制仓库路径"), icon: "copy", run: () => copy(path) },
      ...(listed
        ? [
            {
              text: t("重命名…"),
              icon: "pencilLine",
              run: () => {
                // 没起过名字（名字就是目录名）的输入框留空
                const name = listed.name ?? "";
                void renameRepo(path, name === (path.split(/[\\/]/).pop() ?? "") ? "" : name);
              },
            } as MenuEntry,
          ]
        : []),
    ];
  };
  const what = doing && tf("正在{op}…", { op: doing.label });
  return (
    <div class="hd ghd" ref={bar}>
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
      {!plain && <BranchPicker onAll={revealBranches} onNew={newBranchHere} />}
      <HeadMark branch={now?.branch ?? ""} bare={tight} />
      {doing ? (
        <span class="gdo">
          <button title={`${doing.progress ? tf("正在{op}：{progress}", { op: doing.label, progress: doing.progress }) : what}\n${t("查看完整输出")}`} onClick={toggleOutput}>
            <i class="spin sm" />
            <span>{what}</span>
          </button>
          {/* 只有联网的操作能取消：中途结束改暂存区的 git 会留下锁文件 */}
          {doing.net && doing.op && (
            <button class="btn sm ghost" onClick={cancelBusy}>
              {t("取消")}
            </button>
          )}
        </span>
      ) : (
        !plain && (
          <>
            <Split
              icon="refresh"
              text={t("获取")}
              enabled={ready}
              bare={bare}
              tip={brief ? [withKeyText(brief.title, hint("git.fetch")), brief.body ?? ""] : [hint("git.fetch"), ""]}
              dot={brief && brief.level !== "fresh" ? brief.level : undefined}
              spin={autoFetching(path)}
              onClick={() => fetch()}
              menu={fetchMenu}
            />
            <Split icon="arrowDownToLine" text={t("拉取")} num={now?.behind} enabled={ready} bare={bare} tip={[hint("git.pull"), ""]} onClick={() => void pull()} menu={pullMenu} />
            <Split icon="arrowUpFromLine" text={t("推送")} num={now?.ahead} enabled={ready} bare={bare} tip={[hint("git.push"), ""]} onClick={() => void push()} menu={pushMenu} />
            <Split
              icon="stash"
              text={t("贮藏")}
              enabled={ready && hasChanges}
              bare={bare}
              tip={hasChanges ? [hint("git.stash"), ""] : [t("没有可贮藏的改动"), ""]}
              onClick={() => void stashPush()}
              menu={stashesMenu}
            />
          </>
        )
      )}
      <span class="sp" />
      <NotesChip path={path} />
      <button class="ib gnew" title={t("在此仓库中新建会话")} onClick={newSession}>
        <Icon name="squarePen" />
      </button>
      <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, moreMenu(), { end: true })}>
        <Icon name="more" />
      </button>
    </div>
  );
}

// ---------- 整页 ----------

/** 主区的占位（同电脑版 render_placeholder）：居中一句，读失败是红字加「重试」。 */
function Holder(props: { text: string; error: boolean }) {
  return (
    <div class="gwait">
      <div class={props.error ? "gw-t err" : "gw-t"}>{props.text}</div>
      {props.error && (
        <button class="btn" onClick={retryRepo}>
          {t("重试")}
        </button>
      )}
    </div>
  );
}

/** 不是仓库的目录（同电脑版 render_not_repo）：说一声，带「初始化仓库」。主目录不给初始化（多半是点错了，整个
 *  主目录变成仓库很难收拾）。 */
function NotRepo(props: { path: string }) {
  return (
    <div class="gwait notrepo">
      <Icon name="folder" />
      <b>{t("此目录不是 Git 仓库")}</b>
      <div class="gw-t">{props.path}</div>
      {!isHome(props.path) && (
        <button class="btn pri" title={t("初始化不影响现有文件")} disabled={initing.value} onClick={() => void initHere()}>
          {initing.value && <i class="spin sm" />}
          {t("初始化仓库")}
        </button>
      )}
    </div>
  );
}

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
  // 连上、读到状态之前（同电脑版 render_git_page）：正在连接、正在重试、正在读取；读失败带「重试」
  const state = link.value;
  const wait = !live
    ? state.phase === "lost" && state.attempt <= 5
      ? tf("正在重试连接 {cx}（{retry}/{total}）…", { cx: hostName(), retry: state.attempt, total: 5 })
      : tf("正在连接 {cx}…", { cx: hostName() })
    : !error && (repoPath.value !== path || !now?.ready)
      ? t("正在读取仓库状态…")
      : null;
  return (
    <>
      {/* 窄屏一次一栏：看着提交时退回提交列表，别的退回左栏 */}
      <GitHead path={path} back={at.commit ? gitUrl(path, "/log") : at.request ? requestUrl(path) : at.child ? gitUrl(path, `/${at.view}`) : "/git"} changes={at.view === "changes"} />
      <OpBanner />
      <ActivityDialog />
      <PatchDialog />
      <FixupDialog />
      {newTreeAsk.value && <NewTreeDialog repo={path} {...newTreeAsk.value} onClose={() => (newTreeAsk.value = null)} />}
      <CreateRequest />
      <CardPop repo={path} />
      {/* 内容区：详情面板浮在它的右上角，在操作横幅下面（同电脑版） */}
      <div class="gbody">
      {live && isPlain(path) ? (
        <NotRepo path={path} />
      ) : error || wait ? (
        <Holder text={error ?? wait ?? ""} error={!!error} />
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
        <WorktreesPane repo={path} child={at.child} />
      ) : at.view === "subrepos" ? (
        <SubreposPane repo={path} child={at.child} />
      ) : at.view === "requests" ? (
        <RequestsPane key={path} repo={path} request={at.request} />
      ) : (
        <ChangesPane />
      )}
      <DetailsCard repo={path} sub={!repos.value.some((one) => one.path === path)} />
      </div>
      <OutputPanel repo={path} />
    </>
  );
}
