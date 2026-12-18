// 登录以后的外壳：标题栏、左栏、主区，照桌面端的布局。
import { useEffect, useRef, useState } from "preact/hooks";
import { worktree_same_path as same_dir } from "./core/fr_web";
import type { Me } from "./api";
import { ArchivePage } from "./Archive";
import { CommandPaletteRoot, usePaletteKey } from "./CommandPalette";
import { ChatPane } from "./Chat";
import { FilesPage, FilesSide } from "./FilesPage";
import { GitPage, GitSide } from "./GitPage";
import { Avatar, groupName, SessionHead } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { NewPage } from "./New";
import { announce, badge, type WaitingRow } from "./notify";
import { RepoTabs } from "./RepoTabs";
import { nameOf, pathOf } from "./gitState";
import { SettingsPage, SettingsSide } from "./Settings";
import { ManagePage, ManageSide, manageListing } from "./Manage";
import { AddHostDialog } from "./ManageConn";
import { SshPage, SshSide } from "./SshPage";
import {
  allServers,
  archives,
  call,
  core,
  generation,
  counts,
  failure,
  go,
  groups,
  held,
  link,
  narrow,
  parse,
  reconnect,
  revealGroup,
  sideHidden,
  toggleSide,
  closeAdmin,
  route,
  rowOf,
  see,
  sessionInfo,
  switchHost,
  tasks,
  tick,
  updated,
  via,
  viaName,
  type Route,
  type SessionGroup,
  type SessionRow,
  type Tool,
} from "./state";
import { TasksPage } from "./Tasks";
import { TermView } from "./Term";
import { clock, ContextMenu, menu, Modal, Notice, Sash, useSize } from "./ui";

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
  // Ctrl+Shift+B 收起、展开左栏（同电脑版）
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.ctrlKey && event.shiftKey && !event.altKey && event.key.toLowerCase() === "b") {
        event.preventDefault();
        toggleSide();
      }
      // Ctrl+, 打开、关上设置（同电脑版）
      if (event.ctrlKey && !event.shiftKey && !event.altKey && event.key === ",") {
        event.preventDefault();
        if (route.value.page === "settings") closeAdmin();
        else go("/settings");
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  // 正在看的会话有了新动静：算看过
  useEffect(() => {
    if (at.page === "session" && !document.hidden) see(at.id);
  }, [beat, at.page === "session" ? at.id : ""]);
  const [sideW, setSideW, resetSideW] = useSize("kuai.side.w", 272);
  return (
    <>
      <TitleBar me={props.me} login={login} />
      {(at.page === "git" || at.page === "files") && <RepoTabs at={at} />}
      {/* 窄屏上一次只显示一栏：在首页是列表，别的页是主区 */}
      <div class={`body ${listing(at) ? "at-list" : "at-main"} ${sideHidden.value ? "noside" : ""}`} style={{ "--side-w": `${sideW}px` }}>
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
        ) : (
          <Side at={at} />
        )}
        {/* 侧栏和主区之间的分隔条：拖着调宽，往左拖到头收起，双击恢复默认（同电脑版） */}
        {!narrow.value && !sideHidden.value && (
          <Sash axis="x" value={sideW} min={200} max={560} onChange={setSideW} onReset={resetSideW} onBelowMin={toggleSide} />
        )}
        <div class="col2">
          <Banner />
          <Main at={at} me={props.me} />
        </div>
      </div>
      <CommandPaletteRoot />
      <Modal />
      <ContextMenu />
      <Notice />
    </>
  );
}

/** 窄屏上显示左栏（列表）而不是主区。 */
function listing(at: Route): boolean {
  if (at.page === "home") return true;
  if (at.page === "git") return !at.repo;
  if (at.page === "files") return !at.path;
  if (at.page === "manage") return manageListing(at);
  if (at.page === "settings") return narrow.value && !at.section;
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
    case "settings":
      return t("设置");
    case "git":
      return "Git";
    case "files":
      return t("文件");
    case "ssh":
      return "SSH";
    case "manage":
      return t("管理此主机");
    default:
      return "";
  }
}

