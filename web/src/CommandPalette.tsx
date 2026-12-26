// 命令面板（Ctrl+P，同电脑版 fr-app/src/command_palette.rs）：一个框里搜仓库、命令、当前仓库的分支和标签、文件，
// 按组列出。搜索、排序、每组列几个在核心（fr_core::palette，经 fr-web 的 Palette）；这里定每组列什么、选中做什么。
//
// 不输入时是仓库和常用的命令；输入几个字就在四组里一起找，「另有 N 项」展开。`>`、`@`、`/` 开头（或点上面的
// 范围）只看命令、分支和标签、文件。上下键选，回车做默认的事：仓库是打开，命令是执行，本地分支是切换、远程分支
// 是检出为本地分支、标签是在提交图里定位，文件是看它的历史。选中分支、标签、文件时按 Tab 列出能做的别的事。
// 末尾一行拿这些字去搜对话。

import { signal } from "@preact/signals";
import { Fragment } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { hint, useKey } from "./keys";
import { Palette } from "./core/fr_web";
import { fileIconOf, Icon } from "./icons";
import { t, tf } from "./i18n";
import { activityOpen, outputOpen } from "./gitActivity";
import { addRemote, checkoutBranch, checkoutRemote, currentName, deleteBranch, fetch, goneBranches, merge, newTag, pull, pushSetUpstream, rebase, stagedStashOk, stashMode, sweepGone } from "./gitActions";
import { openFixup } from "./FixupDialog";
import { commitWithoutHooks, editAuthor } from "./GitChanges";
import { graphOption, toggleGraphOption } from "./GitLog";
import { compareEnds } from "./GitCompare";
import { openCurate } from "./gitCurate";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { applyFromClipboard, pickPatchFile } from "./gitPatch";
import { spot } from "./forge";
import { createRequest, createWay, requestName, requestUrl, webMenu } from "./gitWeb";
import { changes, current, gitUrl, head, repoPath, repos, type Branch, type Node } from "./gitState";
import { openInFiles, filesUrl } from "./filesState";
import { FilePicker, pickingFile } from "./GitFilePicker";
import { pinnedBranches, togglePin } from "./GitPage";
import { commandsAt, runCommand } from "./pluginCommands";
import { PluginMark } from "./pluginMark";
import { viewTabs } from "./pluginOpen";
import { askAdd } from "./RepoAdd";
import { otherGroups } from "./RepoTabs";
import { can, connection, go, keyed, pluginUrl, route, toggleSide } from "./state";
import { copyText, Dialog, type MenuEntry, reason } from "./ui";
import "./palette.css";

export const paletteOpen = signal(false);

type Group = "repos" | "commands" | "refs" | "files";
type Line =
  | { line: "header"; group: Group; total: number }
  | { line: "item"; group: Group; item: number }
  | { line: "more"; group: Group; more: number }
  /** 末尾的一行：拿这些字去搜对话 */
  | { line: "talks" };
type Pickable = Exclude<Line, { line: "header" }>;

interface Cmd {
  id: string;
  name: string;
  group: string;
  /** 不显示，输入它也能找到 */
  also?: string;
  /** 插件给的图标（SVG）；自己的命令没有 */
  mark?: string;
  keys?: string;
  /** 现在用不了的原因 */
  off?: string;
  run: () => void;
}

type RefKind = "branch" | "remote" | "tag";
interface RefRow {
  kind: RefKind;
  name: string;
  current: boolean;
  target: string;
  /** 本地分支（删除要用） */
  branch?: Branch;
}

const RECENT = "kuai.palette.recent";
const RECENT_MAX = 8;
/** 文件最多搜这么多个（同 fr_core::palette::FILES_MAX） */
const FILES_MAX = 100_000;

