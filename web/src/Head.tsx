// 主区顶上的一条：在哪个仓库 / 会话叫什么，右边是这一页的按钮和「更多」。
import type { ComponentChildren } from "preact";
import { repo_chip } from "./core/fr_web";
import { Icon } from "./icons";
import { HANDOFF_SIZE, canHandOff, handoffItems } from "./handoff";
import { t } from "./i18n";
import { RunnerTag } from "./Runner";
import { go, groupOf, type SessionGroup, type SessionRow } from "./state";
import { SessionDetailsButton } from "./SessionDetails";
import { rowMenu } from "./sessionMenu";
import { showsTalk, toggleTalk } from "./termPrefs";
import { menu } from "./ui";

/** 仓库名前面的小方块：缩写，颜色照名字定（同电脑版 `repo_chip`，两端一样）。 */
export function Avatar(props: { name: string; kind: SessionGroup["kind"] }) {
  // 临时会话：虚线框（同电脑版 `temp_chip`）
  if (props.kind === "scratch") return <span class="av tchip" />;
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

/** 主区顶栏（同电脑版 `render_head`）：左边仓库 / 名称（间距 8，仓库名最宽 240、悬停看目录），右边这一页的按钮（间距 6）。 */
export function Head(props: {
  back?: string;
  group?: Pick<SessionGroup, "kind" | "name" | "key"> | null;
  title: string;
  sub?: string;
  children?: ComponentChildren;
}) {
  const { group } = props;
  return (
    <div class="hd">
      <div class="crumb">
        <Back to={props.back ?? "/"} />
        {group && (
          <>
            <Avatar name={groupName(group)} kind={group.kind} />
            <span class="rp" title={group.kind === "scratch" ? undefined : group.key}>
              {groupName(group)}
            </span>
            <span class="sl">/</span>
          </>
        )}
        <span class="tt" title={props.title}>
          {props.title}
        </span>
        {props.sub && <span class="sub2">{props.sub}</span>}
      </div>
      {props.children && <div class="tools">{props.children}</div>}
    </div>
  );
}

/** 「转交」（同电脑版 `handoff_button`）：连着对话的会话都有，和显示成终端还是对话无关；主机认得转交、连着时才有。菜单列能接手的预设和它们订阅本周用了多少。 */
function HandoffButton(props: { row: SessionRow }) {
  const { row } = props;
  if (!canHandOff(row)) return null;
  return (
    <button class="btn bgh hof" onClick={(event) => menu(event.currentTarget, handoffItems(row.id), HANDOFF_SIZE)}>
      <Icon name="arrowLR" />
      {t("转交")}
      <Icon name="down" class="hcar" />
    </button>
  );
}

/** 一个会话的顶栏：`children` 是这种会话自己的按钮（终端的发送按键、全屏）。「⋯」和左栏右键同一个菜单。 */
export function SessionHead(props: { row: SessionRow; children?: ComponentChildren }) {
  const { row } = props;
  return (
    <Head group={groupOf(row.id)} title={row.title}>
      {row.runner && <RunnerTag runner={row.runner} />}
      <HandoffButton row={row} />
      {props.children}
      {(row.talk || row.talk_saved) && (
        <button class="ib" title={showsTalk(row) ? t("切换到终端") : t("切换到对话")} onClick={() => toggleTalk(row)}>
          <Icon name={showsTalk(row) ? "term" : "chat"} />
        </button>
      )}
      <SessionDetailsButton />
      <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, rowMenu(row))}>
        <Icon name="more" />
      </button>
    </Head>
  );
}