/** 在浏览器的新窗口里打开一台主机（同电脑版「在新窗口打开」）。 */
function openWindow(chain: string, name: string): void {
  if (chain) sessionStorage.setItem(`kuai.host:${chain}`, name);
  const url = chain ? `/h/${encodeURIComponent(chain)}/` : "/";
  window.open(url, "_blank", `popup,width=${window.outerWidth},height=${window.outerHeight}`);
}

function TitleBar(props: { me: Me; login: string }) {
  const live = link.value.phase === "live";
  // 停用的也列（灰着）：点进它的「连接」页启用
  const others = live ? allServers.value : [];
  const [adding, setAdding] = useState(false);
  const at = route.value;
  return (
    <div class="tb">
      <button class="ib sidet" title={sideHidden.value ? t("展开侧栏（Ctrl+Shift+B）") : t("收起侧栏（Ctrl+Shift+B）")} onClick={toggleSide}>
        <Icon name={sideHidden.value ? "panelLOpen" : "panelLClose"} />
      </button>
      <button
        class="host"
        title={tf("主机：{name}", { name: props.me.host })}
        onClick={(event) => {
          // 同电脑版：各台主机（当前的打勾），在新窗口打开，添加主机，管理这一台
          const hosts = [
            { chain: "", name: props.login, icon: "monitor", on: !via, dim: false },
            ...(via ? [{ chain: via, name: props.me.host, icon: "server", on: true, dim: false }] : []),
            ...others.map((server) => ({
              chain: via ? `${via}>${server.id}` : server.id,
              name: server.name || server.destination,
              icon: "server",
              on: false,
              dim: !!server.disabled,
              id: server.id,
            })),
          ];
          menu(event.currentTarget, [
            ...hosts.map((one) => ({
              text: one.name,
              icon: one.icon,
              on: one.on,
              trail: one.dim ? t("已停用") : undefined,
              run: () => {
                if (one.on) return;
                if (!one.dim) return switchHost(one.chain, one.name);
                // 停用的：到它的「连接」页启用
                sessionStorage.setItem(`kuai.host:${one.chain}`, one.name);
                location.assign(`/h/${encodeURIComponent(one.chain)}/manage/conn`);
              },
            })),
            { sep: true },
            {
              text: t("在新窗口打开"),
              children: hosts
                .filter((one) => !one.dim)
                .map((one) => ({ text: one.name, icon: one.icon, run: () => openWindow(one.chain, one.name) })),
            },
            { sep: true },
            { text: t("添加主机…"), icon: "plus", disabled: !live, run: () => setAdding(true) },
            { text: tf("管理 {name}…", { name: props.me.host }), icon: "gear", run: () => go("/manage") },
          ]);
        }}
      >
        <i class={`dot ${live ? "" : "off"}`} />
        <span class="hn">{props.me.host}</span>
        <Icon name="down" />
      </button>
      {adding && <AddHostDialog onClose={() => setAdding(false)} />}
      <Travel back />
      <Travel />
      {/* 会话、Git、文件一个底槽；SSH 单独一个（它不跟着前三个的仓库、工作区走）。窄屏只有当前页带文字 */}
      <div class="ptabs">
        <button class={`ptab ${["git", "files", "ssh", "manage", "settings"].includes(at.page) ? "" : "on"}`} title={t("会话")} onClick={() => go("/")}>
          <Icon name="term" />
          <span class="pl">{t("会话")}</span>
        </button>
        <button class={`ptab ${at.page === "git" ? "on" : ""}`} title="Git" onClick={() => go("/git")}>
          <Icon name="branch" />
          <span class="pl">Git</span>
        </button>
        <button class={`ptab ${at.page === "files" ? "on" : ""}`} title={t("文件")} onClick={() => go("/files")}>
          <Icon name="files" />
          <span class="pl">{t("文件")}</span>
        </button>
      </div>
      <div class="ptabs">
        <button class={`ptab ${at.page === "ssh" ? "on" : ""}`} title="SSH" onClick={() => go("/ssh")}>
          <Icon name="server" />
          <span class="pl">SSH</span>
        </button>
      </div>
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
      <button class="ib" title={t("设置（Ctrl+,）")} onClick={() => (at.page === "settings" ? closeAdmin() : go("/settings"))}>
        <Icon name="gear" />
      </button>
    </div>
  );
}

