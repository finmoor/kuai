// 本地修改：左边未暂存、已暂存两栏（或一个列表）和提交框，右边是选中文件的改动。
import type { ComponentChildren } from "preact";
import { customItems } from "./gitCustom";
import { signal } from "@preact/signals";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { clearWriting, commitBox } from "./commitBox";
import { CommitWriter, useWriting, writingAct } from "./CommitWriter";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import {
  applyLines,
  ask,
  banner,
  busy,
  changes,
  changesFilter,
  current,
  diff,
  diffWhole,
  diffWs,
  toggleDiffWhole,
  toggleDiffWs,
  gitUrl,
  discard,
  head,
  lineCounts,
  loadCounts,
  loadDiff,
  type Picked,
  refs,
  repoPath,
  report,
  rtick,
  selected,
  wantedChange,
  stage,
  stageAll,
  undoLast,
  unstage,
  write,
  writeCall,
  type Area,
  type FileRow,
} from "./gitState";
import { fullPath, openInFiles } from "./filesState";
import { COMMIT_HOOKS, commitFailedWithoutHook, conflictTake, hooksPresent, newBranch, opAbort, opContinue, opSkip, push, sideLabels, stashPop, stashPush } from "./gitActions";
import { activityOpen } from "./gitActivity";
import { commitMessage, notifyWritten, undoPoint } from "./gitCurate";
import { openFixup } from "./FixupDialog";
import { DiffBody, DiffHead, FileName, SplitToggle, useFitSplit, useSplit } from "./GitDiff";
import { FindBar, FindToggle, useFind } from "./GitFind";
import { FileList, fileTree, setFileTree } from "./GitTree";
import { notesOf } from "./gitNotes";
import { cardKeys, WsNote } from "./GitFileDiff";
import { connection, generation, go, keyed, narrow, type Call } from "./state";
import { encodePath } from "./gitHistory";
import { commandItems } from "./pluginCommands";
import { FaceBar, PreviewDiff, useFace } from "./PreviewDiff";
import { applyFromClipboard, copyPatch, dropPatch, exportPatch, patchItems, pickPatchFile, type PatchSource } from "./gitPatch";
import { confirm, confirmAlt, copyText, fail, form, Item, menu, type MenuEntry, Popup, Sash, say, useSize, useWidth } from "./ui";

// ---------- 文件列表 ----------

/** 多选的：在哪一栏、哪几个文件。 */
interface Multi {
  area: Area;
  paths: Set<string>;
}

async function hasMarkers(path: string): Promise<boolean> {
  const live = connection();
  if (!live) return false;
  try {
    const got = await live.fetch("repo.file.read", { repo: repoPath.value, path });
    const text = new TextDecoder().decode(got.payload);
    return /^<{7}( |$)/m.test(text) && /^>{7}( |$)/m.test(text);
  } catch {
    return false;
  }
}

/** 打开合并编辑器。 */
function openMerge(path: string): void {
  go(gitUrl(repoPath.value, `/merge/${encodePath(path)}`));
}

/** 有冲突的文件标记为已解决（就是暂存它）；文件里还有冲突标记的先问。 */
async function resolve(path: string): Promise<void> {
  if (await hasMarkers(path)) {
    const pick = await confirmAlt({
      title: t("文件中仍有冲突标记"),
      body: tf("{path} 标记为已解决后，冲突标记（<<<<<<<、=======、>>>>>>>）将随提交进入仓库。", { path }),
      action: t("解决冲突…"),
      alt: t("仍然标记为已解决"),
      altDanger: true,
    });
    if (pick === true) openMerge(path);
    if (pick !== "alt") return;
  }
  await stage([path], t("标记为已解决"));
}

/** 暂存几个未暂存的文件（同电脑版 stage_files）：一个是 stageOne（冲突的先查标记），几个时冲突的跳过。 */
function stageRows(rows: FileRow[]): void {
  if (rows.length === 1) stageOne(rows[0]);
  else if (rows.length > 1) void stage(rows.map((row) => row.path));
}

/** 过滤后「暂存匹配的 N 项」（同电脑版 apply_shown）：冲突的挑出去并说一句，只剩一个也不会被当成标记为已解决。 */
function stageShown(rows: FileRow[]): void {
  const rest = rows.filter((row) => row.kind !== "conflicted");
  const skipped = rows.length - rest.length;
  if (skipped > 0) fail(tf("{skipped} 个冲突文件未暂存，请先解决冲突。", { skipped }));
  if (rest.length > 0) void stage(rest.map((row) => row.path));
}

/** 文件列表、改动区里按 Ctrl+Enter 也是提交：提交框画的时候记下怎么提交 */
let commitKey: (() => void) | null = null;
/** 命令面板的「提交，跳过钩子（--no-verify）」：提交框画的时候记下 */
let commitSkipHooks: (() => void) | null = null;

/** 命令面板的「提交，跳过钩子」：到本地修改，用提交框里的说明提交。 */
export function commitWithoutHooks(): void {
  go(gitUrl(repoPath.value, "/changes"));
  window.setTimeout(() => commitSkipHooks?.(), 0);
}

/** 作者改了：提交框上写的作者跟着重读 */
const identTick = signal(0);

/** 命令面板的「设置提交作者…」。 */
export async function editAuthor(): Promise<void> {
  const live = connection();
  const path = repoPath.value;
  if (!live || !path) return;
  const got = await live.call<{ author?: Ident }>("repo.ident", { repo: path }).catch(() => ({}) as { author?: Ident });
  if (await setAuthor(got.author ?? null)) identTick.value += 1;
}

type Side = "" | "mark" | "ours" | "base" | "theirs";

/** 带冲突标记的文本分成行：标记行、各边的内容。没有标记的回 null。 */
function conflictLines(text: string): { text: string; side: Side }[] | null {
  let side: Side = "";
  let found = false;
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  const out = lines.map((line) => {
    const mark = /^(<{7}|\|{7}|={7}|>{7})( |$)/.exec(line)?.[1][0];
    if (mark === "<" && side === "") {
      side = "ours";
      found = true;
      return { text: line, side: "mark" as Side };
    }
    if (mark === "|" && side === "ours") {
      side = "base";
      return { text: line, side: "mark" as Side };
    }
    if (mark === "=" && (side === "ours" || side === "base")) {
      side = "theirs";
      return { text: line, side: "mark" as Side };
    }
    if (mark === ">" && side === "theirs") {
      side = "";
      return { text: line, side: "mark" as Side };
    }
    return { text: line, side };
  });
  return found ? out : null;
}

const MAX_CONFLICT_ROWS = 3000;

/** 有冲突的文件：工作区里的那一份，两边的内容各自上色。逐处取舍要等合并编辑器。 */
function ConflictText(props: { path: string }) {
  const [lines, setLines] = useState<{ text: string; side: Side }[] | null | undefined>(undefined);
  const beat = rtick.value;
  const [ours, theirs] = sideLabels();
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    live.fetch("repo.file.read", { repo: repoPath.value, path: props.path }).then(
      (got) => !gone && setLines(conflictLines(new TextDecoder().decode(got.payload))),
      () => !gone && setLines(null),
    );
    return () => {
      gone = true;
    };
  }, [props.path, beat]);
  const note = <div class="dnote">{t("存在冲突。若已在外部解决，请点击「标记为已解决」。")}</div>;
  if (!lines) return lines === null ? note : null;
  const name = (line: string) => (line.startsWith("<") ? ours : line.startsWith(">") ? theirs : "");
  return (
    <>
      {lines.slice(0, MAX_CONFLICT_ROWS).map((line, index) => (
        <div key={index} class={`l c-${line.side}`}>
          <span class="n">{index + 1}</span>
          <span class="s" />
          <span class="tx">
            {line.text}
            {line.side === "mark" && name(line.text) && <i class="cside">{name(line.text)}</i>}
          </span>
        </div>
      ))}
      {lines.length > MAX_CONFLICT_ROWS && <div class="dnote">{tf("另有 {n} 项未显示", { n: lines.length - MAX_CONFLICT_ROWS })}</div>}
    </>
  );
}

function stageOne(row: FileRow): void {
  if (row.kind === "conflicted") void resolve(row.path);
  else void stage([row.path]);
}

