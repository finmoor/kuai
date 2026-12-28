// 提交改了哪些文件（同电脑版 history/pane.rs 的 render_file_list）：过滤框、按目录或平铺；目录行写里面几个文件、一共增删几行。文件再多也
// 只画看得见的。详情的「提交」「改动」两处是同一份：过滤的字、收放、滚到哪都一样。
import { signal, type Signal } from "@preact/signals";
import { useMemo } from "preact/hooks";
import { dirSums, type Sum } from "./commitSplit";
import { file_tree_rows } from "./core/fr_web";
import { KindMark, PlusMinus, statusLetter } from "./GitDiff";
import { FileRow, type Changed } from "./GitFileDiff";
import { fileTree, type TreeRow, TreeToggle } from "./GitTree";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FilterField } from "./lay";
import { Rows } from "./rows";
import { menu, type MenuEntry } from "./ui";

/** 多过这么多个文件，目录一开始都收着 */
const MANY = 100;
const HIGH = 28;

export interface FilesState {
  /** 过滤框里的字：「全部文件」也用它，换提交照旧 */
  needle: Signal<string>;
  /** 和一开始不一样的目录：文件少时是收起的，多时是展开的 */
  turned: Signal<string[]>;
  top: { current: number };
}

export const filesState = (needle: Signal<string>): FilesState => ({ needle, turned: signal([]), top: { current: 0 } });

export function ChangedFiles(props: {
  files: Changed[];
  state: FilesState;
  /** 选中的那个；没给就都不点亮 */
  picked?: Signal<string | null>;
  open: (path: string) => void;
  menu: (path: string) => MenuEntry[];
}) {
  const { files, state } = props;
  const needle = state.needle.value.trim().toLowerCase();
  const turned = state.turned.value;
  const tree = fileTree.value;
  const listed = useMemo(() => (needle ? files.filter((one) => one.path.toLowerCase().includes(needle)) : files), [files, needle]);
  const sums = useMemo(
    () => (tree ? dirSums(listed.map((one) => ({ path: one.path, added: one.added, removed: one.removed, letter: statusLetter(one.status) }))) : new Map<string, Sum>()),
    [listed, tree],
  );
  const rows = useMemo(
    () => JSON.parse(file_tree_rows(listed.map((one) => one.path), tree, needle ? [] : turned, !needle && files.length > MANY)) as TreeRow[],
    [listed, tree, turned, needle],
  );
  const picked = props.picked?.value;
  // 点亮的那一行：文件自己，它在收着的目录里时是那个目录
  const lit = picked
    ? rows.findIndex((row) => (row.kind === "file" ? listed[row.index].path === picked : !row.open && picked.startsWith(`${row.path}/`)))
    : -1;
  const toggle = (dir: string) => {
    if (!needle) state.turned.value = turned.includes(dir) ? turned.filter((one) => one !== dir) : [...turned, dir];
  };
  return (
    <>
      <div class="cp-lh">
        <span class="sp">
          <FilterField
            value={state.needle.value}
            placeholder={t("过滤文件…")}
            onInput={(text) => {
              state.needle.value = text;
              state.top.current = 0;
            }}
          />
        </span>
        <TreeToggle />
      </div>
      {rows.length === 0 ? (
        <div class="cf-rows">{needle && <div class="ftnote">{t("没有匹配的文件")}</div>}</div>
      ) : (
        <Rows
          class="cf-rows"
          count={rows.length}
          high={HIGH}
          place={state.top}
          keep={picked ? { key: picked, index: lit } : undefined}
          draw={(index) => {
            const row = rows[index];
            if (row.kind === "file") {
              const file = listed[row.index];
              return (
                <FileRow
                  key={`f:${row.index}`}
                  file={file}
                  depth={tree ? row.depth : null}
                  on={index === lit}
                  onClick={() => props.open(file.path)}
                  onMenu={(event) => menu(event, props.menu(file.path))}
                />
              );
            }
            return <DirRow key={`d:${row.path}`} row={row} sum={sums.get(row.path)} on={index === lit} onClick={() => toggle(row.path)} />;
          }}
        />
      )}
    </>
  );
}

/** 一个目录：里面几个文件，一共增删几行，全是同一种改动时写那个字母。 */
function DirRow(props: { row: TreeRow & { kind: "dir" }; sum?: Sum; on: boolean; onClick: () => void }) {
  const { row, sum } = props;
  const n = row.files;
  const said = sum?.letter === "D" ? tf("{n} 个文件，全部删除", { n }) : sum?.letter === "A" ? tf("{n} 个文件，全部新增", { n }) : tf("{n} 个文件", { n });
  return (
    <div class={`ftrow dir ${props.on ? "on" : ""}`} style={{ paddingLeft: `${12 + row.depth * 14}px` }} title={row.path} onClick={props.onClick}>
      <Icon name={row.open ? "down" : "right"} class="cv" />
      <Icon name={row.open ? "folderOpen" : "folder"} class="fo" />
      <span class="nm">{row.label}</span>
      <span class="cf-n">{said}</span>
      <PlusMinus added={sum?.added} removed={sum?.removed} />
      <KindMark letter={sum?.letter ?? ""} />
    </div>
  );
}
