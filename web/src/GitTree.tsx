// 改动的文件清单（平铺或按目录），和一个提交时的全部文件（同电脑版 commit_tree.rs）：按目录排、目录先收着，过滤时全
// 展开；点一个文件换成它那时的内容（只读），可以另存到这台电脑。树的排法在核心（fr_core::file_tree），电脑版共用。

import { type Signal, signal, useSignal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { file_tree_rows } from "./core/fr_web";
import { sizeText } from "./filesState";
import { FileName } from "./GitDiff";
import { useVisible } from "./GitFileDiff";
import { trackedFileMenu } from "./gitHistory";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FilterField, Note } from "./lay";
import { languageOf, paint, type Token } from "./paint";
import { Rows } from "./rows";
import { sink } from "./save";
import { connection, narrow } from "./state";
import { menu, reason, say } from "./ui";

/** 预览最多读这么大 */
const MAX_PREVIEW = 4 * 1024 * 1024;
/** 另存时最多取这么大 */
const SAVE_MAX = 512 * 1024 * 1024;

/** 核心 `file_tree::rows` 排好的一行。 */
export type TreeRow =
  | {
      kind: "dir";
      path: string;
      label: string;
      depth: number;
      files: number;
      open: boolean;
    }
  | { kind: "file"; index: number; depth: number };

// ---------- 改动的文件清单：平铺或按目录 ----------

const TREE_KEY = "kuai.git.fileTree";
/** 文件清单按目录排（本地修改、提交详情、比较三处共用，同电脑版设置 file_tree） */
export const fileTree = signal(localStorage.getItem(TREE_KEY) === "1");

export function setFileTree(on: boolean): void {
  fileTree.value = on;
  localStorage.setItem(TREE_KEY, on ? "1" : "0");
}

/** 清单标题行右边的两个按钮：按目录、平铺。 */
export function TreeToggle() {
  return (
    <span class="ttog">
      <button class={`ib ${fileTree.value ? "on" : ""}`} aria-pressed={fileTree.value} title={t("按目录显示")} onClick={() => setFileTree(true)}>
        <Icon name="listTree" />
      </button>
      <button class={`ib ${fileTree.value ? "" : "on"}`} aria-pressed={!fileTree.value} title={t("平铺显示")} onClick={() => setFileTree(false)}>
        <Icon name="listFlat" />
      </button>
    </span>
  );
}

/**
 * 文件清单：平铺时照原来的顺序，按目录时排成树（目录可收起，过滤时全展开）。`render` 画文件那一行，
 * `depth` 平铺时是 null（行里写目录），按目录时是第几层（行里只写名字）。`scroll`：清单自己滚，至少露出三行。
 */
export function FileList<T extends { path: string }>(props: {
  items: T[];
  filtering?: boolean;
  /** 目录行从多远缩进起（本地修改、比较 10，提交详情 12） */
  indent?: number;
  scroll?: boolean;
  render: (item: T, depth: number | null) => ComponentChildren;
}) {
  const [folded, setFolded] = useState<string[]>([]);
  const tree = fileTree.value;
  const paths = props.items.map((one) => one.path);
  const rows = useMemo(
    () => JSON.parse(file_tree_rows(paths, tree, props.filtering ? [] : folded, false)) as TreeRow[],
    [paths.join("\n"), tree, folded, props.filtering],
  );
  const toggle = (dir: string) => setFolded((old) => (old.includes(dir) ? old.filter((one) => one !== dir) : [...old, dir]));
  const list = rows.map((row) =>
    row.kind === "dir" ? (
      <div key={`d:${row.path}`} class="ftrow dir" style={{ paddingLeft: `${(props.indent ?? 10) + row.depth * 14}px` }} title={row.path} onClick={() => toggle(row.path)}>
        <Icon name={row.open ? "down" : "right"} class="cv" />
        <Icon name={row.open ? "folderOpen" : "folder"} class="fo" />
        <span class="nm">{row.label}</span>
        <span class="n">{row.files}</span>
      </div>
    ) : (
      props.render(props.items[row.index], tree ? row.depth : null)
    ),
  );
  // 至少露出几行：外面那一栏照它算自己最矮多高
  const box = useRef<HTMLDivElement>(null);
  const least = Math.min(3, rows.length);
  useLayoutEffect(() => {
    const outer = box.current?.parentElement;
    outer?.style.setProperty("--least", String(least));
    return () => outer?.style.removeProperty("--least");
  }, [least]);
  return props.scroll ? (
    <div class="grows" ref={box}>
      {list}
    </div>
  ) : (
    <>{list}</>
  );
}

