// 管理此主机：概览、仓库、预设、AI 程序、插件、通知、连接、常驻进程、手机、网页（同电脑版的「管理此主机」）。
import { Fragment, type ComponentChildren } from "preact";
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { host_join } from "./core/fr_web";
import { DirBrowser } from "./DirBrowser";
import { OverviewSection } from "./HostInfo";
import { CloneDialog, NewProjectDialog } from "./RepoAdd";
import { WorktreePage } from "./ManageWorktrees";
import { PresetsSection } from "./ManagePresets";
import { ProgramsSection } from "./ManagePrograms";
import { PluginsSection } from "./ManagePlugins";
import { NotifySection } from "./ManageNotify";
import { board, loadForges } from "./forge";
import { ForgesSection } from "./ManageForges";
import { loadPlugins, plugins } from "./plugins";
import { DaemonSection } from "./ManageDaemon";
import { ConnSection, removeHost } from "./ManageConn";
import { WebSection } from "./ManageWeb";
import { groupsHere, listedHost, WayIcon } from "./ServerList";
import { termMenu } from "./termMenu";
import { Back } from "./Head";
import { Icon } from "./icons";
import { lang, sentences, t, tf } from "./i18n";
import {
  call,
  can,
  core,
  failure,
  generation,
  go,
  handshake,
  hostName,
  keyed,
  link,
  narrow,
  reconnect,
  revealGroup,
  storeOf,
  switchHost,
  tick,
  via,
  type ManageSection,
  type Route,
  type Server,
} from "./state";
import { busy as gitBusy, pathOf, repoPath, slugOf } from "./gitState";
import { unsavedIn } from "./filesState";
import { forgetOpened, markOpened, openedRepos } from "./RepoTabs";
import { attempt, confirm, copyText, input, menu, type MenuEntry, say } from "./ui";
import "./manage.css";

export type ManageRoute = Extract<Route, { page: "manage" }>;

/** 左栏各节（图标、先后同电脑版 manager.rs `render_side`）。「手机」同电脑版在设置里。 */
const SECTIONS: {
  key: ManageSection;
  icon: string;
  text: () => string;
  when?: () => boolean;
  count?: () => number | undefined;
  /** 要人处理的有几个（黄底的数）；没有不画 */
  wait?: () => number;
}[] = [
  { key: "overview", icon: "activity", text: () => t("概览"), when: () => can("system") },
  { key: "repos", icon: "folderGit", text: () => t("仓库|列表"), count: () => countOf((host) => (JSON.parse(host.repos_page("")) as { total: number }).total) },
  { key: "presets", icon: "play", text: () => t("预设|列表"), count: () => countOf((host) => (JSON.parse(host.presets_page()) as { rows: unknown[] }).rows.length) },
  { key: "programs", icon: "bolt", text: () => t("AI 程序"), when: () => can("programs") },
  // 等着确认的插件有几个（未确认、文件变了）
  { key: "plugins", icon: "pkg", text: () => t("插件|列表"), when: () => can("plugins"), wait: () => plugins.value?.view?.waiting ?? 0 },
  { key: "notify", icon: "bell", text: () => t("通知"), when: () => can("notify") },
  { key: "forges", icon: "pr", text: () => t("托管平台"), when: () => can("forges"), count: () => board.value?.now?.sites.length },
  // 经由转接看的这台：它在上一台名单里的连接设置（登录的这台没有）
  { key: "conn", icon: "plug", text: () => t("连接"), when: () => Boolean(via) },
  { key: "daemon", icon: "cpu", text: () => t("常驻进程") },
  { key: "web", icon: "globe", text: () => t("网页"), when: () => can("web") },
];

/** 左栏的个数：主机连着、读得到才写。 */
function countOf(read: (host: NonNullable<ReturnType<typeof core>>) => number): number | undefined {
  const host = core();
  if (!host || link.value.phase !== "live") return undefined;
  void tick.value;
  try {
    return read(host);
  } catch {
    return undefined;
  }
}

/** 「仓库」一节进来时选中的工作区（同电脑版 `open_workspace`：「打开工作区」到这里）。 */
let pickOnOpen: string | null = null;

/** 到「仓库」一节，选中工作区 `id`。 */
export function openWorkspace(id: string): void {
  pickOnOpen = id;
  go("/manage/repos");
}

