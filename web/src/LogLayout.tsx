// 提交列表和选中的提交怎么摆（同电脑版 render_history）：左右排，右边窄于 780 时上下排，手机宽一次只看一样；详情能
// 收起。所有提交、文件历史、找回提交共用。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import { LOG_LIST_LOW, LOG_LIST_MIN, LOG_PANE_MIN, LOG_STACK_BELOW, logDetailHeight, logWidth, saveLogDetailHeight, saveLogWidth } from "./gitLayout";
import { Icon } from "./icons";
import { t } from "./i18n";
import { narrow } from "./state";
import { Sash } from "./ui";

const KEY = "kuai.git.detail";
const open = signal(localStorage.getItem(KEY) !== "0");

export interface LogLayout {
  /** 挂到整页上，量它多大 */
  ref: (el: HTMLElement | null) => void;
  /** 整页多宽 */
  main: number;
  high: number;
  stacked: boolean;
  /** 列表占满整页（上下排、收起了详情） */
  alone: boolean;
  /** 列表多宽 */
  list: number;
  /** 说明少露几行 */
  compact: boolean;
}

export function useLogLayout(): LogLayout {
  const [[main, high], setSize] = useState<[number, number]>([0, 0]);
  const watch = useRef<ResizeObserver | null>(null);
  const ref = useCallback((el: HTMLElement | null) => {
    watch.current?.disconnect();
    watch.current = null;
    if (!el) return;
    setSize([el.clientWidth, el.clientHeight]);
    watch.current = new ResizeObserver(() => setSize([el.clientWidth, el.clientHeight]));
    watch.current.observe(el);
  }, []);
  useEffect(() => () => watch.current?.disconnect(), []);
  const stacked = main < LOG_STACK_BELOW;
  const alone = stacked || !open.value;
  return { ref, main, high, stacked, alone, list: alone ? main : logWidth(main), compact: (stacked && !narrow.value) || window.innerHeight < 620 };
}

/** 收起、展开详情。 */
export function PaneToggle(props: { at: LogLayout }) {
  if (narrow.value) return null;
  const shown = open.value;
  return (
    <button
      class="ib"
      title={shown ? t("收起详情") : t("展开详情")}
      onClick={() => {
        open.value = !shown;
        localStorage.setItem(KEY, shown ? "0" : "1");
      }}
    >
      <Icon name={props.at.stacked ? (shown ? "panelBottomClose" : "panelBottomOpen") : shown ? "panelRClose" : "panelROpen"} />
    </button>
  );
}

/** 列表上面那一行往下的部分。`bar` 是那一行（下面可以跟说明条）。 */
export function LogPage(props: { at: LogLayout; class?: string; bar: ComponentChildren; list: ComponentChildren; pane: ComponentChildren; picked: boolean }) {
  const { at } = props;
  const phone = narrow.value;
  const shown = phone ? props.picked : open.value;
  const room = at.high - 50;
  const tall = logDetailHeight(room);
  return (
    <div class={`lgp ${phone && props.picked ? "one" : ""} ${props.class ?? ""}`} ref={at.ref}>
      {props.bar}
      <div class={`lg-body ${at.stacked ? "stack" : ""}`}>
        <div class="lg-list" style={shown && !at.stacked ? { flex: `0 0 ${at.list}px` } : undefined}>
          {props.list}
        </div>
        {shown && !phone && at.stacked && (
          <Sash axis="y" invert value={tall} min={100} max={Math.max(100, room - LOG_LIST_LOW)} onChange={saveLogDetailHeight} onReset={() => saveLogDetailHeight(null)} />
        )}
        {shown && !phone && !at.stacked && (
          <Sash axis="x" value={at.list} min={LOG_LIST_MIN} max={Math.max(LOG_LIST_MIN, at.main - LOG_PANE_MIN)} onChange={saveLogWidth} onReset={() => saveLogWidth(null)} />
        )}
        {shown && (
          <div class="lg-pane" style={at.stacked && !phone ? { flex: `0 0 ${tall + 10}px` } : undefined}>
            {props.pane}
          </div>
        )}
      </div>
    </div>
  );
}