/** 选中的文件导出成补丁时从哪取：未暂存一栏取未暂存的差异，已暂存一栏取已暂存的。改名的连原路径一起给。 */
function entrySource(area: Area, picked: string[]): PatchSource {
  const list = changes.value;
  const rows = (area === "staged" ? list?.staged : list?.unstaged)?.filter((one) => picked.includes(one.path)) ?? [];
  const paths = rows.flatMap((one) => [one.path, ...(one.old_path ? [one.old_path] : [])]);
  if (area === "staged") return { kind: "staged", paths };
  return { kind: "unstaged", paths, untracked: rows.filter((one) => one.kind === "untracked").map((one) => one.path) };
}

/** 改动列表上方「⋯」里的「补丁」（同电脑版 patch_io.rs `patch_menu`）：应用补丁，再导出、复制未暂存和已暂存的改动。 */
function patchMenu(list: { unstaged: FileRow[]; unstaged_total: number; staged_total: number } | null): MenuEntry[] {
  const unstaged: PatchSource | null =
    (list?.unstaged_total ?? 0) > 0
      ? { kind: "unstaged", untracked: (list?.unstaged ?? []).filter((one) => one.kind === "untracked").map((one) => one.path) }
      : null;
  const staged = (list?.staged_total ?? 0) > 0;
  return [
    { text: t("应用补丁…"), run: pickPatchFile },
    { text: t("从剪贴板应用补丁"), run: () => void applyFromClipboard() },
    { sep: true },
    { text: t("导出未暂存的改动为补丁…"), disabled: !unstaged, run: () => void exportPatch(unstaged!) },
    { text: t("复制未暂存的改动为补丁"), disabled: !unstaged, run: () => void copyPatch(unstaged!) },
    { text: t("导出已暂存的改动为补丁…"), disabled: !staged, run: () => void exportPatch({ kind: "staged" }) },
    { text: t("复制已暂存的改动为补丁"), disabled: !staged, run: () => void copyPatch({ kind: "staged" }) },
  ];
}

/** 改动文件的右键菜单，最下面是这个文件的自定义命令（选了几个的没有）。 */
function rowMenu(row: FileRow, area: Area, picked: string[]): MenuEntry[] {
  // 自定义命令、插件的命令只对一个在的文件
  const one = picked.length <= 1 && row.kind !== "deleted";
  return [
    ...rowItems(row, area, picked),
    ...(one ? customItems("file", { file: row.path }) : []),
    ...(one && !row.submodule ? commandItems({ kind: "file", path: fullPath(repoPath.value, row.path) }) : []),
  ];
}

function rowItems(row: FileRow, area: Area, picked: string[]): MenuEntry[] {
  const many = picked.length > 1;
  const patch: MenuEntry[] = row.kind === "conflicted" ? [] : [{ sep: true }, ...patchItems(entrySource(area, picked))];
  const copy: MenuEntry = { text: t("复制路径"), run: () => void copyText(row.path) };
  // 删掉的、子模块没有文件可开
  const files: MenuEntry[] =
    row.kind === "deleted" || row.submodule
      ? []
      : [{ text: t("在文件页中打开"), run: () => openInFiles(repoPath.value, row.path) }];
  if (area === "staged") {
    return [
      many
        ? { text: tf("取消暂存 {count} 个文件", { count: picked.length }), run: () => void unstage(picked) }
        : { text: t("取消暂存"), run: () => void unstage([row.path]) },
      { sep: true },
      ...(many ? [] : files),
      copy,
      ...patch,
    ];
  }
  if (many) {
    return [
      { text: tf("暂存 {count} 个文件", { count: picked.length }), run: () => void stage(picked) },
      { text: tf("贮藏 {count} 个文件…", { count: picked.length }), run: () => void stashPush(picked) },
      { sep: true },
      {
        text: tf("丢弃 {count} 个文件的改动…", { count: picked.length }),
        run: () => void discard(picked),
      },
      ...patch,
    ];
  }
  if (row.kind === "conflicted") {
    const [ours, theirs] = sideLabels();
    return [
      { text: t("在合并编辑器中解决…"), run: () => openMerge(row.path) },
      { sep: true },
      { text: tf("整个文件采用{ours}（ours）…", { ours }), run: () => void conflictTake(row.path, "ours") },
      { text: tf("整个文件采用{theirs}（theirs）…", { theirs }), run: () => void conflictTake(row.path, "theirs") },
      { text: t("标记为已解决"), run: () => void resolve(row.path) },
      { sep: true },
      ...files,
      copy,
    ];
  }
  const items: MenuEntry[] = [
    { text: t("暂存"), run: () => void stage([row.path]) },
    { text: tf("贮藏 {count} 个文件…", { count: 1 }), run: () => void stashPush([row.path]) },
  ];
  if (row.kind === "untracked") {
    items.push({
      text: t("添加到 .gitignore"),
      run: () => {
        const what = ask<Call>(() => current()!.ignore(row.path));
        if (what) void write(t("添加到 .gitignore"), what);
      },
    });
  }
  items.push(
    { sep: true },
    { text: t("丢弃改动…"), run: () => void discard([row.path]) },
    { sep: true },
    ...files,
    copy,
    ...patch,
  );
  return items;
}

/** 行尾一个字母是改动的种类；有冲突的写「冲突」（同电脑版 kind_mark）。 */
function KindMark(props: { row: FileRow; conflict: boolean }) {
  return props.conflict ? <span class="km w">{t("冲突")}</span> : <span class="km">{props.row.letter}</span>;
}

/** 这个文件有几条批注。 */
function NoteBadge(props: { path: string }) {
  const count = notesOf(repoPath.value).filter((note) => note.path === props.path).length;
  if (count === 0) return null;
  return (
    <span class="gnb">
      <Icon name="msgText" />
      {count}
    </span>
  );
}

/** 按目录排时往右缩进几层（同电脑版 file_row：左 10，每层 14）。 */
const rowIndent = (depth: number | null | undefined) => (depth ? { paddingLeft: `${10 + depth * 14}px` } : undefined);

function SingleRow(props: { one: Merged; on: boolean; multi: boolean; depth: number | null; press: (event: MouseEvent) => void; menu: (event: MouseEvent) => void; toggle: () => void }) {
  const { one } = props;
  const state = stagedOf(one);
  const row = (one.staged ?? one.unstaged)!;
  const conflict = one.unstaged?.kind === "conflicted";
  let part: [string, string] | null = null;
  if (state === "part") {
    const a = lineCounts.value.staged[one.path];
    const b = lineCounts.value.unstaged[one.path];
    const done = a ? a[0] + a[1] : 0;
    const total = done + (b ? b[0] + b[1] : 0);
    part = a && b && total > 0 ? [`${done}/${total}`, tf("已暂存 {staged}/{total} 行", { staged: done, total })] : [t("部分"), t("点击复选框暂存其余改动")];
  }
  const tip = state === "all" ? t("取消暂存此文件") : state === "part" ? t("暂存其余的改动") : conflict ? t("标记为已解决") : t("暂存此文件");
  return (
    <div
      class={`gfr ${props.on ? "on" : ""} ${props.multi ? "multi" : ""}`}
      data-area="single"
      data-path={one.path}
      style={rowIndent(props.depth)}
      onClick={props.press}
      onContextMenu={props.menu}
    >
      <TriCheck state={state} title={tip} onClick={props.toggle} />
      <FileName path={one.path} oldPath={row.old_path} bare={props.depth != null} />
      <NoteBadge path={one.path} />
      {part && (
        <span class="part" title={part[1]}>
          {part[0]}
        </span>
      )}
      <KindMark row={row} conflict={conflict} />
    </div>
  );
}

function Row(props: {
  row: FileRow;
  area: Area;
  on: boolean;
  multi: boolean;
  /** 批注记在工作区的那份上：已暂存的一份只在没有未暂存的改动时标 */
  noted: boolean;
  press: (event: MouseEvent) => void;
  menu: (event: MouseEvent) => void;
  toggle: () => void;
  depth: number | null;
}) {
  const { row, area } = props;
  const conflict = row.kind === "conflicted";
  return (
    <div
      class={`gfr ${props.on ? "on" : ""} ${props.multi ? "multi" : ""}`}
      data-area={area}
      data-path={row.path}
      style={rowIndent(props.depth)}
      onClick={props.press}
      onDblClick={() => (area === "unstaged" ? stageOne(row) : void unstage([row.path]))}
      onContextMenu={props.menu}
    >
      <TriCheck
        state={area === "staged" ? "all" : "none"}
        title={area === "staged" ? t("取消暂存此文件") : conflict ? t("标记为已解决") : t("暂存此文件")}
        onClick={props.toggle}
      />
      <FileName path={row.path} oldPath={row.old_path} bare={props.depth != null} />
      {props.noted && <NoteBadge path={row.path} />}
      <KindMark row={row} conflict={conflict} />
    </div>
  );
}

