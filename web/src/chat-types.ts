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
  | { kind: "output"; command: string; output: string; note: string; images: ImageRef[] }
  | { kind: "markdown"; md: string }
  /** `sub`：它自己那个对话的编号，看不了的是空的 */
  | { kind: "agent"; lines: LineView[]; note: string; md: string; sub: string }
  | { kind: "diff"; files: FileView[] }
  | { kind: "lines"; lines: LineView[] }
  | { kind: "todos"; todos: TodoView[] };

export type StepView =
  | { kind: "line"; key: string; line: LineView; detail: StepDetail | null }
  | { kind: "run"; key: string; line: LineView; steps: StepView[] }
  | { kind: "say"; key: string; md: string }
  | { kind: "note"; key: string; text: string; warn: boolean; error: boolean };

export interface ImageRef {
  id: string;
  name: string;
}

/** 发来的一个文件，列成卡片。`note`：`HTML · 12 KB`；`link` 同回复里的链接 */
export interface SentView {
  name: string;
  note: string;
  link: string;
}

export type ChatRow =
  | { kind: "user"; key: string; text: string; images: ImageRef[]; undelivered: boolean }
  | { kind: "fold"; key: string; label: string; failed: boolean; count: number; steps: StepView[] }
  | { kind: "step"; key: string; step: StepView }
  | { kind: "run"; key: string; line: LineView; steps: StepView[] }
  | { kind: "shots"; key: string; images: ImageRef[] }
  | { kind: "answer"; key: string; md: string }
  | { kind: "plan"; key: string; md: string }
  | { kind: "sent"; key: string; md: string; images: ImageRef[]; files: SentView[] }
  | { kind: "copy"; key: string; text: string; item: string }
  | { kind: "changes"; key: string; files: FileView[] }
  | { kind: "notice"; key: string; text: string; warn: boolean }
  | { kind: "error"; key: string; text: string; title: string }
  | { kind: "limit"; key: string; head: string; resets: number | null }
  | { kind: "queued"; key: string; text: string; first: boolean; push: boolean }
  | { kind: "pending"; key: string; text: string };

export interface Activity {
  kind: "busy" | "waiting" | "answer" | "plan" | "proxy" | "alert" | "fail";
  text: string;
  /** 下面的小字：程序最后写的几行 */
  note: string;
  stop: boolean;
  /** 带「重新启动」 */
  again: string;
  /** 带「切换到终端」 */
  terminal: boolean;
}

export interface ModeView {
  id: string;
  name: string;
  about: string;
}

export interface ChoiceView {
  id: string;
  label: string;
  /** 写在选项下面的说明（只有列出来的有） */
  detail: string;
  /** 现在用着的是这一项 */
  current: boolean;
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
      /** 在卡片里列出来、点一下就答的选项：这时 `allow`、`others` 是空的，`deny` 是取消 */
      options: ChoiceView[];
      /** `options` 是从低到高的几档：排成一行 */
      row: boolean;
      /** 只能在终端里操作：给「切换到终端」，`deny` 是关闭 */
      terminal: boolean;
    }
  | { kind: "plan"; md: string; allow: ChoiceView | null; deny: ChoiceView | null; others: ChoiceView[] }
  | { kind: "question"; title: string; questions: QuestionView[] };

export interface AskView {
  id: string;
  kind: AskKind;
  /** 人自己打开的面板：不是程序在等 */
  own: boolean;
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
  /** 程序表里的编号 */
  program: string;
  /** 程序的界面认不出了，要到终端操作 */
  unseen: boolean;
  /** 「画面和操作」组还有别的插件能做：给「更换提供方」 */
  swap: boolean;
  model: string;
  effort: string;
  tier: string;
  mode: ModeView | null;
  error: string;
  busy: boolean;
  steer: boolean;
  activity: Activity | null;
  /** 派出去、还在跑的子会话，列在输入框上面 */
  subs: SubRow[];
  asks: AskView[];
  older: boolean;
  loading_older: boolean;
  context_used: number;
  context_max: number;
  commands: CommandView[];
  /** 会话报的各项用量（输入框上方 75% 起的提示） */
  limits: LimitView[];
}

export interface SubRow {
  id: string;
  name: string;
  title: string;
  /** 做了几步、多久了 */
  note: string;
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
