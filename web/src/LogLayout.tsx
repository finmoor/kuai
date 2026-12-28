// 提交列表在上、选中的提交在下（同电脑版 history/pane.rs 的 render_panes）：中间的横条拖着调，拖到头是详情占满（上面剩一条提交）或
// 收起（下面剩一条详情）。手机宽一次只看一样。所有提交、文件历史、找回提交共用。
import type { ComponentChildren } from "preact";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { type PaneRow, splitMessage, useCommit } from "./CommitPane";
import { detailHeight, dragTo, RATIO } from "./commitSplit";
import type { Changed } from "./GitFileDiff";
import { detailMode, logRatio, saveLogRatio } from "./gitLayout";
import { when } from "./gitTime";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, narrow } from "./state";

export interface LogLayout {
  /** 挂到整页上，量它多宽 */
  ref: (el: HTMLElement | null) => void;
  main: number;
}

export function useLogLayout(): LogLayout {
  const [main, setMain] = useState(0);
  const watch = useRef<ResizeObserver | null>(null);
  const ref = useCallback((el: HTMLElement | null) => {
    watch.current?.disconnect();
    if (!el) return;
    setMain(el.clientWidth);
    watch.current = new ResizeObserver(() => setMain(el.clientWidth));
    watch.current.observe(el);
  }, []);
  useEffect(() => () => watch.current?.disconnect(), []);
  return { ref, main };
}

/** 收成一条时写什么。 */
export interface Brief {
  repo: string;
  /** 选着的提交；没选、多选时没有 */
  row?: PaneRow;
  /** 没有提交可写时的一句 */
  text: string;
  /** 文件历史：只算这个路径；`older`：下面还有更早的提交 */
  focus?: string;
  older?: boolean;
}

interface PageProps {
  at: LogLayout;
  class?: string;
  /** 列表上面那一行（下面可以跟说明条） */
  bar: ComponentChildren;
  list: ComponentChildren;
  pane: ComponentChildren;
  /** 手机宽：看着详情 */
  picked: boolean;
  brief: Brief;
  /** 详情收起时单独留着的一段（找回提交：它是怎么来的） */
  lead?: ComponentChildren;
  /** 上一个、下一个提交；到头了是 null */
  step: (by: -1 | 1) => (() => void) | null;
  /** 列表的按键：详情占满时提交条接着用 */
  keys: (event: KeyboardEvent) => void;
  /** 把选中的那行露出来 */
  reveal: () => void;
}

export function LogPage(props: PageProps) {
  const phone = narrow.value;
  return (
    <div class={`lgp ${phone && props.picked ? "one" : ""} ${props.class ?? ""}`} ref={props.at.ref}>
      {props.bar}
      {phone ? (
        <div class="lg-body">
          <div class="lg-list">{props.list}</div>
          {props.picked && <div class="lg-pane">{props.pane}</div>}
        </div>
      ) : (
        <Halves {...props} />
      )}
    </div>
  );
}

/** 上下两半。 */
function Halves(props: PageProps) {
  const mode = detailMode.value;
  const [high, setHigh] = useState(0);
  const area = useRef<HTMLDivElement | null>(null);
  const watch = useRef<ResizeObserver | null>(null);
  const [dragging, setDragging] = useState(false);
  const attach = useCallback((el: HTMLDivElement | null) => {
    area.current = el;
    watch.current?.disconnect();
    if (!el) return;
    setHigh(el.clientHeight);
    watch.current = new ResizeObserver(() => setHigh(el.clientHeight));
    watch.current.observe(el);
  }, []);
  useEffect(() => () => watch.current?.disconnect(), []);
  // 换了摆法：选中的那行露出来，焦点跟着到列表或提交条
  const was = useRef(mode);
  const strip = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (was.current === mode) return;
    was.current = mode;
    if (mode !== "max") props.reveal();
    const to = mode === "max" ? strip.current : area.current?.querySelector<HTMLElement>(".lg-rows");
    to?.focus({ preventScroll: true });
  }, [mode]);

  const drag = (event: PointerEvent) => {
    const box = area.current;
    if (event.button !== 0 || !box) return;
    event.preventDefault();
    const bar = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const grab = event.clientY - (bar.top + bar.height / 2);
    const start = logRatio.value;
    // 把手可能拖没了（占满、收起），在整个窗口上收
    const move = (e: PointerEvent) => {
      const to = dragTo(e.clientY - box.getBoundingClientRect().top, box.clientHeight, start, grab);
      logRatio.value = to.ratio;
      detailMode.value = to.mode;
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.body.classList.remove("sashing-y");
      setDragging(false);
      saveLogRatio(logRatio.value);
      if (detailMode.value === "half") props.reveal();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
    document.body.classList.add("sashing-y");
    setDragging(true);
  };
  const half = () => (detailMode.value = "half");
  const tall = detailHeight(high, logRatio.value);
  return (
    <div class={`lg-area ${mode}`} ref={attach}>
      {mode === "max" && <CommitStrip key="strip" box={strip} brief={props.brief} step={props.step} keys={props.keys} open={half} />}
      <div key="list" class="lg-list">
        {props.list}
      </div>
      {mode === "half" && (
        <div key="grip" class={`lg-grip ${dragging ? "on" : ""}`} title={t("拖动调整，双击各占一半")} onPointerDown={drag} onDblClick={() => saveLogRatio(RATIO)} />
      )}
      {mode === "min" && props.lead && (
        <section key="lead" class="ly-sheet lg-lead">
          {props.lead}
        </section>
      )}
      {/* 拖到收起还没松手：先藏着，拖回来接着看 */}
      {(mode !== "min" || dragging) && (
        <div key="pane" class="lg-low" style={mode === "half" && high ? { flex: `0 0 ${tall}px` } : undefined}>
          {props.pane}
        </div>
      )}
      {mode === "min" && <DetailStrip key="brief" brief={props.brief} open={half} />}
    </div>
  );
}

