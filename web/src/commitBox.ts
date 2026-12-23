// 各仓库的提交框：说明、「修改上次提交」、自动写说明写到哪了。切到别的页、断线重连都还在（同电脑版），刷新页面
// 说明也还在。自动写说明用哪家、写什么字由核心算（fr-front 的 `message`）。
import { effect, signal, type Signal } from "@preact/signals";
import { ApiError } from "./conn";
import { writing_done, writing_failed } from "./core/fr_web";
import { call, connection, keyed } from "./state";
import { fail, reason } from "./ui";

/** 自动写说明写到哪了（同核心 `Writing`）。 */
export type Writing =
  | { at: "idle" }
  | { at: "busy" }
  | { at: "failed"; text: string; fix: WritingAct }
  | { at: "done"; was: string; made: string; cut: boolean };

export type WritingAct = "none" | "cancel" | "retry" | "undo" | "programs";

/** 按钮和说明框下面那一行（同核心 `WritingLook`）。 */
export interface WritingLook {
  shown: boolean;
  tip: string;
  usable: boolean;
  busy: boolean;
  line: { text: string; bad: boolean; act: WritingAct; button: string } | null;
}

/** 弹层左边的一行（同核心 `WriterProgram`）。 */
export interface WriterProgram {
  id: string;
  name: string;
  logo: string;
  color: string;
  installed: boolean;
  command: string;
  on: boolean;
  model: string;
}

/** 弹层右边的一行（同核心 `WriterModel`）。 */
export interface WriterModel {
  id: string;
  name: string;
  detail: string;
}

const IDLE: Writing = { at: "idle" };

export interface CommitBox {
  text: Signal<string>;
  amend: Signal<boolean>;
  /** 「修改上次提交」填进来的那句：取消勾选时没改过就清掉 */
  filled: string | null;
  /** 拆分时说明已经填过的那个提交 */
  split: string;
  writing: Signal<Writing>;
  /** 停下正在写的 */
  stop: (() => void) | null;
}

const boxes = new Map<string, CommitBox>();

export function commitBox(repo: string): CommitBox {
  const kept = boxes.get(repo);
  if (kept) return kept;
  const key = keyed(`kuai.git.draft:${repo}`);
  const box: CommitBox = {
    text: signal(sessionStorage.getItem(key) ?? ""),
    amend: signal(false),
    filled: null,
    split: "",
    writing: signal<Writing>(IDLE),
    stop: null,
  };
  boxes.set(repo, box);
  effect(() => {
    // 上次提交的说明不留：刷新以后「修改上次提交」是关着的，留下就成了新提交的说明
    const text = box.amend.value ? "" : box.text.value;
    if (text) sessionStorage.setItem(key, text);
    else sessionStorage.removeItem(key);
  });
  return box;
}

/** 这台主机上用哪家写（`oneshot.get` 的回答，原样交给核心）：没读到是 undefined，主机不支持是 null。 */
export const writer = signal<object | null | undefined>(undefined);

export function loadWriter(): void {
  call<object>("oneshot.get", {}).then(
    (got) => (writer.value = got),
    (err) => {
      if (err instanceof ApiError) writer.value = null;
    },
  );
}

export async function setWriter(program: string, model: string): Promise<void> {
  try {
    writer.value = await call<object>("oneshot.set", { program, model });
  } catch (err) {
    fail(reason(err));
  }
}

/** 照要提交的改动写说明，写好了换掉说明框里的。 */
export async function writeMessage(repo: string): Promise<void> {
  const box = commitBox(repo);
  const live = connection();
  if (!live || box.writing.value.at === "busy") return;
  const was = box.text.value;
  box.writing.value = { at: "busy" };
  const asked = live.stream("repo.message", { repo, amend: box.amend.value }, () => undefined);
  box.stop = asked.cancel;
  try {
    const made = (await asked.done).head.result as { text: string };
    box.writing.value = JSON.parse(writing_done(JSON.stringify(made), was)) as Writing;
    box.text.value = made.text;
  } catch (err) {
    const said =
      err instanceof ApiError
        ? { code: err.code, message: err.message, details: err.details }
        : { code: "failed", message: reason(err) };
    box.writing.value = JSON.parse(writing_failed(JSON.stringify(said))) as Writing;
  } finally {
    box.stop = null;
  }
}

/** 换回被替换掉的说明。 */
export function undoMessage(box: CommitBox): void {
  if (box.writing.value.at !== "done") return;
  box.text.value = box.writing.value.was;
  box.writing.value = IDLE;
}

/** 提交了、换了要写的东西：下面那一行不留。 */
export function clearWriting(box: CommitBox): void {
  if (box.writing.value.at !== "busy") box.writing.value = IDLE;
}
