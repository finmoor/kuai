// 逐行追溯（同电脑版 fr-git/src/repo/blame.rs）：文件的每一行最后是哪个提交改的。一段连续同提交的行只在第一行写提交；
// 「更早的版本」往前追（选了行的追这一行，没选的追文件上一次改之前），「较新的版本」退回去。
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { gitUrl } from "./gitState";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { when } from "./GitLog";
import { useVisible } from "./GitFileDiff";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, go } from "./state";
import { menu, reason, say, type MenuEntry } from "./ui";

interface BlameCommit {
  id: string;
  author: string;
  time: number;
  summary: string;
  previous?: [string, string];
}

interface Line {
  commit: number;
  first: boolean;
  orig: number;
  text: string;
}

const ROW = 20;
const decoder = new TextDecoder("utf-8");

/** 往前追过的几步（「较新的版本」退回去）：仓库、路径、版本。只记这一页里点的。 */
const trail: { repo: string; path: string; rev?: string; line: number }[] = [];
/** 打开后先选中哪一行（追某一行时落在差不多的位置）。 */
let land: number | null = null;

function uncommitted(commit: BlameCommit): boolean {
  return /^0+$/.test(commit.id);
}

export function BlamePane(props: { repo: string; path: string; rev?: string }) {
  const { repo, path, rev } = props;
  const [data, setData] = useState<{ commits: BlameCommit[]; lines: Line[] } | null>(null);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<number | null>(null);
  const box = useRef<HTMLDivElement | null>(null);
  const [attach, first, last] = useVisible(data?.lines.length ?? 0, ROW);
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    setData(null);
    setError("");
    live.fetch("repo.blame", { repo, path, ...(rev ? { rev } : {}) }).then(
      (got) => {
        if (gone) return;
        const result = got.result as { commits: BlameCommit[]; lines: [number, number][] };
        // 各行的内容以换行隔开放在载荷里
        const parts: Uint8Array[] = [];
        let start = 0;
        const bytes = got.payload;
        for (let at = 0; at <= bytes.length; at++) {
          if (at === bytes.length || bytes[at] === 10) {
            parts.push(bytes.subarray(start, at));
            start = at + 1;
          }
        }
        let previous = -1;
        const lines = result.lines.map(([commit, orig], index) => {
          const line = { commit, first: commit !== previous, orig, text: decoder.decode(parts[index] ?? new Uint8Array()).replace(/\r$/, "") };
          previous = commit;
          return line;
        });
        setData({ commits: result.commits, lines });
        // 追某一行过来的：选中它在这一版里差不多的位置
        if (land !== null) {
          const target = land;
          land = null;
          const index = Math.max(0, Math.min(lines.length - 1, target - 1));
          setSelected(index);
          queueMicrotask(() => box.current && (box.current.scrollTop = Math.max(0, index * ROW - box.current.clientHeight / 3)));
        } else {
          setSelected(null);
        }
      },
      (err) => !gone && setError(tf("读取失败：{err}", { err: reason(err) })),
    );
    return () => {
      gone = true;
    };
  }, [repo, path, rev]);

  const width = useMemo(() => String(data?.lines.length ?? 0).length, [data]);
  const open = (next: { path: string; rev?: string; line: number }) => {
    trail.push({ repo, path, rev, line: (selected ?? 0) + 1 });
    land = next.line;
    go(blameUrl(repo, next.path, next.rev));
  };
  /** 追这一行更早的修改：改它的那个提交之前的版本。 */
  const earlierLine = (index: number) => {
    const line = data?.lines[index];
    const commit = line && data?.commits[line.commit];
    if (!line || !commit) return;
    if (uncommitted(commit)) return open({ path, rev: "HEAD", line: index + 1 });
    if (!commit.previous) {
      say({ text: tf("没有更早的版本，此文件由 {id} 添加。", { id: commit.id.slice(0, 8) }), info: true });
      return;
    }
    open({ path: commit.previous[1], rev: commit.previous[0], line: line.orig });
  };
  /** 没选行：看文件上一次改之前的版本（改名、只删了行的也认得）。 */
  const earlierFile = async () => {
    const live = connection();
    if (!live || !data) return;
    try {
      const page = await live.call<{ items: { id: string; parents: string[] }[] }>("repo.log", {
        repo,
        view: { file: path, ...(rev ? { refs: [rev] } : {}) },
        limit: 1,
      });
      const lastChange = page.items[0];
      if (!lastChange) return;
      const known = data.commits.find((one) => one.id === lastChange.id);
      const target = known ? known.previous : lastChange.parents.length > 0 ? ([`${lastChange.id}^`, path] as [string, string]) : undefined;
      if (!target) {
        say({ text: tf("没有更早的版本，此文件由 {id} 添加。", { id: lastChange.id.slice(0, 8) }), info: true });
        return;
      }
      open({ path: target[1], rev: target[0], line: 1 });
    } catch (err) {
      say({ text: tf("读取失败：{err}", { err: reason(err) }) });
    }
  };
  const newer = () => {
    const back = trail.pop();
    if (!back || back.repo !== repo) return;
    land = back.line;
    go(blameUrl(repo, back.path, back.rev), true);
  };
  const close = () => {
    trail.length = 0;
    go(fileHistoryUrl(repo, path));
  };
  const lineMenu = (index: number): MenuEntry[] => {
    const commit = data?.commits[data.lines[index]?.commit ?? -1];
    if (!commit) return [];
    const real = !uncommitted(commit);
    return [
      { text: t("追溯此行更早的修改"), run: () => earlierLine(index) },
      ...(real ? [{ text: t("在提交历史中查看"), icon: "commit", run: () => go(gitUrl(repo, `/commit/${commit.id}`)) } as MenuEntry] : []),
      ...(real ? [{ text: t("复制哈希"), icon: "copy", run: () => void navigator.clipboard?.writeText(commit.id) } as MenuEntry] : []),
    ];
  };
  const keys = (event: KeyboardEvent) => {
    if (!data) return;
    if (event.key === "Escape") return close();
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const next = Math.max(0, Math.min(data.lines.length - 1, (selected ?? -1) + (event.key === "ArrowDown" ? 1 : -1)));
      setSelected(next);
      const el = box.current;
      if (el && next * ROW < el.scrollTop) el.scrollTop = next * ROW;
      else if (el && (next + 1) * ROW > el.scrollTop + el.clientHeight) el.scrollTop = (next + 1) * ROW - el.clientHeight;
    }
    if (event.key === "Enter" && selected !== null) {
      const commit = data.commits[data.lines[selected].commit];
      if (commit && !uncommitted(commit)) go(gitUrl(repo, `/commit/${commit.id}`));
    }
  };
  const label = rev ? (/^[0-9a-f]{40}$/.test(rev) ? rev.slice(0, 8) : rev) : t("工作区");
  return (
    <div class="blame">
      <div class="fhist">
        <Icon name="eye" />
        <b>{t("逐行追溯")}</b>
        <span class="fp" title={path}>
          {path}
        </span>
        <span class="bl-rev">{label}</span>
        <span class="sp" />
        <button class="btn" disabled={!data} onClick={() => (selected !== null ? earlierLine(selected) : void earlierFile())}>
          {t("更早的版本")}
        </button>
        <button class="btn" disabled={!trail.some((one) => one.repo === repo)} onClick={newer}>
          {t("较新的版本")}
        </button>
        <button class="btn" onClick={close}>
          {t("关闭")}
        </button>
      </div>
      {error ? (
        <div class="empty">{error}</div>
      ) : !data ? (
        <div class="empty">{t("正在读取…")}</div>
      ) : (
        <div
          class="bl-body"
          tabIndex={0}
          onKeyDown={keys}
          ref={(el) => {
            box.current = el;
            attach(el);
          }}
        >
          <div style={{ height: `${data.lines.length * ROW}px`, position: "relative" }}>
            {data.lines.slice(first, last).map((line, offset) => {
              const index = first + offset;
              const commit = data.commits[line.commit];
              const fresh = commit && uncommitted(commit);
              return (
                <div
                  key={index}
                  class={`bl-row ${selected === index ? "on" : ""} ${line.first ? "first" : ""}`}
                  style={{ top: `${index * ROW}px` }}
                  onClick={() => setSelected(index)}
                  onDblClick={() => commit && !fresh && go(gitUrl(repo, `/commit/${commit.id}`))}
                  onContextMenu={(event) => {
                    setSelected(index);
                    menu(event, lineMenu(index));
                  }}
                >
                  <span class={`bl-who c${line.commit % 8}`} title={commit ? `${commit.id}\n${commit.author}\n${commit.summary}` : ""}>
                    {line.first && commit ? (
                      fresh ? (
                        <span class="bl-new">{t("未提交")}</span>
                      ) : (
                        <>
                          <span class="bl-id">{commit.id.slice(0, 7)}</span>
                          <span class="bl-tm">{when(commit.time)}</span>
                          <span class="bl-au">{commit.author}</span>
                          <span class="bl-sum">{commit.summary}</span>
                        </>
                      )
                    ) : null}
                  </span>
                  <span class="bl-no" style={{ width: `calc(${width}ch + 22px)` }}>
                    {index + 1}
                  </span>
                  <span class="bl-tx">{line.text}</span>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
