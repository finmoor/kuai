// 底部的输出（同电脑版 output.rs）：正在做、刚做完的那个操作里 git 说了什么，可只看远程说的（`remote:` 开头的行）。
// 点顶栏的进度打开、再点关上；「推送」菜单里能直接看上次推送的。

import { useEffect, useRef, useState } from "preact/hooks";
import { activity, outputOpen, type Activity } from "./gitActivity";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { copyText } from "./ui";

/** 远程说的话：`remote:` 开头的行。 */
function remoteLines(text: string): string[] {
  return text.split("\n").filter((line) => line.trimStart().startsWith("remote:"));
}

function stateText(list: Activity[]): string {
  if (list.some((one) => one.state === "running")) return t("正在执行…");
  if (list.some((one) => one.state === "failed")) return t("失败");
  if (list.some((one) => one.state === "cancelled")) return t("已取消");
  return t("完成");
}

export function OutputPanel(props: { repo: string }) {
  const open = outputOpen.value;
  const [remoteOnly, setRemoteOnly] = useState(false);
  const body = useRef<HTMLPreElement>(null);
  const all = activity.value[props.repo] ?? [];
  const op = open?.op ?? all[0]?.op;
  // 记录是新的在前：倒过来按执行的先后
  const steps = all.filter((one) => one.op === op).reverse();
  const text = remoteOnly
    ? steps.flatMap((one) => remoteLines(one.output)).join("\n")
    : steps.map((one) => [`$ ${one.command}`, one.output].filter(Boolean).join("\n")).join("\n\n");
  // 跟着新输出滚到底：只在原来就看着底部时（往上翻着看的不拉下去，同电脑版）
  const atEnd = useRef(true);
  useEffect(() => {
    const el = body.current;
    if (el && atEnd.current) el.scrollTop = el.scrollHeight;
  }, [text]);
  if (!open || open.repo !== props.repo) return null;
  const empty = steps.length === 0 ? t("暂无输出") : remoteOnly && !text ? t("远程无输出。") : !text ? t("（无输出）") : "";
  return (
    <div class="gout">
      <div class="gout-hd">
        <Icon name="term" />
        <b>{steps.length ? tf("输出 · {label}", { label: steps[0].label }) : t("输出")}</b>
        {steps.length > 0 && <span class={`st ${steps.some((one) => one.state === "failed") ? "bad" : ""}`}>{stateText(steps)}</span>}
        <span class="sp" />
        <span class="seg">
          <button class={remoteOnly ? "" : "on"} onClick={() => setRemoteOnly(false)}>
            {t("全部")}
          </button>
          <button class={remoteOnly ? "on" : ""} onClick={() => setRemoteOnly(true)}>
            {t("仅远程输出")}
          </button>
        </span>
        <button class="ib" title={t("复制输出")} disabled={!text} onClick={() => void copyText(text)}>
          <Icon name="copy" />
        </button>
        <button class="ib" title={t("关闭")} onClick={() => (outputOpen.value = null)}>
          <Icon name="x" />
        </button>
      </div>
      {empty ? <div class="gout-empty">{empty}</div> : <pre ref={body} onScroll={(event) => {
            const el = event.currentTarget;
            atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 4;
          }}>{text}</pre>}
    </div>
  );
}
