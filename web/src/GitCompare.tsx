// 比较（同电脑版 fr-git/src/repo/compare.rs）：两个提交、分支、标签，或它们和本地修改之间差在哪。顶上一条选基准、对比
// 两端（可交换、可从共同祖先比较），左边「文件」「提交」两栏（宽同提交详情左栏，可拖），右边选中文件的改动。两端按仓库
// 记着，点「关闭」才清掉。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { allRefs, changes, gitUrl, head, type RefsView } from "./gitState";
import { filesUrl } from "./filesState";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { customItems } from "./gitCustom";
import { detailsWidth, saveDetailsWidth } from "./gitLayout";
import { patchItems } from "./gitPatch";
import { stamp } from "./gitTime";
import { FileDiffCard, sidesOf, type Changed, type DiffEnds, type End } from "./GitFileDiff";
import { Badge, statusLetter } from "./GitDiff";
import { FileList, fileTree, TreeToggle } from "./GitTree";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, go, narrow } from "./state";
import { fail, input, menu, reason, Sash, type MenuEntry } from "./ui";

/** 比较的一端：本地修改，或一个能解析成提交的名字（分支、远程分支、标签、HEAD、哈希）。 */
export type Side = { worktree: true } | { rev: string; kind: "head" | "branch" | "remote" | "tag" | "commit" };

interface Pair {
  base: Side;
  other: Side;
  fromBase: boolean;
}

/** 各仓库正在比的两端。 */
const pairs = signal<Record<string, Pair>>({});

/** 「提交」一栏里每边最多列这么多个 */
const COMMITS_MAX = 300;
/** 下拉里分支、标签各最多列这么多个，再多的填名字 */
const MENU_MAX = 200;
/** 下拉最宽（最窄 96 在 git.css） */
const END_MAX = 260;

function short(id: string): string {
  return id.slice(0, 8);
}

function sideName(side: Side): string {
  if ("worktree" in side) return t("本地修改");
  return side.kind === "commit" ? short(side.rev) : side.rev;
}

/** 「提交」一栏里这一端叫什么：本地修改按它所在的提交（HEAD）算。 */
function commitName(side: Side): string {
  return "worktree" in side ? "HEAD" : sideName(side);
}

/** 交给 git 的写法：分支、远程分支、标签写全名，免得和同名的别的引用混了（同电脑版 `End::rev`）。 */
function revOf(side: Exclude<Side, { worktree: true }>): string {
  switch (side.kind) {
    case "branch":
      return `refs/heads/${side.rev}`;
    case "remote":
      return `refs/remotes/${side.rev}`;
    case "tag":
      return `refs/tags/${side.rev}`;
    default:
      return side.rev;
  }
}

function endOf(side: Side): End {
  return "worktree" in side ? "worktree" : { commit: revOf(side) };
}

function same(a: Side, b: Side): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** 打开比较页时先选中哪个文件；读到改动时用掉。 */
let wanted: string | null = null;

/** 从菜单进来：`base` 当基准，`other` 当对比。`file`：先选中哪个文件；`fromBase`：从共同祖先比，不写的照上次的。 */
export function compareEnds(repo: string, base: Side, other: Side, how: { file?: string; fromBase?: boolean } = {}): void {
  wanted = how.file ?? null;
  pairs.value = { ...pairs.value, [repo]: { base, other, fromBase: how.fromBase ?? pairs.value[repo]?.fromBase ?? false } };
  go(gitUrl(repo, "/compare"));
}

/** 当前分支这一端（分离的 HEAD 是 HEAD）。 */
export function currentSide(): Side {
  const branch = head.value?.branch;
  return branch ? { rev: branch, kind: "branch" } : { rev: "HEAD", kind: "head" };
}

/** 分支、远程分支的名字和各自指着的提交。 */
function names(view: RefsView | null): { branches: [string, string][]; remotes: [string, string][]; tags: [string, string][] } {
  const branches: [string, string][] = [];
  const remotes: [string, string][] = [];
  type Nodes = RefsView["branches"];
  const walk = (nodes: Nodes, into: [string, string][]) =>
    nodes.forEach((node) => {
      if (node.branch) into.push([node.branch.name, node.branch.target]);
      walk(node.children ?? [], into);
    });
  if (view) walk(view.branches, branches);
  view?.remotes.forEach((remote) => walk(remote.children, remotes));
  return { branches, remotes, tags: view?.tags.map((tag) => [tag.name, tag.target]) ?? [] };
}

