// 文件页：左栏（过滤、已固定、打开的文件、目录树、传输），主区（顶栏，横幅、编辑器或图片、状态条）。
// 布局、菜单照电脑版 files_view.rs、files_ops.rs。编辑器（CodeMirror）用到时才加载。
import { signal } from "@preact/signals";
import type { ComponentChildren, RefObject } from "preact";
import { lazy, Suspense } from "preact/compat";
import { useEffect, useMemo, useRef } from "preact/hooks";
import { file_opening, markdown_front } from "./core/fr_web";
import {
  activeDoc,
  bump,
  activeOf,
  archiveOf,
  checkActive,
  checkOpener,
  closeDoc,
  collapseAll,
  dirKnown,
  docOf,
  docs,
  download,
  downloadDir,
  dropped,
  expandDir,
  filesUrl,
  filter,
  foldered,
  ftick,
  fullPath,
  ignoredUp,
  isArchive,
  isDir,
  keepMine,
  marks,
  matches,
  newDir,
  newFile,
  openFile,
  openerKey,
  openerOf,
  pickFiles,
  pickOpener,
  pickSheet,
  pinned,
  readActive,
  readInside,
  refresh,
  reload,
  remove,
  rename,
  render,
  reveal,
  save,
  saveTurn,
  setPreview,
  show,
  showIgnored,
  sizeText,
  split,
  statOf,
  takeWanted,
  toggleDir,
  toggleIgnored,
  togglePin,
  toggleWrap,
  transfers,
  treeError,
  treeLoaded,
  treeRows,
  twoSided,
  upload,
  UPLOAD_MAX,
  viaPlugin,
  type Doc,
  type Opening,
} from "./filesState";
import { changes, gitUrl, isPlain, nameOf, openRepo, pathOf, repoPath, repos, rtick, selected } from "./gitState";
import { findSubrepos, subrepos } from "./gitTrees";
import { FileName, KindMark } from "./GitDiff";
import { lastRepo, NoRepo, rememberRepo } from "./RepoTabs";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { Enlarge } from "./enlarge";
import { fileIconOf, Icon } from "./icons";
import { DetailsButton, DetailsCard } from "./RepoDetails";
import { t, tf } from "./i18n";
import { markdownFile } from "./md";
import { headingsOf, linesOf, OutlinePane, outlineOpen, reached, toggleOutline, useNav, useScrollNav, type Heading, type Nav } from "./Outline";
import { askFind, PreviewView } from "./PreviewView";
import { tally } from "./SheetView";
import { hint, useKey, withKey } from "./keys";
import { generation, go, link, narrow, type Route } from "./state";
import { termMenu } from "./termMenu";
import { commandItems } from "./pluginCommands";
import { copyText, fail, menu, type MenuEntry } from "./ui";

type FilesRoute = Extract<Route, { page: "files" }>;

/** 这一页看的是哪个仓库（路径）。 */
function repoOf(at: FilesRoute): string | null {
  return at.repo ? pathOf(at.repo) : lastRepo();
}

const copy = (text: string) => void copyText(text);

function opening(path: string): Opening {
  return JSON.parse(file_opening(path)) as Opening;
}

// ---------- 大纲 ----------

const NONE: Heading[] = [];
/** 一份文字的标题：显示着的那一份只认一遍。 */
let known: { text: string; rows: Heading[] } = { text: "", rows: NONE };

/** 正看着的内容有哪些标题：Markdown（两面都有）、插件转出来的 Markdown、网页。 */
function outlineOf(doc: Doc | undefined): Heading[] {
  if (doc?.state !== "ready") return NONE;
  let text = "";
  if ((doc.kind === "card" || viaPlugin(doc)) && doc.shown) {
    if (doc.shown.data.format === "html") return doc.shown.data.outline ?? NONE;
    if (doc.shown.data.format === "markdown") text = doc.shown.data.text ?? "";
  } else if (doc.kind === "text" && doc.markdown) text = doc.read?.() ?? doc.text;
  if (!text) return NONE;
  if (known.text !== text) known = { text, rows: headingsOf(text) };
  return known.rows;
}

const PdfView = lazy(() => import("./PdfView"));

// ---------- 编辑器（用到时才加载） ----------

type EditorModule = typeof import("./Editor");
const editorModule = signal<EditorModule | null>(null);
let editorLoading = false;

function loadEditor(): void {
  if (editorModule.value || editorLoading) return;
  editorLoading = true;
  import("./Editor").then(
    (loaded) => (editorModule.value = loaded),
    (err) => {
      editorLoading = false;
      console.error("editor", err);
    },
  );
}

/** 编辑器加载好了再做（查找、给焦点）；编辑器还没挂上时由它挂上后做。 */
function withEditor(run: (loaded: EditorModule) => void): void {
  loadEditor();
  let tries = 0;
  const attempt = () => {
    if (editorModule.value) run(editorModule.value);
    else if (++tries < 100) window.setTimeout(attempt, 50);
  };
  window.setTimeout(attempt, 0);
}

/** 打开查找条：Markdown 正预览着的先回到源文件。 */
function findInFile(doc: Doc): void {
  if (doc.kind !== "text") return;
  if (doc.preview) setPreview(doc, false);
  withEditor((loaded) => loaded.find());
}

/** 切换源文件、预览；切回源文件时焦点回编辑器（同电脑版）。 */
function showPreview(doc: Doc, on: boolean): void {
  setPreview(doc, on, true);
  if (!on) withEditor((loaded) => loaded.focus());
}

// ---------- 左栏的状态 ----------

const FOLD = "kuai.files.fold";

/** 收起的节（`pins`、`docs`、`tree`） */
const folded = signal<Set<string>>(
  (() => {
    try {
      return new Set(JSON.parse(localStorage.getItem(FOLD) ?? "[]") as string[]);
    } catch {
      return new Set<string>();
    }
  })(),
);

function setFold(key: string, shut: boolean): void {
  if (folded.value.has(key) === shut) return;
  const next = new Set(folded.value);
  if (shut) next.add(key);
  else next.delete(key);
  localStorage.setItem(FOLD, JSON.stringify([...next]));
  folded.value = next;
}

/** 树上选中的行（同电脑版 `files.selected`）：键盘、右键对着它，新建、上传落在它那里。 */
const treeSel = signal<string | null>(null);
/** 等它画出来再滚到的行：键盘移到的就近显示，定位的滚到中间 */
let pendingScroll: { path: string; block: ScrollLogicalPosition; at: number } | null = null;

function scrollLater(path: string, block: ScrollLogicalPosition): void {
  pendingScroll = { path, block, at: Date.now() };
}

/** 在树里显示出这个路径：各级上级展开，选中它，滚到中间（同电脑版 `reveal_in_tree`）。过滤着不动。 */
function selectInTree(path: string): void {
  if (filter.value.trim()) return;
  setFold("tree", false);
  reveal(path);
  treeSel.value = path;
  scrollLater(path, "center");
}

function focusTree(): void {
  window.setTimeout(() => document.querySelector<HTMLElement>(".ftree")?.focus({ preventScroll: true }), 0);
}

