// 看改动时，主机上的插件能预览的文件比两版的预览（`fs.preview.diff`）：表格比格子，别的比转出来的文字。比较在
// 主机上做，这里只画。二进制的只有这一面；本来就是文字的和普通的改动来回切。
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { compared_layout, image_mime } from "./core/fr_web";
import { openerOf, type OpenedBy, type PreviewData, type PreviewLayout, type Shown } from "./filesState";
import { DiffBody, SplitToggle } from "./GitDiff";
import { FindBar, FindToggle, type Find } from "./GitFind";
import type { End } from "./GitFileDiff";
import type { DiffView, FileView } from "./gitState";
import { copy, Grid, isNumber, oneLine, type At, type GridCell, type GridColumn, type GridHandle, type GridLine } from "./Grid";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { markdownFile } from "./md";
import { askFind, MAX_HITS, PreviewView, useSearch } from "./PreviewView";
import { connection, generation, tick } from "./state";
import { reason, type MenuEntry } from "./ui";
import "./previewDiff.css";

/** 比哪两版（核心 `preview_diff::Ask`）。 */
export interface Ask {
  repo: string;
  path: string;
  old_path?: string;
  from?: End;
  to: End;
  merge_base?: boolean;
}

type Change = "changed" | "added" | "removed";

interface Version {
  state?: "shown" | "missing" | "failed";
  why?: string;
  format?: PreviewData["format"];
  note?: string;
}

type CellDiff = string | [string, string];

interface RowDiff {
  state?: Change;
  old?: number;
  new?: number;
  cells: CellDiff[];
}

interface SheetDiff {
  name?: string;
  was?: string;
  state?: Change;
  head?: boolean;
  cols: { old?: number; new?: number }[];
  rows: RowDiff[];
}

/** 核心 `preview_diff::Compared`。 */
interface Compared {
  old: Version;
  new: Version;
  same?: boolean;
  /** 显示的没有差别、文件本身却不一样的，写这一句 */
  said?: string;
  only?: PreviewData;
  sheets?: SheetDiff[];
}

interface SheetLayout {
  summary: string;
  count: number;
  spots: [number, number | null][];
  bands: { from: number; to: number; fold: boolean }[];
  columns: { old: string; new: string; state?: Change; widest: string; pair: [string, string] }[];
  note: string;
}

/** crates/fr-web 的 files.rs `ComparedLayout`。 */
interface Layout {
  sheets: SheetLayout[];
  only?: PreviewLayout;
  text?: DiffView;
}

interface Got {
  key: string;
  data: Compared | null;
  layout: Layout | null;
  error: string | null;
}

/** 改动卡片的两面：普通的改动、两版预览的对比。没有插件能预览的没有（null）。 */
export interface Face {
  /** 看的是预览的对比 */
  on: boolean;
  /** 两面都能看：有切换 */
  both: boolean;
  /** 比的是表格：有自己的工具栏 */
  grid: boolean;
  /** 两面各叫什么 */
  names: [string, string];
  /** 转出来的文字比的，照普通的改动画 */
  text: FileView | null;
  got: Got | null;
  pick: (on: boolean) => void;
  retry: () => void;
  /** 卡片上的按键（Ctrl+F）先交给它 */
  keys: { current: (() => boolean) | null };
}

const SIDES = "kuai.git.diffSide";
const ONLY = "kuai.git.diffOnly";

/** 哪些后缀转出来是表格：切换的两个字照它写。转过一次就知道，没转过的先照常见的。 */
const grids = new Map<string, boolean>([
  ["csv", true],
  ["tsv", true],
]);

function saved(): Record<string, boolean> {
  try {
    return JSON.parse(localStorage.getItem(SIDES) ?? "{}") as Record<string, boolean>;
  } catch {
    return {};
  }
}

/** 两版里有一版由插件预览的（Kuai 自己能对比的图片不算）。 */
function previewed(path: string, old?: string): OpenedBy | null {
  void tick.value;
  if (image_mime(path)) return null;
  return [path, old].filter((one): one is string => !!one).map(openerOf).find((by) => by.kind === "preview") ?? null;
}

/** 先看哪一面：上次切到的；没切过的，Markdown 看源文件，别的看预览。 */
function previewFirst(by: OpenedBy): boolean {
  return saved()[by.extension] ?? !/^(md|markdown|mdx)$/.test(by.extension);
}

