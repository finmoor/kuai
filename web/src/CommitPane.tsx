// 选中的提交排成一栏：一块圆角的面，从上到下是说明、谁什么时候、能做的、改动。手机宽、整理提交用；宽屏的所有提交、
// 找回提交是上下两半（CommitDetail.tsx）。
import { signal, useSignal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { image_mime } from "./core/fr_web";
import { changedOf, CommitDiff, useCommitChanges, type CommitChanges, type Reveal } from "./GitCommitDiff";
import { PlusMinus } from "./GitDiff";
import { FileDiffCard, FileRow, sidesOf, type Changed, type End } from "./GitFileDiff";
import { trackedFileMenu } from "./gitHistory";
import { gitUrl } from "./gitState";
import { bothStamp } from "./gitTime";
import { CommitTree, FileList, TreePreview, TreeToggle, useCommitTree } from "./GitTree";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FilterField, Note } from "./lay";
import { LinkedText } from "./links";
import { RefBadges, type RefLabel } from "./LogBadges";
import { opensPreview } from "./PreviewDiff";
import { connection, go } from "./state";
import { copyText, menu, type MenuEntry } from "./ui";

/** 列表里已经知道的：说明的第一行、作者、时间，读详情的时候先写着。 */
export interface PaneRow {
  id: string;
  parents: string[];
  author: string;
  time: number;
  subject: string;
  refs?: RefLabel[];
}

export interface Commit {
  id: string;
  parents: string[];
  author: string;
  author_email: string;
  author_time: number;
  committer: string;
  committer_email: string;
  committer_time: number;
  message: string;
}

/** 说明下面能做的：几个按钮，和「⋯」里的。 */
export interface CommitActs {
  buttons: { text: string; run: () => void }[];
  menu: () => MenuEntry[] | Promise<MenuEntry[]>;
}

/** 图片、先看预览的对比的：单独看，不在叠着的里面看。 */
export const alone = (file: Changed) => !!image_mime(file.path) || opensPreview(file.path, file.old_path, file.added === undefined);

/** 改的文件超过这么多个，文件清单上面才有过滤框 */
const FILTER_FROM = 8;

// 看改动还是全部文件、文件清单开没开：换了提交照旧
const allFiles = signal(false);
const listFiles = signal(false);

/** 提交说明分成标题（到第一个空行，几行并成一行）和正文。 */
export function splitMessage(message: string): [string, string] {
  const lines = message.trim().split("\n");
  const end = lines.findIndex((line) => !line.trim());
  const title = (end < 0 ? lines : lines.slice(0, end)).map((line) => line.trim()).join(" ");
  return [title, end < 0 ? "" : lines.slice(end + 1).join("\n").replace(/^\n+|\n+$/g, "")];
}