/** 点了固定的目录：清掉过滤，被忽略的打开显示，在树里显示出来、展开（同电脑版 `go_to_pinned_dir`）。 */
function goToPinned(dir: string): void {
  if (filter.value.trim()) filter.value = "";
  if (ignoredUp(dir) && !showIgnored.value) toggleIgnored();
  selectInTree(dir);
  expandDir(dir);
  focusTree();
}

/** 新建、上传落在哪：选中的目录，选中文件所在的目录，没选中是仓库根（同电脑版 `target_dir`）。 */
function targetDir(): string {
  const sel = treeSel.value;
  if (!sel) return "";
  // 压缩包里的只读：落在压缩包旁边
  const zip = archiveOf(sel);
  if (zip) return split(zip)[0];
  return isDir(sel) ? sel : split(sel)[0];
}

/** 到 Git 页「本地修改」看这个文件的改动。 */
function showChanges(repo: string, path: string): void {
  const now = changes.value;
  const area = now?.staged.some((row) => row.path === path) && !now.unstaged.some((row) => row.path === path) ? "staged" : "unstaged";
  selected.value = { area, path };
  go(gitUrl(repo));
}

function upHere(dir: string): void {
  void pickFiles().then((picked) => upload(dir, picked));
}

/** 在浏览器的新标签页里打开网页、SVG（同电脑版「在浏览器中打开」）：内容放进不同源的沙箱框里，
 * 页面的脚本碰不到 Kuai。开着的用编辑器里的文字。 */
function openInBrowser(path: string): void {
  const win = window.open("", "_blank");
  if (!win) return;
  const name = split(path)[1];
  const show = (html: string) => {
    if (win.closed) return;
    const page = win.document;
    page.title = name;
    const style = page.createElement("style");
    style.textContent = "html,body{margin:0;height:100%;background:#fff}iframe{display:block;border:0;width:100%;height:100%}";
    page.head.append(style);
    const frame = page.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts allow-forms allow-modals");
    frame.srcdoc = html;
    page.body.replaceChildren(frame);
    win.opener = null;
  };
  const open = docOf(path);
  if (open?.kind === "text" && open.state === "ready") return show(open.read?.() ?? open.text);
  void readInside(path, opening(path).limit).then((bytes) => {
    if (bytes) return show(new TextDecoder().decode(bytes));
    win.close();
    fail(tf("未找到 {path}", { path }));
  });
}

// ---------- 菜单（同电脑版） ----------

const isWeb = (path: string) => opening(path).web;
const isMarkdown = (path: string) => opening(path).markdown;

/** 网页多「在浏览器中打开」，Markdown、有插件能预览的文字多「打开预览」（电脑版 `open_items`）；不止一个插件能
 *  打开的多「打开方式」。 */
function openItems(path: string): MenuEntry[] {
  const items: MenuEntry[] = [];
  const by = openerOf(path);
  if (isWeb(path)) items.push({ text: t("在浏览器中打开"), run: () => openInBrowser(path) });
  if (isMarkdown(path) || (by.kind === "preview" && opening(path).kind === "text")) {
    items.push({ text: t("打开预览"), run: () => openFile(path, true, true) });
  }
  if (by.choices.length > 1) {
    items.push({
      text: t("打开方式"),
      children: by.choices.map((one) => ({ text: one.label, on: one.key === by.key, run: () => void pickOpener(by.extension, one.key) })),
    });
  }
  return items;
}

/** 在树里展开一个压缩包：清掉过滤，选中它。 */
function openArchive(path: string): void {
  if (filter.value.trim()) filter.value = "";
  if (ignoredUp(path) && !showIgnored.value) toggleIgnored();
  selectInTree(path);
  expandDir(path);
  focusTree();
}

/** 压缩包里的一行的右键菜单：只读，也没有历史。 */
function insideMenu(repo: string, row: { path: string; dir: boolean }): MenuEntry[] {
  const { path } = row;
  return [
    ...(row.dir ? [] : ([{ text: t("打开"), run: () => openFile(path, true) }, ...openItems(path), { sep: true }] as MenuEntry[])),
    { text: t("复制路径"), run: () => copy(fullPath(repo, path)) },
    { text: t("复制相对路径"), run: () => copy(path) },
    row.dir ? { text: t("下载（打包为 zip）"), run: () => void downloadDir(path) } : { text: t("下载…"), run: () => void download(path) },
  ];
}

/** 树的右键菜单（电脑版 `tree_menu`）：`row` 为空是空白处。 */
function treeMenu(repo: string, row: { path: string; dir: boolean } | null): MenuEntry[] {
  if (row && archiveOf(row.path)) return insideMenu(repo, row);
  const dir = !row ? "" : row.dir ? row.path : split(row.path)[0];
  // 不是仓库的目录没有历史
  const plain = isPlain(repo);
  const items: MenuEntry[] = [];
  if (row && !row.dir) {
    const { path } = row;
    const open = () => (isArchive(path) ? openArchive(path) : openFile(path, true));
    items.push({ text: t("打开"), run: open }, ...openItems(path), { sep: true });
    if (marks.value.files[path]) items.push({ text: t("查看改动"), run: () => showChanges(repo, path) });
    if (!plain) {
      items.push(
        { text: t("文件历史"), run: () => go(fileHistoryUrl(repo, path)) },
        { text: t("逐行追溯"), run: () => go(blameUrl(repo, path)) },
        { sep: true },
      );
    }
  }
  if (row?.dir && row.path) {
    const { path } = row;
    if (!plain) items.push({ text: t("目录历史"), run: () => go(fileHistoryUrl(repo, `${path}/`)) });
    items.push({ text: pinned().includes(path) ? t("取消固定") : t("固定"), run: () => togglePin(path) }, { sep: true });
  }
  items.push(
    { text: t("新建文件…"), run: () => void newFile(dir) },
    { text: t("新建文件夹…"), run: () => void newDir(dir) },
    { text: t("在此新建终端"), children: termMenu(fullPath(repo, dir), nameOf(repo)) },
    { text: t("上传文件…"), run: () => upHere(dir) },
  );
  if (!row) return items;
  const { path } = row;
  return [
    ...items,
    { sep: true },
    { text: t("复制路径"), run: () => copy(fullPath(repo, path)) },
    { text: t("复制相对路径"), run: () => copy(path) },
    row.dir ? { text: t("下载（打包为 zip）"), run: () => void downloadDir(path) } : { text: t("下载…"), run: () => void download(path) },
    { sep: true },
    { text: t("重命名…"), run: () => void rename(path) },
    { text: t("删除…"), run: () => void remove(path, row.dir) },
    ...(row.dir ? [] : commandItems({ kind: "file", path: fullPath(repo, path) })),
  ];
}

