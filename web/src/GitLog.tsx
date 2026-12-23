// 所有提交：上面是提交图和列表（只画看得见的那几行），下面是选中提交的说明、文件和改动。
import { signal } from "@preact/signals";
import { customItems } from "./gitCustom";
import { LinkedText } from "./links";
import { commandItems } from "./pluginCommands";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { useKey } from "./keys";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { opensPreview } from "./PreviewDiff";
import { banner, busy, changes, current, gitUrl, head, refs, reloads, repoPath, type Branch, type Node, type RefsView } from "./gitState";
import { openFixup } from "./FixupDialog";
import { checkoutBranch, checkoutCommit, checkoutRemote, cherryPick, currentName, newBranch, newTag, rebase, reset, revert } from "./gitActions";
import { branchMenu, remoteBranchMenu, tagMenu } from "./GitPage";
import { FileDiffCard, FileRow, sidesOf, type Changed, type End } from "./GitFileDiff";
import { CommitDiff, type Reveal } from "./GitCommitDiff";
import { CommitTree, FileList, TreePreview, TreeToggle } from "./GitTree";
import { blameUrl, fileHistoryUrl, restoreFile } from "./gitHistory";
import { FilePicker } from "./GitFilePicker";
import { compareEnds, compareItems } from "./GitCompare";
import { image_mime, squash_base } from "./core/fr_web";
import { stamp } from "./gitTime";
import { exportPatch, patchItems } from "./gitPatch";
import { curateOne, curateUnpushed, openCurate, pendingCommits } from "./gitCurate";
import { connection, generation, go, keyed, narrow } from "./state";
import { confirm, fail, Item, menu, menuAt, Popup, reason, Sash, useSize, useWidth, type MenuEntry } from "./ui";
import { lang } from "./i18n";
import { commitWebItems } from "./gitWeb";
import { CommitMark, markWidth } from "./GitRequests";
import { detailsWidth, saveDetailsWidth } from "./gitLayout";

/** 一行多高（同电脑版 history.rs 的 ROW_HEIGHT） */
const ROW = 26;
const LANE = 14;
const PAGE = 500;
/** 图最多画这么多条线宽，再多的截掉 */
const MAX_LANES = 14;

interface RefLabel {
  name: string;
  kind: "current" | "head" | "local" | "tag" | "remote";
}

interface LogRow {
  id: string;
  short: string;
  parents: string[];
  author: string;
  time: number;
  subject: string;
  stash?: boolean;
  refs?: RefLabel[];
  graph: { lane: number; color: number; clipped?: boolean; segs?: [number, number, number, number][] };
}

/** 详情要的：提交、父提交、作者、时间、说明。 */
export type DetailRow = Pick<LogRow, "id" | "short" | "parents" | "author" | "time" | "subject">;

