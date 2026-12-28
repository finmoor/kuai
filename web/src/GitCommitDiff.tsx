// 一个提交的全部改动叠着显示（同电脑版 history.rs 的 load_details）：每个文件头上能收起，图片、插件能预览的有「图片」
// 「预览」。文件历史里只取那个路径的改动；按这个路径取不到（改名前的提交）或取出来是新增文件而下面还有更早的提交
// （改名的那个提交）时，取全部改动并说明。

import type { Signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from "preact/hooks";
import { segmentAt, topsOf } from "./commitSplit";
import { Diff, image_mime } from "./core/fr_web";
import { ChangeNav, DiffBody, FileName, onlyRenamed, PlusMinus, SplitToggle, stepChange, useFitSplit, useSplit } from "./GitDiff";
import { DiffOptions, plainCounts, WsNote, type Changed, type DiffEnds } from "./GitFileDiff";
import { FindBar, FindToggle, useFind } from "./GitFind";
import { diffWhole, diffWs, WHOLE_FILE, type DiffView, type FileView } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Note } from "./lay";
import { canPreview, facesOf } from "./PreviewDiff";
import { Still } from "./rows";
import { connection } from "./state";
import { Into, menu, type MenuEntry, reason } from "./ui";

/** 读到的改动；没读好的是 null。 */
export interface CommitChanges {
  key: string;
  files: FileView[];
  error: string | null;
  /** 改成取全部改动的原因 */
  whole: string;
  /** 不忽略空白时增加、删除了几行 */
  plain: [number, number] | null;
}

/** 读一个提交的改动；换了怎么看（忽略空白、整个文件），新的读到以前先用着旧的。`file`：文件历史，只看这个路径；
 *  `older`：下面还有更早的提交。 */
export function useCommitChanges(repo: string, commit: string, file: string | undefined, older: boolean): CommitChanges | null {
  const [loaded, setLoaded] = useState<CommitChanges | null>(null);
  const key = JSON.stringify([repo, commit, file, diffWs.value, diffWhole.value]);
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    const ask = (paths: string[]) => ({
      repo,
      to: { commit } as DiffEnds["to"],
      paths,
      ...(diffWs.value ? { ignore_ws: true } : {}),
      ...(diffWhole.value ? { context: WHOLE_FILE } : {}),
    });
    const read = async (params: Record<string, unknown>) => {
      const got = await live.fetch("repo.diff", params);
      const core = new Diff(JSON.stringify(params), JSON.stringify(got.result), got.payload);
      const view = JSON.parse(core.view()) as DiffView;
      core.free();
      return view;
    };
    void (async () => {
      try {
        let params: Record<string, unknown> = ask(file ? [file] : []);
        let view = await read(params);
        let whole = "";
        if (file) {
          if (view.files.length === 0) whole = t("此提交中文件名称不同，显示全部改动");
          else if (older && view.files.every((one) => one.status === "added")) whole = t("文件在此提交中重命名，显示全部改动");
          if (whole) {
            params = ask([]);
            view = await read(params);
          }
        }
        if (gone) return;
        setLoaded({ key, files: view.files, error: null, whole, plain: null });
        if (diffWs.value) {
          const plain = await plainCounts(params);
          if (!gone && plain) setLoaded((old) => (old?.key === key ? { ...old, plain } : old));
        }
      } catch (err) {
        if (!gone) setLoaded({ key, files: [], error: tf("读取改动失败：{err}", { err: reason(err) }), whole: "", plain: null });
      }
    })();
    return () => {
      gone = true;
    };
  }, [key, older]);
  return loaded;
}

/** 清单、菜单要的一份。 */
export const changedOf = (file: FileView): Changed => ({
  path: file.path,
  old_path: file.old_path,
  status: file.status,
  ...(file.binary ? {} : { added: file.added, removed: file.removed }),
});

/** 滚到哪个文件：每点一次加一，同一个文件再点也滚过去 */
export interface Reveal {
  path: string;
  turn: number;
}

const sameFile = (file: FileView, path: string) => file.path === path || file.old_path === path;

