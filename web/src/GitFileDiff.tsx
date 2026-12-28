// 一个文件的改动（提交详情、比较、文件历史共用）：文本看补丁；图片（SVG 除外）看新旧两张图，并排、滑动、叠加三种
// 看法（同电脑版 fr-git/src/repo/image_diff.rs）；主机上的插件能预览的，比两版的预览（PreviewDiff.tsx）。
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { Diff, image_limit, image_mime, ws_note } from "./core/fr_web";
import { readAll, sizeText } from "./filesState";
import { ChangeNav, DiffBody, FileName, KindMark, onlyRenamed, PlusMinus, SplitToggle, statusLetter, useFitSplit, useSplit } from "./GitDiff";
import { FindBar, FindToggle, useFind, type Find } from "./GitFind";
import { diffWhole, diffWs, toggleDiffWhole, toggleDiffWs, WHOLE_FILE, type DiffView, type FileView } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Note } from "./lay";
import { FaceBar, PreviewDiff, useFace, type Face } from "./PreviewDiff";
import { connection, generation } from "./state";
import { Into, reason } from "./ui";

/** 改了的一个文件（`repo.diff.files` 的一项）。 */
export interface Changed {
  path: string;
  old_path?: string;
  status: string;
  added?: number;
  removed?: number;
  /** 未跟踪的（比较时一端是本地修改才有，git 不列，从工作区状态补上） */
  untracked?: boolean;
}

/** diff 的一端（`repo.diff`）。 */
export type End = { commit: string } | "index" | "worktree" | "empty";

/** 改动从哪比到哪：`from` 不给时同主机的默认（提交比它的父提交）。 */
export interface DiffEnds {
  from?: End;
  to: End;
  merge_base?: boolean;
  disk?: boolean;
}

/** 图片的一边从哪读：提交里的、暂存区的、工作区的；没有这一边是 null。 */
export type Source = { rev: string } | { index: true } | { worktree: true } | null;

/** 照两端推出图片两边从哪读。`base` 是旧的一端实际比的提交（从共同祖先比较时是共同祖先；提交详情是父提交）。 */
export function sidesOf(ends: DiffEnds, file: Changed, base?: string): { old: Source; new: Source } {
  const of = (end: End | undefined): Source =>
    end === undefined ? (base ? { rev: base } : null) : end === "index" ? { index: true } : end === "worktree" ? { worktree: true } : end === "empty" ? null : { rev: end.commit };
  return {
    old: file.status === "added" || file.status === "untracked" ? null : of(ends.from),
    new: file.status === "deleted" ? null : of(ends.to),
  };
}

/** 两个开关：忽略空白、显示整个文件。和「本地修改」共用（同电脑版：一个仓库标签页里三处改动一起变）。 */
export function DiffOptions() {
  return (
    <>
      <button class={`ib ${diffWs.value ? "on" : ""}`} aria-pressed={diffWs.value} title={t("忽略空白")} onClick={toggleDiffWs}>
        <Icon name="pilcrow" />
      </button>
      <button class={`ib ${diffWhole.value ? "on" : ""}`} aria-pressed={diffWhole.value} title={t("显示整个文件")} onClick={toggleDiffWhole}>
        <Icon name="unfold" />
      </button>
    </>
  );
}

