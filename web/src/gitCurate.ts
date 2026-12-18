// 整理提交（同电脑版 fr-git/src/repo/curate.rs）：打开整理视图要的清单、待推送的提交、整理停在要拆分
// 的提交时把改动放回工作区；改写历史的写做完后带「撤销」的提示（同电脑版 undo.rs）。
import { effect, signal } from "@preact/signals";
import { curate_check } from "./core/fr_web";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
import {
  banner,
  busy,
  current,
  gitUrl,
  head,
  repoPath,
  write,
  writeCall,
  type Branch,
  type Node,
  type OpEnd,
  type RefsView,
} from "./gitState";
import { fail, notice, say, type Note } from "./ui";

// ---------- 待推送、待拉取的提交 ----------

/** 当前分支上待推送（上游没有）、待拉取（当前分支没有）的提交；没有上游时都是空的。 */
export const pendingCommits = signal<{ ahead: Set<string>; behind: Set<string> }>({ ahead: new Set(), behind: new Set() });
let pendingKey = "";
let pendingRound = 0;

effect(() => {
  const now = head.value;
  const path = repoPath.value;
  const key = now?.ready && now.head && now.upstream ? `${path}|${now.head}|${now.upstream}|${now.ahead}|${now.behind}|${now.history}` : "";
  if (key === pendingKey) return;
  pendingKey = key;
  const turn = ++pendingRound;
  const live = connection();
  if (!key || !live) {
    pendingCommits.value = { ahead: new Set(), behind: new Set() };
    return;
  }
  live.call<{ ahead: string[]; behind: string[] }>("repo.pending", { repo: path }).then(
    (got) => {
      if (turn === pendingRound) pendingCommits.value = { ahead: new Set(got.ahead), behind: new Set(got.behind) };
    },
    () => {
      // 读不出来就不标，下次变了再试
      if (turn === pendingRound) pendingKey = "";
    },
  );
});

// ---------- 打开整理 ----------

export type CurateKind = "pick" | "reword" | "squash" | "fixup" | "edit" | "split" | "drop";
export const KINDS: CurateKind[] = ["pick", "reword", "squash", "fixup", "edit", "split", "drop"];

export function kindLabel(kind: CurateKind): string {
  return {
    pick: t("保留"),
    reword: t("修改说明"),
    squash: t("并入下方提交"),
    fixup: t("并入下方，丢弃说明"),
    edit: t("停下修改"),
    split: t("拆分"),
    // 英文里别处的「丢弃」是 Discard（丢掉没提交的改动），变基的这一项叫 Drop
    drop: t("丢弃|变基"),
  }[kind];
}

/** 处理方式菜单里的说明。 */
export function kindDetail(kind: CurateKind): string {
  return {
    pick: t("保留（pick）"),
    reword: t("修改说明（reword）"),
    squash: t("并入下方提交（squash）：保留两者的说明"),
    fixup: t("并入下方提交并丢弃说明（fixup）"),
    edit: t("停下修改（edit）：修改此提交后继续"),
    split: t("拆分：暂停并将改动移至「本地修改」，分多次提交"),
    drop: t("丢弃（drop）：删除此提交及其改动"),
  }[kind];
}

export const melds = (kind: CurateKind) => kind === "squash" || kind === "fixup";

/** 打开时先替用户设好的：几个提交并入下方、只改一个提交（并选中它）。 */
export type Preset = { squash: string[] } | { one: string; kind: CurateKind };

export interface Candidate {
  id: string;
  parents: number;
  author: string;
  time: number;
  message: string;
}

export interface Plan {
  base: string;
  base_subject: string;
  commits: Candidate[];
  unpushed?: string[];
  counts: Record<string, number>;
}

/** 整理视图要读的：哪个仓库、从哪开始（没给是和上游的共同祖先）、先设好的。`seq` 每次打开换一个。 */
export const curateAsk = signal<{ repo: string; base?: string; preset?: Preset; seq: number } | null>(null);
let seq = 0;

/** 一次最多整理这么多个提交 */
export const MAX_COMMITS = 200;

