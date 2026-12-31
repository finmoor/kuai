// 管理此主机（同电脑版 fr-app/src/manager.rs）：左栏各节，「仓库」一节，别的各节在 Manage*.tsx。
import { Fragment, type ComponentChildren } from "preact";
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { host_join } from "./core/fr_web";
import { DirBrowser } from "./DirBrowser";
import { NextSteps } from "./NextSteps";
import { OverviewSection } from "./HostInfo";
import { CloneDialog, NewProjectDialog } from "./RepoAdd";
import { WorktreePage } from "./ManageWorktrees";
import { PresetsSection } from "./ManagePresets";
import { ProgramsSection } from "./ManagePrograms";
import { loadMcp, McpSection, mcpSide } from "./ManageMcp";
import { loadMemory, MemorySection, memorySide } from "./ManageMemory";
import { loadSkills, SkillsSection, skillSide } from "./ManageSkills";
import { SourcesSection } from "./ManageSources";
import { PluginsSection } from "./ManagePlugins";
import { NotifySection } from "./ManageNotify";
import { board, loadForges } from "./forge";
import { ForgesSection } from "./ManageForges";
import { loadPlugins, plugins } from "./plugins";
import { DaemonSection } from "./ManageDaemon";
import { AddHostPage, ConnSection, removeHost } from "./ManageConn";
import { WebSection } from "./ManageWeb";
import { InterlinkSection } from "./ManageInterlink";
import { LeaveButton, OwnConn } from "./roll";
import { SyncSection } from "./sync";
import { listedHost, relaysHere, WayIcon } from "./ServerList";
import { termMenu } from "./termMenu";
import { Icon } from "./icons";
import { lang, sentences, t, tf } from "./i18n";
import { CreateButton, PickChip } from "./lay";
import { Aside, Btn, List, ListRow, Nothing, PrefPage, Words } from "./prefs";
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
import { forgetOpened, markOpened } from "./RepoTabs";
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
  /** 要人处理的有几个；没有不写 */
  wait?: () => number;
  /** 要人处理的，画一个点：悬停写的字；没有是空的 */
  need?: () => string;
}[] = [
  { key: "overview", icon: "activity", text: () => t("概览"), when: () => can("system") },
  { key: "repos", icon: "folderGit", text: () => t("仓库|列表"), count: () => countOf((host) => (JSON.parse(host.repos_page("")) as { total: number }).total) },
  { key: "presets", icon: "rocket", text: () => t("预设"), count: () => countOf((host) => (JSON.parse(host.presets_page()) as { rows: unknown[] }).rows.length) },
  { key: "programs", icon: "bot", text: () => t("AI 程序"), when: () => can("programs") },
  { key: "mcp", icon: "wrench", text: () => "MCP", when: () => can("mcp"), count: () => mcpSide()?.count || undefined, need: () => mcpSide()?.need ?? "" },
  { key: "skills", icon: "layers", text: () => t("技能"), when: () => can("skill_lib"), count: () => skillSide()?.count || undefined, need: () => skillSide()?.need ?? "" },
  { key: "memory", icon: "brain", text: () => t("记忆"), when: () => can("memory"), count: () => memorySide()?.count || undefined, need: () => memorySide()?.need ?? "" },
  // 等着确认的插件有几个（未确认、文件变了）
  { key: "plugins", icon: "plug", text: () => t("插件|列表"), when: () => can("plugins"), wait: () => plugins.value?.view?.waiting ?? 0 },
  { key: "sources", icon: "library", text: () => t("来源|列表"), when: () => can("sources") },
  { key: "notify", icon: "bell", text: () => t("通知"), when: () => can("notify") },
  { key: "forges", icon: "pr", text: () => t("托管平台"), when: () => can("forges"), count: () => board.value?.now?.sites.length || undefined },
  { key: "sync", icon: "refresh", text: () => t("同步"), when: () => can("sync") },
  { key: "interlink", icon: "waypoints", text: () => t("会话互联"), when: () => can("mail") },
  // 经由转接看的这台：它在上一台名单里的连接设置；登录的这台是它自己的那条
  { key: "conn", icon: "network", text: () => t("连接|标题"), when: () => Boolean(via) || can("sync") },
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
  // 左栏「MCP」「技能」「记忆」「插件」「托管平台」后面的数：连上了读一次（各页自己还会再读）
  const phase = link.value.phase;
  useEffect(() => {
    void loadMcp();
    void loadSkills();
    void loadMemory();
    void loadPlugins();
    if (can("forges")) void loadForges();
  }, [phase, generation.value]);
  // 经此主机连接的（它名单里的主机，同电脑版 relays）：点了换到那台的管理页。插件自动列出的按来源分开
  const relays = relaysHere.value;
  return (
    <div class="side mside">
      {/* 顶上是这台主机（同电脑版）：名字，下面是连接状态 */}
      <div class="mhost">
        <b>{hostName()}</b>
        <small>{linkText()}</small>
      </div>
      <div class="sbody mnav">
        {SECTIONS.filter((section) => section.when?.() ?? true).map((section) => {
          const count = section.count?.();
          const wait = section.wait?.() ?? 0;
          const need = section.need?.() ?? "";
          return (
            <button key={section.key} class={`nr ${now === section.key ? "on" : ""}`} onClick={() => go(`/manage/${section.key}`)}>
              <Icon name={section.icon} />
              <span class="nt">{section.text()}</span>
              {need && <i class="dot w" title={need} aria-label={need} role="img" />}
              {count !== undefined && <span class="n">{count}</span>}
              {wait > 0 && <span class="n wait">{tf("{n} 个未确认", { n: wait })}</span>}
            </button>
          );
        })}
        {relays.map((group) => (
          <Fragment key={group.id}>
            <div class="mnav-h">{group.id ? group.name : t("经此主机连接")}</div>
            {group.servers.map((server) => (
              <button
                key={server.id}
                class={`nr ${server.off ? "off" : ""}`}
                title={tf("{place} · 经由 {via}", { place: server.name, via: hostName() })}
                onClick={() => switchHost(`${via}>${server.id}`, server.name)}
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
      <LeaveButton />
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
    case "mcp":
      return <McpSection add={props.at.view === "add"} server={props.at.server} />;
    case "skills":
      return <SkillsSection add={props.at.view === "add"} skill={props.at.server} />;
    case "memory":
      return <MemorySection project={props.at.server} />;
    case "plugins":
      return <PluginsSection view={props.at.view === "add" ? undefined : props.at.view} plugin={props.at.plugin} source={props.at.source} />;
    case "sources":
      return <SourcesSection />;
    case "notify":
      return <NotifySection />;
    case "forges":
      return <ForgesSection />;
    case "sync":
      return <SyncSection />;
    case "interlink":
      return <InterlinkSection />;
    case "conn":
      return via ? <ConnSection /> : <OwnConn />;
    case "add":
      return <AddHostPage />;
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

/** 改主机上存的：失败说原因。 */
function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

// ---------- 仓库 ----------

interface ReposPage {
  total: number;
  filters: { key: string; name: string; count: number }[];
  rows: RepoRow[];
}

interface RepoRow {
  path: string;
  name: string;
  dir: string;
  named: boolean;
  workspaces: { id: string; name: string }[];
  terms: number;
  /** 几个会话前面的标记（见核心 `term_dot`） */
  term_dot: string;
}

interface RepoHead {
  branch?: string;
  head?: string;
  changes: number;
}

type Status = { head?: RepoHead; error?: string };

const UNBOUND = "-";
/** 窗口窄于这个宽度时不列分支（同电脑版 `COMPACT_BELOW`） */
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
      <Aside disabled={!enabled} title={t("新建文件夹并初始化为 Git 仓库")} onClick={() => setAdding("new")}>
        {t("新建项目…")}
      </Aside>
      <Aside disabled={!enabled} onClick={() => setAdding("clone")}>
        {t("克隆…")}
      </Aside>
      <CreateButton text={t("打开仓库…")} disabled={!enabled} onClick={() => setAdding("open")} />
    </>
  );
  const pageOf = (note: string, side: ComponentChildren, body: ComponentChildren) => (
    <PrefPage title={t("仓库|列表")} note={note} side={side} back="/manage" wide>
      {body}
    </PrefPage>
  );
  // 头一次没连上：不知道上面有什么，给一个「连接」（同电脑版 render_offline）
  if (!host || !page) {
    return pageOf(
      "",
      adds(false),
      <div class="moff">
        <span>{t("主机未连接")}</span>
        <Btn tone="pri" icon="plug" busy={connecting} disabled={connecting} onClick={() => reconnect(true)}>
          {t("连接")}
        </Btn>
      </div>,
    );
  }
  // 选着的工作区删了（别处删的）：当「全部」
  const current = page.filters.some((one) => one.key === filter) ? filter : "";
  const workspace = current !== "" && current !== UNBOUND ? page.filters.find((one) => one.key === current) : undefined;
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
  /** 「添加到工作区」那几项（同电脑版 ws_links::add_items）：能放进去的工作区，下面「新建工作区并添加…」。 */
  const addItems = (path: string, mine: string[]): MenuEntry[] => {
    const others = workspaces.filter((ws) => !mine.includes(ws.key));
    return [
      ...(others.length === 0
        ? [{ text: t("暂无可加入的工作区"), head: true } as MenuEntry]
        : others.map((ws) => ({
            text: ws.name,
            trail: hostName(),
            disabled: !live,
            run: () => void apply(JSON.parse(host.workspace_member(ws.key, path, true))),
          }))),
      { sep: true },
      { text: t("新建工作区并添加…"), disabled: !live, run: () => void newWorkspace(path) },
    ];
  };
  /** 点「在哪些工作区里」弹出的（同电脑版 ws_menu）：这台主机上的工作区，勾着的是放在里面的，点一下放进去、拿出来。 */
  const wsMenu = (row: RepoRow): MenuEntry[] => [
    { text: t("所属工作区"), head: true },
    ...workspaces.map((ws) => {
      const on = row.workspaces.some((mine) => mine.id === ws.key);
      return { text: ws.name, on, disabled: !live, run: () => void apply(JSON.parse(host.workspace_member(ws.key, row.path, !on))) };
    }),
    { sep: true },
    { text: t("新建工作区…"), disabled: !live, run: () => void newWorkspace(row.path) },
  ];
  /** 「⋯」、右键菜单（同电脑版 manager.rs）：打开、新建终端 ▸、工作区（打开工作区／添加到…）、工作树设置、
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
            children: sub.workspaces.map((ws) => ({ text: ws.name, trail: hostName(), run: () => openWorkspace(ws.id) })),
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
  /** 分支、改动两格写什么（同电脑版 repo_rows.rs `said`）：还没读到的空着，在读时写「…」，没连着写「未连接」。 */
  const said = (path: string): [branch: string, changes: string] => {
    const now = states.get(path);
    if (now?.error || (now && !now.head)) return ["", t("无法读取")];
    if (now?.head) {
      const { branch, head, changes } = now.head;
      return [branch ?? (head ? head.slice(0, 8) : t("暂无提交")), changes === 0 ? t("无改动") : tf("{n} 个改动", { n: changes })];
    }
    return ["", !live ? t("未连接") : reading.has(path) ? "…" : ""];
  };
  // 各格占固定的宽度，没有的也留着位置，各行才对得齐；窗口窄时不列分支，手机宽时分支、改动写在路径下面
  const phone = narrow.value;
  const hasTerms = page.rows.some((row) => row.terms > 0);
  const hasSubs = page.rows.some((row) => (subs.get(row.path)?.repos.length ?? 0) > 0);
  const line = (at: { path: string; name: string; small: string; row: RepoRow | null; caret?: ComponentChildren }) => {
    const { path, name, row } = at;
    const [branch, changes] = said(path);
    const items = () => rowMenu(path, name, row);
    return (
      <ListRow key={path} class={`mrow ${row ? "" : "msub"} ${hasSubs ? "folds" : ""}`} onClick={() => go(`/git/${encodeURIComponent(slugOf(path))}`)} menu={items}>
        {at.caret}
        <Words
          title={name}
          small={
            phone ? (
              <>
                {at.small}
                <br />
                {[branch, changes].filter(Boolean).join(" · ")}
              </>
            ) : (
              at.small
            )
          }
        />
        {!phone && (
          <span class="mc-ws" onClick={(event) => event.stopPropagation()}>
            {row && (
              <button
                title={
                  row.workspaces.length === 0
                    ? t("添加到工作区")
                    : row.workspaces.map((ws) => tf("工作区「{name}」 · 存于 {machine}", { name: ws.name, machine: hostName() })).join("\n")
                }
                onClick={(event) => menu(event.currentTarget, wsMenu(row), { min: 200 })}
              >
                {row.workspaces.map((ws) => (
                  <i key={ws.id}>{ws.name}</i>
                ))}
                {row.workspaces.length === 0 && (
                  <i class="add">
                    <Icon name="plus" />
                    {t("工作区")}
                  </i>
                )}
              </button>
            )}
          </span>
        )}
        {hasTerms && (
          <span class="mc-term">
            {row && row.terms > 0 && (
              <button
                title={t("在会话页中查看")}
                onClick={(event) => {
                  event.stopPropagation();
                  revealGroup.value = path;
                  go("/");
                }}
              >
                {row.term_dot === "run" ? <i class="spin" /> : row.term_dot && <i class={`dot ${row.term_dot === "need" ? "w" : ""}`} />}
                {tf("{n} 个会话", { n: row.terms })}
              </button>
            )}
          </span>
        )}
        {!phone && wide && <span class="mc-br">{branch}</span>}
        {!phone && <span class="mc-ch">{changes}</span>}
        <span class="mc-more" onClick={(event) => event.stopPropagation()}>
          {row && (
            <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, items(), { end: true })}>
              <Icon name="more" />
            </button>
          )}
        </span>
      </ListRow>
    );
  };
  // 子仓库起的名字（标签页右键「重命名…」起的）
  const names = (JSON.parse(host.store()) as { names?: Record<string, string> }).names ?? {};
  const filtersShown = live && page.total > 0;
  const empty = page.total === 0 && !jumpOnly;
  return pageOf(
    // 没连上时不知道有几个仓库：不写个数（写 0 像是真的没有）
    live && page.total > 0 ? tf("{n} 个仓库", { n: page.total }) : "",
    !(empty && live) && adds(live),
    <>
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
              <PickChip key={one.key} text={one.name} count={one.count} on={current === one.key} onClick={() => setFilter(one.key)} />
            ))}
            <button class="ib" title={t("新建工作区")} onClick={() => void newWorkspace()}>
              <Icon name="plus" />
            </button>
          </div>
          {workspace && (
            <div class="mwsbar">
              <b>{workspace.name}</b>
              <Btn onClick={() => void renameWorkspace(workspace.key, workspace.name)}>{t("重命名…")}</Btn>
              <Btn onClick={() => void removeWorkspace(workspace.key, workspace.name)}>{t("删除工作区…")}</Btn>
            </div>
          )}
        </div>
      )}
      {!(empty && live) && (
        <List>
          {page.rows.length === 0 && <Nothing>{page.total === 0 ? t("仅用作跳板机，暂无仓库。") : t("没有匹配的仓库")}</Nothing>}
          {page.rows.map((row) => {
            const found = subs.get(row.path);
            const n = found?.repos.length ?? 0;
            const open = n > 0 && expanded.includes(row.path);
            const caret = hasSubs && (
              <button
                class="mexp"
                disabled={n === 0}
                title={n === 0 ? undefined : found!.truncated ? tf("至少 {n} 个子仓库", { n }) : tf("{n} 个子仓库", { n })}
                aria-expanded={n === 0 ? undefined : open}
                onClick={(event) => {
                  event.stopPropagation();
                  setExpanded(open ? expanded.filter((one) => one !== row.path) : [...expanded, row.path]);
                }}
              >
                {n > 0 && <Icon name={open ? "down" : "right"} />}
              </button>
            );
            return (
              <Fragment key={row.path}>
                {line({ path: row.path, name: row.name, small: row.path, row, caret })}
                {open && found!.repos.map((sub) => line({ path: sub.path, name: names[sub.path] ?? sub.rel.split("/").pop() ?? sub.rel, small: sub.rel, row: null }))}
              </Fragment>
            );
          })}
        </List>
      )}
    </>,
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

