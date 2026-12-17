// 选择文件（同电脑版 fr-git/src/repo/file_picker.rs）：在仓库跟踪的文件里找，回车或点一下看文件历史，行尾「逐行追溯」。
import { useEffect, useRef, useState } from "preact/hooks";
import { FileIndex } from "./core/fr_web";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
import { autofocus, Dialog, reason } from "./ui";

interface Match {
  path: string;
  name: string;
  dir: string;
}

const SHOWN = 300;

export function FilePicker(props: { repo: string; onClose: () => void }) {
  const [index, setIndex] = useState<FileIndex | null>(null);
  const [count, setCount] = useState(0);
  const [error, setError] = useState("");
  const [typed, setTyped] = useState("");
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let gone = false;
    let made: FileIndex | null = null;
    void connection()
      ?.call<{ items: string[] }>("repo.files", { repo: props.repo, kind: "tracked" })
      .then(
        (got) => {
          if (gone) return;
          made = new FileIndex(JSON.stringify(got.items));
          setCount(got.items.length);
          setIndex(made);
        },
        (err) => !gone && setError(tf("无法读取文件列表：{err}", { err: reason(err) })),
      );
    return () => {
      gone = true;
      made?.free();
    };
  }, [props.repo]);
  const matches = index ? (JSON.parse(index.filter(typed)) as Match[]) : [];
  const open = (match: Match | undefined, blame = false) => {
    if (!match) return;
    props.onClose();
    go(blame ? blameUrl(props.repo, match.path) : fileHistoryUrl(props.repo, match.path));
  };
  useEffect(() => setAt(0), [typed]);
  useEffect(() => {
    list.current?.querySelector(".fpk-row.on")?.scrollIntoView({ block: "nearest" });
  }, [at]);
  const more = typed.trim() ? matches.length >= SHOWN : count > SHOWN;
  return (
    <Dialog title={t("选择文件")} onClose={props.onClose} wide>
      <input
        ref={autofocus}
        class="field fpk-in"
        placeholder={t("文件名或路径关键字")}
        value={typed}
        spellcheck={false}
        onInput={(event) => setTyped(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            setAt((old) => Math.max(0, Math.min(matches.length - 1, old + (event.key === "ArrowDown" ? 1 : -1))));
          }
          if (event.key === "Enter" && !event.isComposing) open(matches[at]);
        }}
      />
      <div class="fpk-list" ref={list}>
        {error ? (
          <div class="fpk-note bad">{error}</div>
        ) : !index ? (
          <div class="fpk-note">{t("正在读取文件列表…")}</div>
        ) : matches.length === 0 ? (
          <div class="fpk-note">{t("没有匹配的文件")}</div>
        ) : (
          matches.map((match, index) => (
            <div key={match.path} class={`fpk-row ${index === at ? "on" : ""}`} onMouseEnter={() => setAt(index)} onClick={() => open(match)}>
              <Icon name="file" />
              <span class="nm">{match.name}</span>
              <span class="dir">{match.dir}</span>
              <button
                class="fpk-blame"
                onClick={(event) => {
                  event.stopPropagation();
                  open(match, true);
                }}
              >
                {t("逐行追溯")}
              </button>
            </div>
          ))
        )}
      </div>
      {more && <p class="fpk-foot">{tf("{total} 个匹配项 · 显示前 {shown} 个", { total: typed.trim() ? `${SHOWN}+` : count, shown: SHOWN })}</p>}
    </Dialog>
  );
}
