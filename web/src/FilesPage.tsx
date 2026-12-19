// 文件页：左栏（仓库、过滤、已固定、打开的文件、目录树、传输），主区（标签、顶栏、编辑器或图片、状态条）。
// 布局照桌面端。编辑器（CodeMirror）用到时才加载。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { file_opening } from "./core/fr_web";
import {
  activeDoc,
  activeOf,
  anyDirty,
  checkActive,
  closeDoc,
  collapseAll,
  docs,
  download,
  downloadDir,
  dropped,
  filesUrl,
  filter,
  ftick,
  fullPath,
  join,
  keepMine,
  marks,
  matches,
  newDir,
  newFile,
  openFile,
  pickFiles,
  pinned,
  readInside,
  refresh,
  reload,
  remove,
  rename,
  reveal,
  save,
  setPreview,
  show,
  showIgnored,
  sizeText,
  split,
  takeWanted,
  toggleDir,
  toggleIgnored,
  togglePin,
  toggleWrap,
  transfers,
  treeError,
  treeLoaded,
  treeRows,
  upload,
  wrap,
  type Doc,
  type TreeRow,
} from "./filesState";
import { changes, gitUrl, nameOf, openRepo, pathOf, repoPath, repos, rtick, selected } from "./gitState";
import { lastRepo, NoRepo, rememberRepo } from "./RepoTabs";
import { fileHistoryUrl } from "./gitHistory";
import { fileIconOf, Icon } from "./icons";
import { DetailsButton, DetailsCard } from "./RepoDetails";
import { t, tf, tk } from "./i18n";
import { markdownFile } from "./md";
import { useKey } from "./keys";
import { generation, go, link, narrow, type Route } from "./state";
import { menu, type MenuEntry } from "./ui";

type FilesRoute = Extract<Route, { page: "files" }>;