/** 单看一个文件的改动：标题（返回、名字、增删几行、改动的种类）和右边的工具，下面补丁、图片或预览的对比。 */
export function FileDiffCard(props: {
  repo: string;
  ends: DiffEnds;
  file: Changed;
  /** 图片两边从哪读（给了才按图片看） */
  sides?: { old: Source; new: Source };
  /** 读的时候写什么（「正在读取 abc123 的改动…」） */
  loading?: string;
  /** 插件能预览的：不管上次看的哪一面，先看预览 */
  asPreview?: boolean;
  back?: { title: string; run: () => void };
  onMenu?: (event: MouseEvent) => void;
  /** 工具画到哪里去；没给就在标题右边 */
  host?: HTMLElement | null;
  /** 别处的 Ctrl+F 也交给这里 */
  finder?: { current: ((event: KeyboardEvent) => void) | null };
}) {
  const { repo, ends, file } = props;
  const [wanted, toggleSplit] = useSplit();
  const image = props.sides ? image_mime(file.path) : "";
  const [shown, setShown] = useState<{ key: string; view: DiffView["files"][number] | null; error: string | null } | null>(null);
  const key = JSON.stringify([repo, ends, file.path, file.old_path, diffWs.value, diffWhole.value]);
  useEffect(() => {
    if (image) return;
    const live = connection();
    if (!live) return;
    let gone = false;
    const params = {
      repo,
      ...ends,
      paths: [file.path, ...(file.old_path ? [file.old_path] : [])],
      ...(diffWs.value ? { ignore_ws: true } : {}),
      ...(diffWhole.value ? { context: WHOLE_FILE } : {}),
    };
    live.fetch("repo.diff", params).then(
      (got) => {
        if (gone) return;
        const core = new Diff(JSON.stringify(params), JSON.stringify(got.result), got.payload);
        const view = JSON.parse(core.view()) as DiffView;
        core.free();
        setShown({ key, view: view.files[0] ?? null, error: null });
      },
      (err) => !gone && setShown({ key, view: null, error: tf("读取改动失败：{err}", { err: reason(err) }) }),
    );
    return () => {
      gone = true;
    };
  }, [key, image, generation.value]);
  const current = shown?.key === key ? shown : null;
  const { from, to, merge_base } = ends;
  const face = useFace(image ? null : { repo, path: file.path, old_path: file.old_path, from, to, merge_base }, current?.view, 0, props.asPreview);
  const viewed = face?.on ? face : null;
  const sheets = !!viewed?.grid;
  const [split, fit, strip] = useFitSplit(wanted, sheets ? t("改动区过窄，暂用合并显示。") : undefined);
  const find = useFind(viewed ? viewed.text : current?.view);
  const plain = useWsNote(repo, ends, file, !image && !viewed && diffWs.value);
  // 看文字的补丁：普通的，或转出来的文字比的
  const lines = !image && (!viewed || !!viewed.text);
  const keys = image ? undefined : (event: KeyboardEvent) => cardKeys(event, viewed, find);
  if (props.finder) props.finder.current = keys ?? null;
  const tools = lines && (
    <>
      <ChangeNav />
      <FindToggle find={find} />
      {!viewed && <DiffOptions />}
      <SplitToggle split={wanted} toggle={toggleSplit} />
    </>
  );
  return (
    <div class="dcard" ref={fit} tabIndex={-1} onKeyDown={keys}>
      <div class="ly-bar">
        <div class="ly-barn" onContextMenu={props.onMenu}>
          {props.back && (
            <button class="ib" title={props.back.title} onClick={props.back.run}>
              <Icon name="arrowL" />
            </button>
          )}
          <FileName path={file.path} oldPath={file.old_path} />
          <PlusMinus added={viewed ? viewed.text?.added : file.added} removed={viewed ? viewed.text?.removed : file.removed} />
          <KindMark letter={statusLetter(file.status)} />
        </div>
        {props.host === undefined ? tools && <div class="ly-bart">{tools}</div> : <Into host={props.host}>{tools}</Into>}
      </div>
      {!viewed && face && <FaceBar face={face} />}
      {!image && !viewed && (
        <>
          <FindBar find={find} />
          {strip}
          {plain && current && !current.error && <WsNote plain={plain} shown={current.view} />}
        </>
      )}
      {image && props.sides ? (
        <ImageDiff repo={repo} path={file.path} oldPath={file.old_path ?? file.path} sides={props.sides} mime={image} />
      ) : viewed ? (
        <PreviewDiff face={viewed} path={file.path} split={split} wanted={wanted} toggleSplit={toggleSplit} strip={strip} find={find} loading={props.loading} />
      ) : (
        <div class={`dview ${split ? "split" : ""}`}>
          {!current?.view ? (
            <Note
              text={!current ? (props.loading ?? t("正在读取…")) : (current.error ?? (diffWs.value ? t("忽略空白后无差异") : t("两端没有差异。")))}
              bad={!!current?.error}
            />
          ) : onlyRenamed(current.view) ? (
            <Note text={t("已重命名，内容没有变化")} />
          ) : (
            <DiffBody file={current.view} split={split} find={find.marks} />
          )}
        </div>
      )}
    </div>
  );
}