/** 一个提交时的全部文件，和看到了哪：换个标签再回来接着看。 */
export interface TreeState {
  paths: string[] | null;
  error: string | null;
  open: string[];
  setOpen: (open: string[]) => void;
  /** 过滤框里的字 */
  needle: Signal<string>;
  top: { current: number };
}

/** `on` 以后才去读；`needle`：和改动的清单共用一个过滤框时给。 */
export function useCommitTree(repo: string, commit: string, on: boolean, needle?: Signal<string>): TreeState {
  const [paths, setPaths] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string[]>([]);
  const own = useSignal("");
  const top = useRef(0);
  const asked = useRef("");
  useEffect(() => {
    const key = `${repo}|${commit}`;
    const live = connection();
    if (!on || !live || asked.current === key) return;
    asked.current = key;
    setPaths(null);
    setError(null);
    setOpen([]);
    live.call<{ items: string[] }>("repo.tree.list", { repo, rev: commit }).then(
      (got) => asked.current === key && setPaths(got.items),
      (err) => {
        if (asked.current !== key) return;
        asked.current = "";
        setError(reason(err));
      },
    );
  }, [repo, commit, on]);
  return { paths, error, open, setOpen, needle: needle ?? own, top };
}

/** 一个提交时的全部文件；`picked` 是点开着的。 */
export function CommitTree(props: { repo: string; commit: string; state: TreeState; picked?: string | null; onPick: (path: string) => void }) {
  const { repo, commit, picked } = props;
  const { paths, error, open, setOpen, top } = props.state;
  const needle = props.state.needle.value;
  const lower = needle.trim().toLowerCase();
  const shown = useMemo(() => (paths ?? []).filter((path) => !lower || path.toLowerCase().includes(lower)), [paths, lower]);
  // 过滤时全展开
  const rows = useMemo(() => JSON.parse(file_tree_rows(shown, true, lower ? [] : open, !lower)) as TreeRow[], [shown, open, lower]);
  const toggle = (dir: string) => setOpen(open.includes(dir) ? open.filter((one) => one !== dir) : [...open, dir]);
  const said = (text: string, bad = false) => <div class={`ftnote ${bad ? "bad" : ""}`}>{text}</div>;
  const row = (index: number) => {
    const row = rows[index];
    if (row.kind === "dir") {
      return (
        <div
          key={`d:${row.path}`}
          class={`ftrow dir ${picked && !row.open && picked.startsWith(`${row.path}/`) ? "on" : ""}`}
          style={{ paddingLeft: `${12 + row.depth * 14}px` }}
          title={row.path}
          onClick={() => toggle(row.path)}
        >
          <Icon name={row.open ? "down" : "right"} class="cv" />
          <Icon name={row.open ? "folderOpen" : "folder"} class="fo" />
          <span class="nm">{row.label}</span>
          <span class="n">{row.files}</span>
        </div>
      );
    }
    const path = shown[row.index];
    return (
      <div
        key={`f:${path}`}
        class={`ftrow ${picked === path ? "on" : ""}`}
        style={{ paddingLeft: `${32 + row.depth * 14}px` }}
        title={path}
        onClick={() => props.onPick(path)}
        onContextMenu={(event) =>
          menu(event, [
            ...trackedFileMenu(repo, path, { rev: commit, restore: commit }),
            { sep: true },
            { text: t("另存此版本…"), run: () => void saveTreeFile(repo, commit, path) },
          ])
        }
      >
        <Icon name="file" class="fi" />
        <span class="nm">{path.slice(path.lastIndexOf("/") + 1)}</span>
      </div>
    );
  };
  return (
    <>
      <div class="ctf">
        <FilterField
          value={needle}
          placeholder={t("过滤文件…")}
          onInput={(text) => {
            top.current = 0;
            props.state.needle.value = text;
          }}
        />
      </div>
      {error || !paths || rows.length === 0 ? (
        <div class="ctree">{error ? said(tf("读取文件清单失败：{err}", { err: error }), true) : said(paths ? t("没有匹配的文件") : t("正在读取文件清单…"))}</div>
      ) : (
        <Rows key={lower} class="ctree" count={rows.length} high={narrow.value ? 40 : 28} place={top} draw={row} />
      )}
    </>
  );
}

