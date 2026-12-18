// 主区顶上的一条：在哪个仓库 / 会话叫什么，右边是这一页的按钮和「更多」。
import type { ComponentChildren } from "preact";
import { repo_chip } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import { go, groupOf, type SessionGroup, type SessionRow } from "./state";
import { SessionDetailsButton } from "./SessionDetails";
import { rowMenu } from "./sessionMenu";
import { menu } from "./ui";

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

/** 一个会话的顶栏：`children` 是这种会话自己的按钮（终端的发送按键、全屏）。「⋯」和左栏右键同一个菜单。 */
export function SessionHead(props: { row: SessionRow; children?: ComponentChildren }) {
  const { row } = props;
  return (
    <Head group={groupOf(row.id)} title={row.title}>
      {props.children}
      <SessionDetailsButton />
      <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, rowMenu(row))}>
        <Icon name="more" />
      </button>
    </Head>
  );
}