/** 改动卡片上的 Ctrl+F：看预览的对比时先交给它。 */
export function cardKeys(event: KeyboardEvent, viewed: Face | null, find: Find): void {
  const wants = (event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "f";
  if (viewed && !viewed.text) {
    if (!wants || !viewed.keys.current?.()) return;
    event.preventDefault();
    event.stopPropagation();
  } else find.keys?.(event);
}

// ---------- 忽略空白 ----------

/** 一份改动（`repo.diff` 的参数）不忽略空白时增加、删除了几行。 */
export async function plainCounts(params: Record<string, unknown>): Promise<[number, number] | null> {
  const live = connection();
  if (!live) return null;
  const ask = { ...params };
  delete ask.ignore_ws;
  try {
    const got = await live.fetch("repo.diff", ask);
    const core = new Diff(JSON.stringify(ask), JSON.stringify(got.result), got.payload);
    const view = JSON.parse(core.view()) as DiffView;
    core.free();
    return counts(view.files);
  } catch {
    return null;
  }
}

function counts(files: FileView[]): [number, number] {
  return files.reduce<[number, number]>(([added, removed], one) => [added + one.added, removed + one.removed], [0, 0]);
}

/** 忽略空白时另读一份不忽略的，算少显示了几行（同电脑版 `read_patch`）。 */
function useWsNote(repo: string, ends: DiffEnds, file: Changed, on: boolean): [number, number] | null {
  const [plain, setPlain] = useState<{ key: string; got: [number, number] | null } | null>(null);
  const key = JSON.stringify([repo, ends, file.path, file.old_path, diffWhole.value]);
  useEffect(() => {
    if (!on) return;
    let gone = false;
    const params = {
      repo,
      ...ends,
      paths: [file.path, ...(file.old_path ? [file.old_path] : [])],
      ...(diffWhole.value ? { context: WHOLE_FILE } : {}),
    };
    void plainCounts(params).then((got) => !gone && setPlain({ key, got }));
    return () => {
      gone = true;
    };
  }, [key, on]);
  return on && plain?.key === key ? plain.got : null;
}

/** 改动上面那句：忽略空白以后少显示了几行。 */
export function WsNote(props: { plain: [number, number]; shown: FileView | FileView[] | null }) {
  const [added, removed] = counts(props.shown ? ([] as FileView[]).concat(props.shown) : []);
  return (
    <div class="dstrip">
      <Icon name="info" />
      <span class="tx">{ws_note(Math.max(0, props.plain[0] - added), Math.max(0, props.plain[1] - removed))}</span>
    </div>
  );
}

// ---------- 图片对比 ----------

interface Picture {
  url: string;
  bytes: number;
  width?: number;
  height?: number;
  /** 太大没读 */
  big?: boolean;
  error?: string;
}

/** 读一边的图片；超过上限只回大小。 */
async function loadPicture(repo: string, path: string, source: Source, mime: string): Promise<Picture | null> {
  const live = connection();
  if (!live || !source) return null;
  const limit = image_limit();
  try {
    let bytes: Uint8Array;
    let size: number;
    if ("worktree" in source) {
      const stat = await live.call<{ size: number }>("fs.stat", { repo, path });
      size = stat.size;
      if (size > limit) return { url: "", bytes: size, big: true };
      bytes = await readAll(repo, path, size);
    } else {
      const got = await live.fetch("repo.blob.get", {
        repo,
        path,
        ...("rev" in source ? { rev: source.rev } : {}),
        stage: 0,
        filters: true,
        max_bytes: limit,
      });
      const result = got.result as { size: number; truncated?: boolean };
      size = result.size;
      if (result.truncated) return { url: "", bytes: size, big: true };
      bytes = got.payload;
    }
    return { url: URL.createObjectURL(new Blob([bytes as BlobPart], { type: mime })), bytes: size };
  } catch (err) {
    return { url: "", bytes: 0, error: tf("读取图片失败：{err}", { err: reason(err) }) };
  }
}

type Mode = "side" | "slide" | "fade";
const MODE = "kuai.git.imageMode";

function ImageDiff(props: { repo: string; path: string; oldPath: string; sides: { old: Source; new: Source }; mime: string }) {
  const { repo, path, oldPath, sides, mime } = props;
  const [pics, setPics] = useState<{ old: Picture | null; new: Picture | null } | null>(null);
  const [mode, setMode] = useState<Mode>((localStorage.getItem(MODE) as Mode) || "side");
  /** 滑动的分界线、叠加的透明度，共用一个滑块：0 全是旧的，100 全是新的 */
  const [ratio, setRatio] = useState(50);
  const key = JSON.stringify([repo, path, oldPath, sides]);
  useEffect(() => {
    let gone = false;
    setPics(null);
    let made: Picture[] = [];
    void Promise.all([loadPicture(repo, oldPath, sides.old, mime), loadPicture(repo, path, sides.new, mime)]).then(([old, fresh]) => {
      made = [old, fresh].filter((one): one is Picture => !!one);
      if (gone) made.forEach((one) => one.url && URL.revokeObjectURL(one.url));
      else setPics({ old, new: fresh });
    });
    return () => {
      gone = true;
      made.forEach((one) => one.url && URL.revokeObjectURL(one.url));
    };
  }, [key]);
  const pick = (next: Mode) => {
    localStorage.setItem(MODE, next);
    setMode(next);
  };
  if (!pics) return <Note text={t("正在读取图片…")} />;
  const { old, new: fresh } = pics;
  const failed = old?.error ?? fresh?.error;
  const size = (pic: Picture | null) =>
    pic && !pic.error ? (pic.big && !pic.bytes ? tf("超过 {limit}", { limit: sizeText(image_limit()) }) : pic.width ? `${pic.width} × ${pic.height} · ${sizeText(pic.bytes)}` : sizeText(pic.bytes)) : null;
  const [was, is] = [size(old), size(fresh)];
  const info = was && is ? (was === is ? tf("同为 {size}", { size: was }) : `${was}  →  ${is}`) : was ? tf("旧：{size}", { size: was }) : is ? tf("新：{size}", { size: is }) : "";
  const measure = (which: "old" | "new") => (event: Event) => {
    const img = event.currentTarget as HTMLImageElement;
    setPics((now) => (now && now[which] ? { ...now, [which]: { ...now[which]!, width: img.naturalWidth, height: img.naturalHeight } } : now));
  };
  const broken = (which: "old" | "new") => () =>
    setPics((now) => (now && now[which] ? { ...now, [which]: { ...now[which]!, url: "", error: t("不是图片文件") } } : now));
  const framed = (pic: Picture, which: "old" | "new", label: string) => (
    <figure class="imgf">
      {pic.big ? (
        <p>{tf("图片超过 {limit}，无法显示", { limit: sizeText(image_limit()) })}</p>
      ) : (
        <div>
          <img src={pic.url} alt="" onLoad={measure(which)} onError={broken(which)} />
        </div>
      )}
      <figcaption>{label}</figcaption>
    </figure>
  );
  const both = !!old?.url && !!fresh?.url;
  const modes: [Mode, string, string][] = [
    ["side", t("并排"), t("左侧旧图，右侧新图")],
    ["slide", t("滑动"), t("分界线左侧旧图，右侧新图")],
    ["fade", t("叠加"), t("拖动滑块调整透明度")],
  ];
  return (
    <div class="imgd">
      <div class="imgd-bar">
        <span class="tx" title={info}>
          {info}
        </span>
        {both && (
          <div class="seg">
            {modes.map(([one, label, tip]) => (
              <button key={one} class={mode === one ? "on" : ""} aria-pressed={mode === one} title={tip} onClick={() => pick(one)}>
                {label}
              </button>
            ))}
          </div>
        )}
      </div>
      {failed ? (
        <Note text={failed} bad />
      ) : !old && !fresh ? (
        <Note text={t("暂无图片")} />
      ) : both && mode !== "side" ? (
        <Stacked old={old} fresh={fresh} mode={mode} ratio={ratio} setRatio={setRatio} onLoad={measure} onError={broken} />
      ) : (
        <div class="imgd-side">
          {old && framed(old, "old", fresh ? t("旧") : t("已删除的图片"))}
          {fresh && framed(fresh, "new", old ? t("新") : t("新增的图片"))}
        </div>
      )}
    </div>
  );
}

/** 滑动、叠加：两张图叠在同一个框里，下面一个滑块。框按两张里大的那张定，放不下就等比缩小；两张用同一个比例，大小
 *  不一样时看得出来。 */
function Stacked(props: {
  old: Picture;
  fresh: Picture;
  mode: Mode;
  ratio: number;
  setRatio: (to: number) => void;
  onLoad: (which: "old" | "new") => (event: Event) => void;
  onError: (which: "old" | "new") => () => void;
}) {
  const { old, fresh, ratio } = props;
  const [[roomW, roomH], setRoom] = useState([0, 0]);
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = box.current!;
    const measure = () => setRoom([el.clientWidth, el.clientHeight]);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, []);
  const [oldW, oldH, newW, newH] = [old.width ?? 640, old.height ?? 420, fresh.width ?? 640, fresh.height ?? 420];
  const [width, height] = [Math.max(oldW, newW, 1), Math.max(oldH, newH, 1)];
  const scale = Math.min(Math.max(roomW - 48, 80) / width, Math.max(roomH - 96, 60) / height, 1);
  const [boxW, boxH] = [Math.round(width * scale), Math.round(height * scale)];
  const slide = props.mode === "slide";
  return (
    <div class="imgd-room" ref={box}>
      <div class="imgd-box" style={{ width: `${boxW}px`, height: `${boxH}px` }}>
        <div>
          <img src={fresh.url} alt="" style={{ width: `${newW * scale}px`, height: `${newH * scale}px` }} onLoad={props.onLoad("new")} onError={props.onError("new")} />
        </div>
        <div class={slide ? "cut" : ""} style={slide ? { clipPath: `inset(0 ${100 - ratio}% 0 0)` } : { opacity: 1 - ratio / 100 }}>
          <img src={old.url} alt="" style={{ width: `${oldW * scale}px`, height: `${oldH * scale}px` }} onLoad={props.onLoad("old")} onError={props.onError("old")} />
        </div>
        {slide && <i style={{ left: `${ratio}%` }} />}
      </div>
      <label class="imgd-range">
        {t("旧")}
        <input
          type="range"
          min={0}
          max={100}
          value={ratio}
          style={{ width: `${Math.min(320, Math.max(160, boxW))}px` }}
          aria-label={slide ? t("分界线") : t("透明度")}
          onInput={(event) => props.setRatio(Number(event.currentTarget.value))}
        />
        {t("新")}
      </label>
    </div>
  );
}

