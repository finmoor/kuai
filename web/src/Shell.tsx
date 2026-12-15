// 登录以后的外壳：标题栏、左栏、主区，照桌面端的布局。
import { useEffect } from "preact/hooks";
import type { Me } from "./api";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import {
  counts,
  go,
  groups,
  link,
  reconnect,
  route,
  rowOf,
  see,
  updated,
  type Route,
  type SessionGroup,
  type SessionRow,
  type Tool,
} from "./state";
import { TermView } from "./Term";

export function Shell(props: { me: Me }) {
  const at = route.value;
  // 标签页标题：在看什么 · 主机；有要处理的在前面带数字
  useEffect(() => {
    const needs = counts.value.needs;
    const what = at.page === "session" ? (rowOf(at.id)?.title ?? "") : pageName(at);
    const name = [what, props.me.host].filter(Boolean).join(" · ");
    document.title = needs > 0 ? `(${needs}) ${name}` : name;
  });
  return (
    <>
      <TitleBar me={props.me} />
      <div class="body">
        <Side at={at} />
        <div class="col2">
          <Banner />
          <Main at={at} />
        </div>
      </div>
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
        </button>
        {groups.value.map((group) => (
          <Group key={`${group.kind}:${group.key}`} group={group} at={at} />
        ))}
        <div class="gap" />
        <button class={`nr ${at.page === "archive" ? "on" : ""}`} onClick={() => go("/archive")}>
          <Icon name="archive" />
          {t("已归档")}
        </button>
      </div>
    </div>
  );
}

function Group(props: { group: SessionGroup; at: Route }) {
  const { group, at } = props;
  const name = group.kind === "scratch" ? t("临时会话") : group.name;
  return (
    <>
      <div class="rr" title={group.key}>
        <Avatar name={name} kind={group.kind} />
        <span class="nm">{name}</span>
      </div>
      {group.sessions.map((row) => (
        <Row key={row.id} row={row} on={at.page === "session" && at.id === row.id} />
      ))}
    </>
  );
}

/** 仓库名前面的小方块：两个字母，颜色照名字定。 */
function Avatar(props: { name: string; kind: SessionGroup["kind"] }) {
  if (props.kind === "scratch") return <Icon name="term" class="cv2" />;
  const letters = (props.name.match(/[A-Za-z0-9]/g) ?? []).slice(0, 2).join("").toUpperCase();
  let hash = 0;
  for (const char of props.name) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return <span class={`av hue${hash % 6}`}>{letters || props.name.slice(0, 1)}</span>;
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

function Main(props: { at: Route }) {
  const at = props.at;
  if (at.page === "session") {
    const row = rowOf(at.id);
    if (!row) {
      // 列表还没到，或者这个会话已经结束了
      return <div class="empty">{link.value.phase === "live" ? t("会话已结束") : ""}</div>;
    }
    if (row.chat) return <div class="empty">{row.title}</div>;
    return <TermView key={row.id} row={row} />;
  }
  return <div class="empty" />;
}
