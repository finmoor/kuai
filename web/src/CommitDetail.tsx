// 选中的提交，在列表下面（同电脑版 history/pane.rs）：表头是「提交｜改动 N｜全部文件」、增删、工具，下面各分左右两
// 栏。手机宽、整理提交是一栏的（CommitPane.tsx）。
import { type Signal, useSignal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { ChangedFiles, filesState } from "./CommitFiles";
import { alone, type CommitActs, MoreActs, type PaneRow, splitMessage, useCommit, useCopied } from "./CommitPane";
import { changedOf, CommitDiff, useCommitChanges, type Reveal } from "./GitCommitDiff";
import { PlusMinus } from "./GitDiff";
import { FileDiffCard, sidesOf, type End } from "./GitFileDiff";
import { trackedFileMenu } from "./gitHistory";
import {
  DETAIL_NARROW,
  detailMode,
  detailTab,
  FILES_MIN,
  filesMax,
  filesWidth,
  MESSAGE_MIN,
  messageMax,
  messageWidth,
  saveFilesWidth,
  saveMessageWidth,
} from "./gitLayout";
import { diffWs, gitUrl } from "./gitState";
import { bothStamp } from "./gitTime";
import { CommitTree, TreePreview, useCommitTree } from "./GitTree";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Facts, Note } from "./lay";
import { LinkedText } from "./links";
import { RefBadges } from "./LogBadges";
import { go } from "./state";
import { menu, type MenuEntry, Sash, useWidth } from "./ui";

/** 详情窄时，「改动」里换成了文件清单 */
let listOpen = false;

/** 表头：左边各放各的，右边工具、「放大」「收起」。`host` 交出放工具的地方。 */
export function DetailHead(props: { host?: (el: HTMLElement | null) => void; tool?: ComponentChildren; children?: ComponentChildren }) {
  const full = detailMode.value === "max";
  return (
    <div class="ly-bar cd-hd">
      {props.children}
      <div class="ly-bart">
        {props.tool}
        <span class="cd-tools" ref={props.host} />
        <i class="cd-sep" />
        <button class={`ib ${full ? "on" : ""}`} aria-pressed={full} title={full ? t("恢复") : t("放大")} onClick={() => (detailMode.value = full ? "half" : "max")}>
          <Icon name={full ? "minimize2" : "maximize2"} />
        </button>
        <button class="ib" title={t("收起详情")} onClick={() => (detailMode.value = "min")}>
          <Icon name="panelBottomClose" />
        </button>
      </div>
    </div>
  );
}

/** 没选提交、多选着：表头只有右边两个按钮。 */
export function BareDetail(props: { lead?: ComponentChildren; children?: ComponentChildren }) {
  return (
    <section class="ly-sheet cdet">
      {props.lead}
      <DetailHead />
      {props.children}
    </section>
  );
}

interface DetailProps {
  path: string;
  row: PaneRow;
  acts?: CommitActs;
  busy?: boolean;
  /** 面里最上面的一段（找回提交：它是怎么来的） */
  lead?: ComponentChildren;
  /** 文件历史：只看这个路径 */
  focus?: string;
  older?: boolean;
  /** 列表里有父提交时：它的说明，点了跳过去；没给就到所有提交里看 */
  parent?: { subject: (id: string) => string | undefined; open: (id: string) => void };
}

export function CommitDetail(props: DetailProps) {
  const [width, ref] = useWidth();
  /** 焦点在详情里时的 Ctrl+F，交给正看着的改动 */
  const finder = useRef<((event: KeyboardEvent) => void) | null>(null);
  finder.current = null;
  const needle = useSignal("");
  return (
    <section class={`ly-sheet cdet ${detailTab.value === "changes" ? "finds" : ""}`} ref={ref} onKeyDown={(event) => finder.current?.(event)}>
      {props.lead}
      <Body key={props.row.id} {...props} width={width || 2000} finder={finder} needle={needle} />
    </section>
  );
}

