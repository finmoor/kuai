// 逐行追溯（同电脑版 fr-git/src/repo/blame.rs）：文件的每一行最后是哪个提交改的。一段连续同提交的行只在第一行写提交；
// 点一行到提交历史里看那个提交。「更早的版本」往前追（选了行的追这一行，没选的追文件上一次改之前），「较新的版本」
// 退回去。键盘：上下键、PageUp、PageDown、Home、End 换行，回车跳到提交，Esc 关闭（回到打开它的地方）。
import { effect } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { gitUrl } from "./gitState";
import { blameUrl, fileHistoryUrl } from "./gitHistory";
import { useVisible } from "./GitFileDiff";
import { t, tf } from "./i18n";
import { connection, go, route, via } from "./state";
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

const ROW = 22;
/** 一行最多显示这么多字符 */
const MAX_CHARS = 2000;
/** PageUp、PageDown 一次挪几行 */
const PAGE = 20;
const decoder = new TextDecoder("utf-8");

/** 往前追过来的路（仓库、路径、版本），最后一个是上一步看的；新打开时清空。 */
let trail: { repo: string; path: string; rev?: string }[] = [];
/** 读完以后选中、滚到第几行（往前追、退回来时落在差不多的位置）。 */
let land: number | null = null;
/** 下一次进逐行追溯是往前追、退回来（不是新打开）。 */
let stepping = false;
/** 关掉以后回到哪（打开它之前的地址）。 */
let back = "";
let before = "";
const prefix = via ? `/h/${encodeURIComponent(via)}` : "";
effect(() => {
  const at = route.value;
  const here = location.pathname.slice(prefix.length) + location.search;
  if (at.page === "git" && at.view === "blame") {
    if (!stepping) {
      trail = [];
      land = null;
      back = before;
    }
    stepping = false;
  } else {
    before = here;
  }
});

function uncommitted(commit: BlameCommit): boolean {
  return /^0+$/.test(commit.id);
}

