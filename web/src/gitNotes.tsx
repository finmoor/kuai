// 本地修改里的批注（同电脑版 changes_notes.rs）：逐行（也可以一段）写给 AI 的修改意见，攒好以后整理成一条消息
// 填进会话的输入框，看过再发；交出去以后清掉。按仓库存在这个浏览器里。
// 一条批注、整理成消息、前面插了删了行以后按内容找回它那一行，都是核心 fr_core::notes 的。

import { signal } from "@preact/signals";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { note_texts, notes_message, notes_relocate } from "./core/fr_web";
import { changes, gitUrl, repoPath, selected, type FileView, type LineView } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, go, groups, type SessionRow } from "./state";
import { showsTalk } from "./termPrefs";
import { fail, Popup, reason } from "./ui";

export interface Note {
  id: number;
  /** 相对仓库根，`/` 分隔 */
  path: string;
  /** 第几行到第几行（只有一行时一样）；写在删除的行上的是修改前的行号 */
  line: number;
  end: number;
  removed?: boolean;
  text: string;
  /** 写的时候最后那一行的内容：前面插了、删了行以后靠它找回来 */
  anchor?: string;
}

/** 找不到它那一行的批注挪到这里（不画）。 */
const LOST = 4294967295;

/** 批注每变一次加一。 */
const notesTick = signal(0);

const keyOf = (repo: string) => `kuai.git.notes:${repo}`;

/** 这个仓库的批注，按文件、行号排。 */
export function notesOf(repo: string): Note[] {
  void notesTick.value;
  let list: Note[] = [];
  try {
    list = JSON.parse(localStorage.getItem(keyOf(repo)) ?? "[]") as Note[];
  } catch {
    list = [];
  }
  return list.sort((a, b) => a.path.localeCompare(b.path) || Number(!!a.removed) - Number(!!b.removed) || a.line - b.line);
}

function edit(repo: string, change: (list: Note[]) => Note[]): void {
  const next = change(notesOf(repo));
  try {
    if (next.length) localStorage.setItem(keyOf(repo), JSON.stringify(next));
    else localStorage.removeItem(keyOf(repo));
  } catch (err) {
    fail(tf("批注保存失败：{err}", { err: reason(err) }));
    return;
  }
  notesTick.value += 1;
}

/** 加一条；同一处已经有了就换掉它的字。 */
function addNote(repo: string, note: Omit<Note, "id">): void {
  edit(repo, (list) => {
    const same = list.find((old) => old.path === note.path && old.line === note.line && old.end === note.end && !!old.removed === !!note.removed);
    if (same) {
      same.text = note.text;
      same.anchor = note.anchor;
      return list;
    }
    const last = Math.max(0, ...list.map((old) => old.id));
    return [...list, { ...note, id: Math.max(Date.now(), last + 1) }];
  });
}

/** 改一条的字；改成空的就删掉。 */
function updateNote(repo: string, id: number, text: string): void {
  edit(repo, (list) =>
    text.trim()
      ? list.map((note) => (note.id === id ? { ...note, text } : note))
      : list.filter((note) => note.id !== id),
  );
}

export function removeNotes(repo: string, ids: number[]): void {
  edit(repo, (list) => list.filter((note) => !ids.includes(note.id)));
}

/** 位置（`src/a.ts:8–11`）和「第 8–11 行」。 */
function texts(note: Pick<Note, "path" | "line" | "end" | "removed">): [string, string] {
  const [place, lines] = note_texts(JSON.stringify({ id: 0, text: "", ...note, removed: !!note.removed }));
  return [place, lines];
}

// ---------- 改动区里 ----------

/** 正在写的批注（一次一条）：新写的没有 `id`。 */
interface Editing {
  path: string;
  line: number;
  end: number;
  removed: boolean;
  id?: number;
  text: string;
  anchor?: string;
}

const editing = signal<Editing | null>(null);

/** 清单里点了一条：改动区滚到它那一行。 */
const reveal = signal<number | null>(null);

/** 改动里一行在批注里怎么认：新文件的行号；删除的行是修改前的行号。 */
export function lineKey(line: LineView): [number, boolean] | null {
  if (line.k === "-") return line.o != null ? [line.o, true] : null;
  return line.n != null ? [line.n, false] : null;
}

