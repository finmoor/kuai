// 一个提交的全部改动叠着显示（同电脑版 history.rs 的 load_details）：每个文件头上能收起，图片、插件能预览的有「图片」
// 「预览」。文件历史里只取那个路径的改动；按这个路径取不到（改名前的提交）或取出来是新增文件而下面还有更早的提交
// （改名的那个提交）时，取全部改动并说明。

import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { Diff, image_mime } from "./core/fr_web";
import { ChangeNav, DiffBody, FileName, PlusMinus, SplitToggle, useFitSplit, useSplit } from "./GitDiff";
import { DiffOptions, plainCounts, WsNote, type Changed, type DiffEnds } from "./GitFileDiff";
import { FindBar, FindToggle, useFind } from "./GitFind";
import { diffWhole, diffWs, WHOLE_FILE, type DiffView, type FileView } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Note } from "./lay";
import { canPreview, facesOf } from "./PreviewDiff";
import { connection } from "./state";
import { menu, type MenuEntry, reason } from "./ui";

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

/** 只改了名字，内容没动。 */
const onlyRenamed = (file: FileView) => file.status === "renamed" && !file.binary && file.hunks.length === 0;

const sameFile = (file: FileView, path: string) => file.path === path || file.old_path === path;

/** `lead` 是标题行左边的（「改动 N｜全部文件」），`tool` 排在工具最前面，`list` 是工具行下面的文件清单。 */
export function CommitDiff(props: {
  changes: CommitChanges;
  reveal: Reveal | null;
  lead: ComponentChildren;
  tool?: ComponentChildren;
  list?: ComponentChildren;
  /** 单独看一个文件：图片、预览的对比 */
  onOpen: (path: string) => void;
  menu: (path: string) => MenuEntry[];
}) {
  const { changes } = props;
  const files = changes.files;
  const [wanted, toggleSplit] = useSplit();
  const [split, fit, strip] = useFitSplit(wanted);
  const find = useFind(files, t("搜索此提交的全部改动"));
  /** 收起、展开过的；没动过的按默认：只改了名字的收着 */
  const [folds, setFolds] = useState<Record<string, boolean>>({});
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
    const at = files.findIndex((one) => sameFile(one, props.reveal!.path));
    if (at < 0) return;
    setFolds((old) => ({ ...old, [files[at].path]: false }));
    box.querySelector<HTMLElement>(`[data-file="${at}"]`)?.scrollIntoView({ block: "start" });
  }, [props.reveal, changes.files]);
  const hitRow = find.marks && find.marks.pos !== null ? find.marks.hits[find.marks.pos].row : -1;
  let hitFile = -1;
  for (let i = 0; i < bases.length && hitRow >= 0 && bases[i] <= hitRow; i++) hitFile = i;
  return (
    <div class="dcard" ref={fit} tabIndex={-1} onKeyDown={find.keys}>
      <div class="ly-bar">
        {props.lead}
        <span class="sp" />
        <div class="ly-bart">
          {props.tool}
          <ChangeNav />
          <FindToggle find={find} />
          <DiffOptions />
          <SplitToggle split={wanted} toggle={toggleSplit} />
        </div>
      </div>
      {props.list}
      <FindBar find={find} />
      {changes.whole && <Strip text={changes.whole} />}
      {strip}
      {changes.plain && <WsNote plain={changes.plain} shown={files} />}
      {files.length === 0 ? (
        <Note text={changes.error ?? (diffWs.value ? t("忽略空白后无差异") : t("没有内容改动"))} bad={!!changes.error} />
      ) : (
        <div ref={view} class={`dview ${split ? "split" : ""}`}>
          {files.map((one, at) => (
            <FileSection
              key={`${one.old_path ?? ""}>${one.path}`}
              file={one}
              at={at}
              base={bases[at]}
              split={split}
              find={find.marks}
              force={at === hitFile}
              shut={at !== hitFile && (folds[one.path] ?? onlyRenamed(one))}
              onFold={(shut) => setFolds((old) => ({ ...old, [one.path]: shut }))}
              onOpen={() => props.onOpen(one.path)}
              menu={() => props.menu(one.path)}
            />
          ))}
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

/** 叠着显示的一个文件：滚到附近才画正文（大提交不一下子画几万行），没画时按行数占着高度。 */
function FileSection(props: {
  file: FileView;
  at: number;
  base: number;
  split: boolean;
  find: ReturnType<typeof useFind>["marks"];
  force: boolean;
  shut: boolean;
  onFold: (shut: boolean) => void;
  onOpen: () => void;
  menu: () => MenuEntry[];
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
  const image = !!image_mime(file.path);
  const open = image ? t("图片") : canPreview(file.path, file.old_path) ? facesOf(file.path, file.old_path)[0] : "";
  const status = statusText(file);
  return (
    <div ref={box} class="dfile" data-file={props.at}>
      <div class="dfh" onContextMenu={(event) => menu(event, props.menu())}>
        <button class="dfold" aria-expanded={!props.shut} aria-label={props.shut ? t("展开") : t("收起")} onClick={() => props.onFold(!props.shut)}>
          <Icon name={props.shut ? "right" : "down"} />
        </button>
        <FileName path={file.path} oldPath={file.old_path} />
        <PlusMinus added={file.added} removed={file.removed} />
        {status && <span class="dst">{status}</span>}
        <span class="sp" />
        {open && (
          <button class="btn sm ghost" onClick={props.onOpen}>
            {open}
          </button>
        )}
        <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, props.menu(), { end: true })}>
          <Icon name="more" />
        </button>
      </div>
      {!props.shut &&
        (seen || props.force ? (
          <DiffBody file={file} split={props.split} find={props.find} base={props.base} />
        ) : (
          <div style={{ height: `${Math.min(rows, 3000) * 20}px` }} />
        ))}
    </div>
  );
}
