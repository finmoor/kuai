// 「并入之前的提交」（同电脑版 fr-git/src/repo/hooks.rs 的 FixupPicker）：把已暂存的改动补进当前分支更早的
// 某个提交，不新增提交。先做一个 fixup 提交，再由 kuaid 按 `--autosquash` 变基并进去。
import { signal } from "@preact/signals";
import { fixup_rows } from "./core/fr_web";
import { curateBlocked, notifyWritten, undoPoint } from "./gitCurate";
import { changes, current, repoPath, write, writeCall } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection } from "./state";
import { Dialog, fail } from "./ui";
import { dayOf } from "./gitTime";

interface FixupRow {
  id: string;
  subject: string;
  author: string;
  time: number;
  unpushed: boolean;
  blocked?: string;
}

/** 列当前分支最近的几个提交 */
const LISTED = 60;
const short = (id: string) => id.slice(0, 8);

const fixupOpen = signal<{ rows: FixupRow[]; selected: number | null; staged: number; expect: string } | null>(null);

/** 打开「并入之前的提交」。`preset` 是先选中的提交（提交的右键菜单进来时）。 */
export async function openFixup(preset?: string): Promise<void> {
  if (curateBlocked()) return;
  const staged = changes.value?.staged_total ?? 0;
  if (staged === 0) return fail(t("无暂存改动。"));
  const mine = current();
  const live = connection();
  if (!mine || !live) return;
  // 打开时的分支、HEAD 和暂存的内容：kuaid 动手前再核对一遍，不一样就不做
  const expect = mine.expect_now(JSON.stringify({ head: true, staged: true }));
  let rows: FixupRow[];
  try {
    const impact = await live.call("repo.impact", {
      repo: repoPath.value,
      range: ["HEAD"],
      pushed: true,
      first_parent: true,
      limit: LISTED,
    });
    rows = JSON.parse(fixup_rows(JSON.stringify(impact))) as FixupRow[];
  } catch {
    return fail(t("读取提交失败。"));
  }
  if (rows.length === 0) return fail(t("读取提交失败。"));
  let selected: number | null = null;
  if (preset) {
    const at = rows.findIndex((row) => row.id === preset);
    if (at < 0 || rows[at].blocked) return fail(t("此提交不在当前分支最近的提交中，或其后有合并提交，无法并入。"));
    selected = at;
  }
  fixupOpen.value = { rows, selected, staged, expect };
}

/** 并入：未暂存的改动由 `--autostash` 先收起来、做完放回。 */
async function runFixup(id: string, expect: string): Promise<void> {
  const what = writeCall("repo.commit.fixup", { target: id }, JSON.parse(expect));
  if (!what) return;
  // 撤销时补进去的改动回到暂存区
  const before = undoPoint();
  const point = before && { ...before, soft: true };
  const end = await write(t("并入之前的提交"), what);
  notifyWritten(tf("已并入 {id}", { id: short(id) }), point, end);
}

export function FixupDialog() {
  const open = fixupOpen.value;
  if (!open) return null;
  const { rows, selected, staged, expect } = open;
  const close = () => (fixupOpen.value = null);
  const pick = (ix: number) => (fixupOpen.value = { ...open, selected: ix });
  const pushed = selected === null ? 0 : rows.slice(0, selected + 1).filter((row) => !row.unpushed).length;
  return (
    <Dialog title={t("并入之前的提交")} onClose={close} wide>
      <p class="fx-lead">{tf("将 {staged} 个文件的暂存改动并入所选提交。", { staged })}</p>
      <div class="fx-list">
        {rows.map((row, ix) => (
          <label key={row.id} class={`fx-row ${selected === ix ? "on" : ""} ${row.blocked ? "off" : ""}`}>
            <input type="radio" name="fx-pick" checked={selected === ix} disabled={!!row.blocked} onChange={() => pick(ix)} />
            <span class="fx-id">{short(row.id)}</span>
            {!row.unpushed && !row.blocked && <span class="cu-pushed">{t("已推送")}</span>}
            <span class="fx-subj" title={row.subject}>
              {row.subject}
            </span>
            <span class="fx-note">{row.blocked ?? `${row.author} · ${dayOf(row.time)}`}</span>
          </label>
        ))}
      </div>
      {selected !== null && (
        <div class="fx-impact">
          <div>
            <Icon name="commit" />
            <span class="k">{t("重新生成|影响")}</span>
            <span>{tf("从 {id} 起的 {rewritten} 个提交，不新增提交。", { id: short(rows[selected].id), rewritten: selected + 1 })}</span>
          </div>
          {pushed > 0 && (
            <div class="warn">
              <Icon name="up" />
              <span class="k">{t("已推送")}</span>
              <span>{tf("{pushed} 个提交 · 并入后须强制推送。", { pushed })}</span>
            </div>
          )}
          <div class="ok">
            <Icon name="undo" />
            <span class="k">{t("怎么找回")}</span>
            <span>{t("可在完成通知中撤销，也可在侧栏「找回提交」中找回原位置。")}</span>
          </div>
        </div>
      )}
      <div class="dbtns fx-btns">
        <span class="fx-foot">{t("未暂存的改动不受影响。")}</span>
        <button class="btn" onClick={close}>
          {t("取消")}
        </button>
        <button
          class="btn pri"
          disabled={selected === null}
          onClick={() => {
            if (selected === null) return;
            close();
            void runFixup(rows[selected].id, expect);
          }}
        >
          {t("并入")}
        </button>
      </div>
    </Dialog>
  );
}
