// 设置里由各台主机共用的几页、「管理此主机」里这台自己的几页（同电脑版 manager.rs 的 `Section`）：图标、名称、
// 左栏后面写的数。共用的几页网址照旧是 `/manage/<一节>`，画在设置里。
import { core, can, failure, link, tick, via, type ManageSection, type Route } from "./state";
import { t } from "./i18n";
import { board } from "./forge";
import { mcpSide } from "./ManageMcp";
import { memorySide } from "./ManageMemory";
import { skillSide } from "./ManageSkills";
import { plugins } from "./plugins";
import { hostsBoard } from "./sync";

export interface SectionRow {
  key: ManageSection;
  icon: string;
  text: () => string;
  when?: () => boolean;
  count?: () => number | undefined;
  /** 要人处理的有几个；没有不写 */
  wait?: () => number;
  /** 要人处理的，画一个点：悬停写的字；没有是空的 */
  need?: () => string;
}

/** 左栏的个数：主机连着、读得到才写。 */
function countOf(read: (host: NonNullable<ReturnType<typeof core>>) => number): number | undefined {
  const host = core();
  if (!host || link.value.phase !== "live") return undefined;
  void tick.value;
  try {
    return read(host);
  } catch {
    return undefined;
  }
}

/** 共用的几页，设置左栏里分三组。 */
export const SHARED: SectionRow[][] = [
  [
    { key: "presets", icon: "rocket", text: () => t("预设"), count: () => countOf((host) => (JSON.parse(host.presets_page()) as { rows: unknown[] }).rows.length) },
    { key: "mcp", icon: "wrench", text: () => "MCP", when: () => can("mcp"), count: () => mcpSide()?.count || undefined, need: () => mcpSide()?.need ?? "" },
    { key: "skills", icon: "layers", text: () => t("技能"), when: () => can("skill_lib"), count: () => skillSide()?.count || undefined, need: () => skillSide()?.need ?? "" },
    { key: "memory", icon: "brain", text: () => t("记忆"), when: () => can("memory"), count: () => memorySide()?.count || undefined, need: () => memorySide()?.need ?? "" },
  ],
  [
    // 等着确认的插件有几个（未确认、文件变了）
    { key: "plugins", icon: "plug", text: () => t("插件|列表"), when: () => can("plugins"), wait: () => plugins.value?.view?.waiting ?? 0 },
    { key: "sources", icon: "library", text: () => t("来源|列表"), when: () => can("sources") },
    { key: "forges", icon: "pr", text: () => t("托管平台"), when: () => can("forges"), count: () => board.value?.now?.sites.length || undefined },
  ],
  [{ key: "hosts", icon: "monitor", text: () => t("主机"), when: () => can("sync"), need: () => (hostsBoard()?.odds.some((odd) => odd.failed) ? t("有内容未能生效") : "") }],
];

/** 这台主机自己的，在「管理此主机」里。 */
export const OWN: SectionRow[] = [
  { key: "overview", icon: "activity", text: () => t("概览"), when: () => can("system") },
  { key: "repos", icon: "folderGit", text: () => t("仓库|列表"), count: () => countOf((host) => (JSON.parse(host.repos_page("")) as { total: number }).total) },
  { key: "programs", icon: "bot", text: () => t("AI 程序"), when: () => can("programs") },
  // 经由转接看的这台：它在上一台名单里的连接设置；登录的这台是它自己的那条
  { key: "conn", icon: "network", text: () => t("连接|标题"), when: () => Boolean(via) || can("sync") },
  { key: "daemon", icon: "cpu", text: () => t("常驻进程") },
  { key: "web", icon: "globe", text: () => t("网页"), when: () => can("web") },
];

const shared = new Set(SHARED.flat().map((row) => row.key));

/** 画在设置里的：设置自己的几页，和共用的几页。 */
export function inSettings(at: Route): boolean {
  return at.page === "settings" || (at.page === "manage" && at.section !== undefined && shared.has(at.section));
}

/** 这台主机的连接状态（同电脑版 `machine_status`）。 */
export function linkText(): string {
  const now = link.value;
  if (now.phase === "live") return t("已连接");
  if (now.phase === "connecting") return t("正在连接…");
  return failure.value ? t("连接失败") : t("已断开");
}