/** 点了直接看预览的对比，不滚到补丁里（提交详情的文件列表用）。 */
export function opensPreview(path: string, old: string | undefined, binary: boolean): boolean {
  const by = previewed(path, old);
  return !!by && (binary || previewFirst(by));
}

/** 能不能看预览的对比。 */
export function canPreview(path: string, old?: string): boolean {
  return !!previewed(path, old);
}

/** 两面各叫什么：预览的，文字的。 */
export function facesOf(path: string, old?: string): [string, string] {
  return grids.get(previewed(path, old)?.extension ?? "") ? [t("表格"), t("文字")] : [t("预览"), t("源文件")];
}

/**
 * 一张改动卡片的两面。`file`：读来的改动，还没读来的是 null；`version` 变了重新比（内容可能换了）；`asPreview`：
 * 不管上次看的哪一面，先看预览。
 */
export function useFace(ask: Ask | null, file: FileView | null | undefined, version: unknown, asPreview = false): Face | null {
  const by = ask && previewed(ask.path, ask.old_path);
  const [chosen, setChosen] = useState<boolean | null>(asPreview || null);
  const [got, setGot] = useState<Got | null>(null);
  const [turn, setTurn] = useState(0);
  const keys = useRef<(() => boolean) | null>(null);
  const binary = !!file?.binary;
  const on = !!by && (binary || (chosen ?? previewFirst(by)));
  // 谁转的也算：换了插件重新比
  const key = JSON.stringify([ask, by?.key]);
  const path = useRef(ask?.path);
  if (path.current !== ask?.path) {
    path.current = ask?.path;
    if (chosen !== null) setChosen(null);
  }
  useEffect(() => {
    const live = connection();
    if (!on || !live) return;
    let gone = false;
    live.call<Compared>("fs.preview.diff", ask!).then(
      (data) => {
        if (gone) return;
        const layout = JSON.parse(compared_layout(JSON.stringify(data))) as Layout;
        const format = (data.new.format ?? data.old.format) as string | undefined;
        if (format && by) grids.set(by.extension, format === "sheets");
        setGot({ key, data, layout, error: null });
      },
      (err) => !gone && setGot({ key, data: null, layout: null, error: tf("读取改动失败：{err}", { err: reason(err) }) }),
    );
    return () => {
      gone = true;
    };
  }, [on, key, version, turn, generation.value]);
  if (!by) return null;
  const now = got?.key === key ? got : null;
  const text = now?.layout?.text?.files[0];
  return {
    on,
    both: !!file && !binary,
    grid: grids.get(by.extension) ?? false,
    names: facesOf(ask!.path, ask!.old_path),
    // 照格式着色
    text: text ? { ...text, path: now?.data?.new.format === "markdown" ? "text.md" : "text" } : null,
    got: now,
    pick: (next) => {
      setChosen(next);
      localStorage.setItem(SIDES, JSON.stringify({ ...saved(), [by.extension]: next }));
    },
    retry: () => {
      setGot(null);
      setTurn((old) => old + 1);
    },
    keys,
  };
}

/** 切换两面的那一对按钮；只有一面的没有。 */
function Sides(props: { face: Face }) {
  const { face } = props;
  if (!face.both) return null;
  return (
    <div class="seg">
      <button class={face.on ? "on" : ""} aria-pressed={face.on} onClick={() => face.pick(true)}>
        {face.names[0]}
      </button>
      <button class={face.on ? "" : "on"} aria-pressed={!face.on} onClick={() => face.pick(false)}>
        {face.names[1]}
      </button>
    </div>
  );
}

/** 卡片头下面那一条：看普通的改动时只有切换。 */
export function FaceBar(props: { face: Face }) {
  if (!props.face.both) return null;
  return (
    <div class="pd-bar">
      <Sides face={props.face} />
    </div>
  );
}

const lines = (parts: (string | undefined)[]) => [...new Set(parts.filter(Boolean))].join(" · ");