/** 这一页看的是哪个仓库（路径）。 */
function repoOf(at: FilesRoute): string | null {
  return at.repo ? pathOf(at.repo) : lastRepo();
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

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

/** 打开查找条：Markdown 正预览着的先回到源文件。 */
function findInFile(doc: Doc): void {
  if (doc.kind !== "text") return;
  if (doc.preview) setPreview(doc, false);
  window.setTimeout(() => editorModule.value?.find(), 0);
}

// ---------- 菜单 ----------

const FOLD = "kuai.files.fold";

function useFold(): [(key: string) => boolean, (key: string) => void] {
  const [shut, setShut] = useState<Set<string>>(() => {
    try {
      return new Set(JSON.parse(localStorage.getItem(FOLD) ?? "[]") as string[]);
    } catch {
      return new Set();
    }
  });
  return [
    (key) => shut.has(key),
    (key) => {
      const next = new Set(shut);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      localStorage.setItem(FOLD, JSON.stringify([...next]));
      setShut(next);
    },
  ];
}

function newSession(repo: string, dir: string): void {
  go(`/new?dir=${encodeURIComponent(fullPath(repo, dir))}`);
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

function rootMenu(repo: string): MenuEntry[] {
  return [
    { text: t("新建文件…"), icon: "filePlus", run: () => void newFile("") },
    { text: t("新建文件夹…"), icon: "folder", run: () => void newDir("") },
    { text: t("上传文件…"), icon: "ul", run: () => upHere("") },
    { sep: true },
    { text: t("显示已忽略的文件"), on: showIgnored.value, run: toggleIgnored },
    { text: t("全部折叠"), run: collapseAll },
    { text: t("刷新"), icon: "refresh", run: () => refresh(true) },
    { sep: true },
    { text: t("新建会话"), icon: "term", run: () => newSession(repo, "") },
  ];
}

function rowMenu(repo: string, row: { path: string; dir: boolean }): MenuEntry[] {
  const { path } = row;
  const tail: MenuEntry[] = [
    { sep: true },
    { text: t("复制路径"), icon: "copy", run: () => copy(fullPath(repo, path)) },
    { text: t("复制相对路径"), run: () => copy(path) },
    { sep: true },
    { text: t("重命名…"), icon: "pen", run: () => void rename(path) },
    { text: t("删除…"), icon: "trash", danger: true, run: () => void remove(path, row.dir) },
  ];
  if (row.dir) {
    const isPinned = pinned().includes(path);
    return [
      { text: t("新建文件…"), icon: "filePlus", run: () => void newFile(path) },
      { text: t("新建文件夹…"), icon: "folder", run: () => void newDir(path) },
      { text: t("新建会话"), icon: "term", run: () => newSession(repo, path) },
      { sep: true },
      { text: t("上传文件…"), icon: "ul", run: () => upHere(path) },
      { text: t("下载（打包为 zip）"), icon: "dl", run: () => void downloadDir(path) },
      { sep: true },
      { text: isPinned ? t("取消固定") : t("固定"), icon: "pin", run: () => togglePin(path) },
      ...tail,
    ];
  }
  const items: MenuEntry[] = [
    { text: t("打开"), icon: "file", run: () => openFile(path, true) },
    { text: t("下载"), icon: "dl", run: () => void download(path) },
  ];
  if (marks.value.files[path]) {
    items.push({ text: t("在「本地修改」中查看改动"), icon: "branch", run: () => showChanges(repo, path) });
  }
  return [...items, ...tail];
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
      void dropped(event.dataTransfer!).then((picked) => upload(dir, picked));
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

function Section(props: { id: string; title: string; count?: number; bare?: boolean; shut: (key: string) => boolean; toggle: (key: string) => void; children: ComponentChildren }) {
  // 只有目录树一节时没有标题（同电脑版：有固定的目录、打开的文件时才分节）
  if (props.bare) return <>{props.children}</>;
  const closed = props.shut(props.id);
  return (
    <>
      <button class="gh2" onClick={() => props.toggle(props.id)}>
        <Icon name={closed ? "right" : "down"} />
        {props.title}
        <span class="n">{props.count || ""}</span>
      </button>
      {!closed && props.children}
    </>
  );
}

function Mark(props: { path: string }) {
  const mark = marks.value.files[props.path];
  return mark ? <span class={`fm ${mark[1]}`}>{mark[0]}</span> : null;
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

function TreeLine(props: { repo: string; row: TreeRow; active: string }) {
  const { row, repo } = props;
  const target = row.dir ? row.path : split(row.path)[0];
  const dirty = row.dir && marks.value.dirs.has(row.path);
  return (
    <button
      class={`tr ftr ${row.path === props.active ? "on" : ""} ${row.ignored ? "ign" : ""} ${row.dir && dropAt.value === row.path ? "drop" : ""}`}
      style={{ paddingLeft: `${10 + row.depth * 16}px` }}
      title={row.path}
      onClick={() => (row.dir ? toggleDir(row.path) : openFile(row.path, false))}
      onDblClick={() => !row.dir && openFile(row.path, true)}
      onContextMenu={(event) => menu(event, rowMenu(repo, row))}
      {...dropProps(target)}
    >
      {/* 同电脑版：目录只有箭头（链接多一个图标），文件只有按类型的图标 */}
      {row.dir && <Icon name={row.open ? "down" : "right"} class="cv" />}
      {row.dir ? row.link && <Icon name="folderSym" /> : <Icon name={row.link ? "fileSym" : fileIconOf(row.path)} />}
      <span class="nm">{row.name}</span>
      {dirty && <i class="dotm" />}
      {!row.dir && <Mark path={row.path} />}
      <Dots items={() => rowMenu(repo, row)} />
    </button>
  );
}

function Transfers() {
  const list = transfers.value;
  if (list.length === 0) return null;
  return (
    <div class="xfers">
      {list.map((one) => {
        const pct = one.size > 0 ? Math.floor((one.done / one.size) * 100) : 0;
        return (
          <div key={one.id} class="xfer">
            <div class="r">
              <Icon name={one.up ? "ul" : "dl"} />
              <b>{tf(one.up ? tk("正在上传 {name}") : tk("正在下载 {name}"), { name: one.name })}</b>
              <span class="sp" />
              <span class="pc">{one.total > 1 ? `${one.at} / ${one.total} · ` : ""}{pct}%</span>
              <button class="ib" title={t("取消")} onClick={one.cancel}>
                <Icon name="x" />
              </button>
            </div>
            <div class="bar">
              <i style={{ width: `${pct}%` }} />
            </div>
          </div>
        );
      })}
    </div>
  );
}

export function FilesSide(props: { at: FilesRoute }) {
  const path = repoOf(props.at);
  const [shut, toggle] = useFold();
  const doc = activeDoc();
  const active = doc?.path ?? "";
  const typed = filter.value;
  const filtering = typed.trim() !== "";
  const list = docs();
  const pins = pinned();
  const rows = path ? treeRows() : [];
  const broken = path ? treeError() : null;
  return (
    <div class="side gside fside">
      <div class="sbody" {...(path ? dropProps("") : {})}>
        {path && (
          <>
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
                      const first = matches()?.[0];
                      if (first) openFile(first.path, true);
                    }
                  }}
                />
              </label>
              <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, rootMenu(path))}>
                <Icon name="more" />
              </button>
            </div>
            {filtering ? (
              <Matches repo={path} active={active} />
            ) : (
              <>
                {pins.length > 0 && (
                  <Section id="pins" title={t("已固定")} count={pins.length} shut={shut} toggle={toggle}>
                    {pins.map((dir) => {
                      const [parent, name] = split(dir);
                      return (
                        <button
                          key={dir}
                          class="tr ftr"
                          title={dir}
                          onClick={() => {
                            reveal(join(dir, "·"));
                            document.querySelector(`.ftree [data-path="${CSS.escape(dir)}"]`)?.scrollIntoView({ block: "nearest" });
                          }}
                          onContextMenu={(event) => menu(event, rowMenu(path, { path: dir, dir: true }))}
                          {...dropProps(dir)}
                        >
                          <Icon name="pin" />
                          <span class="nm">{name}</span>
                          <span class="dir">{parent}</span>
                          <Dots items={() => rowMenu(path, { path: dir, dir: true })} />
                        </button>
                      );
                    })}
                  </Section>
                )}
                {list.length > 0 && (
                  <Section id="docs" title={t("打开的文件")} count={list.length} shut={shut} toggle={toggle}>
                    {list.map((one) => {
                      const [dir, name] = split(one.path);
                      return (
                        <button
                          key={one.path}
                          class={`tr ftr ${one.path === active ? "on" : ""} ${one.keep ? "" : "pv"}`}
                          title={one.path}
                          onClick={() => openFile(one.path, one.keep)}
                          onDblClick={() => openFile(one.path, true)}
                          onContextMenu={(event) => menu(event, rowMenu(path, { path: one.path, dir: false }))}
                        >
                          <Icon name={fileIconOf(one.path)} />
                          <span class="nm">{name}</span>
                          <span class="dir">{dir}</span>
                          {one.dirty && <i class="un" />}
                          <span
                            class="dots shut"
                            role="button"
                            title={t("关闭")}
                            onClick={(event) => {
                              event.stopPropagation();
                              void closeDoc(one.path);
                            }}
                          >
                            <Icon name="x" />
                          </span>
                        </button>
                      );
                    })}
                  </Section>
                )}
                <Section id="tree" title={t("文件")} bare={pins.length === 0 && list.length === 0} shut={shut} toggle={toggle}>
                  <div class={`ftree ${dropAt.value === "" ? "drop" : ""}`}>
                    {broken ? (
                      <div class="gnone">{broken}</div>
                    ) : !treeLoaded() ? (
                      <div class="gnone">{t("正在读取目录…")}</div>
                    ) : rows.length === 0 ? (
                      <div class="gnone">{t("此目录为空")}</div>
                    ) : (
                      rows.map((row) => (
                        <div key={row.path} data-path={row.path}>
                          <TreeLine repo={path} row={row} active={active} />
                        </div>
                      ))
                    )}
                  </div>
                </Section>
              </>
            )}
          </>
        )}
      </div>
      <Transfers />
    </div>
  );
}

