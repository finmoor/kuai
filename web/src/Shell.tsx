// 登录以后的外壳：标题栏、左栏、主区，照桌面端的布局。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Me } from "./api";
import { ArchivePage } from "./Archive";
import { CommandPaletteRoot, usePaletteKey } from "./CommandPalette";
import { ChatPane } from "./Chat";
import type { Conn } from "./conn";
import { FilesPage, FilesSide } from "./FilesPage";
import { gitBare, GitPage, GitSide } from "./GitPage";
import { SessionHead } from "./Head";
import { HostFoot } from "./HostInfo";
import { Icon, Logo } from "./icons";
import { t, tf } from "./i18n";
import { leaving } from "./leave";
import { NewPage } from "./New";
import { announce, badge, type WaitingRow } from "./notify";
import { RepoTabs } from "./RepoTabs";
import { dirOf, openDir } from "./openPath";
import { firstOf, goneTo, openRepo, pickSession, rememberSession, renaming } from "./sessionMenu";
import { inSplit, SessionSplit, splitKey, syncSplit } from "./sessionSplit";
import { SessionDetails } from "./SessionDetails";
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
import { PresetIcon, type IconView } from "./ManagePresets";
import { AddHostDialog } from "./ManageConn";
import { SourceSettings } from "./RemoteSource";
import { groupsHere, groupsHome, loadGroupsHome, WayIcon, type ServerGroup, type ServerItem } from "./ServerList";
import { SshPage, SshSide, sshLayered } from "./SshPage";
import {
  archives,
  arrived,
  call,
  can,
  connection,
  core,
  generation,
  counts,
  failure,
  go,
  groupOf,
  groups,
  handshake,
  held,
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
  updated,
  hostLink,
  via,
  viaName,
  type Route,
  type Tool,
} from "./state";
import { lastSearch, OutsidePage, SearchPage } from "./TalkSearch";
import { TasksPage } from "./Tasks";
import { focusTerm, TermView } from "./Term";
import { startDefault } from "./termMenu";
import { useKey, withKey } from "./keys";
import { worktree_same_path as same_dir } from "./core/fr_web";
import { showsTalk } from "./termPrefs";
import { ExportChat } from "./sessionExport";
import { besideRow, closeMenu, ContextMenu, fail, inlineSubmenus, menu, Modal, Notice, reason, Sash, useDismiss, useSize, type MenuEntry } from "./ui";
import { WorktreeAsk } from "./worktreeAsk";

