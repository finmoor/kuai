// 所有提交：上面是提交图和列表（只画看得见的那几行），下面是选中提交的说明、文件和改动。
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { current, gitUrl, head, repoPath } from "./gitState";
import { checkoutBranch, checkoutCommit, cherryPick, currentName, newBranch, newTag, rebase, reset, revert } from "./gitActions";
import { FileDiffCard, FileRow, sidesOf, type Changed, type End } from "./GitFileDiff";
import { blameUrl, fileHistoryUrl, restoreFile } from "./gitHistory";
import { FilePicker } from "./GitFilePicker";
import { compareItems } from "./GitCompare";
import { patchItems } from "./gitPatch";
import { connection, generation, go, narrow } from "./state";
import { Item, menu, menuAt, Popup, reason, type MenuEntry } from "./ui";
import { commitWebItems } from "./gitWeb";

const ROW = 32;
const LANE = 14;
const PAGE = 500;
/** 图最多画这么多条线宽，再多的截掉 */
const MAX_LANES = 14;

interface RefLabel {
  name: string;
  kind: "current" | "head" | "local" | "tag" | "remote";
}

interface LogRow {
  id: string;
  short: string;
  parents: string[];
  author: string;
  time: number;
  subject: string;
  stash?: boolean;
  refs?: RefLabel[];
  graph: { lane: number; color: number; clipped?: boolean; segs?: [number, number, number, number][] };
}

/** 详情要的：提交、父提交、作者、时间、说明。 */
export type DetailRow = Pick<LogRow, "id" | "short" | "parents" | "author" | "time" | "subject">;

interface LogPage {
  snapshot: string;
  rows: LogRow[];
  next_cursor?: string;
  lanes: number;
  total?: number;
}

type Scope = "all" | "current" | "head";

interface Look {
  scope: Scope;
  first_parent: boolean;
  stashes: boolean;
}

const LOOK = "kuai.git.log";

function savedLook(): Look {
  try {
    return { scope: "all", first_parent: false, stashes: true, ...(JSON.parse(localStorage.getItem(LOOK) ?? "{}") as Partial<Look>) };
  } catch {
    return { scope: "all", first_parent: false, stashes: true };
  }
}

/** 提交的时间：今天写几点，今年写月日，更早的写年月日。 */
export function when(secs: number): string {
  const at = new Date(secs * 1000);
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  if (at.toDateString() === now.toDateString()) return time;
  const date = `${two(at.getMonth() + 1)}-${two(at.getDate())}`;
  return at.getFullYear() === now.getFullYear() ? `${date} ${time}` : `${at.getFullYear()}-${date}`;
}

/** 名字的第一个字母（头像）。 */
function Who(props: { name: string; big?: boolean }) {
  let hash = 0;
  for (const char of props.name) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return <span class={`who hue${hash % 6} ${props.big ? "big" : ""}`}>{props.name.trim().slice(0, 1).toUpperCase() || "?"}</span>;
}

function Graph(props: { row: LogRow; width: number }) {
  const { graph } = props.row;
  const x = (lane: number) => 14 + lane * LANE;
  const mid = ROW / 2;
  const paths = (graph.segs ?? []).map(([kind, from, to, color], index) => {
    const [a, b] = [x(from), x(to)];
    const d =
      kind === 0
        ? a === b
          ? `M${a} 0V${ROW}`
          : `M${a} 0C${a} ${mid} ${b} ${mid} ${b} ${ROW}`
        : kind === 1
          ? a === b
            ? `M${a} 0V${mid}`
            : `M${a} 0C${a} ${mid * 0.7} ${b} ${mid * 0.3} ${b} ${mid}`
          : a === b
            ? `M${a} ${mid}V${ROW}`
            : `M${a} ${mid}C${a} ${mid * 1.7} ${b} ${mid * 1.3} ${b} ${ROW}`;
    return <path key={index} d={d} class={`g${color % 8}`} />;
  });
  const cx = x(graph.lane);
  const hollow = props.row.refs?.some((label) => label.kind === "current" || label.kind === "head");
  return (
    <svg class="g" style={{ width: `${props.width}px`, height: `${ROW}px` }} viewBox={`0 0 ${props.width} ${ROW}`}>
      {paths}
      {props.row.stash ? (
        <rect x={cx - 4} y={mid - 4} width="8" height="8" rx="2" class={`n g${graph.color % 8}`} />
      ) : (
        <circle cx={cx} cy={mid} r={hollow ? 4.5 : 4} class={`n g${graph.color % 8} ${hollow ? "hollow" : ""}`} />
      )}
      {graph.clipped && (
        <text x={props.width - 12} y={mid + 3} class="clip">
          ···
        </text>
      )}
    </svg>
  );
}