/** 没选一节时看哪一节：概览；旧版的主机上没有，是「仓库」。 */
function firstSection(): ManageSection {
  return can("system") ? "overview" : "repos";
}

/** 窄屏上没选一节时显示左栏。 */
export function manageListing(at: ManageRoute): boolean {
  return !at.section;
}

/** 这台主机的连接状态（同电脑版 `machine_status`）。 */
function linkText(): string {
  const now = link.value;
  if (now.phase === "live") return t("已连接");
  if (now.phase === "connecting") return t("正在连接…");
  return failure.value ? t("连接失败") : t("已断开");
}

export function ManageSide(props: { at: ManageRoute }) {
  // 能力在握手时才知道：跟着连接重画
  void link.value;
  void lang.value;
  void tick.value;
  const now = props.at.section ?? (narrow.value ? null : firstSection());
  // 左栏「插件」「托管平台」后面的数：连上了读一次（各页自己还会再读）
  const phase = link.value.phase;
  useEffect(() => {
    void loadPlugins();
    if (can("forges")) void loadForges();
  }, [phase, generation.value]);
  // 经此主机连接的（它名单里的主机，同电脑版 relays）：点了换到那台的管理页。插件自动列出的按来源分开
  const relays = groupsHere.value;
  return (
    <div class="side mside">
      {/* 顶上是这台主机（同电脑版）：名字，下面是连接状态 */}
      <div class="mhost">
        <span class="mhi">
          <Icon name={via ? "server" : "monitor"} />
        </span>
        <span class="mht">
          <b title={hostName()}>{hostName()}</b>
          <small>{linkText()}</small>
        </span>
      </div>
      <div class="sbody mnav">
        {SECTIONS.filter((section) => section.when?.() ?? true).map((section) => {
          const count = section.count?.();
          const wait = section.wait?.() ?? 0;
          return (
            <button key={section.key} class={`nr ${now === section.key ? "on" : ""}`} onClick={() => go(`/manage/${section.key}`)}>
              <Icon name={section.icon} />
              <span class="nt">{section.text()}</span>
              {count !== undefined && <span class="n">{count}</span>}
              {wait > 0 && <span class="n wait">{wait}</span>}
            </button>
          );
        })}
        {relays.map((group) => (
          <Fragment key={group.id}>
            {group.servers.length > 0 && <div class="mnav-h">{group.id ? group.name : t("经此主机连接")}</div>}
            {group.servers.map((server) => (
              <button
                key={server.id}
                class={`nr ${server.off ? "off" : ""}`}
                title={tf("{place} · 经由 {via}", { place: server.name, via: hostName() })}
                onClick={() => switchHost(via ? `${via}>${server.id}` : server.id, server.name)}
              >
                {server.way.id ? <WayIcon way={server.way} /> : <Icon name="corner" />}
                <span class="nt">{server.name}</span>
              </button>
            ))}
          </Fragment>
        ))}
      </div>
      {/* 经别的主机看的这台：最下面「移除主机…」（同电脑版，从上一台的名单里移除）；插件自动列出的移除不了 */}
      {via && !listedHost(via) && (
        <div class="mside-foot">
          <button class="btn sm ghost dgr" onClick={removeHost}>
            {t("移除主机…")}
          </button>
        </div>
      )}
    </div>
  );
}

export function ManagePage(props: { at: ManageRoute }) {
  void link.value;
  const section = props.at.section ?? firstSection();
  if (narrow.value && !props.at.section) return null;
  switch (section) {
    case "overview":
      return <OverviewSection />;
    case "presets":
      return <PresetsSection />;
    case "programs":
      return <ProgramsSection />;
    case "plugins":
      return <PluginsSection view={props.at.view} plugin={props.at.plugin} source={props.at.source} />;
    case "notify":
      return <NotifySection />;
    case "forges":
      return <ForgesSection />;
    case "conn":
      return <ConnSection />;
    case "daemon":
      return <DaemonSection />;
    case "web":
      return <WebSection />;
    default: {
      const repo = props.at.repo ? pathOf(props.at.repo) : null;
      return repo ? <WorktreePage key={repo} repo={repo} /> : <ReposSection />;
    }
  }
}

function Head(props: { title: string; count?: number; children?: ComponentChildren }) {
  return (
    <h2>
      {narrow.value && <Back to="/manage" />}
      {props.title}
      {/* 没连上时不知道有几个：不写（写 0 像是真的没有） */}
      {props.count !== undefined && <span class="mcnt">{props.count}</span>}
      <span class="sp" />
      {props.children}
    </h2>
  );
}