/** 左栏「更多」（电脑版 `files_more_menu`）：落在选中的位置。 */
function moreMenu(): MenuEntry[] {
  const dir = targetDir();
  return [
    { text: dir ? tf("位置：{dir}", { dir }) : t("位置：仓库根目录"), head: true },
    { text: t("新建文件…"), run: () => void newFile(dir) },
    { text: t("新建文件夹…"), run: () => void newDir(dir) },
    { text: t("上传文件…"), run: () => upHere(dir) },
    { sep: true },
    { text: t("显示已忽略的文件"), on: showIgnored.value, run: toggleIgnored },
    { text: t("全部折叠"), run: collapseAll },
    { text: t("刷新"), run: () => refresh(true) },
  ];
}

/** 顶栏「⋯」（电脑版 `file_head_menu`，服务器上的那份）。窄屏放不下的几个按钮收在这里。 */
function headMenu(repo: string, path: string): MenuEntry[] {
  const inside = archiveOf(path);
  const session: MenuEntry[] = narrow.value
    ? [{ text: t("在文件所在目录新建会话"), run: () => go(`/new?dir=${encodeURIComponent(fullPath(repo, split(inside || path)[0]))}`) }, { sep: true }]
    : [];
  if (inside) return [...session, ...insideMenu(repo, { path, dir: false }).slice(1)];
  return [
    ...session,
    ...(narrow.value && markOf(path) ? [{ text: t("查看改动"), run: () => showChanges(repo, path) }] : []),
    ...(narrow.value && !isPlain(repo) ? [{ text: t("文件历史"), run: () => go(fileHistoryUrl(repo, path)) }] : []),
    ...(isPlain(repo) ? [] : [{ text: t("逐行追溯"), run: () => go(blameUrl(repo, path)) }, { sep: true } as MenuEntry]),
    { text: t("复制路径"), run: () => copy(fullPath(repo, path)) },
    { text: t("复制相对路径"), run: () => copy(path) },
    { sep: true },
    ...openItems(path),
    { text: t("下载…"), run: () => void download(path) },
    { sep: true },
    { text: t("重命名…"), run: () => void rename(path) },
    { text: t("删除…"), run: () => void remove(path, false) },
    ...commandItems({ kind: "file", path: fullPath(repo, path) }),
  ];
}

/** 右键一行：先选中它，菜单对着它；不往外传（外面空白处有自己的菜单）。 */
function rowMenu(event: MouseEvent, repo: string, row: { path: string; dir: boolean }, select = true): void {
  event.stopPropagation();
  if (select) treeSel.value = row.path;
  menu(event, treeMenu(repo, row));
}

// ---------- 拖进来上传 ----------

/** 拖着文件停在哪个目录上（树上高亮它）；没拖是 null。 */
const dropAt = signal<string | null>(null);

function hasFiles(event: DragEvent): boolean {
  return !!event.dataTransfer && Array.from(event.dataTransfer.types).includes("Files");
}

/** 一处能放下文件的地方：拖到上面时记下目标目录，放下时上传。 */
function dropProps(dir: string) {
  return {
    onDragOver: (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      event.stopPropagation();
      event.dataTransfer!.dropEffect = "copy";
      if (dropAt.value !== dir) dropAt.value = dir;
    },
    onDrop: (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      event.stopPropagation();
      dropAt.value = null;
      void dropped(event.dataTransfer!, UPLOAD_MAX).then((picked) => upload(dir, picked));
    },
  };
}

// 拖出页面、拖完了：不再高亮
window.addEventListener("dragleave", (event) => {
  if (!event.relatedTarget) dropAt.value = null;
});
window.addEventListener("drop", () => (dropAt.value = null));
window.addEventListener("dragend", () => (dropAt.value = null));

// ---------- 左栏 ----------

/** 分节标题（电脑版 `files_group`）：点了收起、展开；收着时写个数。 */
function Group(props: { id: string; title: string; count?: number }) {
  const shut = folded.value.has(props.id);
  return (
    <button class="gh2 fgh" onClick={() => setFold(props.id, !shut)}>
      <span class="ght">{props.title}</span>
      {shut && props.count !== undefined && <span class="n">{props.count}</span>}
      <Icon name={shut ? "right" : "down"} class={shut ? "" : "rcv"} />
    </button>
  );
}

/** 改动的种类（[`KindMark`] 的字母），没改动是空的。 */
function markOf(path: string): string | undefined {
  return marks.value.files[path];
}

function Dots(props: { items: () => MenuEntry[] }) {
  return (
    <span
      class="dots"
      role="button"
      title={t("更多")}
      onClick={(event) => {
        event.stopPropagation();
        menu(event.currentTarget as HTMLElement, props.items());
      }}
    >
      <Icon name="more" />
    </span>
  );
}

/** 已固定（电脑版 `render_pinned_dirs`）：点了在树里显示出来、展开；行尾取消固定；目录没了画淡。 */
function PinnedDirs(props: { repo: string; dirs: string[] }) {
  void ftick.value;
  const shut = folded.value.has("pins");
  return (
    <>
      <Group id="pins" title={t("已固定")} count={props.dirs.length} />
      {!shut && (
        <div class="fpins">
          {props.dirs.map((dir) => {
            const [parent, name] = split(dir);
            const gone = treeLoaded() && !dirKnown(dir);
            return (
              <button
                key={dir}
                class={`tr ftr pr5 ${gone ? "gone" : ""}`}
                title={dir}
                onClick={() => goToPinned(dir)}
                onContextMenu={(event) => rowMenu(event, props.repo, { path: dir, dir: true }, false)}
              >
                <Icon name="folder" />
                <span class="nm sh">{name}</span>
                <span class="dir">{parent}</span>
                <span
                  class="fx"
                  role="button"
                  title={t("取消固定")}
                  onClick={(event) => {
                    event.stopPropagation();
                    togglePin(dir);
                  }}
                >
                  <Icon name="pinOff" />
                </span>
              </button>
            );
          })}
        </div>
      )}
    </>
  );
}

/** 打开的文件（电脑版 `render_open_files`）：最高占窗口三成，自己滚。行尾是改动的字母，没保存的是一个点，鼠标停上去
 * 换成 ×。 */
function OpenFiles(props: { repo: string; list: Doc[]; active: string }) {
  void ftick.value;
  const shut = folded.value.has("docs");
  return (
    <>
      <Group id="docs" title={t("打开的文件")} count={props.list.length} />
      {!shut && (
        <div class="fopen">
          {props.list.map((one) => {
            const [dir, name] = split(one.path);
            const mark = one.gone ? undefined : markOf(one.path);
            return (
              <button
                key={one.path}
                class={`tr ftr pr5 ${one.path === props.active ? "on" : ""}`}
                title={one.keep ? one.path : `${one.path}\n${t("预览：单击其他文件将替换此标签页。双击标签或编辑文件可保留。")}`}
                onClick={() => openFile(one.path, one.keep)}
                onDblClick={() => openFile(one.path, true)}
                onMouseDown={(event) => event.button === 1 && event.preventDefault()}
                onAuxClick={(event) => {
                  if (event.button === 1) void closeDoc(one.path);
                }}
                onContextMenu={(event) => rowMenu(event, props.repo, { path: one.path, dir: false }, false)}
              >
                <Icon name={fileIconOf(one.path)} />
                <span class={`nm sh ${one.keep ? "" : "pv"} ${one.gone ? "gone" : ""}`}>{name}</span>
                <span class="dir">{dir}</span>
                <span class="fend">
                  {mark && !one.dirty && <KindMark letter={mark} />}
                  <span
                    class={`fx ${one.dirty ? "dirty" : ""}`}
                    role="button"
                    title={withKey(t("关闭"), "tab.close")}
                    onClick={(event) => {
                      event.stopPropagation();
                      void closeDoc(one.path);
                    }}
                  >
                    {one.dirty && <i class="un" />}
                    <Icon name="x" />
                  </span>
                </span>
              </button>
            );
          })}
        </div>
      )}
    </>
  );
}

