// Git、文件页标题栏下面的一行仓库标签（同电脑版 fr-app/src/workspace/repo_tabs.rs）：最左工作区按钮
// （换工作区、新建、管理），后面这一组的仓库一个一个标签，最右「+」添加仓库。先后、拖动排序、放不下
// 收哪些、当前的是哪个由核心算（fr_core::repo_tabs，两端同一套）；先后记在这个浏览器里。列表里没有的（会话里点到
// 的目录、工作树）排在最后，右键能关。
import { effect, signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { fit_tabs, path_within } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { busy, gitUrl, isPlain, loadStatuses, markPlain, pathOf, repoPath, repos, slugOf, statusOf } from "./gitState";
import { dropDocs, filesUrl, unsavedIn } from "./filesState";
import { entered, findSubrepos, subPath, subrepos } from "./gitTrees";
import { addRepos, AddRepoDialogs, askAdd } from "./RepoAdd";
import { NextSteps } from "./NextSteps";
import { account, call, core, failure, generation, go, hostName, keyed, link, reconnect, revealGroup, route, tick, via, viaName, type Route } from "./state";
import { openWorkspace } from "./Manage";
import { useKey } from "./keys";
import { commandItems } from "./pluginCommands";
import { attempt, choose, confirm, copyText, input, menu, type MenuEntry, say } from "./ui";
import "./tabs.css";

interface Choice {
  pick: string;
  name: string;
  count: number;
}
interface Tab {
  path: string;
  name: string;
  color: number;
  pinned: boolean;
  root?: string;
}
interface Row {
  pick: string;
  choices: Choice[];
  tabs: Tab[];
  active?: number;
}
interface Order {
  pinned: string[];
  order: string[];
}

/** 标签之间的空、收起的下拉按钮占的宽 */
const GAP = 3;
const MORE = 58;

const PICK = "kuai.tabs.pick";
/** 改了先后、选了别的组：重画 */
const stamp = signal(0);

function picked(): string {
  return localStorage.getItem(keyed(PICK)) ?? "";
}

function orderOf(pick: string): Order {
  try {
    const saved = JSON.parse(localStorage.getItem(keyed(`kuai.tabs.order:${pick}`)) ?? "null") as Order | null;
    return { pinned: saved?.pinned ?? [], order: saved?.order ?? [] };
  } catch {
    return { pinned: [], order: [] };
  }
}

function saveOrder(pick: string, order: Order): void {
  localStorage.setItem(keyed(`kuai.tabs.order:${pick}`), JSON.stringify(order));
  stamp.value++;
}

/** 这一行：`current` 是正看着的仓库。它不在选的那一组里时换到它所在的工作区（同电脑版 `note_repo`）。 */
function rowOf(current: string | null): Row {
  void tick.value;
  void stamp.value;
  void repos.value;
  const host = core();
  if (!host) return { pick: "", choices: [], tabs: [] };
  const opened = JSON.stringify(openedRepos());
  const read = (pick: string) => {
    const order = orderOf(pick);
    return JSON.parse(host.tab_row(pick, JSON.stringify(order.pinned), JSON.stringify(order.order), current ?? undefined, opened)) as Row;
  };
  const row = read(picked());
  if (!current || row.active !== undefined) return row;
  const home = host.tab_group_of(current);
  return home === row.pick ? row : read(home);
}

/** 上次在这一组看的仓库；没看过、不在了的是第一个标签。Git 页、文件页没指定仓库时打开它。 */
export function lastRepo(): string | null {
  const row = rowOf(null);
  const saved = localStorage.getItem(keyed(`kuai.tabs.last:${row.pick}`));
  if (saved && row.tabs.some((tab) => tab.path === saved)) return saved;
  return row.tabs[0]?.path ?? null;
}

const OPENED = "kuai.opened";

/** 这个标签页里打开过的仓库（管理页「已打开」那一列，同电脑版开着的标签页）。 */
export function openedRepos(): string[] {
  try {
    return JSON.parse(sessionStorage.getItem(keyed(OPENED)) ?? "[]") as string[];
  } catch {
    return [];
  }
}

/** 记成打开过（一次打开几个时，最后一个才去看）。 */
export function markOpened(paths: string[]): void {
  const now = openedRepos();
  const next = [...now, ...paths.filter((path) => !now.includes(path))];
  sessionStorage.setItem(keyed(OPENED), JSON.stringify(next));
}

/** 它和它里面的（子仓库）不算打开着了：关了标签、从列表里移除了。 */
export function forgetOpened(path: string): void {
  const inside = (one: string) => path_within(path, one) !== undefined;
  const now = openedRepos();
  sessionStorage.setItem(keyed(OPENED), JSON.stringify(now.filter((one) => !inside(one))));
  for (const one of now) if (inside(one)) markPlain(one, false);
  stamp.value++;
}

/** 在这台主机的仓库列表里（子仓库跟着它所在的仓库算）。 */
function listed(path: string): boolean {
  return repos.value.some((repo) => path_within(repo.path, path) !== undefined);
}

/** 关掉单独开着的一个标签（同电脑版 `close_loose`）：正看着它的话换到旁边的，没有别的回会话页。 */
async function closeLoose(page: Page, row: Row, tab: Tab): Promise<void> {
  if (unsavedIn(tab.path)) {
    const ok = await confirm({
      title: tf("关闭「{name}」？", { name: tab.name }),
      body: t("关闭将丢失未保存的修改。"),
      action: t("放弃修改并关闭"),
      danger: true,
    });
    if (!ok) return;
  }
  const at = row.tabs.indexOf(tab);
  const beside = row.tabs[at + 1] ?? row.tabs[at - 1];
  const now = route.value;
  const front = (now.page === "git" || now.page === "files") && row.active === at;
  dropDocs(tab.path);
  forgetOpened(tab.path);
  if (!front) return;
  if (beside) open(page, beside.path);
  else go("/");
}

/** 记下正在看的仓库：仓库那一行换到它所在的组，这一组上次看的是它。从总览进去的工作树、子仓库不单独留标签。 */
export function rememberRepo(path: string): void {
  if (!entered.value[path]) markOpened([path]);
  const row = rowOf(path);
  if (row.pick !== picked()) {
    localStorage.setItem(keyed(PICK), row.pick);
    stamp.value++;
  }
  localStorage.setItem(keyed(`kuai.tabs.last:${row.pick}`), path);
}

type Page = "git" | "files";

function open(page: Page, path: string): void {
  go(page === "git" ? gitUrl(path) : filesUrl(path));
}

/** 换一组：打开这一组上次看的，没有就第一个。 */
function pickGroup(page: Page, pick: string): void {
  localStorage.setItem(keyed(PICK), pick);
  stamp.value++;
  const next = lastRepo();
  go(next ? (page === "git" ? gitUrl(next) : filesUrl(next)) : `/${page}`);
}

/** 能换到的工作区（命令面板用）：看着的那一组不列。 */
export function otherGroups(): { pick: string; name: string; run: () => void }[] {
  const row = rowOf(null);
  const page: Page = route.value.page === "files" ? "files" : "git";
  return row.choices.filter((one) => one.pick !== row.pick).map((one) => ({ pick: one.pick, name: one.name, run: () => pickGroup(page, one.pick) }));
}

/** 固定、取消固定。 */
function togglePin(pick: string, path: string): void {
  const now = orderOf(pick);
  const held = now.pinned.includes(path);
  saveOrder(pick, {
    pinned: held ? now.pinned.filter((one) => one !== path) : [...now.pinned, path],
    order: now.order,
  });
}

/** 改主机上存的：失败说原因。 */
function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

async function newWorkspace(page: Page): Promise<void> {
  const host = core();
  if (!host) return;
  const name = await input({ title: t("新建工作区"), label: t("名称"), placeholder: t("例如「公司」或「个人」"), value: "", action: t("新建") });
  if (name === null) return;
  const made = JSON.parse(host.workspace_new(name, undefined)) as { id: string; ops: unknown[] };
  if (await apply(made.ops)) pickGroup(page, made.id);
}

/** 改仓库的显示名（留空用目录名）。`name` 是现在的名字。 */
export async function renameRepo(path: string, name: string): Promise<void> {
  const host = core();
  if (!host) return;
  const next = await input({ title: t("重命名仓库"), label: path, raw: true, placeholder: t("留空使用目录名"), value: name, action: t("重命名") });
  if (next === null) return;
  const before = slugOf(path);
  if (!(await apply(JSON.parse(host.repo_rename(path, next))))) return;
  // 网址里写的是仓库名：开着的就是它，换成新名字（主机推来新名单后），不然找不到仓库
  const at = route.value;
  if (at.page !== "git" && at.page !== "files") return;
  const parts = location.pathname.slice(location.pathname.indexOf(`/${at.page}/`)).split("/");
  if (decodeURIComponent(parts[2] ?? "") !== before) return;
  const moved = await new Promise<boolean>((done) => {
    const stop = window.setTimeout(() => (off(), done(false)), 5000);
    const off = effect(() => {
      void tick.value;
      if (slugOf(path) === before) return;
      window.clearTimeout(stop);
      queueMicrotask(() => off());
      done(true);
    });
  });
  if (!moved) return;
  parts[2] = encodeURIComponent(slugOf(path));
  go(parts.join("/") + location.search, true);
}

/** 「此主机上的仓库…」：选这台主机上还不在工作区 `id` 里的仓库，放进来并打开。 */
async function pickInto(page: Page, id: string, name: string): Promise<void> {
  const host = core();
  if (!host) return;
  const members = JSON.parse(host.tab_row(id, "[]", "[]", undefined)) as Row;
  const rest = repos.value.filter((repo) => !members.tabs.some((tab) => tab.path === repo.path));
  if (rest.length === 0) {
    say({ text: t("此主机上的仓库都已在该工作区中。") });
    return;
  }
  const got = await choose({
    title: tf("添加到「{name}」", { name }),
    options: rest.map((repo) => ({ label: repo.name, detail: repo.path })),
    selected: 0,
    action: t("添加"),
  });
  if (!got) return;
  const repo = rest[got.index];
  if (await apply(JSON.parse(host.workspace_member(id, repo.path, true)))) open(page, repo.path);
}

/** 仓库属于哪些工作区（右键菜单「打开工作区」「添加到工作区」用）。 */
function homesOf(path: string): { id: string; name: string; on: boolean }[] {
  const host = core();
  if (!host) return [];
  const page = JSON.parse(host.repos_page("")) as { rows: { path: string; workspaces: { id: string }[] }[]; filters: { key: string; name: string }[] };
  const mine = page.rows.find((row) => row.path === path)?.workspaces.map((ws) => ws.id) ?? [];
  return page.filters
    .filter((one) => one.key !== "" && one.key !== "-")
    .map((one) => ({ id: one.key, name: one.name, on: mine.includes(one.key) }));
}

function tabMenu(page: Page, row: Row, tab: Tab, inner: string | null): MenuEntry[] {
  const host = core();
  // 不是仓库的目录：没有工作区、重命名
  const plain = isPlain(tab.path);
  const items: MenuEntry[] = [{ text: tab.pinned ? t("取消固定") : t("固定"), run: () => togglePin(row.pick, tab.path) }];
  if (inner) items.push({ text: tf("固定「{name}」", { name: inner.split(/[\\/]/).pop() ?? inner }), run: () => togglePin(row.pick, inner) });
  if (!listed(tab.path) && openedRepos().includes(tab.path)) items.push({ text: t("关闭"), run: () => void closeLoose(page, row, tab) });
  items.push({ sep: true }, { text: t("查看会话"), run: () => ((revealGroup.value = tab.path), go("/")) }, { sep: true });
  const homes = homesOf(tab.path);
  const mine = homes.filter((one) => one.on);
  const others = homes.filter((one) => !one.on);
  const add = (id: string) => void (host && apply(JSON.parse(host.workspace_member(id, tab.path, true))));
  const addItems: MenuEntry[] = [
    ...others.map((one) => ({ text: one.name, icon: "layers", trail: hostName(), run: () => add(one.id) })),
    ...(others.length > 0 ? [{ sep: true } as MenuEntry] : []),
    {
      text: t("新建工作区并添加…"),
      icon: "plus",
      run: async () => {
        if (!host) return;
        const name = await input({ title: t("新建工作区"), label: t("名称"), value: "", action: t("新建") });
        if (name === null) return;
        const made = JSON.parse(host.workspace_new(name, tab.path)) as { id: string; ops: unknown[] };
        if (await apply(made.ops)) pickGroup(page, made.id);
      },
    },
  ];
  // 子仓库不放进工作区：没有这一项
  const sub = !!tab.root;
  if (plain) {
    // 没有工作区
  } else if (mine.length === 0) {
    if (!sub) items.push({ text: t("添加到工作区"), children: addItems });
  } else {
    // 同电脑版 ws_links::open：到管理页的仓库一节，选中这个工作区
    if (mine.length === 1) items.push({ text: t("打开工作区"), run: () => openWorkspace(mine[0].id) });
    else items.push({ text: t("打开工作区"), children: mine.map((one) => ({ text: one.name, icon: "layers", trail: hostName(), run: () => openWorkspace(one.id) })) });
    if (!sub) items.push({ text: t("添加到其他工作区"), children: addItems });
  }
  if (!plain) items.push({ sep: true });
  items.push({
    text: t("在新窗口打开"),
    run: () => window.open(page === "git" ? gitUrl(tab.path) : filesUrl(tab.path), "_blank", `popup,width=${window.outerWidth},height=${window.outerHeight}`),
  });
  if (!plain) items.push({ text: t("重命名…"), run: () => void renameRepo(tab.path, tab.name === (tab.path.split(/[\\/]/).pop() ?? "") ? "" : tab.name) });
  items.push({ text: plain ? t("复制路径") : t("复制仓库路径"), run: () => void copyText(tab.path) });
  if (!plain) items.push(...commandItems({ kind: "repo", path: tab.path }));
  return items;
}

/** 找到的子仓库（完整路径）。 */
function subsOf(path: string): string[] {
  return (subrepos.value[path]?.repos ?? []).map((rel) => subPath(path, rel));
}

/** 子仓库里有改动。 */
function subsChanged(path: string): boolean {
  return subsOf(path).some((sub) => (statusOf(sub)?.changes ?? 0) > 0);
}

/** 标签名字后面的：有冲突写「冲突」，有改动写几个，只有子仓库有改动的是一个点。 */
function TabNote(props: { path: string }) {
  const status = statusOf(props.path);
  if (status?.conflicted) return <em class="wait">{t("冲突")}</em>;
  if (status?.changes) return <em>{status.changes}</em>;
  return subsChanged(props.path) ? <i class="rtb-dot" /> : null;
}

/** 拖动时不用浏览器的拖影（改不了字），自己画一块跟着鼠标。 */
const BLANK = new Image();
BLANK.src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

/** 停上去看的两行：名字，路径和改动、待推送拉取。 */
function tipOf(tab: Tab): string {
  const status = statusOf(tab.path);
  const parts = [tab.path];
  if (status?.changes) parts.push(tf("{n} 个改动", { n: status.changes }));
  else if (subsChanged(tab.path)) parts.push(t("子仓库有改动"));
  if (status?.ahead) parts.push(tf("{n} 个提交待推送", { n: status.ahead }));
  if (status?.behind) parts.push(tf("{n} 个提交待拉取", { n: status.behind }));
  return `${tab.name}\n${parts.join(" · ")}`;
}

/** 标签前面的：不是仓库的目录画文件夹，仓库不画。 */
function TabMark(props: { tab: Tab }) {
  return isPlain(props.tab.path) ? <Icon name="folder" class="rtb-dir" /> : null;
}

export function RepoTabs(props: { at: Route }) {
  const at = props.at;
  const page: Page = at.page === "files" ? "files" : "git";
  const current = "repo" in at && at.repo ? pathOf(at.repo) : lastRepo();
  const row = rowOf(current);
  const live = link.value.phase === "live";
  // Ctrl+Tab、Ctrl+Shift+Tab：下一个、上一个仓库（同电脑版 NextTab、PrevTab）
  const step = (by: number) => {
    if (row.tabs.length < 2) return false;
    const from = row.active ?? -1;
    open(page, row.tabs[(from + by + row.tabs.length) % row.tabs.length].path);
  };
  useKey("tab.next", () => step(1));
  useKey("tab.prev", () => step(-1));
  // 各个标签上的改动点：进来时、连上时读一遍，之后隔一会儿读一遍
  const round = generation.value;
  const beat = tick.value;
  const subKey = row.tabs.flatMap((tab) => (tab.root ? [] : subsOf(tab.path))).join("\n");
  useEffect(() => void loadStatuses(subKey ? subKey.split("\n") : []), [round, beat, repos.value.length, subKey]);
  // 当前标签有子仓库才有「⌄」：打开时找一遍
  const active = row.active !== undefined ? row.tabs[row.active] : undefined;
  useEffect(() => {
    if (active && !active.root && subrepos.value[active.path] === undefined) void findSubrepos(active.path);
  }, [active?.path, round]);
  // 放不下的收起：量各个标签的宽，照核心算的放
  const strip = useRef<HTMLDivElement>(null);
  const [shown, setShown] = useState<number[] | null>(null);
  const [width, setWidth] = useState(0);
  const key = row.tabs.map((tab) => `${tab.path}:${tab.pinned}`).join("|") + `#${row.active}`;
  useLayoutEffect(() => {
    const el = strip.current;
    if (!el) return;
    const widths = [...el.querySelectorAll<HTMLElement>(".rtb-tab")].map((tab) => tab.getBoundingClientRect().width);
    if (widths.length !== row.tabs.length) return;
    // 这一行减去两头固定的（工作区按钮、「+」）
    const line = el.parentElement!;
    const room = [...line.querySelectorAll<HTMLElement>("[data-fix]")].reduce((left, one) => left - one.offsetWidth - 6, line.clientWidth - 8);
    const fits = Array.from(fit_tabs(new Float32Array(widths), row.active ?? -1, room, MORE, GAP));
    const next = fits.length < row.tabs.length ? fits : null;
    if (JSON.stringify(next) !== JSON.stringify(shown)) setShown(next);
  }, [key, width]);
  useEffect(() => {
    const el = strip.current?.parentElement;
    if (!el) return;
    const watch = new ResizeObserver(() => setWidth(el.getBoundingClientRect().width));
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  // 拖着排先后：放下会排到谁的前面还是后面；`moves` 是真会挪（放回原位不画线），`pin` 是放下后固定与否会变成什么
  const [drag, setDrag] = useState<string | null>(null);
  const [aim, setAim] = useState<{ path: string; after: boolean; moves: boolean; pin: boolean | null } | null>(null);
  const [ghostAt, setGhostAt] = useState<{ x: number; y: number } | null>(null);
  useEffect(() => {
    if (!drag) return;
    const move = (event: DragEvent) => setGhostAt({ x: event.clientX, y: event.clientY });
    window.addEventListener("dragover", move);
    return () => window.removeEventListener("dragover", move);
  }, [drag]);
  /** 拖到 `target` 的前面或后面会怎样（同电脑版 aim_tab）。 */
  const plan = (target: string, after: boolean): { moves: boolean; pin: boolean | null } => {
    const host = core();
    if (!host || !drag) return { moves: false, pin: null };
    const order = orderOf(row.pick);
    const moved = host.tab_move(row.pick, JSON.stringify(order.pinned), JSON.stringify(order.order), current ?? undefined, drag, target, after, JSON.stringify(openedRepos()));
    if (!moved) return { moves: false, pin: null };
    const next = JSON.parse(moved) as Order;
    const was = order.pinned.includes(drag);
    const now = next.pinned.includes(drag);
    return { moves: true, pin: now !== was ? now : null };
  };
  const drop = (target: string, after: boolean) => {
    const host = core();
    if (!host || !drag) return;
    const order = orderOf(row.pick);
    const moved = host.tab_move(row.pick, JSON.stringify(order.pinned), JSON.stringify(order.order), current ?? undefined, drag, target, after, JSON.stringify(openedRepos()));
    if (moved) saveOrder(row.pick, JSON.parse(moved) as Order);
  };

  const choice = row.choices.find((one) => one.pick === row.pick);
  const wsMenu = (event: MouseEvent) =>
    menu(
      event.currentTarget as HTMLElement,
      [
        ...row.choices.map((one) => ({
          text: one.name,
          icon: "layers",
          on: one.pick === row.pick,
          trail: String(one.count),
          run: () => pickGroup(page, one.pick),
        })),
        { sep: true },
        { text: t("新建工作区…"), disabled: !live, run: () => void newWorkspace(page) },
        { text: t("管理仓库…"), run: () => go("/manage/repos") },
      ],
      { min: 240 },
    );
  const home = row.pick !== "*" && row.pick !== "-" ? row.pick : "";
  const addMenu = (event: MouseEvent) =>
    menu(
      event.currentTarget as HTMLElement,
      [
        ...(home
          ? [
              { text: t("此主机上的仓库…"), icon: "folderGit", run: () => void pickInto(page, home, choice?.name ?? "") },
              { sep: true } as MenuEntry,
            ]
          : []),
        { text: t("打开仓库…"), icon: "folderSearch", run: () => askAdd("open", home) },
        { text: t("克隆…"), icon: "dl", run: () => askAdd("clone", home) },
        { text: t("新建项目…"), icon: "folderPlus", run: () => askAdd("new", home) },
      ],
      { end: true },
    );
  const hidden = shown ? row.tabs.map((_, ix) => ix).filter((ix) => !shown.includes(ix)) : [];
  const moreMenu = (event: MouseEvent) => {
    const pinned = hidden.filter((ix) => row.tabs[ix].pinned);
    const label = (tab: Tab) => (tab.root ? `${tab.root} › ${tab.name}` : tab.name);
    // 同电脑版 render_tabs_more：名字、改动数，固定的画图钉；最下面「取消固定」
    menu(
      event.currentTarget as HTMLElement,
      [
        ...hidden.map((ix) => {
          const tab = row.tabs[ix];
          return {
            text: label(tab),
            icon: tab.pinned ? "pin" : isPlain(tab.path) ? "folder" : "folderGit",
            tail: (
              <span class="trail">
                <TabNote path={tab.path} />
              </span>
            ),
            run: () => open(page, tab.path),
          };
        }),
        ...(pinned.length > 0
          ? [
              { sep: true } as MenuEntry,
              { text: t("取消固定"), children: pinned.map((ix) => ({ text: label(row.tabs[ix]), run: () => togglePin(row.pick, row.tabs[ix].path) })) },
            ]
          : []),
      ],
      { min: 240, max: 480, end: true },
    );
  };
  const opBusy = busy.value !== null;

  return (
    <div class="rtb">
      <span class="rtb-ws" data-fix>
        <button class="wsb" title={t("切换工作区")} onClick={wsMenu}>
          <Icon name="layers" />
          <b>{choice?.name ?? t("未加入工作区")}</b>
          <Icon name="down" />
        </button>
        <i class="vl" />
      </span>
      <div class="rtb-strip" ref={strip}>
        {row.tabs.map((tab, ix) => {
          const on = ix === row.active;
          const folded = shown !== null && !shown.includes(ix);
          const inner = on && current && path_within(tab.path, current) ? current : null;
          // 正在做写操作的是它或它的子仓库
          const working = opBusy && (repoPath.value === tab.path || subsOf(tab.path).includes(repoPath.value));
          const subs = on && !tab.root && !inner ? (subrepos.value[tab.path]?.repos ?? []) : on && inner ? (subrepos.value[tab.path]?.repos ?? []) : [];
          const line = aim && aim.moves && aim.path === tab.path && drag && drag !== tab.path ? (aim.after ? "after" : "before") : "";
          return (
            <div
              key={tab.path}
              class={`rtb-tab ${on ? "on" : ""} ${folded ? "folded" : ""} ${line} ${subs.length > 0 ? "has-subs" : ""}`}
              title={tipOf(tab)}
              draggable
              onClick={() => open(page, tab.path)}
              onContextMenu={(event) => menu(event, tabMenu(page, row, tab, inner))}
              onDragStart={(event) => {
                event.dataTransfer?.setData("text/plain", tab.path);
                event.dataTransfer?.setDragImage(BLANK, 0, 0);
                setGhostAt({ x: event.clientX, y: event.clientY });
                setDrag(tab.path);
              }}
              onDragEnd={() => {
                setDrag(null);
                setAim(null);
                setGhostAt(null);
              }}
              onDragOver={(event) => {
                if (!drag) return;
                event.preventDefault();
                const box = event.currentTarget.getBoundingClientRect();
                const after = event.clientX > box.left + box.width / 2;
                if (aim?.path !== tab.path || aim.after !== after) setAim({ path: tab.path, after, ...plan(tab.path, after) });
              }}
              onDragLeave={(event) => {
                if (aim?.path === tab.path && !event.currentTarget.contains(event.relatedTarget as Node | null)) setAim(null);
              }}
              onDrop={(event) => {
                event.preventDefault();
                drop(tab.path, aim?.path === tab.path ? aim.after : false);
                setDrag(null);
                setAim(null);
              }}
            >
              {tab.pinned && <Icon name="pin" class="pinned" />}
              <TabMark tab={tab} />
              <span class="lb">
                {tab.root && <span class="rt">{tab.root} ›</span>}
                <span class="nm">{tab.name}</span>
                {inner && <span class="rt">› {inner.split(/[\\/]/).pop()}</span>}
              </span>
              {working ? <i class="spin" /> : <TabNote path={inner ?? tab.path} />}
              {subs.length > 0 && (
                <button
                  class="subs"
                  title={tf("子仓库（{n}）", { n: subs.length })}
                  onMouseDown={(event) => event.stopPropagation()}
                  onClick={(event) => {
                    event.stopPropagation();
                    const order = orderOf(row.pick);
                    const entries = subs.map((rel) => ({ rel, path: subPath(tab.path, rel), name: rel.split("/").pop() ?? rel }));
                    // 同电脑版：最窄 260、最高 520，子仓库一行一个（目录树图标，路径和名字不同时淡淡写上路径）
                    menu(
                      event.currentTarget as HTMLElement,
                      [
                        { text: tab.name, on: !inner, run: () => open(page, tab.path) },
                        { sep: true },
                        ...entries.map((one) => ({
                          text: one.name,
                          icon: "folderTree",
                          trail: one.rel !== one.name ? one.rel : undefined,
                          on: inner === one.path,
                          run: () => open(page, one.path),
                        })),
                        { sep: true },
                        {
                          text: t("固定到标签栏"),
                          children: entries.map((one) => ({
                            text: one.name,
                            icon: "folderTree",
                            trail: one.rel !== one.name ? one.rel : undefined,
                            on: order.pinned.includes(one.path),
                            run: () => togglePin(row.pick, one.path),
                          })),
                        },
                      ],
                      { min: 260, max: 520 },
                    );
                  }}
                >
                  <Icon name="down" />
                </button>
              )}
            </div>
          );
        })}
      </div>
      {hidden.length > 0 && (
        <button class="rtb-more" title={t("更多仓库")} onClick={moreMenu}>
          +{hidden.length}
          <Icon name="down" />
        </button>
      )}
      <span data-fix>
        <button class="ib" title={t("添加仓库")} disabled={!live} onClick={addMenu}>
          <Icon name="plus" />
        </button>
      </span>
      <AddRepoDialogs />
      {drag && ghostAt && <DragGhost tab={row.tabs.find((one) => one.path === drag)} at={ghostAt} pin={aim?.moves ? aim.pin : null} />}
    </div>
  );
}

/** 拖着的标签；放下后固定与否会变时写在上面。 */
function DragGhost(props: { tab?: Tab; at: { x: number; y: number }; pin: boolean | null }) {
  const tab = props.tab;
  if (!tab) return null;
  return (
    <div class="rtb-ghost" style={{ left: `${props.at.x - 12}px`, top: `${props.at.y + 20}px` }}>
      <TabMark tab={tab} />
      <span class="nm">{tab.root ? `${tab.root} › ${tab.name}` : tab.name}</span>
      {tab.pinned && <Icon name="pin" class="pinned" />}
      {props.pin !== null && (
        <span class="rtb-gpin">
          <Icon name="pin" />
          {props.pin ? t("放下后固定") : t("放下后取消固定")}
        </span>
      )}
    </div>
  );
}

/**
 * Git、文件页没有仓库可看（同电脑版 `render_no_repo`）：主机没连上的说没连上、给「连接」；连着的分清是这个
 * 工作区没有仓库（给「添加仓库…」「管理仓库…」）还是整台主机都没有（给三种添加的办法）；指着的仓库不在了
 * 写出路径。
 */
export function NoRepo(props: { asked?: string }) {
  const state = link.value;
  // 刚打开页面正在连：先空着，免得一闪「未连接」
  if (state.phase === "connecting") return <div class="empty" />;
  if (state.phase !== "live") {
    const me = account.value;
    const name = via ? viaName() : me.phase === "in" ? me.me.host : "";
    return (
      <div class="empty">
        <div class="norepo">
          <Icon name="plug" />
          <span>{t("主机未连接")}</span>
          {failure.value && (
            <div class="nr-bad">
              {t("连接失败")}
              <small>{failure.value}</small>
            </div>
          )}
          <button class="btn pri" onClick={() => reconnect()}>
            <Icon name="plug" />
            {tf("连接 {name}", { name })}
          </button>
        </div>
      </div>
    );
  }
  if (props.asked) return <div class="empty">{tf("仓库不存在：{path}", { path: props.asked })}</div>;
  if (repos.value.length === 0) {
    return (
      <div class="first">
        <div>
          <h2>{t("此主机暂无仓库")}</h2>
          <NextSteps adds={(what) => askAdd(what, "")} onRepos={(roots) => void addRepos(roots, "")} />
        </div>
      </div>
    );
  }
  return (
    <div class="empty">
      <div class="norepo">
        <Icon name="folderGit" />
        <span>{t("此工作区暂无仓库")}</span>
        <div class="nr-acts">
          <button class="btn pri" onClick={() => askAdd("open", "")}>
            {t("添加仓库…")}
          </button>
          <button class="btn" onClick={() => go("/manage/repos")}>
            {t("管理仓库…")}
          </button>
        </div>
      </div>
    </div>
  );
}
