// 选择文件（同电脑版 fr-git/src/repo/file_picker.rs）：在仓库跟踪的文件和各级目录里找，回车或点一下看历史，
// 文件行尾「逐行追溯」。清单和筛选同电脑版（fr_core::file_pick）。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { PickIndex } from "./core/fr_web";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
import { autofocus, Dialog, reason } from "./ui";

/** 「文件历史…」：给哪个仓库选文件（框画在 CommandPalette.tsx） */
export const pickingFile = signal<string | null>(null);

export function FilePicker(props: { repo: string; onClose: () => void }) {
  const [index, setIndex] = useState<PickIndex | null>(null);
  const [error, setError] = useState("");
  const [typed, setTyped] = useState("");
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let gone = false;
    let made: PickIndex | null = null;
    void connection()
      ?.call<{ items: string[] }>("repo.files", { repo: props.repo, kind: "tracked" })
      .then(
        (got) => {
          if (gone) return;
          made = new PickIndex(JSON.stringify(got.items));
          setIndex(made);
        },
        (err) => !gone && setError(tf("无法读取文件列表：{err}", { err: reason(err) })),
      );
    return () => {
      gone = true;
      made?.free();
    };
  }, [props.repo]);
  const { rows, total } = index ? (JSON.parse(index.filter(typed)) as { rows: string[]; total: number }) : { rows: [], total: 0 };
  const selected = Math.min(at, Math.max(0, rows.length - 1));
  const open = (path: string | undefined, blame = false) => {
    if (!path) return;
    props.onClose();
    go(blame ? blameUrl(props.repo, path) : fileHistoryUrl(props.repo, path));
  };
  useEffect(() => setAt(0), [typed]);
  useEffect(() => {
    list.current?.querySelector(".fpk-row.on")?.scrollIntoView({ block: "nearest" });
  }, [selected]);
  const note: [string, boolean] | null = error
    ? [error, true]
    : !index
      ? [t("正在读取文件列表…"), false]
      : total === 0
        ? [t("没有匹配的文件"), false]
        : total > rows.length
          ? [tf("{total} 个匹配项 · 显示前 {shown} 个", { total, shown: rows.length }), false]
          : null;
  return (
    <Dialog title={t("选择文件")} onClose={props.onClose} width={640} class="fpk">
      <input
        ref={autofocus}
        class="field fpk-in"
        placeholder={t("文件名或路径关键字")}
        value={typed}
        spellcheck={false}
        onInput={(event) => setTyped(event.currentTarget.value)}
        onKeyDown={(event) => {
          const count = rows.length;
          if ((event.key === "ArrowDown" || event.key === "ArrowUp") && count > 0) {
            event.preventDefault();
            // 到头接着从另一头（同电脑版）
            setAt((selected + (event.key === "ArrowDown" ? 1 : count - 1)) % count);
          }
          if (event.key === "Enter" && !event.isComposing) open(rows[selected]);
        }}
      />
      <div class="fpk-list" ref={list}>
        {rows.map((path, ix) => {
          const dir = path.endsWith("/");
          return (
            <div key={path} class={`fpk-row ${ix === selected ? "on" : ""}`} title={path} onClick={() => open(path)}>
              {dir && <Icon name="folder" />}
              <span class="fpk-path">{path}</span>
              {/* 目录没有逐行追溯 */}
              {!dir && (
                <button
                  class="fpk-blame"
                  onClick={(event) => {
                    event.stopPropagation();
                    open(path, true);
                  }}
                >
                  {t("逐行追溯")}
                </button>
              )}
            </div>
          );
        })}
      </div>
      {note && <p class={`fpk-note ${note[1] ? "bad" : ""}`}>{note[0]}</p>}
    </Dialog>
  );
}