/** 后退、前进（同电脑版标题栏）：浏览器的前后一页，停上去看是哪一页。 */
function Travel(props: { back?: boolean }) {
  void route.value;
  const nav = (window as unknown as { navigation?: { entries(): { url: string | null }[]; currentEntry?: { index: number } } }).navigation;
  const entries = nav?.entries() ?? [];
  const index = nav?.currentEntry?.index ?? -1;
  const to = entries[props.back ? index - 1 : index + 1]?.url;
  const label = to ? routeLabel(parse(new URL(to).pathname + new URL(to).search)) : "";
  const tip = to
    ? props.back
      ? tf("返回：{to}（Alt+←）", { to: label })
      : tf("前进：{to}（Alt+→）", { to: label })
    : props.back
      ? t("没有可返回的页面")
      : t("没有可前进的页面");
  return (
    <button class="ib nav" title={tip} disabled={!to && !!nav} onClick={() => (props.back ? history.back() : history.forward())}>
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

/** 断开、有新版本时主区顶上的一条。 */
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
  if (updated.value) {
    return (
      <div class="banner info">
        <Icon name="info" />
        {tf("Kuai 已更新至 {version}", { version: updated.value })}
        <button class="btn" onClick={() => location.reload()}>
          {t("刷新")}
        </button>
      </div>
    );
  }
  return null;
}

function Side(props: { at: Route }) {
  const at = props.at;
  return (
    <div class="side">
      <div class="sbody">
        <button class={`nr ${at.page === "new" ? "on" : ""}`} onClick={() => go("/new")}>
          <Icon name="pen" />
          {t("新建会话")}
        </button>
        <button class={`nr ${at.page === "tasks" ? "on" : ""}`} onClick={() => go("/tasks")}>
          <Icon name="clock" />
          {t("定时任务")}
          {tasks.value.some((task) => task.attention > 0) && <i class="att" />}
        </button>
        {groups.value.map((group) => (
          <Group key={`${group.kind}:${group.key}`} group={group} at={at} />
        ))}
        <div class="gap" />
        <button class={`nr ${at.page === "archive" ? "on" : ""}`} onClick={() => go("/archive")}>
          <Icon name="archive" />
          {t("已归档")}
          <span class="n">{archives.value.reduce((sum, group) => sum + group.rows.length, 0) || ""}</span>
        </button>
      </div>
      <Quota />
    </div>
  );
}

interface QuotaRow {
  name: string;
  tool: Tool;
  plan: string;
  label: string;
  used: number;
  high: boolean;
  windows: { label: string; used: number; resets: number | null }[];
  error: string;
}

/** 多久问一次额度（主机那边也存 5 分钟） */
const QUOTA_POLL = 5 * 60 * 1000;

/** 左栏底部：这台主机上各个订阅已用多少。没有能查额度的程序、没登录的不显示。 */
function Quota() {
  const [rows, setRows] = useState<QuotaRow[]>([]);
  const round = generation.value;
  useEffect(() => {
    let gone = false;
    const load = () => {
      const host = core();
      const ask = host?.quota_ask(false);
      // 预设还没推来：过一会儿再看
      if (!host || !ask) return false;
      call("quota.get", JSON.parse(ask) as object).then(
        (got) => !gone && setRows(JSON.parse(host.quota_rows(JSON.stringify(got))) as QuotaRow[]),
        () => undefined,
      );
      return true;
    };
    const early = window.setTimeout(() => load() || window.setTimeout(load, 5000), 1500);
    const timer = window.setInterval(load, QUOTA_POLL);
    return () => {
      gone = true;
      window.clearTimeout(early);
      window.clearInterval(timer);
    };
  }, [round]);
  if (rows.length === 0) return null;
  return (
    <div class="quota">
      {rows.map((row) => {
        const detail = row.windows.map((one) =>
          [one.label, `${one.used}%`, one.resets ? tf("{time} 重置", { time: clock(one.resets) }) : ""]
            .filter(Boolean)
            .join(" · "),
        );
        if (row.error) detail.push(row.error);
        return (
          <div key={row.name} class="q" title={[row.plan ? `${row.name} · ${row.plan}` : row.name, ...detail].join("\n")}>
            <b>{row.name}</b>
            <span class="bar">
              <i class={row.high ? "hi" : ""} style={{ width: `${Math.min(row.used, 100)}%` }} />
            </span>
            <span class="pc">
              {row.label} {row.used}%
            </span>
          </div>
        );
      })}
    </div>
  );
}

function Group(props: { group: SessionGroup; at: Route }) {
  const { group, at } = props;
  const name = groupName(group);
  const box = useRef<HTMLDivElement>(null);
  const shown = revealGroup.value !== null && group.kind !== "scratch" && same_dir(revealGroup.value, group.key);
  useEffect(() => {
    if (!shown) return;
    box.current?.scrollIntoView({ block: "nearest" });
    const done = setTimeout(() => (revealGroup.value = null), 1600);
    return () => clearTimeout(done);
  }, [shown]);
  return (
    <>
      <div class={`rr ${shown ? "flash" : ""}`} title={group.key} ref={box}>
        <Avatar name={name} kind={group.kind} />
        <span class="nm">{name}</span>
        {group.kind !== "scratch" && (
          <button
            class="ib add"
            title={tf("在 {repo} 中新建会话", { repo: name })}
            onClick={() => go(`/new?dir=${encodeURIComponent(group.key)}`)}
          >
            <Icon name="plus" />
          </button>
        )}
      </div>
      {group.sessions.map((row) => (
        <Row key={row.id} row={row} on={at.page === "session" && at.id === row.id} />
      ))}
    </>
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

const STATE_CLASS: Partial<Record<SessionRow["state"], string>> = {
  waiting: "wait",
  failed: "bad",
  running: "run",
  waking: "run",
  unread: "new",
};

function Row(props: { row: SessionRow; on: boolean }) {
  const { row } = props;
  const icon = toolIcon(row.tool);
  const mark = STATE_CLASS[row.state];
  return (
    <button
      class={`sr ${props.on ? "on" : ""} ${row.state === "unread" ? "unread" : ""}`}
      title={row.title}
      onClick={() => {
        see(row.id);
        go(`/s/${encodeURIComponent(row.id)}`);
      }}
    >
      <Icon name={icon.name} class={icon.class} />
      <span class="nm">{row.title}</span>
      <span class={`st ${mark ?? ""}`}>
        {mark && <i />}
        {row.status}
      </span>
    </button>
  );
}

function Main(props: { at: Route; me: Me }) {
  const at = props.at;
  switch (at.page) {
    case "session": {
      const row = rowOf(at.id);
      if (!row) {
        // 列表还没到，或者这个会话已经结束了
        return <div class="empty">{link.value.phase === "live" && core() ? t("会话已结束") : ""}</div>;
      }
      if (row.chat) {
        return (
          <>
            <SessionHead row={row} />
            <ChatPane
              key={row.id}
              source={{ kind: "live", id: row.id, cwd: sessionInfo(row.id)?.cwd ?? "", root: core()?.session_root(row.id) }}
            />
          </>
        );
      }
      // 全屏的 AI 程序休眠后只剩最后一屏：盖上它自己存的对话
      const agent = row.state === "asleep" ? core()?.transcript_agent(row.id) : undefined;
      return (
        <TermView
          key={row.id}
          id={row.id}
          asleep={row.state === "asleep"}
          head={(buttons) => <SessionHead row={row}>{buttons}</SessionHead>}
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
              />
            </div>
          )}
        </TermView>
      );
    }
    case "new":
      return <NewPage key={at.dir ?? ""} dir={at.dir} />;
    case "tasks":
      return <TasksPage task={at.task} run={at.run} edit={at.edit} host={props.me.host} />;
    case "archive":
      return <ArchivePage id={at.id} />;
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
    default:
      return (
        // 没选中会话（同电脑版）：终端图标和「新建会话」
        <div class="empty home">
          {link.value.phase === "live" && (
            <div class="hnew">
              <Icon name="term" />
              <button class="btn pri" onClick={() => go("/new")}>
                <Icon name="plus" />
                {t("新建会话")}
              </button>
            </div>
          )}
        </div>
      );
  }
}
