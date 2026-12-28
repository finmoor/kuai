// 一个文件的改动：按块列出各行，行内改了的词着重标出。本地修改里能点选几行（Shift 连选、Ctrl 加选、
// 拖着选、双击选整块），只暂存或丢弃这几行；提交详情里是只读的。
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { busy, type FileView, type HunkView, type LineView } from "./gitState";
import { languageOf, paint, type Token } from "./paint";
import { narrow } from "./state";
import { useWidth } from "./ui";
import { canHighlight, useFindMarks, type FindMarks } from "./GitFind";
import { lineKey, NotesAfter, startNote, useFileNotes, type Note } from "./gitNotes";

/** 一份改动一次最多画这么多行，再多的点「显示全部」。 */
const MAX_ROWS = 3000;

/** 改动的种类：一个字母，新增绿、删除红，冲突写成字（同电脑版 kind_mark）。 */
export function KindMark(props: { letter: string }) {
  return props.letter === "!" ? <span class="km w">{t("冲突")}</span> : <span class={`km ${props.letter}`}>{props.letter}</span>;
}

/** 增加、删除了几行；没有的那边不写（同电脑版 plus_minus）。 */
export function PlusMinus(props: { added?: number; removed?: number }) {
  if (!props.added && !props.removed) return null;
  return (
    <span class="pms">
      {!!props.added && <span class="plus">+{props.added}</span>}
      {!!props.removed && <span class="minus">−{props.removed}</span>}
    </span>
  );
}

/** 一行里的文件（同电脑版 file_name）：目录淡，放不下时先省略目录，文件名一直看得全。`bare` 只写文件名（按目录排时）。 */
export function FileName(props: { path: string; oldPath?: string; bare?: boolean }) {
  const path = props.path.replace(/\/$/, "");
  const cut = path.lastIndexOf("/") + 1;
  return (
    <span class="fname" title={props.oldPath ? `${props.oldPath} → ${props.path}` : props.path}>
      {!props.bare && cut > 0 && <span class="d">{path.slice(0, cut)}</span>}
      <span class="f">{path.slice(cut)}</span>
    </span>
  );
}

/** `repo.diff` 里文件的状态写成一个字母。 */
export function statusLetter(status: string): string {
  return (
    { added: "A", deleted: "D", renamed: "R", copied: "C", type_changed: "T", unmerged: "!", modified: "M" }[status] ?? "M"
  );
}

/** 只改了名（或复制了一份），内容没动。 */
export function onlyRenamed(file: FileView): boolean {
  return (file.status === "renamed" || file.status === "copied") && !file.binary && file.hunks.length === 0;
}

/** 各块各行的着色，和 `file.hunks` 一一对着；没着色的行空着。 */
type Painted = (Token[] | undefined)[][];

/** 一份改动最多着色这么多行，后面的不着色。 */
const MAX_PAINTED = 20_000;

/**
 * 给一份改动着色（认得出语言的）。每块里旧的一份（没变的和删掉的）、新的一份（没变的和加上的）各自
 * 连着着色，跨行的注释、字符串才对。改动重读以后先用着上一份的：各行对得上字的照用，不闪。
 */
function usePaint(file: FileView): Painted | null {
  const [painted, setPainted] = useState<Painted | null>(null);
  useEffect(() => {
    const language = languageOf(file.path);
    if (!language) {
      setPainted(null);
      return;
    }
    let gone = false;
    void (async () => {
      const out: Painted = [];
      let budget = MAX_PAINTED;
      for (const hunk of file.hunks) {
        const rows: (Token[] | undefined)[] = new Array(hunk.lines.length);
        out.push(rows);
        if (budget <= 0) continue;
        budget -= hunk.lines.length;
        const olds: number[] = [];
        const news: number[] = [];
        hunk.lines.forEach((line, l) => {
          if (line.k !== "+") olds.push(l);
          if (line.k !== "-") news.push(l);
        });
        const removed = olds.some((l) => hunk.lines[l].k === "-");
        const [before, after] = await Promise.all([
          removed ? paint(language, olds.map((l) => hunk.lines[l].t)) : null,
          paint(language, news.map((l) => hunk.lines[l].t)),
        ]);
        if (gone) return;
        before && olds.forEach((l, at) => hunk.lines[l].k === "-" && (rows[l] = before[at]));
        after && news.forEach((l, at) => (rows[l] = after[at]));
      }
      setPainted(out);
    })();
    return () => {
      gone = true;
    };
  }, [file]);
  return painted;
}