/** 这一端现在指着哪个提交；本地修改没有，已经不在了的分支、标签也没有。 */
function shaOf(side: Side): string | undefined {
  if ("worktree" in side) return undefined;
  const all = names(allRefs.value);
  const find = (list: [string, string][]) => list.find(([name]) => name === side.rev)?.[1];
  switch (side.kind) {
    case "head":
      return head.value?.head;
    case "branch":
      return find(all.branches);
    case "remote":
      return find(all.remotes);
    case "tag":
      return find(all.tags);
    default:
      return side.rev;
  }
}

/** 填的名字正好是哪个分支、标签：按它算，显示名字不显示哈希。 */
function namedSide(name: string): Side | null {
  const all = names(allRefs.value);
  const has = (list: [string, string][]) => list.some(([one]) => one === name);
  if (name === "HEAD") return { rev: "HEAD", kind: "head" };
  if (has(all.branches)) return { rev: name, kind: "branch" };
  if (has(all.remotes)) return { rev: name, kind: "remote" };
  if (has(all.tags)) return { rev: name, kind: "tag" };
  return null;
}

/** 两端还没定时挑一对常用的：main（或 master）对当前分支；当前分支有上游又有出入的，上游对它；都没有是 HEAD 对本地修改。 */
function defaultPair(): Pair {
  const flat: { name: string; current?: boolean; upstream?: string; gone?: boolean; ahead?: number; behind?: number }[] = [];
  const walk = (nodes: RefsView["branches"]) =>
    nodes.forEach((node) => {
      if (node.branch) flat.push(node.branch);
      walk(node.children ?? []);
    });
  walk(allRefs.value?.branches ?? []);
  const now = flat.find((one) => one.current);
  for (const main of ["main", "master"]) {
    if (flat.some((one) => one.name === main) && now?.name !== main) {
      return { base: { rev: main, kind: "branch" }, other: currentSide(), fromBase: false };
    }
  }
  if (now?.upstream && !now.gone && ((now.ahead ?? 0) > 0 || (now.behind ?? 0) > 0)) {
    return { base: { rev: now.upstream, kind: "remote" }, other: { rev: now.name, kind: "branch" }, fromBase: false };
  }
  return { base: { rev: "HEAD", kind: "head" }, other: { worktree: true }, fromBase: false };
}

/** 一段界面文字大概多宽（同电脑版 `text_width`）：汉字、全角标点、箭头按字号算，其余按一半多一点。 */
function textWidth(text: string, size: number): number {
  let wide = 0;
  let all = 0;
  for (const c of text) {
    all++;
    if (c >= "\u2e80" || (c >= "\u2190" && c <= "\u21ff")) wide++;
  }
  return wide * size + (all - wide) * size * 0.48;
}

/** 菜单里的名字太长就省掉中间一段（同电脑版 `menu_name`）。 */
function menuName(name: string): string {
  const KEEP = 26;
  const chars = [...name];
  return chars.length <= KEEP * 2 + 1 ? name : `${chars.slice(0, KEEP).join("")}…${chars.slice(-KEEP).join("")}`;
}

interface CommitRow {
  id: string;
  parents: string[];
  author: string;
  time: number;
  subject: string;
}

interface Compared {
  ahead: number;
  behind: number;
  ahead_commits: CommitRow[];
  behind_commits: CommitRow[];
  merge_base?: string;
}

/** 填一个哈希或者引用名当一端：先让 git 认一下是不是提交。 */
async function askRev(repo: string, pick: (side: Side) => void): Promise<void> {
  const typed = (await input({ title: t("指定提交"), value: "", placeholder: t("提交哈希或分支、标签名称"), action: t("确定") }))?.trim();
  if (!typed) return;
  if (typed.startsWith("-")) return fail(t("不能以 - 开头"));
  try {
    // 标签解开到提交；不是提交的找不到
    const got = await connection()?.call<{ items: { id: string }[] }>("repo.commit.get", { repo, ids: [`${typed}^{commit}`] });
    const id = got?.items[0]?.id;
    if (!id) return fail(tf("找不到提交 {typed}", { typed }));
    pick(namedSide(typed) ?? { rev: id, kind: "commit" });
  } catch {
    fail(tf("找不到提交 {typed}", { typed }));
  }
}

