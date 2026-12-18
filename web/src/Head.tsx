// 主区顶上的一条：在哪个仓库 / 会话叫什么，右边是这一页的按钮和「更多」。
import type { ComponentChildren } from "preact";
import { repo_chip } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, go, groupOf, sessionActions, type SessionGroup, type SessionRow } from "./state";
import { attempt, confirm, input, Item, Popup } from "./ui";

/** 仓库名前面的小方块：缩写，颜色照名字定（同电脑版 `repo_chip`，两端一样）。 */
export function Avatar(props: { name: string; kind: SessionGroup["kind"] }) {
  if (props.kind === "scratch") return <Icon name="term" class="cv2" />;
  const chip = JSON.parse(repo_chip(props.name)) as { initials: string; color: number };
  return <span class={`av rc${chip.color}`}>{chip.initials}</span>;
}

/** 仓库色块：缩写和颜色由核心算好的（仓库标签行）。 */
export function RepoChip(props: { initials: string; color: number }) {
  return <span class={`rc rc${props.color}`}>{props.initials}</span>;
}

export function groupName(group: Pick<SessionGroup, "kind" | "name">): string {
  return group.kind === "scratch" ? t("临时会话") : group.name;
}

/** 手机宽度上的「返回」：回到列表。 */
export function Back(props: { to: string }) {
  return (
    <button class="ib back" title={t("返回")} onClick={() => go(props.to)}>
      <Icon name="left" />
    </button>
  );
}

export function Head(props: {
  back?: string;
  group?: Pick<SessionGroup, "kind" | "name"> | null;
  title: string;
  sub?: string;
  children?: ComponentChildren;
}) {
  return (
    <div class="hd">
      <Back to={props.back ?? "/"} />
      {props.group && (
        <>
          <Avatar name={groupName(props.group)} kind={props.group.kind} />
          <span class="rp">{groupName(props.group)}</span>
          <span class="sl">/</span>
        </>
      )}
      <span class="tt" title={props.title}>
        {props.title}
      </span>
      {props.sub && <span class="sub2">{props.sub}</span>}
      <span class="sp" />
      {props.children}
    </div>
  );
}

/** 一个会话的顶栏：`children` 是这种会话自己的按钮（终端的发送按键、全屏）。 */
export function SessionHead(props: { row: SessionRow; children?: ComponentChildren }) {
  const { row } = props;
  return (
    <Head group={groupOf(row.id)} title={row.title}>
      {props.children}
      <Popup
        button={(open, toggle) => (
          <button class={`ib ${open ? "on" : ""}`} title={t("更多")} onClick={toggle}>
            <Icon name="more" />
          </button>
        )}
      >
        {(close) => <SessionMenu row={row} close={close} />}
      </Popup>
    </Head>
  );
}

function SessionMenu(props: { row: SessionRow; close: () => void }) {
  const { row, close } = props;
  const actions = sessionActions(row.id);
  const rename = async () => {
    close();
    const name = await input({
      title: t("重命名会话"),
      label: t("留空使用默认名称"),
      value: actions?.name ?? "",
      action: t("重命名"),
    });
    if (name == null) return;
    await attempt(() => call("session.set", { id: row.id, name }));
  };
  const archive = async () => {
    close();
    const done = await attempt(() => call("session.archive", { id: row.id, name: actions?.name ?? "" }));
    if (done) go("/", true);
  };
  const end = async () => {
    close();
    const ok = await confirm({
      title: t("结束并删除此会话？"),
      body: tf("「{name}」将结束，不保留归档。", { name: row.title }),
      action: t("结束并删除"),
      danger: true,
    });
    if (!ok) return;
    const done = await attempt(() => call("session.close", { id: row.id }));
    if (done) go("/", true);
  };
  // 休眠那一组（同电脑版右键）：休眠或继续、不自动休眠
  const sleepNow = () => {
    close();
    void attempt(() => call("session.sleep", { id: row.id }));
  };
  const wake = () => {
    close();
    void attempt(() => call("term.wake", { id: row.id }));
  };
  const sleeps = !!actions && (actions.sleep || actions.wake || actions.no_sleep != null);
  return (
    <>
      <Item icon="pen" text={t("重命名…")} onClick={() => void rename()} />
      {sleeps && (
        <>
          <div class="psep" />
          {actions.sleep && <Item icon="moon" text={t("休眠")} onClick={sleepNow} />}
          {actions.wake && <Item icon="play" text={t("继续")} onClick={wake} />}
          {actions.no_sleep != null && (
            <Item
              icon="moon"
              text={t("不自动休眠")}
              on={actions.no_sleep}
              onClick={() => {
                close();
                void attempt(() => call("session.set", { id: row.id, no_sleep: !actions.no_sleep }));
              }}
            />
          )}
        </>
      )}
      <div class="psep" />
      <Item icon="archive" text={t("归档")} onClick={() => void archive()} />
      <Item icon="trash" text={t("结束并删除…")} danger onClick={() => void end()} />
    </>
  );
}
