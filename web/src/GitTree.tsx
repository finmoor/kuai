// 提交详情里那个提交时的全部文件（同电脑版 commit_tree.rs）：「改动的文件｜全部文件」切换，全部文件按目录排、
// 目录先收着，过滤时全展开；点一个文件在右边看它那时的内容（只读），可以另存到这台电脑。
// 树的排法在核心（fr_core::file_tree），电脑版共用。

import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { file_tree_rows } from "./core/fr_web";
import { sizeText } from "./filesState";
import { useVisible } from "./GitFileDiff";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { languageOf, paint, type Token } from "./paint";
import { sink } from "./save";
import { connection } from "./state";
import { copyText, menu, reason, say } from "./ui";

/** 最多列这么多行：再多用过滤框找 */
const MAX_ROWS = 1500;
/** 预览最多读这么大 */
const MAX_PREVIEW = 4 * 1024 * 1024;
/** 另存时最多取这么大 */
const SAVE_MAX = 512 * 1024 * 1024;

type TreeRow =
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
        <Icon name="folderTree" />
      </button>
      <button class={`ib ${fileTree.value ? "" : "on"}`} aria-pressed={!fileTree.value} title={t("平铺显示")} onClick={() => setFileTree(false)}>
        <Icon name="list" />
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
  /** 目录行从多远缩进起（本地修改 10，提交详情 4） */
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
      <div key={`d:${row.path}`} class="ftrow dir" style={{ paddingLeft: `${(props.indent ?? 8) + row.depth * 14}px` }} title={row.path} onClick={() => toggle(row.path)}>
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

/** 按目录时文件那一行往右缩进多少（和目录行的箭头对齐）。 */
export function treeIndent(depth: number | null | undefined): Record<string, string> | undefined {
  // 同电脑版：8 + 每层 14，再空出箭头那么宽（12）和间隔（5）
  return depth === null || depth === undefined ? undefined : { paddingLeft: `${8 + depth * 14 + 17}px` };
}

/** 一个提交时的全部文件。 */
export function CommitTree(props: { repo: string; commit: string; picked: string | null; onPick: (path: string) => void }) {
  const { repo, commit } = props;
  const [paths, setPaths] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string[]>([]);
  const [needle, setNeedle] = useState("");
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    setPaths(null);
    setError(null);
    setOpen([]);
    live.call<{ items: string[] }>("repo.tree.list", { repo, rev: commit }).then(
      (got) => !gone && setPaths(got.items),
      (err) => !gone && setError(reason(err)),
    );
    return () => {
      gone = true;
    };
  }, [repo, commit]);
  const lower = needle.trim().toLowerCase();
  const shown = useMemo(() => (paths ?? []).filter((path) => !lower || path.toLowerCase().includes(lower)), [paths, lower]);
  // 过滤时全展开
  const rows = useMemo(() => JSON.parse(file_tree_rows(shown, true, lower ? [] : open, !lower)) as TreeRow[], [shown, open, lower]);
  const toggle = (dir: string) => setOpen((old) => (old.includes(dir) ? old.filter((one) => one !== dir) : [...old, dir]));
  return (
    <div class="ctree">
      <label class="gfilter">
        <Icon name="search" />
        <input type="text" placeholder={t("过滤文件…")} value={needle} spellcheck={false} onInput={(event) => setNeedle(event.currentTarget.value)} />
      </label>
      {error ? (
        <div class="dnote bad">{tf("读取文件清单失败：{err}", { err: error })}</div>
      ) : !paths ? (
        <div class="dnote">{t("正在读取文件清单…")}</div>
      ) : rows.length === 0 ? (
        <div class="dnote">{t("没有匹配的文件")}</div>
      ) : (
        <>
          {rows.slice(0, MAX_ROWS).map((row) =>
            row.kind === "dir" ? (
              <div key={`d:${row.path}`} class="ftrow dir" style={{ paddingLeft: `${4 + row.depth * 14}px` }} title={row.path} onClick={() => toggle(row.path)}>
                <Icon name={row.open ? "down" : "right"} class="cv" />
                <Icon name="folder" class="fo" />
                <span class="nm">{row.label}</span>
                <span class="n">{row.files}</span>
              </div>
            ) : (
              <TreeFile
                key={`f:${shown[row.index]}`}
                path={shown[row.index]}
                depth={row.depth}
                on={shown[row.index] === props.picked}
                onPick={props.onPick}
                onSave={() => void saveTreeFile(repo, commit, shown[row.index])}
              />
            ),
          )}
          {rows.length > MAX_ROWS && <div class="dnote">{tf("另有 {n} 项未显示", { n: rows.length - MAX_ROWS })}</div>}
        </>
      )}
    </div>
  );
}

function TreeFile(props: { path: string; depth: number; on: boolean; onPick: (path: string) => void; onSave: () => void }) {
  const name = props.path.slice(props.path.lastIndexOf("/") + 1);
  return (
    <div
      class={`ftrow file ${props.on ? "on" : ""}`}
      style={{ paddingLeft: `${4 + props.depth * 14 + 12 + 7}px` }}
      title={props.path}
      onClick={() => props.onPick(props.path)}
      onContextMenu={(event) =>
        menu(event, [
          { text: t("另存此版本…"), run: props.onSave },
          { sep: true },
          {
            text: t("复制路径"),
            run: () => void copyText(props.path),
          },
        ])
      }
    >
      <Icon name="file" class="fi" />
      <span class="nm">{name}</span>
    </div>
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

/** 右边预览提交里的一个文件（只读）。 */
export function TreePreview(props: { repo: string; commit: string; short: string; path: string; onClose: () => void }) {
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
    <div class="dcard tprev">
      <div class="dhd">
        <Icon name="fileText" class="fi" />
        <span class="nm" title={path}>
          {`${path} @ ${props.short}`}
        </span>
        <span class="sp" />
        <span class="acts">
          <button class="btn" onClick={() => void saveTreeFile(repo, commit, path)}>
            <Icon name="dl" />
            {t("另存为…")}
          </button>
          <button class="ib" title={t("关闭预览")} onClick={props.onClose}>
            <Icon name="x" />
          </button>
        </span>
      </div>
      {!now ? (
        <div class="dnote">{t("正在读取…")}</div>
      ) : now.note ? (
        <div class="dnote">{now.note}</div>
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
    </div>
  );
}
