// Git 页的外壳：左栏（仓库、本地修改和所有提交、分支树、远程、标签、贮藏）、主区的顶栏（分支、获取、
// 拉取、推送、贮藏），下面是本地修改或提交历史。布局照桌面端。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { ChangesPane, OpBanner } from "./GitChanges";
import { ActivityDialog } from "./ActivityDialog";
import { activityOpen, runningIn } from "./gitActivity";
import { branchWebItems, remoteBranchWebItems, webMenu } from "./gitWeb";
import { HistoryPane } from "./GitLog";
import { BlamePane } from "./GitBlame";
import { compareItems, ComparePane } from "./GitCompare";
import { RecoverPane } from "./RecoverPane";
import { CuratePane } from "./CuratePane";
import { NewTreeDialog, SubreposPane, WorktreesPane } from "./TreesPane";
import { AddRepoButton, AddRepoDialogs } from "./RepoAdd";
import { customItems } from "./gitCustom";
import { entered, findSubrepos, hasTreesItem, leaveChild, newTreeAsk, openSubmodule, subrepos, treeHolding, updateSubmodules, worktrees } from "./gitTrees";
// 待推送的提交、拆分时把改动放回工作区：在 Git 页一直看着
import "./gitCurate";
import { MergePane } from "./MergePane";
import { applyFromClipboard, copyPatch, exportPatch, patchItems, pickPatchFile, type PatchSource } from "./gitPatch";
import { PatchDialog } from "./PatchDialog";
import { FixupDialog } from "./FixupDialog";
import { Avatar } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import {
  busy,
  cancelBusy,
  gitUrl,
  head,
  loadStatuses,
  nameOf,
  openRepo,
  pathOf,
  refs,
  changes,
  refsFilter,
  repoError,
  repoPath,
  repos,
  selected,
  statusOf,
  type Branch,
  type Node,
  type RemoteNode,
  type StashRow,
} from "./gitState";
import {
  checkoutBranch,
  checkoutCommit,
  checkoutRemote,
  currentName,
  deleteBranch,
  deleteRemoteBranch,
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
import { generation, go, link, narrow, tick, type Route } from "./state";
import { autofocus, Item, menu, Popup, type MenuEntry } from "./ui";

type GitRoute = Extract<Route, { page: "git" }>;

const LAST = "kuai.git.repo";

/** 记下正在看的仓库（Git 页、文件页共用）。 */
export function rememberRepo(path: string): void {
  localStorage.setItem(LAST, path);
}

/** 上次看的仓库（路径）；没看过、不在了的是名单里的第一个。 */
export function lastRepo(): string | null {
  const saved = localStorage.getItem(LAST);
  const all = repos.value;
  if (saved && all.some((repo) => repo.path === saved)) return saved;
  return all[0]?.path ?? null;
}

/** 这一页看的是哪个仓库（路径）。 */
function repoOf(at: GitRoute): string | null {
  return at.repo ? pathOf(at.repo) : lastRepo();
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

// ---------- 各种菜单 ----------

function branchMenu(branch: Branch): MenuEntry[] {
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
      { text: tf("合并 {name} 到 {cur}…", { name, cur }), icon: "merge", run: () => void merge(name) },
      { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(name) },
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
  items.push({ sep: true }, { text: t("重命名…"), icon: "pen", run: () => void renameBranch(name) });
  if (!branch.current) {
    items.push({ text: t("删除…"), icon: "trash", danger: true, run: () => void deleteBranch(branch) });
  }
  items.push({ sep: true }, ...compareItems(repoPath.value, { rev: name, kind: "branch" }, !!branch.current));
  items.push(...branchWebItems(name));
  items.push({ sep: true }, { text: t("复制分支名"), icon: "copy", run: () => copy(name) }, ...customItems("branch", { branch: name }));
  return items;
}

function remoteBranchMenu(branch: Branch): MenuEntry[] {
  const cur = currentName();
  const name = branch.name;
  const attached = !!head.value?.branch;
  return [
    { text: t("检出为本地分支"), icon: "check", run: () => void checkoutRemote(name) },
    ...(attached ? [{ text: tf("设为 {cur} 的上游", { cur }), run: () => void setUpstream(name) } as MenuEntry] : []),
    { sep: true },
    { text: tf("合并 {name} 到 {cur}…", { name, cur }), icon: "merge", run: () => void merge(name) },
    { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(name) },
    { sep: true },
    { text: t("删除远程分支…"), icon: "trash", danger: true, run: () => void deleteRemoteBranch(name) },
    { sep: true },
    ...compareItems(repoPath.value, { rev: name, kind: "remote" }),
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
    { text: t("复制远程名称"), icon: "copy", run: () => copy(remote.name) },
    ...(remote.url ? [{ text: t("复制远程地址"), run: () => copy(remote.url!) } as MenuEntry] : []),
  ];
}

function tagMenu(tag: { name: string; target: string }): MenuEntry[] {
  const remotes = refs.value?.remotes ?? [];
  const remote = remotes.find((one) => one.name === "origin")?.name ?? remotes[0]?.name;
  return [
    { text: t("检出此标签（分离 HEAD）"), icon: "check", run: () => void checkoutCommit(tag.name) },
    ...(remote ? [{ text: tf("推送到 {remote}", { remote }), icon: "ul", run: () => void pushTag(tag.name) } as MenuEntry] : []),
    { sep: true },
    { text: t("删除本地标签…"), icon: "trash", danger: true, run: () => void deleteTag(tag.name) },
    { sep: true },
    ...compareItems(repoPath.value, { rev: tag.name, kind: "tag" }),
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

function Tree(props: {
  nodes: Node[];
  depth: number;
  scope: string;
  remote: boolean;
  repo: string;
  shut: (key: string) => boolean;
  toggle: (key: string) => void;
  filtering: boolean;
}) {
  const { nodes, depth, scope, remote, shut, toggle } = props;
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
              <button class="tr" style={{ paddingLeft: `${10 + depth * 16}px` }} onClick={() => toggle(remote ? `open:${key}` : key)}>
                <Icon name={closed ? "right" : "down"} class="cv" />
                <span class="nm">{node.name}</span>
                {closed && <span class="n">{node.count}</span>}
              </button>
              {!closed && <Tree {...props} nodes={node.children ?? []} depth={depth + 1} />}
            </div>
          );
        }
        const items = () => (remote ? remoteBranchMenu(branch) : branchMenu(branch));
        return (
          <button
            key={branch.name}
            class={`tr ${branch.current ? "now" : ""}`}
            style={{ paddingLeft: `${10 + depth * 16}px` }}
            title={branch.upstream ? `${branch.name} → ${branch.upstream}` : branch.name}
            onClick={() => go(gitUrl(props.repo, `/commit/${branch.target}`))}
            onDblClick={() => void (remote ? checkoutRemote(branch.name) : checkoutBranch(branch.name))}
            onContextMenu={(event) => menu(event, items())}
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
}) {
  const closed = props.shut(props.id);
  const items = props.menu;
  return (
    <>
      <button class="gh2" onClick={() => props.toggle(props.id)} onContextMenu={items ? (event) => menu(event, items()) : undefined}>
        <Icon name={closed ? "right" : "down"} />
        {props.title}
        <span class="n">{props.count || ""}</span>
      </button>
      {!closed && props.children}
    </>
  );
}

const WORKSPACE = "kuai.git.workspace";

export function GitSide(props: { at: GitRoute }) {
  const { at } = props;
  const all = repos.value;
  const path = repoOf(at);
  const [shut, toggle] = useFold();
  const [workspace, setWorkspace] = useState(localStorage.getItem(WORKSPACE) ?? "");
  const names = [...new Set(all.map((repo) => repo.workspace).filter(Boolean))];
  const scope = names.includes(workspace) ? workspace : "";
  const shown = scope ? all.filter((repo) => repo.workspace === scope || repo.path === path) : all;
  // 别的仓库的数字：进来时、连上时读一遍，之后隔一会儿读一遍
  const round = generation.value;
  const beat = tick.value;
  useEffect(() => void loadStatuses(), [round, beat, all.length]);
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
  const view = refs.value;
  const now = head.value;
  const filtering = refsFilter.value.trim() !== "";
  const reposShut = shut("repos");
  const row = (repo: { path: string; name: string }) => {
    const status = statusOf(repo.path);
    return (
      <button
        key={repo.path}
        class={`rr ${repo.path === path ? "on" : ""}`}
        title={status?.error ?? repo.path}
        onClick={() => {
          localStorage.setItem(LAST, repo.path);
          go(narrow.value ? "/git" : gitUrl(repo.path));
          if (narrow.value) openRepo(repo.path);
        }}
      >
        <Avatar name={repo.name} kind="repo" />
        <span class="nm">{repo.name}</span>
        {status?.conflicted || status?.op ? <span class="c bad">!</span> : status?.changes ? <span class="c">{status.changes}</span> : null}
        <Tracking ahead={status?.ahead} behind={status?.behind} />
      </button>
    );
  };
  const subs = path && !from ? (subrepos.value[path]?.repos.length ?? 0) : 0;
  const trees = path && view && hasTreesItem(path) ? worktrees().filter((tree) => tree.prunable === undefined).length : 0;
  return (
    <div class="side gside">
      <div class="sbody">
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
        {names.length > 0 && (
          <Popup
            align="left"
            button={(open, pop) => (
              <button class={`ws ${open ? "on" : ""}`} onClick={pop}>
                <Icon name="layers" />
                {scope || t("全部仓库")}
                <Icon name="down" class="cv" />
              </button>
            )}
          >
            {(close) => (
              <>
                {["", ...names].map((name) => (
                  <Item
                    key={name}
                    text={name || t("全部仓库")}
                    on={name === scope}
                    onClick={() => {
                      localStorage.setItem(WORKSPACE, name);
                      setWorkspace(name);
                      close();
                    }}
                  />
                ))}
              </>
            )}
          </Popup>
        )}
        <button class="gh2" onClick={() => toggle("repos")}>
          <Icon name={reposShut ? "right" : "down"} />
          {t("仓库|分组")}
          <span class="n">{shown.length}</span>
          {link.value.phase === "live" && <AddRepoButton workspace={scope} />}
        </button>
        {(reposShut ? shown.filter((repo) => repo.path === path) : shown).map(row)}
        {all.length === 0 && link.value.phase === "live" && <div class="gnone side">{t("此主机暂无仓库")}</div>}
        <AddRepoDialogs />
        {path && (
          <>
            <div class="gsep" />
            <button class={`nr ${at.repo && at.view === "changes" ? "on" : ""}`} onClick={() => go(gitUrl(path))}>
              <Icon name="filePlus" />
              {t("本地修改")}
              <span class="n">{now?.ready && path === repoPath.value ? now.changes || "" : ""}</span>
            </button>
            <button class={`nr ${at.repo && (at.view === "log" || at.view === "file" || at.view === "blame" || at.view === "curate") ? "on" : ""}`} onClick={() => go(gitUrl(path, "/log"))}>
              <Icon name="commit" />
              {t("所有提交")}
            </button>
            <button class={`nr ${at.repo && at.view === "compare" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/compare"))}>
              <Icon name="compare" />
              {t("比较")}
            </button>
            <button class={`nr ${at.repo && at.view === "recover" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/recover"))}>
              <Icon name="undo" />
              {t("找回提交")}
            </button>
            {trees > 0 && (
              <button class={`nr ${at.repo && at.view === "worktrees" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/worktrees"))}>
                <Icon name="layers" />
                {t("工作树")}
                <span class="n">{trees}</span>
              </button>
            )}
            {subs > 0 && (
              <button class={`nr ${at.repo && at.view === "subrepos" ? "on" : ""}`} onClick={() => go(gitUrl(path, "/subrepos"))}>
                <Icon name="folder" />
                {t("子仓库")}
                <span class="n">{subs}</span>
              </button>
            )}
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
            <Section id="branches" title={t("分支|分组")} count={view.branch_total} shut={shut} toggle={toggle}>
              <Tree nodes={view.branches} depth={0} scope="b" remote={false} repo={path} shut={shut} toggle={toggle} filtering={filtering} />
            </Section>
            {view.remotes.length > 0 && (
              <Section id="remotes" title={t("远程|分组")} count={view.remotes.length} shut={shut} toggle={toggle}>
                {view.remotes.map((remote) => {
                  const key = `r:${remote.name}`;
                  const closed = !filtering && shut(key);
                  return (
                    <div key={remote.name}>
                      <button class="tr" title={remote.url} onClick={() => toggle(key)} onContextMenu={(event) => menu(event, remoteMenu(remote))}>
                        <Icon name={closed ? "right" : "down"} class="cv" />
                        <Icon name="cloud" class="c-rm" />
                        <span class="nm">{remote.name}</span>
                      </button>
                      {!closed && (
                        <Tree nodes={remote.children} depth={1} scope={key} remote repo={path} shut={shut} toggle={toggle} filtering={filtering} />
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
                    class="tr"
                    onClick={() => go(gitUrl(path, `/commit/${tag.target}`))}
                    onContextMenu={(event) => menu(event, tagMenu(tag))}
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
                    onClick={(event) => menu(event.currentTarget, stashMenu(stash))}
                    onContextMenu={(event) => menu(event, stashMenu(stash))}
                  >
                    <Icon name="box" class="c-st" />
                    <span class="nm">{stash.title}</span>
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
                      onDblClick={() => void openSubmodule(path, sub)}
                      onContextMenu={(event) => menu(event, items())}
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
  onClick: () => void;
  children: (close: () => void) => ComponentChildren;
}) {
  return (
    <span class="tb2">
      <button disabled={props.disabled} onClick={props.onClick}>
        <Icon name={props.icon} />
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
        <button class={`brb ${open ? "on" : ""}`} title={now?.upstream ? `${now.label} → ${now.upstream}` : now?.label} onClick={toggle}>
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
  const name = nameOf(props.path);
  const stashes = refs.value?.stashes ?? [];
  const off = !now?.ready || !!doing;
  const ahead = now?.ahead ? `↑${now.ahead}` : "";
  const behind = now?.behind ? `↓${now.behind}` : "";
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
      <Avatar name={name} kind="repo" />
      <span class="rp">{name}</span>
      <span class="sl">/</span>
      <BranchPicker />
      <span class="sp" />
      {doing && (
        <span class="busy" title={doing.progress}>
          <i class="spin" />
          <span class="bt">{doing.progress || tf("正在{op}…", { op: doing.label })}</span>
          {doing.net && doing.op && (
            <button class="ib" title={t("取消")} onClick={cancelBusy}>
              <Icon name="x" />
            </button>
          )}
        </span>
      )}
      <Split icon="dn" text={t("获取")} disabled={off} onClick={() => fetch()}>
        {(close) => (
          <>
            <Item text={t("获取全部远程")} onClick={() => (close(), fetch())} />
            <Item text={t("获取，并清理远程已删除的分支（--prune）")} onClick={() => (close(), fetch({ prune: true }))} />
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
          </>
        )}
      </Split>
      <span class="vsep" />
      <Split icon="box" text={t("贮藏")} disabled={off} onClick={() => void stashPush()}>
        {(close) => (
          <>
            <Item text={t("贮藏…")} onClick={() => (close(), void stashPush())} />
            {stashes.length > 0 && (
              <Item text={t("弹出最近的贮藏…")} onClick={() => (close(), void stashPop(stashes[0], true))} />
            )}
          </>
        )}
      </Split>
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

export function GitPage(props: { at: GitRoute }) {
  const { at } = props;
  const path = repoOf(at);
  const round = generation.value;
  const live = link.value.phase === "live";
  // 宽屏上 `/git` 直接到上次看的仓库
  useEffect(() => {
    if (!at.repo && path && !narrow.value) go(gitUrl(path), true);
  }, [at.repo, path, narrow.value]);
  useEffect(() => {
    if (!path || !live) return;
    localStorage.setItem(LAST, path);
    return openRepo(path);
  }, [path, round, live]);
  // 标签页标题
  useEffect(() => {
    if (path) document.title = nameOf(path);
  });
  if (!path) {
    return <div class="empty">{live && repos.value.length === 0 ? t("此主机暂无仓库") : at.repo && live ? tf("仓库不存在：{path}", { path: at.repo }) : ""}</div>;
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
      {error ? (
        <div class="empty">{error}</div>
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
    </>
  );
}