interface Line {
  path: string;
  name: string;
  depth: number;
  dir: boolean;
  open: boolean;
  link: boolean;
  repo: boolean;
  ignored: boolean;
  /** 当目录打开的文件（压缩包） */
  zip: boolean;
  /** 在压缩包里 */
  inside: boolean;
  /** 不是文件：正在读，或读不出来的原因 */
  note?: { text: string; bad: boolean };
  /** 过滤出来的：所在目录 */
  parent?: string;
}

const indent = (depth: number) => ({ paddingLeft: `${10 + depth * 14}px` });

/** 树上的一行（电脑版 `render_tree_rows`）。 */
function TreeLine(props: { repo: string; row: Line; active: string }) {
  const { row, repo } = props;
  if (row.note) {
    return (
      <div class={`fnote in ${row.note.bad ? "bad" : ""}`} style={indent(row.depth)}>
        <span>{row.note.text}</span>
      </div>
    );
  }
  const target = row.inside ? split(archiveOf(row.path))[0] : row.dir ? row.path : split(row.path)[0];
  const sel = treeSel.value === row.path;
  const here = !sel && row.path === props.active;
  const mark = row.dir ? undefined : markOf(row.path);
  const dirty = row.dir && marks.value.dirs.has(row.path);
  const glyph = row.dir ? (row.link ? "folderSym" : row.repo ? "folderGit" : null) : row.link ? "fileSym" : fileIconOf(row.path);
  return (
    <button
      data-path={row.path}
      tabIndex={-1}
      class={`tr ftr ${sel ? "on" : here ? "half" : ""} ${row.ignored ? "ign" : ""} ${row.dir && dropAt.value === row.path ? "drop" : ""}`}
      style={indent(row.depth)}
      title={row.path}
      onClick={() => {
        treeSel.value = row.path;
        press(row, false);
      }}
      onDblClick={() => !row.dir && !row.zip && openFile(row.path, true)}
      onContextMenu={(event) => rowMenu(event, repo, row)}
      {...dropProps(target)}
    >
      {(row.dir || (row.zip && !row.parent)) && <Icon name={row.open ? "down" : "right"} class="cv" />}
      {glyph && <Icon name={glyph} />}
      <span class="nm">{row.name}</span>
      {row.parent && (
        <span class="par">
          <bdi>{row.parent}</bdi>
        </span>
      )}
      {mark && <KindMark letter={mark} />}
      {dirty && <i class="dotm" />}
      <Dots items={() => treeMenu(repo, row)} />
    </button>
  );
}

/** 点了一行、在它上面按回车：目录、压缩包展开收起（过滤出来的压缩包回到树里展开），文件打开。 */
function press(row: Line, keep: boolean): void {
  if (row.zip && filter.value.trim()) openArchive(row.path);
  else if (row.dir || row.zip) toggleDir(row.path);
  else openFile(row.path, keep);
}

/** 树上（或过滤出来）现在列着的行。 */
function shownLines(): Line[] {
  if (!filter.value.trim()) return treeRows();
  return (matches() ?? []).map((one) => ({
    path: one.path,
    name: one.name,
    depth: 0,
    dir: false,
    open: false,
    link: false,
    repo: false,
    ignored: !!one.ignored,
    zip: foldered(one.name),
    inside: false,
    parent: one.dir || undefined,
  }));
}

/** 树上的键（电脑版 `tree_key`）：上下、翻页、首尾移动，左右收起、展开，回车打开，空格预览，F2 改名，Delete 删除。 */
function treeKey(event: KeyboardEvent): void {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  const rows = shownLines().filter((row) => !row.note);
  if (rows.length === 0) return;
  const at = rows.findIndex((row) => row.path === treeSel.value);
  const cur = at >= 0 ? at : null;
  const moveTo = (index: number) => {
    treeSel.value = rows[index].path;
    scrollLater(rows[index].path, "nearest");
  };
  const PAGE = 15;
  const row = cur === null ? null : rows[cur];
  switch (event.key) {
    case "ArrowDown":
      moveTo(cur === null ? 0 : Math.min(cur + 1, rows.length - 1));
      break;
    case "ArrowUp":
      moveTo(cur === null ? 0 : Math.max(cur - 1, 0));
      break;
    case "PageDown":
      moveTo(cur === null ? 0 : Math.min(cur + PAGE, rows.length - 1));
      break;
    case "PageUp":
      moveTo(cur === null ? 0 : Math.max(cur - PAGE, 0));
      break;
    case "Home":
      moveTo(0);
      break;
    case "End":
      moveTo(rows.length - 1);
      break;
    case "ArrowRight":
      if (!(row?.dir || row?.zip) || row.open) return;
      press(row, false);
      break;
    case "ArrowLeft": {
      if (!row) return;
      if (row.open) toggleDir(row.path);
      else {
        // 已经收着的目录、文件：跳到上一层
        const parent = rows.findIndex((one) => one.path === split(row.path)[0]);
        if (parent >= 0) moveTo(parent);
      }
      break;
    }
    case "Enter":
    case " ":
      if (!row) return;
      press(row, event.key === "Enter");
      break;
    case "F2":
      if (!row || row.inside) return;
      void rename(row.path);
      break;
    case "Delete":
      if (!row || row.inside) return;
      void remove(row.path, row.dir);
      break;
    default:
      return;
  }
  event.preventDefault();
  event.stopPropagation();
}