/** 「⋯」里的「隐藏未跟踪的文件」：记在这个浏览器里 */
const hideUntracked = signal(localStorage.getItem("kuai.git.hideUntracked") === "1");
function setHideUntracked(on: boolean): void {
  hideUntracked.value = on;
  localStorage.setItem("kuai.git.hideUntracked", on ? "1" : "0");
}

/** 藏起来了几个未跟踪的文件：列表下面说一声，旁边可以直接显示回来。 */
function HiddenNote(props: { n: number }) {
  if (props.n === 0) return null;
  return (
    <div class="ghid">
      <span>{tf("已隐藏 {n} 个未跟踪的文件", { n: props.n })}</span>
      <button class="lnk" onClick={() => setHideUntracked(false)}>
        {t("显示")}
      </button>
    </div>
  );
}

/** 「已暂存单独列出」不勾：未暂存、已暂存合成一个列表（按仓库记，同电脑版 changes_single.rs） */
const singleTick = signal(0);
const singleKey = (repo: string) => keyed(`kuai.git.single:${repo}`);
function singleOn(repo: string): boolean {
  void singleTick.value;
  return localStorage.getItem(singleKey(repo)) === "1";
}
function setSingle(repo: string, on: boolean): void {
  if (on) localStorage.setItem(singleKey(repo), "1");
  else localStorage.removeItem(singleKey(repo));
  singleTick.value += 1;
}

/** 单列表的一行：同一路径的未暂存、已暂存两份合在一起。 */
interface Merged {
  path: string;
  unstaged?: FileRow;
  staged?: FileRow;
}

type Staged = "none" | "part" | "all";

function stagedOf(one: Merged): Staged {
  return one.staged ? (one.unstaged ? "part" : "all") : "none";
}

function mergeRows(unstaged: FileRow[], staged: FileRow[]): Merged[] {
  const map = new Map<string, Merged>();
  for (const row of unstaged) map.set(row.path, { path: row.path, unstaged: row });
  for (const row of staged) {
    const one = map.get(row.path);
    if (one) one.staged = row;
    else map.set(row.path, { path: row.path, staged: row });
  }
  return [...map.values()].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
}

/** 方框：没暂存、部分暂存（—）、全部暂存（✓）。 */
function TriCheck(props: { state: Staged; title: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button
      class={`tri t-${props.state}`}
      role="checkbox"
      aria-checked={props.state === "all" ? "true" : props.state === "part" ? "mixed" : "false"}
      title={props.title}
      disabled={props.disabled || !!busy.value}
      onClick={(event) => {
        event.stopPropagation();
        props.onClick();
      }}
      onDblClick={(event) => event.stopPropagation()}
    >
      {props.state !== "none" && <Icon name={props.state === "all" ? "check" : "min"} />}
    </button>
  );
}

/** 点方框：有没暂存完的就整个暂存，都已暂存了就取消暂存。几个一起时（`batch`）冲突的不跟着暂存；只点名一个冲突文件才是
 *  「标记为已解决」。 */
function toggleMerged(list: Merged[], batch = list.length > 1): void {
  if (list.length === 0) return;
  if (list.every((one) => stagedOf(one) === "all")) {
    void unstage(list.map((one) => one.path));
    return;
  }
  const rest = list.filter((one) => stagedOf(one) !== "all");
  if (batch) stageShown(rest.flatMap((one) => one.unstaged ?? []));
  else if (rest[0].unstaged) stageOne(rest[0].unstaged);
}

// ---------- 提交框 ----------

const RECENT_MAX = 10;

function recentKey(): string {
  return `kuai.git.recent:${repoPath.value}`;
}

function recent(): string[] {
  try {
    return JSON.parse(localStorage.getItem(recentKey()) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function remember(message: string): void {
  const list = [message, ...recent().filter((one) => one !== message)].slice(0, RECENT_MAX);
  localStorage.setItem(recentKey(), JSON.stringify(list));
}

interface Ident {
  name: string;
  email: string;
}

async function setAuthor(now: Ident | null, note?: string): Promise<boolean> {
  const got = await form({
    title: t("设置提交作者"),
    body: note,
    fields: [
      { name: "name", label: t("名称"), value: now?.name ?? "" },
      { name: "email", label: t("邮箱"), value: now?.email ?? "" },
      { name: "global", check: true, label: t("用于该主机上的所有仓库"), value: false },
    ],
    action: t("保存"),
    validate: (values) => (values.name === "" ? "" : values.email === "" ? t("请填写邮箱") : null),
  });
  if (!got) return false;
  const what = writeCall("repo.ident.set", {
    name: String(got.name),
    email: String(got.email),
    ...(got.global === true ? { global: true } : {}),
  });
  if (!what) return false;
  return (await write(t("设置提交作者"), what)).ok;
}

/** 提交框收成一行（同电脑版 compact_commit：窗口窄于 900，或标题栏以下矮于 640）。 */
function useCompactCommit(): boolean {
  const get = () => innerWidth < 900 || innerHeight - 40 < 640;
  const [small, setSmall] = useState(get);
  useEffect(() => {
    const resize = () => setSmall(get());
    addEventListener("resize", resize);
    return () => removeEventListener("resize", resize);
  }, []);
  return small;
}

/** 提交框上下的提醒（同电脑版 impact::note）：黄框、三角，一句话，下面可以有按钮。 */
function CommitNote(props: { text: string; children?: ComponentChildren }) {
  return (
    <div class="cwarn">
      <Icon name="warn" />
      <div>
        <p>{props.text}</p>
        {props.children}
      </div>
    </div>
  );
}

/** 说明框随内容增高，三行到十行；再多在框里滚。 */
function MessageBox(props: { value: string; compact: boolean; readOnly: boolean; onInput: (text: string) => void; onCommit: () => void }) {
  const area = useRef<HTMLTextAreaElement | null>(null);
  const [width, watch] = useWidth();
  const ref = useCallback((el: HTMLTextAreaElement | null) => {
    area.current = el;
    watch(el);
  }, []);
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "";
    if (!props.compact && el.scrollHeight > el.clientHeight) el.style.height = `${el.scrollHeight}px`;
  }, [props.value, props.compact, width]);
  return (
    <textarea
      ref={ref}
      // 收成一行时放不下长的
      placeholder={props.compact ? t("提交说明") : t("提交说明（首行为标题）")}
      aria-label={t("提交说明")}
      value={props.value}
      readOnly={props.readOnly}
      spellcheck={false}
      onInput={(event) => props.onInput(event.currentTarget.value)}
      onKeyDown={(event) => {
        if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && !event.isComposing) {
          event.preventDefault();
          props.onCommit();
        }
      }}
    />
  );
}