/** 正在做别的写、有停在一半的操作：说一声，回 true。 */
export function curateBlocked(): boolean {
  const running = busy.value?.label;
  if (running) {
    fail(tf("请等待「{running}」完成", { running }));
    return true;
  }
  const name = banner.value?.name;
  if (name) {
    fail(tf("{name}尚未完成，请先完成或中止。", { name }));
    return true;
  }
  return false;
}

/** 打开整理视图：整理 `base` 之后到 HEAD 的提交（没给是待推送的那些）。 */
export function openCurate(base?: string, preset?: Preset): void {
  if (curateBlocked()) return;
  const repo = repoPath.value;
  curateAsk.value = { repo, ...(base ? { base } : {}), ...(preset ? { preset } : {}), seq: ++seq };
  go(gitUrl(repo, "/curate"));
}

/** 「整理待推送的 N 个提交…」：起点取和上游的共同祖先。 */
export function curateUnpushed(): void {
  if (!head.value?.upstream) {
    say({ text: t("当前分支无上游。请右键起点提交，选择「整理此后的提交…」。"), info: true });
    return;
  }
  openCurate();
}

/** 在一个提交上只改它：从它的父提交开始整理，它那一行先设成 `kind`。 */
export function curateOne(id: string, kind: CurateKind): void {
  openCurate(`${id}^`, { one: id, kind });
}

/** 读清单。起点不在当前分支上、找不到共同起点时 kuaid 回的话里说怎么办。 */
export async function readPlan(repo: string, base?: string): Promise<Plan> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  return live.call<Plan>("repo.rebase.plan", { repo, ...(base ? { base } : {}) });
}

/** 清单能不能交给 git：不能回原因。`items` 旧的在前。 */
export function checkItems(items: { id: string; action: unknown }[]): string {
  return curate_check(JSON.stringify(items));
}

/** 范围里的提交上别的本地分支，分成能跟着移动的（提交，分支名）和在别的工作树里检出的（只列名字）。
 * 当前分支自己会跟着走，不算。 */
export function movableBranches(original: string[]): { others: [string, string][]; elsewhere: string[] } {
  const mine = current();
  const refs = mine ? (JSON.parse(mine.refs("")) as RefsView) : null;
  const branches: Branch[] = [];
  const walk = (nodes: Node[]) => {
    for (const node of nodes) {
      if (node.branch) branches.push(node.branch);
      if (node.children) walk(node.children);
    }
  };
  walk(refs?.branches ?? []);
  const held = new Set((refs?.worktrees ?? []).filter((tree) => !tree.here && tree.branch).map((tree) => tree.branch!));
  const others: [string, string][] = [];
  const elsewhere: string[] = [];
  for (const branch of branches) {
    if (branch.current || !original.includes(branch.target)) continue;
    if (held.has(branch.name)) elsewhere.push(branch.name);
    else others.push([branch.target, branch.name]);
  }
  return { others, elsewhere };
}

// ---------- 做完能退 ----------

/** 操作前的位置：分支（短名，分离的没有）、HEAD、跟着动的别的分支（完整引用名，操作前指着的提交）。 */
export interface UndoPoint {
  branch?: string;
  before: string;
  /** 撤销时改动留在暂存区（修改上次提交这类把暂存的改动写进了提交的）；别的用 `--keep` */
  soft?: boolean;
  refs?: [string, string][];
}

/** 记下现在的位置。还没有提交时没有。 */
export function undoPoint(): UndoPoint | null {
  const now = head.value;
  return now?.head ? { ...(now.branch ? { branch: now.branch } : {}), before: now.head } : null;
}