/** 一行的字：照着色分成段，行内改了的几段包起来。 */
function LineText(props: { line: LineView; tokens?: Token[] }) {
  const { t: text, m } = props.line;
  // 上一份改动留下的着色：字对不上的不用
  const fits = props.tokens && props.tokens.reduce((sum, [part]) => sum + part.length, 0) === text.length;
  const tokens: Token[] | undefined = fits && props.tokens!.map(([part]) => part).join("") === text ? props.tokens : undefined;
  const marks = m ?? [];
  if (!tokens && marks.length === 0) return <>{text || " "}</>;
  const parts: ComponentChildren[] = [];
  /** 正在攒的一段着重 */
  let group: ComponentChildren[] | null = null;
  let offset = 0;
  let r = 0;
  for (const [part, kind] of tokens ?? ([[text, ""]] as Token[])) {
    const end = offset + part.length;
    let start = offset;
    while (start < end) {
      while (r < marks.length && marks[r][1] <= start) r += 1;
      const inside = r < marks.length && marks[r][0] <= start;
      const stop = Math.min(end, inside ? marks[r][1] : r < marks.length ? marks[r][0] : end);
      const piece = text.slice(start, stop);
      const node = kind ? <span class={`k-${kind}`}>{piece}</span> : piece;
      if (inside) {
        (group ??= []).push(node);
        if (stop === marks[r][1]) {
          parts.push(<mark>{group}</mark>);
          group = null;
        }
      } else {
        parts.push(node);
      }
      start = stop;
    }
    offset = end;
  }
  if (group) parts.push(<mark>{group}</mark>);
  return <>{parts}</>;
}

export type LineKey = `${number}:${number}`;

export interface DiffActions {
  /** 按块：暂存（未暂存一栏）、取消暂存（已暂存一栏）、丢弃 */
  hunk: (action: "stage" | "unstage" | "discard", hunk: number) => void;
  /** 选中的行 */
  lines: (action: "stage" | "unstage" | "discard", lines: [number, number][]) => void;
}

/**
 * 改动的正文。`area` 给了是本地修改里的（能按块、按行操作）；`split` 是并排显示。
 * `picked` 交回选中了几行改动（文件头上写「已选中 N 行」）。
 */
