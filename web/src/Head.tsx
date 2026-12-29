// 会话的顶栏：会话叫什么、在哪个仓库，右边是它的按钮和「更多」。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { Icon } from "./icons";
import { HANDOFF_SIZE, canHandOff, handoffItems } from "./handoff";
import { t } from "./i18n";
import { RunnerTag } from "./Runner";
import { gitUrl } from "./gitState";
import { withKey } from "./keys";
import { go, groupOf, type SessionGroup, type SessionRow } from "./state";
import { SessionDetailsButton, useWork } from "./SessionDetails";
import { chatFinds, renaming, rowMenu } from "./sessionMenu";
import { showsTalk, toggleTalk } from "./termPrefs";
import { copyText, menu } from "./ui";

/** 一组会话的图标：仓库、目录、临时会话。 */
export function GroupIcon(props: { kind: SessionGroup["kind"]; class?: string }) {
  return <Icon name={props.kind === "scratch" ? "chat" : props.kind === "dir" ? "folder" : "folderGit"} class={`gic ${props.class ?? ""}`} />;
}

export function groupName(group: Pick<SessionGroup, "kind" | "name">): string {
  return group.kind === "scratch" ? t("临时会话") : group.name;
}

/** 顶栏最前面的「返回」：手机宽度上回到列表；`always`：宽的时候也有（整页看着一条归档、一个外部对话）。 */
export function Back(props: { to: string; always?: boolean }) {
  return (
    <button class={`ib ${props.always ? "" : "back"}`} title={t("返回")} onClick={() => go(props.to)}>
      <Icon name="left" />
    </button>
  );
}

/** 「转交」（同电脑版 `handoff_button`）：连着对话的会话都有，和显示成终端还是对话无关；主机认得转交、连着时才有。菜单列能接手的预设和它们订阅本周用了多少。 */
function HandoffButton(props: { row: SessionRow }) {
  const { row } = props;
  if (!canHandOff(row)) return null;
  return (
    <button class="btn ghost hof" onClick={(event) => menu(event.currentTarget, handoffItems(row.id), HANDOFF_SIZE)}>
      <Icon name="arrowLR" />
      {t("转交")}
    </button>
  );
}

/** 「对话 / 终端」分段（同电脑版 `talk_button`）：连着对话的会话才有。 */
function TalkSwitch(props: { row: SessionRow }) {
  const { row } = props;
  if (!row.talk && !row.talk_saved) return null;
  const chat = showsTalk(row);
  const one = (talk: boolean, label: string) => (
    <button class={chat === talk ? "on" : ""} aria-pressed={chat === talk} onClick={() => chat !== talk && toggleTalk(row)}>
      {label}
    </button>
  );
  return (
    <div class="seg">
      {one(true, t("对话"))}
      {one(false, t("终端"))}
    </div>
  );
}

/** 一个会话的顶栏（同电脑版 `render_head`）：名字（双击改名），后面小字是仓库和分支；右边是运行环境、转交、
 *  「对话 / 终端」、`children`（终端的发送按键、全屏）、搜索、详情、更多。「⋯」和左栏右键同一个菜单。 */
/** 顶栏上的会话号：点了复制，后面打一会儿勾（同电脑版 `number_mark`）。 */
function NumberMark(props: { number: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => window.clearTimeout(timer);
  }, [copied]);
  return (
    <button class="hno" title={t("复制会话号")} onClick={() => void copyText(props.number).then((ok) => ok && setCopied(true))}>
      {props.number}
      {copied && <Icon name="check" />}
    </button>
  );
}

export function SessionHead(props: { row: SessionRow; children?: ComponentChildren }) {
  const { row } = props;
  const group = groupOf(row.id);
  const { dir, git, branch } = useWork(row.id);
  const find = chatFinds.value[row.id];
  return (
    <div class="hd phd">
      <Back to="/" />
      <div class="htx">
        <span class="tt" title={row.title} onDblClick={() => (renaming.value = row.id)}>
          {row.title}
        </span>
        {group && (
          <span class="hsub">
            <span class="rp" title={group.kind === "scratch" ? undefined : group.key}>
              {groupName(group)}
            </span>
            {git && branch && (
              <button class="lnk hbr" title={t("在 Git 页查看")} onClick={() => go(gitUrl(dir))}>
                {branch}
              </button>
            )}
            {row.number && <NumberMark number={row.number} />}
          </span>
        )}
      </div>
      {row.runner && <RunnerTag runner={row.runner} />}
      <HandoffButton row={row} />
      <TalkSwitch row={row} />
      {props.children}
      {find && (
        <button class="ib" title={withKey(t("在此对话中搜索"), "git.find")} onClick={find}>
          <Icon name="search" />
        </button>
      )}
      <SessionDetailsButton />
      <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, rowMenu(row))}>
        <Icon name="more" />
      </button>
    </div>
  );
}