function Body(props: DetailProps & { width: number; finder: { current: ((event: KeyboardEvent) => void) | null }; needle: Signal<string> }) {
  const { path, row, width } = props;
  const id = row.id;
  const tab = detailTab.value;
  const tight = width < DETAIL_NARROW;
  const commit = useCommit(path, id);
  const parent = (commit?.parents ?? row.parents)[0];
  const changes = useCommitChanges(path, id, props.focus, !!props.older);
  const files = useMemo(() => (changes?.files ?? []).map(changedOf), [changes?.files]);
  const list = useMemo(() => filesState(props.needle), []);
  const tree = useCommitTree(path, id, tab === "tree", props.needle);
  /** 「全部文件」里点开的 */
  const [opened, setOpened] = useState<string | null>(null);
  const [reveal, setReveal] = useState<Reveal | null>(null);
  /** 单独看着的那个文件：图片、预览的对比。`ask`：点的是「预览」，不管上次看的哪一面 */
  const [single, setSingle] = useState<{ path: string; ask?: boolean } | null>(null);
  /** 清单里点亮的，也是右边顶上的 */
  const picked = useSignal<string | null>(null);
  const [listed, setListed] = useState(listOpen);
  const [host, setHost] = useState<HTMLElement | null>(null);
  const showList = (on: boolean) => {
    listOpen = on;
    setListed(on);
  };
  // 文件历史里看的是图片、预览的对比：直接单独看
  useEffect(() => {
    const file = props.focus && files.find((one) => one.path === props.focus || one.old_path === props.focus);
    if (file && alone(file)) show(file.path);
  }, [!!changes]);
  const fileMenu = (name: string): MenuEntry[] => {
    const file = files.find((one) => one.path === name);
    const deleted = file?.status === "deleted";
    return trackedFileMenu(path, name, { rev: deleted ? parent : id, deleted, restore: id });
  };
  const show = (name: string, ask?: boolean) => {
    picked.value = name;
    setSingle({ path: name, ask });
  };
  const open = (name: string) => {
    const file = files.find((one) => one.path === name);
    if (!file) return;
    detailTab.value = "changes";
    showList(false);
    if (alone(file)) return show(name);
    picked.value = name;
    setSingle(null);
    setReveal((old) => ({ path: name, turn: (old?.turn ?? 0) + 1 }));
  };
  const loading = tf("正在读取 {id} 的改动…", { id: id.slice(0, 8) });
  const sole = files.find((one) => one.path === single?.path);
  const ends = { to: { commit: id } as End };

  const changed = (lit: boolean) => <ChangedFiles files={files} state={list} picked={lit ? picked : undefined} open={open} menu={fileMenu} />;
  // 没有清单可列：正在读，或者没有改动（忽略空白以后没有的不算，要能关掉它）
  const bare = !changes ? <Note text={loading} /> : files.length === 0 && !(diffWs.value && !changes.error) ? <Note text={changes.error ?? t("没有内容改动")} bad={!!changes.error} /> : null;
  const right = !changes ? null : sole ? (
    <FileDiffCard
      key={sole.path}
      repo={path}
      ends={ends}
      file={sole}
      asPreview={single?.ask}
      sides={sidesOf(ends, sole, parent)}
      loading={loading}
      back={{ title: t("返回全部改动"), run: () => setSingle(null) }}
      onMenu={(event) => menu(event, fileMenu(sole.path))}
      host={host}
      finder={props.finder}
    />
  ) : (
    <CommitDiff changes={changes} reveal={reveal} at={picked} host={host} finder={props.finder} onOpen={(name) => show(name, true)} menu={fileMenu} />
  );

  let body: ComponentChildren;
  if (tab === "commit") {
    const wide = messageWidth(width);
    body = tight ? (
      <Message {...props} commit={commit} />
    ) : (
      <>
        <div class="cd-left" style={{ width: `${wide}px` }}>
          <Message {...props} commit={commit} />
        </div>
        <Sash axis="x" value={wide} min={MESSAGE_MIN} max={messageMax(width)} onChange={saveMessageWidth} onReset={() => saveMessageWidth(null)} />
        <div class="cd-right">{bare ?? changed(false)}</div>
      </>
    );
  } else {
    const wide = filesWidth(width);
    const sash = <Sash axis="x" value={wide} min={FILES_MIN} max={filesMax(width)} onChange={saveFilesWidth} onReset={() => saveFilesWidth(null)} />;
    if (tab === "changes") {
      body = bare ? (
        bare
      ) : tight ? (
        <>
          {listed && (
            <div key="list" class="cd-right">
              {changed(true)}
            </div>
          )}
          {/* 藏着，不拆：工具还在，关掉清单接着看 */}
          <div key="diff" class={`cd-right ${listed ? "gone" : ""}`}>
            {right}
          </div>
        </>
      ) : (
        <>
          <div class="cd-left" style={{ width: `${wide}px` }}>
            {changed(true)}
          </div>
          {sash}
          <div class="cd-right">{right}</div>
        </>
      );
    } else if (tight) {
      body = (
        <div class="cd-right">
          {opened ? <TreePreview repo={path} commit={id} path={opened} onClose={() => setOpened(null)} /> : <CommitTree repo={path} commit={id} state={tree} onPick={setOpened} />}
        </div>
      );
    } else {
      body = (
        <>
          <div class="cd-left" style={{ width: `${wide}px` }}>
            <CommitTree repo={path} commit={id} state={tree} picked={opened} onPick={setOpened} />
          </div>
          {sash}
          <div class="cd-right">{opened ? <TreePreview repo={path} commit={id} path={opened} /> : <Note text={t("选择文件以查看内容")} />}</div>
        </>
      );
    }
  }
  const tabs: [typeof tab, string][] = [
    ["commit", t("提交")],
    ["changes", files.length === 0 ? t("改动") : tf("改动 {n}", { n: files.length })],
    ["tree", t("全部文件")],
  ];
  return (
    <>
      <DetailHead
        host={setHost}
        tool={
          tab === "changes" &&
          !bare &&
          tight && (
            <button class={`ib ${listed ? "on" : ""}`} aria-pressed={listed} title={t("文件清单")} onClick={() => showList(!listed)}>
              <Icon name="listTree" />
            </button>
          )
        }
      >
        <div class="seg">
          {tabs.map(([one, text]) => (
            <button key={one} class={tab === one ? "on" : ""} aria-pressed={tab === one} onClick={() => (detailTab.value = one)}>
              {text}
            </button>
          ))}
        </div>
        <PlusMinus added={files.reduce((sum, one) => sum + (one.added ?? 0), 0)} removed={files.reduce((sum, one) => sum + (one.removed ?? 0), 0)} />
      </DetailHead>
      <div class="cd-body">{body}</div>
    </>
  );
}