export function DiffBody(props: {
  file: FileView;
  area?: "unstaged" | "staged";
  split?: boolean;
  actions?: DiffActions;
  onPicked?: (lines: [number, number][]) => void;
  /** 在改动中搜索：标出匹配，停的那处滚过去 */
  find?: FindMarks;
  /** 几个文件叠着显示时，这个文件的第一行在全部行里排第几（搜索的行号接着算） */
  base?: number;
  /** 能写批注（本地修改里上下排着看时） */
  notes?: boolean;
  /** 现在不能按块、按行操作的原因 */
  blocked?: string;
  /** 已经点过「显示其余」；`onAll`：点了 */
  all?: boolean;
  onAll?: () => void;
}) {
  const { file, area, actions, find } = props;
  // 忽略空白时按钮照样在，灰着写原因
  const whole = file.binary || file.combined || file.submodule || file.hunks.length === 0;
  const editable = !!area && !!actions && (file.editable || (!!props.blocked && !whole));
  const [picked, setPicked] = useState<Set<LineKey>>(new Set());
  const [all, setWhole] = useState(!!props.all);
  const showAll = () => {
    setWhole(true);
    props.onAll?.();
  };
  const painted = usePaint(file);
  const noteOn = !!props.notes && !props.split;
  const fileNotes = useFileNotes(file, noteOn);
  const anchor = useRef<number | null>(null);
  const dragging = useRef(false);
  // 各行排成一列（选一段用）
  const flat = useMemo(() => {
    const list: { h: number; l: number; line: LineView }[] = [];
    file.hunks.forEach((hunk, h) => hunk.lines.forEach((line, l) => list.push({ h, l, line })));
    return list;
  }, [file]);
  // 换了一份改动：选中的作废
  useEffect(() => {
    setPicked(new Set());
    anchor.current = null;
  }, [file]);
  useEffect(() => {
    props.onPicked?.(
      [...picked]
        .map((key) => key.split(":").map(Number) as [number, number])
        .filter(([h, l]) => file.hunks[h]?.lines[l]?.k !== " "),
    );
  }, [picked]);
  useEffect(() => {
    const up = () => (dragging.current = false);
    window.addEventListener("mouseup", up);
    return () => window.removeEventListener("mouseup", up);
  }, []);

  const range = (from: number, to: number): LineKey[] => {
    const [low, high] = from <= to ? [from, to] : [to, from];
    return flat.slice(low, high + 1).map((row) => `${row.h}:${row.l}` as LineKey);
  };
  const press = (index: number, event: MouseEvent) => {
    if (!editable || event.button !== 0) return;
    const key = `${flat[index].h}:${flat[index].l}` as LineKey;
    if (event.detail >= 2) {
      // 双击：选整块
      const h = flat[index].h;
      setPicked(new Set(file.hunks[h].lines.map((_, l) => `${h}:${l}` as LineKey)));
      return;
    }
    if (event.shiftKey && anchor.current !== null) {
      const next = event.ctrlKey || event.metaKey ? new Set(picked) : new Set<LineKey>();
      for (const one of range(anchor.current, index)) next.add(one);
      setPicked(next);
    } else if (event.ctrlKey || event.metaKey) {
      const next = new Set(picked);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      setPicked(next);
      anchor.current = index;
    } else {
      // 再点一下唯一选中的那行：取消选中
      setPicked(picked.size === 1 && picked.has(key) ? new Set() : new Set([key]));
      anchor.current = index;
    }
    dragging.current = true;
    event.preventDefault();
    // 拦了按下（拖着选不选中文字），焦点不会自己过来：交给改动卡片（Ctrl+F 在改动里搜）
    (event.currentTarget as HTMLElement | null)?.closest<HTMLElement>(".dcard")?.focus({ preventScroll: true });
  };
  // 行边的「添加批注」：点的那行在选中的里面就批注选中的那一段（同一边的），不然只批注这一行
  const note = (index: number) => {
    const at = flat[index];
    const key = lineKey(at.line);
    if (!key) return;
    const inPicked = picked.has(`${at.h}:${at.l}` as LineKey);
    const span = (inPicked ? flat.filter((row) => picked.has(`${row.h}:${row.l}` as LineKey)) : [at])
      .map((row) => ({ key: lineKey(row.line), text: row.line.t }))
      .filter((row): row is { key: [number, boolean]; text: string } => !!row.key && row.key[1] === key[1]);
    const last = span.reduce((a, b) => (b.key[0] > a.key[0] ? b : a));
    const first = span.reduce((a, b) => (b.key[0] < a.key[0] ? b : a));
    startNote(file.path, first.key, last.key, last.text);
    setPicked(new Set());
  };
  const drag = (index: number) => {
    if (!dragging.current || anchor.current === null) return;
    setPicked(new Set(range(anchor.current, index)));
  };

  // 停的那处在没画出来的行里：全画出来
  const base = props.base ?? 0;
  const hitRow = find && find.pos !== null ? find.hits[find.pos]?.row : undefined;
  useEffect(() => {
    if (hitRow !== undefined && hitRow - base >= MAX_ROWS && hitRow - base < flat.length) showAll();
  }, [hitRow]);
  const box = useRef<HTMLDivElement>(null);
  // 看得见多宽（不算滚动条）：块标题左右滚着看时按它贴住
  useLayoutEffect(() => {
    const el = box.current;
    const view = el?.closest<HTMLElement>(".dview");
    if (!el || !view) return;
    const watch = new ResizeObserver(() => el.style.setProperty("--seen", `${view.clientWidth}px`));
    watch.observe(view);
    return () => watch.disconnect();
  }, [file.omitted]);
  useFindMarks(box, find, `${all}|${painted ? 1 : 0}`, !!props.split);
  // 不支持自定义高亮的浏览器：标出有匹配的行
  const hitRows = useMemo(() => (find && !canHighlight ? new Set(find.hits.map((hit) => hit.row)) : undefined), [find]);

  if (file.omitted) return <div class="dnote">{file.omitted}</div>;
  const notes: string[] = [];
  if (file.combined && area) notes.push(t("存在冲突。若已在外部解决，请点击「标记为已解决」。"));
  else if (file.binary) notes.push(area ? t("二进制文件，仅支持整个文件操作") : t("二进制文件"));
  else if (file.submodule) notes.push(t("子模块"));

  const total = flat.length;
  const shown = all ? total : Math.min(total, MAX_ROWS);
  let index = 0;
  const hunks: ComponentChildren[] = [];
  for (let h = 0; h < file.hunks.length && index < shown; h++) {
    const hunk = file.hunks[h];
    const first = index;
    const rows = hunk.lines.slice(0, shown - index);
    index += rows.length;
    hunks.push(
      <Hunk
        key={h}
        hunk={hunk}
        h={h}
        rows={rows}
        paint={painted?.[h]}
        first={first}
        split={props.split ?? false}
        picked={picked}
        editable={editable}
        area={area}
        actions={actions}
        blocked={props.blocked}
        press={press}
        drag={drag}
        hitRows={hitRows}
        hitRow={hitRow}
        base={base}
        notes={noteOn ? { path: file.path, list: fileNotes, add: note } : undefined}
      />,
    );
  }
  return (
    <div ref={box} class="dlines">
      {file.meta.map((line) => (
        <div key={line} class="dmeta">
          {line}
        </div>
      ))}
      {notes.map((note) => (
        <div key={note} class="dnote">
          {note}
        </div>
      ))}
      {file.hunks.length === 0 && notes.length === 0 && file.meta.length === 0 && (
        <div class="dnote">{t("没有内容改动")}</div>
      )}
      {hunks}
      {shown < total && (
        <button class="dmore" onClick={showAll}>
          {tf("显示其余 {n} 行", { n: total - shown })}
        </button>
      )}
    </div>
  );
}

