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
export async function listCommits(range: string[], author: boolean, checkPushed: boolean): Promise<Listed> {
  const live = connection();
  if (!live) return { commits: [], total: 0, pushed: 0, error: t("主机未连接") };
  try {
    const got = await live.call<Impact>("repo.impact", { repo: repoPath.value, range, pushed: checkPushed, limit: MAX_LISTED });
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

/** 一行：图标、一句话；给了 `listed` 时下面列出那几个提交。 */
export function row(tone: ImpactRow["tone"], icon: string, text: string, listed?: Listed): ImpactRow {
  return { tone, icon, text, ...(listed ? { commits: listed.commits, more: Math.max(0, listed.total - listed.commits.length) } : {}) };
}

/** 「怎么找回」那一行常用的话：提交还在「找回提交」里。 */
export function findRow(): ImpactRow {
  return row("good", "archiveRestore", t("提交在「找回提交」中保留 30 天。"));
}
