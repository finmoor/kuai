// 确认框里「会怎样」（同电脑版 impact.rs）：重置、变基、强制推送前读出受影响的提交，列前几个。

import { impact_count_text } from "./core/fr_web";
import { repoPath } from "./gitState";
import { stamp } from "./gitTime";
import { t } from "./i18n";
import { connection } from "./state";
import { reason, type ImpactRow } from "./ui";

/** 列前几个 */
const MAX_LISTED = 5;

/** 一段提交：一共几个、其中几个已推送、前几个的样子。 */
export interface Listed {
  commits: { id: string; subject: string; pushed: boolean; note?: string }[];
  total: number;
  pushed: number;
  /** 读不出来：不知道有几个（不能当成没有） */
  error?: string;
}

interface Impact {
  total: number;
  pushed?: number | null;
  commits: { id: string; subject: string; author?: string; time: number; pushed?: boolean }[];
}

/** 读 `range`（`git rev-list` 的写法，比如 `abc..HEAD`）里的提交，新的在前。`author` 时写上作者和时间，
 * `checkPushed` 时数出其中几个已推送。 */
export function listCommits(range: string[], author: boolean, checkPushed: boolean): Promise<Listed> {
  return ask({ range, pushed: checkPushed }, author);
}

/** `rev`（分支写全名，或 `HEAD`）上不在别的分支、远程分支、标签里的提交。 */
export function listAlone(rev: string): Promise<Listed> {
  return ask({ range: [rev], alone: true }, false);
}

async function ask(what: { range: string[]; pushed?: boolean; alone?: boolean }, author: boolean): Promise<Listed> {
  const live = connection();
  if (!live) return { commits: [], total: 0, pushed: 0, error: t("主机未连接") };
  try {
    const got = await live.call<Impact>("repo.impact", { repo: repoPath.value, ...what, limit: MAX_LISTED });
    const known = got.pushed !== undefined && got.pushed !== null;
    return {
      commits: got.commits.map((one) => ({
        id: one.id,
        subject: one.subject,
        pushed: known && !!one.pushed,
        ...(author && one.author ? { note: `${one.author} · ${stamp(one.time)}` } : {}),
      })),
      total: got.total,
      pushed: got.pushed ?? 0,
    };
  } catch (err) {
    return { commits: [], total: 0, pushed: 0, error: reason(err) };
  }
}

export function countText(listed: Listed): string {
  return impact_count_text(listed.total, listed.pushed);
}

/** 一行：图标、名称、一句话；给了 `listed` 时下面列出那几个提交。 */
export function row(tone: ImpactRow["tone"], icon: string, key: string, text: string, listed?: Listed): ImpactRow {
  return { tone, icon, key, text, ...(listed ? { commits: listed.commits, more: Math.max(0, listed.total - listed.commits.length) } : {}) };
}

/** [`listAlone`] 数出来的那一行；没数出来的不能当成没有。 */
export function aloneRow(key: string, listed: Listed): ImpactRow {
  if (listed.error) return row("warn", "commit", key, t("无法确认是否有未合并的提交。"));
  return listed.total === 0 ? row("plain", "commit", key, t("无")) : row("warn", "commit", key, countText(listed), listed);
}

/** 「怎么找回」那一行常用的话：提交还在「找回提交」里。 */
export function findRow(): ImpactRow {
  return row("good", "archiveRestore", t("怎么找回"), t("提交在「找回提交」中保留 30 天。"));
}