/** 目录树（或过滤结果）：拖文件进来，停在行上传到那个目录，停在空白处传到仓库根；空白处右键是仓库根的菜单。 */
function Tree(props: { repo: string; active: string }) {
  const { repo } = props;
  const filtering = filter.value.trim() !== "";
  const broken = treeError();
  const rows = shownLines();
  const found = filtering ? matches() : [];
  let body: ComponentChildren;
  if (broken) {
    body = (
      <>
        <div class="fnote bad">{tf("读取目录失败：{err}", { err: broken })}</div>
        <button class="btn xs fnb" onClick={() => refresh(true)}>
          {t("重试")}
        </button>
      </>
    );
  } else if (!treeLoaded() && link.value.phase !== "live") {
    body = <div class="fnote">{t("正在连接…")}</div>;
  } else if (!treeLoaded() || found === null) {
    body = <div class="fnote">{filtering ? t("正在读取…") : t("正在读取目录…")}</div>;
  } else if (rows.length === 0 && filtering) {
    body = <div class="fnote">{t("没有匹配的文件")}</div>;
  } else if (rows.length === 0) {
    // 空仓库：看得见的地方给「新建文件…」
    body = (
      <>
        <div class="fnote">{t("此目录为空")}</div>
        <button class="btn sm fnb" onClick={() => void newFile(targetDir())}>
          <Icon name="filePlus" />
          {t("新建文件…")}
        </button>
      </>
    );
  } else body = rows.map((row) => <TreeLine key={row.path} repo={repo} row={row} active={props.active} />);
  return (
    <div
      class={`ftree ${dropAt.value === "" ? "drop" : ""}`}
      tabIndex={0}
      onKeyDown={treeKey}
      onContextMenu={(event) => menu(event, treeMenu(repo, null))}
      {...dropProps("")}
    >
      {body}
    </div>
  );
}

/** 传输（电脑版 `render_transfers`）：每个一条，名字、取消，进度条，已传和总共。 */
function Transfers() {
  const list = transfers.value;
  if (list.length === 0) return null;
  return (
    <div class="xfers">
      {list.map((one) => {
        const ratio = one.size > 0 ? Math.min(1, one.done / one.size) : 0;
        const label = one.up
          ? one.at === 0
            ? t("正在准备上传…")
            : one.total > 1
              ? tf("正在上传 {name}（{n}/{count}）", { name: one.name, n: one.at, count: one.total })
              : tf("正在上传 {name}", { name: one.name })
          : tf("正在下载 {name}", { name: one.name });
        return (
          <div key={one.id} class="xfer">
            <div class="r">
              <span class="lb" title={label}>
                {label}
              </span>
              <button class="ib" title={t("取消")} onClick={one.cancel}>
                <Icon name="x" />
              </button>
            </div>
            <div class="bar">
              <i style={{ width: `${Math.max(ratio, 0.02) * 100}%` }} />
            </div>
            <div class="xdt">{one.size > 0 ? `${sizeText(one.done)} / ${sizeText(one.size)} · ${Math.round(ratio * 100)}%` : ""}</div>
          </div>
        );
      })}
    </div>
  );
}

export function FilesSide(props: { at: FilesRoute }) {
  const path = repoOf(props.at);
  const doc = activeDoc();
  const active = doc?.path ?? "";
  const typed = filter.value;
  const list = docs();
  const pins = pinned();
  const live = link.value.phase === "live";
  // 换了仓库：选中的行不算了
  useEffect(() => {
    treeSel.value = null;
    pendingScroll = null;
  }, [path]);
  // 子仓库：树上换图标、不跟着仓库根的忽略规则变淡
  useEffect(() => {
    if (path && live && subrepos.value[path] === undefined) void findSubrepos(path);
  }, [path, live]);
  // 要滚到的行画出来了：滚过去
  useEffect(() => {
    const want = pendingScroll;
    if (!want) return;
    const row = document.querySelector(`.ftree [data-path="${CSS.escape(want.path)}"]`);
    if (row) {
      row.scrollIntoView({ block: want.block });
      pendingScroll = null;
    } else if (Date.now() - want.at > 5000) pendingScroll = null;
  });
  if (!path) return <div class="side gside fside" />;
  const grouped = pins.length > 0 || list.length > 0;
  const treeOpen = !grouped || !folded.value.has("tree");
  return (
    <div class="side gside fside">
      <div class="sbody fsb">
        <div class="ffil">
          <label class="gfilter">
            <Icon name="search" />
            <input
              type="text"
              placeholder={t("按名称或路径过滤文件…")}
              value={typed}
              spellcheck={false}
              onInput={(event) => (filter.value = event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape") filter.value = "";
                if (event.key === "Enter") {
                  const first = shownLines()[0];
                  if (first && filter.value.trim()) press(first, true);
                }
              }}
            />
            {typed && (
              <button class="gclear" title={t("清除")} onClick={() => (filter.value = "")}>
                <Icon name="x" />
              </button>
            )}
          </label>
          <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, moreMenu())}>
            <Icon name="more" />
          </button>
        </div>
        {pins.length > 0 && <PinnedDirs repo={path} dirs={pins} />}
        {list.length > 0 && <OpenFiles repo={path} list={list} active={active} />}
        {grouped && <Group id="tree" title={t("文件")} />}
        {treeOpen && <Tree repo={path} active={active} />}
      </div>
      <Transfers />
    </div>
  );
}

// ---------- 主区 ----------

/** 改动的状态写成字（同电脑版：重命名、删除这些都写「已修改」；逐个写出来，打包时按字面收译文）。 */
function tagText(letter: string): string {
  switch (letter) {
    case "U":
      return t("未跟踪");
    case "A":
      return t("新增");
    case "!":
      return t("有冲突");
    default:
      return t("已修改");
  }
}

// 下面几个拿着同一个文件对象（原地改的）：各自订阅 ftick，不然属性没变时不重画

/** 顶栏（电脑版 `render_files_head`）：面包屑（点一段在树里显示）和状态，右边「源文件｜预览」、改动、历史、
 * 新建会话（网页多「在浏览器中打开」）、详情面板、「⋯」，最后是保存；插件预览着的改不了，换成前面的「下载…」。 */
