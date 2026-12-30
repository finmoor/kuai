// 所有提交、文件历史（同电脑版 history/view.rs）：上面提交图和列表（只画看得见的那几行），下面一块面是选中的提交。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { BareDetail, CommitDetail } from "./CommitDetail";
import { CommitPane, type CommitActs, type PaneRow } from "./CommitPane";
import { squash_base } from "./core/fr_web";
import { openInFiles } from "./filesState";
import { openFixup } from "./FixupDialog";
import { checkoutBranch, checkoutCommit, cherryPick, currentName, newBranch, newTag, rebase, reset, revert, stashApply, stashPop } from "./gitActions";
import { compareEnds, compareItems } from "./GitCompare";
import { curateOne, openCurate, pendingCommits } from "./gitCurate";
import { customItems } from "./gitCustom";
import { FileName } from "./GitDiff";
import { Strip } from "./GitCommitDiff";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { stashMenu } from "./GitPage";
import { patchItems } from "./gitPatch";
import { CommitMark, markWidth } from "./GitRequests";
import { busy, changes, current, gitUrl, head, refs, reloads, repoPath, type StashRow } from "./gitState";
import { bothStamp, when } from "./gitTime";
import { commitWebItems } from "./gitWeb";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { useKey } from "./keys";
import { FilterField, Note } from "./lay";
import { badgeBudget, RefBadges, StashBadge } from "./LogBadges";
import { Graph, graphWidth, lanesIn, laneTone, trunkOf, type GraphCell } from "./LogGraph";
import { LogPage, useLogLayout } from "./LogLayout";
import { commandItems } from "./pluginCommands";
import { connection, generation, go, keyed, narrow } from "./state";
import { confirm, copyText, fail, menu, menuAt, type MenuEntry, reason } from "./ui";

const PAGE = 500;

interface LogRow extends PaneRow {
  stash?: boolean;
  graph: GraphCell;
}

interface Page {
  snapshot: string;
  rows: LogRow[];
  next_cursor?: string;
  lanes: number;
  total?: number;
}

type Scope = "all" | "current";

interface Look {
  scope: Scope;
  first_parent: boolean;
  stashes: boolean;
}

const LOOK = "kuai.git.log";

function savedLook(): Look {
  try {
    const look: Look = { scope: "all", first_parent: false, stashes: true, ...(JSON.parse(localStorage.getItem(LOOK) ?? "{}") as Partial<Look>) };
    return look.scope === "current" ? look : { ...look, scope: "all" };
  } catch {
    return { scope: "all", first_parent: false, stashes: true };
  }
}

/** 提交图怎么看（存在这个浏览器里，各仓库一样；命令面板也能切） */
const lookState = signal<Look>(savedLook());

function saveLook(next: Look): void {
  localStorage.setItem(LOOK, JSON.stringify(next));
  lookState.value = next;
}

/** 命令面板的「提交图：显示贮藏／仅第一父提交」。 */
export function graphOption(key: "stashes" | "first_parent"): boolean {
  return lookState.value[key];
}
export function toggleGraphOption(key: "stashes" | "first_parent"): void {
  saveLook({ ...lookState.value, [key]: !lookState.value[key] });
}

// ---------- 仅显示某个引用、隐藏引用（同电脑版 history.rs 的 Scope::Only、hidden_refs） ----------

/** 「提交列表仅显示此项」：哪个仓库、完整的引用名、显示的名字；不在仓库页、换了仓库不作数 */
export const onlyRef = signal<{ repo: string; full: string; name: string } | null>(null);
/** 提交历史里选着的提交（顶栏「新建分支…」从它建，同电脑版 new_branch_dialog）；不在历史页是 null。 */
export const historyPick = signal<{ repo: string; id: string; subject: string } | null>(null);
const hiddenTick = signal(0);

function hiddenKey(repo: string): string {
  return keyed(`kuai.git.hidden:${repo}`);
}