function Matches(props: { repo: string; active: string }) {
  const found = matches();
  if (found === null) return <div class="gnone">{t("正在读取…")}</div>;
  if (found.length === 0) return <div class="gnone">{t("没有匹配的文件")}</div>;
  return (
    <div class="ftree">
      {found.map((one) => (
        <button
          key={one.path}
          class={`tr ftr ${one.path === props.active ? "on" : ""}`}
          title={one.path}
          onClick={() => openFile(one.path, false)}
          onDblClick={() => openFile(one.path, true)}
          onContextMenu={(event) => menu(event, rowMenu(props.repo, { path: one.path, dir: false }))}
        >
          <Icon name={fileIconOf(one.path)} />
          <span class="nm">{one.name}</span>
          <span class="dir">{one.dir}</span>
          <Mark path={one.path} />
        </button>
      ))}
    </div>
  );
}

// ---------- 主区 ----------

function Tabs() {
  const list = docs();
  const now = activeDoc();
  if (list.length === 0) return null;
  return (
    <div class="etabs ftabs">
      {list.map((doc) => (
        <button
          key={doc.path}
          class={`etab ${doc === now ? "on" : ""} ${doc.keep ? "" : "pv"} ${doc.dirty ? "dirty" : ""}`}
          title={doc.keep ? doc.path : `${doc.path}\n${t("预览：单击其他文件将替换此标签页。双击标签或编辑文件可保留。")}`}
          onClick={() => openFile(doc.path, doc.keep)}
          onDblClick={() => openFile(doc.path, true)}
          onAuxClick={(event) => {
            if (event.button === 1) void closeDoc(doc.path);
          }}
          onContextMenu={(event) => menu(event, [{ text: t("在目录树中显示"), run: () => reveal(doc.path) }, ...rowMenu(doc.repo, { path: doc.path, dir: false })])}
        >
          <Icon name={fileIconOf(doc.path)} />
          <span class="nm">{split(doc.path)[1]}</span>
          {doc.dirty && <i class="un" />}
          <span
            class="x"
            role="button"
            title={t("关闭")}
            onClick={(event) => {
              event.stopPropagation();
              void closeDoc(doc.path);
            }}
          >
            <Icon name="x" />
          </span>
        </button>
      ))}
    </div>
  );
}