/** 看得见的上下各多画这么高 */
const SPARE = 800;
/** 没画过的先估：一行、文件头、一块的标题 */
const ROW = 20;

/** 没画出来的一个文件大约多高（画出来以后按量到的）。 */
function guess(file: FileView, shut: boolean, split: boolean): number {
  if (shut) return 35;
  if (file.omitted) return 62;
  const said = file.binary || file.submodule || (file.hunks.length === 0 && file.meta.length === 0) ? 26 : 0;
  let rows = file.meta.length;
  for (const hunk of file.hunks) {
    rows += 1 + hunk.lines.length;
    if (!split) continue;
    // 并排时挨着的删除和增加排在一行
    let [olds, news] = [0, 0];
    for (const line of hunk.lines) {
      if (line.k === "-") olds += 1;
      else if (line.k === "+") news += 1;
      else {
        rows -= Math.min(olds, news);
        olds = news = 0;
      }
    }
    rows -= Math.min(olds, news);
  }
  return 36 + said + Math.min(rows, 3000) * ROW + (rows > 3000 ? 50 : 0);
}

/**
 * 叠着的全部改动，只挂看得见的几个文件。`lead` 是标题行左边的（「改动 N｜全部文件」），`tool` 排在工具最前面，`list`
 * 是工具行下面的文件清单；给了 `host` 时没有标题行，工具画到那里去。
 */