function Hunk(props: {
  hunk: HunkView;
  h: number;
  rows: LineView[];
  paint?: (Token[] | undefined)[];
  first: number;
  split: boolean;
  picked: Set<LineKey>;
  editable: boolean;
  area?: "unstaged" | "staged";
  actions?: DiffActions;
  blocked?: string;
  press: (index: number, event: MouseEvent) => void;
  drag: (index: number) => void;
  hitRows?: Set<number>;
  hitRow?: number;
  base: number;
  notes?: { path: string; list: Note[]; add: (index: number) => void };
}) {
  const { hunk, h, rows, first, picked, editable, area, actions, notes, blocked } = props;
  const act = area === "staged" ? "unstage" : "stage";
  const idle = !blocked && !busy.value;
  const row = (line: LineView, l: number, side?: "old" | "new") => {
    const key = `${h}:${l}` as LineKey;
    const kind = line.k === "+" ? "ad" : line.k === "-" ? "rm" : "";
    const i = props.base + first + l;
    const hit = props.hitRow === i ? "fnow" : props.hitRows?.has(i) ? "fhit" : "";
    const nk = notes ? lineKey(line) : null;
    const noted = nk && notes!.list.some((note) => !!note.removed === nk[1] && note.line <= nk[0] && nk[0] <= note.end);
    const body = (
      <div
        key={`${side ?? ""}${l}`}
        data-i={i}
        class={`l ${kind} ${picked.has(key) ? "pick" : ""} ${editable ? "can" : ""} ${hit} ${noted ? "noted" : ""}`}
        onMouseDown={(event) => props.press(first + l, event)}
        onMouseEnter={() => props.drag(first + l)}
      >
        {nk && (
          <button
            class="nadd"
            title={t("添加批注")}
            onMouseDown={(event) => {
              event.stopPropagation();
              event.preventDefault();
              notes!.add(first + l);
            }}
          >
            <Icon name="msgPlus" />
          </button>
        )}
        {side !== "new" && <span class="n">{line.o ?? ""}</span>}
        {side !== "old" && <span class="n">{line.n ?? ""}</span>}
        <span class="s">
          <span>{line.k === "+" ? "+" : line.k === "-" ? "−" : ""}</span>
          {editable && idle && line.k !== " " && (
            <button
              title={area === "staged" ? t("取消暂存此行") : t("暂存此行")}
              onMouseDown={(event) => {
                event.stopPropagation();
                event.preventDefault();
                actions?.lines(act, [[h, l]]);
              }}
            >
              <Icon name={area === "staged" ? "min" : "plus"} />
            </button>
          )}
        </span>
        <span class="tx">
          <LineText line={line} tokens={props.paint?.[l]} />
          {line.nonl && <i class="nonl" title={t("文件末尾没有换行")} />}
        </span>
      </div>
    );
    // 在这一行结束的批注、正在写的那一条，排在这一行下面
    return nk ? (
      <>
        {body}
        <NotesAfter path={notes!.path} key_={nk} notes={notes!.list} />
      </>
    ) : (
      body
    );
  };
  return (
    <div class="hunk">
      <div class="hk">
        <span class="rg">
          {hunk.range} {hunk.section}
        </span>
        {editable && area && (
          <span class="acts" title={blocked}>
            {area === "unstaged" && (
              <button class="btn ghost" disabled={!idle} onClick={() => actions?.hunk("discard", h)}>
                {t("丢弃此块…")}
              </button>
            )}
            <button class="btn" disabled={!idle} onClick={() => actions?.hunk(act, h)}>
              {area === "unstaged" ? t("暂存此块") : t("取消暂存此块")}
            </button>
          </span>
        )}
      </div>
      {props.split ? <SplitRows rows={rows} render={row} /> : rows.map((line, l) => row(line, l))}
    </div>
  );
}