/** 这份改动里要画的批注：挪回它那一行，找不到的不要。 */
export function useFileNotes(file: FileView, on: boolean): Note[] {
  const repo = repoPath.value;
  const all = notesOf(repo).filter((note) => note.path === file.path);
  const raw = JSON.stringify(all);
  return useMemo(() => {
    if (!on || all.length === 0) return [];
    const rows = file.hunks.flatMap((hunk) =>
      hunk.lines.map((line) => {
        const key = lineKey(line);
        return [key?.[0] ?? null, key?.[1] ?? false, key ? line.t : null];
      }),
    );
    return (JSON.parse(notes_relocate(raw, JSON.stringify(rows))) as Note[]).filter((note) => note.end !== LOST);
  }, [raw, file, on]);
}

/** 在第 `key` 行（或选中的那一段）开始写一条批注。 */
export function startNote(path: string, from: [number, boolean], to: [number, boolean], anchor: string): void {
  editing.value = { path, line: Math.min(from[0], to[0]), end: Math.max(from[0], to[0]), removed: from[1], text: "", anchor: anchor.trimEnd() };
}

/** 一行后面要插的：在这一行结束的批注卡片、正在写的那一条。 */
export function NotesAfter(props: { path: string; key_: [number, boolean]; notes: Note[] }) {
  const [line, removed] = props.key_;
  const here = props.notes.filter((note) => note.end === line && !!note.removed === removed);
  const now = editing.value;
  const writing = now && now.path === props.path && now.end === line && now.removed === removed ? now : null;
  // 清单里点的那一条（按 id 认：前面插了删了行的，挪过的行号和存的不一样）：滚过去
  const box = useRef<HTMLDivElement>(null);
  const want = reveal.value;
  useEffect(() => {
    if (want !== null && here.some((note) => note.id === want) && box.current) {
      box.current.scrollIntoView({ block: "center" });
      reveal.value = null;
    }
  }, [want, here.length]);
  if (here.length === 0 && !writing) return null;
  return (
    <div class="notes-at" ref={box}>
      {here.map((note) =>
        writing?.id === note.id ? <NoteEditor key={note.id} now={writing} /> : <NoteCard key={note.id} note={note} />,
      )}
      {writing && writing.id === undefined && <NoteEditor now={writing} />}
    </div>
  );
}

function NoteCard(props: { note: Note }) {
  const { note } = props;
  return (
    <div class="ncard">
      <div class="nhd">
        <Icon name="chat" />
        <span class="nl">{texts(note)[1]}</span>
        <span class="sp" />
        <button class="ib" title={t("编辑")} onClick={() => (editing.value = { ...note, removed: !!note.removed })}>
          <Icon name="pen" />
        </button>
        <button class="ib" title={t("删除")} onClick={() => removeNotes(repoPath.value, [note.id])}>
          <Icon name="trash" />
        </button>
      </div>
      <div class="ntx">{note.text}</div>
    </div>
  );
}

function NoteEditor(props: { now: Editing }) {
  const { now } = props;
  const [text, setText] = useState(now.text);
  const area = useRef<HTMLTextAreaElement>(null);
  useEffect(() => area.current?.focus(), []);
  const cancel = () => (editing.value = null);
  const save = () => {
    const repo = repoPath.value;
    if (now.id !== undefined) updateNote(repo, now.id, text);
    else if (text.trim()) addNote(repo, { path: now.path, line: now.line, end: now.end, removed: now.removed || undefined, text, anchor: now.anchor });
    editing.value = null;
  };
  return (
    <div class="ncard edit">
      <div class="nhd">
        <span class="nl">{texts(now)[1]}</span>
      </div>
      <textarea
        ref={area}
        aria-label={t("批注")}
        placeholder={t("输入批注")}
        value={text}
        onInput={(event) => setText(event.currentTarget.value)}
        onKeyDown={(event) => {
          event.stopPropagation();
          if (event.key === "Escape") cancel();
          if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && (text.trim() || now.id !== undefined)) save();
        }}
      />
      <div class="nft">
        <button class="btn ghost" onClick={cancel}>
          {t("取消")}
        </button>
        <button class="btn pri" title="Ctrl+Enter" disabled={!text.trim() && now.id === undefined} onClick={save}>
          {now.id !== undefined ? t("保存") : t("添加批注")}
        </button>
      </div>
    </div>
  );
}

// ---------- 顶栏的「批注 N」 ----------