/** 年月日（同电脑版 `format_date`）。 */
function day(secs: number): string {
  const at = new Date(secs * 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
}

export function BlamePane(props: { repo: string; path: string; rev?: string }) {
  const { repo, path, rev } = props;
  const [data, setData] = useState<{ commits: BlameCommit[]; lines: Line[] } | null>(null);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<number | null>(null);
  const pane = useRef<HTMLDivElement | null>(null);
  const box = useRef<HTMLDivElement | null>(null);
  const [attach, first, last] = useVisible(data?.lines.length ?? 0, ROW);
  // 刚打开就把键盘焦点拿过来，上下键马上能用
  useEffect(() => pane.current?.focus(), [repo, path, rev]);
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    setData(null);
    setError("");
    setSelected(null);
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
          const text = decoder.decode(parts[index] ?? new Uint8Array()).replace(/\r$/, "").slice(0, MAX_CHARS).replace(/\t/g, " ");
          const line = { commit, first: commit !== previous, orig, text };
          previous = commit;
          return line;
        });
        setData({ commits: result.commits, lines });
        // 往前追过来的：落在原来那一行附近
        if (land !== null && lines.length > 0) {
          const index = Math.min(land, lines.length - 1);
          setSelected(index);
          queueMicrotask(() => box.current && (box.current.scrollTop = Math.max(0, index * ROW - box.current.clientHeight / 2 + ROW / 2)));
        }
        land = null;
      },
      (err) => !gone && setError(tf("读取失败：{err}", { err: reason(err) })),
    );
    return () => {
      gone = true;
    };
  }, [repo, path, rev]);

  /** 换一个版本看：记下这一步（较新的版本退回来）。 */
  const step = (next: { path: string; rev?: string }, at: number | null) => {
    trail.push({ repo, path, rev });
    land = at;
    stepping = true;
    go(blameUrl(repo, next.path, next.rev));
  };
  /** 往更早的版本追：`line` 给了追那一行，没给按选中的行，再没有按文件上一次改之前（同电脑版 `blame_older`）。 */
  const older = (line?: number) => {
    if (!data) return;
    const at = line ?? selected ?? undefined;
    if (at === undefined && !data.commits.some(uncommitted)) return void beforeLastChange();
    const picked =
      at !== undefined
        ? (() => {
            const one = data.lines[at];
            return one ? { commit: data.commits[one.commit], orig: one.orig } : undefined;
          })()
        : { commit: data.commits.find(uncommitted), orig: 0 };
    if (!picked?.commit) return;
    // 还没提交的行：更早的版本就是 HEAD 里的
    const target = uncommitted(picked.commit) ? (["HEAD", path] as [string, string]) : picked.commit.previous;
    if (!target) {
      say({ text: tf("没有更早的版本，此文件由 {id} 添加。", { id: picked.commit.id.slice(0, 8) }), info: true });
      return;
    }
    // 那一行在更早的版本里大约还在原来的位置
    step({ path: target[1], rev: target[0] }, at === undefined ? null : picked.orig > 0 ? picked.orig - 1 : at);
  };
  /** 没选行：问文件历史这个版本最近一次改文件的提交，看它之前的版本（改名、只删了行的也认得）。 */
  const beforeLastChange = async () => {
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
      step({ path: target[1], rev: target[0] }, null);
    } catch (err) {
      say({ text: tf("读取失败：{err}", { err: reason(err) }) });
    }
  };
  const newer = () => {
    const prev = trail.pop();
    if (!prev || prev.repo !== repo) return;
    land = selected;
    stepping = true;
    go(blameUrl(repo, prev.path, prev.rev), true);
  };
  const close = () => {
    trail = [];
    // 从合并编辑器打开的回到本地修改（同电脑版）
    const to = back && !/\/merge\//.test(back) ? back : back ? gitUrl(repo, "/changes") : fileHistoryUrl(repo, path);
    go(to);
  };
  /** 到提交历史里看改这一行的提交。 */
  const jump = (index: number) => {
    const commit = data?.commits[data.lines[index]?.commit ?? -1];
    if (!commit || uncommitted(commit)) return;
    go(gitUrl(repo, `/commit/${commit.id}`));
  };
  const lineMenu = (index: number): MenuEntry[] => {
    const commit = data?.commits[data.lines[index]?.commit ?? -1];
    if (!commit) return [];
    const items: MenuEntry[] = [{ text: t("追溯此行更早的修改"), run: () => older(index) }];
    if (uncommitted(commit)) return items;
    return [
      ...items,
      { text: t("在提交历史中查看"), run: () => jump(index) },
      { sep: true },
      { text: t("复制哈希"), run: () => void navigator.clipboard?.writeText(commit.id) },
    ];
  };
  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      return close();
    }
    if (event.key === "Enter") {
      event.preventDefault();
      if (selected !== null) jump(selected);
      return;
    }
    const count = data?.lines.length ?? 0;
    if (count === 0) return;
    const now = selected;
    const next =
      event.key === "ArrowDown"
        ? now === null ? 0 : Math.min(now + 1, count - 1)
        : event.key === "ArrowUp"
          ? now === null ? 0 : Math.max(now - 1, 0)
          : event.key === "PageDown"
            ? now === null ? 0 : Math.min(now + PAGE, count - 1)
            : event.key === "PageUp"
              ? now === null ? 0 : Math.max(now - PAGE, 0)
              : event.key === "Home"
                ? 0
                : event.key === "End"
                  ? count - 1
                  : null;
    if (next === null) return;
    event.preventDefault();
    setSelected(next);
    const el = box.current;
    if (el && next * ROW < el.scrollTop) el.scrollTop = next * ROW;
    else if (el && (next + 1) * ROW > el.scrollTop + el.clientHeight) el.scrollTop = (next + 1) * ROW - el.clientHeight;
  };
  const steps = trail.filter((one) => one.repo === repo).length;
  return (
    <div class="blame" tabIndex={-1} ref={pane} onKeyDown={keys}>
      <div class="bl-bar">
        <span class="bl-title">{t("逐行追溯")}</span>
        <span class="bl-path" title={path}>
          {path}
        </span>
        {/* 追溯的是哪个版本：提交里的写短哈希，工作区写「当前版本」 */}
        <span class="bl-rev">{rev ? tf("提交 {rev}", { rev: rev.slice(0, 8) }) : t("当前版本")}</span>
        {steps > 0 && <span class="bl-rev">{tf("已追溯 {steps} 步", { steps })}</span>}
        <button class="bl-btn" disabled={!data} title={t("追溯选中行的上一次修改；未选中时，查看文件上次修改前的版本")} onClick={() => older()}>
          {t("更早的版本")}
        </button>
        <button class="bl-btn" disabled={steps === 0} title={t("返回上一步")} onClick={newer}>
          {t("较新的版本")}
        </button>
        <button class="bl-btn" onClick={close}>
          {t("关闭")}
        </button>
      </div>
      {error ? (
        <div class="bl-note bad">{error}</div>
      ) : !data ? (
        <div class="bl-note">{t("正在读取…")}</div>
      ) : (
        <div
          class="bl-body"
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
              // 提交信息只在一段的第一行显示
              const who = line.first && commit && !fresh ? `${commit.id.slice(0, 8)} ${day(commit.time)}` : "";
              const what = line.first && commit ? (fresh ? t("未提交") : `${commit.author} · ${commit.summary}`) : "";
              return (
                <div
                  key={index}
                  class={`bl-row ${selected === index ? "on" : ""} ${line.first && index > 0 ? "first" : ""}`}
                  style={{ top: `${index * ROW}px` }}
                  onClick={() => jump(index)}
                  onContextMenu={(event) => menu(event, lineMenu(index))}
                >
                  <span class="bl-who">{who}</span>
                  <span class="bl-what" title={what || undefined}>
                    {what}
                  </span>
                  <span class="bl-no">{index + 1}</span>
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
