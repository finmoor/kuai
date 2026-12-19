// 活动记录的对话框（同电脑版 fr-git/src/repo/activity.rs 的 ActivityPanel）：逐条时间、命令、结果、用时，点开看输出。
import { useState } from "preact/hooks";
import { activity, activityOpen, elapsedText } from "./gitActivity";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Dialog } from "./ui";

function clockOf(at: number): string {
  return new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}

export function ActivityDialog() {
  const now = activityOpen.value;
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const [seeded, setSeeded] = useState<string | null>(null);
  if (!now) return null;
  const entries = activity.value[now.repo] ?? [];
  // 「查看输出」进来的：那次操作的几条先展开
  const key = `${now.repo}:${now.op ?? ""}`;
  if (seeded !== key) {
    setSeeded(key);
    setOpen(new Set(entries.filter((one) => one.op === now.op).map((one) => one.key)));
  }
  const close = () => {
    activityOpen.value = null;
    setSeeded(null);
  };
  const toggle = (key: string) =>
    setOpen((old) => {
      const next = new Set(old);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  return (
    <Dialog title={t("活动记录")} onClose={close} width={760}>
      {entries.length === 0 ? (
        <div class="act-none">{t("暂无记录")}</div>
      ) : (
        <div class="act-list">
          {entries.map((entry) => {
            const shown = open.has(entry.key);
            const state =
              entry.state === "running"
                ? t("正在执行…")
                : entry.state === "cancelled"
                  ? t("已取消")
                  : entry.state === "failed"
                    ? entry.ms !== undefined
                      ? tf("失败 · {elapsed}", { elapsed: elapsedText(entry.ms) })
                      : t("失败")
                    : entry.ms !== undefined
                      ? elapsedText(entry.ms)
                      : "";
            return (
              <div key={entry.key} class={`act-row ${entry.state}`}>
                <button class="act-head" onClick={() => toggle(entry.key)}>
                  <Icon name={shown ? "down" : "right"} class="cv" />
                  {entry.state === "running" ? (
                    <i class="spin" />
                  ) : (
                    <Icon name={entry.state === "done" ? "circleCheck" : entry.state === "failed" ? "circleX" : "slash"} class="st" />
                  )}
                  <span class="act-at">{clockOf(entry.at)}</span>
                  <span class="act-label">{entry.label}</span>
                  <span class="act-cmd" title={entry.command}>
                    {entry.command}
                  </span>
                  <span class="act-state">{state}</span>
                </button>
                {shown && (
                  <div class="act-out">
                    <div class="act-full">{entry.command}</div>
                    <pre>{entry.output || t("（无输出）")}</pre>
                    <div>
                      <button class="btn" onClick={() => void navigator.clipboard?.writeText(`${entry.command}\n${entry.output}`)}>
                        {t("复制命令和输出")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
      <div class="act-foot">
        <span>{t("仅记录此浏览器中修改仓库或联网的命令，刷新页面后清空。")}</span>
        <button class="btn ghost" onClick={close}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}