function DocHead(props: { doc?: Doc; repo: string }) {
  void ftick.value;
  const { doc, repo } = props;
  const zip = doc ? archiveOf(doc.path) : "";
  const dir = doc ? split(zip || doc.path)[0] : "";
  const mark = doc ? markOf(doc.path) : undefined;
  const parts = doc ? doc.path.split("/") : [];
  const text = !!doc && doc.kind === "text" && doc.state === "ready";
  const turned = doc?.kind === "image" && doc.state === "ready" && !!doc.turns;
  const canSave = !!doc && !doc.saving && ((text && !doc.readonly && (doc.dirty || doc.gone)) || (turned && !doc.fixed));
  const heads = outlineOf(doc).length > 0;
  const saving = !!doc?.saving;
  const saveTip = turned && doc?.fixed ? doc.fixed : canSave ? hint("file.save") || undefined : text && !doc.readonly && !doc.saving ? t("无未保存的修改") : undefined;
  const by = doc?.by.plugin ? tf("由 {plugin} 预览", { plugin: doc.by.plugin }) : undefined;
  const shown = doc?.state === "ready" && doc.kind === "card" && !!doc.shown;
  return (
    <div class="hd fhd">
      {/* 窄屏一次一栏：退回目录树 */}
      <button class="ib back" title={t("返回")} onClick={() => go(filesUrl(repo))}>
        <Icon name="left" />
      </button>
      <span class="crumb">
        {doc ? (
          parts.map((part, index) => {
            const last = index === parts.length - 1;
            const target = parts.slice(0, index + 1).join("/");
            return (
              <span key={index} class={`cseg ${last ? "last" : ""}`}>
                {index > 0 && <i class="csl">/</i>}
                <span class="cpt" title={t("在目录树中显示")} onClick={() => selectInTree(target)}>
                  {part}
                </span>
              </span>
            );
          })
        ) : (
          <span class="none">{t("未打开文件")}</span>
        )}
      </span>
      <span class="fsts">
        {shown && <span title={by}>{t("预览")}</span>}
        {doc?.dirty && <span class="un">{t("未保存")}</span>}
        {doc?.gone && <span>{t("已删除")}</span>}
        {doc?.readonly && <span>{t("只读")}</span>}
        {mark && !doc?.gone && <span class={mark === "!" ? "w" : ""}>{tagText(mark)}</span>}
      </span>
      <span class="sp" />
      {text && twoSided(doc) && (
        <span class="seg">
          <button class={doc.preview ? "" : "on"} title={doc.preview ? hint("file.preview") || undefined : undefined} onClick={() => doc.preview && showPreview(doc, false)}>
            {t("源文件")}
          </button>
          <button class={doc.preview ? "on" : ""} title={doc.preview ? by : hint("file.preview") || by} onClick={() => !doc.preview && showPreview(doc, true)}>
            {t("预览")}
          </button>
        </span>
      )}
      {(heads || (doc?.markdown && doc.kind === "text")) && (
        <button class={`ib ${heads && outlineOpen() ? "on" : ""}`} disabled={!heads} title={heads ? t("大纲") : t("此文件没有标题")} aria-pressed={heads && outlineOpen()} onClick={() => toggleOutline()}>
          <Icon name="listTree" />
        </button>
      )}
      {shown && (
        <button class="fbtn" onClick={() => void download(doc.path)}>
          <Icon name="download" />
          {t("下载…")}
        </button>
      )}
      <button class="ib w" disabled={!mark} title={mark ? t("在「本地修改」中查看改动") : t("无未提交的改动")} onClick={() => doc && showChanges(repo, doc.path)}>
        <Icon name="fileDiff" />
      </button>
      <button class="ib w" disabled={!doc || isPlain(repo) || !!zip} title={t("查看改过此文件的提交")} onClick={() => doc && go(fileHistoryUrl(repo, doc.path))}>
        <Icon name="fileClock" />
      </button>
      <button
        class="ib w"
        title={doc ? t("在文件所在目录新建会话") : t("新建会话")}
        onClick={(event) => menu(event.currentTarget, termMenu(fullPath(repo, dir), nameOf(repo)), { end: true })}
      >
        <Icon name="squarePen" />
      </button>
      {doc && isWeb(doc.path) && (
        <button class="ib w" title={t("在浏览器中打开")} onClick={() => openInBrowser(doc.path)}>
          <Icon name="globe" />
        </button>
      )}
      <DetailsButton />
      <button class="ib" disabled={!doc} title={t("更多")} onClick={(event) => doc && menu(event.currentTarget, headMenu(repo, doc.path), { end: true })}>
        <Icon name="more" />
      </button>
      {doc && !shown && (
        <button class={`btn fsave ${canSave || saving ? "pri" : ""}`} disabled={!canSave} title={saveTip} onClick={() => void (turned ? saveTurn(doc) : save(doc))}>
          {t("保存")}
        </button>
      )}
    </div>
  );
}

/** 改动的文件最多列几个（同电脑版） */
const EMPTY_MAX = 12;

/** 没打开文件时右边（电脑版 `render_files_empty`）：列出改动的文件（按路径排），点一个预览打开，删掉的打不开、不列；
 * 最后「新建文件…」。仓库是空的说「此目录为空」。 */
function FilesEmpty() {
  void ftick.value;
  if (treeLoaded() && !filter.value.trim() && treeRows().length === 0) {
    return (
      <div class="fe-none">
        <Icon name="files" />
        <b>{t("此目录为空")}</b>
        <button class="btn pri" onClick={() => void newFile(targetDir())}>
          <Icon name="filePlus" />
          {t("新建文件…")}
        </button>
      </div>
    );
  }
  const changed = Object.entries(marks.value.files)
    .filter(([, mark]) => mark !== "D")
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  return (
    <div class="fempty">
      <div class="fe-box">
        <div class="fe-t">{t("暂无打开的文件")}</div>
        {changed.length > 0 && (
          <>
            <div class="fe-h">{tf("改动的文件 · {n}", { n: changed.length })}</div>
            {changed.slice(0, EMPTY_MAX).map(([path, mark]) => (
              <button key={path} class="fe-r" onClick={() => openFile(path, false)}>
                <FileName path={path} />
                <KindMark letter={mark} />
              </button>
            ))}
            {changed.length > EMPTY_MAX && <div class="fe-more">{tf("另有 {n} 个", { n: changed.length - EMPTY_MAX })}</div>}
          </>
        )}
        <button class="btn fe-new" onClick={() => void newFile(targetDir())}>
          {t("新建文件…")}
        </button>
      </div>
    </div>
  );
}

/** 横幅（电脑版 `render_file_banner`）：图标、说明，按钮跟在后面。 */
function Banners(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  if (doc.conflict) {
    return (
      <div class="fban">
        <Icon name="warn" />
        <span class="why">{doc.gone ? t("磁盘文件已删除，仍有未保存的修改。") : t("其他程序已修改磁盘文件，与未保存的修改冲突。")}</span>
        <button class="btn sm" disabled={doc.gone} onClick={() => reload(doc)}>
          {t("使用磁盘版本")}
        </button>
        <button class="btn sm" title={t("保存时将覆盖磁盘文件")} onClick={() => void keepMine(doc)}>
          {t("保留我的修改")}
        </button>
        <button class="btn sm pri" onClick={() => void save(doc, true)}>
          {t("覆盖保存")}
        </button>
      </div>
    );
  }
  if (doc.gone) {
    return (
      <div class="fban">
        <Icon name="warn" />
        <span class="why">{doc.kind === "text" ? t("磁盘文件已删除，保存时将重新创建。") : t("磁盘文件已删除。")}</span>
        <button class="btn sm" onClick={() => void closeDoc(doc.path)}>
          {t("关闭")}
        </button>
      </div>
    );
  }
  if (doc.readonly && doc.kind === "text" && doc.state === "ready") {
    return (
      <div class="fban ro">
        <Icon name="lock" />
        <span class="why">{doc.readonly}</span>
      </div>
    );
  }
  // 插件转的是主机上存着的那份
  if (doc.dirty && viaPlugin(doc)) {
    return (
      <div class="fban ro">
        <Icon name="info" />
        <span class="why">{t("预览不含未保存的修改。")}</span>
        <button class="btn sm" disabled={doc.saving} onClick={() => void save(doc)}>
          {t("保存")}
        </button>
      </div>
    );
  }
  return null;
}

