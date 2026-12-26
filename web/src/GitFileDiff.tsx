// 一个文件的改动（提交详情、比较、文件历史共用）：文本看补丁；图片（SVG 除外）看新旧两张图，并排、滑动、叠加三种
// 看法（同电脑版 fr-git/src/repo/image_diff.rs）；主机上的插件能预览的，比两版的预览（PreviewDiff.tsx）。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { Diff, image_limit, image_mime, ws_note } from "./core/fr_web";
import { readAll, sizeText } from "./filesState";
import { ChangeNav, DiffBody, DiffHead, SplitToggle, statusLetter, useFitSplit, useSplit } from "./GitDiff";
import { FindBar, FindToggle, useFind, type Find } from "./GitFind";
import { diffWhole, diffWs, toggleDiffWhole, toggleDiffWs, WHOLE_FILE, type DiffView, type FileView } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FaceBar, PreviewDiff, useFace, type Face } from "./PreviewDiff";
import { connection, generation } from "./state";
import { reason } from "./ui";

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

/** 文件的改动卡片：头部（名字、增删数、并排开关、调用方加的按钮）、下面补丁或图片。 */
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
  onClose?: () => void;
  onMenu?: (event: MouseEvent) => void;
  children?: ComponentChildren;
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
    // 忽略空白、显示整个文件和「本地修改」共用（同电脑版：一个仓库标签页里三处改动一起变）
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
  return (
    <div class="dcard" ref={fit} tabIndex={-1} onKeyDown={image ? undefined : (event) => cardKeys(event, viewed, find)}>
      <div onContextMenu={props.onMenu}>
        <DiffHead
          path={file.path}
          oldPath={file.old_path}
          added={viewed ? viewed.text?.added : file.added}
          removed={viewed ? viewed.text?.removed : file.removed}
          onClose={props.onClose}
        >
          {props.children}
          {lines && (
            <>
              <ChangeNav />
              <FindToggle find={find} />
              {!viewed && (
                <>
                  <button class={`ib ${diffWs.value ? "on" : ""}`} aria-pressed={diffWs.value} title={t("忽略空白")} onClick={toggleDiffWs}>
                    <Icon name="pilcrow" />
                  </button>
                  <button class={`ib ${diffWhole.value ? "on" : ""}`} aria-pressed={diffWhole.value} title={t("显示整个文件")} onClick={toggleDiffWhole}>
                    <Icon name="unfold" />
                  </button>
                </>
              )}
              <SplitToggle split={wanted} toggle={toggleSplit} />
            </>
          )}
        </DiffHead>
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
          {!current && <div class="dnote">{props.loading ?? t("正在读取…")}</div>}
          {current?.error && <div class="dnote bad">{current.error}</div>}
          {current && !current.error && !current.view && <div class="dnote">{diffWs.value ? t("忽略空白后无差异") : t("两端没有差异。")}</div>}
          {current?.view && <DiffBody file={current.view} split={split} find={find.marks} />}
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
  const [cut, setCut] = useState(50);
  const [fade, setFade] = useState(50);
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
  if (!pics) return <div class="dview"><div class="dnote">{t("正在读取图片…")}</div></div>;
  const { old, new: fresh } = pics;
  const sized = (pic: Picture) => (pic.width ? `${pic.width} × ${pic.height} · ${sizeText(pic.bytes)}` : sizeText(pic.bytes));
  const measure = (which: "old" | "new") => (event: Event) => {
    const img = event.currentTarget as HTMLImageElement;
    setPics((now) => (now && now[which] ? { ...now, [which]: { ...now[which]!, width: img.naturalWidth, height: img.naturalHeight } } : now));
  };
  const broken = (which: "old" | "new") => () =>
    setPics((now) => (now && now[which] ? { ...now, [which]: { ...now[which]!, url: "", error: t("不是图片文件") } } : now));
  const pane = (pic: Picture | null, which: "old" | "new") => (
    <div class="imgpane">
      <div class="imgcap">
        <b>{which === "old" ? t("旧") : t("新")}</b>
        {pic && <span>{pic.big ? tf("超过 {limit}", { limit: sizeText(image_limit()) }) : sized(pic)}</span>}
      </div>
      <div class="imgbox checker">
        {!pic ? (
          <span class="dnote">{t("暂无图片")}</span>
        ) : pic.error ? (
          <span class="dnote bad">{pic.error}</span>
        ) : pic.big ? (
          <span class="dnote">{sizeText(pic.bytes)}</span>
        ) : (
          <img src={pic.url} alt="" onLoad={measure(which)} onError={broken(which)} />
        )}
      </div>
    </div>
  );
  const both = !!old?.url && !!fresh?.url;
  const only = !old ? t("新增的图片") : !fresh ? t("已删除的图片") : "";
  return (
    <div class="imgdiff">
      <div class="imgbar">
        {only ? (
          <span class="imgonly">{only}</span>
        ) : (
          <div class="seg">
            {(["side", "slide", "fade"] as Mode[]).map((one) => (
              <button key={one} class={mode === one ? "on" : ""} onClick={() => pick(one)}>
                {one === "side" ? t("并排") : one === "slide" ? t("滑动") : t("叠加")}
              </button>
            ))}
          </div>
        )}
        <span class="sp" />
        {old && fresh && old.width && fresh.width && (
          <span class="imgsz">
            {old.width === fresh.width && old.height === fresh.height && old.bytes === fresh.bytes
              ? tf("同为 {size}", { size: sized(old) })
              : `${tf("旧：{size}", { size: sized(old) })}  ${tf("新：{size}", { size: sized(fresh) })}`}
          </span>
        )}
      </div>
      {!both || mode === "side" ? (
        <div class="imgside">
          {(old || !fresh) && pane(old, "old")}
          {(fresh || !old) && pane(fresh, "new")}
        </div>
      ) : mode === "slide" ? (
        <div class="imgstack" title={t("分界线左侧旧图，右侧新图")}>
          <div class="imglayer checker">
            <img src={fresh!.url} alt="" onLoad={measure("new")} />
          </div>
          <div class="imglayer checker" style={{ clipPath: `inset(0 ${100 - cut}% 0 0)` }}>
            <img src={old!.url} alt="" onLoad={measure("old")} />
          </div>
          <div class="imgcut" style={{ left: `${cut}%` }} />
          <input type="range" min={0} max={100} value={cut} class="imgrange" aria-label={t("分界线")} onInput={(event) => setCut(Number(event.currentTarget.value))} />
        </div>
      ) : (
        <div class="imgstack" title={t("拖动滑块调整透明度")}>
          <div class="imglayer checker">
            <img src={old!.url} alt="" onLoad={measure("old")} />
          </div>
          <div class="imglayer" style={{ opacity: fade / 100 }}>
            <img src={fresh!.url} alt="" onLoad={measure("new")} />
          </div>
          <input type="range" min={0} max={100} value={fade} class="imgrange" aria-label={t("透明度")} onInput={(event) => setFade(Number(event.currentTarget.value))} />
        </div>
      )}
    </div>
  );
}

