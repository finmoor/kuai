// 登录以后的外壳：标题栏、左栏、主区，照桌面端的布局。
import { useEffect } from "preact/hooks";
import type { Me } from "./api";
import { ArchivePage } from "./Archive";
import { ChatPane } from "./Chat";
import { Avatar, groupName, SessionHead } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { NewPage } from "./New";
import { announce, badge, type WaitingRow } from "./notify";
import { SettingsPage } from "./Settings";
import {
  archives,
  core,
  counts,
  go,
  groups,
  link,
  reconnect,
  route,
  rowOf,
  see,
  sessionInfo,
  tasks,
  tick,
  updated,
  type Route,
  type SessionGroup,
  type SessionRow,
  type Tool,
} from "./state";
import { TasksPage } from "./Tasks";
import { TermView } from "./Term";
import { Modal, Notice } from "./ui";

export function Shell(props: { me: Me }) {
  const at = route.value;
  // 标签页标题：在看什么 · 主机；有要处理的在前面带数字
  useEffect(() => {
    const needs = counts.value.needs;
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
      <TitleBar me={props.me} />
      {/* 窄屏上一次只显示一栏：在首页是列表，别的页是主区 */}
      <div class={`body ${at.page === "home" ? "at-list" : "at-main"}`}>
        <Side at={at} />
        <div class="col2">
          <Banner />
          <Main at={at} me={props.me} />
        </div>
      </div>
      <Modal />
      <Notice />
    </>
  );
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
    default:
      return "";
  }
}

function TitleBar(props: { me: Me }) {
  const live = link.value.phase === "live";
  return (
    <div class="tb">
      <button class="host" title={props.me.user}>
        <i class={`dot ${live ? "" : "off"}`} />
        {props.me.host}
      </button>
      <div class="ptabs">
        <button class="ptab on" onClick={() => go("/")}>
          <Icon name="term" />
          {t("会话")}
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
  if (state.phase === "lost") {
    return (
      <div class="banner">
        <i class="spin" />
        {tf("连接已断开 · 正在重新连接… 第 {n} 次", { n: state.attempt })}
        <button class="btn" onClick={reconnect}>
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
            <ChatPane key={row.id} source={{ kind: "live", id: row.id, cwd: sessionInfo(row.id)?.cwd ?? "" }} />
          </>
        );
      }
      return (
        <TermView
          key={row.id}
          id={row.id}
          asleep={row.state === "asleep"}
          head={(buttons) => <SessionHead row={row}>{buttons}</SessionHead>}
        />
      );
    }
    case "new":
      return <NewPage key={at.dir ?? ""} dir={at.dir} />;
    case "tasks":
      return <TasksPage task={at.task} run={at.run} />;
    case "archive":
      return <ArchivePage id={at.id} />;
    case "settings":
      return <SettingsPage me={props.me} />;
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
