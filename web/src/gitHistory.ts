// 文件历史、逐行追溯共用的（同电脑版 fr-git/src/repo/file_picker.rs、restore.rs）：网址里的路径、恢复文件到某个版本。
import { openInFiles } from "./filesState";
import { customItems } from "./gitCustom";
import { row } from "./gitImpact";
import { gitUrl, statusEntryOf, undoable, writeCall, write } from "./gitState";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
import { confirm, copyText, fail, type MenuEntry, reason, say } from "./ui";

/** 仓库里的路径放进网址：每一段各自编码，`/` 留着。 */
export function encodePath(path: string): string {
  return path.split("/").map(encodeURIComponent).join("/");
}

export function fileHistoryUrl(repo: string, path: string, commit?: string): string {
  return gitUrl(repo, `/file/${encodePath(path)}${commit ? `?commit=${encodeURIComponent(commit)}` : ""}`);
}

export function blameUrl(repo: string, path: string, rev?: string): string {
  return gitUrl(repo, `/blame/${encodePath(path)}${rev ? `?rev=${encodeURIComponent(rev)}` : ""}`);
}

/**
 * git 跟踪的文件的右键菜单（同电脑版 tracked_file_menu）。`rev`：看着的是这个提交里的版本，`deleted` 时它已在那个提交
 * 里删除、`rev` 是删除前的（没有父提交时没有）；`restore`：能恢复成这个提交里的样子。
 */
export function trackedFileMenu(repo: string, path: string, at: { rev?: string; deleted?: boolean; restore: string }): MenuEntry[] {
  return [
    { text: t("在文件页中打开"), run: () => openInFiles(repo, path) },
    { text: t("文件历史"), run: () => go(fileHistoryUrl(repo, path)) },
    ...(at.rev ? [{ text: at.deleted ? t("逐行追溯删除前的版本") : t("逐行追溯此版本"), run: () => go(blameUrl(repo, path, at.rev)) } as MenuEntry] : []),
    // 删掉的文件工作区里一般没有，不给「当前版本」
    ...(at.deleted ? [] : [{ text: t("逐行追溯当前版本"), run: () => go(blameUrl(repo, path)) } as MenuEntry]),
    { sep: true },
    { text: t("复制路径"), run: () => void copyText(path) },
    // `$sha` 是看着的那个提交
    ...customItems("file", { sha: at.rev, file: path }),
    { sep: true },
    { text: t("恢复到此提交中的版本…"), run: () => void restoreFile(repo, path, at.restore, false) },
    { text: t("恢复到此提交之前的版本…"), run: () => void restoreFile(repo, path, at.restore, true) },
  ];
}

function short(id: string): string {
  return id.slice(0, 8);
}

function baseName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

interface FileVersion {
  target?: string;
  /** 目标版本里有这个文件（没有时不带） */
  exists?: boolean;
  renamed_from?: string;
  subject: string;
}

/**
 * 工作区里的文件恢复成提交 `commit` 中的版本（`before` 时是它之前）：只改工作区，不暂存、不提交；原来的样子
 * 可在通知中撤销。确认框开着时文件又被改了就不覆盖。`path` 是现在的路径。
 */
export async function restoreFile(repo: string, path: string, commit: string, before: boolean): Promise<void> {
  const live = connection();
  if (!live) return;
  let version: FileVersion;
  try {
    version = await live.call<FileVersion>("repo.file.version", { repo, path, commit, before });
  } catch (err) {
    fail(reason(err));
    return;
  }
  const touched = [path, ...(version.renamed_from ? [version.renamed_from] : [])];
  // 未跟踪的、已跟踪的分开核对
  const untracked = touched.filter((one) => statusEntryOf(one)?.untracked);
  const tracked = touched.filter((one) => !untracked.includes(one));
  let token: string;
  try {
    token = (await live.call<{ token: string }>("repo.fingerprint", { repo, tracked, untracked })).token;
  } catch (err) {
    fail(tf("无法核对文件内容，未执行：{err}", { err: reason(err) }));
    return;
  }
  const which = !before
    ? tf("{id}「{subject}」", { id: short(commit), subject: version.subject })
    : version.target
      ? tf("{id}「{subject}」之前（{parent}）", { id: short(commit), subject: version.subject, parent: short(version.target) })
      : tf("{id}「{subject}」之前（首个提交前无文件）", { id: short(commit), subject: version.subject });
  const rows = [row("plain", "file", t("文件"), path), row("plain", "commit", t("版本"), which)];
  if (version.renamed_from) rows.push(row("warn", "circleMinus", t("结果"), tf("此文件由 {old} 重命名而来。将删除当前路径并恢复 {old}。", { old: version.renamed_from })));
  else if (!version.exists) rows.push(row("warn", "circleMinus", t("结果"), t("目标版本无此文件，将从工作区删除。")));
  if (statusEntryOf(path)) rows.push(row("warn", "warn", t("未提交的改动"), t("将被覆盖，可在通知中撤销。")));
  const name = baseName(path);
  const ok = await confirm({ title: tf("恢复 {name}？", { name }), body: t("仅改写工作区中的此文件，不暂存、不提交。"), impact: rows, action: t("恢复") });
  if (!ok) return;
  const what = writeCall(
    "repo.file.restore",
    { path, commit, before, exists: !!version.exists, ...(version.renamed_from ? { renamed_from: version.renamed_from } : {}) },
    { content: { tracked, untracked, token } },
  );
  if (!what) return;
  const end = await write(t("恢复文件"), what);
  const done = before
    ? tf("已将 {name} 恢复为 {id} 之前的版本", { name, id: short(commit) })
    : tf("已将 {name} 恢复为 {id} 中的版本", { name, id: short(commit) });
  if (end.ok && !end.data?.overwritten) say({ text: done, done: true });
  else undoable(done, end);
}

/** 选一个文件看它的历史（「所有提交」的「文件历史…」）。 */
export function openFileHistory(repo: string, path: string): void {
  go(fileHistoryUrl(repo, path));
}