/** 改主机上存的：失败说原因。 */
function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

// ---------- 仓库 ----------

interface ReposPage {
  total: number;
  filters: { key: string; name: string; count: number; hue?: number | null }[];
  rows: RepoRow[];
}

interface RepoRow {
  path: string;
  name: string;
  dir: string;
  named: boolean;
  workspaces: { id: string; name: string; hue: number }[];
  terms: number;
  /** 终端徽标的圆点（见核心 `term_dot`） */
  term_dot: string;
}

interface RepoHead {
  branch?: string;
  head?: string;
  changes: number;
}

type Status = { head?: RepoHead; error?: string };

const UNBOUND = "-";
/** 窗口窄于这个宽度时各行用窄的排法（同电脑版 `COMPACT_BELOW`）：不写「已打开」、不画工作区标签、分支列窄 */
const COMPACT_BELOW = 1100;

/** 各台主机上选着的筛选（同电脑版：留在管理页里，去别的分栏再回来还在）。 */
const filters = new Map<string, string>();
/** 读分支、改动数的结果，按仓库路径；读着的在 `reading` 里。 */
const states = new Map<string, Status>();
const reading = new Set<string>();
const UNFOLD = "kuai.manage.unfold";

function unfolded(): string[] {
  try {
    return JSON.parse(localStorage.getItem(keyed(UNFOLD)) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function useWide(): boolean {
  const [wide, setWide] = useState(() => window.innerWidth >= COMPACT_BELOW);
  useEffect(() => {
    const on = () => setWide(window.innerWidth >= COMPACT_BELOW);
    window.addEventListener("resize", on);
    return () => window.removeEventListener("resize", on);
  }, []);
  return wide;
}

/** 新建工作区（同电脑版 `new_workspace_dialog`：420 宽，空着不能新建，说明谁能看到）。 */
async function askWorkspace(): Promise<string | null> {
  return input({
    title: t("新建工作区"),
    label: t("名称"),
    placeholder: t("例如「公司」或「个人」"),
    note: tf("连接 {name} 的设备均可查看和修改。", { name: hostName() }),
    value: "",
    action: t("新建"),
    required: true,
    width: 420,
  });
}

/** 开着的标签页里有没保存的文件、正在做的操作（移除仓库前查）。 */
function busyWith(path: string): boolean {
  return unsavedIn(path) || (gitBusy.value !== null && repoPath.value === path);
}

function ReposSection() {
  void tick.value;
  void lang.value;
  const host = core();
  const live = link.value.phase === "live";
  const connecting = link.value.phase === "connecting";
  const wide = useWide();
  const hostKey = hostName();
  const [filter, setFilterState] = useState(() => {
    const ask = pickOnOpen ?? filters.get(hostKey) ?? "";
    pickOnOpen = null;
    return ask;
  });
  const setFilter = (key: string) => {
    filters.set(hostKey, key);
    setFilterState(key);
  };
  const [adding, setAdding] = useState<"open" | "clone" | "new" | null>(null);
  const [expanded, setExpandedState] = useState<string[]>(unfolded);
  const setExpanded = (next: string[]) => {
    localStorage.setItem(keyed(UNFOLD), JSON.stringify(next));
    setExpandedState(next);
  };
  const [, redraw] = useState(0);
  const page = host ? (JSON.parse(host.repos_page(filter)) as ReposPage) : null;
  const paths = page ? page.rows.map((row) => row.path).join("\n") : "";
  const round = generation.value;
  // 分支、改动数：列表变了、重连了、回到这页读一次；读到之前留着上次的
  useEffect(() => {
    if (!live || !paths) return;
    let alive = true;
    const repos = paths.split("\n");
    repos.forEach((path) => reading.add(path));
    redraw((n) => n + 1);
    const done = () => {
      repos.forEach((path) => reading.delete(path));
      if (alive) redraw((n) => n + 1);
    };
    void call<{ items: { repo: string; head?: RepoHead; error?: string }[] }>("repo.status", { repos }).then((got) => {
      for (const item of got.items) states.set(item.repo, { head: item.head, error: item.error });
      done();
    }, done);
    return () => {
      alive = false;
    };
  }, [paths, round, live]);
  // 子仓库（工作树不算）：列表变了、重连了读一次，读不到的留着上次的；再读它们的分支、改动数
  useEffect(() => {
    if (!live || !paths) return;
    let alive = true;
    const os = handshake()?.os ?? "";
    void (async () => {
      for (const path of paths.split("\n")) {
        try {
          const got = await call<{ repos: string[]; truncated?: boolean; worktrees?: string[] }>("repo.subrepos", { repo: path });
          const own = got.repos.filter((rel) => !(got.worktrees ?? []).includes(rel));
          subs.set(path, { repos: own.map((rel) => ({ rel, path: host_join(path, rel, os) })), truncated: Boolean(got.truncated) });
        } catch {
          // 留着上次的
        }
        if (!alive) return;
      }
      redraw((n) => n + 1);
      const children = paths.split("\n").flatMap((path) => subs.get(path)?.repos.map((sub) => sub.path) ?? []);
      if (children.length === 0) return;
      children.forEach((path) => reading.add(path));
      const done = () => {
        children.forEach((path) => reading.delete(path));
        if (alive) redraw((n) => n + 1);
      };
      try {
        const got = await call<{ items: { repo: string; head?: RepoHead; error?: string }[] }>("repo.status", { repos: children });
        for (const item of got.items) states.set(item.repo, { head: item.head, error: item.error });
      } finally {
        done();
      }
    })().catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [paths, round, live]);
  const adds = (enabled: boolean) => (
    <>
      <button class="btn sm" disabled={!enabled} title={t("新建文件夹并初始化为 Git 仓库")} onClick={() => setAdding("new")}>
        <Icon name="folderPlus" />
        {t("新建项目…")}
      </button>
      <button class="btn sm" disabled={!enabled} onClick={() => setAdding("clone")}>
        <Icon name="dl" />
        {t("克隆…")}
      </button>
      <button class="btn sm pri" disabled={!enabled} onClick={() => setAdding("open")}>
        <Icon name="folderSearch" />
        {t("打开仓库…")}
      </button>
    </>
  );
  // 头一次没连上：不知道上面有什么，给一个「连接」（同电脑版 render_offline）
  if (!host || !page) {
    return (
      <div class="pg mpg">
        <Head title={t("仓库|列表")}>{adds(false)}</Head>
        <div class="mrcard">
          <div class="moff">
            <Icon name="plug" />
            <b>{t("主机未连接")}</b>
            <button class="btn sm pri" disabled={connecting} onClick={() => reconnect(true)}>
              {connecting ? <i class="rspin" /> : <Icon name="plug" />}
              {t("连接")}
            </button>
          </div>
        </div>
      </div>
    );
  }
  // 选着的工作区删了（别处删的）：当「全部」
  const current = page.filters.some((one) => one.key === filter) ? filter : "";
  const workspace = current !== "" && current !== UNBOUND ? page.filters.find((one) => one.key === current) : undefined;
  const opened = openedRepos();
  const isOpen = (path: string) => opened.includes(path);
  // 只用作跳板机（登录的这台名单里有经它连的）：一个仓库都没有时照旧一句话
  const jumpOnly = Boolean(via) && !via.includes(">") && (homeList.value ?? []).some((one) => one.jump === via);
  if (via && homeList.value === null) loadHome();
  const newWorkspace = async (repo?: string) => {
    const name = await askWorkspace();
    if (name === null) return;
    const made = JSON.parse(host.workspace_new(name, repo)) as { id: string; ops: unknown[] };
    if ((await apply(made.ops)) && !repo) setFilter(made.id);
  };
  const renameWorkspace = async (id: string, name: string) => {
    const next = await input({ title: t("重命名工作区"), placeholder: t("新名称"), value: name, action: t("重命名"), required: true, width: 420 });
    if (next !== null && next.trim() !== name) await apply(JSON.parse(host.workspace_rename(id, next)));
  };
  const removeWorkspace = async (id: string, name: string) => {
    let ops: unknown;
    try {
      ops = JSON.parse(host.workspace_remove(id));
    } catch {
      say({ text: tf("无法删除 {machine} 上的最后一个工作区。", { machine: hostName() }) });
      return;
    }
    const ok = await confirm({
      title: tf("删除工作区「{name}」？", { name }),
      body: sentences(
        tf("工作区保存在 {machine}，所有电脑将同步删除。", { machine: hostName() }),
        t("仓库仍在列表中。"),
      ),
      action: t("删除工作区"),
      danger: true,
    });
    if (ok && (await apply(ops))) setFilter("");
  };
  const rename = async (path: string, name: string) => {
    const next = await input({
      title: t("重命名仓库"),
      placeholder: t("留空使用目录名"),
      value: name,
      path,
      action: t("重命名"),
      width: 420,
    });
    if (next !== null) await apply(JSON.parse(host.repo_rename(path, next)));
  };
  const remove = async (row: RepoRow) => {
    if (busyWith(row.path)) {
      say({ text: tf("无法移除 {name}：文件未保存或操作进行中。", { name: row.name }) });
      return;
    }
    const ok = await confirm({
      title: tf("从列表中移除 {name}？", { name: row.name }),
      body: `${tf("{path}\n仓库不受影响。", { path: row.path })}\n${tf("列表保存在 {machine}，所有电脑将同步移除。", { machine: hostName() })}`,
      action: t("移除"),
    });
    if (ok && (await apply(JSON.parse(host.repo_remove(row.path))))) forgetOpened(row.path);
  };
  const workspaces = page.filters.filter((one) => one.key !== "" && one.key !== UNBOUND);
  /** 新加的仓库：登记进主机的列表，筛着某个工作区时也放进去（同电脑版）；几个一起的都记成打开了，
   *  看最后一个。 */
  const addRepos = async (roots: string[]) => {
    setAdding(null);
    const ops: unknown[] = roots.map((path) => ({ op: "add_repo", path }));
    if (workspace) for (const path of roots) ops.push(...(JSON.parse(host.workspace_member(workspace.key, path, true)) as unknown[]));
    if ((await apply(ops)) && roots.length > 0) {
      markOpened(roots);
      go(`/git/${encodeURIComponent(slugOf(roots[roots.length - 1]))}`);
    }
  };
  const mark = (hue?: number | null) => <i class={`whm ${hue != null ? `whue${hue}` : ""}`} />;
  /** 「添加到工作区」那几项（同电脑版 ws_links::add_items）：能放进去的工作区，下面「新建工作区并添加…」。 */
  const addItems = (path: string, mine: string[]): MenuEntry[] => {
    const others = workspaces.filter((ws) => !mine.includes(ws.key));
    return [
      ...(others.length === 0
        ? [{ text: t("暂无可加入的工作区"), head: true } as MenuEntry]
        : others.map((ws) => ({
            text: ws.name,
            lead: mark(ws.hue),
            trail: hostName(),
            disabled: !live,
            run: () => void apply(JSON.parse(host.workspace_member(ws.key, path, true))),
          }))),
      { sep: true },
      { text: t("新建工作区并添加…"), disabled: !live, run: () => void newWorkspace(path) },
    ];
  };
  /** 点工作区标签弹出的（同电脑版 ws_menu）：这台主机上的工作区，勾着的是放在里面的，点一下放进去、拿出来。 */
  const wsMenu = (row: RepoRow): MenuEntry[] => [
    { text: t("所属工作区"), head: true },
    ...workspaces.map((ws) => {
      const on = row.workspaces.some((mine) => mine.id === ws.key);
      return { text: ws.name, lead: mark(ws.hue), on, disabled: !live, run: () => void apply(JSON.parse(host.workspace_member(ws.key, row.path, !on))) };
    }),
    { sep: true },
    { text: t("新建工作区…"), disabled: !live, run: () => void newWorkspace(row.path) },
  ];
  /** 右键菜单（同电脑版 manager.rs）：打开、新建终端 ▸、工作区（打开工作区／添加到…）、工作树设置、
   *  重命名、复制路径，仓库再加移除。子仓库不放进工作区。 */
  const rowMenu = (path: string, name: string, sub: RepoRow | null): MenuEntry[] => {
    const items: MenuEntry[] = [
      { text: t("打开"), run: () => go(`/git/${encodeURIComponent(slugOf(path))}`) },
      { text: t("新建终端"), children: termMenu(path, name) },
    ];
    if (sub) {
      const mine = sub.workspaces.map((ws) => ws.id);
      if (mine.length === 0) items.push({ text: t("添加到工作区"), children: addItems(path, mine) });
      else {
        if (mine.length === 1) items.push({ text: t("打开工作区"), run: () => openWorkspace(mine[0]) });
        else
          items.push({
            text: t("打开工作区"),
            children: sub.workspaces.map((ws) => ({ text: ws.name, lead: mark(ws.hue), trail: hostName(), run: () => openWorkspace(ws.id) })),
          });
        items.push({ text: t("添加到其他工作区"), children: addItems(path, mine) });
      }
    }
    items.push(
      { sep: true },
      { text: t("工作树设置"), disabled: !live || !can("worktree"), run: () => go(`/manage/repos/${encodeURIComponent(slugOf(path))}`) },
      { text: t("重命名…"), disabled: !live, run: () => void rename(path, name) },
      { text: t("复制仓库路径"), run: () => void copyText(path) },
    );
    if (sub) items.push({ sep: true }, { text: t("从列表中移除…"), disabled: !live, run: () => void remove(sub) });
    return items;
  };
  const branchCell = (path: string) => {
    const now = states.get(path);
    let text: string | null;
    if (now?.error || (now && !now.head)) text = t("无法读取");
    else if (now?.head) text = now.head.branch ?? (now.head.head ? now.head.head.slice(0, 8) : t("暂无提交"));
    else if (!live) text = t("未连接");
    else if (reading.has(path)) text = "…";
    else text = null;
    const known = Boolean(now?.head) && !now?.error;
    return (
      <span class={`mbr ${known ? "" : "none"}`} title={text ?? undefined}>
        {text !== null && known && <Icon name="branch" />}
        {text !== null && <span>{text}</span>}
      </span>
    );
  };
  const changesCell = (path: string) => {
    const head = states.get(path);
    const changes = head && !head.error ? head.head?.changes : undefined;
    return (
      <span class={`mch ${changes ? "dirty" : ""}`}>{changes === undefined ? "" : changes === 0 ? t("无改动") : tf("{n} 个改动", { n: changes })}</span>
    );
  };
  const openCell = (path: string) =>
    wide && (
      <span class="mopen">
        {isOpen(path) && (
          <>
            <i />
            {t("已打开")}
          </>
        )}
      </span>
    );
  const hasTerms = page.rows.some((row) => row.terms > 0);
  // 子仓库起的名字（标签页右键「重命名…」起的）
  const names = (JSON.parse(host.store()) as { names?: Record<string, string> }).names ?? {};
  const filtersShown = live && page.total > 0;
  const empty = page.total === 0 && !jumpOnly;
  return (
    <div class="pg mpg">
      <Head title={t("仓库|列表")} count={live ? page.total : undefined}>
        {!(empty && live) && adds(live)}
      </Head>
      {adding === "open" && (
        <DirBrowser
          title={tf("打开 {name} 上的仓库", { name: hostName() })}
          onClose={() => setAdding(null)}
          onRepos={(roots) => void addRepos(roots)}
        />
      )}
      {adding === "clone" && <CloneDialog onClose={() => setAdding(null)} onDone={(root) => void addRepos([root])} />}
      {adding === "new" && <NewProjectDialog onClose={() => setAdding(null)} onDone={(root) => void addRepos([root])} />}
      {empty && live && <NextSteps adds={(what) => setAdding(what)} onRepos={(roots) => void addRepos(roots)} />}
      {filtersShown && (
        <div class="mfilt">
          <div class="mchips">
            {page.filters.map((one) => (
              <button key={one.key} class={`mchip ${current === one.key ? "on" : ""}`} onClick={() => setFilter(one.key)}>
                {one.hue != null && mark(one.hue)}
                {one.name}
                <span class="n">{one.count}</span>
              </button>
            ))}
            <button class="ib sm" title={t("新建工作区")} onClick={() => void newWorkspace()}>
              <Icon name="plus" />
            </button>
          </div>
          {workspace && (
            <div class="mwsbar">
              {mark(workspace.hue)}
              <b>{workspace.name}</b>
              <span class="sp" />
              <button class="btn xs ghost" onClick={() => void renameWorkspace(workspace.key, workspace.name)}>
                {t("重命名…")}
              </button>
              <button class="btn xs ghost dgr" onClick={() => void removeWorkspace(workspace.key, workspace.name)}>
                {t("删除工作区…")}
              </button>
            </div>
          )}
        </div>
      )}
      {!(empty && live) && (
        <div class="mrcard">
          {page.rows.length === 0 && <div class="mrnone">{page.total === 0 ? t("仅用作跳板机，暂无仓库。") : t("没有匹配的仓库")}</div>}
          {page.rows.map((row) => {
            const found = subs.get(row.path);
            const hasSubs = Boolean(found && found.repos.length > 0);
            const open = hasSubs && expanded.includes(row.path);
            const toggle = (event: Event) => {
              event.stopPropagation();
              if (!hasSubs) return;
              setExpanded(open ? expanded.filter((one) => one !== row.path) : [...expanded, row.path]);
            };
            return (
              <div key={row.path} class="mblock">
                <div
                  class="mrow"
                  onClick={() => go(`/git/${encodeURIComponent(slugOf(row.path))}`)}
                  onContextMenu={(event) => menu(event, rowMenu(row.path, row.name, row))}
                >
                  {hasSubs ? (
                    <button class="mexp" title={open ? t("收起子仓库") : t("展开子仓库")} onClick={toggle}>
                      <Icon name={open ? "down" : "right"} />
                    </button>
                  ) : (
                    <span class="mexp" />
                  )}
                  <Icon name="server" class={`mgly ${isOpen(row.path) ? "on" : ""}`} />
                  <span class="mname">
                    <b title={row.name}>{row.name}</b>
                    <small title={row.path}>{row.path}</small>
                  </span>
                  {hasSubs && !open && (
                    <span class="msubn">
                      {found!.truncated ? tf("至少 {n} 个子仓库", { n: found!.repos.length }) : tf("{n} 个子仓库", { n: found!.repos.length })}
                    </span>
                  )}
                  {wide && (
                    <span class="mws" onClick={(event) => event.stopPropagation()}>
                      {row.workspaces.map((ws) => (
                        <button
                          key={ws.id}
                          class="wtag"
                          title={tf("工作区「{name}」 · 存于 {machine}", { name: ws.name, machine: hostName() })}
                          onClick={(event) => menu(event.currentTarget, wsMenu(row), { min: 200 })}
                        >
                          {mark(ws.hue)}
                          <span>{ws.name}</span>
                        </button>
                      ))}
                      {row.workspaces.length === 0 && (
                        <button class="wtag add" title={t("添加到工作区")} onClick={(event) => menu(event.currentTarget, wsMenu(row), { min: 200 })}>
                          <Icon name="plus" />
                          {t("工作区")}
                        </button>
                      )}
                    </span>
                  )}
                  {openCell(row.path)}
                  {hasTerms && (
                    <span class="mterm">
                      {row.terms > 0 && (
                        <button
                          class="mtchip"
                          title={t("在会话页中查看")}
                          onClick={(event) => {
                            event.stopPropagation();
                            revealGroup.value = row.path;
                            go("/");
                          }}
                        >
                          <i class={`tdot ${row.term_dot}`} />
                          <Icon name="term" />
                          {row.terms}
                        </button>
                      )}
                    </span>
                  )}
                  {branchCell(row.path)}
                  {changesCell(row.path)}
                  <span class="mact" onClick={(event) => event.stopPropagation()}>
                    <button class="ib xs" title={t("工作树设置")} disabled={!live || !can("worktree")} onClick={() => go(`/manage/repos/${encodeURIComponent(slugOf(row.path))}`)}>
                      <Icon name="gitBranch" />
                    </button>
                    <button class="ib xs" title={t("改显示名称")} disabled={!live} onClick={() => void rename(row.path, row.name)}>
                      <Icon name="pen" />
                    </button>
                    <button class="ib xs" title={t("从列表中移除")} disabled={!live} onClick={() => void remove(row)}>
                      <Icon name="x" />
                    </button>
                  </span>
                </div>
                {open && (
                  <div class="msubs">
                    {found!.repos.map((sub) => {
                      const dir = sub.rel.split("/").pop() ?? sub.rel;
                      const name = names[sub.path] ?? dir;
                      return (
                        <div
                          key={sub.path}
                          class="mrow msub"
                          onClick={() => go(`/git/${encodeURIComponent(slugOf(sub.path))}`)}
                          onContextMenu={(event) => menu(event, rowMenu(sub.path, name, null))}
                        >
                          <Icon name="folderTree" class={`mgly ${isOpen(sub.path) ? "on" : ""}`} />
                          <span class="mname">
                            <b title={name}>{name}</b>
                            <small title={sub.path}>{sub.rel}</small>
                          </span>
                          {openCell(sub.path)}
                          {hasTerms && <span class="mterm" />}
                          {branchCell(sub.path)}
                          {changesCell(sub.path)}
                          <span class="mact" />
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}


/** 登录的这台的名单（看「经此主机连接」的、跳板机用）；经别的主机看时另问一次。 */
const homeList = signal<Server[] | null>(null);

function loadHome(): void {
  if (homeList.value !== null) return;
  homeList.value = [];
  storeOf("").then(
    (store) => (homeList.value = (store as { servers?: Server[] }).servers ?? []),
    () => (homeList.value = null),
  );
}

/** 各仓库下的子仓库（工作树不算），按仓库路径；读不到时留着上次的。 */
const subs = new Map<string, { repos: { rel: string; path: string }[]; truncated: boolean }>();

/** 主目录下找到的仓库（列表还空着时找一次）：找法同子仓库，`.` 开头的和 node_modules 不进去。 */
const found = new Map<string, { repos: string[] | null; truncated: boolean; failed: boolean }>();

/** 一个仓库都没有时：「下一步」三张卡片（打开仓库是主卡），下面列出主目录中找到的仓库。 */
function NextSteps(props: { adds: (what: "open" | "clone" | "new") => void; onRepos: (roots: string[]) => void }) {
  const home = handshake()?.home ?? "";
  const key = `${hostName()}\n${home}`;
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!home || found.has(key)) return;
    found.set(key, { repos: null, truncated: false, failed: false });
    void call<{ repos: string[]; truncated?: boolean }>("repo.subrepos", { repo: home }).then(
      (got) => {
        const repos = got.repos.map((rel) => host_join(home, rel, handshake()?.os ?? ""));
        found.set(key, { repos, truncated: Boolean(got.truncated), failed: false });
        redraw((n) => n + 1);
      },
      () => {
        found.set(key, { repos: [], truncated: false, failed: true });
        redraw((n) => n + 1);
      },
    );
  }, [key]);
  const here = found.get(key);
  const card = (icon: string, title: string, text: string, run: () => void, main = false) => (
    <button class={`mcard ${main ? "main" : ""}`} onClick={run}>
      <span class="mcic">
        <Icon name={icon} />
      </span>
      <b>{title}</b>
      <span>{text}</span>
    </button>
  );
  const shown = here?.repos?.slice(0, 8) ?? [];
  const more = (here?.repos?.length ?? 0) - shown.length;
  return (
    <div class="mnext">
      <div class="mnext-c">
        <h4>{t("下一步")}</h4>
        <div class="mcards">
          {card("folderGit", t("打开仓库…"), t("选择主机上的仓库。"), () => props.adds("open"), true)}
          {card("dl", t("克隆到此主机…"), t("从网址克隆仓库。"), () => props.adds("clone"))}
          {card("folderPlus", t("新建项目…"), t("新建文件夹并初始化为 Git 仓库。"), () => props.adds("new"))}
        </div>
      </div>
      {here && here.repos === null && (
        <div class="mfound">
          <div class="mfh">
            <Icon name="search" />
            <b>{t("正在查找主目录下的仓库…")}</b>
          </div>
        </div>
      )}
      {here?.repos && here.repos.length === 0 && (
        <p class="mfnone">{here.failed ? t("无法查找主目录中的仓库。请使用「打开仓库…」。") : t("主目录中未找到仓库。")}</p>
      )}
      {here?.repos && here.repos.length > 0 && (
        <div class="mfound">
          <div class="mfh">
            <Icon name="search" />
            <b>
              {here.truncated
                ? tf("主目录：{n}+ 个仓库", { n: here.repos.length })
                : tf("主目录：{n} 个仓库", { n: here.repos.length })}
            </b>
            <button class="btn sm" onClick={() => props.onRepos(here.repos ?? [])}>
              {t("全部打开")}
            </button>
          </div>
          {shown.map((path) => (
            <div key={path} class="mfr">
              <Icon name="folderGit" />
              <span class="tx">
                <span>{path.replace(/[/\\]+$/, "").split(/[/\\]/).pop()}</span>
                <small title={path}>{path}</small>
              </span>
              <button class="btn sm" onClick={() => props.onRepos([path])}>
                {t("打开")}
              </button>
            </div>
          ))}
          {more > 0 && <div class="mfmore">{tf("{n} 个仓库未列出", { n: more })}</div>}
        </div>
      )}
    </div>
  );
}
