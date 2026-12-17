// 「找回提交」的数据（同电脑版 fr-git/src/repo/recover.rs）：读 HEAD 和各分支的记录（reflog），补上这个浏览器里删掉的
// 分支，问哪些提交不在任何分支上；零散的提交点了才找。合成、说明文字都在核心（fr_core::recover）。
import { Recover } from "./core/fr_web";
import { spansOf } from "./gitActivity";
import { repoPath } from "./gitState";
import { connection, keyed } from "./state";

/** 删掉的分支只记 30 天（同电脑版 RepoMemo::KEEP_DELETED） */
const KEEP = 30 * 24 * 3600;
/** 最多读多少条记录 */
const MAX_ENTRIES = 2000;

export type Op =
  | "commit"
  | "amend"
  | "merge"
  | "cherry_pick"
  | "revert"
  | "reset"
  | "rebase"
  | "checkout"
  | "pull"
  | "fetch"
  | "new_branch"
  | "rename"
  | "deleted"
  | "loose"
  | "stash"
  | "other";

/** 列表的一行（fr-web 的 recover::Row）。 */
export interface Step {
  key: string;
  at: number;
  op: Op;
  op_label: string;
  tone: "ok" | "warn" | "bad" | "info" | "mute";
  /** 加粗的那段在 \u0001 处 */
  text: string;
  bold?: string;
  /** 时间在 \u0002 处 */
  explain: string;
  off: boolean;
  gone: boolean;
  from: "kuai" | "terminal" | "unknown";
  id: string;
  target: string;
  target_subject: string;
  default_name: string;
  action: string;
  loose: boolean;
  find: string;
}

interface DeletedBranch {
  name: string;
  id: string;
  at: number;
}

function deletedKey(repo: string): string {
  return keyed(`kuai.git.deleted:${repo}`);
}

function deletedOf(repo: string): DeletedBranch[] {
  const now = Date.now() / 1000;
  try {
    const list = JSON.parse(localStorage.getItem(deletedKey(repo)) ?? "[]") as DeletedBranch[];
    return list.filter((one) => now - one.at < KEEP);
  } catch {
    return [];
  }
}

/** 网页刚删掉了这个分支：记下名字和指向哪，「找回提交」里能按原名恢复（git 删分支会连它的记录一起删）。 */
export function rememberDeleted(name: string, id: string): void {
  const repo = repoPath.value;
  if (!repo) return;
  const list = deletedOf(repo).filter((one) => !(one.name === name && one.id === id));
  list.push({ name, id, at: Math.floor(Date.now() / 1000) });
  localStorage.setItem(deletedKey(repo), JSON.stringify(list.slice(-100)));
}

/** 读记录，合成一步步；`loose` 给了时零散的提交也一起列出（已经找过的）。 */
export async function loadSteps(repo: string, loose?: unknown[]): Promise<Step[]> {
  const live = connection();
  if (!live) return [];
  const reflog = await live.call<{ items: unknown[] }>("repo.reflog", { repo, limit: MAX_ENTRIES });
  const core = new Recover(JSON.stringify(reflog.items), JSON.stringify(deletedOf(repo)));
  try {
    // 删掉的分支指着的提交：读出说明；读不到的已经被清理了
    const deleted = JSON.parse(core.deleted_ids()) as string[];
    const subjects: Record<string, string> = {};
    let missing: string[] = [];
    if (deleted.length > 0) {
      const found = await live.call<{ items: { id: string; message: string }[] }>("repo.commit.get", { repo, ids: deleted, skip_missing: true });
      for (const commit of found.items) subjects[commit.id] = commit.message.split("\n")[0];
      missing = deleted.filter((id) => !(id in subjects));
    }
    const ids = JSON.parse(core.ask_ids(JSON.stringify(missing))) as string[];
    const off = ids.length > 0 ? (await live.call<{ items: string[] }>("repo.commit.unreachable", { repo, ids })).items : [];
    const { since, spans } = spansOf(repo);
    core.finish(JSON.stringify(subjects), JSON.stringify(missing), JSON.stringify(off), since, JSON.stringify(spans));
    if (loose) core.set_loose(JSON.stringify(loose));
    return JSON.parse(core.rows()) as Step[];
  } finally {
    core.free();
  }
}

/** 找零散的提交：没有任何记录指向的（`git fsck`），大仓库要一会。 */
export async function findLoose(repo: string): Promise<unknown[]> {
  const live = connection();
  if (!live) return [];
  return (await live.call<{ items: unknown[] }>("repo.dangling", { repo })).items;
}
