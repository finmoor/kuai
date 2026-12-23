// 提交详情右边：这个提交的全部改动叠着显示（同电脑版 history.rs 的 load_details）。点左边的文件滚到它那里；
// 图片文件点了看图片对比，「返回全部改动」回来；插件能预览的，头上有「预览」。文件历史里只取那个路径的改动；按这个路径取不到（改名前的
// 提交）或取出来是新增文件而下面还有更早的提交（改名的那个提交）时，取全部改动并说明。

import { useEffect, useRef, useState } from "preact/hooks";
import { Diff } from "./core/fr_web";
import { Badge, ChangeNav, DiffBody, SplitToggle, statusLetter, useFitSplit, useSplit } from "./GitDiff";
import { plainCounts, WsNote, type DiffEnds } from "./GitFileDiff";
import { FindBar, FindToggle, useFind } from "./GitFind";
import { diffWhole, diffWs, toggleDiffWhole, toggleDiffWs, WHOLE_FILE, type DiffView, type FileView } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { canPreview, facesOf } from "./PreviewDiff";
import { connection } from "./state";
import { reason } from "./ui";

interface Loaded {
  key: string;
  files: FileView[] | null;
  error: string | null;
  /** 改成取全部改动的原因 */
  whole: string;
  plain: [number, number] | null;
}

/** 滚到哪个文件：每点一次加一，同一个文件再点也滚过去 */
export interface Reveal {
  path: string;
  turn: number;
}

export function CommitDiff(props: {
  repo: string;
  commit: string;
  short: string;
  /** 文件历史：只看这个路径 */
  file?: string;
  /** 文件历史里下面还有更早的提交 */
  older: boolean;
  reveal: Reveal | null;
  /** 看一个文件预览的对比 */
  onPreview: (path: string) => void;
  onClose?: () => void;
}) {
  const { repo, commit } = props;
  const [wanted, toggleSplit] = useSplit();
  const [split, fit, strip] = useFitSplit(wanted);
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const key = JSON.stringify([repo, commit, props.file, diffWs.value, diffWhole.value]);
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
        let params: Record<string, unknown> = ask(props.file ? [props.file] : []);
        let view = await read(params);
        let whole = "";
        if (props.file) {
          if (view.files.length === 0) whole = t("此提交中文件名称不同，显示全部改动 · ");
          else if (props.older && view.files.every((one) => one.status === "added")) whole = t("文件在此提交中重命名，显示全部改动 · ");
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
        if (!gone)
          setLoaded({
            key,
            files: null,
            error: tf("读取改动失败：{err}", { err: reason(err) }),
            whole: "",
            plain: null,
          });
      }
    })();
    return () => {
      gone = true;
    };
  }, [key, props.older]);
  const now = loaded?.key === key ? loaded : null;
  const files = now?.files ?? [];
  const find = useFind(files, t("搜索此提交的全部改动"));
  // 各文件第一行在全部行里排第几（搜索的行号接着算）
  const bases: number[] = [];
  let sum = 0;
  for (const one of files) {
    bases.push(sum);
    sum += one.hunks.reduce((count, hunk) => count + hunk.lines.length, 0);
  }
  const view = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const box = view.current;
    if (!box || !props.reveal) return;
    const at = files.findIndex((one) => one.path === props.reveal!.path || one.old_path === props.reveal!.path);
    box.querySelector<HTMLElement>(`[data-file="${at}"]`)?.scrollIntoView({ block: "start" });
  }, [props.reveal, now]);
  const hitFile = find.marks && find.marks.pos !== null ? fileOfRow(bases, find.marks.hits[find.marks.pos].row) : -1;
  return (
    <div class="dcard" ref={fit} tabIndex={-1} onKeyDown={find.keys}>
      <div class="dhd">
        {props.onClose && (
          <button class="ib close" title={t("关闭")} onClick={props.onClose}>
            <Icon name="x" />
          </button>
        )}
        <span class="nm">{now?.files ? tf("{n} 个文件", { n: files.length }) : props.short}</span>
        <span class="sp" />
        <span class="acts">
          <ChangeNav />
          <FindToggle find={find} />
          <button class={`ib ${diffWs.value ? "on" : ""}`} aria-pressed={diffWs.value} title={t("忽略空白")} onClick={toggleDiffWs}>
            <Icon name="pilcrow" />
          </button>
          <button class={`ib ${diffWhole.value ? "on" : ""}`} aria-pressed={diffWhole.value} title={t("显示整个文件")} onClick={toggleDiffWhole}>
            <Icon name="unfold" />
          </button>
          <SplitToggle split={wanted} toggle={toggleSplit} />
        </span>
      </div>
      {strip}
      <div ref={view} class={`dview ${split ? "split" : ""}`}>
        <FindBar find={find} />
        {now?.whole && <div class="dnote ws">{now.whole.replace(/ · $/, "")}</div>}
        {now?.plain && <WsNote plain={now.plain} shown={files} />}
        {!now && <div class="dnote">{tf("正在读取 {id} 的改动…", { id: props.short })}</div>}
        {now?.error && <div class="dnote bad">{now.error}</div>}
        {now?.files && files.length === 0 && <div class="dnote">{diffWs.value ? t("忽略空白后无差异") : t("没有内容改动")}</div>}
        {files.map((one, at) => (
          <FileSection
            key={`${one.old_path ?? ""}>${one.path}`}
            file={one}
            at={at}
            base={bases[at]}
            split={split}
            find={find.marks}
            force={at === hitFile}
            onPreview={() => props.onPreview(one.path)}
          />
        ))}
      </div>
    </div>
  );
}

function fileOfRow(bases: number[], row: number): number {
  let at = -1;
  for (let i = 0; i < bases.length && bases[i] <= row; i++) at = i;
  return at;
}

/** 叠着显示的一个文件：滚到附近才画正文（大提交不一下子画几万行），没画时按行数占着高度。 */
function FileSection(props: {
  file: FileView;
  at: number;
  base: number;
  split: boolean;
  find: ReturnType<typeof useFind>["marks"];
  force: boolean;
  onPreview: () => void;
}) {
  const { file } = props;
  const box = useRef<HTMLDivElement>(null);
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const el = box.current;
    if (!el || seen) return;
    const watch = new IntersectionObserver((list) => list.some((one) => one.isIntersecting) && setSeen(true), { rootMargin: "800px 0px" });
    watch.observe(el);
    return () => watch.disconnect();
  }, [seen]);
  const rows = file.hunks.reduce((count, hunk) => count + hunk.lines.length + 1, 0);
  const at = file.path.lastIndexOf("/");
  return (
    <div ref={box} class="dfile" data-file={props.at}>
      <div class="dfh" title={file.old_path ? `${file.old_path} → ${file.path}` : file.path}>
        <Badge letter={statusLetter(file.status)} />
        <span class="nm">{at < 0 ? file.path : file.path.slice(at + 1)}</span>
        <span class="dir">{at < 0 ? "" : file.path.slice(0, at)}</span>
        {!file.binary && (
          <>
            <span class="pm plus">+{file.added}</span>
            <span class="pm minus">−{file.removed}</span>
          </>
        )}
        {canPreview(file.path, file.old_path) && (
          <>
            <span class="sp" />
            <button class="btn ghost" onClick={props.onPreview}>
              {facesOf(file.path, file.old_path)[0]}
            </button>
          </>
        )}
      </div>
      {seen || props.force ? (
        <DiffBody file={file} split={props.split} find={props.find} base={props.base} />
      ) : (
        <div style={{ height: `${Math.min(rows, 3000) * 20}px` }} />
      )}
    </div>
  );
}