/** 一端的下拉：现在是什么（名字、短哈希；分支、标签已不在时划掉），点开换成别的。 */
function EndButton(props: { repo: string; side: Side; onPick: (side: Side) => void }) {
  const { side } = props;
  const sha = "worktree" in side || side.kind === "commit" ? undefined : shaOf(side);
  const gone = !("worktree" in side) && !shaOf(side);
  const icon = "worktree" in side ? "fileDiff" : side.kind === "tag" ? "tag" : side.kind === "head" || side.kind === "commit" ? "commit" : "branch";
  const open = (event: MouseEvent) => {
    const all = names(allRefs.value);
    // 标签按名字排的，新的多半在后面：倒过来列
    const tags = all.tags.map(([name]) => name).reverse();
    const branches = all.branches.map(([name]) => name);
    const remotes = all.remotes.map(([name]) => name);
    const pick = (next: Side, text: string): MenuEntry => ({ text, on: same(next, side), run: () => props.onPick(next) });
    const now = head.value?.head;
    const items: MenuEntry[] = [{ text: t("本地"), head: true }, pick({ worktree: true }, t("本地修改（工作区）"))];
    if (now) items.push(pick({ rev: "HEAD", kind: "head" }, `HEAD  ${short(now)}`));
    if (branches.length > 0 || remotes.length > 0) items.push({ text: t("分支|分组"), head: true });
    branches.slice(0, MENU_MAX).forEach((name) => items.push(pick({ rev: name, kind: "branch" }, menuName(name))));
    remotes.slice(0, MENU_MAX).forEach((name) => items.push(pick({ rev: name, kind: "remote" }, menuName(name))));
    if (tags.length > 0) items.push({ text: t("标签|分组"), head: true });
    tags.slice(0, MENU_MAX).forEach((name) => items.push(pick({ rev: name, kind: "tag" }, menuName(name))));
    const hidden = [branches, remotes, tags].reduce((sum, list) => sum + Math.max(0, list.length - MENU_MAX), 0);
    items.push(
      { sep: true },
      {
        text: hidden > 0 ? tf("指定提交（{n} 项未列出）…", { n: hidden }) : t("指定提交…"),
        run: () => void askRev(props.repo, props.onPick),
      },
    );
    const many = branches.length + remotes.length + tags.length > 12;
    menu(event.currentTarget as HTMLElement, items, { min: 260, ...(many ? { max: 440 } : {}) });
  };
  return (
    <button class="cmp-end" onClick={open}>
      <Icon name={icon} class="ic" />
      <span class={`lb ${gone ? "gone" : ""}`}>{sideName(side)}</span>
      {sha && <span class="sha">{short(sha)}</span>}
      <Icon name="down" class="cv" />
    </button>
  );
}

export function ComparePane(props: { repo: string }) {
  // 两端还没定时等分支读到再挑，免得先拿「HEAD 对本地修改」读一遍
  if (!pairs.value[props.repo] && !allRefs.value) return <div class="empty">{t("正在读取…")}</div>;
  return <Compare repo={props.repo} />;
}