function Chip(props: { label: RefLabel }) {
  const { kind, name } = props.label;
  const icon = kind === "tag" ? "tag" : kind === "remote" ? "cloud" : kind === "head" ? "commit" : "branch";
  return (
    <span class={`rchip ${kind}`} title={name}>
      <Icon name={icon} />
      {name}
    </span>
  );
}

/** `web`：在网页查看提交、复制提交链接（[`commitWebItems`]）。 */
export function commitMenu(row: Pick<LogRow, "id" | "short" | "subject" | "parents" | "refs">, web: MenuEntry[] = []): MenuEntry[] {
  const cur = currentName();
  const merge = row.parents.length > 1;
  const locals = (row.refs ?? []).filter((label) => label.kind === "local");
  const items: MenuEntry[] = locals.map((label) => ({
    text: tf("切换到 {branch}", { branch: label.name }),
    icon: "check",
    run: () => void checkoutBranch(label.name),
  }));
  items.push(
    { text: t("检出此提交（分离 HEAD）"), icon: locals.length ? undefined : "check", run: () => void checkoutCommit(row.id) },
    { text: t("在此新建分支…"), icon: "branch", run: () => void newBranch(row.id, row.subject) },
    { text: t("在此新建标签…"), icon: "tag", run: () => void newTag(row.id, row.subject) },
    { sep: true },
    { text: tf("挑拣到 {cur}（cherry-pick）", { cur }), run: () => void cherryPick([row.id], merge) },
    { text: t("还原此提交（revert）"), icon: "undo", run: () => void revert([row.id], merge) },
    { sep: true },
    { text: tf("将 {cur} 重置到此提交", { cur }), head: true },
    { text: t("保留改动并暂存（soft）…"), sub: true, run: () => void reset(row.id, "soft") },
    { text: t("保留改动，不暂存（mixed）…"), sub: true, run: () => void reset(row.id, "mixed") },
    { text: t("丢弃所有改动（hard）…"), sub: true, danger: true, run: () => void reset(row.id, "hard") },
    { text: tf("将 {cur} 变基到此提交…", { cur }), run: () => void rebase(row.id, row.short) },
    { sep: true },
    ...compareItems(repoPath.value, { rev: row.id, kind: "commit" }),
    ...patchItems({ kind: "commits", ids: [row.id] }),
    ...web,
    { sep: true },
    { text: t("复制哈希"), icon: "copy", run: () => void navigator.clipboard?.writeText(row.id) },
    { text: t("复制说明"), run: () => void navigator.clipboard?.writeText(row.subject) },
  );
  return items;
}

function stashRowMenu(row: LogRow): MenuEntry[] {
  return [{ text: t("复制哈希"), icon: "copy", run: () => void navigator.clipboard?.writeText(row.id) }];
}

