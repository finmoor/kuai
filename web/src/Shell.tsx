// 登录以后的外壳：标题栏、左栏、主区，照桌面端的布局。
import { useEffect, useState } from "preact/hooks";
import type { Me } from "./api";
import { ArchivePage } from "./Archive";
import { ChatPane } from "./Chat";
import { FilesPage, FilesSide } from "./FilesPage";
import { GitPage, GitSide } from "./GitPage";
import { Avatar, groupName, SessionHead } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { NewPage } from "./New";
import { announce, badge, type WaitingRow } from "./notify";
import { SettingsPage } from "./Settings";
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
  reconnect,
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
import { clock, ContextMenu, Item, Modal, Notice, Popup } from "./ui";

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
  // 正在看的会话有了新动静：算看过
  useEffect(() => {
    if (at.page === "session" && !document.hidden) see(at.id);
  }, [beat, at.page === "session" ? at.id : ""]);
  return (
    <>
      <TitleBar me={props.me} login={login} />
      {/* 窄屏上一次只显示一栏：在首页是列表，别的页是主区 */}
      <div class={`body ${listing(at) ? "at-list" : "at-main"}`}>
        {at.page === "git" ? (
          <GitSide at={at} />
        ) : at.page === "files" ? (
          <FilesSide at={at} />
        ) : at.page === "ssh" ? (
          <SshSide at={at} />
        ) : at.page === "manage" ? (
          <ManageSide at={at} />
        ) : (
          <Side at={at} />
        )}
        <div class="col2">
          <Banner />
          <Main at={at} me={props.me} />
        </div>
      </div>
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

function TitleBar(props: { me: Me; login: string }) {
  const live = link.value.phase === "live";
  // 停用的也列（灰着）：点进它的「连接」页启用
  const others = live ? allServers.value : [];
  const [adding, setAdding] = useState(false);
  return (
    <div class="tb">
      <Popup
        align="left"
        class="hosts"
        button={(open, toggle) => (
          <button class={`host ${open ? "open" : ""}`} title={props.me.user} onClick={toggle}>
            <i class={`dot ${live ? "" : "off"}`} />
            <span class="hn">{props.me.host}</span>
            <Icon name="down" />
          </button>
        )}
      >
        {(close) => (
          <>
            <Item
              icon="monitor"
              text={props.login}
              on={!via}
              onClick={() => (via ? switchHost("", "") : close())}
            />
            {via && (
              <Item
                icon="server"
                text={props.me.host}
                note={tf("经 {name}", { name: props.login })}
                on
                onClick={close}
              />
            )}
            {others.length > 0 && <h4>{t("经此主机连接")}</h4>}
            {others.map((server) => (
              <Item
                key={server.id}
                icon="server"
                text={server.name || server.destination}
                note={server.disabled ? t("已停用") : server.name ? server.destination : undefined}
                dim={server.disabled}
                onClick={() => {
                  const chain = via ? `${via}>${server.id}` : server.id;
                  const name = server.name || server.destination;
                  if (!server.disabled) return switchHost(chain, name);
                  sessionStorage.setItem(`kuai.host:${chain}`, name);
                  location.assign(`/h/${encodeURIComponent(chain)}/manage/conn`);
                }}
              />
            ))}
            <Item
              icon="plus"
              text={t("添加主机…")}
              disabled={!live}
              onClick={() => {
                close();
                setAdding(true);
              }}
            />
            <div class="psep" />
            <Item
              icon="gear"
              text={t("管理此主机")}
              on={route.value.page === "manage"}
              onClick={() => {
                close();
                go("/manage");
              }}
            />
          </>
        )}
      </Popup>
      {adding && <AddHostDialog onClose={() => setAdding(false)} />}
      <div class="ptabs">
        {/* 窄屏只有当前页带文字 */}
        <button
          class={`ptab ${["git", "files", "ssh", "manage"].includes(route.value.page) ? "" : "on"}`}
          title={t("会话")}
          onClick={() => go("/")}
        >
          <Icon name="term" />
          <span class="pl">{t("会话")}</span>
        </button>
        <button class={`ptab ${route.value.page === "git" ? "on" : ""}`} title="Git" onClick={() => go("/git")}>
          <Icon name="branch" />
          <span class="pl">Git</span>
        </button>
        <button class={`ptab ${route.value.page === "files" ? "on" : ""}`} title={t("文件")} onClick={() => go("/files")}>
          <Icon name="files" />
          <span class="pl">{t("文件")}</span>
        </button>
        <button class={`ptab ${route.value.page === "ssh" ? "on" : ""}`} title="SSH" onClick={() => go("/ssh")}>
          <Icon name="server" />
          <span class="pl">SSH</span>
        </button>
      </div>
      <span class="sp" />
      <button
        class={`ib ${route.value.page === "settings" ? "on" : ""}`}
        title={t("设置")}
        onClick={() => go("/settings")}
      >
        <Icon name="gear" />
      </button>
    </div>
  );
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
  return (
    <>
      <div class="rr" title={group.key}>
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
        <div class="empty home">
          {groups.value.length === 0 && link.value.phase === "live" && (
            <button class="btn pri" onClick={() => go("/new")}>
              <Icon name="pen" />
              {t("新建会话")}
            </button>
          )}
        </div>
      );
  }
}