/** 填进对话会话的：对话页打开它时放进输入框，发出去以后清掉这几条批注。 */
export const chatFill = signal<{ id: string; text: string; repo: string; ids: number[] } | null>(null);

/** 这个仓库的会话（对话在前）。 */
function sessionsOf(repo: string): SessionRow[] {
  const list = groups.value.filter((group) => group.key === repo).flatMap((group) => group.sessions);
  return list.filter((row) => row.state !== "exited");
}

/** 文件在本地修改里的哪一边：没暂存的那份在前。 */
function areaOf(path: string): "unstaged" | "staged" | null {
  const list = changes.value;
  if (list?.unstaged.some((row) => row.path === path)) return "unstaged";
  if (list?.staged.some((row) => row.path === path)) return "staged";
  return null;
}

export function NotesChip(props: { path: string }) {
  const list = notesOf(props.path);
  const [target, setTarget] = useState<string | null>(null);
  if (list.length === 0) return null;
  const sessions = sessionsOf(props.path);
  const chosen =
    (target && sessions.some((row) => row.id === target) ? target : null) ?? (sessions.find((row) => row.talk) ?? sessions[0])?.id ?? null;
  const message = notes_message(JSON.stringify(list.map((note) => ({ ...note, removed: !!note.removed }))));
  const open = (note: Note) => {
    const area = areaOf(note.path);
    go(gitUrl(props.path, "/changes"));
    if (area) selected.value = { area, path: note.path };
    reveal.value = note.id;
  };
  const fill = async (close: () => void) => {
    const row = sessionsOf(props.path).find((one) => one.id === chosen);
    close();
    if (!row) {
      fail(t("会话已结束或主机连接已断开。"));
      return;
    }
    const ids = list.map((note) => note.id);
    // 显示成对话的：填进对话的输入框；别的贴进终端
    if (row.talk && showsTalk(row)) {
      chatFill.value = { id: row.id, text: message, repo: props.path, ids };
      go(`/s/${encodeURIComponent(row.id)}`);
      return;
    }
    go(`/s/${encodeURIComponent(row.id)}`);
    try {
      await call("term.send", { term: row.id, text: message, paste: true, enter: false });
      removeNotes(props.path, ids);
    } catch (err) {
      fail(tf("填入失败：{err}", { err: reason(err) }));
    }
  };
  return (
    <Popup
      align="right"
      class="ntray"
      button={(on, toggle) => (
        <button class={`nchip ${on ? "on" : ""}`} onClick={toggle}>
          <Icon name="chat" />
          {tf("批注 {n}", { n: list.length })}
        </button>
      )}
    >
      {(close) => (
        <>
          <div class="nt-hd">
            <Icon name="chat" />
            {tf("批注 {n}", { n: list.length })}
          </div>
          <div class="nt-list">
            {list.map((note) => (
              <div
                key={note.id}
                class="nt-item"
                onClick={() => {
                  close();
                  open(note);
                }}
              >
                <div class="nt-body">
                  <div class="nt-place">{texts(note)[0]}</div>
                  <div class="nt-text">{note.text}</div>
                </div>
                <button
                  class="ib"
                  title={t("删除")}
                  onClick={(event) => {
                    event.stopPropagation();
                    removeNotes(props.path, [note.id]);
                  }}
                >
                  <Icon name="trash" />
                </button>
              </div>
            ))}
          </div>
          <div class="nt-to">
            <div class="nt-cap">{t("发给")}</div>
            {sessions.map((row) => (
              <button key={row.id} class={`nt-target ${row.id === chosen ? "on" : ""}`} onClick={() => setTarget(row.id)}>
                <Icon name={row.talk ? "chat" : "term"} />
                <span class="nm">{row.title}</span>
                <span class="mu">{row.talk ? t("对话") : t("终端")}</span>
              </button>
            ))}
            {sessions.length === 0 && <div class="nt-none">{t("没有可填入的会话")}</div>}
          </div>
          <div class="nt-ft">
            <button
              class="btn ghost"
              onClick={() => {
                void navigator.clipboard?.writeText(message);
                close();
              }}
            >
              {t("复制")}
            </button>
            <span class="sp" />
            <button class="btn pri" disabled={!chosen} onClick={() => void fill(close)}>
              <Icon name="fwd" />
              {t("填入会话")}
            </button>
          </div>
        </>
      )}
    </Popup>
  );
}