export function CommitDiff(props: {
  changes: CommitChanges;
  reveal: Reveal | null;
  lead?: ComponentChildren;
  tool?: ComponentChildren;
  list?: ComponentChildren;
  host?: HTMLElement | null;
  /** 顶上是哪个文件：滚动时跟着换，重新挂上时回到它那里 */
  at?: Signal<string | null>;
  /** 详情别处的 Ctrl+F 也交给这里 */
  finder?: { current: ((event: KeyboardEvent) => void) | null };
  /** 单独看一个文件：图片、预览的对比 */
  onOpen: (path: string) => void;
  menu: (path: string) => MenuEntry[];
}) {
  const { changes } = props;
  const files = changes.files;
  const [wanted, toggleSplit] = useSplit();
  const [split, fit, strip] = useFitSplit(wanted);
  const find = useFind(files, t("搜索此提交的全部改动"));
  if (props.finder) props.finder.current = find.keys ?? null;
  /** 收起、展开过的；没动过的按默认：只改了名字的收着 */
  const [folds, setFolds] = useState<Record<string, boolean>>(() => (props.reveal && props.reveal.path === props.at?.peek() ? { [props.reveal.path]: false } : {}));
  /** 点过「显示其余」的 */
  const whole = useRef(new Set<string>());
  // 各文件第一行在全部行里排第几（搜索的行号接着算）
  const bases = useMemo(() => {
    const out: number[] = [];
    let sum = 0;
    for (const one of files) {
      out.push(sum);
      sum += one.hunks.reduce((count, hunk) => count + hunk.lines.length, 0);
    }
    return out;
  }, [files]);
  const hitRow = find.marks && find.marks.pos !== null ? find.marks.hits[find.marks.pos].row : -1;
  // 匹配在哪个文件：没有行的文件和后一个从同一行开始，取后面那个
  const hitFile = hitRow < 0 ? -1 : segmentAt([...bases, Infinity], hitRow);
  const shutAt = (index: number) => index !== hitFile && (folds[files[index].path] ?? onlyRenamed(files[index]));

  // ---------- 各文件在哪 ----------
  const view = useRef<HTMLDivElement>(null);
  /** 量到的高：第几个文件，收着的、并排的另算；换了一份改动重来 */
  const sizes = useMemo(() => new Map<string, number>(), [files]);
  /** 第几份改动：换了的全部重新挂 */
  const issue = useRef({ files, n: 0 });
  if (issue.current.files !== files) issue.current = { files, n: issue.current.n + 1 };
  const nameOf = (index: number, shut: boolean) => `${issue.current.n}${split ? "s" : "u"}${index}${shut ? "-" : ""}`;
  /** 量出新的高了；滚到了没画的地方 */
  const [turn, resized] = useReducer((old: number) => old + 1, 0);
  const [, redraw] = useReducer((old: number) => old + 1, 0);
  const guesses = useMemo(() => files.map((one) => guess(one, false, split)), [files, split]);
  const tops = useMemo(
    () =>
      topsOf(
        files.map((one, index) => {
          const shut = shutAt(index);
          return sizes.get(nameOf(index, shut)) ?? (shut ? guess(one, true, split) : guesses[index]);
        }),
      ),
    [guesses, folds, hitFile, turn],
  );
  /** 滚到哪、看得见多高 */
  const seen = useRef({ top: 0, high: 900 });
  /** 顶上是第几个文件、它的顶在视口上面多少；上面的文件量出高来以后照它摆回去 */
  const anchor = useRef({ at: 0, off: 0 });
  /** 点了清单里的一个：到用户自己再滚以前一直停在它那里 */
  const lock = useRef<string | null>(props.at?.peek() ?? null);
  const drawn = useRef<[number, number]>([0, 0]);
  /** 上次摆的是哪一份 */
  const before = useRef(files);
  const range = (): [number, number] =>
    files.length === 0 ? [0, 0] : [segmentAt(tops, seen.current.top - SPARE), segmentAt(tops, seen.current.top + seen.current.high + SPARE) + 1];
  const [first, last] = range();
  drawn.current = [first, last];
  const laid = useRef(tops);
  /** 照现在滚到的地方记住顶上是哪个 */
  const mark = (top: number, at = laid.current) => {
    seen.current.top = top;
    const index = segmentAt(at, top + 1);
    anchor.current = { at: index, off: top - at[index] };
  };
  const scrolled = () => {
    const box = view.current;
    if (!box || files.length === 0 || hidden.current || box.clientHeight === 0) return;
    seen.current.top = box.scrollTop;
    if (lock.current === null) {
      mark(box.scrollTop);
      const path = files[anchor.current.at]?.path;
      if (props.at && path) props.at.value = path;
    }
    const [low, high] = range();
    if (low !== drawn.current[0] || high !== drawn.current[1]) redraw(0);
  };
  const release = () => {
    if (lock.current === null) return;
    lock.current = null;
    if (view.current) mark(view.current.scrollTop);
  };
  const goto = (top: number) => {
    const box = view.current;
    if (!box) return;
    box.scrollTop = top;
    mark(box.scrollTop);
    redraw(0);
  };
  /** 滚到旁边的文件、画出来以后接着走；`round`：到头了绕回来 */
  const stepping = useRef<{ forward: boolean; round: boolean } | null>(null);
  /** 藏着（详情拖到收起还没松手、窄时换成了清单）：那时候量不到、也滚不了，露出来再摆回原处 */
  const hidden = useRef(false);
  // 每次画完：上面的文件高变了就把滚动条补上，看着的不动
  useLayoutEffect(() => {
    const box = view.current;
    if (!box || files.length === 0) return;
    if (box.clientHeight === 0) {
      hidden.current = true;
      return;
    }
    const back = hidden.current;
    hidden.current = false;
    seen.current.high = box.clientHeight;
    const held = lock.current === null ? -1 : files.findIndex((one) => sameFile(one, lock.current!));
    // 换了一份（忽略空白、显示整个文件）：还停在原来那个文件
    const stay = before.current === files ? null : before.current[anchor.current.at]?.path;
    before.current = files;
    if (held >= 0) anchor.current = { at: held, off: 0 };
    else if (stay !== null) anchor.current = { at: Math.max(0, files.findIndex((one) => one.path === stay)), off: 0 };
    // 滚了、还没轮到 scroll 事件的
    else if (!back && Math.abs(box.scrollTop - seen.current.top) > 1) mark(box.scrollTop);
    laid.current = tops;
    const { at, off } = anchor.current;
    const index = Math.min(at, files.length - 1);
    const want = tops[index] + Math.min(off, tops[index + 1] - tops[index]);
    if (Math.abs(box.scrollTop - want) > 0.5) box.scrollTop = want;
    seen.current.top = box.scrollTop;
    if (props.at && props.at.peek() === null) props.at.value = files[index].path;
    const [low, high] = range();
    if (low !== drawn.current[0] || high !== drawn.current[1]) return redraw(0);
    if (stepping.current === null) return;
    const { forward, round } = stepping.current;
    stepping.current = null;
    if (stepChange(box, forward, round)) mark(box.scrollTop);
  });
  useEffect(() => {
    const box = view.current;
    if (!box) return;
    const watch = new ResizeObserver(() => {
      if (box.clientHeight === seen.current.high && !hidden.current) return;
      redraw(0);
    });
    watch.observe(box);
    return () => watch.disconnect();
  }, [files.length === 0]);
  const measured = useRef(sizes);
  measured.current = sizes;
  /** 挂着的各个文件多高 */
  const meter = useMemo(
    () =>
      new ResizeObserver((list) => {
        let changed = false;
        for (const one of list) {
          const el = one.target as HTMLElement;
          const name = el.dataset.name!;
          const high = el.getBoundingClientRect().height;
          if (!high || measured.current.get(name) === high) continue;
          measured.current.set(name, high);
          changed = true;
        }
        if (changed) resized(0);
      }),
    [],
  );
  useEffect(() => () => meter.disconnect(), []);
  const known = useRef(props.reveal);
  useEffect(() => {
    if (!props.reveal || props.reveal === known.current) return;
    known.current = props.reveal;
    const file = files.find((one) => sameFile(one, props.reveal!.path));
    if (!file) return;
    if (folds[file.path] ?? onlyRenamed(file)) setFolds((old) => ({ ...old, [file.path]: false }));
    lock.current = file.path;
    if (props.at) props.at.value = file.path;
    redraw(0);
  }, [props.reveal]);
  // 搜到的那一处在没挂着的文件里：先滚到那个文件，正文挂上以后自己滚到那一行
  useEffect(() => {
    if (!find.marks || hitFile < 0) return;
    release();
    const landed = find.marks.landed.current;
    if (landed?.hits === find.marks.hits && landed.at.startsWith(`${find.marks.turn}|`)) return;
    if (hitFile < drawn.current[0] || hitFile >= drawn.current[1]) goto(tops[hitFile]);
  }, [find.marks]);
  const step = (forward: boolean) => {
    const box = view.current;
    if (!box || hidden.current) return;
    release();
    if (stepChange(box, forward)) return;
    // 挂着的里面没有了：到旁边有改动的文件去找
    const has = (index: number) => !shutAt(index) && files[index].hunks.length > 0;
    let next = forward ? drawn.current[1] : drawn.current[0] - 1;
    const seek = () => {
      while (next >= 0 && next < files.length && !has(next)) next += forward ? 1 : -1;
      return next >= 0 && next < files.length;
    };
    let round = false;
    if (!seek()) {
      round = true;
      next = forward ? 0 : files.length - 1;
      if (!seek()) return;
    }
    stepping.current = { forward, round };
    goto(forward ? tops[next] - 1 : tops[next + 1]);
  };
  const act = useRef<SectionActs>(null!);
  act.current = {
    fold: (path, shut) => setFolds((old) => ({ ...old, [path]: shut })),
    open: props.onOpen,
    menu: props.menu,
    whole: (path) => whole.current.add(path),
  };
  const tools = (
    <>
      {props.tool}
      <ChangeNav step={step} />
      <FindToggle find={find} />
      <DiffOptions />
      <SplitToggle split={wanted} toggle={toggleSplit} />
    </>
  );
  const sections: ComponentChildren[] = [];
  for (let index = first; index < Math.min(last, files.length); index++) {
    const file = files[index];
    const shut = shutAt(index);
    sections.push(
      <Still
        key={nameOf(index, false)}
        by={[file, index, bases[index], split, find.marks, shut, index === files.length - 1]}
        draw={() => (
          <FileSection
            file={file}
            at={index}
            name={nameOf(index, shut)}
            base={bases[index]}
            split={split}
            find={find.marks}
            shut={shut}
            all={whole.current.has(file.path)}
            end={index === files.length - 1}
            meter={meter}
            act={act}
          />
        )}
      />,
    );
  }
  return (
    <div
      class="dcard"
      ref={fit}
      tabIndex={-1}
      onKeyDown={(event) => {
        release();
        find.keys?.(event);
      }}
    >
      {props.host === undefined ? (
        <div class="ly-bar">
          {props.lead}
          <span class="sp" />
          <div class="ly-bart">{tools}</div>
        </div>
      ) : (
        <Into host={props.host}>{tools}</Into>
      )}
      {props.list}
      <FindBar find={find} />
      {changes.whole && <Strip text={changes.whole} />}
      {strip}
      {changes.plain && <WsNote plain={changes.plain} shown={files} />}
      {files.length === 0 ? (
        <Note text={changes.error ?? (diffWs.value ? t("忽略空白后无差异") : t("没有内容改动"))} bad={!!changes.error} />
      ) : (
        <div
          ref={view}
          class={`dview stacked ${split ? "split" : ""}`}
          onScroll={scrolled}
          onWheel={release}
          onTouchMove={release}
          onPointerDown={release}
        >
          <div style={{ paddingTop: `${tops[first]}px`, paddingBottom: `${tops[files.length] - tops[Math.min(last, files.length)]}px` }}>{sections}</div>
        </div>
      )}
    </div>
  );
}

