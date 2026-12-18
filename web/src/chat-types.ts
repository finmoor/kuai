// 核心（crates/fr-web/src/chat.rs）给的对话数据的样子。

export type StepIcon =
  | "file_text"
  | "search"
  | "folder_search"
  | "globe"
  | "wrench"
  | "file_plus"
  | "file_minus"
  | "arrow_right_left"
  | "pencil"
  | "terminal"
  | "list_todo"
  | "brain"
  | "bot"
  | "plug"
  | "shield_alert"
  | "circle";

export interface LineView {
  icon: StepIcon;
  busy: boolean;
  waiting: boolean;
  verb: string;
  target: string;
  mono: boolean;
  path: boolean;
  added: number;
  removed: number;
  note: string;
  chip: string | null;
}

export interface DiffLine {
  kind: "add" | "remove" | "context" | "hunk" | "gap";
  text: string;
  no: number;
  /** 旧、新文件里的行号（同电脑版对比的两列）；没有、不知道是 0 */
  old: number;
  new: number;
}

export interface FileView {
  path: string;
  icon: StepIcon;
  added: number;
  removed: number;
  lines: DiffLine[];
  more: number;
}

export interface TodoView {
  text: string;
  state: "pending" | "active" | "done";
}

export type StepDetail =
  | { kind: "output"; command: string; output: string; note: string }
  | { kind: "text"; text: string }
  | { kind: "markdown"; md: string }
  | { kind: "diff"; files: FileView[] }
  | { kind: "lines"; lines: LineView[] }
  | { kind: "todos"; todos: TodoView[] };

export type StepView =
  | { kind: "line"; key: string; line: LineView; detail: StepDetail | null }
  | { kind: "say"; key: string; md: string }
  | { kind: "note"; key: string; text: string; warn: boolean; error: boolean };

export interface ImageRef {
  id: string;
  name: string;
}

export type ChatRow =
  | { kind: "user"; key: string; text: string; images: ImageRef[]; undelivered: boolean }
  | { kind: "fold"; key: string; label: string; failed: boolean; steps: StepView[] }
  | { kind: "step"; key: string; step: StepView }
  | { kind: "run"; key: string; line: LineView; steps: StepView[] }
  | { kind: "answer"; key: string; md: string }
  | { kind: "plan"; key: string; md: string }
  | { kind: "copy"; key: string; text: string }
  | { kind: "changes"; key: string; files: FileView[] }
  | { kind: "notice"; key: string; text: string; warn: boolean }
  | { kind: "error"; key: string; text: string; title: string; retry: boolean; compact: boolean }
  | { kind: "limit"; key: string; head: string; resets: number | null; resume: number | null }
  | { kind: "queued"; key: string; text: string; withdraw: boolean }
  | { kind: "pending"; key: string; text: string };

export interface Activity {
  kind: "busy" | "waiting" | "answer" | "plan" | "proxy" | "alert";
  text: string;
  stop: boolean;
  kill: boolean;
}

export interface ModeView {
  id: string;
  name: string;
  about: string;
}

export interface ChoiceView {
  id: string;
  label: string;
  lasting: { title: string; body: string; action: string } | null;
}

export interface QuestionView {
  header: string;
  text: string;
  options: { label: string; detail: string }[];
  multi: boolean;
  other: boolean;
}

export type AskKind =
  | {
      kind: "approve";
      title: string;
      what: string;
      files: FileView[];
      detail: string;
      allow: ChoiceView | null;
      deny: ChoiceView | null;
      others: ChoiceView[];
      custom: boolean;
      shell: boolean;
    }
  | { kind: "plan"; md: string; allow: ChoiceView | null; deny: ChoiceView | null; others: ChoiceView[] }
  | { kind: "question"; title: string; questions: QuestionView[] }
  | { kind: "compact"; title: string; detail: string; compact: ChoiceView; keep: ChoiceView };

export interface AskView {
  id: string;
  kind: AskKind;
}

export interface CommandView {
  name: string;
  detail: string;
  hint: string;
  /** 是技能（`$` 列），不是命令（`/` 列） */
  skill: boolean;
}

export interface ChatInfo {
  status: "starting" | "idle" | "running" | "waiting" | "stopped" | "failed";
  agent: string;
  model: string;
  effort: string;
  tier: string;
  mode: ModeView | null;
  error: string;
  slept: boolean;
  busy: boolean;
  steer: boolean;
  activity: Activity | null;
  resume_at: number | null;
  asks: AskView[];
  older: boolean;
  loading_older: boolean;
  context_used: number;
  context_max: number;
  commands: CommandView[];
  /** 会话报的各项用量（输入框上方 75% 起的提示） */
  limits: LimitView[];
}

export interface LimitView {
  name: string;
  /** 「5 小时」「本周」「本周（Opus）」 */
  label: string;
  used: number;
  /** 什么时候重置（1970 年以来的秒数） */
  resets: number | null;
}

export interface ModelView {
  id: string;
  name: string;
  detail: string;
  efforts: string[];
  default: boolean;
}

export interface ChatSettings {
  models: ModelView[];
  model: string;
  efforts: string[];
  effort: string;
  tiers: { id: string; name: string }[];
  tier: string;
  modes: ModeView[];
  mode: string;
  /** 速度一节的各行（同电脑版 `tier_rows`）：这个模型没有的 `usable` 是假的 */
  tier_rows: { id: string; name: string; detail: string; usable: boolean }[];
  /** 程序的图标和颜色 */
  logo: string;
  logo_color: string;
}

/** 输入框里附的一张图。 */
export interface Attached {
  mime: string;
  name: string;
  /** base64 */
  data: string;
  /** 缩略图用的地址 */
  url: string;
}