interface LogPage {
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

export { stamp, when } from "./gitTime";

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

/** 名字落在第几个颜色上（同电脑版 chip::name_slot，FNV-1a）。 */
function nameSlot(name: string, slots: number): number {
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(name.trim().toLowerCase())) {
    hash ^= byte;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash % slots;
}

/** 头像（同电脑版 ui::avatar）：蓝、绿、紫、青、黄、红里按名字挑一个，里面是名字的首字。 */
export function Who(props: { name: string; big?: boolean }) {
  const first = Array.from(props.name.trim()).find((char) => /[\p{L}\p{N}]/u.test(char));
  return <span class={`who c${nameSlot(props.name, 6)} ${props.big ? "big" : ""}`}>{first ? first.toUpperCase() : "?"}</span>;
}

function Graph(props: { row: LogRow; width: number }) {
  const { graph } = props.row;
  const x = (lane: number) => 14 + lane * LANE;
  const mid = ROW / 2;
  const paths = (graph.segs ?? []).map(([kind, from, to, color], index) => {
    const [a, b] = [x(from), x(to)];
    const d =
      kind === 0
        ? a === b
          ? `M${a} 0V${ROW}`
          : `M${a} 0C${a} ${mid} ${b} ${mid} ${b} ${ROW}`
        : kind === 1
          ? a === b
            ? `M${a} 0V${mid}`
            : `M${a} 0C${a} ${mid * 0.7} ${b} ${mid * 0.3} ${b} ${mid}`
          : a === b
            ? `M${a} ${mid}V${ROW}`
            : `M${a} ${mid}C${a} ${mid * 1.7} ${b} ${mid * 1.3} ${b} ${ROW}`;
    return <path key={index} d={d} class={`g${color % 8}`} />;
  });
  const cx = x(graph.lane);
  const hollow = props.row.refs?.some((label) => label.kind === "current" || label.kind === "head");
  return (
    <svg class="g" style={{ width: `${props.width}px`, height: `${ROW}px` }} viewBox={`0 0 ${props.width} ${ROW}`}>
      {paths}
      {props.row.stash ? (
        <rect x={cx - 4} y={mid - 4} width="8" height="8" rx="2" class={`n g${graph.color % 8}`} />
      ) : (
        <circle cx={cx} cy={mid} r={hollow ? 4.5 : 4} class={`n g${graph.color % 8} ${hollow ? "hollow" : ""}`} />
      )}
      {graph.clipped && (
        <text x={props.width - 12} y={mid + 3} class="clip">
          ···
        </text>
      )}
    </svg>
  );
}

/** 一个牌子的字最宽这么宽，再长用省略号 */
const BADGE_TEXT_MAX = 170;
const BADGE_GAP = 4;
/** 「+N」占的宽度 */
const BADGE_MORE = 28;

/** 估一个牌子多宽（同电脑版 badge_width）：大写 8、汉字 12、别的 6，加左右内边距和边框。 */
function badgeWidth(name: string): number {
  let text = 0;
  for (const char of name) text += char.charCodeAt(0) > 127 ? 12 : /[A-Z]/.test(char) ? 8 : 6;
  return Math.min(text, BADGE_TEXT_MAX) + 10;
}

/** 这么宽里放得下前几个牌子：至少一个；有放不下的，先给「+N」留出位置（同电脑版 badges_that_fit）。 */
function badgesThatFit(widths: number[], budget: number): number {
  if (widths.reduce((sum, width) => sum + width + BADGE_GAP, 0) <= budget) return widths.length;
  let used = BADGE_MORE + BADGE_GAP;
  let count = 0;
  for (const width of widths) {
    if (count > 0 && used + width + BADGE_GAP > budget) break;
    used += width + BADGE_GAP;
    count += 1;
  }
  return count;
}

/** 牌子的完整引用名（隐藏的引用按它比）。 */
function labelFull(label: RefLabel): string {
  return label.kind === "head" ? "HEAD" : label.kind === "remote" ? `refs/remotes/${label.name}` : label.kind === "tag" ? `refs/tags/${label.name}` : `refs/heads/${label.name}`;
}

/** 牌子的右键菜单：左栏里同一项的（找不到的、HEAD 没有）。 */
function chipMenu(label: RefLabel): MenuEntry[] | null {
  const mine = current();
  if (!mine || label.kind === "head") return null;
  // 不按左栏的过滤：过滤着的分支也要找得到
  const all = JSON.parse(mine.refs("")) as RefsView;
  const find = (nodes: Node[]): Branch | undefined => {
    for (const node of nodes) {
      if (node.branch?.name === label.name) return node.branch;
      const deeper = node.children && find(node.children);
      if (deeper) return deeper;
    }
    return undefined;
  };
  if (label.kind === "tag") {
    const tag = all.tags.find((one) => one.name === label.name);
    return tag ? tagMenu(tag) : null;
  }
  if (label.kind === "remote") {
    const branch = find(all.remotes.flatMap((remote) => remote.children));
    return branch ? remoteBranchMenu(branch) : null;
  }
  const branch = find(all.branches);
  return branch ? branchMenu(branch) : null;
}

function Chip(props: { label: RefLabel }) {
  const { label } = props;
  return (
    <span
      class={`rchip ${label.kind}`}
      title={label.name}
      onContextMenu={(event) => {
        const items = chipMenu(label);
        if (!items) return;
        event.stopPropagation();
        menu(event, items);
      }}
      onDblClick={(event) => {
        // 双击本地分支切换过去，双击远程分支检出（同 Fork）
        if (label.kind === "local") void checkoutBranch(label.name);
        else if (label.kind === "remote") void checkoutRemote(label.name);
        else return;
        event.stopPropagation();
      }}
    >
      {label.name}
    </span>
  );
}

/** 一行的牌子：「说明」一栏里最多拿 `budget` 宽，放不下的收成「+N」，停上去看名字。 */
function Chips(props: { labels: RefLabel[]; budget: number; hidden: string[] }) {
  const labels = props.hidden.length > 0 ? props.labels.filter((label) => !props.hidden.includes(labelFull(label))) : props.labels;
  if (labels.length === 0) return null;
  const shown = badgesThatFit(labels.map((label) => badgeWidth(label.name)), props.budget);
  const visible = labels.slice(0, shown);
  // 两个都放得下时「HEAD」在前、分支名在后
  if (visible.length >= 2 && visible[1].kind === "head") [visible[0], visible[1]] = [visible[1], visible[0]];
  return (
    <>
      {visible.map((label) => (
        <Chip key={`${label.kind}:${label.name}`} label={label} />
      ))}
      {shown < labels.length && (
        <span class="rchip more" title={labels.slice(shown).map((label) => label.name).join(t("、"))}>
          +{labels.length - shown}
        </span>
      )}
    </>
  );
}

/** `web`：在网页查看提交、复制提交链接（[`commitWebItems`]）。 */
export function commitMenu(row: Pick<LogRow, "id" | "short" | "subject" | "parents" | "refs">, web: MenuEntry[] = [], marked?: string): MenuEntry[] {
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
      { text: tf("将 {cur} 变基到此提交…", { cur }), run: () => void rebase(row.id, row.short) },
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
    { text: t("复制哈希"), run: () => void navigator.clipboard?.writeText(row.id) },
    { text: t("复制说明"), run: () => void navigator.clipboard?.writeText(row.subject) },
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
    { text: t("复制哈希"), run: () => void navigator.clipboard?.writeText(ids.join("\n")) },
    ...patchItems({ kind: "commits", ids }),
  );
  return items;
}