/** 改动标记的字母写成标签上的字（逐个写出来：打包时按字面收译文）。 */
function tagText(letter: string): string {
  switch (letter) {
    case "U":
      return t("未跟踪");
    case "A":
      return t("新增");
    case "D":
      return t("已删除");
    case "R":
      return t("已重命名");
    case "!":
      return t("有冲突");
    default:
      return t("已修改");
  }
}

// 下面几个拿着同一个文件对象（原地改的）：各自订阅 ftick，不然属性没变时不重画

/** 顶栏（同电脑版 files_view.rs `render_files_head`）：左边面包屑「目录 / 文件名」（仓库名在标签行上）和
 * 状态，右边保存、改动、历史、新建会话、下载、「⋯」。没打开文件时写「未打开文件」，按钮变淡。 */
function DocHead(props: { doc?: Doc; repo: string }) {
  void ftick.value;
  const { doc, repo } = props;
  const [dir, name] = doc ? split(doc.path) : ["", ""];
  const mark = doc ? marks.value.files[doc.path] : undefined;
  const parts = dir ? dir.split("/") : [];
  const text = !!doc && doc.kind === "text" && doc.state === "ready";
  const more = (): MenuEntry[] =>
    doc
      ? [
          ...(text ? ([{ text: t("查找"), icon: "search", run: () => findInFile(doc) }, { text: t("在目录树中显示"), run: () => reveal(doc.path) }, { sep: true }] as MenuEntry[]) : []),
          { text: t("复制路径"), icon: "copy", run: () => copy(fullPath(repo, doc.path)) },
          { text: t("复制相对路径"), run: () => copy(doc.path) },
          { sep: true },
          { text: t("重命名…"), icon: "pen", run: () => void rename(doc.path) },
          { text: t("删除…"), icon: "trash", danger: true, run: () => void remove(doc.path, false) },
        ]
      : [];
  return (
    <div class="hd fhd">
      {/* 窄屏一次一栏：退回目录树 */}
      <button class="ib back" title={t("返回")} onClick={() => go(filesUrl(repo))}>
        <Icon name="left" />
      </button>
      {doc ? (
        <span class="crumb" title={fullPath(repo, doc.path)}>
          {parts.map((part, index) => (
            <span key={index} class="cseg">
              <button title={t("在目录树中显示")} onClick={() => reveal(join(parts.slice(0, index + 1).join("/"), "·"))}>
                {part}
              </button>
              <i class="csl">/</i>
            </span>
          ))}
          <b title={t("在目录树中显示")} onClick={() => reveal(doc.path)}>
            {name}
          </b>
        </span>
      ) : (
        <span class="crumb none">{t("未打开文件")}</span>
      )}
      {doc && doc.dirty && <span class="ftag pill">{t("未保存")}</span>}
      {doc && doc.gone && <span class="ftag pill del">{t("已删除")}</span>}
      {doc && doc.readonly && <span class="ftag pill">{t("只读")}</span>}
      {mark && !doc?.gone && <span class={`ftag pill ${mark[1]}`}>{tagText(mark[0])}</span>}
      <span class="sp" />
      {text && doc.markdown && (
        <span class="seg">
          <button class={doc.preview ? "" : "on"} onClick={() => setPreview(doc, false)}>
            {t("源文件")}
          </button>
          <button class={doc.preview ? "on" : ""} onClick={() => setPreview(doc, true)}>
            {t("预览")}
          </button>
        </span>
      )}
      <button
        class={`btn sv ${doc?.dirty || doc?.gone ? "pri" : ""}`}
        disabled={!text || !(doc?.dirty || doc?.gone) || doc.saving || !!doc.readonly}
        title={doc?.dirty || doc?.gone ? "Ctrl+S" : text ? t("无未保存的修改") : undefined}
        onClick={() => doc && void save(doc)}
      >
        {t("保存")}
      </button>
      <button class="ib" disabled={!mark} title={mark ? t("在「本地修改」中查看改动") : t("无未提交的改动")} onClick={() => doc && showChanges(repo, doc.path)}>
        <Icon name="fileDiff" />
      </button>
      <button class="ib" disabled={!doc} title={t("查看改过此文件的提交")} onClick={() => doc && go(fileHistoryUrl(repo, doc.path))}>
        <Icon name="clock" />
      </button>
      <button class="ib" title={doc ? t("在文件所在目录新建会话") : t("新建会话")} onClick={() => newSession(repo, dir)}>
        <Icon name="term" />
      </button>
      <button class="ib" disabled={!doc} title={t("下载")} onClick={() => doc && void download(doc.path)}>
        <Icon name="dl" />
      </button>
      <DetailsButton />
      <button class="ib" disabled={!doc} title={t("更多")} onClick={(event) => menu(event.currentTarget, more())}>
        <Icon name="more" />
      </button>
      <DetailsCard repo={repo} sub={!repos.value.some((one) => one.path === repo)} />
    </div>
  );
}

