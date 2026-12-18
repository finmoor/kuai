// 整理提交的视图（同电脑版 fr-git/src/repo/curate.rs 的 render_curate）：上面一条是范围、更改起点、
// 取消、开始；左边清单（新的在上，行首选怎么处理，拖动或 Alt+↑↓ 换顺序），右边选中提交的改动；下面写
// 整理后剩几个提交、要不要强制推送、别的分支跟不跟着动。
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  KINDS,
  MAX_COMMITS,
  checkItems,
  curateAsk,
  curateUnpushed,
  kindDetail,
  kindLabel,
  melds,
  movableBranches,
  notifyWritten,
  openCurate,
  readPlan,
  undoPoint,
  type Candidate,
  type CurateKind,
  type Preset,
} from "./gitCurate";
import { Detail } from "./GitLog";
import { busy, changes, gitUrl, head, round, write, writeCall } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { git_at_least } from "./core/fr_web";
import { go, handshake, narrow } from "./state";
import { fail, menu, reason, say, type MenuEntry } from "./ui";

interface Row {
  commit: Candidate;
  kind: CurateKind;
  /** 改说明时的新说明 */
  message?: string;
}

interface Loaded {
  base: string;
  baseSubject: string;
  /** 打开时的顺序（新的在前）：看是不是什么都没改；开始前 kuaid 核对分支上还是这几个 */
  original: string[];
  pushed: Set<string>;
  counts: Record<string, number>;
  others: [string, string][];
  elsewhere: string[];
  /** 打开时在哪个分支、HEAD 在哪：开始前核对 */
  at: { branch?: string; id?: string };
}

const short = (id: string) => id.slice(0, 8);
/** 一并移动别的分支要的 git 版本（清单里的 `update-ref`） */
const canMove = () => git_at_least(handshake()?.git ?? "", 2, 38, 0);
const subjectOf = (commit: Candidate) => commit.message.split("\n")[0] ?? "";

