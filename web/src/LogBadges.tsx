// 提交旁边的引用小牌（同电脑版 history/view.rs 的 ref_badges）：当前分支是筷子色的底，分离的 HEAD 琥珀色的字，别的
// 一律灰底；一行里放不下的收成「+N」。
import { checkoutBranch, checkoutRemote } from "./gitActions";
import { branchMenu, remoteBranchMenu, tagMenu } from "./GitPage";
import { current, type Branch, type Node, type RefsView } from "./gitState";
import { Icon } from "./icons";
import { t } from "./i18n";
import { menu, type MenuEntry } from "./ui";

export interface RefLabel {
  name: string;
  kind: "current" | "head" | "local" | "tag" | "remote";
}

/** 小牌里的字最宽这么宽，再长用省略号 */
const TEXT_MAX = 170;
/** 左右内边距；标签前面的图标 */
const PAD = 14;
const TAG_ICON = 15;
const GAP = 4;
/** 「+N」占的宽度 */
const MORE = 30;

/** 估一个小牌多宽：汉字 12，大写字母 8，别的 6.2。 */
function widthOf(label: RefLabel): number {
  let text = 0;
  for (const char of label.name) text += char.charCodeAt(0) > 127 ? 12 : /[A-Z]/.test(char) ? 8 : 6.2;
  return Math.min(text, TEXT_MAX) + PAD + (label.kind === "tag" ? TAG_ICON : 0);
}

/** 说明一格宽 `subject` 时最多拿多宽放小牌：说明至少留 200，窄的时候至少留四成半。 */
export const badgeBudget = (subject: number): number => Math.max(subject - 200, subject * 0.55);

/** 这么宽里放得下前几个：至少一个；有放不下的，先给「+N」留出位置。 */
function thatFit(widths: number[], budget: number): number {
  if (widths.reduce((sum, width) => sum + width + GAP, 0) <= budget) return widths.length;
  let used = MORE + GAP;
  let count = 0;
  for (const width of widths) {
    if (count > 0 && used + width + GAP > budget) break;
    used += width + GAP;
    count += 1;
  }
  return count;
}

/** 完整的引用名（隐藏的引用按它比）。 */
function fullName(label: RefLabel): string {
  const root = { current: "refs/heads/", local: "refs/heads/", remote: "refs/remotes/", tag: "refs/tags/", head: "" }[label.kind];
  return `${root}${label.name}`;
}

/** 右键菜单：左栏里同一项的（找不到的、HEAD 没有）。 */
function badgeMenu(label: RefLabel): MenuEntry[] | null {
  const mine = current();
  if (!mine || label.kind === "head") return null;
  // 不按左栏的过滤：过滤着的分支也要找得到
  const all = JSON.parse(mine.refs("")) as RefsView;
  const find = (nodes: Node[]): Branch | undefined => {
    for (const node of nodes) {
      if (node.branch?.name === label.name) return node.branch;
      const deeper = node.children && find(node.children);
      if (deeper) return deeper;
    }
    return undefined;
  };
  if (label.kind === "tag") {
    const tag = all.tags.find((one) => one.name === label.name);
    return tag ? tagMenu(tag) : null;
  }
  if (label.kind === "remote") {
    const branch = find(all.remotes.flatMap((remote) => remote.children));
    return branch ? remoteBranchMenu(branch) : null;
  }
  const branch = find(all.branches);
  return branch ? branchMenu(branch) : null;
}

function RefBadge(props: { label: RefLabel; tone?: string }) {
  const { label, tone } = props;
  return (
    <span
      class={`rchip ${label.kind} ${tone && label.kind !== "current" && label.kind !== "head" ? tone : ""}`}
      title={label.name}
      onContextMenu={(event) => {
        const items = badgeMenu(label);
        if (!items) return;
        event.stopPropagation();
        menu(event, items);
      }}
      onDblClick={(event) => {
        // 双击本地分支切换过去，双击远程分支检出
        if (label.kind === "local") void checkoutBranch(label.name);
        else if (label.kind === "remote") void checkoutRemote(label.name);
        else return;
        event.stopPropagation();
      }}
    >
      {label.kind === "tag" && <Icon name="tag" />}
      <span>{label.name}</span>
    </span>
  );
}

/** 一个提交的小牌，最多拿 `budget` 宽；`hidden` 是藏起来的引用，`tone` 是它那条分支在提交图里的颜色。 */
export function RefBadges(props: { labels: RefLabel[]; budget: number; hidden?: string[]; tone?: string }) {
  const labels = props.hidden?.length ? props.labels.filter((label) => !props.hidden!.includes(fullName(label))) : props.labels;
  if (labels.length === 0) return null;
  const shown = thatFit(labels.map(widthOf), props.budget);
  return (
    <>
      {labels.slice(0, shown).map((label) => (
        <RefBadge key={`${label.kind}:${label.name}`} label={label} tone={props.tone} />
      ))}
      {shown < labels.length && (
        <span class={`rchip ${props.tone ?? ""}`} title={labels.slice(shown).map((label) => label.name).join(t("、"))}>
          +{labels.length - shown}
        </span>
      )}
    </>
  );
}

/** 「贮藏」小牌。 */
export function StashBadge() {
  return (
    <span class="rchip">
      <Icon name="archive" />
      {t("贮藏")}
    </span>
  );
}