/** 多选着提交时，下面的详情区换成这一块：选了哪些、能做什么。 */
function MultiPanel(props: { path: string; picked: LogRow[]; clear: () => void }) {
  const { path, picked, clear } = props;
  const count = picked.length;
  const working = !!busy.value;
  const squash = squashOf(picked);
  const ids = picked.map((one) => one.id);
  const more = Math.max(0, count - 12);
  return (
    <div class="hmulti">
      <div class="hm-hd">
        <Icon name="list" />
        <b>{tf("已选 {count} 个提交", { count })}</b>
        <span>{t("Ctrl+点击增减，Shift+点击连选，Esc 取消多选")}</span>
      </div>
      <div class="hm-acts">
        {count === 2 && (
          <button class="btn sm pri" onClick={() => compareTwo(path, picked)}>
            <Icon name="compare" />
            {t("比较这两个提交")}
          </button>
        )}
        <button class="btn sm" title={t("按从旧到新的顺序")} disabled={working || !head.value?.branch} onClick={() => void pickMany(picked, clear)}>
          {tf("挑拣到当前分支（{count}）", { count })}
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
        <button class="btn sm ghost" onClick={() => void navigator.clipboard?.writeText(ids.join("\n"))}>
          <Icon name="copy" />
          {t("复制哈希")}
        </button>
        <button class="btn sm ghost" onClick={() => void exportPatch({ kind: "commits", ids })}>
          <Icon name="dl" />
          {t("导出为补丁…")}
        </button>
      </div>
      <div class="hm-list">
        {picked.slice(0, 12).map((one) => (
          <div key={one.id}>
            <span class="id">{one.id.slice(0, 8)}</span>
            <span class="tx">{one.subject}</span>
          </div>
        ))}
        {more > 0 && <div class="mu">{tf("另有 {more} 个", { more })}</div>}
      </div>
    </div>
  );
}

function stashRowMenu(row: LogRow): MenuEntry[] {
  return [{ text: t("复制哈希"), run: () => void navigator.clipboard?.writeText(row.id) }];
}

/** 所有提交；`file` 给了是文件历史（只列改了它的提交）。 */
/** 详情区多高（同电脑版 layout::sizes，提交历史、找回提交共用）：没拖过是窗口高的四成（150～460）；最矮 100，
 *  上面的列表至少留 78。返回 [多高, 最高, 拖的时候存, 双击回到默认]。 */
export function useDetailHeight(): [number, number, (px: number) => void, () => void] {
  const [saved, setSaved, reset] = useSize("kuai.git.detailH", 0);
  const vh = window.innerHeight;
  const max = Math.max(100, vh - (40 + 48 + 40 + 24 + 26) - 78);
  const shown = Math.round(Math.min(Math.max(saved || Math.min(Math.max(vh * 0.4, 150), 460), 100), max));
  return [shown, max, setSaved, reset];
}

