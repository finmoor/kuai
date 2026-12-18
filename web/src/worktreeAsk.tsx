// 为会话新建的工作树（新建页选「新工作树」开的）：会话结束、归档后，仓库设置是「询问」、没有别的会话开在里面、
// 没有未提交的改动时问一句要不要删（同电脑版 term_overview/worktree.rs）。有改动的不问（git 不让删，改动也不能丢）。
import { signal } from "@preact/signals";
import { useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, can, core, groups, sessionInfo } from "./state";
import { attempt, Dialog, fail, reason } from "./ui";

/** 为会话新建的工作树（核心 `worktree::Made`）。 */
export interface Made {
  repo: string;
  path: string;
  branch: string;
  base: string;
}

/** 它现在怎样（`worktree.status`）。 */
interface Status {
  exists?: boolean;
  changed?: number;
  commits?: number;
  pushed?: boolean;
}

const asking = signal<{ made: Made; status: Status } | null>(null);

const norm = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();

/** 会话 `id` 的工作树（结束、归档前取：之后列表里就没了）。 */
export function madeOf(id: string): Made | undefined {
  return (sessionInfo(id) as { made?: Made } | null)?.made ?? undefined;
}

/** 会话 `id` 结束、归档成功以后：按仓库的设置、占用和改动决定问不问。 */
export async function afterSession(id: string, made: Made | undefined): Promise<void> {
  const host = core();
  if (!made || !host || !can("worktree")) return;
  const setup = (JSON.parse(host.worktree_form(made.repo)) as { setup: { after?: string } }).setup;
  if ((setup.after ?? "ask") !== "ask") return;
  // 刚结束的这个列表里可能还有
  const busy = groups.value.some((group) =>
    group.sessions.some((row) => row.id !== id && norm(sessionInfo(row.id)?.cwd ?? "") === norm(made.path)),
  );
  if (busy) return;
  let status: Status;
  try {
    status = await call<Status>("worktree.status", made);
  } catch {
    return;
  }
  if (!status.exists || (status.changed ?? 0) > 0) return;
  asking.value = { made, status };
}

/** 「删除工作树？」：删、留着，勾上「以后无改动时自动删除」的把仓库设置改成无改动时删除。 */
export function WorktreeAsk() {
  const now = asking.value;
  const [auto, setAuto] = useState(false);
  if (!now) return null;
  const { made, status } = now;
  const commits = status.commits ?? 0;
  const line = commits === 0 ? t("无新提交") : status.pushed ? tf("{n} 个提交 · 已推送", { n: commits }) : tf("{n} 个提交 · 未推送", { n: commits });
  const settle = async () => {
    const host = core();
    if (!auto || !host) return;
    const stored = (JSON.parse(host.worktree_form(made.repo)) as { setup: object }).setup;
    const ops = JSON.parse(host.worktree_save(made.repo, JSON.stringify({ ...stored, after: "clean" }), true)) as unknown[];
    if (ops.length > 0) await attempt(() => call("state.apply", { ops }));
  };
  const close = () => {
    asking.value = null;
    setAuto(false);
  };
  const keep = () => {
    close();
    void settle();
  };
  const remove = () => {
    close();
    void settle();
    call("worktree.remove", { repo: made.repo, path: made.path }).catch((err) => fail(tf("删除工作树失败：{err}", { err: reason(err) })));
  };
  return (
    <Dialog title={t("删除工作树？")} width={480} onClose={keep}>
      <div class="wta">
        <div>{tf("将删除工作树 {path}，保留分支 {branch}。", { path: made.path, branch: made.branch })}</div>
        <div class="wta-card">
          <div>{line}</div>
          <div class="mut">{t("无未提交的改动")}</div>
        </div>
        <button class="pchk" role="checkbox" aria-checked={auto} onClick={() => setAuto(!auto)}>
          <span class={`pchk-b ${auto ? "on" : ""}`}>{auto && <Icon name="check" />}</span>
          {t("以后无改动时自动删除")}
        </button>
      </div>
      <div class="dbtns">
        <button class="btn" onClick={keep}>
          {t("保留|工作树")}
        </button>
        <button class="btn pri" onClick={remove}>
          {t("删除")}
        </button>
      </div>
    </Dialog>
  );
}