/** 文件清单里的一行（同电脑版 small_row）：文件名、增删几行、改动的种类。`depth`：按目录排时是第几层。 */
export function FileRow(props: { file: Changed; on: boolean; onClick: () => void; onMenu?: (event: MouseEvent) => void; depth?: number | null }) {
  const { file } = props;
  const tree = props.depth !== null && props.depth !== undefined;
  return (
    <div class={`ftrow ${props.on ? "on" : ""}`} style={{ paddingLeft: `${tree ? 32 + props.depth! * 14 : 12}px` }} onClick={props.onClick} onContextMenu={props.onMenu}>
      <FileName path={file.path} oldPath={file.old_path} bare={tree} />
      <PlusMinus added={file.added} removed={file.removed} />
      <KindMark letter={statusLetter(file.status)} />
    </div>
  );
}

/** 列表太长时少画一些：滚动到哪画到哪。 */
export function useVisible(count: number, row: number): [(el: HTMLElement | null) => void, number, number] {
  const box = useRef<HTMLElement | null>(null);
  const [range, setRange] = useState<[number, number]>([0, 80]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const update = () => {
      const first = Math.max(0, Math.floor(el.scrollTop / row) - 20);
      setRange([first, Math.min(count, first + Math.ceil(el.clientHeight / row) + 40)]);
    };
    update();
    el.addEventListener("scroll", update);
    return () => el.removeEventListener("scroll", update);
  }, [count, row]);
  return [(el) => (box.current = el), range[0], range[1]];
}