/** 改动的文件最多列几个（同电脑版） */
const EMPTY_MAX = 12;

/** 没打开文件时右边（同电脑版 `render_files_empty`）：列出改动的文件，点一个打开；删掉的打不开，不列。 */
function FilesEmpty() {
  const changed = Object.entries(marks.value.files).filter(([, mark]) => mark[0] !== "D");
  return (
    <div class="fempty">
      <div class="fe-box">
        <div class="fe-t">{t("暂无打开的文件")}</div>
        {changed.length > 0 && (
          <>
            <div class="fe-h">{tf("改动的文件 · {n}", { n: changed.length })}</div>
            {changed.slice(0, EMPTY_MAX).map(([path, mark]) => {
              const [dir, name] = split(path);
              return (
                <button key={path} class="fe-r" onClick={() => openFile(path, true)}>
                  <span class={`fm ${mark[1]}`}>{mark[0]}</span>
                  <span class="nm">{name}</span>
                  <span class="dir">{dir}</span>
                </button>
              );
            })}
            {changed.length > EMPTY_MAX && <div class="fe-h">{tf("另有 {n} 个", { n: changed.length - EMPTY_MAX })}</div>}
          </>
        )}
      </div>
    </div>
  );
}

function Banners(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  if (doc.conflict) {
    return (
      <div class="banner fban">
        <Icon name="warn" />
        <span class="why">{doc.gone ? t("磁盘文件已删除，仍有未保存的修改。") : t("其他程序已修改磁盘文件，与未保存的修改冲突。")}</span>
        <span class="bs">
          <button class="btn" disabled={doc.gone} onClick={() => reload(doc)}>
            {t("使用磁盘版本")}
          </button>
          <button class="btn" title={t("保存时将覆盖磁盘文件")} onClick={() => void keepMine(doc)}>
            {t("保留我的修改")}
          </button>
          <button class="btn pri" onClick={() => void save(doc, true)}>
            {t("覆盖保存")}
          </button>
        </span>
      </div>
    );
  }
  if (doc.gone) {
    return (
      <div class="banner fban">
        <Icon name="warn" />
        <span class="why">{doc.kind === "text" ? t("磁盘文件已删除，保存时将重新创建。") : t("磁盘文件已删除。")}</span>
        <span class="bs">
          <button class="btn" onClick={() => void closeDoc(doc.path)}>
            {t("关闭")}
          </button>
        </span>
      </div>
    );
  }
  if (doc.readonly && doc.state === "ready") {
    return (
      <div class="banner info fban muted">
        <Icon name="shield" />
        <span class="why">{doc.readonly}</span>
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

function Preview(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const box = useRef<HTMLDivElement>(null);
  const text = doc.read?.() ?? doc.text;
  const html = useMemo(() => markdownFile(text), [text]);
  const dir = split(doc.path)[0];
  // 仓库里的图片：读出来再显示
  useEffect(() => {
    const urls: string[] = [];
    let alive = true;
    for (const image of Array.from(box.current?.querySelectorAll<HTMLImageElement>("img[data-src]") ?? [])) {
      const target = resolve(dir, image.dataset.src ?? "");
      if (!target) continue;
      const how = JSON.parse(file_opening(target)) as { kind: string; mime?: string; limit: number };
      if (how.kind !== "image") continue;
      void readInside(target, how.limit).then((bytes) => {
        if (!alive || !bytes) return;
        const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: how.mime }));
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
          if (!anchor || /^[a-z][a-z0-9+.-]*:|^\/\//i.test(href)) return;
          // 仓库里的文件：在文件页打开；页内跳转不管
          event.preventDefault();
          const target = resolve(dir, href);
          if (target) openFile(target, true);
        }}
      />
    </div>
  );
}

function ImageView(props: { doc: Doc; onSize: (size: string) => void }) {
  return (
    <div class="fimg">
      <img
        src={props.doc.url}
        alt={split(props.doc.path)[1]}
        onLoad={(event) => props.onSize(`${event.currentTarget.naturalWidth} × ${event.currentTarget.naturalHeight}`)}
      />
    </div>
  );
}

function Card(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  return (
    <div class="fimg">
      <div class="fcard">
        <Icon name="file" />
        <h3>{split(doc.path)[1]}</h3>
        <p>
          {doc.label}
          {doc.stat ? ` · ${sizeText(doc.stat.size)}` : ""}
        </p>
        <button class="btn pri" onClick={() => void download(doc.path)}>
          <Icon name="dl" />
          {t("下载")}
        </button>
      </div>
    </div>
  );
}

function StatusBar(props: { doc: Doc; image: string }) {
  void ftick.value;
  const { doc } = props;
  const size = doc.stat ? sizeText(doc.stat.size) : "";
  if (doc.kind === "image") {
    return (
      <div class="fstat">
        <span>{props.image}</span>
        <span class="sp" />
        <span>{size}</span>
      </div>
    );
  }
  if (doc.kind !== "text") return null;
  return (
    <div class="fstat">
      {!doc.preview && <span>{tf("行 {line}，列 {column}", { line: doc.line, column: doc.col })}</span>}
      {!doc.preview && (
        <button onClick={toggleWrap}>{wrap.value ? t("自动换行：开") : t("自动换行：关")}</button>
      )}
      <span class="sp" />
      <span>{doc.encodingLabel}</span>
      <span>{doc.crlf ? "CRLF" : "LF"}</span>
      {doc.lang && <span>{doc.lang}</span>}
      <span>{size}</span>
    </div>
  );
}

function DocBody(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const [image, setImage] = useState("");
  if (doc.state === "loading" || doc.state === "idle") return <div class="empty">{t("正在读取文件…")}</div>;
  if (doc.state === "error") {
    return (
      <div class="empty">
        <div class="ferr">
          <span>{doc.error}</span>
          <button class="btn" onClick={() => reload(doc)}>
            {t("重试")}
          </button>
        </div>
      </div>
    );
  }
  let body: ComponentChildren;
  if (doc.kind === "card") body = <Card doc={doc} />;
  else if (doc.kind === "image") body = <ImageView doc={doc} onSize={setImage} />;
  else if (doc.markdown && doc.preview) body = <Preview doc={doc} />;
  else {
    loadEditor();
    const loaded = editorModule.value;
    body = loaded ? <loaded.default doc={doc} /> : <div class="empty" />;
  }
  return (
    <>
      <div class="fbody">{body}</div>
      <StatusBar doc={doc} image={image} />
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
    }
    // 别的页要跳到的行、要展开的目录
    takeWanted(path);
  }, [opened, path, at.path]);
  // 开着的文件被别的程序改了（内容变而改动类型没变的，仓库那边不推）：隔一会儿看一眼
  useEffect(() => {
    if (!opened || !live) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") checkActive();
    }, 3000);
    return () => window.clearInterval(timer);
  }, [opened, live]);
  // 有没保存的修改：关页面前问
  useEffect(() => {
    const ask = (event: BeforeUnloadEvent) => {
      if (!anyDirty()) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", ask);
    return () => window.removeEventListener("beforeunload", ask);
  }, []);
  // 保存、在文件里查找（编辑器里它自己认，交给它）；关闭当前文件；切换 Markdown 预览
  const inEditor = () => !!document.activeElement?.closest(".cm-editor");
  useKey("file.save", () => {
    const doc = activeDoc();
    if (!doc) return false;
    if (inEditor()) return false;
    void save(doc);
  });
  useKey("git.find", () => {
    const doc = activeDoc();
    if (!doc || doc.kind !== "text" || inEditor()) return false;
    findInFile(doc);
  });
  useKey("tab.close", () => {
    const doc = activeDoc();
    if (!doc) return false;
    void closeDoc(doc.path);
  });
  useKey("file.preview", () => {
    const doc = activeDoc();
    if (!doc || doc.kind !== "text" || !doc.markdown) return false;
    setPreview(doc, !doc.preview);
  });
  useEffect(() => {
    if (path) document.title = activeDoc() ? `${split(activeDoc()!.path)[1]} · ${nameOf(path)}` : nameOf(path);
  });
  if (!path) {
    return <NoRepo asked={at.repo} />;
  }
  const doc = activeDoc();
  const target = doc ? split(doc.path)[0] : "";
  return (
    <div
      class="fmain"
      {...dropProps(target)}
      onDragLeave={(event) => {
        if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node | null)) dropAt.value = null;
      }}
    >
      {/* 同电脑版：打开的文件只在左栏列；窄屏左栏收着，才在上面列一排 */}
      {narrow.value && <Tabs />}
      <DocHead doc={doc ?? undefined} repo={path} />
      {doc ? (
        // 横幅、内容、状态条在一个描边的圆角框里（同电脑版 files_view.rs）
        <div class="fframe">
          <Banners doc={doc} />
          <DocBody key={doc.path} doc={doc} />
        </div>
      ) : (
        <FilesEmpty />
      )}
      {dropAt.value !== null && dropAt.value === target && (
        <div class="fdrop">
          <span>{tf("松开以上传到 {place}", { place: target || nameOf(path) })}</span>
        </div>
      )}
    </div>
  );
}