/** 并排：旧版在左，新版在右；连着的删除和增加一一对齐，多出来的那边空着。 */
function SplitRows(props: {
  rows: LineView[];
  render: (line: LineView, l: number, side: "old" | "new") => ComponentChildren;
}) {
  const { rows, render } = props;
  const out: ComponentChildren[] = [];
  const blank = (key: string) => <div key={key} class="l blank" />;
  let at = 0;
  while (at < rows.length) {
    if (rows[at].k === " ") {
      out.push(
        <div key={at} class="pair">
          {render(rows[at], at, "old")}
          {render(rows[at], at, "new")}
        </div>,
      );
      at += 1;
      continue;
    }
    let removed = 0;
    while (rows[at + removed]?.k === "-") removed += 1;
    let added = 0;
    while (rows[at + removed + added]?.k === "+") added += 1;
    for (let k = 0; k < Math.max(removed, added); k++) {
      out.push(
        <div key={`${at}:${k}`} class="pair">
          {k < removed ? render(rows[at + k], at + k, "old") : blank("o")}
          {k < added ? render(rows[at + removed + k], at + removed + k, "new") : blank("n")}
        </div>,
      );
    }
    at += removed + added;
  }
  return <>{out}</>;
}

/** 文件头（同电脑版 render_stage_diff 的标题栏）：目录和名字、增删的行数，右边是这一处自己的按钮。 */
export function DiffHead(props: {
  path: string;
  oldPath?: string;
  added?: number;
  removed?: number;
  /** 窄屏一次一栏：回到文件列表 */
  onClose?: () => void;
  /** 挨着行数的（看哪一份的切换） */
  lead?: ComponentChildren;
  children?: ComponentChildren;
}) {
  return (
    <div class="dhd">
      {props.onClose && (
        <button class="ib close" title={t("关闭")} onClick={props.onClose}>
          <Icon name="left" />
        </button>
      )}
      <span class="dhl">
        <FileName path={props.path} oldPath={props.oldPath} />
        <PlusMinus added={props.added} removed={props.removed} />
        {props.lead}
      </span>
      {/* 放不下时按钮另起一行。窄屏一律单独一行：选中行前后头部一样高，下面的行不跟着跳 */}
      <span class="acts">{props.children}</span>
    </div>
  );
}

const SPLIT_KEY = "kuai.git.split";

/** 「并排显示」记在浏览器里，各处共用。 */
export function useSplit(): [boolean, () => void] {
  const [split, setSplit] = useState(localStorage.getItem(SPLIT_KEY) === "1");
  return [
    // 窄屏放不下两栏：一律上下排
    split && !narrow.value,
    () => {
      localStorage.setItem(SPLIT_KEY, split ? "0" : "1");
      setSplit(!split);
    },
  ];
}

