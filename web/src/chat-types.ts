// 核心（crates/fr-web/src/chat.rs）给的对话数据的样子。
import type { Mark } from "./icons";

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
  state: "pending" | "active" | "done" | "skipped" | "failed";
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
  | { kind: "user"; key: string; text: string; images: ImageRef[]; undelivered: boolean; at: number }
  /** 别的会话发来的，画成卡片 */
  | { kind: "mail"; key: string; number: string; name: string; tail: string; reply: boolean; failed: boolean; md: string }
  | { kind: "fold"; key: string; fresh: boolean; label: string; failed: boolean; count: number; steps: StepView[] }
  | { kind: "step"; key: string; step: StepView }
  | { kind: "run"; key: string; line: LineView; steps: StepView[] }
  | { kind: "shots"; key: string; images: ImageRef[] }
  | { kind: "answer"; key: string; md: string }
  | { kind: "plan"; key: string; md: string }
  | { kind: "sent"; key: string; md: string; images: ImageRef[]; files: SentView[] }
  /** 写了一条项目记忆：点了看那一条。`project` 是在哪个项目里，空的照会话启动时的目录找 */
  | { kind: "noted"; key: string; name: string; about: string; project: string }
  | { kind: "end"; key: string; label: string; at: number; text: string; item: string }
  | { kind: "changes"; key: string; files: FileView[] }
  | { kind: "notice"; key: string; text: string; warn: boolean }
  | { kind: "error"; key: string; text: string; title: string }
  | { kind: "limit"; key: string; head: string; resets: number | null; go_on: boolean | null }
  | { kind: "queued"; key: string; text: string; images: ImageRef[]; first: boolean; push: boolean }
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

/** 照着按键的一块终端画面。 */
export interface ScreenView {
  tree: ModTree;
  /** 复制的字 */
  text: string;
  keys: { key: string; label: string }[];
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
      /** 要照画面按键的：给「切换到终端」，`deny` 是关闭 */
      terminal: boolean;
      screen: ScreenView | null;
    }
  | { kind: "plan"; md: string; allow: ChoiceView | null; deny: ChoiceView | null; others: ChoiceView[] }
  | { kind: "question"; title: string; questions: QuestionView[] };

export interface AskView {
  id: string;
  kind: AskKind;
  /** 人自己打开的面板：不是程序在等 */
  own: boolean;
  /** 程序没停下来等：能先收起来，能只答几题，停下、换模型、发话照常。各题的编号，别的是空的 */
  later: string[];
}

export interface CommandView {
  name: string;
  detail: string;
  hint: string;
  /** 是技能（`$` 列），不是命令（`/` 列） */
  skill: boolean;
}

/** 在等的一条回复：发给了谁、等了多久 */
export interface AwaitRow {
  id: string;
  number: string;
  name: string;
  note: string;
  /** 还没送到 */
  queued: boolean;
}

/** 旁问（`/btw`）的卡片 */
export interface AsideBox {
  word: string;
  /** 先问的在前，至少一条 */
  rows: { id: string; ask: string; md: string; error: string; busy: boolean }[];
  /** 最新的一条能「交给子任务」 */
  fork: boolean;
}

/** 程序列的步骤，这一轮做到哪了。`count`：`4/11`；`now`：正在做的一步；`note`：「1 项已跳过」 */
export interface StepsView {
  count: string;
  now: string;
  note: string;
  todos: TodoView[];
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
  steps: StepsView | null;
  /** 派出去、还在跑的子会话，列在输入框上面 */
  subs: SubRow[];
  /** 发给别的会话、在等回复的，和 `subs` 列在一起 */
  awaits: AwaitRow[];
  aside: AsideBox | null;
  asks: AskView[];
  older: boolean;
  loading_older: boolean;
  context_used: number;
  context_max: number;
  commands: CommandView[];
  /** 会话报的各项用量（输入框上方 75% 起的提示） */
  limits: LimitView[];
  /** 程序的 mod 画的横条，输入框上方；没有的 `roots` 是空的 */
  band: ModTree;
  /** 它们开着的面板，右侧栏里一个一个标签 */
  panes: PaneTab[];
  /** 点上下文百分比有明细看（`chat.context`） */
  parts: boolean;
  /** 能发话：开着的会话，程序让发的子任务 */
  say: boolean;
  /** 能停下正在干的 */
  stop: boolean;
  /** 程序不让给这个子任务发话的原因；没有的是空的 */
  mute: string;
}

// 以下几个见 fr-front `mods`

/** 一棵树拉平成一列，孩子写的是下标。 */
export interface ModTree {
  nodes: ModNode[];
  roots: number[];
}

export type ModNode =
  | { kind: "box"; style: ModStyle; kids: number[] }
  /** `cut`：一行放不下就截断 */
  | { kind: "text"; spans: ModSpan[]; cut: boolean }
  /** 一格一格的图，每行从左到右几截 */
  | { kind: "raster"; columns: number; rows: ModSpan[][] }
  /** `fill` 是百分之几；没有是不知道什么时候完 */
  | { kind: "bar"; label: string; note: string; fill: number | null; color: string };

/** 颜色是 `#rrggbb` 或名字，空的是默认。 */
export interface ModSpan {
  text: string;
  color: string;
  back: string;
  bold: boolean;
  dim: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
}

type ModPlace = "start" | "center" | "end" | "between" | "around";
interface ModSides {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

/** 左右的是几格，上下的是几行。 */
export interface ModStyle {
  column: boolean;
  wrap: boolean;
  gap: number;
  width: number | null;
  /** 上一层的百分之几 */
  share: number | null;
  height: number | null;
  grow: number;
  /** 不许变窄 */
  firm: boolean;
  justify: ModPlace;
  align: ModPlace;
  pad: ModSides;
  margin: ModSides;
  border: string;
  back: string;
}

export interface PaneTab {
  key: string;
  title: string;
  /** 变了就重读画面（`chat.pane`） */
  rev: number;
}

/** 上下文明细。 */
export interface ContextView {
  percent: number;
  used: string;
  max: string;
  rows: ContextRow[];
}

export interface ContextRow {
  id: string;
  label: string;
  tokens: string;
  share: string;
  /** 占一共的千分之几 */
  part: number;
  color: string;
  /** 用掉的；不是的是压缩预留、可用空间 */
  used: boolean;
  more: { name: string; tokens: string }[];
}

/** 右侧栏的指令、记忆、MCP 服务。 */
export interface AboutView {
  rules: RuleRow[];
  /** 有几条记忆；没有记忆这回事是 null */
  memories: number | null;
  servers: ServerRow[];
  /** MCP 服务的清单改过，这个会话还是旧的那份 */
  late: boolean;
}

/** 一份指令：读写照 `fs.*` 的 `repo`（`dir`）、`path`（`name`） */
export interface RuleRow {
  scope: string;
  label: string;
  note: string;
  dir: string;
  name: string;
  exists: boolean;
}

export interface ServerRow {
  name: string;
  mark: Mark;
  state: string;
  /** 没带上：`state` 是原因，用警告色 */
  warn: boolean;
  /** 写在哪个文件里、由谁提供 */
  from: string;
  connected: boolean;
  /** 能重新连接 */
  again: boolean;
}

export interface MemoryPage {
  dir: string;
  rows: MemoryRow[];
}

export interface MemoryRow {
  file: string;
  name: string;
  about: string;
  kind: string;
  updated: number;
  /** 索引：能改不能删 */
  index: boolean;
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