/** 这个仓库在提交列表里隐藏的引用（完整的名字），按仓库记在这个浏览器里。 */
export function hiddenRefs(repo: string): string[] {
  void hiddenTick.value;
  try {
    return JSON.parse(localStorage.getItem(hiddenKey(repo)) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function setHidden(repo: string, list: string[]): void {
  localStorage.setItem(hiddenKey(repo), JSON.stringify(list));
  hiddenTick.value += 1;
}

/** 左栏分支、远程分支、标签的右键菜单里这两项。`canHide` 为假（当前分支：HEAD 总是列出来的）不列「隐藏」。 */
export function scopeItems(repo: string, full: string, name: string, canHide: boolean): MenuEntry[] {
  const only = onlyRef.value?.repo === repo && onlyRef.value.full === full;
  const hidden = hiddenRefs(repo).includes(full);
  const items: MenuEntry[] = [
    {
      text: t("提交列表仅显示此项"),
      on: only,
      run: () => {
        onlyRef.value = only ? null : { repo, full, name };
        go(gitUrl(repo, "/log"));
      },
    },
  ];
  if (canHide) {
    items.push({
      text: t("在提交列表中隐藏"),
      on: hidden,
      run: () => setHidden(repo, hidden ? hiddenRefs(repo).filter((one) => one !== full) : [...hiddenRefs(repo), full]),
    });
  }
  return items;
}

/** 隐藏名单里显示的名字：去掉 refs/heads/ 这些前缀。 */
function refLabel(full: string): string {
  return full.replace(/^refs\/(heads|remotes|tags)\//, "");
}

/** 搜索框搜什么（同电脑版 `SearchBy`）：说明、作者、哈希在读到的提交里找；别的交给 git 找。 */
type SearchBy = "text" | "path" | "content" | "occurrence";
const SEARCH_BY: SearchBy[] = ["text", "path", "content", "occurrence"];

function byLabel(by: SearchBy): string {
  return { text: t("说明、作者、哈希"), path: t("文件路径"), content: t("改动内容"), occurrence: t("出现次数变化") }[by];
}

function byPlaceholder(by: SearchBy): string {
  return {
    text: t("搜索提交…"),
    path: t("路径关键字 · Enter 搜索"),
    content: t("增删行中的文字 · Enter 搜索"),
    occurrence: t("查找文字出现次数的变化 · Enter 搜索"),
  }[by];
}

/** `web`：在网页查看提交、复制提交链接（[`commitWebItems`]）。 */
export function commitMenu(row: PaneRow, web: MenuEntry[] = [], marked?: string): MenuEntry[] {
  const cur = currentName();
  const merge = row.parents.length > 1;
  const locals = (row.refs ?? []).filter((label) => label.kind === "local");
  const items: MenuEntry[] = locals.map((label) => ({
    text: tf("切换到 {branch}", { branch: label.name }),
    run: () => void checkoutBranch(label.name),
  }));
  const isHead = head.value?.head === row.id;
  // 同电脑版 commit_menu：HEAD 上不列挑拣、变基、整理此后的、与 HEAD 比较；重置、整理此提交是子菜单
  items.push(
    { text: t("检出此提交（分离 HEAD）"), run: () => void checkoutCommit(row.id) },
    { sep: true },
    { text: t("在此新建分支…"), run: () => void newBranch(row.id, row.subject) },
    { text: t("在此新建标签…"), run: () => void newTag(row.id, row.subject) },
    { sep: true },
  );
  if (!isHead) items.push({ text: tf("挑拣到 {cur}（cherry-pick）", { cur }), run: () => void cherryPick([row.id], merge) });
  items.push(
    { text: t("还原此提交（revert）"), run: () => void revert([row.id], merge) },
    {
      text: tf("将 {cur} 重置到此提交", { cur }),
      children: [
        // 在 HEAD 上 soft 什么都不改，不列
        ...(isHead
          ? [{ text: t("取消全部暂存，改动保留在工作区（mixed）…"), run: () => void reset(row.id, "mixed") } as MenuEntry]
          : [
              { text: t("保留改动并暂存（soft）…"), run: () => void reset(row.id, "soft") } as MenuEntry,
              { text: t("保留改动，不暂存（mixed）…"), run: () => void reset(row.id, "mixed") } as MenuEntry,
            ]),
        { sep: true },
        { text: t("丢弃所有改动（hard）…"), run: () => void reset(row.id, "hard") },
      ],
    },
  );
  if (!isHead) {
    items.push(
      { text: tf("将 {cur} 变基到此提交…", { cur }), run: () => void rebase(row.id, row.id.slice(0, 7)) },
      { text: t("整理此后的提交…"), run: () => openCurate(row.id) },
    );
  }
  // 待推送的提交：只改这一个。都进整理视图（这一行先设好），在那里确认；合并、变基停在一半时不列
  const staged = (changes.value?.staged_total ?? 0) > 0;
  if (pendingCommits.value.ahead.has(row.id) && !merge && !head.value?.op) {
    items.push({
      text: t("整理此提交"),
      children: [
        { text: t("修改说明…"), run: () => curateOne(row.id, "reword") },
        { text: t("停下修改…"), run: () => curateOne(row.id, "edit") },
        { text: t("拆分…"), run: () => curateOne(row.id, "split") },
        { sep: true },
        { text: t("并入上一个提交…"), run: () => curateOne(row.id, "fixup") },
        { text: t("丢弃此提交…"), run: () => curateOne(row.id, "drop") },
      ],
    });
  }
  if (staged && !merge) items.push({ text: t("将暂存改动并入此提交…"), run: () => void openFixup(row.id) });
  const compare = compareItems(repoPath.value, { rev: row.id, kind: "commit" });
  const repo = repoPath.value;
  items.push(
    { sep: true },
    ...(isHead ? compare.slice(1) : compare),
    ...(marked && marked !== row.id
      ? [
          {
            text: tf("与提交 {id} 比较", { id: marked.slice(0, 8) }),
            run: () => compareEnds(repo, { rev: marked, kind: "commit" }, { rev: row.id, kind: "commit" }),
          } as MenuEntry,
        ]
      : []),
    { sep: true },
    { text: t("复制哈希"), run: () => void copyText(row.id) },
    { text: t("复制说明"), run: () => void copyText(row.subject) },
    ...patchItems({ kind: "commits", ids: [row.id] }),
    ...(web.length > 0 ? [{ sep: true } as MenuEntry, ...web] : []),
    ...customItems("commit", { sha: row.id }),
    ...commandItems({ kind: "commit", path: repo, commit: row.id }),
  );
  return items;
}

// ---------- 多选 ----------

/** 能不能把选中的压缩成一个；能的话是整理的起点（最旧的那个的父提交）。 */
function squashOf(picked: LogRow[]): { base?: string; error?: string } {
  return JSON.parse(squash_base(JSON.stringify(picked.map((one) => [one.id, one.parents])))) as { base?: string; error?: string };
}

/** 比较这两个提交：旧的当基准。 */
function compareTwo(path: string, picked: LogRow[]): void {
  compareEnds(path, { rev: picked[1].id, kind: "commit" }, { rev: picked[0].id, kind: "commit" });
}

/** 挑拣选中的提交到当前分支：从旧到新；合并提交相对第一个父提交，和界面上显示的改动一致。 */
async function pickMany(picked: LogRow[], clear: () => void): Promise<void> {
  await cherryPick(
    picked.map((one) => one.id).reverse(),
    picked.some((one) => one.parents.length > 1),
  );
  clear();
}

/** 还原选中的提交：从新到旧，各生成一个还原提交。 */
async function revertMany(picked: LogRow[], clear: () => void): Promise<void> {
  const count = picked.length;
  const ok = await confirm({
    title: tf("还原 {count} 个提交？", { count }),
    body: tf("将为 {count} 个提交各创建一个还原提交，顺序从新到旧。", { count }),
    action: t("还原"),
  });
  if (!ok) return;
  await revert(
    picked.map((one) => one.id),
    picked.some((one) => one.parents.length > 1),
  );
  clear();
}

/** 压缩选中的提交：打开整理提交，最旧的保留，其余的预先设成并入下方提交。 */
function squashMany(picked: LogRow[]): void {
  const squash = squashOf(picked);
  if (!squash.base) return fail(squash.error ?? "");
  openCurate(squash.base, { squash: picked.slice(0, -1).map((one) => one.id) });
}

/** 多选着时的右键菜单。 */
function multiItems(path: string, picked: LogRow[], clear: () => void): MenuEntry[] {
  const count = picked.length;
  const ids = picked.map((one) => one.id);
  const items: MenuEntry[] = [];
  if (count === 2) items.push({ text: t("比较这两个提交"), run: () => compareTwo(path, picked) }, { sep: true });
  items.push(
    { text: tf("挑拣 {count} 个提交到当前分支", { count }), disabled: !head.value?.branch, run: () => void pickMany(picked, clear) },
    { text: tf("还原 {count} 个提交…", { count }), run: () => void revertMany(picked, clear) },
    { text: tf("压缩 {count} 个提交为一个…", { count }), disabled: !squashOf(picked).base, run: () => squashMany(picked) },
    { sep: true },
    { text: t("复制哈希"), run: () => void copyText(ids.join("\n")) },
    ...patchItems({ kind: "commits", ids }),
  );
  return items;
}

/** 多选着提交时，详情换成这个：选了哪些、能做什么。 */
function MultiPanel(props: { path: string; picked: LogRow[]; clear: () => void }) {
  const { path, picked, clear } = props;
  const count = picked.length;
  const working = !!busy.value;
  const squash = squashOf(picked);
  const more = Math.max(0, count - 12);
  const body = (
    <>
      <div class="mp-hd">
        <b>{tf("已选 {count} 个提交", { count })}</b>
        <span>{t("Ctrl+点击增减，Shift+点击连选，Esc 取消多选")}</span>
      </div>
      <div class="cp-acts">
        {count === 2 && (
          <button class="btn sm" onClick={() => compareTwo(path, picked)}>
            {t("比较这两个提交")}
          </button>
        )}
        <button class="btn sm" title={t("按从旧到新的顺序")} disabled={working || !head.value?.branch} onClick={() => void pickMany(picked, clear)}>
          {t("挑拣到当前分支")}
        </button>
        <button class="btn sm" title={t("从新到旧，各创建一个还原提交")} disabled={working} onClick={() => void revertMany(picked, clear)}>
          {t("还原…")}
        </button>
        <button
          class="btn sm"
          title={squash.base ? t("其余提交将并入最早的提交，可在「整理提交」中调整") : squash.error}
          disabled={working || !squash.base}
          onClick={() => squashMany(picked)}
        >
          {t("压缩为一个…")}
        </button>
        <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, multiItems(path, picked, clear), { end: true })}>
          <Icon name="more" />
        </button>
      </div>
      <div class="mp-list">
        {picked.slice(0, 12).map((one) => (
          <div key={one.id} class="mp-row">
            <span class="id">{one.id.slice(0, 8)}</span>
            <span class="tx">{one.subject}</span>
          </div>
        ))}
        {more > 0 && <div class="mu">{tf("另有 {more} 个", { more })}</div>}
      </div>
    </>
  );
  if (narrow.value) return <section class="ly-sheet mpane">{body}</section>;
  return (
    <BareDetail>
      <div class="mpane">{body}</div>
    </BareDetail>
  );
}

// ---------- 选中的提交能做的 ----------

const stashOf = (id: string): StashRow | undefined => refs.value?.stashes.find((one) => one.target === id);

/** 不看列表里有没有它的菜单（找回提交、列表外的提交，同电脑版 menus.rs 的 object_menu）：比较、检出、打标签、重置、
 *  复制。 */
export function objectMenu(id: string, subject: string): MenuEntry[] {
  const repo = repoPath.value;
  const cur = currentName();
  return [
    { text: t("与 HEAD 比较"), run: () => compareEnds(repo, { rev: id, kind: "commit" }, { rev: "HEAD", kind: "head" }) },
    { text: t("与本地修改比较"), run: () => compareEnds(repo, { rev: id, kind: "commit" }, { worktree: true }) },
    { sep: true },
    { text: t("检出此提交（分离 HEAD）"), run: () => void checkoutCommit(id) },
    { text: t("在此新建标签…"), run: () => void newTag(id, subject) },
    {
      text: tf("将 {cur} 重置到此提交", { cur }),
      children: [
        { text: t("保留改动并暂存（soft）…"), run: () => void reset(id, "soft") },
        { text: t("保留改动，不暂存（mixed）…"), run: () => void reset(id, "mixed") },
        { sep: true },
        { text: t("丢弃所有改动（hard）…"), run: () => void reset(id, "hard") },
      ],
    },
    { sep: true },
    { text: t("复制哈希"), run: () => void copyText(id) },
    { text: t("复制说明"), run: () => void copyText(subject) },
  ];
}

/** 说明下面的几个按钮和「⋯」。`mine`：在当前分支上；`listed`：列表里有它。 */
function actsOf(row: PaneRow, mine: boolean, listed: boolean): CommitActs {
  const stash = stashOf(row.id);
  if (stash) {
    return {
      buttons: [
        { text: t("应用"), run: () => void stashApply(stash) },
        { text: t("弹出"), run: () => void stashPop(stash) },
      ],
      menu: () => stashMenu(stash),
    };
  }
  const merge = row.parents.length > 1;
  const branch = { text: t("新建分支…"), run: () => void newBranch(row.id, row.subject) };
  return {
    buttons: mine
      ? [branch, { text: t("还原"), run: () => void revert([row.id], merge) }]
      : [{ text: tf("挑拣到 {cur}", { cur: currentName() }), run: () => void cherryPick([row.id], merge) }, branch],
    menu: () => (listed ? commitWebItems(row.id).then((web) => commitMenu(row, web)) : objectMenu(row.id, row.subject)),
  };
}

// ---------- 整页 ----------

/** 列表这么宽时，一行里写哪几样（同电脑版 `Columns`）。`marks`：标着待推送、待拉取。 */
function columnsOf(width: number, lanes: number, marks: boolean) {
  const tight = width < 480;
  const inner = width - 32;
  const drawn = lanesIn(lanes, inner * (tight ? 0.25 : 0.36));
  const [author, sha] = [tight ? 0 : width >= 900 ? 110 : 72, width >= 700];
  const subject = inner - graphWidth(drawn) - 20 - 92 - (author ? author + 10 : 0) - (sha ? 72 : 0) - (marks ? 24 : 0);
  return { lanes: drawn, author, sha, budget: badgeBudget(subject) };
}

/** 所有提交；`file` 给了是文件历史（只列改了它的提交）。 */
export function HistoryPane(props: { path: string; commit?: string; file?: string }) {
  const { path, file } = props;
  const phone = narrow.value;
  /** 一行多高 */
  const high = phone ? 44 : 34;
  const at = useLogLayout();
  const look = lookState.value;
  const [rows, setRows] = useState<LogRow[]>([]);
  const [lanes, setLanes] = useState(1);
  const [total, setTotal] = useState<number | undefined>(undefined);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [needle, setNeedle] = useState("");
  // Ctrl+F 到搜索框（焦点在改动里时归改动里的查找）
  const searchBox = useRef<HTMLInputElement>(null);
  useKey("git.find", () => {
    if (document.activeElement?.closest(".dcard, .cdet.finds") || !searchBox.current) return false;
    searchBox.current.focus();
    searchBox.current.select();
  });
  const [matches, setMatches] = useState<number[] | null>(null);
  const [by, setBy] = useState<SearchBy>("text");
  // 交给 git 找的：按回车时的字
  const [found, setFound] = useState("");
  const [finding, setFinding] = useState(false);
  /** 第几次问主机匹配：输入变了，之前问的回来也不用 */
  const findTurn = useRef(0);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(400);
  /** 多选着的提交（两个以上才算） */
  const [multi, setMulti] = useState<string[]>([]);
  /** 网址里的提交不在列表里 */
  const [stray, setStray] = useState<string | null>(null);
  /** 上一个在列表里、选中着的提交；它从列表里没了，选中就撤掉（同电脑版 clear_commit_selection） */
  const listed = useRef("");
  const cleared = useRef(false);
  const box = useRef<HTMLDivElement>(null);
  const cursor = useRef<string | undefined>(undefined);
  /** 读到的行数（`rows` 要等重画才变，接着读的时候看这个） */
  const count = useRef(0);
  const round = useRef(0);
  const now = head.value;
  const conn = generation.value;
  /** 没选中提交、选中一个提交的地址 */
  const home = file ? fileHistoryUrl(path, file) : gitUrl(path, "/log");
  const urlOf = (id: string) => (file ? fileHistoryUrl(path, file, id) : gitUrl(path, `/commit/${id}`));

  const view = useMemo(() => {
    const only = onlyRef.value?.repo === path ? onlyRef.value : null;
    const refs = only
      ? [only.full]
      : look.scope === "current"
        ? ["HEAD", ...(now?.upstream ? [`refs/remotes/${now.upstream}`] : [])]
        : undefined;
    // 隐藏只在列全部分支时起作用
    const hidden = !refs ? hiddenRefs(path) : [];
    // 文件历史、交给 git 找的连成一条线来画，提交图的显示选项不管它们
    const find = !file && by !== "text" && !!found;
    const plain = !file && !find;
    return {
      ...(refs ? { refs } : {}),
      ...(hidden.length > 0 ? { hidden } : {}),
      ...(plain && look.first_parent ? { first_parent: true } : {}),
      ...(plain && look.stashes && look.scope === "all" ? { stashes: true } : {}),
      ...(file ? { file } : {}),
      ...(find ? { find: { by, text: found } } : {}),
    };
  }, [look, now?.upstream, file, by, found, onlyRef.value, hiddenTick.value, path]);

  /** 读一页接在后面；`reset` 是从头读（读到和原来一样多）。 */
  const load = async (reset: boolean, least = PAGE): Promise<void> => {
    const live = connection();
    const mine = current();
    if (!live || !mine) return;
    const turn = reset ? ++round.current : round.current;
    if (!reset && !cursor.current) return;
    setLoading(true);
    try {
      const page = await live.call("repo.log", {
        repo: path,
        view,
        ...(reset ? {} : { cursor: cursor.current }),
        limit: Math.min(Math.max(least, PAGE), 5000),
      });
      if (turn !== round.current) return;
      const got = JSON.parse(mine.log_page(JSON.stringify(page))) as Page;
      cursor.current = got.next_cursor;
      count.current = reset ? got.rows.length : count.current + got.rows.length;
      setRows((old) => (reset ? got.rows : [...old, ...got.rows]));
      setLanes(got.lanes);
      setTotal(got.total);
      setError(null);
    } catch (err) {
      if (turn !== round.current) return;
      // 快照过期了（历史变了）：从头读
      if ((err as { code?: string }).code === "conflict" && !reset) return load(true, least);
      setError(tf("读取提交历史失败：{err}", { err: reason(err) }));
    } finally {
      if (turn === round.current) setLoading(false);
    }
  };

  /** 读到第 `index` 行：一次最多读 5000 个，不够接着读。 */
  const loadTo = async (index: number): Promise<void> => {
    while (count.current <= index && cursor.current) {
      const before = count.current;
      await load(false, index - before + 50);
      if (count.current === before) return;
    }
  };

  // 换了列表：多选不留着
  useEffect(() => setMulti([]), [JSON.stringify(view), path]);
  // 历史变了（提交、拉取、分支动了、贮藏变了）、换了看法：从头读，读到和原来一样多
  const history = now?.ready ? `${now.history}|${look.stashes ? now.stash : ""}` : null;
  const viewKey = JSON.stringify(view);
  useEffect(() => {
    if (history === null) return;
    setMatches(null);
    void load(true, rows.length);
  }, [history, viewKey, conn, path, reloads.value]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setHeight(el.clientHeight);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  const selected = props.commit ? rows.findIndex((row) => row.id === props.commit || row.id.startsWith(props.commit!)) : -1;

  const reveal = (index: number) => {
    const el = box.current;
    if (!el) return;
    const at = index * high;
    if (at < el.scrollTop) el.scrollTop = at;
    else if (at + high > el.scrollTop + el.clientHeight) el.scrollTop = at + high - el.clientHeight;
  };

  // 网址里的提交还没读到：问它在第几行，读到那里
  useEffect(() => {
    setStray(null);
    if (!props.commit || selected >= 0 || rows.length === 0 || loading) return;
    const live = connection();
    if (!live) return;
    let gone = false;
    void live
      .call<{ row: number | null }>("repo.log.find", { repo: path, view, text: props.commit, by_id: true })
      .then(async (found) => {
        if (gone) return;
        if (found.row === null) {
          if (!listed.current.startsWith(props.commit!)) return setStray(props.commit!);
          cleared.current = true;
          return go(home, true);
        }
        if (found.row >= rows.length) await loadTo(found.row);
      })
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [props.commit, selected, rows.length === 0]);
  // 宽屏上没指着哪个提交：选中 HEAD，列表里没有 HEAD 选第一条（同电脑版，一进来就有详情）
  useEffect(() => {
    if (loading) cleared.current = false;
    if (props.commit || phone || rows.length === 0 || loading || cleared.current) return;
    const tip = now?.head;
    const at = tip ? rows.find((row) => row.id === tip || tip.startsWith(row.id)) : undefined;
    const first = (at ?? rows[0]).id;
    go(urlOf(first), true);
  }, [props.commit, rows.length === 0, loading, phone]);
  // 选中的提交滚进看得见的地方（点分支、搜索跳过去时）
  useEffect(() => {
    if (selected >= 0) reveal(selected);
  }, [selected, props.commit]);
  // 用按键、「下一个提交」走到快读完的地方（列表可能没露着，滚不动）：接着读
  useEffect(() => {
    if (selected >= rows.length - 60 && !loading && cursor.current) void load(false);
  }, [selected]);

  const pick = (row: LogRow) => go(urlOf(row.id), !!props.commit);
  const jump = async (index: number) => {
    if (index >= rows.length) await loadTo(index);
    setMulti([]);
    setRows((old) => {
      const row = old[index];
      if (row) queueMicrotask(() => pick(row));
      return old;
    });
  };

  /** 问主机整份历史里哪几行匹配（说明、作者、哈希）。 */
  const findAll = async (text: string): Promise<number[] | null> => {
    const live = connection();
    if (!live) return null;
    const turn = ++findTurn.current;
    setFinding(true);
    try {
      const got = await live.call<{ rows?: number[] }>("repo.log.find", { repo: path, view, text, all: true });
      if (turn !== findTurn.current) return null;
      const list = got.rows ?? [];
      setMatches(list);
      return list;
    } catch (err) {
      if (turn === findTurn.current) setError(reason(err));
      return null;
    } finally {
      if (turn === findTurn.current) setFinding(false);
    }
  };

  // 说明、作者、哈希边输边查，停一下再问（整份历史，没读到的也算）
  const textSearch = by === "text" || !!file;
  useEffect(() => {
    const text = needle.trim();
    if (!textSearch || !text) {
      findTurn.current += 1;
      setFinding(false);
      return;
    }
    const timer = window.setTimeout(() => void findAll(text), 250);
    return () => window.clearTimeout(timer);
  }, [needle, textSearch, viewKey, history]);

  const search = async (backward: boolean) => {
    const text = needle.trim();
    if (!textSearch) {
      setFound(text);
      return;
    }
    if (!text) {
      setMatches(null);
      return;
    }
    const list = matches ?? (await findAll(text));
    if (!list || list.length === 0) return;
    const from = selected;
    // 选着的不是匹配项：回车跳到第一项
    const next = !list.includes(from) && !backward
      ? list[0]
      : backward
        ? [...list].reverse().find((row) => row < from) ?? list[list.length - 1]
        : list.find((row) => row > from) ?? list[0];
    await jump(next);
  };

  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape" && multi.length > 0) {
      event.preventDefault();
      setMulti([]);
      return;
    }
    // Esc：手机宽上退回列表（宽屏一直选着一个，同电脑版）
    if (event.key === "Escape" && props.commit && phone) {
      event.preventDefault();
      go(home, true);
      return;
    }
    const mod = event.ctrlKey || event.metaKey;
    if (event.key === "c" && mod && !event.shiftKey && !event.altKey) {
      // Ctrl+C：复制选中提交的哈希（多选着的一行一个）
      const ids = picked.length >= 2 ? picked.map((one) => one.id) : row && !row.stash ? [row.id] : [];
      if (ids.length === 0 || getSelection()?.toString()) return;
      event.preventDefault();
      void copyText(ids.join("\n"));
      return;
    }
    if (rows.length === 0) return;
    const at = selected < 0 ? null : selected;
    const step: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: 15, PageUp: -15 };
    const next =
      event.key === "Home" ? 0 : event.key === "End" ? rows.length - 1 : event.key in step ? (at === null ? 0 : Math.max(0, Math.min(rows.length - 1, at + step[event.key]))) : null;
    if (next === null) return;
    event.preventDefault();
    setMulti([]);
    if (next !== at && rows[next]) pick(rows[next]);
  };

  const row = rows[selected] as LogRow | undefined;
  if (row) listed.current = row.id;
  useEffect(() => {
    historyPick.value = row && !row.stash && !file ? { repo: path, id: row.id, subject: row.subject } : null;
    return () => void (historyPick.value = null);
  }, [row?.id, path, file]);
  /** 右边看的：列表里选中的；列表里没有的贮藏、提交（从左栏、别的页点过来，同电脑版 show_object）。 */
  const stash = props.commit && !row ? refs.value?.stashes.find((one) => one.target.startsWith(props.commit!)) : undefined;
  const shown: PaneRow | undefined =
    row ??
    (stash
      ? { id: stash.target, parents: [], author: "", time: stash.time, subject: stash.message }
      : stray && stray === props.commit && stray.length >= 40
        ? { id: stray, parents: [], author: "", time: 0, subject: "" }
        : undefined);
  const multiSet = new Set(multi.length >= 2 ? multi : []);
  /** 多选着的，按列表的顺序（新的在前） */
  const picked = multiSet.size >= 2 ? rows.filter((one) => multiSet.has(one.id)) : [];
  /** 点一行：Ctrl 加点击加减，Shift 加点击从选中的那个连到它，别的是单选。 */
  const press = (event: MouseEvent, one: LogRow, index: number) => {
    if (one.stash || file) {
      setMulti([]);
      return pick(one);
    }
    if (event.ctrlKey || event.metaKey) {
      // 原来只选了一个的，那一个也算进来
      const start = multi.length >= 2 ? multi : row && !row.stash ? [row.id] : [];
      const next = start.includes(one.id) ? start.filter((id) => id !== one.id) : [...start, one.id];
      if (next.length < 2) {
        // 只剩一个：回到普通的单选，选它
        setMulti([]);
        return pick(rows.find((other) => other.id === next[0]) ?? one);
      }
      setMulti(next);
      // 去掉的是主选中的那个：换成多选里最后点的，高亮、详情和批量操作说的是同一批
      if (!row || !next.includes(row.id)) {
        const last = rows.find((other) => other.id === next[next.length - 1]);
        if (last) pick(last);
      }
      return;
    }
    if (event.shiftKey && selected >= 0) {
      const [low, high] = selected <= index ? [selected, index] : [index, selected];
      const ids = rows.slice(low, high + 1).filter((other) => !other.stash).map((other) => other.id);
      if (ids.length >= 2) return setMulti(ids);
    }
    setMulti([]);
    pick(one);
  };
  const pend = pendingCommits.value;
  const marks = pend.ahead.size + pend.behind.size > 0;
  const trunk = useMemo(() => trunkOf(rows, now?.head ?? undefined), [rows, now?.head]);
  const cols = columnsOf(at.main, lanes, marks);
  /** 藏起来的引用：只在列全部分支时不画它们的小牌 */
  const hidden = !(onlyRef.value?.repo === path) && look.scope === "all" ? hiddenRefs(path) : [];
  const searching = textSearch && !!needle.trim() && !!matches;
  const marked = useMemo(() => new Set(matches ?? []), [matches]);
  const first = Math.max(0, Math.floor(top / high) - 15);
  const last = Math.min(rows.length, Math.ceil((top + height) / high) + 15);
  const drawRow = (one: LogRow, index: number) => {
    const way = !marks
      ? null
      : pend.ahead.has(one.id)
        ? (["up", t("待推送：上游分支不含此提交")] as const)
        : pend.behind.has(one.id)
          ? (["dn", t("待拉取：当前分支不含此提交")] as const)
          : null;
    return (
      <div
        key={one.id + (one.stash ? "s" : "")}
        class={`lg-row ${index === selected || multiSet.has(one.id) ? "on" : ""} ${searching && !marked.has(index) ? "miss" : ""} ${one.stash ? "st" : ""}`}
        style={{ top: `${index * high}px` }}
        onClick={(event) => press(event, one, index)}
        onContextMenu={(event) => {
          if (multiSet.has(one.id)) return menu(event, multiItems(path, picked, () => setMulti([])));
          const before = row && !row.stash ? row.id : undefined;
          if (index !== selected || multi.length > 0) {
            setMulti([]);
            // 手机宽上长按只弹菜单，不离开列表
            if (!phone) pick(one);
          }
          const stash = stashOf(one.id);
          if (stash) return menu(event, stashMenu(stash));
          // 提交推送了没有要问主机（「在网页查看提交」没推送的灰着）
          event.preventDefault();
          const [x, y] = [event.clientX, event.clientY];
          void commitWebItems(one.id).then((web) => menuAt(x, y, commitMenu(one, web, before)));
        }}
      >
        <Graph cell={one.graph} trunk={trunk} row={index} lanes={cols.lanes} height={high} square={one.stash} />
        <span class="sj">
          {one.refs && <RefBadges labels={one.refs} budget={cols.budget - (one.stash ? 0 : markWidth(one.id))} hidden={hidden} tone={trunk.on[index] ? "t" : laneTone(one.graph.color)} />}
          {one.stash ? <StashBadge /> : <CommitMark id={one.id} />}
          <span class="tx" title={one.subject}>
            {one.subject}
          </span>
        </span>
        {way && (
          <span class="way" title={way[1]}>
            <Icon name={way[0]} />
          </span>
        )}
        {cols.author > 0 && (
          <span class="au" style={{ width: `${cols.author}px` }}>
            {one.author}
          </span>
        )}
        {cols.sha && <span class="id">{one.id.slice(0, 8)}</span>}
        <span class="tm" title={bothStamp(one.time)}>
          {when(one.time)}
        </span>
      </div>
    );
  };
  const more = !!cursor.current;
  const foot = more
    ? loading
      ? tf("前 {n} 个提交 · 正在加载…", { n: rows.length })
      : tf("前 {n} 个提交", { n: rows.length })
    : tf("{n} 个提交", { n: total ?? rows.length }) + (loading ? t(" · 正在刷新…") : "");
  const list = (
    <div
      class="lg-rows"
      ref={box}
      tabIndex={0}
      onScroll={(event) => {
        const el = event.currentTarget;
        setTop(el.scrollTop);
        // 快到底了：接着读下一页
        if (!loading && cursor.current && el.scrollTop + el.clientHeight > (rows.length - 60) * high) void load(false);
      }}
      onKeyDown={keys}
    >
      {error ? (
        <Note text={error} bad />
      ) : rows.length === 0 ? (
        <Note text={loading || !now?.ready ? t("正在读取提交历史…") : t("暂无提交")} />
      ) : (
        <div style={{ height: `${(rows.length + 1) * high}px`, position: "relative" }}>
          {rows.slice(first, last).map((one, offset) => drawRow(one, first + offset))}
          <div class="lg-foot" style={{ top: `${rows.length * high}px` }}>
            {foot}
          </div>
        </div>
      )}
    </div>
  );
  // 搜索框旁边：找到几项、跳到了第几项
  const pos = matches && selected >= 0 ? matches.indexOf(selected) : -1;
  const hits =
    !textSearch || !needle.trim()
      ? ""
      : finding
        ? t("正在查找…")
        : !matches
          ? ""
          : matches.length === 0
            ? t("没有匹配的提交")
            : pos >= 0
              ? `${pos + 1} / ${matches.length}`
              : tf("{matches} 项匹配", { matches: matches.length });
  const info = !file && by !== "text" ? findInfo(by, needle.trim(), found, rows.length, loading || more, !!error) : "";
  const searchField = (
    <FilterField
      class="lg-find"
      search
      box={searchBox}
      placeholder={byPlaceholder(file ? "text" : by)}
      value={needle}
      onInput={(text) => {
        setNeedle(text);
        setMatches(null);
        if (!text.trim()) setFound("");
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter" && !event.isComposing) void search(event.shiftKey);
        if (event.key === "Escape") {
          setNeedle("");
          setMatches(null);
          setFound("");
        }
      }}
    />
  );
  const hitSteps = hits && (
    <span class="lg-hits">
      <span title={hits}>{hits}</span>
      {!!matches?.length && (
        <>
          <button class="ib" title={t("上一个匹配的提交（Shift+Enter）")} onClick={() => void search(true)}>
            <Icon name="chevUp" />
          </button>
          <button class="ib" title={t("下一个匹配的提交（Enter）")} onClick={() => void search(false)}>
            <Icon name="down" />
          </button>
        </>
      )}
    </span>
  );
  const bar = (
    <>
      <div class={`lg-bar ${file ? "file" : ""}`}>
        {file ? (
          <>
            <PathBar repo={path} file={file} back={() => go(gitUrl(path, "/log"))} />
            {searchField}
            {hitSteps}
          </>
        ) : (
          <>
            {searchField}
            <SearchBy
              by={by}
              bare={at.main < 620}
              pick={(one) => {
                setBy(one);
                setFound("");
                setMatches(null);
              }}
            />
            {hitSteps}
            <span class="sp" />
            <ScopeChip path={path} />
          </>
        )}
      </div>
      {info && <Strip text={info} />}
    </>
  );
  const older = !!file && (selected + 1 < rows.length || more);
  const detail = (one: PaneRow) => ({
    path,
    row: one,
    busy: !!busy.value,
    acts: actsOf(one, !!row && trunk.mine[selected], !!row),
    focus: file,
    older,
    parent: {
      subject: (id: string) => rows.find((other) => other.id === id)?.subject,
      open: (id: string) => go(urlOf(id), true),
    },
  });
  const pane =
    picked.length >= 2 ? (
      <MultiPanel path={path} picked={picked} clear={() => setMulti([])} />
    ) : shown ? (
      phone ? (
        <CommitPane {...detail(shown)} compact={window.innerHeight < 620} />
      ) : (
        <CommitDetail {...detail(shown)} />
      )
    ) : (
      <BareDetail>
        <Note text={rows.length === 0 ? "" : t("选择提交以查看改动")} />
      </BareDetail>
    );
  const step = (by: -1 | 1) => {
    const next = rows[selected + by] as LogRow | undefined;
    if (!next || (selected < 0 && by < 0)) return null;
    return () => {
      setMulti([]);
      pick(next);
    };
  };
  return (
    <LogPage
      at={at}
      bar={bar}
      list={list}
      pane={pane}
      picked={!!shown || picked.length >= 2}
      brief={{
        repo: path,
        row: picked.length >= 2 ? undefined : shown,
        text: picked.length >= 2 ? tf("已选 {count} 个提交", { count: picked.length }) : rows.length === 0 ? "" : t("选择提交以查看改动"),
        focus: file,
        older,
      }}
      step={step}
      keys={keys}
      reveal={() => {
        if (selected >= 0) reveal(selected);
        if (box.current) setTop(box.current.scrollTop);
      }}
    />
  );
}

/** 搜路径、内容、次数时列表上面的一句：按回车、找到几个。 */
function findInfo(by: SearchBy, typed: string, found: string, n: number, reading: boolean, failed: boolean): string {
  if (!typed) return "";
  if (found !== typed) return t("按 Enter 搜索");
  if (failed) return "";
  if (reading) return n === 0 ? t("正在查找…") : tf("{n} 个提交 · 正在查找…", { n });
  const needle = found;
  if (by === "path") return n === 0 ? tf("无提交改动路径含「{needle}」的文件", { needle }) : tf("路径含「{needle}」的文件改动 · {n} 个提交", { needle, n });
  if (by === "content") return n === 0 ? tf("无提交增删含「{needle}」的行", { needle }) : tf("增删含「{needle}」的行 · {n} 个提交", { needle, n });
  return n === 0
    ? tf("无提交改变「{needle}」的出现次数。查找所在行的改动，请用「改动内容」。", { needle })
    : tf("「{needle}」出现次数变化 · {n} 个提交", { needle, n });
}

/** 搜索框右边选「搜什么」的按钮；`bare`：地方不够，只画图标。 */
function SearchBy(props: { by: SearchBy; bare: boolean; pick: (by: SearchBy) => void }) {
  const { by } = props;
  const open = (event: MouseEvent) => menu(event.currentTarget as HTMLElement, SEARCH_BY.map((one) => ({ text: byLabel(one), on: one === by, run: () => props.pick(one) })));
  return (
    <button class={`ly-chip ${by === "text" ? "" : "on"}`} aria-label={byLabel(by)} onClick={open}>
      {props.bare ? (
        <Icon name="listFilter" />
      ) : (
        <>
          <span>{byLabel(by)}</span>
          <Icon name="down" class="cv" />
        </>
      )}
    </button>
  );
}

/** 看哪些提交：哪些分支的、只走主线、画不画贮藏，藏起来的引用。 */
function ScopeChip(props: { path: string }) {
  const { path } = props;
  const look = lookState.value;
  const only = onlyRef.value?.repo === path ? onlyRef.value : null;
  const hidden = hiddenRefs(path);
  const now = head.value;
  const label = only
    ? only.name
    : look.scope === "current"
      ? now?.branch || t("仅当前 HEAD")
      : hidden.length > 0
        ? tf("已隐藏 {n} 个", { n: hidden.length })
        : look.first_parent
          ? t("仅主线")
          : t("所有分支");
  const filtered = !!only || look.scope !== "all" || hidden.length > 0 || look.first_parent;
  const scope = (one: Scope) => {
    onlyRef.value = null;
    saveLook({ ...look, scope: one });
  };
  const open = (event: MouseEvent) =>
    menu(
      event.currentTarget as HTMLElement,
      [
        { text: t("所有分支"), on: !only && look.scope === "all", run: () => scope("all") },
        { text: t("当前分支及其上游"), on: !only && look.scope === "current", run: () => scope("current") },
        ...(only ? [{ text: tf("仅显示 {name}", { name: only.name }), on: true, run: () => undefined }] : []),
        { sep: true },
        { text: t("仅沿第一父提交（主线）"), on: look.first_parent, run: () => toggleGraphOption("first_parent") },
        { text: t("显示贮藏"), on: look.stashes, run: () => toggleGraphOption("stashes") },
        ...(hidden.length > 0
          ? [
              { sep: true } as MenuEntry,
              { text: t("已隐藏（点击取消隐藏）"), head: true } as MenuEntry,
              ...hidden.slice(0, 12).map((full) => ({ text: refLabel(full), run: () => setHidden(path, hidden.filter((one) => one !== full)) })),
              { text: t("全部取消隐藏"), run: () => setHidden(path, []) },
            ]
          : []),
      ],
      { end: true },
    );
  return (
    <button class={`ly-chip ${filtered ? "on" : ""}`} aria-label={label} onClick={open}>
      <Icon name="gitBranch" />
      <span>{label}</span>
      <Icon name="down" class="cv" />
    </button>
  );
}

/** 文件历史、逐行追溯共用的那一行的左边（同电脑版 path_bar）：返回、哪个文件、两页之间换。`versions` 是逐行追溯换版本
 *  的那几个。 */
export function PathBar(props: { repo: string; file: string; back: () => void; versions?: ComponentChildren }) {
  const { repo, file, versions } = props;
  const dir = file.endsWith("/");
  const blame = versions !== undefined;
  return (
    <>
      <button class="ib" title={t("返回")} onClick={props.back}>
        <Icon name="arrowL" />
      </button>
      {dir && <Icon name="folder" class="pb-d" />}
      <FileName path={file} />
      {versions}
      {!dir && (
        <>
          <div class="seg">
            <button class={blame ? "" : "on"} aria-pressed={!blame} onClick={() => blame && go(fileHistoryUrl(repo, file))}>
              {t("文件历史")}
            </button>
            <button class={blame ? "on" : ""} aria-pressed={blame} onClick={() => !blame && go(blameUrl(repo, file))}>
              {t("逐行追溯")}
            </button>
          </div>
          <button class="ib" title={t("在文件页中打开")} onClick={() => openInFiles(repo, file)}>
            <Icon name="files" />
          </button>
        </>
      )}
    </>
  );
}