function recent(): string[] {
  try {
    return JSON.parse(localStorage.getItem(keyed(RECENT)) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function remember(id: string): void {
  const next = [id, ...recent().filter((one) => one !== id)].slice(0, RECENT_MAX);
  localStorage.setItem(keyed(RECENT), JSON.stringify(next));
}

const GROUP_TITLES: Record<Group, () => string> = {
  repos: () => t("仓库"),
  commands: () => t("命令"),
  refs: () => t("分支和标签"),
  files: () => t("文件"),
};

const SCOPES: [Group | "", () => string, string][] = [
  ["", () => t("全部"), ""],
  ["repos", () => t("仓库"), ""],
  ["commands", () => t("命令"), ">"],
  ["refs", () => t("分支和标签"), "@"],
  ["files", () => t("文件"), "/"],
];

/** Kuai 自己的命令用哪个图标：照编号分类（同电脑版 command_icon）。 */
function commandIcon(id: string): string {
  const has = (part: string) => id.includes(part);
  switch (id.split(".")[0]) {
    case "git":
      if (has("fetch")) return "refresh";
      if (has("pull")) return "arrowDownToLine";
      if (has("push")) return "arrowUpFromLine";
      if (has("stash")) return "archive";
      if (has("tag")) return "tag";
      if (has("compare")) return "compare";
      if (has("request")) return "pr";
      if (has("web")) return "ext";
      return "gitBranch";
    case "settings":
      return "gear";
    case "app":
      return has("hosts") ? "server" : "folderGit";
    default:
      return id === "page.new" ? "squarePen" : "right";
  }
}

/** 现在在哪个仓库页（Git、文件两页）；不在是空的。 */
function repoHere(): string {
  const at = route.value;
  return (at.page === "git" || at.page === "files") && at.repo ? repoPath.value : "";
}

/** 命令的清单。仓库页才有用的在别的页上灰着、写原因。 */
function commands(): Cmd[] {
  const repo = repoHere();
  const now = head.value;
  const offPage = repo ? undefined : t("不在仓库页");
  const ready = repo && now?.ready ? undefined : (offPage ?? t("仓库尚未就绪"));
  const onBranch = !!now?.branch;
  const staged = (changes.value?.staged_total ?? 0) > 0;
  const hasRemote = (current() ? (JSON.parse(current()!.refs("")) as { remotes: unknown[] }).remotes.length : 0) > 0;
  const need = (ok: boolean, why: string) => (ok ? undefined : why);
  const web = repo ? runnable(webMenu()) : [];
  /** 当前分支能创建合并请求；没推送、又只能在网页上创建的是空的 */
  const request = repo && now?.branch ? createWay(now.branch) : "";
  const page = t("页面");
  const settings = t("设置");
  const list: Cmd[] = [
    { id: "page.sessions", name: t("会话"), group: page, run: () => go("/") },
    { id: "page.git", name: "Git", group: page, run: () => go("/git") },
    { id: "page.files", name: t("文件"), group: page, run: () => go("/files") },
    { id: "page.ssh", name: t("远程|标签"), group: page, also: "SSH", run: () => go("/ssh") },
    { id: "page.new", name: t("新建会话"), group: page, run: () => go("/new") },
    { id: "page.tasks", name: t("定时任务"), group: page, run: () => go("/tasks") },
    { id: "app.hosts", name: t("管理此主机"), group: page, run: () => go("/manage") },
    { id: "view.side", name: t("收起或展开侧栏"), group: page, keys: hint("sidebar"), run: toggleSide },
    ...otherGroups().map((one) => ({ id: `workspace.${one.pick}`, name: tf("切换到 {name}", { name: one.name }), group: t("工作区"), run: one.run })),
    { id: "app.open", name: t("打开仓库…"), group: t("仓库"), off: connection() ? undefined : t("主机未连接"), run: () => addRepo("open") },
    { id: "app.clone", name: t("克隆…"), group: t("仓库"), off: connection() ? undefined : t("主机未连接"), run: () => addRepo("clone") },
    { id: "app.new_project", name: t("新建项目…"), group: t("仓库"), off: connection() ? undefined : t("主机未连接"), run: () => addRepo("new") },
    { id: "settings.general", name: t("常规"), group: settings, keys: hint("settings"), run: () => go("/settings/general") },
    { id: "settings.appearance", name: t("外观"), group: settings, run: () => go("/settings/appearance") },
    { id: "settings.terminal", name: t("终端"), group: settings, run: () => go("/settings/terminal") },
    { id: "settings.alerts", name: t("提醒"), group: settings, run: () => go("/settings/alerts") },
    { id: "settings.sessions", name: t("AI 会话"), group: settings, run: () => go("/settings/sessions") },
    { id: "settings.keys", name: t("快捷键"), group: settings, run: () => go("/settings/keys") },
    ...(can("pair") ? [{ id: "settings.phones", name: t("手机"), group: settings, run: () => go("/settings/phones") }] : []),
    { id: "settings.browser", name: t("此浏览器"), group: settings, run: () => go("/settings/browser") },
    { id: "settings.about", name: t("关于"), group: settings, run: () => go("/settings/about") },
    // Git（同电脑版 fr-git/src/repo/palette.rs，网页有的那些）
    { id: "git.curate", name: t("整理待推送的提交…"), group: "Git", off: ready ?? need((now?.ahead ?? 0) > 0, t("没有待推送的提交")), run: () => openCurate() },
    { id: "git.fixup", name: t("并入之前的提交…"), group: "Git", off: ready ?? need(staged, t("没有已暂存的改动")), run: () => void openFixup() },
    { id: "git.commit.no_verify", name: t("提交，跳过钩子（--no-verify）"), group: "Git", off: ready ?? need(staged, t("没有已暂存的改动")), run: commitWithoutHooks },
    { id: "git.patch.apply", name: t("应用补丁…"), group: "Git", off: ready, run: pickPatchFile },
    { id: "git.patch.clipboard", name: t("从剪贴板应用补丁"), group: "Git", off: ready, run: () => void applyFromClipboard() },
    { id: "git.tag.new", name: t("新建标签…"), group: "Git", off: ready ?? need(!!now?.head, t("暂无提交")), run: () => void newTag(now!.head!, "") },
    {
      id: "git.stash.staged",
      name: t("仅贮藏已暂存的改动…"),
      group: "Git",
      off: ready ?? need(staged, t("没有已暂存的改动")) ?? need(stagedStashOk(), t("需要 git 2.35")),
      run: () => void stashMode("staged"),
    },
    { id: "git.stash.keep", name: t("贮藏并保留已暂存改动…"), group: "Git", off: ready ?? need(staged, t("没有已暂存的改动")), run: () => void stashMode("keep_index") },
    { id: "git.fetch.prune", name: t("获取并清理已删除的远程分支"), group: "Git", off: ready ?? need(hasRemote, t("未配置远程")), run: () => fetch({ prune: true }) },
    { id: "git.pull.rebase", name: t("拉取（变基）"), group: "Git", off: ready ?? need(hasRemote && onBranch, t("当前分支无法拉取")), run: () => void pull("rebase") },
    { id: "git.pull.ff", name: t("拉取（仅快进）"), group: "Git", off: ready ?? need(hasRemote && onBranch, t("当前分支无法拉取")), run: () => void pull("ff_only") },
    { id: "git.push.upstream", name: t("推送并设置上游…"), group: "Git", off: ready ?? need(hasRemote && onBranch, t("当前分支无法推送")), run: pushSetUpstream },
    { id: "git.sweep", name: t("清理上游已删除的分支…"), group: "Git", off: ready ?? need(goneBranches().length > 0, t("没有上游已删除的分支")), run: () => void sweepGone() },
    { id: "git.remote.add", name: t("添加远程…"), group: "Git", off: ready, run: () => void addRemote() },
    { id: "git.author", name: t("设置提交作者…"), group: "Git", off: ready, run: () => void editAuthor() },
    { id: "git.compare", name: t("比较…"), group: "Git", off: offPage, run: () => go(gitUrl(repo, "/compare")) },
    { id: "git.recover", name: t("找回提交"), group: "Git", off: offPage, run: () => go(gitUrl(repo, "/recover")) },
    ...(repo && spot.value?.page ? [{ id: "git.requests", name: spot.value.heading, group: "Git", run: () => go(requestUrl(repo)) }] : []),
    { id: "git.file_history", name: t("文件历史…"), group: "Git", off: offPage, run: () => (pickingFile.value = repo) },
    {
      id: "git.graph.stashes",
      name: graphOption("stashes") ? t("提交图：隐藏贮藏") : t("提交图：显示贮藏"),
      group: "Git",
      off: offPage,
      run: () => toggleGraphOption("stashes"),
    },
    {
      id: "git.graph.first_parent",
      name: graphOption("first_parent") ? t("提交图：显示全部提交") : t("提交图：仅第一父提交"),
      group: "Git",
      off: offPage,
      run: () => toggleGraphOption("first_parent"),
    },
    {
      id: "git.web.repo",
      name: t("在浏览器中打开仓库"),
      group: "Git",
      off: offPage ?? need(web.length > 0, t("远程地址不属于托管平台")),
      run: () => web[0]?.run?.(),
    },
    {
      id: "git.web.request",
      name: tf("创建{request}…", { request: requestName() }),
      group: "Git",
      off: offPage ?? need(web.length > 0 && onBranch, t("远程地址不属于托管平台")) ?? need(!!request, t("当前分支尚未推送")),
      run: () => void createRequest(),
    },
    { id: "git.output", name: t("查看输出"), group: "Git", off: offPage, run: () => (go(gitUrl(repo, "")), (outputOpen.value = { repo })) },
    { id: "git.activity", name: t("活动：git 命令"), group: "Git", off: offPage, run: () => (activityOpen.value = { repo }) },
    // 插件的：页面，放在这里的命令
    ...(can("plugins") ? viewTabs("page") : []).map((tab) => ({ id: `plugin.${tab.key}`, name: tab.name, group: page, mark: tab.icon, run: () => go(pluginUrl(tab.key)) })),
    ...commandsAt("app").map((one) => ({
      id: `plugin.${one.plugin}/${one.id}`,
      name: one.name,
      group: one.by,
      mark: one.icon,
      run: () => void runCommand(one, { kind: "app" }),
    })),
  ];
  return list;
}

/** 添加仓库的几种：对话框在 Git、文件两页的标签行里，不在这两页先到 Git 页。 */
function addRepo(what: "open" | "clone" | "new"): void {
  const at = route.value;
  if (at.page !== "git" && at.page !== "files") go("/git");
  askAdd(what, "");
}

/** 当前仓库的分支和标签：当前分支在最前，再是别的本地分支、远程分支、标签。 */
function refRows(): RefRow[] {
  const mine = current();
  if (!repoHere() || !mine) return [];
  const view = JSON.parse(mine.refs("")) as {
    branches: Node[];
    remotes: { name: string; children: Node[] }[];
    tags: { name: string; target: string }[];
  };
  const local: RefRow[] = [];
  const walk = (nodes: Node[], out: (branch: NonNullable<Node["branch"]>) => void) => {
    for (const node of nodes) {
      if (node.branch) out(node.branch);
      if (node.children) walk(node.children, out);
    }
  };
  walk(view.branches, (branch) => local.push({ kind: "branch", name: branch.name, current: !!branch.current, target: branch.target, branch }));
  local.sort((a, b) => Number(b.current) - Number(a.current));
  const remote: RefRow[] = [];
  for (const one of view.remotes) {
    walk(one.children, (branch) => {
      if (branch.name.endsWith("/HEAD")) return;
      remote.push({ kind: "remote", name: branch.name, current: false, target: branch.target });
    });
  }
  const tags: RefRow[] = view.tags.map((tag) => ({ kind: "tag", name: tag.name, current: false, target: tag.target }));
  return [...local, ...remote, ...tags];
}

/** 对一个分支、标签能做的事，第一项是回车做的那件（同电脑版 palette_ref_actions）。 */
function refActions(row: RefRow, repo: string): MenuEntry[] {
  const cur = currentName();
  const name = row.name;
  const full = row.kind === "branch" ? `refs/heads/${name}` : row.kind === "remote" ? `refs/remotes/${name}` : `refs/tags/${name}`;
  const list: MenuEntry[] = [];
  if (row.kind === "branch" && !row.current) list.push({ text: tf("切换到 {name}", { name }), run: () => void checkoutBranch(name) });
  if (row.kind === "remote") list.push({ text: t("检出为本地分支"), run: () => void checkoutRemote(name) });
  list.push({ text: t("在提交图中定位"), run: () => go(gitUrl(repo, `/commit/${encodeURIComponent(row.target)}`)) });
  if (!row.current) {
    list.push(
      { text: tf("合并 {name} 到 {cur}…", { name, cur }), run: () => void merge(name, full) },
      { text: tf("将 {cur} 变基到 {name}…", { cur, name }), run: () => void rebase(full, name, full) },
      {
        text: tf("与 {cur} 比较", { cur }),
        run: () => compareEnds(repo, { rev: name, kind: row.kind === "branch" ? "branch" : row.kind === "remote" ? "remote" : "tag" }, { rev: "HEAD", kind: "head" }),
      },
    );
  }
  if (row.kind === "branch") {
    const pinned = pinnedBranches(repo).includes(name);
    list.push({ text: pinned ? t("取消置顶") : t("置顶"), run: () => togglePin(repo, name) });
    if (!row.current && row.branch) {
      const branch = row.branch;
      list.push({ text: t("删除…"), run: () => void deleteBranch(branch) });
    }
  }
  list.push({ text: t("复制名称"), run: () => void copyText(name) });
  return list;
}

/** 对一个文件能做的事：第一项是回车做的（看历史）。 */
function fileActions(path: string, repo: string): MenuEntry[] {
  return [
    { text: t("文件历史"), run: () => go(fileHistoryUrl(repo, path)) },
    { text: t("逐行追溯"), run: () => go(blameUrl(repo, path)) },
    { text: t("在文件页中打开"), run: () => openInFiles(repo, path) },
    { text: t("复制路径"), run: () => void copyText(path) },
  ];
}

/** 能选的一项（不含分隔、标题）。 */
function runnable(items: MenuEntry[]): Extract<MenuEntry, { text: string }>[] {
  return items.filter((one): one is Extract<MenuEntry, { text: string }> => "text" in one && !one.head && !!one.run && !one.disabled);
}

/** Ctrl+P 打开、再按关上（挂在外壳上；键见快捷键设置）。 */
export function usePaletteKey(): void {
  useKey("quick", () => {
    if (!paletteOpen.value && document.querySelector(".dim")) return;
    paletteOpen.value = !paletteOpen.value;
  });
}

export function CommandPaletteRoot() {
  return (
    <>
      {paletteOpen.value && <CommandPalette onClose={() => (paletteOpen.value = false)} />}
      {pickingFile.value && <FilePicker repo={pickingFile.value} onClose={() => (pickingFile.value = null)} />}
    </>
  );
}

function CommandPalette(props: { onClose: () => void }) {
  const repo = repoHere();
  // 打开时取一次清单（同电脑版）
  const cmds = useMemo(commands, []);
  const rows = useMemo(refRows, []);
  const repoList = useMemo(() => repos.value, []);
  const opened = useMemo(() => new Set([repo]), []);
  const palette = useMemo(() => {
    const done = recent();
    return new Palette(
      JSON.stringify(cmds.map((cmd) => ({ name: cmd.name, group: `${cmd.group} ${cmd.also ?? ""}`, off: !!cmd.off, recent: done.indexOf(cmd.id) >= 0 ? done.indexOf(cmd.id) : undefined }))),
      JSON.stringify(rows.map((row) => row.name)),
      JSON.stringify(repoList.map((one) => `${one.name} ${one.path}`)),
    );
  }, []);
  useEffect(() => () => palette.free(), []);
  const [raw, setRaw] = useState("");
  const [picked, setPicked] = useState<Group | "">("");
  const [expanded, setExpanded] = useState<Group[]>([]);
  const [files, setFiles] = useState<"idle" | "loading" | { count: number; cut: boolean } | { error: string }>("idle");
  const [selected, setSelected] = useState(0);
  const [sub, setSub] = useState<{ title: string; items: Extract<MenuEntry, { text: string }>[]; at: number } | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  /** 文件名单：核心里一份拿来找，这里一份拿来显示 */
  const fileNames = useRef<string[]>([]);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  const view = JSON.parse(palette.lines(raw, picked, JSON.stringify(expanded))) as { scope: Group | null; query: string; lines: Line[] };
  // 文件清单输入了字、或者只看文件时才读（同电脑版）
  const wantFiles = !!repo && (view.query !== "" || view.scope === "files");
  useEffect(() => {
    if (!wantFiles || files !== "idle") return;
    const live = connection();
    if (!live) return;
    setFiles("loading");
    live.call<{ items: string[] }>("repo.files", { repo, kind: "all" }).then(
      (got) => {
        // 再多筛起来慢，也翻不过来（同电脑版 FILES_MAX）
        const cut = got.items.length > FILES_MAX;
        fileNames.current = cut ? got.items.slice(0, FILES_MAX) : got.items;
        palette.set_files(JSON.stringify(fileNames.current));
        setFiles({ count: fileNames.current.length, cut });
      },
      (err) => setFiles({ error: tf("无法读取文件列表：{err}", { err: reason(err) }) }),
    );
  }, [wantFiles]);
  // 能用方向键选的：各项和「另有 n 项…」（同电脑版）
  const bare = view.lines.length === 0;
  // 文件清单还没读到的先不列：别的一项都没有时，回车会误选它
  if (view.scope === null && view.query && can("search") && !(wantFiles && (files === "idle" || files === "loading"))) view.lines.push({ line: "talks" });
  const items = view.lines.filter((line): line is Pickable => line.line !== "header");
  const at = Math.min(selected, Math.max(items.length - 1, 0));
  // 高亮的滚进看得见的地方
  useEffect(() => {
    list.current?.querySelector(".cpal-row.on")?.scrollIntoView({ block: "nearest" });
  }, [at, sub?.at]);

  const close = props.onClose;
  const pick = (line: Pickable) => {
    if (line.line === "talks") {
      close();
      go(`/search?${new URLSearchParams({ q: view.query })}`);
      return;
    }
    if (line.line === "more") {
      setExpanded([...expanded, line.group]);
      input.current?.focus();
      return;
    }
    switch (line.group) {
      case "repos": {
        const one = repoList[line.item];
        close();
        const page = route.value.page === "files" ? filesUrl(one.path) : gitUrl(one.path);
        go(page);
        return;
      }
      case "commands": {
        const cmd = cmds[line.item];
        if (cmd.off) {
          setHint(tf("「{name}」不可用：{why}", { name: cmd.name, why: cmd.off }));
          return;
        }
        remember(cmd.id);
        close();
        cmd.run();
        return;
      }
      case "refs": {
        const row = rows[line.item];
        const first = runnable(refActions(row, repo))[0];
        close();
        first?.run?.();
        return;
      }
      case "files": {
        close();
        go(fileHistoryUrl(repo, fileNames.current[line.item]));
        return;
      }
    }
  };
  const toggleSub = () => {
    if (sub) return setSub(null);
    const line = items[at]?.line === "item" ? (items[at] as Extract<Line, { line: "item" }>) : undefined;
    if (line?.group === "refs") {
      const row = rows[line.item];
      setSub({ title: row.name, items: runnable(refActions(row, repo)), at: 0 });
    } else if (line?.group === "files") {
      const path = fileNames.current[line.item];
      if (path) setSub({ title: path, items: runnable(fileActions(path, repo)), at: 0 });
    } else setHint(t("仅分支、标签和文件支持 Tab 查看更多操作。"));
  };
  const onKey = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    if (sub) {
      const count = Math.max(sub.items.length, 1);
      if (event.key === "ArrowDown") setSub({ ...sub, at: (sub.at + 1) % count });
      else if (event.key === "ArrowUp") setSub({ ...sub, at: (sub.at + count - 1) % count });
      else if (event.key === "Escape" || event.key === "ArrowLeft" || event.key === "Tab") setSub(null);
      else if (event.key === "Enter") {
        const one = sub.items[sub.at];
        close();
        one?.run?.();
      } else return;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    const count = items.length;
    // 换选中的才清掉提示：Enter、Tab 刚说的「不可用」要留着
    if (event.key === "ArrowDown" && count) (setSelected((at + 1) % count), setHint(null));
    else if (event.key === "ArrowUp" && count) (setSelected((at + count - 1) % count), setHint(null));
    else if (event.key === "Enter" && items[at]) pick(items[at]);
    else if (event.key === "Tab") toggleSub();
    else return;
    event.preventDefault();
  };

  const empty = (() => {
    if (!bare) return null;
    if (view.scope === "files" && files === "loading") return t("正在读取文件列表…");
    if (view.scope === "files" && typeof files === "object" && "error" in files) return files.error;
    if (typeof files === "object" && "cut" in files && files.cut && view.query) return tf("没有匹配的结果。文件太多，只搜索了前 {n} 个，请输入更具体的路径。", { n: FILES_MAX });
    if ((view.scope === "refs" || view.scope === "files") && !repo) return t("请打开仓库页以搜索分支或文件。");
    return view.query ? t("没有匹配的结果") : t("暂无项目");
  })();
  let index = -1;
  return (
    <Dialog title={t("快速打开")} onClose={close} width={640} class="cpal-dlg" bare>
      <div class="cpal" onKeyDown={onKey}>
        <label class="cpal-in">
          <Icon name="search" />
          <input
            ref={input}
            value={raw}
            spellcheck={false}
            placeholder={t("搜索仓库、命令、分支、文件")}
            onInput={(event) => {
              setRaw(event.currentTarget.value);
              setSelected(0);
              setSub(null);
              setHint(null);
              // 换了搜的字：展开过的组收回去（同电脑版）
              setExpanded([]);
            }}
          />
        </label>
        <div class="cpal-scopes">
          {SCOPES.map(([group, title, mark]) => (
            <button
              key={group}
              class={(view.scope ?? "") === group ? "on" : ""}
              // 不在仓库页时没有分支、文件可找（同电脑版）
              disabled={!repo && (group === "refs" || group === "files")}
              onClick={() => {
                // 点范围：输入框里的前缀去掉，照点的
                setRaw(raw.replace(/^\s*[>＞@/]/, ""));
                setPicked(group);
                setSelected(0);
                setSub(null);
                input.current?.focus();
              }}
            >
              {title()}
              {mark && <em>{mark}</em>}
            </button>
          ))}
        </div>
        <div class="cpal-list" ref={list}>
          {!sub && empty && <div class="cpal-empty">{empty}</div>}
          {sub ? (
            <>
              <div class="cpal-gh">
                <span class="nm" title={sub.title}>
                  {sub.title}
                </span>
                <button onClick={() => setSub(null)}>{t("Esc 返回")}</button>
              </div>
              {sub.items.map((one, ix) => (
                <button
                  key={one.text}
                  class={`cpal-row ${ix === sub.at ? "on" : ""} ${one.danger ? "bad" : ""}`}
                  onMouseMove={() => sub.at !== ix && setSub({ ...sub, at: ix })}
                  onClick={() => {
                    close();
                    one.run?.();
                  }}
                >
                  <span class="nm">{one.text}</span>
                </button>
              ))}
            </>
          ) : (
            view.lines.map((line) => {
              if (line.line === "talks") {
                const mine = (index += 1);
                return (
                  <Fragment key="talks">
                    <div class="cpal-gh">{t("对话")}</div>
                    <button class={`cpal-row ${mine === at ? "on" : ""}`} onMouseMove={() => mine !== at && setSelected(mine)} onClick={() => pick(line)}>
                      <Icon name="search" />
                      <span class="nm">{tf("在对话中搜索「{word}」", { word: view.query })}</span>
                    </button>
                  </Fragment>
                );
              }
              if (line.line === "header") {
                return (
                  <div key={`h-${line.group}`} class="cpal-gh">
                    {GROUP_TITLES[line.group]()}
                    <span>{line.total}</span>
                  </div>
                );
              }
              index += 1;
              if (line.line === "more") {
                const mine = index;
                return (
                  <button key={`m-${line.group}`} class={`cpal-row more ${mine === at ? "on" : ""}`} onMouseMove={() => mine !== at && setSelected(mine)} onClick={() => pick(line)}>
                    {tf("另有 {more} 项…", { more: line.more })}
                  </button>
                );
              }
              const mine = index;
              const on = mine === at;
              return (
                <ItemRow
                  key={`${line.group}-${line.item}`}
                  line={line}
                  on={on}
                  cmds={cmds}
                  rows={rows}
                  repos={repoList}
                  files={fileNames.current}
                  opened={opened}
                  hover={() => !on && setSelected(mine)}
                  pick={() => pick(line)}
                />
              );
            })
          )}
        </div>
        {hint && <div class="cpal-hint">{hint}</div>}
        <div class="cpal-foot">{t("↑↓ 选择 · Enter 确认 · Tab 更多操作")}</div>
      </div>
    </Dialog>
  );
}

function ItemRow(props: {
  line: Extract<Line, { line: "item" }>;
  on: boolean;
  cmds: Cmd[];
  rows: RefRow[];
  repos: { name: string; path: string }[];
  files: string[];
  opened: Set<string>;
  hover: () => void;
  pick: () => void;
}) {
  const { line } = props;
  let icon = "file";
  let mark: string | undefined;
  let name = "";
  let note = "";
  let trail = "";
  let off = false;
  let current = false;
  switch (line.group) {
    case "repos": {
      const one = props.repos[line.item];
      icon = "folderGit";
      name = one.name;
      note = one.path;
      trail = props.opened.has(one.path) ? t("已打开") : "";
      break;
    }
    case "commands": {
      const cmd = props.cmds[line.item];
      icon = commandIcon(cmd.id);
      mark = cmd.mark;
      name = cmd.name;
      note = cmd.group;
      trail = cmd.off ?? cmd.keys ?? "";
      off = !!cmd.off;
      break;
    }
    case "refs": {
      const row = props.rows[line.item];
      const kinds: Record<RefKind, [string, string]> = {
        branch: ["gitBranch", row.current ? t("当前分支") : t("本地分支")],
        remote: ["cloud", t("远程分支")],
        tag: ["tag", t("标签")],
      };
      [icon, note] = kinds[row.kind];
      name = row.name;
      current = row.current;
      break;
    }
    case "files": {
      const path = props.files[line.item] ?? "";
      const cut = path.lastIndexOf("/");
      icon = fileIconOf(path);
      name = path.slice(cut + 1);
      note = cut > 0 ? path.slice(0, cut) : "";
      break;
    }
  }
  return (
    <button class={`cpal-row ${props.on ? "on" : ""} ${off ? "off" : ""}`} onMouseMove={props.hover} onClick={props.pick}>
      {mark === undefined ? <Icon name={icon} /> : <PluginMark svg={mark} />}
      <span class="nm">{name}</span>
      <span class="cpal-note">{note}</span>
      {trail && <span class="cpal-trail">{trail}</span>}
      {current && <Icon name="check" class="cpal-now" />}
    </button>
  );
}