/** 预览的对比：卡片头下面的全部。`find` 是转出来的文字比的那种用的（卡片头上的搜索）。 */
export function PreviewDiff(props: { face: Face; path: string; split: boolean; wanted: boolean; toggleSplit: () => void; strip: ComponentChildren; find: Find; loading?: string }) {
  const { face, split, find } = props;
  const got = face.got;
  if (!got) {
    return (
      <>
        <FaceBar face={face} />
        <div class="dview">
          <div class="dnote">{props.loading ?? t("正在读取…")}</div>
        </div>
      </>
    );
  }
  const { data, layout } = got;
  if (!data || !layout) return <Trouble face={face} text={got.error ?? ""} />;
  if (data.same) {
    const sheets = (data.new.format ?? data.old.format) === "sheets";
    return (
      <>
        <FaceBar face={face} />
        <div class="pd-none">{data.said || (sheets ? t("单元格内容无变化") : t("文字内容无变化"))}</div>
      </>
    );
  }
  if (data.sheets?.length) return <SheetPane {...props} data={data} layout={layout} sheets={data.sheets} />;
  if (data.only && layout.only) return <OnePane face={face} path={props.path} data={data} only={data.only} layout={layout.only} />;
  if (face.text) {
    return (
      <>
        <div class="pd-bar">
          <Sides face={face} />
          {!face.both && <span class="pd-said">{t("转换后的文字")}</span>}
          <span class="sp" />
          <Said text={lines([data.old.note, data.new.note])} />
        </div>
        <FindBar find={find} />
        {props.strip}
        <div class={`dview ${split ? "split" : ""}`}>
          <DiffBody file={face.text} split={split} find={find.marks} />
        </div>
      </>
    );
  }
  // 两版都转不了
  return <Trouble face={face} text={tf("无法预览此文件：{reason}", { reason: lines([data.old.why, data.new.why]) })} />;
}

/** 工具栏右边那句：放不下的停上去看全文。 */
function Said(props: { text: string }) {
  if (!props.text) return null;
  return (
    <span class="pd-said pd-size" title={props.text}>
      {props.text}
    </span>
  );
}

function Trouble(props: { face: Face; text: string }) {
  return (
    <>
      <FaceBar face={props.face} />
      <div class="dview">
        <div class="dnote bad pd-bad">
          <span>{props.text}</span>
          <button class="btn sm" onClick={props.face.retry}>
            {t("重试")}
          </button>
        </div>
      </div>
    </>
  );
}