/** 并排开着、改动区却不到这么宽（每侧不到一半）：暂以上下排显示（同电脑版 SPLIT_MIN） */
const SPLIT_MIN = 560;

/** 量改动卡片多宽：并排放不下时返回上下排，加一条「改动区过窄，暂用上下排列。」和「仍然并排」
 * （同电脑版 narrow_split_strip）。返回 [实际并排吗, 挂到卡片上的 ref, 那一条]。 */
export function useFitSplit(wanted: boolean, tightText = t("改动区过窄，暂用上下排列。")): [boolean, (el: HTMLElement | null) => void, ComponentChildren] {
  const [width, ref] = useWidth();
  const [forced, setForced] = useState(false);
  const tight = wanted && !forced && !narrow.value && width > 0 && width < SPLIT_MIN;
  const strip = tight ? (
    <div class="dstrip w">
      <Icon name="info" />
      <span class="tx">{tightText}</span>
      <button class="btn xs" onClick={() => setForced(true)}>
        {t("仍然并排")}
      </button>
    </div>
  ) : null;
  return [wanted && !tight, ref, strip];
}

/** 改动正文里一块块改动的开头（连着的增删行算一块；并排时按行对）。 */
function changeStarts(view: HTMLElement): HTMLElement[] {
  const out: HTMLElement[] = [];
  const rows = Array.from(view.querySelectorAll<HTMLElement>(".l, .pair"));
  let inside = false;
  let hunk: Element | null = null;
  for (const row of rows) {
    // 并排的一行（.pair）里的 .l 不单算
    if (row.classList.contains("l") && row.parentElement?.classList.contains("pair")) continue;
    // 不跨块、不跨文件连成一处
    if (row.parentElement !== hunk) inside = false;
    hunk = row.parentElement;
    const changed = row.classList.contains("pair") ? !!row.querySelector(".l.ad, .l.rm") : row.classList.contains("ad") || row.classList.contains("rm");
    if (changed && !inside) out.push(row);
    inside = changed;
  }
  return out;
}

/** 滚到上一块、下一块改动的开头，`round` 时滚到头一块、末一块；画出来的里面没有了、滚不动了是 false。 */
export function stepChange(view: HTMLElement, forward: boolean, round = false): boolean {
  const starts = changeStarts(view);
  const top = view.getBoundingClientRect().top;
  // 现在看到的第一行下面一点：比它靠下的第一块是「下一处」，比它靠上的最后一块是「上一处」
  const at = (el: HTMLElement) => el.getBoundingClientRect().top - top;
  if (!forward) starts.reverse();
  const target = round ? starts[0] : starts.find((el) => (forward ? at(el) > 4 : at(el) < -4));
  const was = view.scrollTop;
  target?.scrollIntoView({ block: "start" });
  return Math.abs(view.scrollTop - was) > 1;
}

/** 上一处、下一处改动，到头绕回（同电脑版提交详情、比较的改动工具条）。`step`：自己走（只画看得见的几个文件时）。 */
export function ChangeNav(props: { step?: (forward: boolean) => void }) {
  const go = (forward: boolean, event: MouseEvent) => {
    if (props.step) return props.step(forward);
    const view = (event.currentTarget as HTMLElement).closest(".dcard, .cdet")?.querySelector<HTMLElement>(".dview");
    if (view && !stepChange(view, forward)) stepChange(view, forward, true);
  };
  return (
    <>
      <button class="ib" title={t("上一处改动")} onClick={(event) => go(false, event)}>
        <Icon name="up" />
      </button>
      <button class="ib" title={t("下一处改动")} onClick={(event) => go(true, event)}>
        <Icon name="dn" />
      </button>
    </>
  );
}

export function SplitToggle(props: { split: boolean; toggle: () => void }) {
  if (narrow.value) return null;
  return (
    <button class={`ib ${props.split ? "on" : ""}`} title={t("并排显示：旧版在左，新版在右")} onClick={props.toggle}>
      <Icon name="cols" />
    </button>
  );
}
