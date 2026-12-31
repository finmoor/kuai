// 登录以后的外壳：标题栏、左栏、主区，照桌面端的布局。
import { useEffect, useLayoutEffect, useState } from "preact/hooks";
import type { Me } from "./api";
import { ArchivePage } from "./Archive";
import { CommandPaletteRoot, paletteOpen, usePaletteKey } from "./CommandPalette";
import { ChatPane, SleptTalk } from "./Chat";
import type { Conn } from "./conn";
import { FilesPage, FilesSide } from "./FilesPage";
import { gitBare, GitPage, GitSide } from "./GitPage";
import { SessionHead } from "./Head";
import { HostClock } from "./HostClock";
import { farHeavy, HostGauge, HostLoadButton, HostSay } from "./HostInfo";
import { Icon, Logo } from "./icons";
import { t, tf } from "./i18n";
import { leaving } from "./leave";
import { NewPage } from "./New";
import { announce, badge, type WaitingRow } from "./notify";
import { useRaising } from "./raise";
import { RepoTabs } from "./RepoTabs";
import { dirOf, openDir } from "./openPath";
import { firstOf, goneTo, openRepo, pickSession, rememberSession, renaming } from "./sessionMenu";
import { inSplit, SessionSplit, splitKey, syncSplit } from "./sessionSplit";
import { SessionDetails } from "./SessionDetails";
import { SideDialogs } from "./SideDialogs";
import { AwayBar, SessionList, sideOrder } from "./SideList";
import { ForgeDialogs } from "./ManageForges";
import { PluginDialogs } from "./PluginDialogs";
import { hasSide, pageTab, PluginPage, PluginSide, PluginTabs } from "./PluginPage";
import { PluginAsks } from "./PluginAsks";
import type { Where } from "./PluginForm";
import { PluginWorks } from "./pluginWork";
import { gitUrl, nameOf, pathOf } from "./gitState";
import { activeOf, filesUrl } from "./filesState";
import { SettingsPage, SettingsSide } from "./Settings";
import { ManagePage, ManageSide, manageListing } from "./Manage";
import { MemoryDialogs } from "./ManageMemory";
import { tint } from "./marks";
import { Quota } from "./Quota";
import { SourceSettings } from "./RemoteSource";
import { loadRollHome, RollNotes, rollHome, rollMenu } from "./roll";
import { groupsHere, groupsHome, loadGroupsHome, type ServerGroup, type ServerItem } from "./ServerList";
import { SshPage, SshSide, sshLayered } from "./SshPage";
import {
  archives,
  arrived,
  can,
  connection,
  core,
  counts,
  failure,
  generation,
  go,
  groupOf,
  groups,
  handshake,
  hostName,
  link,
  narrow,
  openOn,
  parse,
  reconnect,
  sideHidden,
  toggleSide,
  closeAdmin,
  route,
  rowOf,
  see,
  sessionInfo,
  present,
  switchHost,
  tick,
  herePath,
  trail,
  travel,
  tasks,
  updated,
  hostLink,
  via,
  viaName,
  type Route,
  type SessionRow,
  type Tool,
} from "./state";
import { lastSearch, OutsidePage, SearchPage } from "./TalkSearch";
import { TasksPage } from "./Tasks";
import { focusTerm, TermView } from "./Term";
import { startDefault } from "./termMenu";
import { useKey, withKey } from "./keys";
import { worktree_same_path as same_dir } from "./core/fr_web";
import { showsTalk, useShown, useVeil } from "./termPrefs";
import { ExportChat } from "./sessionExport";
import { closeMenu, ContextMenu, fail, inlineSubmenus, menu, Modal, Notice, reason, Sash, useSize, type MenuEntry } from "./ui";
import { Tips } from "./tips";
import { WorktreeAsk } from "./worktreeAsk";