/** 改动上面的一行说明。 */
export function Strip(props: { text: string }) {
  return (
    <div class="dstrip">
      <Icon name="info" />
      <span class="tx">{props.text}</span>
    </div>
  );
}

/** 文件头上写的状态；只是改了内容的不写。 */
function statusText(file: FileView): string {
  if (file.status === "renamed") return file.old_path ? tf("由 {old} 重命名", { old: file.old_path }) : t("已重命名");
  return { added: t("新增"), deleted: t("已删除"), copied: t("已复制"), unmerged: t("有冲突") }[file.status] ?? "";
}

interface SectionActs {
  fold: (path: string, shut: boolean) => void;
  open: (path: string) => void;
  menu: (path: string) => MenuEntry[];
  /** 点了「显示其余」 */
  whole: (path: string) => void;
}

/** 叠着显示的一个文件。 */
function FileSection(props: {
  file: FileView;
  at: number;
  name: string;
  base: number;
  split: boolean;
  find: ReturnType<typeof useFind>["marks"];
  shut: boolean;
  all: boolean;
  end: boolean;
  meter: ResizeObserver;
  act: { current: SectionActs };
}) {
  const { file, meter, act } = props;
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = box.current!;
    meter.observe(el);
    return () => meter.unobserve(el);
  }, []);
  const image = !!image_mime(file.path);
  const open = image ? t("图片") : canPreview(file.path, file.old_path) ? facesOf(file.path, file.old_path)[0] : "";
  const status = statusText(file);
  const items = () => act.current.menu(file.path);
  return (
    <div ref={box} class={`dfile ${props.end ? "end" : ""}`} data-file={props.at} data-name={props.name}>
      <div class="dfh" onContextMenu={(event) => menu(event, items())}>
        <button class="dfold" aria-expanded={!props.shut} aria-label={props.shut ? t("展开") : t("收起")} onClick={() => act.current.fold(file.path, !props.shut)}>
          <Icon name={props.shut ? "right" : "down"} />
        </button>
        <FileName path={file.path} oldPath={file.old_path} />
        <PlusMinus added={file.added} removed={file.removed} />
        {status && <span class="dst">{status}</span>}
        <span class="sp" />
        {open && (
          <button class="btn sm ghost" onClick={() => act.current.open(file.path)}>
            {open}
          </button>
        )}
        <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, items(), { end: true })}>
          <Icon name="more" />
        </button>
      </div>
      {!props.shut && <DiffBody file={file} split={props.split} find={props.find} base={props.base} all={props.all} onAll={() => act.current.whole(file.path)} />}
    </div>
  );
}