/** 写提交的标题、作者：列表里没写全的（贮藏、从别处点过来的、找回提交的），读到了再写。 */
function useBrief(brief: Brief): { title: string; author: string; time: number } {
  const { row, repo } = brief;
  const got = useCommit(repo, row && !row.author ? row.id : undefined);
  if (!row) return { title: brief.text, author: "", time: 0 };
  return { title: row.subject || (got ? splitMessage(got.message)[0] : row.id.slice(0, 8)), author: got?.author ?? row.author, time: got?.author_time ?? row.time };
}

/** 详情占满时上面的一条：看的是哪个提交，上一个、下一个。 */
function CommitStrip(props: { box: { current: HTMLDivElement | null }; brief: Brief; step: PageProps["step"]; keys: (event: KeyboardEvent) => void; open: () => void }) {
  const { title, author, time } = useBrief(props.brief);
  const button = (by: -1 | 1, icon: string, text: string) => {
    const run = props.step(by);
    return (
      <button
        class="ib"
        title={text}
        disabled={!run}
        onClick={(event) => {
          event.stopPropagation();
          run?.();
        }}
      >
        <Icon name={icon} />
      </button>
    );
  };
  return (
    <div class="lg-strip top" ref={props.box} tabIndex={0} onClick={props.open} onKeyDown={props.keys}>
      {props.brief.row && <i class="ring" />}
      <span class={props.brief.row ? "tx" : "tx mu"} title={title}>
        {title}
      </span>
      {author && <span class="mu">{author}</span>}
      {!!time && <span class="mu">{when(time)}</span>}
      <span class="sp" />
      {button(-1, "up", t("上一个提交"))}
      {button(1, "dn", t("下一个提交"))}
    </div>
  );
}

/** 详情收起时下面的一条：看的是哪个提交，改了几个文件。 */
function DetailStrip(props: { brief: Brief; open: () => void }) {
  const { title } = useBrief(props.brief);
  const n = useChangeCount(props.brief);
  return (
    <div class="lg-strip" onClick={props.open}>
      <span class={props.brief.row ? "tx" : "tx mu"} title={title}>
        {title}
      </span>
      {n !== null && <span class="mu">{n === 0 ? t("没有内容改动") : tf("改动 {n} 个文件", { n })}</span>}
      <span class="sp" />
      <button class="ib" title={t("展开详情")}>
        <Icon name="panelBottomOpen" />
      </button>
    </div>
  );
}

/** 选着的提交改了几个文件，只读清单。文件历史照 [`useCommitChanges`] 的规矩：按路径取不到、是改名那个提交时算全部。 */
function useChangeCount(brief: Brief): number | null {
  const { repo, row, focus, older } = brief;
  const id = row?.id;
  const [got, setGot] = useState<{ id: string; n: number } | null>(null);
  useEffect(() => {
    const live = connection();
    if (!live || !id) return;
    let gone = false;
    const read = async (paths: string[]) => (await live.call<{ items: Changed[] }>("repo.diff.files", { repo, to: { commit: id }, paths })).items;
    void (async () => {
      let files = await read(focus ? [focus] : []);
      if (focus && (files.length === 0 || (older && files.every((one) => one.status === "added")))) files = await read([]);
      if (!gone) setGot({ id, n: files.length });
    })().catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [repo, id, focus, older]);
  return got && got.id === id ? got.n : null;
}