/** 只有一版能看的：新增、删除的文件，另一版转不了的。照看文件的画。 */
function OnePane(props: { face: Face; path: string; data: Compared; only: PreviewData; layout: PreviewLayout }) {
  const { face, data, only, layout } = props;
  const [sheet, setSheet] = useState(0);
  const at = sheet < (only.sheets?.length ?? 0) ? sheet : 0;
  const shown = useMemo<Shown>(() => ({ data: only, layout, sheet: at }), [only, layout, at]);
  const sheets = only.format === "sheets";
  const failed = data.old.state === "failed" || data.new.state === "failed";
  const said = failed
    ? data.old.state === "failed"
      ? tf("旧版无法转换：{why}", { why: data.old.why ?? "" })
      : tf("新版无法转换：{why}", { why: data.new.why ?? "" })
    : data.new.state === "missing"
      ? sheets
        ? t("已删除的表格")
        : t("已删除的文件")
      : sheets
        ? t("新增的表格")
        : t("新增的文件");
  const findable = sheets || only.format === "markdown";
  const find = () => askFind(shown);
  face.keys.current = find;
  return (
    <>
      <div class="pd-bar">
        <Sides face={face} />
        <span class={`pd-said ${failed ? "bad" : ""}`} title={said}>
          {said}
        </span>
        {failed && (
          <button class="btn sm" onClick={face.retry}>
            {t("重试")}
          </button>
        )}
        <span class="sp" />
        <Said text={lines([layout.sheets[at]?.note, layout.note])} />
        {findable && (
          <button class="ib" title={t("在改动中搜索（Ctrl+F）")} onClick={find}>
            <Icon name="search" />
          </button>
        )}
      </div>
      <PreviewView
        path={props.path}
        shown={shown}
        onSheet={setSheet}
        rendered={(text, box) => (
          <div class="mdv">
            <div
              class="md"
              ref={box}
              dangerouslySetInnerHTML={{ __html: markdownFile(text) }}
              onClick={(event) => {
                // 指向仓库里的链接在这里打不开
                const href = (event.target as HTMLElement).closest("a")?.getAttribute("href") ?? "";
                if (!/^[a-z][a-z0-9+.-]*:|^\/\//i.test(href)) event.preventDefault();
              }}
            />
          </div>
        )}
      />
    </>
  );
}

// ---------- 表格 ----------

/** 画的一行：第几行；或折起来的一段。 */
type Line = { row: number } | { from: number; to: number };

/** 选中的一格，照数据里的第几行、第几列记：折起、展开以后还是它。 */
interface Spot {
  row: number;
  col: number;
}

const both = (cell: CellDiff | undefined): [string, string] => (Array.isArray(cell) ? cell : [cell ?? "", cell ?? ""]);

function SheetPane(props: {
  face: Face;
  split: boolean;
  wanted: boolean;
  toggleSplit: () => void;
  strip: ComponentChildren;
  data: Compared;
  layout: Layout;
  sheets: SheetDiff[];
}) {
  const { face, data, layout, sheets } = props;
  // 哪一张照名字记：重新比了以后还是它。先看头一张有改动的
  const [name, setName] = useState<string | null>(null);
  const named = sheets.findIndex((one) => (one.name ?? "") === name);
  const at = named >= 0 ? named : Math.max(0, sheets.findIndex((one, index) => one.state !== undefined && (layout.sheets[index].count > 0 || !!one.was || one.state !== "changed")));
  const sheet = sheets[at];
  const made = layout.sheets[at];
  const id = sheet.name ?? "";
  const whole = sheet.state === "added" || sheet.state === "removed";
  const split = props.split && !whole;

  const [only, setOnly] = useState(localStorage.getItem(ONLY) === "1");
  const chooseOnly = (next: boolean) => {
    setOnly(next);
    localStorage.setItem(ONLY, next ? "1" : "");
  };
  const [opened, setOpened] = useState<Set<string>>(new Set());
  const list = useMemo<Line[]>(() => {
    if (!only || whole) return sheet.rows.map((_, row) => ({ row }));
    return made.bands.flatMap((band): Line[] =>
      band.fold && !opened.has(`${id}:${band.from}`)
        ? [{ from: band.from, to: band.to }]
        : sheet.rows.slice(band.from, band.to).map((_, index) => ({ row: band.from + index })),
    );
  }, [sheet, made, only, opened]);
  /** 数据里的一行画在第几行 */
  const lineOf = useMemo(() => {
    const out = new Int32Array(sheet.rows.length);
    list.forEach((one, line) => ("row" in one ? (out[one.row] = line) : out.fill(line, one.from, one.to)));
    return (row: number) => out[row] ?? 0;
  }, [list]);

  const [spot, setSpot] = useState<Spot | null>(null);
  const picked = spot && spot.row < sheet.rows.length && spot.col < sheet.cols.length ? spot : null;
  const cell = useMemo<At | null>(() => picked && { line: lineOf(picked.row), col: picked.col }, [picked, lineOf]);
  const boxes = [useRef<GridHandle>(null), useRef<GridHandle>(null)];
  /** 跳过去：换了一张表、展开了一段的，等画好再滚 */
  const [jump, setJump] = useState<{ spot: Spot | null } | null>(null);
  useEffect(() => {
    if (!jump) return;
    for (const box of boxes) {
      if (jump.spot) box.current?.reveal({ line: lineOf(jump.spot.row), col: jump.spot.col }, true);
      else box.current?.scrollTo(0, 0);
    }
  }, [jump]);
  // 换成并排、只看改动，选中的那格还在眼前
  useEffect(() => {
    if (picked) setJump({ spot: picked });
  }, [split, only]);
  const reach = (to: Spot | null) => {
    if (to) {
      const band = made.bands.find((one) => one.fold && to.row >= one.from && to.row < one.to);
      if (only && band) setOpened((old) => new Set(old).add(`${id}:${band.from}`));
    }
    setSpot(to);
    setJump({ spot: to });
  };

  const find = useSearch<Spot>(
    null,
    sheets.length > 1 ? t("仅查找此工作表") : "",
    (needle, matchCase) => {
      const want = matchCase ? needle : needle.toLowerCase();
      const out: Spot[] = [];
      for (let row = 0; row < sheet.rows.length; row++) {
        for (let col = 0; col < sheet.rows[row].cells.length; col++) {
          if (!both(sheet.rows[row].cells[col]).some((text) => (matchCase ? text : text.toLowerCase()).includes(want))) continue;
          out.push({ row, col });
          if (out.length >= MAX_HITS) return out;
        }
      }
      return out;
    },
    [sheet],
    () => boxes[0].current?.focus(),
  );
  const hits = useMemo(() => new Set(find.hits.map((hit) => `${hit.row}:${hit.col}`)), [find.hits]);
  const found = find.pos !== null ? find.hits[find.pos] : undefined;
  useEffect(() => {
    if (found) reach(found);
  }, [find.turn, find.hits]);
  face.keys.current = () => {
    find.show();
    return true;
  };

  /** 每张表停几处：整张新增、删除的算一处，不选哪一格 */
  const stops = (index: number): (Spot | null)[] => {
    const state = sheets[index].state;
    if (state === "added" || state === "removed") return [null];
    return layout.sheets[index].spots.map(([row, col]) => ({ row, col: col ?? 0 }));
  };
  const go = (by: 1 | -1) => {
    const here = stops(at);
    let next: number;
    if (whole) next = by;
    else if (!picked) next = by > 0 ? 0 : here.length - 1;
    else {
      const now = here.findIndex((one) => one?.row === picked.row && one.col === picked.col);
      const after = here.findIndex((one) => one && (one.row > picked.row || (one.row === picked.row && one.col > picked.col)));
      if (now >= 0) next = now + by;
      else next = by > 0 ? (after < 0 ? here.length : after) : (after < 0 ? here.length : after) - 1;
    }
    if (next >= 0 && next < here.length) return reach(here[next]);
    // 走完这一张，接着下一张有改动的
    for (let step = 1; step <= sheets.length; step++) {
      const index = (((at + by * step) % sheets.length) + sheets.length) % sheets.length;
      const there = stops(index);
      if (there.length === 0) continue;
      const to = there[by > 0 ? 0 : there.length - 1];
      if (index !== at) setName(sheets[index].name ?? "");
      setSpot(to);
      setJump({ spot: to });
      return;
    }
  };

  const columns = useMemo(() => {
    const of = (half: Half): GridColumn[] =>
      made.columns.map((column) => ({
        name: half === "old" ? column.old : half === "new" ? column.new : column.new || column.old,
        fit: half || !column.pair[0] ? [column.widest] : [column.widest, column.pair],
        class: half && !column[half] ? "pd-blank" : "",
      }));
    return { "": of(""), old: of("old"), new: of("new") };
  }, [made]);
  const nums = useMemo(() => {
    const most = (side: "old" | "new") => sheet.rows.reduce((max, row) => Math.max(max, row[side] ?? 0), 0);
    return { old: most("old"), new: most("new") };
  }, [sheet]);

  const line =
    (half: Half) =>
    (index: number): GridLine => {
      const one = list[index];
      if (!("row" in one)) {
        return { fold: tf("{n} 行未改动", { n: one.to - one.from }), open: () => setOpened((old) => new Set(old).add(`${id}:${one.from}`)) };
      }
      const row = sheet.rows[one.row];
      const ghost = !!half && !row[half];
      return {
        nums: half ? [row[half] ?? ""] : whole ? [row.old ?? row.new ?? ""] : [row.old ?? "", row.new ?? ""],
        class: ghost ? "pd-blank" : whole || !row.state || row.state === "changed" ? "" : row.state === "added" ? "pd-add" : "pd-del",
        cell: (col) => {
          if (ghost) return { text: "" };
          const made = drawCell(row.cells[col], half);
          const mark = found?.row === one.row && found.col === col ? "now" : hits.has(`${one.row}:${col}`) ? "hit" : "";
          return mark ? { ...made, class: mark } : made;
        },
      };
    };
  const grid = (half: Half, box: 0 | 1) => (
    <Grid
      key={half}
      of={id}
      handle={boxes[box]}
      columns={columns[half]}
      nums={half ? [Math.max(nums.old, nums.new)] : whole ? [Math.max(nums.old, nums.new)] : [nums.old, nums.new]}
      count={list.length}
      fixed={sheet.head ? 1 : 0}
      tail={made.note}
      none={made.note || t("此工作表为空")}
      picked={cell}
      onPick={(next) => {
        const to = next && list[next.line];
        setSpot(to ? { row: "row" in to ? to.row : to.from, col: next.col } : null);
      }}
      line={line(half)}
      onScroll={half ? (top, left) => boxes[1 - box].current?.scrollTo(top, left) : undefined}
    />
  );
  const said = made.summary || (whole ? "" : t("无改动"));
  return (
    <>
      <div class="pd-bar">
        <Sides face={face} />
        {whole ? (
          <span class="pd-said">{sheet.state === "added" ? t("新增的工作表") : t("已删除的工作表")}</span>
        ) : (
          <div class="seg">
            <button class={only ? "" : "on"} aria-pressed={!only} onClick={() => chooseOnly(false)}>
              {t("全部")}
            </button>
            <button class={only ? "on" : ""} aria-pressed={only} onClick={() => chooseOnly(true)}>
              {t("仅改动")}
            </button>
          </div>
        )}
        <span class="sp" />
        <Said text={lines([said, data.old.note, data.new.note])} />
        <FindToggle find={find as unknown as Find} />
        <button class="ib" title={t("上一处改动")} onClick={() => go(-1)}>
          <Icon name="up" />
        </button>
        <button class="ib" title={t("下一处改动")} onClick={() => go(1)}>
          <Icon name="dn" />
        </button>
        <SplitToggle split={props.wanted} toggle={props.toggleSplit} />
      </div>
      {!whole && props.strip}
      <FindBar find={find} />
      {split ? (
        <div class="pd-two">
          {grid("old", 0)}
          {grid("new", 1)}
        </div>
      ) : (
        grid("", 0)
      )}
      {picked && "row" in list[lineOf(picked.row)] && <Values sheet={sheet} made={made} spot={picked} whole={whole} />}
      {(sheets.length > 1 || id) && (
        <div class="sg-tabs" role="tablist">
          {sheets.map((one, index) => {
            const { count, summary } = layout.sheets[index];
            const chip = one.state === "added" ? t("新增") : one.state === "removed" ? t("已删除") : count || "";
            return (
              <button
                key={one.name ?? index}
                role="tab"
                aria-selected={index === at}
                class={index === at ? "on" : ""}
                title={lines([one.name, summary])}
                onClick={() => {
                  setName(one.name ?? "");
                  setSpot(null);
                }}
              >
                <span>{one.name}</span>
                {chip !== "" && <span class={`tn ${one.state ?? ""}`}>{chip}</span>}
              </button>
            );
          })}
        </div>
      )}
    </>
  );
}

type Half = "" | "old" | "new";

/** 一格怎么画：合在一起时旧值划掉、新值跟着；并排时各画各的。 */
function drawCell(cell: CellDiff | undefined, half: Half): GridCell {
  const [old, now] = both(cell);
  if (!Array.isArray(cell) || old === now) return { text: now };
  const items: MenuEntry[] = [
    { text: t("复制新值"), icon: "copy", disabled: !now, run: () => copy(now) },
    { text: t("复制旧值"), icon: "copy", disabled: !old, run: () => copy(old) },
  ];
  if (half) {
    const text = half === "old" ? old : now;
    return { text, class: text ? `pd-${half}` : "", menu: items };
  }
  return {
    text: now || old,
    number: isNumber(old || now) && isNumber(now || old),
    title: `${oneLine(old) || t("空")} → ${oneLine(now) || t("空")}`,
    class: old && now ? "pd-mod" : now ? "pd-new" : "pd-old",
    node: (
      <>
        {old && <del>{oneLine(old)}</del>}
        {now && <ins>{oneLine(now)}</ins>}
      </>
    ),
    menu: items,
  };
}

/** 选中的那一格：在哪，旧值、新值的全文。 */
function Values(props: { sheet: SheetDiff; made: SheetLayout; spot: Spot; whole: boolean }) {
  const { sheet, made, spot } = props;
  const row = sheet.rows[spot.row];
  const column = made.columns[spot.col];
  const [old, now] = both(row.cells[spot.col]);
  const kind = props.whole
    ? ""
    : row.state === "added"
      ? t("新增的行")
      : row.state === "removed"
        ? t("删除的行")
        : column.state === "added"
          ? t("新增的列")
          : column.state === "removed"
            ? t("删除的列")
            : "";
  const gone = row.state === "removed" || column.state === "removed";
  return (
    <div class="pd-cell">
      <code>{`${column.new || column.old}${row.new ?? row.old ?? ""}`}</code>
      {kind && <span class={gone ? "minus" : "plus"}>{kind}</span>}
      {old === now || kind ? (
        <span class="v" title={now || old}>
          {oneLine(now || old)}
        </span>
      ) : (
        <>
          <del title={old}>{oneLine(old) || t("空")}</del>
          <Icon name="arrowR" />
          <ins title={now}>{oneLine(now) || t("空")}</ins>
        </>
      )}
    </div>
  );
}