export function HistoryPane(props: { path: string; commit?: string; file?: string }) {
  const { path, file } = props;
  const [picking, setPicking] = useState(false);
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
    if (document.activeElement?.closest(".dcard") || !searchBox.current) return false;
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
  const [sjWidth, sjRef] = useWidth();
  const [open, setOpen] = useState(localStorage.getItem("kuai.git.detail") !== "0");
  const [detailShown, detailMax, setDetailH, resetDetailH] = useDetailHeight();
  /** 多选着的提交（两个以上才算） */
  const [multi, setMulti] = useState<string[]>([]);
  const box = useRef<HTMLDivElement>(null);
  const cursor = useRef<string | undefined>(undefined);
  /** 读到的行数（`rows` 要等重画才变，接着读的时候看这个） */
  const count = useRef(0);
  const round = useRef(0);
  const want = useRef<number | null>(null);
  const now = head.value;
  const conn = generation.value;

  const view = useMemo(() => {
    const only = onlyRef.value?.repo === path ? onlyRef.value : null;
    const refs = only
      ? [only.full]
      : look.scope === "current"
        ? ["HEAD", ...(now?.upstream ? [`refs/remotes/${now.upstream}`] : [])]
        : undefined;
    // 隐藏只在列全部分支时起作用
    const hidden = !refs ? hiddenRefs(path) : [];
    return {
      ...(refs ? { refs } : {}),
      ...(hidden.length > 0 ? { hidden } : {}),
      ...(look.first_parent ? { first_parent: true } : {}),
      ...(look.stashes && look.scope === "all" && !file ? { stashes: true } : {}),
      ...(file ? { file } : {}),
      ...(!file && by !== "text" && found ? { find: { by, text: found } } : {}),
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
      const got = JSON.parse(mine.log_page(JSON.stringify(page))) as LogPage;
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
    const at = index * ROW;
    if (at < el.scrollTop) el.scrollTop = at;
    else if (at + ROW > el.scrollTop + el.clientHeight) el.scrollTop = at + ROW - el.clientHeight;
  };

  // 网址里的提交还没读到：问它在第几行，读到那里
  useEffect(() => {
    if (!props.commit || selected >= 0 || rows.length === 0 || loading) return;
    const live = connection();
    if (!live) return;
    let gone = false;
    void live
      .call<{ row: number | null }>("repo.log.find", { repo: path, view, text: props.commit, by_id: true })
      .then(async (found) => {
        if (gone || found.row === null) return;
        want.current = found.row;
        if (found.row >= rows.length) await loadTo(found.row);
      })
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [props.commit, selected, rows.length === 0]);
  // 宽屏上没指着哪个提交：选中 HEAD，列表里没有 HEAD 选第一条（同电脑版，一进来就有详情）
  useEffect(() => {
    if (props.commit || narrow.value || rows.length === 0 || loading) return;
    const tip = now?.head;
    const at = tip ? rows.find((row) => row.id === tip || tip.startsWith(row.id)) : undefined;
    const first = (at ?? rows[0]).id;
    go(file ? fileHistoryUrl(path, file, first) : gitUrl(path, `/commit/${first}`), true);
  }, [props.commit, rows.length === 0, loading, narrow.value]);
  // 选中的提交滚进看得见的地方（点分支、搜索跳过去时）
  useEffect(() => {
    if (selected >= 0) reveal(selected);
  }, [selected, props.commit]);

  const pick = (row: LogRow) => go(file ? fileHistoryUrl(path, file, row.id) : gitUrl(path, `/commit/${row.id}`), !!props.commit);
  const jump = async (index: number) => {
    if (index >= rows.length) await loadTo(index);
    want.current = index;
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

  // 同电脑版：说明、作者、哈希边输边查，停一下再问（整份历史，没读到的也算）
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
    if (by !== "text" && !file) {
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
    // 选着的不是匹配项：回车跳到第一项（同电脑版）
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
    // Esc：窄屏上退回列表（宽屏一直选着一个，同电脑版）
    if (event.key === "Escape" && props.commit && narrow.value) {
      event.preventDefault();
      go(file ? fileHistoryUrl(path, file) : gitUrl(path, "/log"), true);
      return;
    }
    const mod = event.ctrlKey || event.metaKey;
    if (event.key === "c" && mod && !event.shiftKey && !event.altKey) {
      // Ctrl+C：复制选中提交的哈希（多选着的一行一个）
      const ids = picked.length >= 2 ? picked.map((one) => one.id) : row && !row.stash ? [row.id] : [];
      if (ids.length === 0 || getSelection()?.toString()) return;
      event.preventDefault();
      void navigator.clipboard?.writeText(ids.join("\n"));
      return;
    }
    if (rows.length === 0) return;
    const at = selected < 0 ? null : selected;
    const step: Record<string, number> = { ArrowDown: 1, ArrowUp: -1, PageDown: 15, PageUp: -15 };
    const next =
      event.key === "Home" ? 0 : event.key === "End" ? rows.length - 1 : event.key in step ? (at === null ? 0 : Math.max(0, Math.min(rows.length - 1, at + step[event.key]))) : null;
    if (next === null) return;
    event.preventDefault();
    if (next !== at && rows[next]) pick(rows[next]);
  };

  const change = saveLook;
  const scopeName = { all: t("所有分支"), current: t("当前分支及其上游") };
  const onlyHere = onlyRef.value?.repo === path ? onlyRef.value : null;
  const hiddenHere = hiddenRefs(path);
  const scopeLabel = onlyHere
    ? tf("仅显示 {name}", { name: onlyHere.name })
    : look.scope === "all"
      ? hiddenHere.length > 0
        ? tf("{label}（已隐藏 {n} 个）", { label: scopeName.all, n: hiddenHere.length })
        : scopeName.all
      : now?.branch
        ? tf("仅显示 {branch}", { branch: now.branch })
        : t("仅当前 HEAD");
  // 筛过的（不是全部、隐藏了几个）：图标用主色（同电脑版）
  const filtered = !!onlyHere || look.scope !== "all" || hiddenHere.length > 0;
  const width = 14 + Math.min(Math.max(lanes, 1), MAX_LANES) * LANE + 8;
  // 「说明」一栏里最多拿多宽放牌子：说明至少留 200，栏窄的时候至少留四成半（同电脑版 badge_budget）
  const badgeBudget = Math.max(sjWidth - 200, sjWidth * 0.55);
  /** 隐藏了的引用：只在列全部分支时不画它们的牌子 */
  const hiddenNow = !onlyHere && look.scope === "all" ? hiddenHere : [];
  const first = Math.max(0, Math.floor(top / ROW) - 15);
  const last = Math.min(rows.length, Math.ceil((top + height) / ROW) + 15);
  const marked = useMemo(() => new Set(matches ?? []), [matches]);
  // 搜索框旁边：找到几项、跳到了第几项（同电脑版）
  const pos = matches && selected >= 0 ? matches.indexOf(selected) : -1;
  const matchInfo = !textSearch || !needle.trim()
    ? ""
    : finding
      ? t("正在查找…")
      : !matches
        ? ""
        : matches.length === 0
          ? t("没有匹配的提交")
          : pos >= 0
            ? `${pos + 1} / ${matches.length}`
            : tf("{matches} 项匹配 · Enter 跳至首项", { matches: matches.length });
  const foot = total !== undefined && !cursor.current
        ? tf("{n} 个提交", { n: total })
        : loading
          ? tf("前 {n} 个提交 · 正在加载…", { n: rows.length })
          : tf("前 {n} 个提交", { n: rows.length });
  const row = rows[selected];
  useEffect(() => {
    historyPick.value = row && !row.stash && !file ? { repo: path, id: row.id, subject: row.subject } : null;
    return () => void (historyPick.value = null);
  }, [row?.id, path, file]);
  /** 详情里看的：列表里选中的提交；列表没列贮藏时，从左栏点的贮藏（同电脑版 show_object） */
  const shown: DetailRow | undefined = row ?? stashShown(props.commit);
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
  // 待推送的标 ↑；待拉取的标 ↓，整行淡一些（还不在当前分支上）
  const marks = pend.ahead.size + pend.behind.size > 0;
  const curatable = pend.ahead.size >= 2 && !!now?.branch && !!now.upstream && !banner.value && !file;
  return (
    <div class={`hcol ${shown || picked.length ? "has-commit" : ""} ${marks ? "marks" : ""}`}>
      {file && (
        <div class="fhist">
          <Icon name="clock" />
          <b>{file.endsWith("/") ? t("目录历史") : t("文件历史")}</b>
          <span class="fp" title={file}>
            {file}
          </span>
          <span class="sp" />
          {!file.endsWith("/") && (
            <button class="btn" onClick={() => go(blameUrl(path, file))}>
              {t("逐行追溯")}
            </button>
          )}
          <button class="btn" onClick={() => go(gitUrl(path, "/log"))}>
            {t("返回所有提交")}
          </button>
        </div>
      )}
      <div class="hbar">
        {!file && (
          <Popup
            align="left"
            button={(on, toggle) => (
              <button class={`o by ${on ? "on" : ""}`} onClick={toggle}>
                <span class="lb">{byLabel(by)}</span>
                <Icon name="down" class="cv" />
              </button>
            )}
          >
            {(close) => (
              <>
                {SEARCH_BY.map((one) => (
                  <Item
                    key={one}
                    text={byLabel(one)}
                    on={one === by}
                    onClick={() => {
                      close();
                      setBy(one);
                      setFound("");
                      setMatches(null);
                    }}
                  />
                ))}
              </>
            )}
          </Popup>
        )}
        <label class="f">
          <Icon name="search" />
          <input
            ref={searchBox}
            type="text"
            placeholder={byPlaceholder(file ? "text" : by)}
            value={needle}
            spellcheck={false}
            onInput={(event) => {
              setNeedle(event.currentTarget.value);
              setMatches(null);
              if (!event.currentTarget.value.trim()) setFound("");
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
        </label>
        {matchInfo && <span class="minfo">{matchInfo}</span>}
        {!!matches?.length && textSearch && needle.trim() && (
          <>
            <button class="ib" title={t("上一个匹配的提交（Shift+Enter）")} onClick={() => void search(true)}>
              <Icon name="up" />
            </button>
            <button class="ib" title={t("下一个匹配的提交（Enter）")} onClick={() => void search(false)}>
              <Icon name="dn" />
            </button>
          </>
        )}
        {marks && (
          <span class="hpend">
            {pend.ahead.size > 0 && (
              <span title={tf("{n} 个提交待推送", { n: pend.ahead.size })}>
                <i class="up">↑</i>
                {pend.ahead.size}
                <span class="lb">{t("待推送")}</span>
              </span>
            )}
            {pend.behind.size > 0 && (
              <span title={tf("{n} 个提交待拉取", { n: pend.behind.size })}>
                <i>↓</i>
                {pend.behind.size}
                <span class="lb">{t("待拉取")}</span>
              </span>
            )}
          </span>
        )}
        {curatable && (
          <button class="o" title={t("整理提交：调整顺序、合并、修改说明、拆分")} disabled={!!busy.value} onClick={curateUnpushed}>
            <Icon name="list" />
            <span class="lb">{tf("整理待推送的 {count} 个提交…", { count: pend.ahead.size })}</span>
          </button>
        )}
        <span class="sp" />
        <Popup
          button={(on, toggle) => (
            <button class={`o ${on ? "on" : ""}`} onClick={toggle}>
              <Icon name="listFilter" class={filtered ? "acc" : ""} />
              <span class="lb">{scopeLabel}</span>
              <Icon name="down" class="cv" />
            </button>
          )}
        >
          {(close) => (
            <>
              {(["all", "current"] as Scope[]).map((scope) => (
                <Item
                  key={scope}
                  text={scopeName[scope]}
                  on={!onlyHere && look.scope === scope}
                  onClick={() => {
                    close();
                    onlyRef.value = null;
                    change({ ...look, scope });
                  }}
                />
              ))}
              {onlyHere && <Item text={tf("仅显示 {name}", { name: onlyHere.name })} on onClick={close} />}
              {hiddenHere.length > 0 && (
                <>
                  <div class="psep" />
                  <div class="phead">{t("已隐藏（点击取消隐藏）")}</div>
                  {hiddenHere.slice(0, 12).map((full) => (
                    <Item key={full} text={refLabel(full)} onClick={() => (close(), setHidden(path, hiddenHere.filter((one) => one !== full)))} />
                  ))}
                  <Item text={t("全部取消隐藏")} onClick={() => (close(), setHidden(path, []))} />
                </>
              )}
            </>
          )}
        </Popup>
        <Popup
          button={(on, toggle) => (
            <button class={`o ${on ? "on" : ""}`} onClick={toggle}>
              <Icon name="eye" class={look.stashes || look.first_parent ? "acc" : ""} />
              <span class="lb">{t("显示")}</span>
              <Icon name="down" class="cv" />
            </button>
          )}
        >
          {(close) => (
            <>
              <Item text={t("贮藏")} on={look.stashes} onClick={() => (close(), change({ ...look, stashes: !look.stashes }))} />
              <Item
                text={t("仅沿第一父提交（主线）")}
                on={look.first_parent}
                onClick={() => (close(), change({ ...look, first_parent: !look.first_parent }))}
              />
            </>
          )}
        </Popup>
        {!file && (
          <button class="o" title={t("查看文件历史或逐行追溯")} onClick={() => setPicking(true)}>
            <Icon name="fileClock" />
            <span class="lb">{t("文件历史…")}</span>
          </button>
        )}
      </div>
      {/* 列标题（同电脑版）：提交图那一列不写 */}
      <div class="hhead">
        {marks && <span class="pm" />}
        <span class="g" style={{ width: `${width}px` }} />
        <span class="sj" ref={sjRef}>
          {t("说明")}
        </span>
        <span class="au">{t("作者")}</span>
        <span class="tm">{t("时间")}</span>
        <span class="id">{t("哈希")}</span>
      </div>
      <div class="hrows" ref={box} tabIndex={0} onScroll={(event) => {
        const el = event.currentTarget;
        setTop(el.scrollTop);
        // 快到底了：接着读下一页
        if (!loading && cursor.current && el.scrollTop + el.clientHeight > (rows.length - 60) * ROW) void load(false);
      }} onKeyDown={keys}>
        {error && <div class="dnote bad">{error}</div>}
        {!error && rows.length === 0 && <div class="dnote">{loading || !now?.ready ? t("正在读取提交历史…") : t("暂无提交")}</div>}
        <div style={{ height: `${rows.length * ROW}px`, position: "relative" }}>
          {rows.slice(first, last).map((one, offset) => {
            const index = first + offset;
            const up = marks && pend.ahead.has(one.id);
            const down = marks && pend.behind.has(one.id);
            return (
              <div
                key={one.id + (one.stash ? "s" : "")}
                class={`hr ${index === selected || multiSet.has(one.id) ? "on" : ""} ${marked.size > 0 && !marked.has(index) ? "miss" : ""} ${down ? "unpulled" : ""}`}
                style={{ top: `${index * ROW}px` }}
                onClick={(event) => press(event, one, index)}
                onContextMenu={(event) => {
                  if (multiSet.has(one.id)) return menu(event, multiItems(path, picked, () => setMulti([])));
                  const before = row && !row.stash ? row.id : undefined;
                  if (index !== selected || multi.length > 0) {
                    setMulti([]);
                    pick(one);
                  }
                  if (one.stash) return menu(event, stashRowMenu(one));
                  // 提交推送了没有要问主机（「在网页查看提交」没推送的灰着）
                  event.preventDefault();
                  const [x, y] = [event.clientX, event.clientY];
                  void commitWebItems(one.id).then((web) => menuAt(x, y, commitMenu(one, web, before)));
                }}
              >
                {marks && (
                  <span
                    class={`pm ${up ? "up" : ""}`}
                    title={up ? t("待推送：上游分支不含此提交") : down ? t("待拉取：当前分支不含此提交") : undefined}
                  >
                    {up ? "↑" : down ? "↓" : ""}
                  </span>
                )}
                <Graph row={one} width={width} />
                <span class="sj">
                  {one.stash && (
                    <span class="rchip stash">
                      <Icon name="box" />
                      {t("贮藏")}
                    </span>
                  )}
                  {one.refs && <Chips labels={one.refs} budget={badgeBudget - markWidth(one.id)} hidden={hiddenNow} />}
                  {!one.stash && <CommitMark id={one.id} />}
                  <span class={`tx ${one.stash ? "mu" : ""}`}>{one.subject}</span>
                </span>
                <span class="au">
                  {!one.stash && <Who name={one.author} />}
                  <span>{one.author}</span>
                </span>
                <span class="tm">{stamp(one.time)}</span>
                <span class="id">{one.id.slice(0, 8)}</span>
              </div>
            );
          })}
        </div>
      </div>
      <div class="hfoot">
        {foot}
        <span class="sp" />
        {shown && (
          <button
            class="o"
            onClick={() => {
              localStorage.setItem("kuai.git.detail", open ? "0" : "1");
              setOpen(!open);
            }}
          >
            <Icon name={open ? "down" : "up"} />
            {open ? t("收起详情") : t("展开详情")}
          </button>
        )}
      </div>
      {/* 提交列表和详情之间的分隔条：拖着调详情多高，双击恢复默认（同电脑版） */}
      {!narrow.value && (picked.length >= 2 || (shown && open)) && (
        <Sash axis="y" invert value={detailShown} min={100} max={detailMax} onChange={setDetailH} onReset={resetDetailH} />
      )}
      <div class="hdetw" style={!narrow.value ? { flex: `0 0 ${detailShown}px` } : undefined}>
        {picked.length >= 2 ? (
          <MultiPanel path={path} picked={picked} clear={() => setMulti([])} />
        ) : (
          shown && (open || narrow.value) && <Detail key={shown.id} path={path} row={shown} focus={file} older={!!file && (selected + 1 < rows.length || !!cursor.current)} />
        )}
      </div>
      {picking && <FilePicker repo={path} onClose={() => setPicking(false)} />}
    </div>
  );
}

/** 网址里的提交是哪个贮藏：拼成详情要的一行。 */
function stashShown(commit: string | undefined): DetailRow | undefined {
  const stash = commit ? refs.value?.stashes.find((one) => one.target === commit || one.target.startsWith(commit)) : undefined;
  if (!stash) return undefined;
  return { id: stash.target, short: stash.target.slice(0, 8), parents: [], author: "", time: stash.time, subject: stash.message };
}

interface Commit {
  id: string;
  parents: string[];
  author: string;
  author_email: string;
  author_time: number;
  committer: string;
  committer_email: string;
  committer_time: number;
  message: string;
}

/** 提交详情里改动的文件的右键菜单：文件历史、逐行追溯这个版本（删掉的追溯删除前的）、恢复、复制路径。 */
export function commitFileMenu(path: string, id: string, parent: string | undefined, file: Changed): MenuEntry[] {
  const deleted = file.status === "deleted";
  return [
    { text: t("文件历史"), run: () => go(fileHistoryUrl(path, file.path)) },
    {
      text: deleted ? t("逐行追溯删除前的版本") : t("逐行追溯此版本"),
      disabled: deleted && !parent,
      run: () => go(blameUrl(path, deleted ? (file.old_path ?? file.path) : file.path, deleted ? parent : id)),
    },
    { sep: true },
    ...(deleted ? [] : [{ text: t("恢复到此提交中的版本…"), run: () => void restoreFile(path, file.path, id, false) } as MenuEntry]),
    { text: t("恢复到此提交之前的版本…"), run: () => void restoreFile(path, file.path, id, true) },
    { sep: true },
    { text: t("复制路径"), run: () => void navigator.clipboard?.writeText(file.path) },
    // 提交详情里的文件：`$sha` 是正在看的那个提交
    ...customItems("file", { sha: id, file: file.path }),
  ];
}

/** 点了单独看的文件：图片、先看预览的对比的。别的滚到全部改动里它那一段。 */
const alone = (one: Changed) => !!image_mime(one.path) || opensPreview(one.path, one.old_path, one.added === undefined);

/** 下半：选中提交的作者、说明、哈希、改动的文件和选中文件的改动。`focus`：文件历史里先选中这个文件。 */
export function Detail(props: { path: string; row: DetailRow; focus?: string; older?: boolean }) {
  const { path, row } = props;
  const [commit, setCommit] = useState<Commit | null>(null);
  const [files, setFiles] = useState<Changed[] | null>(null);
  /** 左边点中的文件（窄屏：右边那栏开着） */
  const [file, setFile] = useState<string | null>(null);
  /** 右边滚到哪个文件 */
  const [reveal, setReveal] = useState<Reveal | null>(null);
  /** 单独看着的那个文件：图片对比、预览的对比。`ask`：点的是「预览」，不管上次看的哪一面 */
  const [single, setSingle] = useState<{ path: string; ask?: boolean } | null>(null);
  /** 「改动的文件｜全部文件」 */
  const [allFiles, setAllFiles] = useState(false);
  /** 全部文件里点开预览的 */
  const [preview, setPreview] = useState<string | null>(null);
  const pick = (one: Changed) => {
    setFile(one.path);
    if (alone(one)) {
      setSingle({ path: one.path });
      return;
    }
    setSingle(null);
    setReveal((old) => ({ path: one.path, turn: (old?.turn ?? 0) + 1 }));
  };
  /** 改了的文件多（8 个以上）时的过滤框 */
  const [needle, setNeedle] = useState("");
  /** 左边一栏多宽：和比较页左栏共用（同电脑版 details_width） */
  const [detW, detRef] = useWidth();
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    live.call<{ items: Commit[] }>("repo.commit.get", { repo: path, ids: [row.id] }).then(
      (got) => !gone && setCommit(got.items[0] ?? null),
      () => undefined,
    );
    live.call<{ items: Changed[] }>("repo.diff.files", { repo: path, to: { commit: row.id } }).then(
      (got) => {
        if (gone) return;
        setFiles(got.items);
        const focus = props.focus && got.items.find((one) => one.path === props.focus || one.old_path === props.focus);
        if (!narrow.value || focus) setFile(focus ? focus.path : (got.items[0]?.path ?? null));
        if (focus && alone(focus)) setSingle({ path: focus.path });
      },
      () => !gone && setFiles([]),
    );
    return () => {
      gone = true;
    };
  }, [row.id]);
  const picked = files?.find((one) => one.path === single?.path);
  const author = commit?.author ?? row.author;
  const message = (commit?.message ?? row.subject).trimEnd();
  const ends = { to: { commit: row.id } as End };
  const parent = row.parents[0];
  // 字段名一栏：英文的「Committer」比两三个汉字宽
  const labelW = lang.value === "en" ? 68 : 48;
  const infoMax = Math.max(200, (detW || window.innerWidth) - 260);
  const infoShown = detailsWidth(detW || window.innerWidth);
  // 改了的文件多（8 个以上）时有过滤框（同电脑版 FILTER_FROM）
  const filterable = (files?.length ?? 0) > 8;
  const find = filterable ? needle.trim().toLowerCase() : "";
  const listed = find ? (files ?? []).filter((one) => one.path.toLowerCase().includes(find)) : (files ?? []);
  return (
    <div class={`hdet ${file || (allFiles && preview) ? "has-file" : ""}`} ref={detRef}>
      <div class="hinfo" style={narrow.value ? undefined : { width: `${infoShown}px` }}>
        <div class="ar">
          <Who name={author} big />
          <div>
            <b>{author}</b>
            <span>
              {commit ? `${commit.author_email} · ` : ""}
              {stamp(commit?.author_time ?? row.time)}
            </span>
          </div>
        </div>
        <div class="msg">
          <LinkedText text={message} cwd={path} />
        </div>
        <div class="hln" />
        <div class="kvs" style={`--kw: ${labelW}px`}>
          {/* 提交者和作者不同（改写过历史、别人代提交）时写出来（同电脑版） */}
          {commit && (commit.committer !== commit.author || commit.committer_time !== commit.author_time) && (
            <div class="kv">
              <span class="k1">{t("提交者")}</span>
              <span class="v">{`${commit.committer} <${commit.committer_email}> · ${stamp(commit.committer_time)}`}</span>
            </div>
          )}
          <div class="kv">
            <span class="k1">{t("哈希")}</span>
            <span class="v">{row.id}</span>
          </div>
          <div class="kv">
            <span class="k1">{t("父提交")}</span>
            <span class="v">{row.parents.length ? row.parents.map((one) => one.slice(0, 10)).join("  ") : t("无")}</span>
          </div>
        </div>
        <div class="hln" />
        {/* 改动的文件｜这个提交时的全部文件（同电脑版） */}
        <div class="fkrow">
          <div class="seg fkind">
            <button
              class={allFiles ? "" : "on"}
              onClick={() => {
                setAllFiles(false);
                setPreview(null);
              }}
            >
              {tf("改动的文件（{files}）", { files: files?.length ?? "…" })}
            </button>
            <button class={allFiles ? "on" : ""} title={t("查看或另存此提交中的文件")} onClick={() => setAllFiles(true)}>
              {t("全部文件")}
            </button>
          </div>
          <span class="sp" />
          {!allFiles && <TreeToggle />}
        </div>
        {!allFiles && filterable && (
          <label class="gfilter">
            <Icon name="search" />
            <input type="text" placeholder={t("过滤文件…")} value={needle} spellcheck={false} onInput={(event) => setNeedle(event.currentTarget.value)} />
            {needle && (
              <button class="gclear" title={t("清除")} onClick={() => setNeedle("")}>
                <Icon name="x" />
              </button>
            )}
          </label>
        )}
        {!allFiles && find && listed.length === 0 && (files?.length ?? 0) > 0 && <div class="hnone">{t("没有匹配的文件")}</div>}
        {allFiles ? (
          <CommitTree repo={path} commit={row.id} picked={preview} onPick={setPreview} />
        ) : (
          <FileList
            items={listed}
            filtering={!!find}
            indent={4}
            render={(one, depth) => (
              <FileRow
                key={one.path}
                file={one}
                depth={depth}
                on={one.path === file}
                onClick={() => pick(one)}
                onMenu={(event) => menu(event, commitFileMenu(path, row.id, parent, one))}
              />
            )}
          />
        )}
      </div>
      {!narrow.value && <Sash axis="x" value={infoShown} min={200} max={infoMax} onChange={saveDetailsWidth} onReset={() => saveDetailsWidth(null)} />}
      {allFiles && preview ? (
        <TreePreview repo={path} commit={row.id} short={row.short} path={preview} onClose={() => setPreview(null)} />
      ) : picked ? (
        <FileDiffCard
          key={`${row.id}:${picked.path}`}
          repo={path}
          ends={ends}
          file={picked}
          asPreview={single?.ask}
          sides={sidesOf(ends, picked, parent)}
          loading={tf("正在读取 {id} 的改动…", { id: row.short })}
          onMenu={(event) => menu(event, commitFileMenu(path, row.id, parent, picked))}
        >
          <button class="btn" onClick={() => setSingle(null)}>
            {t("返回全部改动")}
          </button>
        </FileDiffCard>
      ) : (
        (!narrow.value || file) && (
          <CommitDiff
            repo={path}
            commit={row.id}
            short={row.short}
            file={props.focus}
            older={!!props.older}
            reveal={reveal}
            onPreview={(path) => {
              setFile(path);
              setSingle({ path, ask: true });
            }}
            onClose={narrow.value ? () => setFile(null) : undefined}
          />
        )
      )}
    </div>
  );
}