/** 所有提交；`file` 给了是文件历史（只列改了它的提交）。 */
export function HistoryPane(props: { path: string; commit?: string; file?: string }) {
  const { path, file } = props;
  const [picking, setPicking] = useState(false);
  const [look, setLook] = useState<Look>(savedLook);
  const [rows, setRows] = useState<LogRow[]>([]);
  const [lanes, setLanes] = useState(1);
  const [total, setTotal] = useState<number | undefined>(undefined);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [needle, setNeedle] = useState("");
  const [matches, setMatches] = useState<number[] | null>(null);
  const [finding, setFinding] = useState(false);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(400);
  const [open, setOpen] = useState(localStorage.getItem("kuai.git.detail") !== "0");
  const box = useRef<HTMLDivElement>(null);
  const cursor = useRef<string | undefined>(undefined);
  const round = useRef(0);
  const want = useRef<number | null>(null);
  const now = head.value;
  const conn = generation.value;

  const view = useMemo(() => {
    const refs =
      look.scope === "head"
        ? ["HEAD"]
        : look.scope === "current"
          ? ["HEAD", ...(now?.upstream ? [`refs/remotes/${now.upstream}`] : [])]
          : undefined;
    return {
      ...(refs ? { refs } : {}),
      ...(look.first_parent ? { first_parent: true } : {}),
      ...(look.stashes && look.scope === "all" && !file ? { stashes: true } : {}),
      ...(file ? { file } : {}),
    };
  }, [look, now?.upstream, file]);

  /** 读一页接在后面；`reset` 是从头读（读到和原来一样多）。 */
  const load = async (reset: boolean, least = PAGE): Promise<void> => {
    const live = connection();
    const mine = current();
    if (!live || !mine) return;
    const turn = reset ? ++round.current : round.current;
    if (!reset && !cursor.current) return;
    setLoading(true);
    try {
      const page = await live.call("repo.log", {
        repo: path,
        view,
        ...(reset ? {} : { cursor: cursor.current }),
        limit: Math.min(Math.max(least, PAGE), 5000),
      });
      if (turn !== round.current) return;
      const got = JSON.parse(mine.log_page(JSON.stringify(page))) as LogPage;
      cursor.current = got.next_cursor;
      setRows((old) => (reset ? got.rows : [...old, ...got.rows]));
      setLanes(got.lanes);
      setTotal(got.total);
      setError(null);
    } catch (err) {
      if (turn !== round.current) return;
      // 快照过期了（历史变了）：从头读
      if ((err as { code?: string }).code === "conflict" && !reset) return load(true, least);
      setError(tf("读取提交历史失败：{err}", { err: reason(err) }));
    } finally {
      if (turn === round.current) setLoading(false);
    }
  };

  // 历史变了（提交、拉取、分支动了、贮藏变了）、换了看法：从头读，读到和原来一样多
  const history = now?.ready ? `${now.history}|${look.stashes ? now.stash : ""}` : null;
  const viewKey = JSON.stringify(view);
  useEffect(() => {
    if (history === null) return;
    setMatches(null);
    void load(true, rows.length);
  }, [history, viewKey, conn, path]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setHeight(el.clientHeight);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  const selected = props.commit ? rows.findIndex((row) => row.id === props.commit || row.id.startsWith(props.commit!)) : -1;

  const reveal = (index: number) => {
    const el = box.current;
    if (!el) return;
    const at = index * ROW;
    if (at < el.scrollTop) el.scrollTop = at;
    else if (at + ROW > el.scrollTop + el.clientHeight) el.scrollTop = at + ROW - el.clientHeight;
  };

  // 网址里的提交还没读到：问它在第几行，读到那里
  useEffect(() => {
    if (!props.commit || selected >= 0 || rows.length === 0 || loading) return;
    const live = connection();
    if (!live) return;
    let gone = false;
    void live
      .call<{ row: number | null }>("repo.log.find", { repo: path, view, text: props.commit, by_id: true })
      .then(async (found) => {
        if (gone || found.row === null) return;
        want.current = found.row;
        if (found.row >= rows.length) await load(false, found.row - rows.length + 50);
      })
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [props.commit, selected, rows.length === 0]);
  // 选中的提交滚进看得见的地方（点分支、搜索跳过去时）
  useEffect(() => {
    if (selected >= 0) reveal(selected);
  }, [selected, props.commit]);

  const pick = (row: LogRow) => go(file ? fileHistoryUrl(path, file, row.id) : gitUrl(path, `/commit/${row.id}`), !!props.commit);
  const jump = async (index: number) => {
    if (index >= rows.length) await load(false, index - rows.length + 50);
    want.current = index;
    setRows((old) => {
      const row = old[index];
      if (row) queueMicrotask(() => pick(row));
      return old;
    });
  };

  const search = async (backward: boolean) => {
    const text = needle.trim();
    if (!text) {
      setMatches(null);
      return;
    }
    let list = matches;
    if (!list) {
      const live = connection();
      if (!live) return;
      setFinding(true);
      try {
        const found = await live.call<{ rows?: number[] }>("repo.log.find", { repo: path, view, text, all: true });
        list = found.rows ?? [];
        setMatches(list);
      } catch (err) {
        setError(reason(err));
        return;
      } finally {
        setFinding(false);
      }
    }
    if (list.length === 0) return;
    const from = selected;
    const next = backward ? [...list].reverse().find((row) => row < from) ?? list[list.length - 1] : list.find((row) => row > from) ?? list[0];
    await jump(next);
  };

  const keys = (event: KeyboardEvent) => {
    // Esc：不看哪个提交了，列表占满
    if (event.key === "Escape" && props.commit) {
      event.preventDefault();
      go(file ? fileHistoryUrl(path, file) : gitUrl(path, "/log"), true);
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const next = Math.max(0, Math.min(rows.length - 1, selected + (event.key === "ArrowDown" ? 1 : -1)));
    if (rows[next]) pick(rows[next]);
  };

  const change = (next: Look) => {
    localStorage.setItem(LOOK, JSON.stringify(next));
    setLook(next);
  };
  const scopeName = { all: t("所有分支"), current: t("当前分支及其上游"), head: t("仅当前 HEAD") };
  const width = 14 + Math.min(Math.max(lanes, 1), MAX_LANES) * LANE + 8;
  const first = Math.max(0, Math.floor(top / ROW) - 15);
  const last = Math.min(rows.length, Math.ceil((top + height) / ROW) + 15);
  const marked = useMemo(() => new Set(matches ?? []), [matches]);
  const foot = finding
    ? tf("{n} 个提交 · 正在查找…", { n: rows.length })
    : matches
      ? matches.length === 0
        ? t("没有匹配的提交")
        : tf("{matches} 项匹配 · Enter 跳转", { matches: matches.length })
      : total !== undefined && !cursor.current
        ? tf("{n} 个提交", { n: total })
        : loading
          ? tf("前 {n} 个提交 · 正在加载…", { n: rows.length })
          : tf("前 {n} 个提交", { n: rows.length });
  const row = rows[selected];
  return (
    <div class={`hcol ${row ? "has-commit" : ""}`}>
      {file && (
        <div class="fhist">
          <Icon name="clock" />
          <b>{file.endsWith("/") ? t("目录历史") : t("文件历史")}</b>
          <span class="fp" title={file}>
            {file}
          </span>
          <span class="sp" />
          {!file.endsWith("/") && (
            <button class="btn" onClick={() => go(blameUrl(path, file))}>
              {t("逐行追溯")}
            </button>
          )}
          <button class="btn" onClick={() => go(gitUrl(path, "/log"))}>
            {t("返回所有提交")}
          </button>
        </div>
      )}
      <div class="hbar">
        <label class="f">
          <Icon name="search" />
          <input
            type="text"
            placeholder={t("搜索提交…")}
            value={needle}
            spellcheck={false}
            onInput={(event) => {
              setNeedle(event.currentTarget.value);
              setMatches(null);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.isComposing) void search(event.shiftKey);
              if (event.key === "Escape") {
                setNeedle("");
                setMatches(null);
              }
            }}
          />
          <span class="by">{t("说明、作者、哈希")}</span>
        </label>
        <span class="sp" />
        {!file && (
          <button class="o" title={t("查看文件历史或逐行追溯")} onClick={() => setPicking(true)}>
            <Icon name="clock" />
            <span class="lb">{t("文件历史…")}</span>
          </button>
        )}
        <Popup
          button={(on, toggle) => (
            <button class={`o ${on ? "on" : ""}`} onClick={toggle}>
              <Icon name="branch" />
              <span class="lb">{scopeName[look.scope]}</span>
              <Icon name="down" class="cv" />
            </button>
          )}
        >
          {(close) => (
            <>
              {(["all", "current", "head"] as Scope[]).map((scope) => (
                <Item key={scope} text={scopeName[scope]} on={look.scope === scope} onClick={() => (close(), change({ ...look, scope }))} />
              ))}
            </>
          )}
        </Popup>
        <Popup
          button={(on, toggle) => (
            <button class={`o ${on ? "on" : ""}`} onClick={toggle}>
              <Icon name="eye" />
              <span class="lb">{t("显示")}</span>
              <Icon name="down" class="cv" />
            </button>
          )}
        >
          {(close) => (
            <>
              <Item
                text={t("仅沿第一父提交（主线）")}
                on={look.first_parent}
                onClick={() => (close(), change({ ...look, first_parent: !look.first_parent }))}
              />
              <Item text={t("贮藏")} on={look.stashes} onClick={() => (close(), change({ ...look, stashes: !look.stashes }))} />
            </>
          )}
        </Popup>
      </div>
      <div class="hrows" ref={box} tabIndex={0} onScroll={(event) => {
        const el = event.currentTarget;
        setTop(el.scrollTop);
        // 快到底了：接着读下一页
        if (!loading && cursor.current && el.scrollTop + el.clientHeight > (rows.length - 60) * ROW) void load(false);
      }} onKeyDown={keys}>
        {error && <div class="dnote bad">{error}</div>}
        {!error && rows.length === 0 && <div class="dnote">{loading || !now?.ready ? t("正在读取提交历史…") : t("暂无提交")}</div>}
        <div style={{ height: `${rows.length * ROW}px`, position: "relative" }}>
          {rows.slice(first, last).map((one, offset) => {
            const index = first + offset;
            return (
              <div
                key={one.id + (one.stash ? "s" : "")}
                class={`hr ${index === selected ? "on" : ""} ${marked.has(index) ? "hit" : ""}`}
                style={{ top: `${index * ROW}px` }}
                onClick={() => pick(one)}
                onContextMenu={(event) => {
                  if (one.stash) return menu(event, stashRowMenu(one));
                  // 提交推送了没有要问主机（「在网页查看提交」没推送的灰着）
                  event.preventDefault();
                  const [x, y] = [event.clientX, event.clientY];
                  void commitWebItems(one.id).then((web) => menuAt(x, y, commitMenu(one, web)));
                }}
              >
                <Graph row={one} width={width} />
                <span class="sj">
                  {one.stash && (
                    <span class="rchip stash">
                      <Icon name="box" />
                      {t("贮藏")}
                    </span>
                  )}
                  {(one.refs ?? []).map((label) => (
                    <Chip key={`${label.kind}:${label.name}`} label={label} />
                  ))}
                  <span class={`tx ${one.stash ? "mu" : ""}`}>{one.subject}</span>
                </span>
                <span class="au">
                  {!one.stash && <Who name={one.author} />}
                  <span>{one.author}</span>
                </span>
                <span class="tm">{when(one.time)}</span>
                <span class="id">{one.short}</span>
              </div>
            );
          })}
        </div>
      </div>
      <div class="hfoot">
        {foot}
        <span class="sp" />
        {row && (
          <button
            class="o"
            onClick={() => {
              localStorage.setItem("kuai.git.detail", open ? "0" : "1");
              setOpen(!open);
            }}
          >
            <Icon name={open ? "down" : "up"} />
            {open ? t("收起详情") : t("展开详情")}
          </button>
        )}
      </div>
      {row && (open || narrow.value) && <Detail key={row.id} path={path} row={row} focus={file} />}
      {picking && <FilePicker repo={path} onClose={() => setPicking(false)} />}
    </div>
  );
}

interface Commit {
  id: string;
  parents: string[];
  author: string;
  author_email: string;
  author_time: number;
  committer: string;
  committer_time: number;
  message: string;
}

/** 提交详情里改动的文件的右键菜单：文件历史、逐行追溯这个版本（删掉的追溯删除前的）、恢复、复制路径。 */
export function commitFileMenu(path: string, id: string, parent: string | undefined, file: Changed): MenuEntry[] {
  const deleted = file.status === "deleted";
  return [
    { text: t("文件历史"), icon: "clock", run: () => go(fileHistoryUrl(path, file.path)) },
    {
      text: deleted ? t("逐行追溯删除前的版本") : t("逐行追溯此版本"),
      disabled: deleted && !parent,
      run: () => go(blameUrl(path, deleted ? (file.old_path ?? file.path) : file.path, deleted ? parent : id)),
    },
    { sep: true },
    ...(deleted ? [] : [{ text: t("恢复到此提交中的版本…"), run: () => void restoreFile(path, file.path, id, false) } as MenuEntry]),
    { text: t("恢复到此提交之前的版本…"), run: () => void restoreFile(path, file.path, id, true) },
    { sep: true },
    { text: t("复制路径"), icon: "copy", run: () => void navigator.clipboard?.writeText(file.path) },
  ];
}

/** 下半：选中提交的作者、说明、哈希、改动的文件和选中文件的改动。`focus`：文件历史里先选中这个文件。 */
export function Detail(props: { path: string; row: DetailRow; focus?: string }) {
  const { path, row } = props;
  const [commit, setCommit] = useState<Commit | null>(null);
  const [files, setFiles] = useState<Changed[] | null>(null);
  const [file, setFile] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    live.call<{ items: Commit[] }>("repo.commit.get", { repo: path, ids: [row.id] }).then(
      (got) => !gone && setCommit(got.items[0] ?? null),
      () => undefined,
    );
    live.call<{ items: Changed[] }>("repo.diff.files", { repo: path, to: { commit: row.id } }).then(
      (got) => {
        if (gone) return;
        setFiles(got.items);
        const focus = props.focus && got.items.find((one) => one.path === props.focus || one.old_path === props.focus);
        if (!narrow.value || focus) setFile(focus ? focus.path : (got.items[0]?.path ?? null));
      },
      () => !gone && setFiles([]),
    );
    return () => {
      gone = true;
    };
  }, [row.id]);
  const picked = files?.find((one) => one.path === file);
  const author = commit?.author ?? row.author;
  const [subject, ...rest] = (commit?.message ?? row.subject).trimEnd().split("\n");
  const body = rest.join("\n").trim();
  const ends = { to: { commit: row.id } as End };
  const parent = row.parents[0];
  return (
    <div class={`hdet ${file ? "has-file" : ""}`}>
      <div class="hinfo">
        <div class="ar">
          <Who name={author} big />
          <div>
            <b>{author}</b>
            <span>
              {commit ? `${commit.author_email} · ` : ""}
              {when(commit?.author_time ?? row.time)}
            </span>
          </div>
        </div>
        <div class="msg">
          <b>{subject}</b>
          {body && <pre>{body}</pre>}
        </div>
        <div class="kv">
          <span class="k1">{t("哈希")}</span>
          <button
            class="v"
            title={row.id}
            onClick={() => {
              void navigator.clipboard?.writeText(row.id);
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1500);
            }}
          >
            {row.id.slice(0, 21)}
            <Icon name={copied ? "check" : "copy"} />
          </button>
        </div>
        {row.parents.length > 0 && (
          <div class="kv">
            <span class="k1">{t("父提交")}</span>
            <span class="v">
              {row.parents.map((one) => (
                <button key={one} class="lnk" onClick={() => go(gitUrl(path, `/commit/${one}`), true)}>
                  {one.slice(0, 7)}
                </button>
              ))}
            </span>
          </div>
        )}
        <div class="gs">{tf("改动的文件（{files}）", { files: files?.length ?? "…" })}</div>
        {(files ?? []).map((one) => (
          <FileRow
            key={one.path}
            file={one}
            on={one.path === file}
            onClick={() => setFile(one.path)}
            onMenu={(event) => menu(event, commitFileMenu(path, row.id, parent, one))}
          />
        ))}
      </div>
      {picked && (
        <FileDiffCard
          key={`${row.id}:${picked.path}`}
          repo={path}
          ends={ends}
          file={picked}
          sides={sidesOf(ends, picked, parent)}
          loading={tf("正在读取 {id} 的改动…", { id: row.short })}
          onClose={() => setFile(null)}
          onMenu={(event) => menu(event, commitFileMenu(path, row.id, parent, picked))}
        />
      )}
    </div>
  );
}