export function Shell(props: { me: Me }) {
  const at = route.value;
  // 登录的是 `props.me.host`；看的可以是它名单里的另一台
  const login = props.me.host;
  props = via ? { me: { ...props.me, host: viaName() } } : props;
  // 标签页标题：在看什么 · 主机；有要处理的在前面带数字
  useEffect(() => {
    const needs = counts.value.needs;
    // Git 页的标题由它自己写（仓库名），远程页同
    if (((at.page === "git" || at.page === "files") && at.repo) || at.page === "ssh") return;
    const what = at.page === "session" ? (rowOf(at.id)?.title ?? "") : pageName(at);
    const name = [what, props.me.host].filter(Boolean).join(" · ");
    document.title = needs > 0 ? `(${needs}) ${name}` : name;
    badge(needs);
  });
  // 要处理的：发通知（设置里开了的话）
  const beat = tick.value;
  useEffect(() => {
    const host = core();
    if (!host) return;
    const rows = JSON.parse(host.waiting("", props.me.host)) as WaitingRow[];
    announce(rows, at.page === "session" ? at.id : null, (row) => {
      if (row.task) go(`/tasks/${encodeURIComponent(row.task)}/${encodeURIComponent(row.run)}`);
      else go(`/s/${encodeURIComponent(row.session)}`);
    });
  }, [beat]);
  // Ctrl+P 命令面板（同电脑版）
  usePaletteKey();
  // 看的不是并排里的会话了：不并排
  useEffect(() => syncSplit(at.page, at.page === "session" ? at.id : null), [at.page, at.page === "session" ? at.id : ""]);
  // 会话页的键（同电脑版 keys.rs），抢在终端前面：并排时 Ctrl+Alt+方向键换格子；输入时 Ctrl+Shift+↑↓ 沿左栏
  // 换会话接着输入；F6 在左栏和终端之间切换
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      const now = route.value;
      if (now.page !== "session") return;
      if (splitKey(event)) return;
      const inTerm = !!document.activeElement?.closest(".termwrap, .cdock textarea");
      if (event.ctrlKey && event.shiftKey && !event.altKey && !event.metaKey && (event.key === "ArrowUp" || event.key === "ArrowDown") && inTerm) {
        const ids = sideOrder();
        const at = ids.indexOf(now.id);
        const next = ids[event.key === "ArrowDown" ? at + 1 : at - 1];
        event.preventDefault();
        event.stopPropagation();
        if (next) go(`/s/${encodeURIComponent(next)}`);
        return;
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, []);
  useShellKeys();
  // 正在看的会话有了新动静：算看过
  useEffect(() => {
    if (at.page === "session" && present()) see(at.id);
  }, [beat, at.page === "session" ? at.id : ""]);
  // 0 是没调过：264，窗口窄时 244
  const [sideW, setSideW, resetSideW] = useSize("kuai.side.w", 0);
  // 左栏宽 160～480，右边至少留 560（同电脑版 `sidebar_open`）；窗口变了跟着收
  const [viewW, setViewW] = useState(window.innerWidth);
  useEffect(() => {
    const resize = () => setViewW(window.innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const sideMin = 200;
  const sideMax = Math.max(sideMin, Math.min(480, viewW - 560));
  const sideShown = Math.max(sideMin, Math.min(sideMax, sideW || (viewW <= 1180 ? 244 : 264)));
  const bare = gitBare(at) || (at.page === "plugin" && !hasSide(at)) || (at.page === "manage" && at.section === "add");
  // 标题栏、仓库标签那一行的头一格和左栏对齐：左栏收着时各照各的宽
  const aligned = !narrow.value && !sideHidden.value && !bare;
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.style.setProperty("--side-w", `${sideShown}px`);
    root.classList.toggle("noside", !aligned);
  }, [sideShown, aligned]);
  return (
    <>
      <TitleBar me={props.me} login={login} />
      <RollNotes />
      {(at.page === "git" || at.page === "files") && <RepoTabs at={at} />}
      {/* 窄屏上一次只显示一栏：在首页是列表，别的页是主区 */}
      <div class={`body ${listing(at) && !bare ? "at-list" : "at-main"} ${sideHidden.value || bare ? "noside" : ""}`}>
        {at.page === "git" ? (
          <GitSide at={at} />
        ) : at.page === "files" ? (
          <FilesSide at={at} />
        ) : at.page === "ssh" ? (
          <SshSide at={at} />
        ) : at.page === "manage" ? (
          <ManageSide at={at} />
        ) : at.page === "settings" ? (
          <SettingsSide me={props.me} />
        ) : at.page === "plugin" ? (
          <PluginSide at={at} />
        ) : (
          <Side at={at} />
        )}
        {/* 侧栏和主区之间的分隔条：拖着调宽，双击恢复默认；Git、文件页往左拖到头收起，别的页停在最窄（同电脑版） */}
        {/* 远程页叠着分组栏时不拖（同电脑版） */}
        {!narrow.value && !sideHidden.value && !bare && !(at.page === "ssh" && sshLayered(at)) && (
          <Sash
            axis="x"
            value={sideShown}
            min={sideMin}
            max={sideMax}
            collapseAt={100}
            onChange={setSideW}
            onReset={resetSideW}
            onBelowMin={at.page === "git" || at.page === "files" ? toggleSide : undefined}
          />
        )}
        <div class="col2">
          <Banner at={at} />
          <Main at={at} me={props.me} />
        </div>
      </div>
      <CommandPaletteRoot />
      <PluginDialogs />
      <ForgeDialogs />
      <SideDialogs />
      <MemoryDialogs />
      <Modal />
      <PluginAsks />
      <PluginWorks />
      <ExportChat />
      <WorktreeAsk />
      <ContextMenu />
      <Notice />
      <Tips />
    </>
  );
}

/** 「当前仓库的会话」从哪一页来的：再按一次回去 */
let termFrom: string | null = null;

/** 看着的是哪个仓库（目录）：Git、文件页的仓库，会话所在的仓库或目录；别的是 null。 */
function repoHere(at: Route): string | null {
  if ((at.page === "git" || at.page === "files") && at.repo) return pathOf(at.repo);
  if (at.page === "session") return groups.value.find((one) => one.kind !== "scratch" && one.sessions.some((row) => row.id === at.id))?.key ?? null;
  return null;
}

/** 外壳上的快捷键（同电脑版 workspace 的动作；键见快捷键设置）。 */
function useShellKeys(): void {
  const page = () => route.value.page;
  useKey("sidebar", () => toggleSide());
  useKey("settings", () => (page() === "settings" ? closeAdmin() : go("/settings")));
  useKey("back", () => void travel(true));
  useKey("forward", () => void travel(false));
  useKey("tab.close", () => (page() === "settings" || page() === "manage" ? closeAdmin() : false));
  useKey("page.hub", () => go("/"));
  useKey("page.ssh", () => go("/ssh"));
  useKey("page.files", () => goSide(true, route.value));
  useKey("new.pick", () => go("/new"));
  useKey("new.default", () => {
    const repo = repoHere(route.value);
    if (repo) startDefault(repo);
    else go("/new");
  });
  // 在会话页和之前的页面之间切换：从 Git、文件页到这个仓库的会话（没有会话停在「此仓库暂无会话」），再按回去
  useKey("page.terminal", () => {
    const at = route.value;
    if (at.page === "session" || at.page === "home") {
      if (termFrom) go(termFrom);
      else goSide(false, at);
      termFrom = null;
      return;
    }
    const repo = repoHere(at);
    if (!repo) return go("/");
    termFrom = herePath();
    const group = groups.value.find((one) => one.kind !== "scratch" && same_dir(one.key, repo));
    const first = group?.sessions[0];
    go(first ? `/s/${encodeURIComponent(first.id)}` : `/?repo=${encodeURIComponent(repo)}`);
  });
  // F6、Shift+F6：会话页里在左栏和终端之间切换
  const focusSwap = () => {
    const at = route.value;
    if (at.page !== "session") return false;
    if (document.activeElement?.closest(".side")) {
      if (!focusTerm(at.id)) document.querySelector<HTMLElement>(".cdock textarea")?.focus();
    } else document.querySelector<HTMLElement>(".side .sr.on")?.focus();
  };
  useKey("hub.focus", focusSwap);
  useKey("hub.focus_back", focusSwap);
}

/** 窄屏上显示左栏（列表）而不是主区。 */
function listing(at: Route): boolean {
  if (at.page === "home") return true;
  if (at.page === "git") return !at.repo;
  if (at.page === "files") return !at.path;
  if (at.page === "manage") return manageListing(at);
  if (at.page === "settings") return narrow.value && !at.section;
  if (at.page === "plugin") return !at.item;
  return false;
}

function pageName(at: Route): string {
  switch (at.page) {
    case "new":
      return t("新建会话");
    case "tasks":
      return t("定时任务");
    case "archive":
      return t("已归档");
    case "search":
      return t("搜索对话");
    case "settings":
      return t("设置");
    case "git":
      return "Git";
    case "files":
      return t("文件");
    case "ssh":
      return t("远程|标签");
    case "manage":
      return t("管理此主机");
    case "plugin":
      return pageTab(at)?.name ?? at.plugin;
    default:
      return "";
  }
}

/**
 * 标题栏的「Git」「文件」（同电脑版 `show_side`）：已经在一个仓库上就只换页；从会话过来的打开看着的会话所在的
 * 仓库（不绑仓库的、开在普通目录里的没有）；别的到上次看的仓库。文件页回到这个仓库上次开着的文件。
 */
function sideUrl(files: boolean, at: Route): string {
  let repo: string | null = null;
  if ((at.page === "git" || at.page === "files") && at.repo) repo = pathOf(at.repo);
  if (at.page === "session") {
    const group = groups.value.find((one) => one.kind === "repo" && one.sessions.some((row) => row.id === at.id));
    repo = group?.key ?? null;
  }
  if (!repo) return files ? "/files" : "/git";
  return files ? filesUrl(repo, activeOf(repo)) : gitUrl(repo);
}

/** 标题栏的「Git」「文件」。看着的会话没开在登记过的仓库里：打开它的目录；临时会话的目录只有文件可看，「Git」照旧到
 *  上次看的仓库。 */
function goSide(files: boolean, at: Route): void {
  const dir = at.page === "session" ? dirOf(at.id) : null;
  const scratch = at.page === "session" && groupOf(at.id)?.kind === "scratch";
  if (dir && (files || !scratch)) void openDir(dir, files);
  else go(sideUrl(files, at));
}

/** 在浏览器的新窗口里打开一台主机（同电脑版「在新窗口打开」）。 */
function openWindow(chain: string, name: string): void {
  if (chain) sessionStorage.setItem(`kuai.host:${chain}`, name);
  const url = chain ? `/h/${encodeURIComponent(chain)}/` : "/";
  window.open(url, "_blank", `popup,width=${window.outerWidth},height=${window.outerHeight}`);
}

/** 登录的这台名单里的主机：断开时照最近一次知道的列（同电脑版：配置里的主机一直在菜单里） */
let knownGroups: ServerGroup[] = [];

/** 一台主机写的状态，和它是哪一种（主机菜单右边画什么）；`off` 是来源说它没开着。 */
function hostStatus(chain: string, disabled: boolean, off = false): { say: string; state: "ok" | "bad" | "busy" | "off" } {
  if (disabled) return { say: t("已停用"), state: "off" };
  if (off && hostLink(chain) !== "live") return { say: t("离线"), state: "off" };
  switch (hostLink(chain)) {
    case "live":
      return { say: t("已连接"), state: "ok" };
    case "connecting":
      return { say: t("正在连接…"), state: "busy" };
    case "failed":
      return { say: t("连接失败"), state: "bad" };
    case "lost":
      return { say: t("已断开"), state: "bad" };
    default:
      return { say: t("未连接"), state: "off" };
  }
}

/** 主机菜单里的一台：名字，下面一句系统或状态，右边是占用（[`HostGauge`]）。 */
function hostEntry(chain: string, name: string, way: string, on: boolean, now: { say: string; state: "ok" | "bad" | "busy" | "off" }): MenuEntry {
  return {
    text: name,
    mark: on,
    desc: <HostSay chain={chain} state={now.say} live={now.state === "ok"} way={way} />,
    tail: <HostGauge chain={chain} state={now.state} />,
  };
}

/** 主机菜单里来源的设置：名单在登录的这台上，看着别的主机时另开一条连接。 */
function HomeSource(props: { id: string; onClose: () => void }) {
  const [where, setWhere] = useState<Where | null>(null);
  useEffect(() => {
    if (!via) {
      const [conn, hello] = [connection(), handshake()];
      if (conn && hello) setWhere({ conn, machine: hello.machine });
      return;
    }
    let opened: Conn | null = null;
    let gone = false;
    openOn("").then(
      ({ conn, hello }) => {
        if (gone) return conn.close();
        opened = conn;
        setWhere({ conn, machine: hello.machine });
      },
      (err) => {
        fail(reason(err));
        props.onClose();
      },
    );
    return () => {
      gone = true;
      opened?.close();
    };
  }, []);
  return where && <SourceSettings id={props.id} where={where} onClose={props.onClose} onSaved={() => via && void loadGroupsHome()} />;
}

function TitleBar(props: { me: Me; login: string }) {
  const live = link.value.phase === "live";
  // 同电脑版：本机（登录的这台）和它名单里的主机，停用的也列；插件自动列出的按来源分开，排在后面
  if (!via && live) knownGroups = groupsHere.value;
  const hosts = via ? groupsHome.value : knownGroups;
  // 提示里写的状态：连着的不写；经登录的这台连的另一台照它的状态
  const own = via ? hostStatus(via, false) : live ? null : hostStatus("", false);
  useEffect(() => {
    if (via && live) {
      void loadGroupsHome();
      void loadRollHome();
    }
  }, [live]);
  const [source, setSource] = useState<string | null>(null);
  const at = route.value;
  const far = farHeavy.value;
  const name = tf("主机：{name}", { name: props.me.host });
  const openMenu = (event: { currentTarget: HTMLElement }) => {
    // 同电脑版：本机和本机名单里的主机（当前的打勾，右边是占用），在新窗口打开，添加主机，管理这一台。
    // 看着的是更深一层的（a>b）：也列上，免得找不到当前这台
    if (via) {
      void loadGroupsHome();
      void loadRollHome();
    }
    const listed = hosts.flatMap((group) => group.servers);
    const deep = via && !listed.some((one) => one.id === via);
    const item = (one: ServerItem): MenuEntry => ({
      ...hostEntry(one.id, one.name, one.way.id ? one.way.name : "", one.id === via, hostStatus(one.id, one.disabled, one.off)),
      dim: one.disabled || one.off,
      run: async () => {
        // 点当前这台：回会话页（同电脑版）
        if (one.id === via) return go("/");
        if (!one.disabled) return switchHost(one.id, one.name);
        if (!(await leaving(tf("切换到 {name}？", { name: one.name }), t("切换")))) return;
        // 停用的：到它的「连接」页启用
        sessionStorage.setItem(`kuai.host:${one.id}`, one.name);
        location.assign(`/h/${encodeURIComponent(one.id)}/manage/conn`);
      },
    });
    const open = (chain: string, name: string): MenuEntry => ({ text: name, run: () => openWindow(chain, name) });
    // 来源的名字右边是它的设置；一台也没列出来的，下面写为什么
    const head = (group: ServerGroup): MenuEntry => ({
      text: group.name,
      head: true,
      tail: (
        <button
          class="ib"
          title={t("来源设置")}
          onClick={() => {
            closeMenu();
            setSource(group.id);
          }}
        >
          <Icon name="gear" />
        </button>
      ),
    });
    const [all, ...sources] = hosts;
    const roll = rollHome.value;
    // 登录的这台不可连接其他主机：名单里的连不上，只列它自己和正看着的
    const own = all && roll && !roll.can ? { ...all, servers: all.servers.filter((one) => one.id === via) } : all;
    const windows: MenuEntry = {
      text: t("在新窗口打开"),
      children: [
        open("", props.login),
        ...(own?.servers ?? []).map((one) => open(one.id, one.name)),
        ...(deep ? [open(via, props.me.host)] : []),
        ...sources.flatMap((group): MenuEntry[] =>
          group.servers.length > 0
            ? [{ sep: true }, { text: group.name, head: true }, ...group.servers.map((one) => open(one.id, one.name))]
            : [],
        ),
      ],
    };
    const manage: MenuEntry[] = [
      ...rollMenu(roll, live || Boolean(via)),
      { text: t("添加主机…"), disabled: !live, run: () => go("/manage/add") },
      { text: tf("管理 {name}…", { name: props.me.host }), run: () => go("/manage") },
    ];
    // 窄屏上子菜单就地展开，很长：放最后
    menu(event.currentTarget, [
      { ...hostEntry("", props.login, "", !via, via ? { say: "", state: "ok" } : hostStatus("", false)), run: () => (via ? switchHost("", props.login) : go("/")) },
      ...(own?.servers ?? []).map(item),
      ...(deep ? [{ ...hostEntry(via, props.me.host, "", true, hostStatus(via, false)), run: () => go("/") }] : []),
      ...sources.flatMap((group): MenuEntry[] => [
        { sep: true },
        head(group),
        ...(group.note ? [{ text: group.note, note: true }] : []),
        ...group.servers.map(item),
      ]),
      { sep: true },
      ...(inlineSubmenus() ? [...manage, { sep: true } as MenuEntry, windows] : [windows, { sep: true } as MenuEntry, ...manage]),
    ], { min: 260 });
  };
  const inPage = (page: string) => (at.page === page ? "on" : "");
  const session = !["git", "files", "ssh", "manage", "settings", "plugin"].includes(at.page);
  return (
    <div class="tb">
      <span class="hz">
        <button class="ib sidet" title={sideHidden.value ? t("展开侧栏（Ctrl+Shift+B）") : t("收起侧栏（Ctrl+Shift+B）")} onClick={toggleSide}>
          <Icon name={sideHidden.value ? "panelLOpen" : "panelLClose"} />
        </button>
        <button class="hostb" title={[own && own.state !== "ok" ? tf("{name}（{state}）", { name, state: own.say }) : name, ...far].join("\n")} onClick={openMenu}>
          <b>{props.me.host}</b>
          {(far.length > 0 || (rollHome.value?.asks.length ?? 0) > 0) && <i class="dot w" />}
          <Icon name="down" />
        </button>
        <span class="hist">
          <Travel back />
          <Travel />
        </span>
      </span>
      {source && <HomeSource id={source} onClose={() => setSource(null)} />}
      {/* 会话、Git、文件，远程（它不跟着前三个的仓库、工作区走），插件的页面，开着的设置、管理此主机 */}
      <div class="ptabs">
        <button class={`ptab ${session ? "on" : ""}`} title={t("会话")} onClick={() => go("/")}>
          <Icon name="chat" />
          <span class="pl">{t("会话")}</span>
          {!session && counts.value.needs > 0 && <i class="dot w" />}
        </button>
        <button class={`ptab ${inPage("git")}`} title="Git" onClick={() => goSide(false, at)}>
          <Icon name="branch" />
          <span class="pl">Git</span>
        </button>
        <button class={`ptab ${inPage("files")}`} title={t("文件")} onClick={() => goSide(true, at)}>
          <Icon name="files" />
          <span class="pl">{t("文件")}</span>
        </button>
      </div>
      <div class="ptabs">
        <button class={`ptab ${inPage("ssh")}`} title={t("远程|标签")} onClick={() => go("/ssh")}>
          <Icon name="server" />
          <span class="pl">{t("远程|标签")}</span>
        </button>
      </div>
      <PluginTabs at={at} />
      {(at.page === "manage" || at.page === "settings") && (
        <div class="ptabs admin">
          <span class="ptab on">
            <Icon name={at.page === "settings" ? "gear" : "monitor"} />
            <span class="pl">{at.page === "settings" ? t("设置") : props.me.host}</span>
          </span>
          <button class="ib ax" title={t("关闭")} onClick={closeAdmin}>
            <Icon name="x" />
          </button>
        </div>
      )}
      <span class="sp" />
      <HostClock />
      <HostLoadButton />
      <UpdatePill />
      <button class="ib" title={withKey(t("快速打开"), "quick")} onClick={() => (paletteOpen.value = true)}>
        <Icon name="search" />
      </button>
      <button class={`ib ${inPage("settings")}`} title={t("设置（Ctrl+,）")} onClick={() => (at.page === "settings" ? closeAdmin() : go("/settings"))}>
        <Icon name="gear" />
      </button>
    </div>
  );
}

/** 后退、前进（同电脑版标题栏）：浏览器的前后一页，停上去看是哪一页。 */
function Travel(props: { back?: boolean }) {
  const { list, at } = trail.value;
  const to = list[props.back ? at - 1 : at + 1];
  const label = to ? routeLabel(parse(to)) : "";
  const tip = to
    ? withKey(props.back ? tf("返回：{to}", { to: label }) : tf("前进：{to}", { to: label }), props.back ? "back" : "forward")
    : props.back
      ? t("没有可返回的页面")
      : t("没有可前进的页面");
  return (
    <button class="ib nav" title={tip} disabled={!to} onClick={() => travel(!!props.back)}>
      <Icon name={props.back ? "arrowL" : "arrowR"} />
    </button>
  );
}

/** 一页叫什么（后退、前进的提示里）：会话是标题，Git、文件页是仓库名。 */
function routeLabel(at: Route): string {
  if (at.page === "session") return rowOf(at.id)?.title || t("会话");
  if ((at.page === "git" || at.page === "files") && at.repo) return `${at.page === "git" ? "Git" : t("文件")} · ${nameOf(pathOf(at.repo) ?? at.repo)}`;
  return pageName(at) || t("会话");
}

/** 这个窗口的主机正在连、没连上：标题栏下面一条（同电脑版 `render_conn`），每一页都有；管理主机、设置里不画。
 *  断了自己在重连的按「正在连接」写，多一个「重试」：两次之间最多等 15 秒。 */
function Banner(props: { at: Route }) {
  const state = link.value;
  const page = props.at.page;
  if (state.phase === "live" || page === "settings" || page === "manage") return null;
  // 刚打开登录的这台：还没画出什么，不说
  if (state.phase === "connecting" && !via && generation.value === 0) return null;
  const why = failure.value;
  const name = hostName();
  return (
    <div class={`conn ${why ? "bad" : ""}`} role="status">
      {why ? <Icon name="cloudOff" /> : <i class="spin" />}
      <span>{why ? tf("无法连接 {name}：{why}", { name, why }) : tf("正在连接 {name}…", { name })}</span>
      {why && (
        <button class="btn sm ghost" onClick={() => go("/manage/conn")}>
          {t("诊断…")}
        </button>
      )}
      {state.phase === "lost" && (
        <button class="btn sm" onClick={() => reconnect()}>
          {t("重试")}
        </button>
      )}
    </div>
  );
}

/** 标题栏上的更新小牌（同电脑版「重启以完成更新」）：主机上的 Kuai 升级了，刷新换成新的网页。 */
function UpdatePill() {
  if (!updated.value) return null;
  return (
    <button class="upb ok" title={tf("Kuai 已更新至 {version}", { version: updated.value })} onClick={async () => (await leaving(t("刷新页面？"), t("刷新"))) && location.reload()}>
      <Icon name="rotate" />
      <span>{t("刷新以完成更新")}</span>
    </button>
  );
}

function Side(props: { at: Route }) {
  const at = props.at;
  const archived = archives.value.reduce((sum, group) => sum + group.rows.length, 0);
  // F2：给正在看的会话改名（输入框里不算；终端里归终端里的程序）
  useKey("hub.rename", () => {
    const now = route.value;
    const el = document.activeElement as HTMLElement | null;
    if (now.page !== "session" || (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA"))) return false;
    renaming.value = now.id;
  });
  // Ctrl+Enter：焦点在左栏的会话上时打开它所在的仓库
  useKey("hub.open_repo", () => {
    const id = (document.activeElement as HTMLElement | null)?.closest<HTMLElement>(".side .sr[data-id]")?.dataset.id;
    const group = id ? groups.value.find((one) => one.kind === "repo" && one.sessions.some((row) => row.id === id)) : undefined;
    if (!group) return false;
    openRepo(group.key);
  });
  const failed = tasks.value.filter((task) => task.badge_tone === "bad").length;
  return (
    <div class="side">
      {/* 两个去处固定在顶上，下面的列表单独滚；「已归档」有归档才有，归档页开着时删光了也留着 */}
      <div class="sfix">
        <button class={`nr ${at.page === "tasks" ? "on" : ""}`} onClick={() => go("/tasks")}>
          <Icon name="clock" />
          <span class="nt">{t("定时任务")}</span>
          {failed > 0 && <span class="n bad">{tf("{n} 个失败", { n: failed })}</span>}
        </button>
        {(archived > 0 || at.page === "archive") && (
          <button class={`nr ${at.page === "archive" ? "on" : ""}`} onClick={() => go("/archive")}>
            <Icon name="archive" />
            <span class="nt">{t("已归档")}</span>
            <span class="n">{archived}</span>
          </button>
        )}
      </div>
      <AwayBar />
      <div class="sbody">
        <SessionList at={at} />
      </div>
      <div class="foot">
        <Quota />
        {can("search") ? (
          <button class={`pill ${at.page === "search" ? "on" : ""}`} onClick={() => go(lastSearch())}>
            <Icon name="search" />
            <span>{t("搜索对话")}</span>
          </button>
        ) : (
          <span class="sp" />
        )}
        <button class="ib pri" title={withKey(t("新建会话"), "new.pick")} onClick={() => go("/new")}>
          <Icon name="plus" />
        </button>
      </div>
    </div>
  );
}

export function toolIcon(tool: Tool): { name: string; class: string } {
  if (tool.kind === "program") {
    if (tool.id === "claude") return { name: "spark", class: "" };
    if (tool.id === "codex") return { name: "codex", class: "" };
    return { name: "bolt", class: "" };
  }
  if (tool.kind === "agent") return { name: "bolt", class: "" };
  return { name: "prompt", class: "" };
}

/** 程序的图标：没有标志的画终端。 */
export function ProgramIcon(props: { icon: string; color: string }) {
  return (
    <span class="agi" style={{ color: tint(props.color) }}>
      <Logo name={props.icon || "terminal"} />
    </span>
  );
}

/** 看着的会话没了：刚才看着的去旁边那一个，别的（打开的链接）写一句。 */
function Gone(props: { id: string; live: boolean }) {
  const next = props.live ? goneTo(props.id) : undefined;
  useEffect(() => {
    if (next) go(next, true);
  }, [next]);
  return <div class="empty">{props.live && !next ? t("会话已结束") : ""}</div>;
}

/** 会话页的右边：终端里的 AI 程序连着对话、选的是看对话的，对话页接着这个终端。 */
function SessionPane(props: { row: SessionRow; found?: { word: string; item: string }; onFound: () => void }) {
  const { row, found, onFound } = props;
  const info = sessionInfo(row.id);
  const asleep = !!info?.slept;
  const raising = useRaising(row.id, info && asleep);
  const chat = (row.talk || raising) && showsTalk(row);
  const veiled = useVeil(row, info?.alive === false || info?.programs?.length === 0) && !chat;
  useShown(row.id, chat || veiled, asleep);
  if (veiled) {
    return (
      <>
        <SessionHead row={row} />
        <div class="termrow">
          <div class="chatcol">
            <div class="chat" />
            <div class="slb">
              <div class="sbn">
                <i class="spin" />
                <span class="sbt">{t("正在启动…")}</span>
              </div>
            </div>
          </div>
          <SessionDetails row={row} />
        </div>
      </>
    );
  }
  if (chat) {
    return (
      <>
        <SessionHead row={row} />
        <div class="termrow">
          <div class="chatcol">
            <ChatPane
              key={row.id}
              source={{ kind: "live", id: row.id, cwd: info?.cwd ?? "", root: core()?.session_root(row.id), inside: row.runner?.name }}
              raising={!row.talk}
              found={found}
              onFound={onFound}
            />
          </div>
          <SessionDetails row={row} />
        </div>
      </>
    );
  }
  return (
    <TermView
      key={row.id}
      id={row.id}
      asleep={asleep}
      head={(buttons) => <SessionHead row={row}>{buttons}</SessionHead>}
      side={<SessionDetails row={row} />}
    >
      <SleptTalk id={row.id} chat={showsTalk(row)} found={found} onFound={onFound} />
    </TermView>
  );
}

function Main(props: { at: Route; me: Me }) {
  const at = props.at;
  switch (at.page) {
    case "session": {
      const row = rowOf(at.id);
      // 从「搜索对话」来的
      const found = at.find ? { word: at.find, item: at.item ?? "" } : undefined;
      const onFound = () => go(`/s/${encodeURIComponent(at.id)}`, true);
      if (!row) {
        // 列表还没到，或者这个会话已经结束了：刚才看着的去旁边那一个（同电脑版）
        const live = link.value.phase === "live" && arrived.value;
        return <Gone id={at.id} live={live} />;
      }
      rememberSession(row.id);
      if (inSplit(row.id)) return <SessionSplit focus={row.id} />;
      return <SessionPane row={row} found={found} onFound={onFound} />;
    }
    case "new":
      return <NewPage dir={at.dir} />;
    case "tasks":
      return <TasksPage task={at.task} run={at.run} edit={at.edit} from={at.from} repo={at.repo} copy={at.copy} found={at.find ? { word: at.find, item: at.item ?? "" } : undefined} host={props.me.host} />;
    case "archive":
      return <ArchivePage id={at.id} found={at.find ? { word: at.find, item: at.item ?? "" } : undefined} />;
    case "search":
      return at.talk ? <OutsidePage key={at.talk} talk={at.talk} find={at.find} item={at.item} /> : <SearchPage q={at.q} p={at.p} />;
    case "settings":
      return <SettingsPage me={props.me} />;
    case "git":
      return <GitPage at={at} />;
    case "files":
      return <FilesPage at={at} />;
    case "ssh":
      return <SshPage at={at} />;
    case "manage":
      return <ManagePage at={at} />;
    case "plugin":
      return <PluginPage at={at} />;
    default:
      return <Home repo={at.page === "home" ? at.repo : undefined} />;
  }
}

/**
 * 会话页没选中会话：宽屏上接着显示一个（同电脑版）；一个会话都没有才是终端图标和「新建会话」。`repo`：
 * 停在一个没有会话的仓库上（它最后一个会话刚结束），写「此仓库暂无会话」，新建时先填它；它又有了会话就
 * 显示那个。
 */
function Home(props: { repo?: string }) {
  const live = link.value.phase === "live" && arrived.value;
  const pick = live && !narrow.value ? (props.repo ? firstOf(props.repo) : pickSession()) : null;
  useEffect(() => {
    if (pick) go(`/s/${encodeURIComponent(pick)}`, true);
  }, [pick]);
  if (pick) return null;
  const repo = props.repo;
  return (
    <div class="empty home">
      {live && (
        <div class="hnew">
          <Icon name="term" />
          {repo && <span class="hnote">{t("此仓库暂无会话")}</span>}
          <button class="btn pri" onClick={() => go(repo ? `/new?${new URLSearchParams({ dir: repo })}` : "/new")}>
            <Icon name="plus" />
            {t("新建会话")}
          </button>
        </div>
      )}
    </div>
  );
}
