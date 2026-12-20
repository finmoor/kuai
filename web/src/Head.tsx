// 主区顶上的一条：在哪个仓库 / 会话叫什么，右边是这一页的按钮和「更多」。
import type { ComponentChildren } from "preact";
import { repo_chip } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, can, core, go, groupOf, keyed, link, type SessionGroup, type SessionRow } from "./state";
import { stampCall } from "./chatPrefs";
import { SessionDetailsButton } from "./SessionDetails";
import { rowMenu } from "./sessionMenu";
import { ProgramIcon, weeklyUsed } from "./Shell";
import { showsTalk, toggleTalk } from "./termPrefs";
import { fail, menu, reason, type MenuEntry } from "./ui";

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

interface HandoffChoice {
  id: string;
  name: string;
  icon: { name: string; logo: boolean; color: string };
  preset: string;
}

/** 对话的「转交」（同电脑版 `handoff_button`）：主机认得转交、连着时才有。菜单列能接手的预设和它们订阅本周用了多少。 */
function HandoffButton(props: { row: SessionRow }) {
  const { row } = props;
  if (!(row.chat || (row.talk && showsTalk(row))) || !canHandOff()) return null;
  return (
    <button class="btn bgh hof" onClick={(event) => handoffMenu(event.currentTarget, row.id)}>
      <Icon name="arrowLR" />
      {t("转交")}
      <Icon name="down" class="hcar" />
    </button>
  );
}

/** 能不能转交：主机认得、连着。 */
export function canHandOff(): boolean {
  return can("handoff") && link.value.phase === "live";
}

/** 转交菜单（同电脑版 `handoff::menu`）：标题、能接手的预设和它们订阅本周用了多少、最下面说带上什么。 */
export function handoffMenu(anchor: HTMLElement, session: string): void {
  const host = core();
  if (!host) return;
  const choices = JSON.parse(host.handoff_choices()) as HandoffChoice[];
  const items: MenuEntry[] = [{ text: t("在新会话中继续"), head: true }];
  for (const choice of choices) {
    const used = weeklyUsed(choice.preset);
    items.push({
      text: choice.name,
      lead: <ProgramIcon icon={choice.icon.name} color={choice.icon.color} />,
      trail: used === null ? undefined : tf("{window}额度已用 {n}%", { window: t("本周"), n: used }),
      run: () => void handOff(session, choice.id),
    });
  }
  items.push({ sep: true }, { text: t("新会话读取原会话的记录后继续，原会话保留。"), note: true });
  menu(anchor, items, { min: 280 });
}

/** 转交给预设 `preset`：模型、思考深度、权限模式照新建会话页给它记下的；开好了显示新会话。 */
async function handOff(session: string, preset: string): Promise<void> {
  const host = core();
  if (!host) return;
  let saved: { chatPicks?: Record<string, { model?: string; effort?: string; mode?: string; tier?: string }> } = {};
  try {
    saved = JSON.parse(localStorage.getItem(keyed("kuai.new")) ?? "{}");
  } catch {
    // 没记过
  }
  const picks = saved.chatPicks?.[preset] ?? {};
  try {
    const plan = stampCall(JSON.parse(host.handoff(session, preset, JSON.stringify({ ...picks }), "[]")) as { method: string; params: object });
    const got = await call<{ id?: string; term?: string }>(plan.method, plan.params);
    const opened = got.id ?? got.term ?? "";
    if (opened) go(`/s/${encodeURIComponent(opened)}`);
  } catch (err) {
    fail(tf("转交失败：{err}", { err: reason(err) }));
  }
}

/** 一个会话的顶栏：`children` 是这种会话自己的按钮（终端的发送按键、全屏）。「⋯」和左栏右键同一个菜单。 */
export function SessionHead(props: { row: SessionRow; children?: ComponentChildren }) {
  const { row } = props;
  return (
    <Head group={groupOf(row.id)} title={row.title}>
      <HandoffButton row={row} />
      {props.children}
      {row.talk && (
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
