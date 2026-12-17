// 补丁（同电脑版 fr-git/src/repo/patch_io.rs）：把改动导出成补丁文件、复制成补丁，把补丁应用到仓库。补丁在主机上生成、
// 取回这台电脑；应用时补丁从这台电脑随请求带过去，不用先传到主机上。判断、说明文字在核心（fr_core::patchfile）。
import { signal } from "@preact/signals";
import { patch_export_plan, patch_from_clipboard, patch_is_name, patch_looks } from "./core/fr_web";
import { banner, busy, repoPath } from "./gitState";
import { t, tf } from "./i18n";
import { sink } from "./save";
import { connection } from "./state";
import { fail, reason, say, type MenuEntry } from "./ui";

/** 补丁从哪来（fr_core::repo::PatchSource）。 */
export type PatchSource =
  | { kind: "unstaged"; paths?: string[]; untracked?: string[] }
  | { kind: "staged"; paths?: string[] }
  | { kind: "commits"; ids: string[] }
  | { kind: "stash"; id: string }
  | { kind: "range"; from: unknown; to: unknown; merge_base?: boolean };

/** 补丁太大就不读了（同 fr_core::patchfile::MAX_BYTES） */
const MAX_BYTES = 50 * 1024 * 1024;

/** 读进来等着应用的补丁：文件名或「剪贴板」，和内容。 */
export interface Loaded {
  name: string;
  bytes: Uint8Array;
}

/** 开着的「应用补丁」对话框。 */
export const patchOpen = signal<Loaded | null>(null);

/** 在主机上生成补丁，取回来。出错时说一句、回 null。 */
async function fetchPatch(source: PatchSource): Promise<{ name: string; bytes: Uint8Array } | null> {
  const live = connection();
  if (!live) return null;
  const plan = JSON.parse(patch_export_plan(JSON.stringify(source))) as { name: string; error?: string };
  if (plan.error) {
    fail(plan.error);
    return null;
  }
  try {
    const got = await live.fetch("repo.patch.export", { repo: repoPath.value, source });
    return { name: plan.name, bytes: got.payload };
  } catch (err) {
    fail(tf("生成补丁失败：{err}", { err: reason(err) }));
    return null;
  }
}

/** 导出为补丁文件：下载到这台电脑。 */
export async function exportPatch(source: PatchSource): Promise<void> {
  const got = await fetchPatch(source);
  if (!got) return;
  if (got.bytes.length === 0) return say({ text: t("没有可导出的改动。"), info: true });
  const out = await sink(got.name, false);
  if (!out) return;
  try {
    await out.write(got.bytes);
    await out.close();
  } catch (err) {
    await out.abort().catch(() => undefined);
    fail(tf("导出补丁失败：{err}", { err: reason(err) }));
  }
}

/** 复制为补丁：放进剪贴板。 */
export async function copyPatch(source: PatchSource): Promise<void> {
  const got = await fetchPatch(source);
  if (!got) return;
  if (got.bytes.length === 0) return say({ text: t("没有可复制的改动。"), info: true });
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(got.bytes);
  } catch {
    return say({ text: t("补丁含二进制内容，无法复制。请改用「导出为补丁…」。") });
  }
  try {
    await navigator.clipboard.writeText(text);
  } catch (err) {
    fail(reason(err));
  }
}

/** 导出、复制为补丁的两项（提交、贮藏、比较、选中的文件的右键菜单里）。 */
export function patchItems(source: PatchSource): MenuEntry[] {
  return [
    { text: t("导出为补丁…"), icon: "dl", run: () => void exportPatch(source) },
    { text: t("复制为补丁"), icon: "copy", run: () => void copyPatch(source) },
  ];
}

/** 能不能打开应用补丁的对话框：有操作在跑、停在一半的合并变基时不行。 */
function ready(): boolean {
  const running = busy.value;
  if (running) {
    say({ text: tf("请等待「{running}」完成", { running: running.label }) });
    return false;
  }
  const paused = banner.value;
  if (paused) {
    say({ text: tf("{name}尚未完成，请先完成或中止。", { name: paused.name }) });
    return false;
  }
  return true;
}

/** 读这台电脑上的补丁文件（选的、拖进来的），打开应用补丁的对话框。 */
export async function openPatchFile(file: File): Promise<void> {
  if (!ready()) return;
  if (file.size > MAX_BYTES) {
    fail(tf("补丁文件 {size} MB，超过 {max} MB 上限。", { size: Math.floor(file.size / 1048576), max: MAX_BYTES / 1048576 }));
    return;
  }
  try {
    patchOpen.value = { name: file.name, bytes: new Uint8Array(await file.arrayBuffer()) };
  } catch (err) {
    fail(tf("读取补丁文件失败：{err}", { err: reason(err) }));
  }
}

/** 「应用补丁…」：选一个补丁文件。 */
export function pickPatchFile(): void {
  if (!ready()) return;
  const input = document.createElement("input");
  input.type = "file";
  input.accept = ".patch,.diff,text/x-patch,text/x-diff";
  input.onchange = () => {
    const file = input.files?.[0];
    if (file) void openPatchFile(file);
  };
  input.click();
}

/** 「从剪贴板应用补丁」。 */
export async function applyFromClipboard(): Promise<void> {
  if (!ready()) return;
  let text = "";
  try {
    text = await navigator.clipboard.readText();
  } catch (err) {
    fail(reason(err));
    return;
  }
  if (!patch_looks(text)) return say({ text: t("剪贴板中无补丁。"), info: true });
  patchOpen.value = { name: t("剪贴板"), bytes: new TextEncoder().encode(patch_from_clipboard(text)) };
}

/** 拖到「本地修改」上的文件：只有一个 .patch、.diff 文件时打开应用补丁的对话框。 */
export function dropPatch(files: FileList): void {
  const list = Array.from(files);
  if (list.length === 1 && patch_is_name(list[0].name)) void openPatchFile(list[0]);
  else say({ text: t("只能拖入一个 .patch 或 .diff 文件。") });
}