function Compare(props: { repo: string }) {
  const { repo } = props;
  const pair = pairs.value[repo] ?? defaultPair();
  // 两端没定过的：定下来（换了分支也不跟着变，同电脑版）
  useEffect(() => {
    if (!pairs.value[repo]) pairs.value = { ...pairs.value, [repo]: pair };
  }, [repo]);
  const set = (next: Partial<Pair>) => (pairs.value = { ...pairs.value, [repo]: { ...pair, ...next } });
  const setSide = (which: "base" | "other", side: Side) => {
    if (!same(pair[which], side)) set({ [which]: side });
  };
  const [tab, setTab] = useState<"files" | "commits">("files");
  const [files, setFiles] = useState<Changed[] | null>(null);
  const [counts, setCounts] = useState<Compared | null>(null);
  const [commitsError, setCommitsError] = useState("");
  const [error, setError] = useState("");
  const [file, setFile] = useState<string | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const bothWork = "worktree" in pair.base && "worktree" in pair.other;
  const bothRevs = !("worktree" in pair.base) && !("worktree" in pair.other);
  const fromBase = pair.fromBase && bothRevs;
  const ends: DiffEnds = { from: endOf(pair.base), to: endOf(pair.other), ...(pair.fromBase ? { merge_base: true } : {}) };
  // 一端是本地修改时：未跟踪的文件 git 不列，从工作区状态补上
  const untracked = (changes.value?.unstaged ?? []).filter((row) => row.kind === "untracked" && !row.submodule).map((row) => row.path);
  const pairKey = JSON.stringify([repo, pair]);
  const key = JSON.stringify([pairKey, head.value?.history, head.value?.changes]);
  const list = useRef<HTMLDivElement>(null);
  // 换了两端：旧的马上撤掉（仓库变了重读时旧的先留着）
  useEffect(() => {
    setFiles(null);
    setCounts(null);
    setCommitsError("");
    setError("");
    setFile(null);
    setPicked(null);
  }, [pairKey]);
  useEffect(() => {
    const live = connection();
    if (!live || bothWork) return;
    let gone = false;
    live.call<{ items: Changed[] }>("repo.diff.files", { repo, ...ends }).then(
      (got) => {
        if (gone) return;
        const extra: Changed[] = [];
        if ("worktree" in pair.other) extra.push(...untracked.map((path) => ({ path, status: "added", untracked: true })));
        if ("worktree" in pair.base) extra.push(...untracked.map((path) => ({ path, status: "deleted", untracked: true })));
        const all = [...got.items, ...extra.filter((one) => !got.items.some((have) => have.path === one.path))].sort((a, b) =>
          a.path < b.path ? -1 : a.path > b.path ? 1 : 0,
        );
        setError("");
        setFiles(all);
        // 选中的文件还在就留着，不在了选第一个（窄屏一次一栏，不自动打开）
        const first = wanted;
        wanted = null;
        setFile((old) => [first, old].find((path) => path && all.some((one) => one.path === path)) ?? null);
      },
      (err) => {
        if (gone) return;
        setFiles([]);
        setError(tf("读取失败：{err}", { err: reason(err) }));
      },
    );
    // 两边各自独有的提交：本地修改那一端按 HEAD 数
    const rev = (side: Side) => ("worktree" in side ? "HEAD" : revOf(side));
    live.call<Compared>("repo.compare", { repo, base: rev(pair.base), other: rev(pair.other), limit: COMMITS_MAX }).then(
      (got) => {
        if (gone) return;
        setCounts(got);
        setCommitsError("");
      },
      (err) => {
        if (gone) return;
        setCounts(null);
        setCommitsError(tf("读取失败：{err}", { err: reason(err) }));
      },
    );
    return () => {
      gone = true;
    };
  }, [key]);
  const needle = filter.trim().toLowerCase();
  const shown = (files ?? []).filter((one) => !needle || one.path.toLowerCase().includes(needle));
  // 没选文件时选清单里显示的第一个（树形里目录在前）
  useLayoutEffect(() => {
    if (file || narrow.value || !files || files.length === 0) return;
    const first = list.current?.querySelector<HTMLElement>(".cmp-f")?.dataset.path;
    if (first) setFile(first);
  }, [files, file]);
  const selected = files?.find((one) => one.path === file);
  // 未跟踪的文件：从无比到工作区（交换了方向就反过来）
  const fileEnds = (one: Changed): DiffEnds =>
    !one.untracked ? ends : one.status === "added" ? { from: "empty", to: "worktree" } : { from: "worktree", to: "empty" };
  /** 逐行追溯看哪个版本：一般是对比那一端；文件在对比那端没了，看基准那端（从共同祖先比时是共同祖先）。本地修改是当前版本。 */
  const blameAt = (deleted: boolean): [string, boolean] | null => {
    const end = deleted ? pair.base : pair.other;
    if ("worktree" in end) return null;
    if (!deleted) return [revOf(end), false];
    return [fromBase && counts?.merge_base ? counts.merge_base : revOf(end), true];
  };
  const fileMenu = (one: Changed): MenuEntry[] => {
    const at = blameAt(one.status === "deleted");
    const items: MenuEntry[] = [
      { text: t("在文件页中打开"), run: () => go(filesUrl(repo, one.path)) },
      { text: t("文件历史"), run: () => go(fileHistoryUrl(repo, one.path)) },
    ];
    if (at) {
      items.push({ text: at[1] ? t("逐行追溯删除前的版本") : t("逐行追溯此版本"), run: () => go(blameUrl(repo, one.path, at[0])) });
      // 删掉的文件工作区里一般没有，不给「当前版本」
      if (!at[1]) items.push({ text: t("逐行追溯当前版本"), run: () => go(blameUrl(repo, one.path)) });
    } else {
      items.push({ text: t("逐行追溯"), run: () => go(blameUrl(repo, one.path)) });
    }
    items.push({ sep: true }, { text: t("复制路径"), run: () => void navigator.clipboard?.writeText(one.path) });
    return [...items, ...customItems("file", { ...(at ? { sha: at[0] } : {}), file: one.path })];
  };
  /** 清单上的按键：上下键换文件（跳过目录）。 */
  const fileKeys = (event: KeyboardEvent) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const paths = [...(list.current?.querySelectorAll<HTMLElement>(".cmp-f") ?? [])].map((el) => el.dataset.path ?? "");
    if (paths.length === 0) return;
    const at = file ? paths.indexOf(file) : -1;
    const next = at < 0 ? 0 : event.key === "ArrowDown" ? at + 1 : at - 1;
    if (next < 0 || next >= paths.length) return;
    setFile(paths[next]);
    list.current?.querySelector(`.cmp-f[data-path="${CSS.escape(paths[next])}"]`)?.scrollIntoView({ block: "nearest" });
  };

  // 左栏宽同提交详情左栏；顶上那句话放不放得下按这一条的宽度算
  const root = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    const watch = new ResizeObserver(() => setWidth(el.getBoundingClientRect().width));
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  const left = detailsWidth(width || window.innerWidth);

  // 右边那句话：差几个提交、几个文件、增删多少行。地方不够时依次换短的写法，都放不下就不写（同电脑版 `pick_summary`）
  const loading = files === null && !error;
  const totals = (files ?? []).reduce<[number, number]>(([a, r], one) => [a + (one.added ?? 0), r + (one.removed ?? 0)], [0, 0]);
  const fileCount = tf("{n} 个文件", { n: files?.length ?? 0 });
  const forms: [string, boolean][] = loading
    ? [[t("正在读取…"), false]]
    : error || bothWork
      ? []
      : counts
        ? [
            [tf("领先 {ahead} · 落后 {behind} · {files}", { ahead: counts.ahead, behind: counts.behind, files: fileCount }), true],
            [`↑${counts.ahead} ↓${counts.behind} · ${fileCount}`, true],
            [`↑${counts.ahead} ↓${counts.behind}`, true],
            [`↑${counts.ahead} ↓${counts.behind}`, false],
          ]
        : [
            [fileCount, true],
            ["", true],
          ];
  const numbers = !loading && !error && !bothWork ? ([`+${totals[0]}`, `−${totals[1]}`] as const) : null;
  const fixed =
    24 + 24 + 14 + textWidth(t("比较"), 14) + textWidth(t("基准"), 12) + textWidth(t("对比"), 12) + 24 + (30 + textWidth(t("关闭"), 14)) + 8 * 9;
  const numbersWidth = numbers ? textWidth(numbers[0], 12) + textWidth(numbers[1], 12) + 16 : 0;
  const need = (side: Side) =>
    26 + 14 + 6 + textWidth(sideName(side), 15) + ("worktree" in side || side.kind === "commit" ? 0 : 6 + textWidth("00000000", 12)) + 6 + 16;
  const room = (width || window.innerWidth) - fixed;
  const ends2 = Math.min(need(pair.base), END_MAX) + Math.min(need(pair.other), END_MAX);
  const chosen = forms.findIndex(([text, nums]) => ends2 + textWidth(text, 12) + (nums ? numbersWidth : 0) <= room);
  const tip = numbers ? tf("{other} 相对 {base}：领先／落后提交数", { other: commitName(pair.other), base: commitName(pair.base) }) : "";
  const full = numbers ? (forms[0]?.[0] ? `${forms[0][0]} · ${numbers[0]} ${numbers[1]}` : `${numbers[0]} ${numbers[1]}`) : "";
  const summary = error ? (
    <span class="cmp-sum bad" title={error}>
      {error}
    </span>
  ) : chosen >= 0 ? (
    <span class="cmp-sum" title={numbers ? (chosen === 0 ? tip : `${full}\n${tip}`) : undefined}>
      {forms[chosen][0] && <span>{forms[chosen][0]}</span>}
      {forms[chosen][1] && numbers && (
        <>
          <span class="add">{numbers[0]}</span>
          <span class="del">{numbers[1]}</span>
        </>
      )}
    </span>
  ) : null;

  const commitTotal = counts ? counts.ahead + counts.behind : 0;
  const commitGroup = (title: string, rows: CommitRow[], total: number) => (
    <>
      <div class="cmp-cg">
        <span class="tt" title={title}>
          {title}
        </span>
        <span class="n">{Math.max(total, rows.length)}</span>
      </div>
      {rows.length === 0 && <div class="cmp-none">{t("无")}</div>}
      {rows.map((row) => (
        <div
          key={row.id}
          class={`cmp-commit ${picked === row.id ? "on" : ""}`}
          title={`${row.subject}\n${row.author} · ${stamp(row.time)}`}
          onClick={() => setPicked(row.id)}
          onDblClick={() => go(gitUrl(repo, `/commit/${row.id}`))}
          onContextMenu={(event) =>
            menu(event, [
              { text: t("在所有提交中显示"), run: () => go(gitUrl(repo, `/commit/${row.id}`)) },
              { sep: true },
              { text: t("复制哈希"), run: () => void navigator.clipboard?.writeText(row.id) },
            ])
          }
        >
          <i class="dot" />
          <span class="tx">{row.subject}</span>
          <span class="id">{short(row.id)}</span>
        </div>
      ))}
      {total > rows.length && rows.length > 0 && <div class="cmp-more">{tf("仅列出最近 {n} 个", { n: rows.length })}</div>}
    </>
  );
  const fileNote = error
    ? [error, true]
    : files === null
      ? bothWork
        ? [t("两端均为本地修改，无法比较。"), false]
        : [t("正在读取…"), false]
      : bothWork
        ? [t("两端均为本地修改，无法比较。"), false]
        : files.length === 0
          ? [t("两端没有差异。"), false]
          : shown.length === 0
            ? [t("没有匹配的文件"), false]
            : null;
  const tree = fileTree.value;
  return (
    <div class={`cmp ${selected ? "has-file" : ""}`} ref={root}>
      <div class="cmp-bar">
        <Icon name="compare" class="cmp-ic" />
        <span class="cmp-title">{t("比较")}</span>
        <span class="cmp-l">{t("基准")}</span>
        <EndButton repo={repo} side={pair.base} onPick={(base) => setSide("base", base)} />
        <button class="cmp-ib" title={t("交换两边")} onClick={() => set({ base: pair.other, other: pair.base })}>
          <Icon name="arrowLR" />
        </button>
        <span class="cmp-l">{t("对比")}</span>
        <EndButton repo={repo} side={pair.other} onPick={(other) => setSide("other", other)} />
        {/* 只看对比引入的改动：两端都是提交才有共同祖先可比 */}
        <button
          class={`cmp-ib ${fromBase ? "on" : ""}`}
          disabled={!bothRevs}
          title={
            bothRevs
              ? tf("只看 {other} 从共同祖先以来的改动，不含 {base} 上之后的提交", { other: sideName(pair.other), base: sideName(pair.base) })
              : t("一端是本地修改时不可用")
          }
          onClick={() => set({ fromBase: !pair.fromBase })}
        >
          <Icon name="merge" />
        </button>
        {summary}
        <span class="sp" />
        {!bothWork && (
          <button class="cmp-gb" onClick={(event) => menu(event.currentTarget, patchItems({ kind: "range", from: ends.from, to: ends.to, merge_base: ends.merge_base }))}>
            <Icon name="fileDiff" />
            {t("补丁")}
            <Icon name="down" class="cv" />
          </button>
        )}
        <button
          class="cmp-close"
          title={t("返回「所有提交」")}
          onClick={() => {
            const next = { ...pairs.value };
            delete next[repo];
            pairs.value = next;
            go(gitUrl(repo, "/log"));
          }}
        >
          <Icon name="x" />
          {t("关闭")}
        </button>
      </div>
      <div class="cmp-main">
        <div class="cmp-side" style={narrow.value ? undefined : { width: `${left}px` }}>
          <div class="cmp-tabs">
            <button class={tab === "files" ? "on" : ""} onClick={() => setTab("files")}>
              {t("文件")}
              <span class="n">{files?.length ?? 0}</span>
            </button>
            <button class={tab === "commits" ? "on" : ""} onClick={() => setTab("commits")}>
              {t("提交|分栏")}
              <span class="n">{commitTotal}</span>
            </button>
          </div>
          {tab === "files" ? (
            <>
              <div class="cmp-fbar">
                <label class="cmp-filter">
                  <Icon name="search" />
                  <input type="text" placeholder={t("过滤文件…")} value={filter} spellcheck={false} onInput={(event) => setFilter(event.currentTarget.value)} />
                  {filter && (
                    <button class="cmp-clear" title={t("清除")} onClick={() => setFilter("")}>
                      <Icon name="x" />
                    </button>
                  )}
                </label>
                <TreeToggle />
              </div>
              <div class={`cmp-list cmp-files ${tree ? "tree" : ""}`} ref={list} tabIndex={0} onKeyDown={fileKeys}>
                {fileNote ? (
                  <div class={`cmp-note ${fileNote[1] ? "bad" : ""}`}>{fileNote[0]}</div>
                ) : (
                  <FileList
                    items={shown}
                    filtering={needle !== ""}
                    render={(one, depth) => {
                      const at = one.path.lastIndexOf("/");
                      const name = at < 0 ? one.path : one.path.slice(at + 1);
                      const dir = at < 0 ? "" : one.path.slice(0, at);
                      const letter = one.untracked ? "A" : statusLetter(one.status);
                      return (
                        <div
                          key={one.path}
                          data-path={one.path}
                          class={`cmp-f ${one.path === file ? "on" : ""}`}
                          style={{ paddingLeft: `${8 + (depth ?? 0) * 14}px` }}
                          title={one.old_path ? `${one.old_path} → ${one.path}` : one.path}
                          onClick={() => {
                            setFile(one.path);
                            list.current?.focus();
                          }}
                          onContextMenu={one.untracked ? undefined : (event) => menu(event, fileMenu(one))}
                        >
                          {depth !== null && <i class="lead" />}
                          <Badge letter={one.untracked ? (one.status === "deleted" ? "D" : "A") : letter} />
                          <span class="nm">{name}</span>
                          <span class="dir">{depth === null ? dir : ""}</span>
                          {one.untracked ? (
                            <span class="st">{t("未跟踪")}</span>
                          ) : one.added === undefined ? (
                            <span class="st">{t("二进制")}</span>
                          ) : (
                            <span class="st">
                              <span class="add">+{one.added}</span> <span class="del">−{one.removed ?? 0}</span>
                            </span>
                          )}
                        </div>
                      );
                    }}
                  />
                )}
              </div>
            </>
          ) : (
            <div class="cmp-list">
              {commitsError ? (
                <div class="cmp-note bad">{commitsError}</div>
              ) : !counts ? (
                <div class="cmp-note">{t("正在读取…")}</div>
              ) : (
                <>
                  {commitGroup(tf("仅 {name} 有", { name: commitName(pair.other) }), counts.ahead_commits, counts.ahead)}
                  {commitGroup(tf("仅 {name} 有", { name: commitName(pair.base) }), counts.behind_commits, counts.behind)}
                </>
              )}
            </div>
          )}
          {!narrow.value && (
            <Sash axis="x" value={left} min={200} max={Math.max(200, (width || window.innerWidth) - 260)} onChange={saveDetailsWidth} onReset={() => saveDetailsWidth(null)} />
          )}
        </div>
        <div class="cmp-diff">
          {selected ? (
            <FileDiffCard
              key={`${pairKey}:${selected.path}`}
              repo={repo}
              ends={fileEnds(selected)}
              file={selected}
              sides={sidesOf(fileEnds(selected), selected, fromBase ? counts?.merge_base : undefined)}
              onClose={() => setFile(null)}
            />
          ) : (
            <div class="cmp-pick">{files && files.length > 0 && !error ? t("选择文件以查看改动") : ""}</div>
          )}
        </div>
      </div>
    </div>
  );
}

/**
 * 比较的入口，点的这一项当基准：提交右键「与 HEAD 比较」「与本地修改比较」；分支、标签右键「与当前分支比较」（就是当前
 * 分支的不列）「与本地修改比较」。
 */
export function compareItems(repo: string, side: Exclude<Side, { worktree: true }>, isCurrent = false): MenuEntry[] {
  const items: MenuEntry[] = [];
  if (side.kind === "commit") {
    items.push({ text: t("与 HEAD 比较"), run: () => compareEnds(repo, side, { rev: "HEAD", kind: "head" }) });
  } else if (!isCurrent) {
    const now = currentSide();
    const detached = !("worktree" in now) && now.kind === "head";
    items.push({ text: detached ? t("与 HEAD 比较") : t("与当前分支比较"), run: () => compareEnds(repo, side, now) });
  }
  items.push({ text: t("与本地修改比较"), run: () => compareEnds(repo, side, { worktree: true }) });
  return items;
}