/** Markdown 里的相对地址换成仓库里的路径；指到仓库外面、不是相对地址的是 null。 */
function resolve(dir: string, href: string): string | null {
  if (!href || /^([a-z][a-z0-9+.-]*:|\/\/|#)/i.test(href)) return null;
  let clean = href.replace(/[?#].*$/, "");
  try {
    clean = decodeURIComponent(clean);
  } catch {
    // 保持原样
  }
  const parts = clean.startsWith("/") ? [] : dir.split("/").filter(Boolean);
  for (const part of clean.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (parts.length === 0) return null;
      parts.pop();
    } else parts.push(part);
  }
  return parts.length ? parts.join("/") : null;
}

/** 点了预览里指向仓库里的链接（电脑版 `open_md_link`）：目录在树里显示、展开，Markdown 打开成预览，
 * 别的文件在编辑器里打开，没有的报「未找到」。 */
async function openLink(path: string): Promise<void> {
  try {
    const stat = await statOf(path);
    if (stat.dir || (stat.exists && isArchive(path))) {
      selectInTree(path);
      expandDir(path);
    } else if (stat.exists) openFile(path, true, isMarkdown(path));
    else fail(tf("未找到 {path}", { path }));
  } catch {
    fail(tf("未找到 {path}", { path }));
  }
}

function Preview(props: { doc: Doc; nav?: Nav }) {
  void ftick.value;
  const { doc } = props;
  return <Rendered doc={doc} text={doc.read?.() ?? doc.text} nav={props.nav} />;
}

/** 排好的 Markdown：文件自己的，或插件转出来的（`box` 给查找用）。相对地址照文件所在的目录算。 */
function Rendered(props: { doc: Doc; text: string; box?: RefObject<HTMLDivElement | null>; nav?: Nav }) {
  const { doc, text } = props;
  const own = useRef<HTMLDivElement>(null);
  const box = props.box ?? own;
  // 开头的 front matter 不排：排版器会把它当成标题
  const html = useMemo(() => markdownFile(text.slice(markdown_front(text))), [text]);
  useScrollNav(
    props.nav,
    () => box.current?.parentElement ?? null,
    () => {
      const all = box.current?.querySelectorAll("h1,h2,h3,h4,h5,h6") ?? [];
      return (props.nav?.rows ?? []).map((row) => all[row.nth] ?? null);
    },
    [html],
  );
  const dir = split(doc.path)[0];
  // 仓库里的图片：读出来再显示
  useEffect(() => {
    const urls: string[] = [];
    let alive = true;
    for (const image of Array.from(box.current?.querySelectorAll<HTMLImageElement>("img[data-src]") ?? [])) {
      const target = resolve(dir, image.dataset.src ?? "");
      if (!target) continue;
      const how = opening(target);
      if (how.kind === "opaque") continue;
      void readInside(target, how.limit).then((bytes) => {
        if (!alive || !bytes) return;
        const url = URL.createObjectURL(new Blob([bytes as BlobPart], how.mime ? { type: how.mime } : {}));
        urls.push(url);
        image.src = url;
      });
    }
    return () => {
      alive = false;
      for (const url of urls) URL.revokeObjectURL(url);
    };
  }, [html, dir]);
  return (
    <div class="mdv">
      <div
        class="md"
        ref={box}
        dangerouslySetInnerHTML={{ __html: html }}
        onClick={(event) => {
          const anchor = (event.target as HTMLElement).closest("a");
          const href = anchor?.getAttribute("href") ?? "";
          // 网址在新标签页开（链接自己带着）；页内跳转不管
          if (!anchor || /^[a-z][a-z0-9+.-]*:|^\/\//i.test(href)) return;
          event.preventDefault();
          const target = resolve(dir, href);
          if (target) void openLink(target);
        }}
      />
    </div>
  );
}

/** 图片（电脑版 `render_image`）：在原处缩放、拖动、左右转；转过的能存回文件，存不回的按钮灰着、写明原因。 */
function ImageView(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const turned = !!doc.turns;
  return (
    <Enlarge
      inline
      url={doc.url}
      alt={split(doc.path)[1]}
      turns={doc.turns ?? 0}
      onRotate={(turns) => {
        doc.turns = turns;
        bump();
      }}
      onSize={(dims) => {
        doc.dims = dims;
        bump();
      }}
      tools={
        turned && (
          <>
            <i />
            <button class="tx pri" disabled={!!doc.fixed || doc.saving} title={doc.fixed || t("保存旋转后的图片")} onClick={() => void saveTurn(doc)}>
              {t("保存")}
            </button>
          </>
        )
      }
    />
  );
}

/** 不在这里显示的文件（电脑版 `render_opaque`）：是什么、多大，给出下载。 */
function Card(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const zip = doc.by.kind === "files" && isArchive(doc.path);
  return (
    <div class="fimg">
      <div class="fcard">
        <div class="fch">
          <span class="fci">
            <Icon name={fileIconOf(doc.path)} />
          </span>
          <span class="fcn">
            <b title={split(doc.path)[1]}>{split(doc.path)[1]}</b>
            <small>
              {doc.label}
              {doc.stat ? ` · ${sizeText(doc.stat.size)}` : ""}
            </small>
          </span>
        </div>
        {doc.note && <p>{doc.note}</p>}
        <div class="fca">
          {zip && (
            <button class="btn sm pri" onClick={() => openArchive(doc.path)}>
              {t("在目录树中展开")}
            </button>
          )}
          <button class={zip ? "btn sm" : "btn sm pri"} onClick={() => void download(doc.path)}>
            {t("下载…")}
          </button>
        </div>
      </div>
    </div>
  );
}

/** 状态条（电脑版 `render_file_status`）：左边行列、自动换行，右边编码、换行符、语言、大小；别的只有大小，预览着的
 * 左边写几行、几页。读的时候、读不了时空着。 */
function StatusBar(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const size = doc.stat ? sizeText(doc.stat.size) : "";
  const ready = doc.state === "ready";
  const turned = doc.kind === "card" || viaPlugin(doc);
  // 预览着的：几行、几页，哪些没给全
  const note = ready && turned && doc.shown ? [doc.shown.layout.sheets[doc.shown.sheet]?.note, doc.shown.layout.note].filter(Boolean).join(" · ") : "";
  const plain = ready && doc.kind === "text" && !turned;
  const { dims } = doc;
  const about =
    !ready ? "" : doc.kind === "pdf" ? (doc.pages ? tf("共 {n} 页", { n: doc.pages }) : "") : doc.kind === "image" && dims ? ((doc.turns ?? 0) % 2 ? `${dims.h} × ${dims.w}` : `${dims.w} × ${dims.h}`) : "";
  return (
    <div class="fstat">
      {plain && (
        <>
          <span>{tf("行 {line}，列 {column}", { line: doc.line, column: doc.col })}</span>
          <button onClick={() => toggleWrap(doc)}>{doc.wrap ? t("自动换行：开") : t("自动换行：关")}</button>
        </>
      )}
      {about && <span>{about}</span>}
      {note && (
        <span class="fnt" title={note}>
          {note}
        </span>
      )}
      {turned && tally.value && <span>{tally.value}</span>}
      <span class="sp" />
      {plain && (
        <>
          <span>{doc.encodingLabel}</span>
          <span>{doc.crlf ? "CRLF" : "LF"}</span>
          {doc.lang && <span>{doc.lang}</span>}
        </>
      )}
      {ready && <span>{size}</span>}
    </div>
  );
}

/** 源文件那一面和大纲接上：看到哪一节照编辑器最上面的一行，点了跳到那一行。 */
function useSourceNav(doc: Doc, nav: Nav, on: boolean): void {
  const lines = useMemo(() => (on ? linesOf(doc.read?.() ?? doc.text, nav.rows) : []), [on, nav.rows]);
  const top = doc.top ?? 1;
  useEffect(() => {
    if (on) nav.at.value = reached(lines, top);
  }, [on, lines, top]);
  useEffect(() => {
    if (!on) return;
    const jump = (row: Heading) => {
      doc.goto = { line: lines[nav.rows.indexOf(row)] ?? 1, col: 1, top: true };
      bump();
    };
    nav.jump.current = jump;
    return () => {
      if (nav.jump.current === jump) nav.jump.current = null;
    };
  }, [on, lines]);
}

function DocBody(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const nav = useNav(outlineOf(doc));
  const source = doc.state === "ready" && doc.kind === "text" && !doc.preview;
  useSourceNav(doc, nav, source);
  let body: ComponentChildren;
  if (doc.state === "loading" || doc.state === "idle") body = <div class="fnote2">{t("正在读取文件…")}</div>;
  else if (doc.state === "error") {
    body = (
      <div class="fnote2 bad">
        <span>{doc.error}</span>
        <button class="btn sm" onClick={() => reload(doc)}>
          {t("重试")}
        </button>
      </div>
    );
  } else if ((doc.kind === "card" || viaPlugin(doc)) && doc.shown) {
    body = <PreviewView path={doc.path} shown={doc.shown} onSheet={(at) => pickSheet(doc, at)} nav={nav} rendered={(text, box) => <Rendered doc={doc} text={text} box={box} nav={nav} />} />;
  } else if (viaPlugin(doc) && doc.noview) {
    body = (
      <div class="fnote2 bad">
        <span>{doc.noview}</span>
        <button class="btn sm" onClick={() => void render(doc)}>
          {t("重试")}
        </button>
      </div>
    );
  } else if (viaPlugin(doc)) body = <div class="fnote2">{t("正在读取文件…")}</div>;
  else if (doc.kind === "card") body = <Card doc={doc} />;
  else if (doc.kind === "image") body = <ImageView doc={doc} />;
  else if (doc.kind === "pdf") {
    body = (
      <Suspense fallback={<div class="fnote2">{t("正在读取文件…")}</div>}>
        <PdfView doc={doc} />
      </Suspense>
    );
  } else if (doc.markdown && doc.preview) body = <Preview doc={doc} nav={nav} />;
  else {
    loadEditor();
    const loaded = editorModule.value;
    body = loaded ? <loaded.default doc={doc} /> : <div class="empty" />;
  }
  // 预览 Markdown 时不要状态条：行列、编码说的是源文件
  const rendered = doc.state === "ready" && doc.kind === "text" && doc.markdown && doc.preview && !viaPlugin(doc);
  return (
    <>
      <div class="fbody">
        {body}
        {nav.rows.length > 0 && outlineOpen() && <OutlinePane nav={nav} />}
      </div>
      {!rendered && <StatusBar doc={doc} />}
    </>
  );
}

export function FilesPage(props: { at: FilesRoute }) {
  const { at } = props;
  const path = repoOf(at);
  const round = generation.value;
  const live = link.value.phase === "live";
  // 宽屏上 `/files` 直接到上次看的仓库、上次看的文件
  useEffect(() => {
    if (!at.repo && path && !narrow.value) go(filesUrl(path, activeOf(path)), true);
  }, [at.repo, path, narrow.value]);
  useEffect(() => {
    if (!path || !live) return;
    rememberRepo(path);
    const close = openRepo(path);
    refresh(true);
    return close;
  }, [path, round, live]);
  // 仓库有动静（主机推来的、切回页面时重读的）：重读树、核对开着的文件
  const beat = rtick.value;
  useEffect(() => {
    if (path && live) refresh();
  }, [beat]);
  // 地址里的文件：打开它（后退、前进、粘贴的地址）。仓库换好了再开
  const opened = !!path && repoPath.value === path;
  useEffect(() => {
    if (!opened) return;
    if (at.path) {
      const now = activeDoc();
      if (now?.path !== at.path || now.state === "idle") show(at.path, false);
    } else readActive();
    // 别的页要跳到的行、要展开的目录：在树上选中、定位
    const want = takeWanted(path);
    if (want?.path) selectInTree(want.path);
  }, [opened, path, at.path]);
  // 插件变了、换了一个打开它
  const opener = openerKey.value;
  useEffect(checkOpener, [opener]);
  // 开着的文件被别的程序改了（内容变而改动类型没变的，仓库那边不推）：隔一会儿看一眼
  useEffect(() => {
    if (!opened || !live) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") checkActive();
    }, 3000);
    return () => window.clearInterval(timer);
  }, [opened, live]);
  // 保存、在文件里查找（编辑器里它自己认，交给它；没有文字时到左栏的过滤框）；关闭当前文件；切换 Markdown 预览
  const inEditor = () => !!document.activeElement?.closest(".cm-editor");
  useKey("file.save", () => {
    const doc = activeDoc();
    if (!doc) return false;
    if (inEditor()) return false;
    void (doc.kind === "image" ? saveTurn(doc) : save(doc));
  });
  useKey("git.find", () => {
    const doc = activeDoc();
    if (inEditor()) return false;
    // 纯文字的预览整个都在页面上：用浏览器自己的查找
    if (doc?.state === "ready" && doc.shown && (doc.kind === "card" || viaPlugin(doc))) return askFind(doc.shown) ? undefined : false;
    if (!doc || doc.kind !== "text" || doc.state !== "ready") {
      const box = document.querySelector<HTMLInputElement>(".ffil input");
      if (!box) return false;
      box.focus();
      box.select();
      return;
    }
    findInFile(doc);
  });
  useKey("tab.close", () => {
    const doc = activeDoc();
    if (!doc) return false;
    void closeDoc(doc.path);
  });
  useKey("file.preview", () => {
    const doc = activeDoc();
    if (!doc || !twoSided(doc)) return false;
    showPreview(doc, !doc.preview);
  });
  useEffect(() => {
    if (path) document.title = activeDoc() ? `${split(activeDoc()!.path)[1]} · ${nameOf(path)}` : nameOf(path);
  });
  if (!path) {
    return <NoRepo asked={at.repo} />;
  }
  const doc = activeDoc();
  return (
    <div class="fmain">
      <DocHead doc={doc ?? undefined} repo={path} />
      <div class="fcon">
        {doc ? (
          <>
            <Banners doc={doc} />
            <DocBody key={doc.path} doc={doc} />
          </>
        ) : (
          <FilesEmpty />
        )}
        <DetailsCard repo={path} sub={!repos.value.some((one) => one.path === path)} />
      </div>
    </div>
  );
}