/** 读一个提交的说明、作者；没读到是 null。 */
export function useCommit(path: string, id: string | undefined): Commit | null {
  const [read, setRead] = useState<Commit | null>(null);
  useEffect(() => {
    const live = connection();
    if (!live || !id) return;
    let gone = false;
    live.call<{ items: Commit[] }>("repo.commit.get", { repo: path, ids: [id] }).then(
      (got) => !gone && setRead(got.items[0] ?? null),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [path, id]);
  return read?.id === id ? read : null;
}

/** 复制哈希的按钮上写什么：刚复制了写「已复制」。 */
export function useCopied(id: string): [string, () => Promise<void>] {
  const [copied, setCopied] = useState<string | null>(null);
  const copy = async () => {
    if (!(await copyText(id))) return;
    setCopied(id);
    window.setTimeout(() => setCopied((now) => (now === id ? null : now)), 1600);
  };
  return [copied === id ? t("已复制") : id.slice(0, 8), copy];
}

/** 「⋯」：能做的全部。 */
export function MoreActs(props: { acts: CommitActs }) {
  return (
    <button
      class="ib"
      title={t("更多")}
      onClick={(event) => {
        const at = event.currentTarget;
        void Promise.resolve(props.acts.menu()).then((items) => menu(at, items, { end: true }));
      }}
    >
      <Icon name="more" />
    </button>
  );
}

export function CommitPane(props: {
  path: string;
  row: PaneRow;
  /** 地方矮：说明少露几行，能做的都在标题右边的「⋯」里 */
  compact: boolean;
  acts?: CommitActs;
  busy?: boolean;
  /** 面里最上面的一段（找回提交：它是怎么来的） */
  lead?: ComponentChildren;
  /** 文件历史：只看这个路径 */
  focus?: string;
  older?: boolean;
  /** 列表里有父提交时：它的说明，点了跳过去；没给就到所有提交里看 */
  parent?: { subject: (id: string) => string | undefined; open: (id: string) => void };
}) {
  const { path, row, compact, acts } = props;
  const commit = useCommit(path, row.id);
  const [title, said] = splitMessage(commit?.message ?? row.subject);
  // 地方小时只露两行：空行不占
  const body = compact ? said.split("\n").filter((line) => line.trim()).join("\n") : said;
  const more = acts && <MoreActs acts={acts} />;
  return (
    <section class="ly-sheet cpane">
      {props.lead}
      <div class={`cp-hd ${props.lead ? "below" : ""} ${compact ? "tight" : ""}`}>
        <div class="cp-t">
          <div class="cp-title">
            <LinkedText text={title} cwd={path} />
          </div>
          {compact && more}
        </div>
        {body && (
          <div class="cp-said">
            <LinkedText text={body} cwd={path} />
          </div>
        )}
        <Meta path={path} row={row} commit={commit} parent={props.parent} />
        {!compact && acts && (
          <div class="cp-acts">
            {acts.buttons.map((one) => (
              <button key={one.text} class="btn sm" disabled={props.busy} onClick={one.run}>
                {one.text}
              </button>
            ))}
            {more}
          </div>
        )}
      </div>
      <Body key={row.id} path={path} id={row.id} parent={(commit?.parents ?? row.parents)[0]} focus={props.focus} older={!!props.older} />
    </section>
  );
}

/** 谁、什么时候、哪个提交，它的父提交、引用。 */
function Meta(props: { path: string; row: PaneRow; commit: Commit | null; parent?: { subject: (id: string) => string | undefined; open: (id: string) => void } }) {
  const { row, commit } = props;
  const [short, copy] = useCopied(row.id);
  // 提交者和作者不同（改写过历史、别人代提交）时写出来
  const committer = commit && (commit.committer !== commit.author || commit.committer_time !== commit.author_time);
  return (
    <div class="cp-meta">
      <span title={commit?.author_email}>{commit?.author ?? row.author}</span>
      <span>{bothStamp(commit?.author_time ?? row.time)}</span>
      {committer && <span title={commit.committer_email}>{tf("提交者 {name} · {time}", { name: commit.committer, time: bothStamp(commit.committer_time) })}</span>}
      <button class="cp-id" title={t("复制哈希")} onClick={() => void copy()}>
        {short}
      </button>
      {(commit?.parents ?? row.parents).map((id) => {
        const subject = props.parent?.subject(id);
        return (
          <button key={id} class="cp-id" title={subject ? tf("父提交：{subject}", { subject }) : t("父提交")} onClick={() => (props.parent ? props.parent.open(id) : go(gitUrl(props.path, `/commit/${id}`)))}>
            ↑ {id.slice(0, 8)}
          </button>
        );
      })}
      {!!row.refs?.length && (
        <span class="cp-refs">
          <RefBadges labels={row.refs} budget={360} />
        </span>
      )}
    </div>
  );
}

/** 说明下面：改动，或者这个提交时的全部文件。 */
function Body(props: { path: string; id: string; parent?: string; focus?: string; older: boolean }) {
  const { path, id, parent } = props;
  const changes = useCommitChanges(path, id, props.focus, props.older);
  const [reveal, setReveal] = useState<Reveal | null>(null);
  /** 单独看着的那个文件：图片、预览的对比。`ask`：点的是「预览」，不管上次看的哪一面 */
  const [single, setSingle] = useState<{ path: string; ask?: boolean } | null>(null);
  /** 全部文件里点开的 */
  const [preview, setPreview] = useState<string | null>(null);
  const tree = useCommitTree(path, id, allFiles.value);
  /** 看到哪个文件了：单独看了一个再回来还在那里 */
  const at = useSignal<string | null>(null);
  const files = (changes?.files ?? []).map(changedOf);
  // 文件历史里看的是图片、预览的对比：直接单独看
  useEffect(() => {
    const file = props.focus && files.find((one) => one.path === props.focus || one.old_path === props.focus);
    if (file && alone(file)) setSingle({ path: file.path });
  }, [!!changes]);
  const fileMenu = (name: string): MenuEntry[] => {
    const file = files.find((one) => one.path === name);
    const deleted = file?.status === "deleted";
    return trackedFileMenu(path, name, { rev: deleted ? parent : id, deleted, restore: id });
  };
  const tabs = <Tabs changes={changes} />;
  if (allFiles.value) {
    return (
      <div class="cp-body">
        <div class="ly-bar">{tabs}</div>
        {preview ? (
          <TreePreview repo={path} commit={id} path={preview} onClose={() => setPreview(null)} />
        ) : (
          <CommitTree repo={path} commit={id} state={tree} onPick={setPreview} />
        )}
      </div>
    );
  }
  if (!changes) {
    return (
      <div class="cp-body">
        <div class="ly-bar">{tabs}</div>
        <Note text={tf("正在读取 {id} 的改动…", { id: id.slice(0, 8) })} />
      </div>
    );
  }
  const picked = files.find((one) => one.path === single?.path);
  const ends = { to: { commit: id } as End };
  if (picked) {
    return (
      <FileDiffCard
        key={picked.path}
        repo={path}
        ends={ends}
        file={picked}
        asPreview={single?.ask}
        sides={sidesOf(ends, picked, parent)}
        loading={tf("正在读取 {id} 的改动…", { id: id.slice(0, 8) })}
        back={{ title: t("返回全部改动"), run: () => setSingle(null) }}
        onMenu={(event) => menu(event, fileMenu(picked.path))}
      />
    );
  }
  const open = (name: string) => {
    const file = files.find((one) => one.path === name);
    if (!file) return;
    if (alone(file)) setSingle({ path: name });
    else setReveal((old) => ({ path: name, turn: (old?.turn ?? 0) + 1 }));
  };
  return (
    <CommitDiff
      changes={changes}
      reveal={reveal}
      at={at}
      lead={tabs}
      tool={
        files.length > 1 && (
          <button class={`ib ${listFiles.value ? "on" : ""}`} aria-pressed={listFiles.value} title={t("文件清单")} onClick={() => (listFiles.value = !listFiles.value)}>
            <Icon name="listTree" />
          </button>
        )
      }
      list={listFiles.value && files.length > 1 && <ChangedList files={files} open={open} menu={fileMenu} />}
      onOpen={(name) => setSingle({ path: name, ask: true })}
      menu={fileMenu}
    />
  );
}

/** 「改动 N｜全部文件」，加减多少行。 */
function Tabs(props: { changes: CommitChanges | null }) {
  const files = props.changes?.files ?? [];
  const all = allFiles.value;
  return (
    <>
      <div class="seg">
        <button class={all ? "" : "on"} aria-pressed={!all} onClick={() => (allFiles.value = false)}>
          {files.length === 0 ? t("改动") : tf("改动 {n}", { n: files.length })}
        </button>
        <button class={all ? "on" : ""} aria-pressed={all} onClick={() => (allFiles.value = true)}>
          {t("全部文件")}
        </button>
      </div>
      {!all && <PlusMinus added={files.reduce((sum, one) => sum + one.added, 0)} removed={files.reduce((sum, one) => sum + one.removed, 0)} />}
    </>
  );
}

/** 改了哪些文件：点一下滚到它的改动，右键看它的历史、逐行追溯。 */
function ChangedList(props: { files: Changed[]; open: (path: string) => void; menu: (path: string) => MenuEntry[] }) {
  const { files } = props;
  const [needle, setNeedle] = useState("");
  const filterable = files.length > FILTER_FROM;
  const find = filterable ? needle.trim().toLowerCase() : "";
  const listed = find ? files.filter((one) => one.path.toLowerCase().includes(find)) : files;
  return (
    <div class="cp-list">
      <div class="cp-lh">
        <span class="sp">{filterable && <FilterField value={needle} placeholder={t("过滤文件…")} onInput={setNeedle} />}</span>
        <TreeToggle />
      </div>
      <div class="cp-files">
        <FileList
          items={listed}
          filtering={!!find}
          indent={12}
          render={(one, depth) => (
            <FileRow key={one.path} file={one} depth={depth} on={false} onClick={() => props.open(one.path)} onMenu={(event) => menu(event, props.menu(one.path))} />
          )}
        />
        {listed.length === 0 && <div class="ftnote">{t("没有匹配的文件")}</div>}
      </div>
    </div>
  );
}