/** 「提交」左边：说明全文，谁、什么时候、哪个提交，能做的。 */
function Message(props: DetailProps & { commit: ReturnType<typeof useCommit> }) {
  const { path, row, commit, acts } = props;
  const [title, said] = splitMessage(commit?.message ?? row.subject);
  const [short, copy] = useCopied(row.id);
  const author = commit?.author ?? row.author;
  const time = commit?.author_time ?? row.time;
  const parents = commit?.parents ?? row.parents;
  // 提交者和作者不同（改写过历史、别人代提交）时写出来
  const other = commit && (commit.committer !== commit.author || commit.committer_time !== commit.author_time);
  const rows: [string, ComponentChildren][] = [];
  if (author) rows.push([t("作者"), <span title={commit?.author_email}>{author}</span>]);
  if (other) rows.push([t("提交者"), <span title={commit.committer_email}>{`${commit.committer} · ${bothStamp(commit.committer_time)}`}</span>]);
  if (time) rows.push([t("时间"), bothStamp(time)]);
  rows.push([
    t("提交"),
    <button class="cp-id" title={t("复制哈希")} onClick={() => void copy()}>
      {short}
    </button>,
  ]);
  if (parents.length > 0) {
    rows.push([
      t("父提交"),
      <span class="cd-ids">
        {parents.map((id) => (
          <button key={id} class="cp-id" title={props.parent?.subject(id)} onClick={() => (props.parent ? props.parent.open(id) : go(gitUrl(path, `/commit/${id}`)))}>
            {id.slice(0, 8)}
          </button>
        ))}
      </span>,
    ]);
  }
  if (row.refs?.length) {
    rows.push([
      t("引用"),
      <span class="cp-refs">
        <RefBadges labels={row.refs} budget={2000} />
      </span>,
    ]);
  }
  return (
    <div class="cd-msg">
      <h3>
        <LinkedText text={title} cwd={path} />
      </h3>
      {said && (
        <p>
          <LinkedText text={said} cwd={path} />
        </p>
      )}
      <Facts rows={rows} />
      {acts && (
        <div class="cp-acts">
          {acts.buttons.map((one) => (
            <button key={one.text} class="btn sm" disabled={props.busy} onClick={one.run}>
              {one.text}
            </button>
          ))}
          <MoreActs acts={acts} />
        </div>
      )}
    </div>
  );
}
