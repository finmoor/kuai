// 「新建终端」菜单（同电脑版 fr-ui/src/presets.rs 的 menu）：只开 shell、各个预设、在新终端继续上次对话、
// 运行命令、管理预设。
import { t, tf } from "./i18n";
import { PresetIcon, type IconView } from "./ManagePresets";
import { beginTalk } from "./New";
import { termPrefs, veilTerm } from "./termPrefs";
import { call, core, go, listed, listedKeys, open, see, termSize, type Call, type Tool } from "./state";
import { attempt, fail, form, reason, type MenuEntry } from "./ui";

interface PresetView {
  id: string;
  name: string;
  /** 能开成对话 */
  chat: boolean;
  no_chat: string;
  chat_name: string;
  program: string;
  runner: unknown;
  tool: Tool;
  icon: IconView;
}
interface TermChoices {
  presets: PresetView[];
  resumable: PresetView[];
  default: string;
}

/** 在 `dir` 开一个终端，开好了去看它。`what` 见核心的 `open_term`。 */
export async function startTerm(dir: string, what: string): Promise<void> {
  const host = core();
  if (!host) return;
  if (termPrefs.value.sessionShow === "chat" && what.startsWith("preset:")) {
    const choices = JSON.parse(host.term_choices()) as TermChoices;
    const preset = choices.presets.find((one) => `preset:${one.id}` === what);
    // 只能在主机上开对话的预设选了运行环境：照旧开终端
    if (preset?.chat && !(preset.runner && preset.no_chat)) return beginTalk(dir, preset);
  }
  const { cols, rows } = termSize();
  const ai = what.startsWith("resume:");
  await openTerm(async () => JSON.parse(host.open_term(dir, what, await listedKeys(), cols, rows)) as Call, ai);
}

/** 在 `dir` 运行默认预设（没有默认的开 shell；同电脑版 NewTerminal）。 */
export function startDefault(dir: string): void {
  const host = core();
  const choices: TermChoices | null = host ? (JSON.parse(host.term_choices()) as TermChoices) : null;
  void startTerm(dir, choices?.default ? `preset:${choices.default}` : "");
}

/** 照 `ask` 给的 `term.open` 开一个终端，开好了去看它。`ai`：里面起的是 AI 程序。 */
export async function openTerm(ask: () => Promise<Call>, ai = false): Promise<void> {
  try {
    const id = await open(await ask());
    if (ai) veilTerm(id);
    await listed(id);
    see(id);
    go(`/s/${encodeURIComponent(id)}`);
  } catch (err) {
    fail(tf("终端启动失败：{err}", { err: reason(err) }));
  }
}

/** 「运行命令…」：问一条命令，开终端输入它；勾了「同时存为预设」的另外存一个预设。`place` 写在标题里。 */
async function runCommand(dir: string, place: string): Promise<void> {
  const values = await form({
    title: tf("在 {repo} 中运行命令", { repo: place }),
    body: t("在仓库目录的新终端中运行。"),
    fields: [
      { name: "command", placeholder: t("例如 npm run dev"), value: "", mono: true },
      { name: "save", check: true, label: t("同时存为预设"), value: false },
    ],
    action: t("运行"),
  });
  const command = String(values?.command ?? "").trim();
  if (!values || !command) return;
  const host = core();
  if (values.save && host) {
    const ops = JSON.parse(host.preset_add_command(command)) as unknown[];
    await attempt(() => call("state.apply", { ops }));
  }
  await startTerm(dir, `command:${command}`);
}

/** 菜单项。`dir` 是在哪开，`place` 是它叫什么（仓库名）。 */
export function termMenu(dir: string, place: string): MenuEntry[] {
  const host = core();
  const choices: TermChoices = host ? (JSON.parse(host.term_choices()) as TermChoices) : { presets: [], resumable: [], default: "" };
  // 预设照它自己的图标、颜色画（同电脑版 `menu_row`）
  const row = (preset: PresetView, what: string): MenuEntry => ({
    text: preset.name,
    lead: <PresetIcon icon={preset.icon} />,
    run: () => void startTerm(dir, `${what}:${preset.id}`),
  });
  const items: MenuEntry[] = [
    { text: t("终端"), icon: "term", run: () => void startTerm(dir, "") },
    ...choices.presets.map((preset) => row(preset, "preset")),
  ];
  // 继续上次的对话是一个子菜单（同电脑版）
  if (choices.resumable.length > 0) {
    items.push(
      { sep: true },
      { text: t("在新终端继续上次对话"), icon: "undo", children: choices.resumable.map((preset) => row(preset, "resume")) },
    );
  }
  items.push(
    { sep: true },
    { text: t("运行命令…"), run: () => void runCommand(dir, place) },
    { text: t("管理预设…"), run: () => go("/manage/presets") },
  );
  return items;
}