/** 变基停在一半时的「操作前」：变基开始前的 HEAD 和那条分支（变基期间 HEAD 是分离的）。 */
export function rebaseUndoPoint(): UndoPoint | null {
  const paused = head.value?.rebase;
  if (!paused?.orig_head) return null;
  const branch = paused.branch?.replace(/^refs\/heads\//, "");
  return {
    ...(branch ? { branch } : {}),
    before: paused.orig_head,
    refs: (paused.moved ?? []).filter(([name]) => name !== paused.branch),
  };
}

/** 改写历史的写成功了：出一条带「撤销」的提示。位置没变、没记到的不提示（只为说「做完了」不弹）。
 * `end.data.head` 是做完时的 HEAD，`end.data.refs` 是一并动了的分支现在在哪。 */
export function notifyWritten(text: string, point: UndoPoint | null, end: OpEnd): void {
  const after = end.data?.head as string | undefined;
  if (!end.ok || !point || !after || after === point.before) return;
  const now = (end.data?.refs as [string, string][] | undefined) ?? [];
  const moved: [string, string, string][] = (point.refs ?? []).flatMap(([name, before]) => {
    const at = now.find(([refname]) => refname === name)?.[1];
    return at && at !== before ? [[name, before, at] as [string, string, string]] : [];
  });
  undoNote = { text, info: true, action: { label: t("撤销"), run: () => void undoTo(point, after, moved) } };
  say(undoNote);
}

/** 「可撤销」的那条提示：同一时间只留一条，推送以后收掉。 */
let undoNote: Note | null = null;

export function dropUndo(): void {
  if (undoNote && notice.value === undoNote) notice.value = null;
  undoNote = null;
}

/** 撤销：分支还停在操作后的位置（`after`）才做，跟着动了的分支也还在操作后的位置才一起退回去。 */
async function undoTo(point: UndoPoint, after: string, moved: [string, string, string][]): Promise<void> {
  const name = banner.value?.name;
  if (name) {
    fail(tf("{name}尚未完成，请先完成或中止。", { name }));
    return;
  }
  const expect = { head: { ...(point.branch ? { branch: `refs/heads/${point.branch}` } : {}), id: after }, idle: true };
  const what = writeCall("repo.reset", { target: point.before, mode: point.soft ? "soft" : "keep", refs: moved }, expect);
  if (what) await write(t("撤销"), what);
}

// ---------- 拆分 ----------

/** 拆分：要拆的提交放上去了，把它的改动放回工作区（`git reset <提交>^`）。同一个提交只做一次；没做成
 * 隔几秒再试，最多 4 次。先核对 HEAD 就是这个提交：别的窗口已经拆过时不会再多退一个。 */
let splitStarted = "";
let splitTries = 0;
let splitTimer: number | undefined;

effect(() => {
  const now = head.value;
  const stopped = now?.rebase?.stopped;
  const amend = now?.rebase?.amend;
  if (!now?.split_pending || !stopped || !amend) {
    if (!now?.rebase) {
      splitStarted = "";
      splitTries = 0;
    }
    return;
  }
  if (splitStarted === stopped || busy.value) return;
  splitStarted = stopped;
  void beginSplit(stopped, amend);
});

async function beginSplit(stopped: string, amend: string): Promise<void> {
  const what = writeCall("repo.reset", { target: `${amend}^`, mode: "mixed" }, { head: { id: amend } });
  const end = what ? await write(t("拆分"), what, { quiet: true }) : null;
  if (end?.ok) {
    splitTries = 0;
    go(gitUrl(repoPath.value, "/changes"));
    return;
  }
  splitTries += 1;
  if (end && !end.cancelled) say({ title: tf("{label}失败", { label: t("拆分") }), text: end.hint ?? "", detail: end.detail || undefined });
  if (splitTries >= 4) return;
  window.clearTimeout(splitTimer);
  splitTimer = window.setTimeout(() => {
    if (splitStarted !== stopped) return;
    splitStarted = "";
    const now = head.value;
    if (now?.split_pending && now.rebase?.stopped === stopped && !busy.value) {
      splitStarted = stopped;
      void beginSplit(stopped, amend);
    }
  }, 3000);
}

/** 读一个提交的完整说明（拆分时先填进提交说明框）。 */
export async function commitMessage(repo: string, id: string): Promise<string> {
  const live = connection();
  if (!live) return "";
  try {
    const got = await live.call<{ items: { message: string }[] }>("repo.commit.get", { repo, ids: [id] });
    return got.items[0]?.message.trim() ?? "";
  } catch {
    return "";
  }
}