/** 把提交里的一个文件存到这台电脑。 */
async function saveTreeFile(repo: string, commit: string, path: string): Promise<void> {
  const live = connection();
  if (!live) return;
  const name = path.slice(path.lastIndexOf("/") + 1);
  try {
    const got = await live.fetch("repo.blob.get", {
      repo,
      path,
      rev: commit,
      max_bytes: SAVE_MAX,
    });
    const result = got.result as { size: number; truncated?: boolean };
    if (result.truncated) throw new Error(tf("文件过大（{size}）", { size: sizeText(result.size) }));
    const out = await sink(name, false);
    if (!out) return;
    await out.write(got.payload);
    await out.close();
  } catch (err) {
    say({ text: tf("保存失败：{err}", { err: reason(err) }) });
  }
}

interface Shown {
  key: string;
  lines?: string[];
  note?: string;
}

const ROW = 20;
const decoder = new TextDecoder("utf-8");

/** 提交里的一个文件（只读）：上面一行返回（给了 `onClose`）、文件名、另存，下面是内容。 */
export function TreePreview(props: { repo: string; commit: string; path: string; onClose?: () => void }) {
  const { repo, commit, path } = props;
  const key = `${repo}|${commit}|${path}`;
  const [shown, setShown] = useState<Shown | null>(null);
  const [tokens, setTokens] = useState<Token[][] | null>(null);
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    setTokens(null);
    live
      .fetch("repo.blob.get", {
        repo,
        path,
        rev: commit,
        max_bytes: MAX_PREVIEW,
      })
      .then(
        (got) => {
          if (gone) return;
          const result = got.result as { size: number; truncated?: boolean };
          const bytes = got.payload;
          if (result.truncated)
            setShown({
              key,
              note: tf("文件过大（{size}）", { size: sizeText(result.size) }),
            });
          else if (bytes.subarray(0, 8000).includes(0)) setShown({ key, note: t("二进制文件") });
          else {
            const lines = decoder
              .decode(bytes)
              .replace(/\r?\n$/, "")
              .split(/\r?\n/);
            setShown({ key, lines });
            const language = languageOf(path);
            if (language) void paint(language, lines).then((done) => !gone && setTokens(done));
          }
        },
        (err) => !gone && setShown({ key, note: tf("无法读取：{err}", { err: reason(err) }) }),
      );
    return () => {
      gone = true;
    };
  }, [key]);
  const now = shown?.key === key ? shown : null;
  const count = now?.lines?.length ?? 0;
  const [attach, first, last] = useVisible(count, ROW);
  const width = String(count).length;
  return (
    <>
      <div class="tprev">
        {props.onClose && (
          <button class="ib" title={t("返回全部文件")} onClick={props.onClose}>
            <Icon name="arrowL" />
          </button>
        )}
        <FileName path={path} />
        <button class="ib" title={t("另存为…")} onClick={() => void saveTreeFile(repo, commit, path)}>
          <Icon name="dl" />
        </button>
      </div>
      {!now ? (
        <Note text={t("正在读取…")} />
      ) : now.note ? (
        <Note text={now.note} />
      ) : (
        <div class="dview tp-body" ref={attach}>
          <div style={{ height: `${count * ROW}px`, position: "relative" }}>
            {now.lines!.slice(first, last).map((line, offset) => {
              const index = first + offset;
              const parts = tokens?.[index];
              return (
                <div key={index} class="tp-row" style={{ top: `${index * ROW}px` }}>
                  <span class="n" style={{ width: `calc(${width}ch + 18px)` }}>
                    {index + 1}
                  </span>
                  <span class="tx">
                    {parts
                      ? parts.map(([text, kind], at) =>
                          kind ? (
                            <span key={at} class={`k-${kind}`}>
                              {text}
                            </span>
                          ) : (
                            text
                          ),
                        )
                      : line || " "}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </>
  );
}