/** 文件列表的一行（提交详情、比较、文件历史共用）。 */
export function FileRow(props: { file: Changed; on: boolean; onClick: () => void; onMenu?: (event: MouseEvent) => void; depth?: number | null }) {
  const { file } = props;
  const tree = props.depth !== null && props.depth !== undefined;
  const letter = statusLetter(file.status);
  // 22 高、12 号；前面一个加粗的字母（新增绿、删除红、别的黄），平铺写全路径、放不下省略开头，后面「+增 −删」
  return (
    <div
      class={`cfr ${props.on ? "on" : ""} ${tree ? "tree" : ""}`}
      style={tree ? { paddingLeft: `${4 + props.depth! * 14 + 12 + 7}px` } : undefined}
      title={file.old_path ? `${file.old_path} → ${file.path}` : file.path}
      onClick={props.onClick}
      onContextMenu={props.onMenu}
    >
      <span class={`lt ${letter === "A" ? "ka" : letter === "D" ? "kd" : ""}`}>{letter}</span>
      <span class="nm">
        <bdi>{tree ? file.path.slice(file.path.lastIndexOf("/") + 1) : file.path}</bdi>
      </span>
      {file.added !== undefined && <span class="pm">{`+${file.added} −${file.removed ?? 0}`}</span>}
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