function CommitCard() {
  const path = repoPath.value;
  const box = commitBox(path);
  const text = box.text.value;
  const setText = (next: string | ((old: string) => string)) => {
    box.text.value = typeof next === "string" ? next : next(box.text.value);
  };
  const amend = box.amend.value;
  /** 窄、矮的窗口里点了展开 */
  const [open, setOpen] = useState(false);
  const small = useCompactCommit();
  const compact = small && !open;
  /** 勾了「修改上次提交」、上次提交已经在这些远程上（同电脑版 amend_pushed） */
  const [pushedTo, setPushedTo] = useState<string[]>([]);
  const [ident, setIdent] = useState<Ident | null | undefined>(undefined);
  const now = head.value;
  const list = changes.value;
  const round = generation.value;
  const loadIdent = () => {
    const live = connection();
    if (!live || !path) return;
    live.call<{ author?: Ident }>("repo.ident", { repo: path }).then(
      (got) => setIdent(got.author ?? null),
      () => undefined,
    );
  };
  useEffect(() => {
    setIdent(undefined);
    loadIdent();
  }, [path, round]);
  // 上次提交已经推送过的：提交框下面先说一声，提交时还会再问
  useEffect(() => {
    setPushedTo([]);
    const live = connection();
    if (!amend || !live || !path) return;
    let gone = false;
    live.call<{ items: string[] }>("repo.branch.contains", { repo: path, commit: "HEAD", remote: true }).then(
      (got) => !gone && setPushedTo(got.items),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [amend, path, round]);
  useEffect(() => {
    if (identTick.value > 0) loadIdent();
  }, [identTick.value]);
  const merging = banner.value?.op === "merge";
  // 拆分：要拆的提交的改动放回工作区以后，说明框空着就先填上它原来的说明，免得重写（每个提交填一次）
  const paused = now?.rebase;
  const splitting = paused?.amend && paused.stopped && paused.split?.includes(paused.stopped) && !now?.split_pending ? paused.stopped : "";
  useEffect(() => {
    if (!splitting || box.split === splitting || !path) return;
    box.split = splitting;
    void commitMessage(path, splitting).then((message) => message && setText((old) => (old.trim() === "" ? message : old)));
  }, [splitting, path]);
  // 合并停下了：说明框空着就填上 git 准备好的合并说明
  useEffect(() => {
    const live = connection();
    if (!merging || !live || !path) return;
    live.call<{ message?: string }>("repo.op.message", { repo: path }).then(
      (got) => got.message && setText((old) => (old.trim() === "" ? got.message!.trimEnd() : old)),
      () => undefined,
    );
  }, [merging, path, round]);
  const staged = list?.staged_total ?? 0;

  const toggleAmend = async () => {
    const next = !amend;
    box.amend.value = next;
    if (!next) {
      if (box.filled !== null && box.filled === text) setText("");
      box.filled = null;
      return;
    }
    const live = connection();
    if (!live || text.trim() !== "") return;
    try {
      const got = await live.call<{ items: { message: string }[] }>("repo.commit.get", { repo: path, ids: ["HEAD"] });
      const message = got.items[0]?.message.trimEnd() ?? "";
      setText((old) => {
        if (old.trim() !== "" || !box.amend.value) return old;
        box.filled = message;
        return message;
      });
    } catch {
      // 还没有提交：没有可修改的
    }
  };

  const commit = async (options: { push?: boolean; noVerify?: boolean } = {}) => {
    if (busy.value) return;
    const sent = text;
    const mine = current();
    if (!mine) return;
    const what = ask<Call>(() => mine.commit(sent, amend, options.noVerify ?? false));
    if (!what) return;
    if (amend) {
      // 上次提交已经推送过的，先确认
      const live = connection();
      const remotes = await live
        ?.call<{ items: string[] }>("repo.branch.contains", { repo: path, commit: "HEAD", remote: true })
        .then((got) => got.items)
        .catch(() => [] as string[]);
      if (remotes && remotes.length > 0) {
        const ok = await confirm({
          title: t("修改已推送的提交？"),
          body: tf(
            "上次提交 {head} 已推送到 {remotes}。修改后需要强制推送；其他人如已基于它继续提交，将与修改后的提交分叉。",
            { head: (now?.head ?? "").slice(0, 8), remotes: remotes.join(t("、")) },
          ),
          action: t("修改提交"),
        });
        if (!ok) return;
      }
    }
    const label = amend ? t("修改提交") : t("提交");
    // 修改上次提交当场能撤销：改动回到暂存区（--soft）
    const before = amend ? undoPoint() : null;
    const point = before && { ...before, soft: true };
    const end = await write(label, what, { live: true, quiet: true });
    if (!end.ok) {
      // 没设置作者时直接弹出设置框（提交说明还在，设好再提交）；git 的报错跟着主机的语言变，不按文字认
      const live = connection();
      const author = await live
        ?.call<{ author?: Ident }>("repo.ident", { repo: path })
        .then((got) => got.author ?? null)
        .catch(() => undefined);
      if (author === null && !end.changed && !end.cancelled) {
        setIdent(null);
        if (await setAuthor(null, t("提交失败：未设置作者。请填写名称和邮箱；提交说明已保留。"))) loadIdent();
        return;
      }
      // 装着钩子、又不是提交自己出的错：按钩子没通过报（已经跳过钩子了还失败，就不是钩子的事）
      if (!options.noVerify && !end.changed && !end.cancelled) {
        const hooks = await hooksPresent(path, COMMIT_HOOKS);
        if (hooks.length > 0 && !commitFailedWithoutHook(end.detail || end.hint || "")) {
          const names = hooks.join(t("、"));
          say({
            text: tf("{names} 钩子未通过，未提交。", { names }),
            sticky: true,
            actions: [
              ...(end.op ? [{ label: t("查看输出"), run: () => (activityOpen.value = { repo: path, op: end.op }) }] : []),
              {
                label: t("跳过钩子并提交…"),
                run: () =>
                  void confirm({
                    title: t("跳过钩子并提交？"),
                    body: tf("仅本次提交跳过 {names} 钩子（--no-verify）。", { names }),
                    action: t("跳过钩子并提交"),
                  }).then((ok) => ok && void commit({ ...options, noVerify: true })),
              },
            ],
          });
          return;
        }
      }
      report(end);
      return;
    }
    remember(sent.trim());
    // 提交期间又接着打字的：留着，只把「修改上次提交」取消掉
    setText((old) => (old === sent ? "" : old));
    box.amend.value = false;
    box.filled = null;
    clearWriting(box);
    if (point && !options.push) notifyWritten(t("已修改上次提交"), point, end);
    if (options.push) void push();
  };

  // 首行按字算（同电脑版 chars().count()），不按 UTF-16 码元
  const title = [...text.split("\n")[0].trimEnd()].length;
  const writing = useWriting(box, amend || staged > 0);
  const can = !writing.busy && (amend || staged > 0);
  // 不在任何分支上：变基、挑拣这些进行中的操作也会这样，那时不提醒（同电脑版）
  const detached = !!(now?.ready && now.detached && now.head && !now.op);
  const working = busy.value?.label;
  const committing = working === t("提交") || working === t("修改提交");
  const label = amend ? t("修改提交") : staged > 0 ? tf("提交（{n}）", { n: staged }) : t("提交");
  // 还没有提交的仓库：没有可修改的
  const unborn = now?.ready === true && !now.head;
  const input = (
    <MessageBox value={text} compact={compact} readOnly={writing.busy} onInput={setText} onCommit={() => commitKey?.()} />
  );
  // 没写说明、没有已暂存的改动时提交会说原因
  commitKey = () => {
    if (!writing.busy) void commit();
  };
  commitSkipHooks = () => {
    if (!writing.busy) void commit({ noVerify: true });
  };
  return (
    <div class={`cbox ${compact ? "compact" : ""}`}>
      {detached && (
        <CommitNote text={tf("分离的 HEAD（{head}）。在此提交后切换分支，新提交将不属于任何分支。", { head: (now?.head ?? "").slice(0, 8) })}>
          <div class="cwarn-b">
            <button class="btn xs" onClick={() => void newBranch()}>
              {t("新建分支…")}
            </button>
            <span>{t("提交到新分支")}</span>
          </div>
        </CommitNote>
      )}
      {compact ? (
        // 窗口窄、矮：一行（说明、提交、展开），点 ⌃ 展开完整的提交框（同电脑版）
        <div class="cline">
          {input}
          <span class={`cbtn ${can ? "" : "off"}`}>
            <button disabled={!can || committing} onClick={() => void commit()}>
              {committing && <i class="spin sm" />}
              {label}
            </button>
          </span>
          <button class="ib" title={t("展开提交框")} onClick={() => setOpen(true)}>
            <Icon name="chevUp" />
          </button>
        </div>
      ) : (
        <div class="ccard">
          {amend && (
            <div class="cam">
              <Icon name="pencil" />
              <span>{t("修改上次提交")}</span>
              <button class="ib" title={t("取消")} onClick={() => void toggleAmend()}>
                <Icon name="x" />
              </button>
            </div>
          )}
          <div class="ctop">
            {input}
            {small && (
              <button class="ib" title={t("收起提交框")} onClick={() => setOpen(false)}>
                <Icon name="down" />
              </button>
            )}
          </div>
          <div class="row">
            {!merging && <CommitWriter repo={path} look={writing} />}
            <Popup
              align="left"
              up
              class="recent"
              button={(open, toggle) => (
                <button class={`ib ${open ? "on" : ""}`} title={t("最近使用")} disabled={writing.busy} onClick={toggle}>
                  <Icon name="clock" />
                </button>
              )}
            >
              {(close) => {
                const list = recent();
                if (list.length === 0) return <div class="gnone">{t("暂无最近的说明")}</div>;
                return (
                  <>
                    {list.map((message) => (
                      <Item
                        key={message}
                        text={message.split("\n")[0]}
                        onClick={() => {
                          setText(message);
                          close();
                        }}
                      />
                    ))}
                  </>
                );
              }}
            </Popup>
            <span class="sp" />
            {title > 0 && (
              <span class={`clen ${title > 72 ? "bad" : title > 50 ? "w" : ""}`} title={t("首行建议不超过 50 字符，最多 72 字符")}>
                {title}/50
              </span>
            )}
            <span class={`cbtn ${can ? "" : "off"}`}>
              <button title="Ctrl+Enter" disabled={!can || committing} onClick={() => void commit()}>
                {committing && <i class="spin sm" />}
                {label}
              </button>
              <Popup
                up
                button={(_, toggle) => (
                  <button aria-label={t("更多")} onClick={toggle}>
                    <Icon name="down" />
                  </button>
                )}
              >
                {(close) => {
                  const item = (text: string, disabled: boolean, run: () => void, on = false) => (
                    <Item
                      text={text}
                      disabled={disabled}
                      on={on}
                      onClick={() => {
                        close();
                        run();
                      }}
                    />
                  );
                  const held = writing.busy || !!busy.value;
                  return (
                    <>
                      {item(amend ? t("修改上次提交并推送") : t("提交并推送"), !can || held, () => void commit({ push: true }))}
                      <div class="psep" />
                      {item(t("修改上次提交"), held || unborn, () => void toggleAmend(), amend)}
                      {/* 把已暂存的改动补进更早的提交，不新增提交 */}
                      {item(t("并入之前的提交…"), held || amend || staged === 0, () => void openFixup())}
                      <div class="psep" />
                      {item(amend ? t("修改上次提交，跳过钩子（--no-verify）") : t("提交，跳过钩子（--no-verify）"), !can || held, () => void commit({ noVerify: true }))}
                    </>
                  );
                }}
              </Popup>
            </span>
          </div>
        </div>
      )}
      {/* 正在写说明时是写到哪了；不然列表截断了说一声，没设作者的给「设置…」 */}
      {writing.line ? (
        <div class="chint">
          <span class={writing.line.bad ? "bad" : ""} title={writing.line.text}>
            {writing.line.text}
          </span>
          {writing.line.button && (
            <button class="lnk" onClick={() => writing.line && writingAct(box, path, writing.line.act)}>
              {writing.line.button}
            </button>
          )}
        </div>
      ) : list?.truncated ? (
        <div class="chint">
          <span title={list.truncated}>{list.truncated}</span>
        </div>
      ) : (
        ident === null && (
          <div class="chint">
            <span class="bad">{t("未设置提交作者")}</span>
            <button class="lnk" onClick={() => void setAuthor(null).then((saved) => saved && loadIdent())}>
              {t("设置…")}
            </button>
          </div>
        )
      )}
      {amend && pushedTo.length > 0 && (
        <CommitNote
          text={tf("上次提交 {head} 已推送到 {remotes}。修改后需要强制推送；其他人如已基于它继续提交，将与修改后的提交分叉。", {
            head: (now?.head ?? "").slice(0, 8),
            remotes: pushedTo.join(t("、")),
          })}
        />
      )}
    </div>
  );
}

// ---------- 整页 ----------

export function ChangesPane() {
  const list = changes.value;
  const pick = selected.value;
  const [multi, setMulti] = useState<Multi | null>(null);
  /** 单列表里多选着的 */
  const [singleMulti, setSingleMulti] = useState<Set<string>>(new Set());
  const [split, toggleSplit] = useSplit();
  const [pickedLines, setPickedLines] = useState<[number, number][]>([]);
  const beat = rtick.value;
  const small = narrow.value;
  const single = singleOn(repoPath.value);
  /** 过滤框开着：占「更改 N」的位置 */
  const [finding, setFinding] = useState(changesFilter.value !== "");
  /** 文件列表多宽（分隔条拖的，同电脑版 changes_list） */
  const [listW, setListW, resetListW] = useSize("kuai.git.listW", 300);
  const [mainW, mainRef] = useWidth();
  const listBox = useRef<HTMLDivElement | null>(null);
  /** Shift 连选从哪个文件开始（同电脑版 anchor） */
  const anchor = useRef<string | null>(null);
  // 窄屏一次一栏：进来先看文件列表
  useEffect(() => {
    if (narrow.value) selected.value = null;
  }, []);
  /** 选中的文件在它那一栏的第几个：它不在了就选同一位置的下一个 */
  const at = useRef(0);
  // 仓库变了：行数、选中文件的改动跟着重读；选中的文件不在了就换一个
  useEffect(() => {
    if (!list) return;
    loadCounts();
    // 隐藏了未跟踪的：选中的被藏起来就换一个（同电脑版）
    const rows = (area: Area) => (area === "unstaged" ? list.unstaged.filter((row) => !hideUntracked.value || row.kind !== "untracked") : list.staged);
    const wanted = wantedChange.value;
    if (wanted?.repo === repoPath.value) {
      wantedChange.value = null;
      const area = (["unstaged", "staged"] as Area[]).find((one) => rows(one).some((row) => row.path === wanted.path));
      if (area && (pick?.area !== area || pick.path !== wanted.path)) {
        selected.value = { area, path: wanted.path };
        return;
      }
    }
    const index = pick ? rows(pick.area).findIndex((row) => row.path === pick.path) : -1;
    if (pick && index >= 0) {
      at.current = index;
      void loadDiff();
      return;
    }
    // 窄屏一次一栏：没有选中的就留在文件列表
    if (small) {
      selected.value = null;
      return;
    }
    const first = (area: Area): Picked | null => {
      const row = rows(area)[0];
      return row ? { area, path: row.path } : null;
    };
    if (!pick) {
      selected.value = first("unstaged") ?? first("staged");
      return;
    }
    // 同一栏里同一位置的下一个（接着暂存下一个）；这一栏空了就跟到另一栏
    const same = rows(pick.area);
    const other: Area = pick.area === "unstaged" ? "staged" : "unstaged";
    const next = same[Math.min(at.current, same.length - 1)];
    const moved = rows(other).find((row) => row.path === pick.path);
    // 单列表：暂存了（或取消暂存了）还是这一行，右边换成另一份
    if (single && moved) {
      selected.value = { area: other, path: moved.path };
      return;
    }
    selected.value = next ? { area: pick.area, path: next.path } : moved ? { area: other, path: moved.path } : first(other);
  }, [beat, pick?.area, pick?.path, small, hideUntracked.value, single]);
  useEffect(() => setPickedLines([]), [pick?.area, pick?.path]);

  // 第一份还没到：不说「无改动」
  if (!list || !head.value?.ready) return <div class="gmain" ref={mainRef} />;
  // 一个改动都没有：左边说一声，右边不画
  const clean = list.unstaged_total + list.staged_total === 0;
  // 「显示」里隐藏了未跟踪的文件：不列（同电脑版）
  const rows = (area: Area) => (area === "unstaged" ? list.unstaged.filter((row) => !hideUntracked.value || row.kind !== "untracked") : list.staged);
  /** 这一栏列出来的文件，按页面上的顺序（过滤掉的、藏起来的、收起的目录里的不算，同电脑版 file_order） */
  const orderOf = (area: Area | "single"): string[] =>
    Array.from(listBox.current?.querySelectorAll<HTMLElement>(`.gfr[data-area="${area}"]`) ?? [], (el) => el.dataset.path ?? "");
  const between = (area: Area | "single", from: string, to: string): Set<string> => {
    const order = orderOf(area);
    const a = order.indexOf(from);
    const b = order.indexOf(to);
    if (a < 0 || b < 0) return new Set([to]);
    return new Set(order.slice(Math.min(a, b), Math.max(a, b) + 1));
  };
  const reveal = (area: Area | "single", path: string) =>
    listBox.current?.querySelector(`.gfr[data-area="${area}"][data-path="${CSS.escape(path)}"]`)?.scrollIntoView({ block: "nearest" });
  const press = (area: Area, row: FileRow, event: MouseEvent) => {
    if ((event.ctrlKey || event.metaKey) && (!multi || multi.area === area)) {
      const paths = new Set(multi?.paths ?? (pick?.area === area ? [pick.path] : []));
      if (paths.has(row.path)) paths.delete(row.path);
      else paths.add(row.path);
      setMulti({ area, paths });
      anchor.current = row.path;
    } else if (event.shiftKey && pick?.area === area) {
      setMulti({ area, paths: between(area, anchor.current ?? pick.path, row.path) });
      return;
    } else {
      setMulti(null);
      anchor.current = row.path;
    }
    selected.value = { area, path: row.path };
  };
  /** 选着的文件：多选着的（同一栏两个以上），不然是选中的那一个 */
  const chosen = (): { area: Area; paths: string[] } | null => {
    if (!pick) return null;
    if (multi && multi.area === pick.area && multi.paths.size > 1) return { area: pick.area, paths: orderOf(pick.area).filter((path) => multi.paths.has(path)) };
    return { area: pick.area, paths: [pick.path] };
  };
  /** 空格、回车：暂存或取消暂存选着的文件（同电脑版 toggle_selected_files） */
  const toggleChosen = () => {
    const got = chosen();
    if (!got) return;
    if (got.area === "staged") void unstage(got.paths);
    else stageRows(rows("unstaged").filter((row) => got.paths.includes(row.path)));
  };
  /** 上下键换文件，Shift 连选；到头了往下从未暂存跨到已暂存，往上反过来（同电脑版 move_file_selection） */
  const step = (down: boolean, extend: boolean) => {
    if (!pick) {
      const area: Area = orderOf("unstaged").length ? "unstaged" : "staged";
      const first = orderOf(area)[0];
      if (first) selected.value = { area, path: first };
      return;
    }
    let area = pick.area;
    const order = orderOf(area);
    const index = order.indexOf(pick.path);
    let next: string | undefined = index < 0 ? order[0] : order[down ? index + 1 : index - 1];
    if (next === undefined && index >= 0 && !extend && down === (area === "unstaged")) {
      area = down ? "staged" : "unstaged";
      const other = orderOf(area);
      next = down ? other[0] : other[other.length - 1];
    }
    if (next === undefined) return;
    if (extend) {
      const paths = between(area, anchor.current ?? pick.path, next);
      setMulti(paths.size > 1 ? { area, paths } : null);
    } else {
      setMulti(null);
      anchor.current = next;
    }
    selected.value = { area, path: next };
    reveal(area, next);
  };
  // 单列表（同电脑版 changes_single.rs）：一行是一个文件的两份
  const mergedNow = () => mergeRows(rows("unstaged"), rows("staged"));
  const singleChosen = (): Merged[] => {
    const all = mergedNow();
    if (singleMulti.size > 1) return all.filter((one) => singleMulti.has(one.path));
    return all.filter((one) => one.path === pick?.path);
  };
  const singleSelect = (one: Merged) => {
    // 已经选着它、正看着另一份（部分暂存的切过）就不换
    const keep = pick?.path === one.path && (pick.area === "unstaged" ? one.unstaged : one.staged);
    selected.value = { area: keep ? pick!.area : one.unstaged ? "unstaged" : "staged", path: one.path };
  };
  const singleStep = (down: boolean, extend: boolean) => {
    const order = orderOf("single");
    const index = pick ? order.indexOf(pick.path) : -1;
    const next = index < 0 ? order[0] : order[down ? index + 1 : index - 1];
    if (next === undefined) return;
    if (extend) {
      const paths = between("single", anchor.current ?? pick?.path ?? next, next);
      setSingleMulti(paths.size > 1 ? paths : new Set());
    } else {
      setSingleMulti(new Set());
      anchor.current = next;
    }
    const one = mergedNow().find((row) => row.path === next);
    if (one) singleSelect(one);
    reveal("single", next);
  };
  const singleDiscard = () => {
    const paths = singleChosen()
      .filter((one) => one.unstaged)
      .map((one) => one.path);
    if (paths.length) void discard(paths);
  };
  /** 文件列表上的按键（同电脑版 changes_key）；输入框里的不管 */
  const keys = (event: KeyboardEvent) => {
    if ((event.target as HTMLElement).closest("input, textarea, select, [contenteditable='true']")) return;
    const mod = event.ctrlKey || event.metaKey;
    const key = event.key;
    if (key === "z" && mod && !event.shiftKey) {
      if (!undoLast()) return;
    } else if (key === "Enter" && mod) {
      commitKey?.();
    } else if (key === "ArrowUp" || key === "ArrowDown") {
      if (single) singleStep(key === "ArrowDown", event.shiftKey);
      else step(key === "ArrowDown", event.shiftKey);
    } else if ((key === " " || key === "Enter") && !mod) {
      if (single) toggleMerged(singleChosen());
      else toggleChosen();
    } else if (key === "Delete") {
      if (single) singleDiscard();
      else {
        const got = chosen();
        if (got?.area === "unstaged") void discard(got.paths);
      }
    } else if (key === "ArrowRight" && !single) {
      // 到右边的改动里按行操作
      listBox.current?.closest(".gmain")?.querySelector<HTMLElement>(".dcard")?.focus();
    } else if (key === "a" && mod) {
      if (single) {
        const all = new Set(orderOf("single"));
        setSingleMulti(all.size > 1 ? all : new Set());
      } else if (pick) {
        // 全选这一栏里看得见的
        const all = new Set(orderOf(pick.area));
        setMulti(all.size > 1 ? { area: pick.area, paths: all } : null);
      }
    } else {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
  };
  // 多选着几个（同一栏两个以上）：标题上的按钮、点方框都对选中的做
  const pickedIn = (area: Area) => (multi && multi.area === area && multi.paths.size > 1 ? multi.paths.size : 0);
  const pickedOf = (area: Area, row: FileRow): string[] =>
    multi && multi.area === area && multi.paths.has(row.path) && multi.paths.size > 1
      ? rows(area)
          .filter((one) => multi.paths.has(one.path))
          .map((one) => one.path)
      : [row.path];
  const filtering = changesFilter.value.trim() !== "";
  /** 右键一行：先选中它；在多选里的保持多选，对选中的几个做 */
  const section = (area: Area) => (
    <FileList
      items={rows(area)}
      filtering={filtering}
      indent={10}
      scroll
      render={(row, depth) => {
        const inMulti = pickedIn(area) > 0 && multi!.paths.has(row.path);
        return (
          <Row
            key={row.path}
            row={row}
            area={area}
            depth={depth}
            on={pick?.area === area && pick.path === row.path}
            multi={inMulti}
            noted={area === "unstaged" || !list.unstaged.some((one) => one.path === row.path)}
            press={(event) => press(area, row, event)}
            toggle={() => (inMulti ? toggleChosen() : area === "staged" ? void unstage([row.path]) : stageOne(row))}
            menu={(at) => {
              if (!inMulti) {
                setMulti(null);
                anchor.current = row.path;
                selected.value = { area, path: row.path };
              }
              menu(at, rowMenu(row, area, pickedOf(area, row)));
            }}
          />
        );
      }}
    />
  );
  const pressSingle = (one: Merged, event: MouseEvent) => {
    setMulti(null);
    if (event.ctrlKey || event.metaKey) {
      const paths = new Set(singleMulti.size > 1 ? singleMulti : pick ? [pick.path] : []);
      if (paths.has(one.path)) paths.delete(one.path);
      else paths.add(one.path);
      setSingleMulti(paths);
      anchor.current = one.path;
    } else if (event.shiftKey && pick) {
      setSingleMulti(between("single", anchor.current ?? pick.path, one.path));
      return;
    } else {
      setSingleMulti(new Set());
      anchor.current = one.path;
    }
    singleSelect(one);
  };
  const singleSection = () => (
    <FileList
      items={merged}
      filtering={filtering}
      indent={10}
      scroll
      render={(one, depth) => {
        const inMulti = singleMulti.size > 1 && singleMulti.has(one.path);
        return (
          <SingleRow
            key={one.path}
            one={one}
            depth={depth}
            on={pick?.path === one.path}
            multi={inMulti}
            press={(event) => pressSingle(one, event)}
            toggle={() => toggleMerged(inMulti ? singleChosen() : [one])}
            menu={(at) => {
              if (!inMulti) {
                setSingleMulti(new Set());
                anchor.current = one.path;
                singleSelect(one);
              }
              // 对选中的几个：未暂存的那几份
              const many = inMulti ? singleChosen().filter((row) => row.unstaged) : [];
              if (many.length > 1) menu(at, rowMenu(many[0].unstaged!, "unstaged", many.map((row) => row.path)));
              else menu(at, rowMenu((one.unstaged ?? one.staged)!, one.unstaged ? "unstaged" : "staged", [one.path]));
            }}
          />
        );
      }}
    />
  );
  const hiddenUntracked = hideUntracked.value ? list.unstaged.filter((row) => row.kind === "untracked").length : 0;
  // 列出来的未暂存文件（藏着的未跟踪文件不算）
  const shownUnstaged = rows("unstaged");
  // 文件列表多宽（同电脑版 changes_list）：右边至少留 300 看改动，窗口窄于 1100、900 时最多 300、240（存的宽度不动）
  const vw = window.innerWidth;
  const widest = Math.max(220, (mainW || vw) - 300);
  const listShown = Math.min(Math.max(Math.min(listW, vw < 900 ? 240 : vw < 1100 ? 300 : Infinity), 220), widest);
  const merged = single ? mergedNow() : [];
  const stagedCount = merged.filter((one) => one.staged).length;
  const all: Staged =
    merged.length === 0 || merged.every((one) => stagedOf(one) === "none") ? "none" : merged.every((one) => stagedOf(one) === "all") ? "all" : "part";
  const idle = !busy.value;
  const closeFind = () => {
    setFinding(false);
    changesFilter.value = "";
    listBox.current?.focus();
  };
  /** 文件列表的「⋯」（同电脑版 list_menu） */
  const listMenu = (): MenuEntry[] => [
    { text: t("目录树"), on: fileTree.value, run: () => setFileTree(!fileTree.value) },
    { text: t("已暂存单独列出"), on: !single, run: () => setSingle(repoPath.value, !single) },
    { text: t("隐藏未跟踪的文件"), on: hideUntracked.value, run: () => setHideUntracked(!hideUntracked.value) },
    { sep: true },
    { text: t("全部暂存"), disabled: !idle || list.unstaged_total === 0, run: () => void stageAll(hideUntracked.value) },
    {
      text: t("全部丢弃…"),
      disabled: !idle || list.unstaged_total === 0,
      run: () => {
        // 列出来的；冲突的不动
        const paths = shownUnstaged.filter((row) => row.kind !== "conflicted").map((row) => row.path);
        if (paths.length > 0) void discard(paths);
      },
    },
    { text: t("贮藏…"), disabled: !idle, run: () => void stashPush() },
    { sep: true },
    { text: t("补丁"), children: patchMenu(list) },
  ];
  const latest = refs.value?.stashes[0];
  return (
    <div
      ref={mainRef}
      class={`gmain ${pick ? "has-file" : ""}`}
      // 补丁拖到整个「本地修改」上都算（同电脑版 drop_patch）
      onDragOver={(event) => {
        if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
      }}
      onDrop={(event) => {
        if (!event.dataTransfer?.files.length) return;
        event.preventDefault();
        dropPatch(event.dataTransfer.files);
      }}
    >
      <div class="gcol" style={small ? undefined : { width: `${listShown}px` }}>
        {clean ? (
          <div class="gclean">
            <Icon name="check" />
            <span>{head.value.head ? t("工作区无改动") : t("暂无提交")}</span>
            {latest && (
              <button class="btn sm" disabled={!idle} onClick={() => void stashPop(latest, true)}>
                {t("弹出最近的贮藏")}
              </button>
            )}
          </div>
        ) : (
          <>
            <div class="gtop">
              {single && (
                <TriCheck
                  state={all}
                  title={all === "all" ? (filtering ? t("取消暂存匹配的文件") : t("全部取消暂存")) : filtering ? t("暂存匹配的文件") : t("全部暂存")}
                  disabled={merged.length === 0}
                  onClick={() => toggleMerged(merged, true)}
                />
              )}
              {finding ? (
                <label class="gfilter">
                  <Icon name="listFilter" />
                  <input
                    ref={(el) => {
                      if (el && !el.dataset.met) {
                        el.dataset.met = "1";
                        el.focus();
                      }
                    }}
                    type="text"
                    placeholder={t("过滤文件…")}
                    value={changesFilter.value}
                    spellcheck={false}
                    onInput={(event) => (changesFilter.value = event.currentTarget.value)}
                    onKeyDown={(event) => {
                      if (event.key !== "Escape") return;
                      event.stopPropagation();
                      closeFind();
                    }}
                  />
                </label>
              ) : (
                <span class="gt">
                  <b>{t("更改")}</b>
                  <span>
                    {stagedCount > 0
                      ? tf("{n}/{total} 已暂存", { n: stagedCount, total: merged.length })
                      : single
                        ? merged.length
                        : shownUnstaged.length + list.staged.length}
                  </span>
                </span>
              )}
              {single && singleMulti.size > 1 && (
                <button class="btn sm ghost" disabled={!idle} onClick={singleDiscard}>
                  {t("丢弃…")}
                </button>
              )}
              <span class="gtb">
                <button class={`ib ${finding ? "on" : ""}`} aria-pressed={finding} title={t("过滤文件")} onClick={() => (finding ? closeFind() : setFinding(true))}>
                  <Icon name="listFilter" />
                </button>
                <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, listMenu(), { end: true })}>
                  <Icon name="more" />
                </button>
              </span>
            </div>
            <div class="glist" ref={listBox} tabIndex={0} onKeyDown={keys}>
              {single ? (
                <div class="gsec all">
                  {merged.length > 0 ? singleSection() : list.unstaged_total + list.staged_total !== hiddenUntracked && <div class="gnone">{t("没有匹配的文件")}</div>}
                  <HiddenNote n={hiddenUntracked} />
                </div>
              ) : (
                <>
                  <div class="gsec">
                    <div class="gs">
                      {t("未暂存")} <span>{shownUnstaged.length}</span>
                      <span class="sp" />
                      {/* 多选着的：对选中的几个；过滤框里有字：只作用于列出来的，名字写明几个（同电脑版） */}
                      {pickedIn("unstaged") ? (
                        <>
                          <button class="btn xs" disabled={!idle} onClick={toggleChosen}>
                            {tf("暂存选中的 {picked} 项", { picked: pickedIn("unstaged") })}
                          </button>
                          <button class="btn xs ghost" disabled={!idle} onClick={() => void discard(chosen()?.paths ?? [])}>
                            {t("丢弃…")}
                          </button>
                        </>
                      ) : (
                        <button class="btn xs ghost" disabled={!idle || shownUnstaged.length === 0} onClick={() => (filtering ? stageShown(shownUnstaged) : void stageAll(hideUntracked.value))}>
                          {filtering ? tf("暂存匹配的 {count} 项", { count: shownUnstaged.length }) : t("全部暂存")}
                        </button>
                      )}
                    </div>
                    {shownUnstaged.length > 0
                      ? section("unstaged")
                      : list.unstaged_total === 0
                        ? <div class="gnone">{t("工作区无改动")}</div>
                        : list.unstaged_total !== hiddenUntracked && <div class="gnone">{t("没有匹配的文件")}</div>}
                    <HiddenNote n={hiddenUntracked} />
                  </div>
                  <div class="gsec">
                    <div class="gs">
                      {t("已暂存")} <span>{list.staged.length}</span>
                      <span class="sp" />
                      {pickedIn("staged") ? (
                        <button class="btn xs" disabled={!idle} onClick={toggleChosen}>
                          {tf("取消暂存选中的 {picked} 项", { picked: pickedIn("staged") })}
                        </button>
                      ) : (
                        <button class="btn xs ghost" disabled={!idle || list.staged.length === 0} onClick={() => void unstage(filtering ? list.staged.map((row) => row.path) : [])}>
                          {filtering ? tf("取消暂存匹配的 {count} 项", { count: list.staged.length }) : t("全部取消暂存")}
                        </button>
                      )}
                    </div>
                    {list.staged.length > 0
                      ? section("staged")
                      : <div class="gnone">{list.staged_total === 0 ? t("暂无已暂存的改动") : t("没有匹配的文件")}</div>}
                  </div>
                </>
              )}
            </div>
          </>
        )}
        <CommitCard />
      </div>
      {!small && <Sash axis="x" value={listShown} min={220} max={widest} onChange={setListW} onReset={resetListW} />}
      {!clean && <FileDiff split={split} toggleSplit={toggleSplit} picked={pickedLines} setPicked={setPickedLines} single={single} />}
    </div>
  );
}

function FileDiff(props: {
  split: boolean;
  toggleSplit: () => void;
  picked: [number, number][];
  setPicked: (lines: [number, number][]) => void;
  single: boolean;
}) {
  const now = diff.value;
  const pick = selected.value;
  const list = changes.value;
  const row = pick && list && (pick.area === "unstaged" ? list.unstaged : list.staged).find((one) => one.path === pick.path);
  const face = useFace(
    pick && row && row.kind !== "conflicted" ? { repo: repoPath.value, path: pick.path, old_path: row.old_path, to: pick.area === "unstaged" ? "worktree" : "index" } : null,
    now?.path === pick?.path && now?.area === pick?.area ? now?.view?.files[0] : null,
    now?.nth ?? 0,
  );
  const viewed = face?.on ? face : null;
  const find = useFind(viewed ? viewed.text : now?.view?.files[0]);
  const [split, fit, strip] = useFitSplit(props.split, viewed?.grid ? t("改动区过窄，暂用合并显示。") : undefined);
  if (!pick || !now || !list) return <div class="dcard empty">{list && pick ? t("正在读取改动…") : t("选择文件以查看改动")}</div>;
  const file = now.view?.files[0];
  const counts = viewed ? undefined : lineCounts.value[pick.area][pick.path];
  const conflicted = row?.kind === "conflicted";
  const staged = pick.area === "staged";
  const idle = !busy.value;
  // 忽略空白时显示的补丁和文件对不上：不能按块、按行操作
  const blocked = diffWs.value ? t("忽略空白：不支持块或行操作") : undefined;
  const tools = !conflicted && (viewed ? !!viewed.text : !!file || diffWs.value);
  const canDiscard = !staged && !conflicted && idle;
  const canOpen = !!row && row.kind !== "deleted" && !row.submodule;
  // 按行暂存只在看文字的那一面
  const n = viewed ? 0 : props.picked.length;
  const lines = viewed ? viewed.text : file && !file.binary ? file : null;
  const back = () => (selected.value = null);
  return (
    <div class="dcard" ref={fit} tabIndex={-1} onKeyDown={conflicted ? undefined : (event) => cardKeys(event, viewed, find)}>
      <DiffHead
        path={pick.path}
        oldPath={row?.old_path}
        added={lines ? lines.added : counts?.[0]}
        removed={lines ? lines.removed : counts?.[1]}
        onClose={back}
        lead={
          // 单列表里部分暂存的文件：看未暂存还是已暂存的那一份
          props.single && list.unstaged.some((one) => one.path === pick.path) && list.staged.some((one) => one.path === pick.path) ? (
            <span class="seg">
              {(["unstaged", "staged"] as Area[]).map((area) => (
                <button key={area} class={pick.area === area ? "on" : ""} onClick={() => (selected.value = { area, path: pick.path })}>
                  {area === "unstaged" ? t("未暂存") : t("已暂存")}
                </button>
              ))}
            </span>
          ) : undefined
        }
      >
        {/* 怎么看：搜索、并排、忽略空白、显示整个文件；比表格的在它自己的工具栏里 */}
        {tools && (
          <span class="tools">
            <FindToggle find={find} />
            <SplitToggle split={props.split} toggle={props.toggleSplit} />
            {!viewed && (
              <>
                <button class={`ib ${diffWs.value ? "on" : ""}`} aria-pressed={diffWs.value} title={t("忽略空白")} onClick={toggleDiffWs}>
                  <Icon name="pilcrow" />
                </button>
                <button class={`ib ${diffWhole.value ? "on" : ""}`} aria-pressed={diffWhole.value} title={t("显示整个文件")} onClick={toggleDiffWhole}>
                  <Icon name="unfold" />
                </button>
              </>
            )}
          </span>
        )}
        {tools && (canDiscard || canOpen) && <i class="hsep" />}
        {(canDiscard || canOpen) && (
          <span class="tools">
            {canDiscard && (
              <button class="ib" title={t("丢弃文件…")} onClick={() => void discard([pick.path])}>
                <Icon name="undo" />
              </button>
            )}
            {canOpen && (
              <button class="ib" title={t("在文件页中打开")} onClick={() => openInFiles(repoPath.value, pick.path)}>
                <Icon name="files" />
              </button>
            )}
          </span>
        )}
        {/* 选中了行：对整个文件的操作换成对选中行的 */}
        {n > 0 ? (
          <>
            <span class="npick">{tf("已选中 {count} 行", { count: n })}</span>
            <button class="btn sm" disabled={!idle || !!blocked} title={blocked} onClick={() => void applyLines(staged ? "unstage" : "stage", undefined, props.picked)}>
              {staged ? t("取消暂存所选行") : t("暂存所选行")}
            </button>
            {!staged && (
              <button class="btn sm ghost" disabled={!idle || !!blocked} title={blocked} onClick={() => void applyLines("discard", undefined, props.picked)}>
                {t("丢弃所选行…")}
              </button>
            )}
          </>
        ) : conflicted ? (
          <>
            <button class="btn sm pri" disabled={!idle} onClick={() => openMerge(pick.path)}>
              {t("解决冲突…")}
            </button>
            <button class="btn sm" disabled={!idle} onClick={() => void resolve(pick.path)}>
              {t("标记为已解决")}
            </button>
          </>
        ) : (
          <button class="btn sm" disabled={!idle} onClick={() => void (staged ? unstage([pick.path]) : stage([pick.path]))}>
            {staged ? t("取消暂存文件") : t("暂存文件")}
          </button>
        )}
      </DiffHead>
      {!viewed && face && <FaceBar face={face} />}
      {!conflicted && !viewed && (
        <>
          <FindBar find={find} />
          {strip}
          {diffWs.value && now.plain && now.view && <WsNote plain={now.plain} shown={now.view.files} />}
        </>
      )}
      {viewed ? (
        <PreviewDiff face={viewed} path={pick.path} split={split} wanted={props.split} toggleSplit={props.toggleSplit} strip={strip} find={find} />
      ) : (
        <div class={`dview ${split ? "split" : ""}`}>
          {now.loading && <div class="dnote">{t("正在读取…")}</div>}
          {now.error && <div class="dnote bad">{now.error}</div>}
          {conflicted && <ConflictText path={pick.path} />}
          {diffWs.value && !now.loading && !now.error && now.view && !file && !conflicted && <div class="dnote">{t("忽略空白后无差异")}</div>}
          {file && !conflicted && (
            <DiffBody
              file={file}
              area={pick.area}
              split={split}
              actions={{
                hunk: (action, hunk) => void applyLines(action, hunk, []),
                lines: (action, lines) => void applyLines(action, undefined, lines),
              }}
              blocked={blocked}
              onPicked={props.setPicked}
              find={find.marks}
              // 批注：已暂存的那份只在文件没有未暂存的改动时能写（不然行号和工作区对不上，同电脑版）
              notes={pick.area === "unstaged" || !list.unstaged.some((one) => one.path === pick.path)}
            />
          )}
        </div>
      )}
    </div>
  );
}

/** 顶栏和页面之间的一条：合并、变基、挑拣、还原停在一半。 */
export function OpBanner() {
  const now = banner.value;
  if (!now) return null;
  const idle = !busy.value;
  // 合并是提交：说明用提交框里写的，空着用 git 准备好的
  const next = async () => {
    if (now.op !== "merge") return void opContinue();
    const box = commitBox(repoPath.value);
    const sent = box.text.value;
    if ((await opContinue(sent.trim() || undefined)) && box.text.value === sent) box.text.value = "";
  };
  return (
    <div class="opb">
      <Icon name="merge" />
      {now.step && <span class="step">{now.step}</span>}
      <div class="tx">
        {now.text}
        {now.more && <div class="mu">{now.more}</div>}
      </div>
      <button class="btn sm pri" disabled={!now.can_go || !idle} onClick={() => void next()}>
        {now.go}
      </button>
      {now.can_skip && (
        <button class="btn sm ghost" disabled={!idle} onClick={() => void opSkip()}>
          {t("跳过此提交")}
        </button>
      )}
      <button class="btn sm ghost" disabled={!idle} onClick={() => void opAbort()}>
        {t("中止")}
      </button>
    </div>
  );
}