export function CuratePane(props: { repo: string }) {
  const { repo } = props;
  const ask = curateAsk.value?.repo === repo ? curateAsk.value : null;
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [rows, setRows] = useState<Row[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [moveOthers, setMoveOthers] = useState(true);
  const [dragging, setDragging] = useState<number | null>(null);
  const [over, setOver] = useState<number | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const back = () => go(gitUrl(repo, "/log"), true);

  useEffect(() => {
    let gone = false;
    setLoaded(null);
    const base = ask?.base;
    const preset = ask?.preset;
    readPlan(repo, base).then(
      (plan) => {
        if (gone) return;
        const commits = plan.commits;
        if (commits.length === 0) {
          say({ text: t("此提交之后无其他提交。"), info: true });
          return back();
        }
        // 清单里的 pick 重放不了合并提交
        const merges = commits.filter((one) => one.parents > 1).length;
        if (merges > 0) {
          // 新的在前：第一个合并提交前面的那些，就是最后一次合并之后的
          const after = commits.findIndex((one) => one.parents > 1);
          const text = tf("有 {merges} 个合并提交，无法保留合并关系。", { merges });
          if (after === 0) fail(text + t("请从最后一次合并之后开始。"));
          else {
            const merge = commits[after].id;
            say({ text, action: { label: tf("只整理合并之后的 {n} 个", { n: after }), run: () => openCurate(merge) } });
          }
          return back();
        }
        if (commits.length > MAX_COMMITS) {
          fail(tf("此后有 {n} 个提交，单次整理上限 {max} 个。", { n: commits.length, max: MAX_COMMITS }));
          return back();
        }
        const original = commits.map((one) => one.id);
        // 读不出来就当都没推送（不标）
        const pushed = new Set(plan.unpushed ? original.filter((id) => !plan.unpushed!.includes(id)) : []);
        const { others, elsewhere } = movableBranches(original);
        const now = head.value;
        setLoaded({
          base: plan.base,
          baseSubject: plan.base_subject,
          original,
          pushed,
          counts: plan.counts,
          others,
          elsewhere,
          at: { ...(now?.branch ? { branch: `refs/heads/${now.branch}` } : {}), ...(now?.head ? { id: now.head } : {}) },
        });
        setRows(commits.map((commit) => ({ commit, kind: presetKind(preset, commit.id) })));
        setSelected(preset && "one" in preset ? preset.one : (original[0] ?? null));
        setProblem(null);
        setMoveOthers(canMove());
        window.setTimeout(() => list.current?.focus(), 0);
      },
      (err) => {
        if (gone) return;
        fail(reason(err));
        back();
      },
    );
    return () => {
      gone = true;
    };
  }, [repo, ask?.seq ?? 0, round.value]);

  // 父提交：清单里没有合并提交，旧的一个就是父提交，最旧的那个的父提交是起点
  const parentOf = useMemo(() => {
    const map = new Map<string, string>();
    if (!loaded) return map;
    loaded.original.forEach((id, ix) => map.set(id, loaded.original[ix + 1] ?? loaded.base));
    return map;
  }, [loaded]);

  if (!loaded) return <div class="empty">{t("正在读取…")}</div>;

  const count = rows.length;
  const untouched = rows.every((row) => row.kind === "pick") && rows.every((row, ix) => row.commit.id === loaded.original[ix]);
  /** 第 `ix` 行要并进哪个提交：它下面第一个没丢、自己也不是「并入」的。 */
  const meldTarget = (ix: number) => rows.slice(ix + 1).find((row) => !melds(row.kind) && row.kind !== "drop")?.commit;
  const setKind = (ix: number, kind: CurateKind) => {
    setRows((old) => old.map((row, at) => (at === ix ? { ...row, kind, message: row.message ?? (kind === "reword" ? row.commit.message : undefined) } : row)));
    setProblem(null);
    setSelected(rows[ix].commit.id);
  };
  /** 把第 `from` 行挪到第 `to` 行前面（`to` 等于行数就是挪到最下面）。 */
  const move = (from: number, to: number) => {
    if (from >= count || to > count || from === to || from + 1 === to) return;
    setRows((old) => {
      const next = old.slice();
      const [row] = next.splice(from, 1);
      next.splice(from < to ? to - 1 : to, 0, row);
      return next;
    });
    setProblem(null);
  };
  const reset = () => {
    const order = loaded.original;
    setRows((old) => old.slice().sort((a, b) => order.indexOf(a.commit.id) - order.indexOf(b.commit.id)).map((row) => ({ ...row, kind: "pick" })));
    setProblem(null);
  };
  const close = () => {
    curateAsk.value = null;
    back();
  };
  const key = (event: KeyboardEvent) => {
    if ((event.target as HTMLElement).tagName === "TEXTAREA") return;
    if (event.key === "Escape") {
      event.preventDefault();
      return close();
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const at = rows.findIndex((row) => row.commit.id === selected);
    if (at < 0) return;
    const down = event.key === "ArrowDown";
    const next = down ? at + 1 : at - 1;
    if (next < 0 || next >= count) return;
    // Alt 加上下键：挪这一行
    if (event.altKey) move(at, down ? next + 1 : next);
    else setSelected(rows[next].commit.id);
  };

  const start = async () => {
    // 什么都没改就点开始：变基一遍也是原样，不做了
    if (untouched) return close();
    const items = rows
      .slice()
      .reverse()
      .map((row) => ({ id: row.commit.id, action: row.kind === "reword" ? { reword: row.message ?? row.commit.message } : row.kind }));
    const wrong = checkItems(items);
    if (wrong) return setProblem(wrong);
    if (busy.value) return fail(tf("请等待「{running}」完成", { running: busy.value.label }));
    const moved: [string, string][] = moveOthers ? loaded.others.map(([id, name]) => [id, `refs/heads/${name}`]) : [];
    // 没有停下来的那几种时，做完剩几个提交是算得出来的
    const kept = items.filter((item) => item.action === "pick" || typeof item.action === "object").length;
    const point = undoPoint();
    // 一并移动的分支撤销时也要退回去
    if (point) point.refs = moved.map(([id, name]) => [name, id]);
    // kuaid 在锁里核对 `base..HEAD` 还是打开时的那几个、一并移动的分支没动；总带着 --autostash
    const what = writeCall("repo.rebase.curate", { base: loaded.base, items, original: loaded.original, moved }, { head: loaded.at });
    if (!what) return;
    const end = await write(t("整理提交"), what);
    // 停在一半（按清单停下修改、拆分，或改说明被钩子拒绝）：回到「本地修改」，横幅里写着接下来做什么
    if (end.paused) {
      curateAsk.value = null;
      return go(gitUrl(repo, "/changes"));
    }
    // 做成了才收起整理视图：核对没过、没开始时排好的清单和新写的说明还在
    if (!end.ok) return;
    curateAsk.value = null;
    back();
    notifyWritten(tf("整理完成 · {kept} 个提交", { kept }), point, end);
  };

  const dropped = rows.filter((row) => row.kind === "drop").length;
  const melded = rows.filter((row) => melds(row.kind)).length;
  const splits = rows.filter((row) => row.kind === "split").length;
  const pauses = rows.filter((row) => row.kind === "edit" || row.kind === "split").length;
  const left = count - melded - dropped;
  const now = head.value;
  const branch = now?.label ?? "";
  const dirty = (changes.value?.staged_total ?? 0) > 0 || (changes.value?.unstaged ?? []).some((row) => row.kind !== "untracked");
  const pushedCount = loaded.pushed.size;
  const range = tf("{branch} · {id}「{subject}」之后的 {count} 个提交", {
    branch,
    id: short(loaded.base),
    subject: loaded.baseSubject,
    count,
  });
  const baseItems = (): MenuEntry[] => {
    const items: MenuEntry[] = [];
    if (now?.upstream) items.push({ text: tf("{upstream} 之后的提交（待推送）", { upstream: now.upstream }), run: curateUnpushed });
    for (const n of [5, 10, 20, 50]) items.push({ text: tf("最近 {n} 个提交", { n }), run: () => openCurate(`HEAD~${n}`) });
    items.push({ sep: true }, { text: t("右键任一提交，选择「整理此后的提交…」"), head: true });
    return items;
  };
  const baseMenu = (event: MouseEvent) => menu(event.currentTarget as HTMLElement, baseItems());
  // 窄屏：更改起点、全部恢复为保留收进「更多」
  const moreMenu = (event: MouseEvent) =>
    menu(event.currentTarget as HTMLElement, [
      { text: t("更改起点"), head: true },
      ...baseItems()
        .filter((item) => !("sep" in item) && !item.head)
        .map((item) => ({ ...item, sub: true })),
      { sep: true },
      { text: t("全部恢复为保留"), disabled: untouched, run: reset },
    ]);
  const kindMenu = (event: MouseEvent, ix: number) => {
    const kind = rows[ix].kind;
    const items: MenuEntry[] = KINDS.map((choice) => ({ text: kindDetail(choice), on: choice === kind, run: () => setKind(ix, choice) }));
    // 触屏上拖不动：窄屏上从这里挪
    if (narrow.value) {
      items.push(
        { sep: true },
        { text: t("上移"), icon: "up", disabled: ix === 0, run: () => move(ix, ix - 1) },
        { text: t("下移"), icon: "down", disabled: ix === count - 1, run: () => move(ix, ix + 2) },
      );
    }
    menu(event.currentTarget as HTMLElement, items);
  };
  const dropOn = (to: number) => (event: DragEvent) => {
    event.preventDefault();
    if (dragging !== null) move(dragging, to);
    setDragging(null);
    setOver(null);
  };
  const overOn = (to: number) => (event: DragEvent) => {
    if (dragging === null) return;
    event.preventDefault();
    setOver(to);
  };
  const picked = rows.find((row) => row.commit.id === selected)?.commit;

  return (
    <div class="cu">
      <div class="cu-hd">
        <b>{t("整理提交")}</b>
        <span class="cu-range" title={range}>
          {range}
        </span>
        {narrow.value ? (
          <button class="ib" title={t("更多")} onClick={moreMenu}>
            <Icon name="more" />
          </button>
        ) : (
          <>
            <button class="btn sm ghost" onClick={baseMenu}>
              {t("更改起点")}
              <Icon name="down" />
            </button>
            <button class="btn sm ghost" disabled={untouched} onClick={reset}>
              {t("全部恢复为保留")}
            </button>
          </>
        )}
        <button class="btn sm" onClick={close}>
          {t("取消")}
        </button>
        <button class="btn sm pri" disabled={!!busy.value} onClick={() => void start()}>
          {t("开始整理")}
        </button>
      </div>
      <div class="cu-body">
        <div class="cu-list">
          <div class="cu-hint">{narrow.value ? t("较新提交在上") : t("较新提交在上 · 拖动或 Alt+↑↓ 排序")}</div>
          <div class="cu-rows" ref={list} tabIndex={0} onKeyDown={key}>
            {rows.map((row, ix) => {
              const id = row.commit.id;
              const files = loaded.counts[id];
              const target = melds(row.kind) ? meldTarget(ix) : undefined;
              const note =
                melds(row.kind)
                  ? target
                    ? { text: tf("并入 {id}「{subject}」", { id: short(target.id), subject: subjectOf(target) }), bad: false }
                    : { text: t("下方没有可并入的提交"), bad: true }
                  : row.kind === "edit"
                    ? { text: t("整理到此提交时暂停：修改并暂存后继续，改动并入此提交"), bad: false }
                    : row.kind === "split"
                      ? { text: t("暂停并将改动移至「本地修改」，分多次提交"), bad: false }
                      : null;
              return (
                <div
                  key={id}
                  class={`cu-row ${id === selected ? "on" : ""} ${over === ix ? "over" : ""} ${dragging === ix ? "lift" : ""}`}
                  draggable={!narrow.value}
                  onDragStart={(event) => {
                    if ((event.target as HTMLElement).tagName === "TEXTAREA") return event.preventDefault();
                    event.dataTransfer?.setData("text/plain", subjectOf(row.commit));
                    setDragging(ix);
                  }}
                  onDragEnd={() => {
                    setDragging(null);
                    setOver(null);
                  }}
                  onDragOver={overOn(ix)}
                  onDrop={dropOn(ix)}
                  onClick={() => {
                    setSelected(id);
                    list.current?.focus();
                  }}
                >
                  <div class="cu-line">
                    <span class="cu-grip">
                      <Icon name="grip" />
                    </span>
                    <button
                      class="cu-kind"
                      onClick={(event) => {
                        event.stopPropagation();
                        kindMenu(event, ix);
                      }}
                    >
                      <span>{kindLabel(row.kind)}</span>
                      <Icon name="down" />
                    </button>
                    <span class="cu-id">{short(id)}</span>
                    {loaded.pushed.has(id) && <span class="cu-pushed">{t("已推送")}</span>}
                    <span class={`cu-subj ${row.kind === "drop" ? "gone" : ""}`} title={subjectOf(row.commit)}>
                      {subjectOf(row.commit)}
                    </span>
                    {files !== undefined && <span class="cu-files">{tf("{files} 个文件", { files })}</span>}
                  </div>
                  {note && (
                    <div class={`cu-note ${note.bad ? "bad" : ""}`}>
                      <Icon name="corner" />
                      <span title={note.text}>{note.text}</span>
                    </div>
                  )}
                  {row.kind === "reword" && (
                    <div class="cu-msg" onClick={(event) => event.stopPropagation()}>
                      <textarea
                        value={row.message ?? row.commit.message}
                        spellcheck={false}
                        onInput={(event) => {
                          const value = (event.target as HTMLTextAreaElement).value;
                          setRows((old) => old.map((one, at) => (at === ix ? { ...one, message: value } : one)));
                          setProblem(null);
                        }}
                      />
                    </div>
                  )}
                </div>
              );
            })}
            {/* 起点那一行：不动，拖到它上面就是挪到最下面 */}
            <div class={`cu-row base ${over === count ? "over" : ""}`} onDragOver={overOn(count)} onDrop={dropOn(count)}>
              <div class="cu-line">
                <span class="cu-basel">{t("起点，不改动")}</span>
                <span class="cu-id">{short(loaded.base)}</span>
                <span class="cu-subj" title={loaded.baseSubject}>
                  {loaded.baseSubject}
                </span>
              </div>
            </div>
          </div>
        </div>
        {!narrow.value && (
          <div class="cu-preview">
            {picked && (
              <Detail
                key={picked.id}
                path={repo}
                row={{
                  id: picked.id,
                  short: picked.id.slice(0, 7),
                  parents: [parentOf.get(picked.id) ?? loaded.base],
                  author: picked.author,
                  time: picked.time,
                  subject: subjectOf(picked),
                }}
              />
            )}
          </div>
        )}
      </div>
      <div class="cu-ft">
        <div class="cu-sum">
          <b>{splits > 0 ? tf("整理后至少 {left} 个提交", { left }) : tf("整理后 {left} 个提交", { left })}</b>
          <span>{tf("原 {count} 个 · 并入 {melded} 个 · 丢弃 {dropped} 个", { count, melded, dropped })}</span>
          {problem && <p class="cu-problem">{problem}</p>}
        </div>
        <div class="cu-notes">
          {pushedCount === 0 ? (
            <Note icon="check" tone="ok" text={tf("{count} 个提交均未推送。", { count })} />
          ) : (
            <Note icon="warn" tone="warn" text={tf("已推送 {pushed} 个提交 · 整理后须强制推送", { pushed: pushedCount })} />
          )}
          {pauses > 0 && <Note icon="clock" text={tf("将暂停 {pauses} 次。", { pauses })} />}
          {loaded.others.length > 0 &&
            (canMove() ? (
              <label class="chk cu-move">
                <input type="checkbox" checked={moveOthers} onChange={() => setMoveOthers(!moveOthers)} />
                {tf("同步更新分支指向：{names}（--update-refs）", { names: loaded.others.map(([, name]) => name).join(t("、")) })}
              </label>
            ) : (
              <Note
                icon="warn"
                tone="warn"
                text={tf("{names} 将留在旧提交上（主机 Git 低于 2.38）。", { names: loaded.others.map(([, name]) => name).join(t("、")) })}
              />
            ))}
          {loaded.elsewhere.length > 0 && (
            <Note icon="warn" tone="warn" text={tf("{names} 在其他工作树中检出，不会随之移动。", { names: loaded.elsewhere.join(t("、")) })} />
          )}
          {dirty && <Note icon="archive" text={t("整理前贮藏未提交改动，完成后自动恢复（--autostash）。")} />}
          <Note icon="undo" text={t("整理前的位置见侧栏「找回提交」；可在通知中撤销。")} />
        </div>
      </div>
    </div>
  );
}

function presetKind(preset: Preset | undefined, id: string): CurateKind {
  if (!preset) return "pick";
  if ("squash" in preset) return preset.squash.includes(id) ? "squash" : "pick";
  return preset.one === id ? preset.kind : "pick";
}

function Note(props: { icon: string; text: string; tone?: "ok" | "warn" }) {
  return (
    <div class={`cu-n ${props.tone ?? ""}`}>
      <Icon name={props.icon} />
      <span>{props.text}</span>
    </div>
  );
}