export function Shell(props: { me: Me }) {
  const at = route.value;
  // 登录的是 `props.me.host`；看的可以是它名单里的另一台
  const login = props.me.host;
  props = via ? { me: { ...props.me, host: viaName() } } : props;
  // 标签页标题：在看什么 · 主机；有要处理的在前面带数字
  useEffect(() => {
    const needs = counts.value.needs;
    // Git 页的标题由它自己写（仓库名），SSH 页同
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
      const inTerm = !!document.activeElement?.closest(".termwrap, .chat textarea");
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
  const [sideW, setSideW, resetSideW] = useSize("kuai.side.w", 272);
  // SSH 页的左栏单独记宽：默认 200、最窄 150（同电脑版 `SIDE_DEFAULT`、`SIDE_MIN`）
  const [sshW, setSshW, resetSshW] = useSize("kuai.ssh.side.w", 200);
  const ssh = at.page === "ssh";
  // 左栏宽 160～480，右边至少留 560（同电脑版 `sidebar_open`）；窗口变了跟着收
  const [viewW, setViewW] = useState(window.innerWidth);
  useEffect(() => {
    const resize = () => setViewW(window.innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const sideMin = ssh ? 150 : 160;
  const sideMax = Math.max(sideMin, Math.min(480, viewW - 560));
  const sideShown = Math.max(sideMin, Math.min(sideMax, ssh ? sshW : sideW));
  const bare = gitBare(at) || (at.page === "plugin" && !hasSide(at));
  return (
    <>
      <TitleBar me={props.me} login={login} />
      {(at.page === "git" || at.page === "files") && <RepoTabs at={at} />}
      {/* 窄屏上一次只显示一栏：在首页是列表，别的页是主区 */}
      <div class={`body ${listing(at) && !bare ? "at-list" : "at-main"} ${sideHidden.value || bare ? "noside" : ""} ${sideShown < 230 ? "slim" : ""}`} style={{ "--side-w": `${sideShown}px` }}>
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
        {/* SSH 页叠着分组栏时不拖（同电脑版） */}
        {!narrow.value && !sideHidden.value && !bare && at.page !== "settings" && !(at.page === "ssh" && sshLayered(at)) && (
          <Sash
            axis="x"
            value={sideShown}
            min={sideMin}
            max={sideMax}
            collapseAt={100}
            onChange={ssh ? setSshW : setSideW}
            onReset={ssh ? resetSshW : resetSideW}
            onBelowMin={at.page === "git" || at.page === "files" ? toggleSide : undefined}
          />
        )}
        <div class="col2">
          <Banner />
          <Main at={at} me={props.me} />
        </div>
      </div>
      <CommandPaletteRoot />
      <PluginDialogs />
      <ForgeDialogs />
      <Modal />
      <PluginAsks />
      <PluginWorks />
      <ExportChat />
      <WorktreeAsk />
      <ContextMenu />
      <Notice />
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
      if (!focusTerm(at.id)) document.querySelector<HTMLElement>(".chat textarea")?.focus();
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

/** 一台主机在菜单里写的状态和圆点（同电脑版 `machine_status`）；`off` 是来源说它没开着。 */
function hostStatus(chain: string, disabled: boolean, off = false): { trail: string; dot: "ok" | "bad" | "busy" | "off" } {
  if (disabled) return { trail: t("已停用"), dot: "off" };
  if (off && hostLink(chain) !== "live") return { trail: t("离线"), dot: "off" };
  switch (hostLink(chain)) {
    case "live":
      return { trail: t("已连接"), dot: "ok" };
    case "connecting":
      return { trail: t("正在连接…"), dot: "busy" };
    case "failed":
      return { trail: t("连接失败"), dot: "bad" };
    case "lost":
      return { trail: t("已断开"), dot: "off" };
    default:
      return { trail: t("未连接"), dot: "off" };
  }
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
  // 标题上的点和提示：连着是绿的；经登录的这台连的另一台照它的状态
  const own = via ? hostStatus(via, false) : live ? null : hostStatus("", false);
  useEffect(() => {
    if (via && live) void loadGroupsHome();
  }, [live]);
  const [adding, setAdding] = useState(false);
  const [source, setSource] = useState<string | null>(null);
  const at = route.value;
  return (
    <div class="tb">
      <button class="ib sidet" title={sideHidden.value ? t("展开侧栏（Ctrl+Shift+B）") : t("收起侧栏（Ctrl+Shift+B）")} onClick={toggleSide}>
        <Icon name={sideHidden.value ? "panelLOpen" : "panelLClose"} />
      </button>
      <button
        class="host"
        title={own && own.dot !== "ok" ? tf("{name}（{state}）", { name: tf("主机：{name}", { name: props.me.host }), state: own.trail }) : tf("主机：{name}", { name: props.me.host })}
        onClick={(event) => {
          // 同电脑版：本机和本机名单里的主机（当前的打勾，写连接状态），在新窗口打开，添加主机，管理这一台。
          // 看着的是更深一层的（a>b）：也列上，免得找不到当前这台
          if (via) void loadGroupsHome();
          const listed = hosts.flatMap((group) => group.servers);
          const deep = via && !listed.some((one) => one.id === via);
          const item = (one: ServerItem): MenuEntry => ({
            text: one.name,
            lead: <WayIcon way={one.way} />,
            on: one.id === via,
            dim: one.disabled || one.off,
            ...hostStatus(one.id, one.disabled, one.off),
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
          const open = (chain: string, name: string, icon: Partial<MenuEntry>): MenuEntry => ({ text: name, ...icon, run: () => openWindow(chain, name) });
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
          const [own, ...sources] = hosts;
          const windows: MenuEntry = {
            text: t("在新窗口打开"),
            children: [
              open("", props.login, { icon: "monitor" }),
              ...(own?.servers ?? []).map((one) => open(one.id, one.name, { lead: <WayIcon way={one.way} /> })),
              ...(deep ? [open(via, props.me.host, { icon: "server" })] : []),
              ...sources.flatMap((group): MenuEntry[] =>
                group.servers.length > 0
                  ? [{ sep: true }, { text: group.name, head: true }, ...group.servers.map((one) => open(one.id, one.name, { lead: <WayIcon way={one.way} /> }))]
                  : [],
              ),
            ],
          };
          const manage: MenuEntry[] = [
            { text: t("添加主机…"), icon: "plus", disabled: !live, run: () => setAdding(true) },
            { text: tf("管理 {name}…", { name: props.me.host }), icon: "gear", run: () => go("/manage") },
          ];
          // 窄屏上子菜单就地展开，很长：放最后
          menu(event.currentTarget, [
            // 本机（登录的这台）不写状态，别的逐台写（同电脑版）
            { text: props.login, icon: "monitor", on: !via, run: () => (via ? switchHost("", props.login) : go("/")) },
            ...(own?.servers ?? []).map(item),
            ...(deep ? [{ text: props.me.host, icon: "server", on: true, ...hostStatus(via, false), run: () => go("/") }] : []),
            ...sources.flatMap((group): MenuEntry[] => [
              { sep: true },
              head(group),
              ...(group.note ? [{ text: group.note, note: true }] : []),
              ...group.servers.map(item),
            ]),
            { sep: true },
            ...(inlineSubmenus() ? [...manage, { sep: true } as MenuEntry, windows] : [windows, { sep: true } as MenuEntry, ...manage]),
          ], { min: 260 });
        }}
      >
        <i class={`dot ${own && own.dot !== "ok" ? own.dot : ""}`} />
        <span class="hn">{props.me.host}</span>
        <Icon name="down" />
      </button>
      {adding && <AddHostDialog onClose={() => setAdding(false)} />}
      {source && <HomeSource id={source} onClose={() => setSource(null)} />}
      <Travel back />
      <Travel />
      {/* 会话、Git、文件一个底槽；远程单独一个（它不跟着前三个的仓库、工作区走）；插件的页面又一个。窄屏只有当前页带文字 */}
      <div class="ptabs">
        <button class={`ptab ${["git", "files", "ssh", "manage", "settings", "plugin"].includes(at.page) ? "" : "on"}`} title={t("会话")} onClick={() => go("/")}>
          <Icon name="term" />
          <span class="pl">{t("会话")}</span>
        </button>
        <button class={`ptab ${at.page === "git" ? "on" : ""}`} title="Git" onClick={() => goSide(false, at)}>
          <Icon name="branch" />
          <span class="pl">Git</span>
        </button>
        <button class={`ptab ${at.page === "files" ? "on" : ""}`} title={t("文件")} onClick={() => goSide(true, at)}>
          <Icon name="files" />
          <span class="pl">{t("文件")}</span>
        </button>
      </div>
      <div class="ptabs">
        <button class={`ptab ${at.page === "ssh" ? "on" : ""}`} title={t("远程|标签")} onClick={() => go("/ssh")}>
          <Icon name="server" />
          <span class="pl">{t("远程|标签")}</span>
        </button>
      </div>
      <PluginTabs at={at} />
      {(at.page === "manage" || at.page === "settings") && (
        <span class="ptab on admin">
          <Icon name={at.page === "settings" ? "gear" : via ? "server" : "monitor"} />
          <span class="pl">{at.page === "settings" ? t("设置") : props.me.host}</span>
          <button class="ax" title={t("关闭")} onClick={closeAdmin}>
            <Icon name="x" />
          </button>
        </span>
      )}
      <span class="sp" />
      <UpdatePill />
      <button class="ib" title={t("设置（Ctrl+,）")} onClick={() => (at.page === "settings" ? closeAdmin() : go("/settings"))}>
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

/** 正在连别的主机、断开时主区顶上的一条。 */
function Banner() {
  const state = link.value;
  if (via && state.phase === "connecting") {
    return (
      <div class="banner info">
        <i class="spin" />
        {tf("正在连接 {name}…", { name: viaName() })}
      </div>
    );
  }
  if (state.phase === "lost" && failure.value) {
    // 另一台主机连不上：写原因
    return (
      <div class="banner">
        {held.value ? <Icon name="warn" /> : <i class="spin" />}
        <span class="why" title={failure.value}>
          {failure.value}
        </span>
        <button class="btn" onClick={() => reconnect()}>
          {t("立即重试")}
        </button>
      </div>
    );
  }
  if (state.phase === "lost") {
    return (
      <div class="banner">
        <i class="spin" />
        {tf("连接已断开 · 正在重新连接… 第 {n} 次", { n: state.attempt })}
        <button class="btn" onClick={() => reconnect()}>
          {t("立即重试")}
        </button>
      </div>
    );
  }
  return null;
}

/** 标题栏齿轮左边的小牌（同电脑版 `title_pill` 的「重启以完成更新」）：主机上的 Kuai 升级了，刷新换成新的网页。 */
function UpdatePill() {
  if (!updated.value) return null;
  return (
    <button class="upill" title={tf("Kuai 已更新至 {version}", { version: updated.value })} onClick={async () => (await leaving(t("刷新页面？"), t("刷新"))) && location.reload()}>
      <Icon name="rotate" />
      {t("刷新以完成更新")}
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
  return (
    <div class="side">
      {/* 同电脑版：顶上三条不跟着列表滚；「已归档」有归档才有，归档页开着时删光了也留着 */}
      <div class="sfix">
        <button class={`nr ${at.page === "new" ? "on" : ""}`} title={t("新建会话…（Ctrl+Shift+N）")} onClick={() => go("/new")}>
          <Icon name="squarePen" />
          {t("新建会话")}
        </button>
        {can("search") && (
          <button class={`nr ${at.page === "search" ? "on" : ""}`} onClick={() => go(lastSearch())}>
            <Icon name="search" />
            {t("搜索对话")}
          </button>
        )}
        <button class={`nr ${at.page === "tasks" ? "on" : ""}`} onClick={() => go("/tasks")}>
          <Icon name="clock" />
          {t("定时任务")}
        </button>
        {(archived > 0 || at.page === "archive") && (
          <button class={`nr ${at.page === "archive" ? "on" : ""}`} onClick={() => go("/archive")}>
            <Icon name="archive" />
            {t("已归档")}
            <span class="n">{archived}</span>
          </button>
        )}
      </div>
      <AwayBar />
      <div class="sbody slist">
        <SessionList at={at} />
      </div>
      <HostFoot />
      <Quota />
    </div>
  );
}

interface QuotaRow {
  program: string;
  name: string;
  icon: IconView;
  plan: string;
  also: string[];
  short: number | null;
  long: number | null;
  week: number;
  windows: { label: string; used: number; resets: number | null; minutes: number }[];
  extra_usage: boolean | null;
  resets_left: number | null;
  /** 收到时已经是多少秒以前读的 */
  age: number;
  error: string;
}

interface QuotaPending {
  program: string;
  name: string;
  icon: IconView;
  /** 没读到的原因 */
  error: string;
}

/** 收起时写的那一行：第几行，或者看着的会话用的、没读到的那个 */
type QuotaLine = { row: number } | { missed: QuotaPending };

/** 多久问一次额度（主机那边也存 5 分钟）；没读到的 1 分钟后再问 */
const QUOTA_POLL = 5 * 60 * 1000;
const QUOTA_RETRY = 60 * 1000;
/** 75% 起变黄，100% 红 */
const QUOTA_WARN = 75;
const QUOTA_SHUT = "kuai.quotaShut";

/** 读到的：哪一台（重连的还是那台就不变）、哪一次连上时问的、问到的行、收到的时刻、最近一次没读到的原因、正在问。 */
interface QuotaBook {
  host: ReturnType<typeof core>;
  round: number;
  rows: QuotaRow[] | null;
  /** 问到的原样（算收起时写哪一行） */
  got?: string;
  at: number;
  failed: string;
  asking: boolean;
}

const NO_QUOTA: QuotaBook = { host: null, round: -1, rows: null, at: 0, failed: "", asking: false };
export const quotaBook = signal<QuotaBook>(NO_QUOTA);
const quotaShut = signal(localStorage.getItem(QUOTA_SHUT) === "1");

/** 预设（按名字）的订阅本周已用多少（同电脑版 `weekly_used`）；没问到是 null。 */
export function weeklyUsed(preset: string): number | null {
  const row = quotaBook.value.rows?.find((one) => one.name === preset || one.also.includes(preset));
  return row?.long ?? null;
}

/** 正在问。上一次连接上问的不算：重新连接时旧连接可能很久才关上，算上它就一直不问了。 */
function quotaAsking(): boolean {
  return quotaBook.value.asking && quotaBook.value.round === generation.value;
}

function loadQuota(refresh: boolean): void {
  const host = core();
  const ask = host?.quota_ask(refresh);
  const round = generation.value;
  if (!host || !ask || quotaAsking()) return;
  quotaBook.value = { ...(quotaBook.value.host === host ? quotaBook.value : NO_QUOTA), host, round, asking: true };
  call("quota.get", JSON.parse(ask) as object).then(
    (got) => {
      if (generation.value !== round) return;
      const text = JSON.stringify(got);
      const rows = JSON.parse(host.quota_rows(text)) as QuotaRow[];
      quotaBook.value = { host, round, rows, got: text, at: Date.now(), failed: "", asking: false };
    },
    (err: unknown) => {
      if (generation.value !== round) return;
      quotaBook.value = { ...quotaBook.value, failed: err instanceof Error ? err.message : String(err), asking: false };
    },
  );
}

/** 已用多少的颜色：75% 起黄，100% 红；不到是空的（用默认的）。 */
function quotaTone(used: number): string {
  return used >= 100 ? "bad" : used >= QUOTA_WARN ? "warn" : "";
}

/** 条填到多宽（%）：用了一点的至少画 `min`%，看得出来。 */
function quotaFill(used: number, min: number): number {
  return used <= 0 ? 0 : Math.max(Math.min(used, 100), min);
}

/** 什么时候重置（同电脑版 `reset_label`）：今天的写钟点，别的天写几月几日。 */
export function resetLabel(at: number): string {
  const when = new Date(at * 1000);
  const time = `${String(when.getHours()).padStart(2, "0")}:${String(when.getMinutes()).padStart(2, "0")}`;
  if (when.toDateString() === new Date().toDateString()) return tf("{time} 重置", { time });
  return tf("{month} 月 {day} 日 {time} 重置", { month: when.getMonth() + 1, day: when.getDate(), time });
}

/** 多少秒以前 → 那时的钟点：今天的写「14:05」，更早的写「12 月 5 日 14:05」。 */
function quotaClock(age: number): string {
  const at = new Date(Date.now() - age * 1000);
  const time = `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
  if (at.toDateString() === new Date().toDateString()) return time;
  return tf("{month} 月 {day} 日 {time}", { month: at.getMonth() + 1, day: at.getDate(), time });
}

/** 「刚刚」「3 分钟前」（同 `task_text::ago`）。 */
function agoText(seconds: number): string {
  if (seconds < 60) return t("刚刚");
  if (seconds < 3600) return tf("{n} 分钟前", { n: Math.floor(seconds / 60) });
  if (seconds < 86400) return tf("{n} 小时前", { n: Math.floor(seconds / 3600) });
  return tf("{n} 天前", { n: Math.floor(seconds / 86400) });
}

function QuotaRefresh(props: { big?: boolean }) {
  const asking = quotaAsking();
  return (
    <button
      class={`ib qref ${props.big ? "big" : ""} ${asking ? "asking" : ""}`}
      title={asking ? t("正在更新…") : t("刷新")}
      onClick={(event) => {
        event.stopPropagation();
        if (!asking) loadQuota(true);
      }}
    >
      <Icon name="rotate" />
    </button>
  );
}

/** 行里的一根细条（3 高）：没有这一档的占着位置不画。 */
function ThinBar(props: { used: number | null }) {
  if (props.used === null) return <span class="qbar none" />;
  return (
    <span class="qbar">
      <i class={quotaTone(props.used)} style={{ width: `${quotaFill(props.used, 3)}%` }} />
    </span>
  );
}

/**
 * 左栏底部：这台主机上各个订阅已用多少（同电脑版 `QuotaPanel`）。没有能查额度的程序、没登录的不显示。收起时
 * 只有一行，是看着的会话用的那个订阅；看着的会话没有额度时留着上一个。
 */
function Quota() {
  const book = quotaBook.value;
  const round = generation.value;
  const shut = quotaShut.value;
  const [open, setOpen] = useState<string | null>(null);
  const [, redraw] = useState(0);
  const using = useRef<string | null>(null);
  const block = useRef<HTMLDivElement>(null);
  void tick.value;
  // 会话认出用的哪个登录、换了程序：列表推来新的
  void groups.value;
  const host = core();
  const ask = host?.quota_ask(false);
  // 该问了就去问：还没问过、换了主机、上次问过 5 分钟（没读到的 1 分钟）了；「多久以前」每 30 秒重画
  useEffect(() => {
    const poll = () => {
      const now = quotaBook.value;
      const wait = now.failed || !now.rows ? QUOTA_RETRY : QUOTA_POLL;
      if (now.round !== generation.value || Date.now() - now.at >= wait) loadQuota(false);
      redraw((n) => n + 1);
    };
    const early = window.setTimeout(poll, 1500);
    const timer = window.setInterval(poll, 30_000);
    return () => {
      window.clearTimeout(early);
      window.clearInterval(timer);
    };
  }, [round, !!ask]);
  useDismiss(open !== null, `.qpop, .qrow[data-key="${CSS.escape(open ?? "")}"]`, () => setOpen(null));
  if (!host || !ask || link.value.phase !== "live") return null;
  // 重连的还是那台：读到新的以前写着上次的
  const fresh = book.host === host;
  const rows = fresh ? book.rows : null;
  if (rows && rows.length === 0) return null;
  const failed = fresh ? book.failed : "";
  const pending = rows ? [] : (JSON.parse(host.quota_pending()) as QuotaPending[]);
  // 头一次就没读到：照预设的名字画，各行标失败
  const dead = !rows && !!failed && !quotaAsking();
  const passed = Math.max(0, Math.floor((Date.now() - book.at) / 1000));
  const keyOf = (row: { program: string; name: string }) => `${row.program}:${row.name}`;
  const at = route.value;
  using.current = (at.page === "session" ? host.quota_using(at.id) : undefined) ?? using.current;
  const all: (QuotaRow | QuotaPending)[] = rows ?? pending;
  const line = shut
    ? (JSON.parse(host.quota_current(rows ? book.got : undefined, using.current ?? undefined)) as QuotaLine)
    : null;
  const listed = !line ? all : "missed" in line ? [line.missed] : all.filter((_, index) => index === line.row);
  const opened = rows?.find((row) => keyOf(row) === open && listed.includes(row));
  const fold = () => {
    setOpen(null);
    quotaShut.value = !shut;
    localStorage.setItem(QUOTA_SHUT, shut ? "0" : "1");
  };
  return (
    <div class={`qblk ${shut ? "shut" : ""}`} ref={block}>
      {!shut && (
        <div class="qh">
          <button class="qt" onClick={fold}>
            {t("额度")}
            <Icon name="down" />
          </button>
          <span class="qsp" />
          <QuotaRefresh />
        </div>
      )}
      {listed.map((row) => {
        const full = "week" in row ? (row as QuotaRow) : null;
        const key = keyOf(row);
        // 没有数、也不是正在读的
        const blank = !full && (dead || !!row.error);
        const stale = row.error || (full || dead ? failed : "");
        return (
          <div
            key={key}
            data-key={key}
            class={`qrow ${full && open === key ? "on" : ""} ${full ? "" : "skel"}`}
            onClick={() => full && setOpen(open === key ? null : key)}
          >
            <PresetIcon icon={row.icon} class="qic" />
            <span class="qname" title={row.name}>
              {row.name}
            </span>
            {stale && (
              <span class="qfail" title={tf("更新失败：{reason}", { reason: stale })}>
                <Icon name="alert" />
              </span>
            )}
            {!blank && (
              <span class="qbars">
                {full ? <ThinBar used={full.short} /> : <span class="qbar skel" />}
                {full ? <ThinBar used={full.long} /> : <span class="qbar skel" />}
              </span>
            )}
            <span class={`qpc ${full ? quotaTone(full.week) : ""}`}>{full ? `${full.week}%` : "—"}</span>
            {shut && (
              <button
                class="ib qup"
                title={t("显示全部额度")}
                onClick={(event) => {
                  event.stopPropagation();
                  fold();
                }}
              >
                <Icon name="chevUp" />
              </button>
            )}
          </div>
        );
      })}
      {opened && block.current && <QuotaPop row={opened} failed={failed} passed={passed} block={block.current} />}
    </div>
  );
}

/** 点开一行弹出的详情：贴着左栏右边 8 像素，底边对齐那一行。 */
function QuotaPop(props: { row: QuotaRow; failed: string; passed: number; block: HTMLElement }) {
  const { row } = props;
  const el = props.block.querySelector<HTMLElement>(`.qrow[data-key="${CSS.escape(`${row.program}:${row.name}`)}"]`);
  const now = Date.now() / 1000;
  const age = row.age + props.passed;
  const stale = row.error || props.failed;
  return (
    <div class="qpop" style={besideRow(el ?? props.block)}>
      <div class="qps">
        <div class="qph">
          <PresetIcon icon={row.icon} class="qic" />
          <span class="qn">{row.name}</span>
          {row.plan && <span class="qplan">{row.plan}</span>}
        </div>
        {row.also.length > 0 && <div class="qalso">{tf("与 {names} 是同一订阅", { names: row.also.join("、") })}</div>}
        {row.windows.map((one, index) => {
          const tone = quotaTone(one.used);
          const total = one.minutes * 60;
          const pace = one.resets && total > 0 ? 1 - Math.min(Math.max(one.resets - now, 0), total) / total : null;
          return (
            <div key={index} class="qw">
              <div class="qwh">
                <span class="qn">{one.label}</span>
                <span class={`qu ${tone}`}>{tf("已用 {n}%", { n: one.used })}</span>
              </div>
              <div class="qwb">
                <i class={tone} style={{ width: `${quotaFill(one.used, 2)}%` }} />
                {pace !== null && (
                  <span class="qpace" style={{ left: `${pace * 100}%` }} title={tf("本周期已过 {n}%", { n: Math.round(pace * 100) })}>
                    <b />
                  </span>
                )}
              </div>
              {one.resets && <div class="qwr">{resetLabel(one.resets)}</div>}
            </div>
          );
        })}
        {row.extra_usage !== null && (
          <div class="qx">
            {t("额外用量")}
            <b>{row.extra_usage ? t("已开启") : t("未开启")}</b>
          </div>
        )}
        {row.resets_left !== null && (
          <div class="qx">
            {t("剩余重置次数")}
            <b>{tf("{n} 次", { n: row.resets_left })}</b>
          </div>
        )}
      </div>
      <div class="qpf">
        {stale ? (
          <div class="qft qst">
            <span class="qwarn">{tf("更新失败：{reason}", { reason: stale })}</span>
            <span>{tf("数据更新于 {time}", { time: quotaClock(age) })}</span>
          </div>
        ) : (
          <div class="qft">{tf("{when}更新", { when: agoText(age) })}</div>
        )}
        <QuotaRefresh big />
      </div>
    </div>
  );
}

export function toolIcon(tool: Tool): { name: string; class: string } {
  if (tool.kind === "program") {
    if (tool.id === "claude") return { name: "spark", class: "cl" };
    if (tool.id === "codex") return { name: "codex", class: "" };
    return { name: "bolt", class: "" };
  }
  if (tool.kind === "agent") return { name: "bolt", class: "" };
  return { name: "prompt", class: "" };
}

/** 程序的图标用它自己的颜色（同电脑版归档页）：标志用程序的颜色，没有的画终端。 */
export function ProgramIcon(props: { icon: string; color: string }) {
  const name = props.icon || "terminal";
  const { color } = props;
  const tone = !props.icon || color === "mute" ? "pmut" : color.startsWith("hue") ? `p${color}` : color === "fg" ? "pfg" : color ? "" : "pfg";
  return (
    <span class={`agi ${tone}`} style={color.startsWith("#") ? { color } : undefined}>
      <Logo name={name} />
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
      // 终端里的 AI 程序连着对话、选的是看对话：对话页接着这个终端
      if (row.talk && showsTalk(row)) {
        return (
          <>
            <SessionHead row={row} />
            <div class="termrow">
              <div class="chatcol">
                <ChatPane
                  key={row.id}
                  source={{ kind: "live", id: row.id, cwd: sessionInfo(row.id)?.cwd ?? "", root: core()?.session_root(row.id), inside: row.runner?.name }}
                  found={found}
                  onFound={onFound}
                />
              </div>
              <SessionDetails row={row} />
            </div>
          </>
        );
      }
      // 休眠不改变展示：选的是看对话就盖上程序自己存的对话；全屏的 AI 程序只剩最后一屏，也盖
      const slept = sessionInfo(row.id)?.slept;
      const agent = slept && !slept.waking ? core()?.transcript_agent(row.id, showsTalk(row)) : undefined;
      return (
        <TermView
          key={row.id}
          id={row.id}
          asleep={!!slept}
          head={(buttons) => <SessionHead row={row}>{buttons}</SessionHead>}
          side={<SessionDetails row={row} />}
        >
          {agent && (
            <div class="tcover slept">
              <ChatPane
                key={`${row.id}:${agent}`}
                source={{
                  kind: "transcript",
                  id: row.id,
                  agent,
                  cwd: sessionInfo(row.id)?.cwd ?? "",
                  root: core()?.session_root(row.id),
                }}
                found={found}
                onFound={onFound}
              />
            </div>
          )}
        </TermView>
      );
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
