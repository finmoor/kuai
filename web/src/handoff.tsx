// 转交：选一个能开成对话的预设，在同一个目录开新会话接着聊（同电脑版 fr-chat 的 handoff.rs）。
import { programs_view } from "./core/fr_web";
import { t, tf } from "./i18n";
import { weeklyUsed } from "./Quota";
import { ProgramIcon } from "./Shell";
import { call, can, core, go, keyed, link, machine, type SessionRow } from "./state";
import { fail, reason, type MenuEntry } from "./ui";

interface HandoffChoice {
  id: string;
  name: string;
  icon: { name: string; logo: boolean; color: string };
  preset: string;
}

/** AI 程序叫什么（程序表里的名字），认不出是空的。 */
export function programName(id: string | undefined): string {
  if (!id) return "";
  const [row] = (JSON.parse(programs_view(JSON.stringify({ items: [{ program: id }] }), machine(), false)) as { rows: { id: string; name: string }[] }).rows;
  return row && row.id !== "other" ? row.name : "";
}

/** 能不能转交：主机认得转交、连着；`row` 是哪个会话，要连着对话（和显示成终端还是对话无关）。 */
export function canHandOff(row?: SessionRow): boolean {
  return (!row || row.talk || row.talk_saved) && can("handoff") && link.value.phase === "live";
}

export const HANDOFF_SIZE = { min: 280 };

/** 转交的菜单，顶栏的按钮、会话菜单里的子菜单共用（同电脑版 `handoff::menu`）：标题、能接手的预设和它们订阅本周用了多少、最下面说带上什么。 */
export function handoffItems(session: string): MenuEntry[] {
  const host = core();
  if (!host) return [];
  const choices = JSON.parse(host.handoff_choices()) as HandoffChoice[];
  const items: MenuEntry[] = [{ text: t("在新会话中继续"), head: true }];
  for (const choice of choices) {
    const used = weeklyUsed(choice.preset);
    items.push({
      text: choice.name,
      lead: <ProgramIcon icon={choice.icon.name} color={choice.icon.color} />,
      trail: used === null ? undefined : tf("{window}额度已用 {n}%", { window: t("本周"), n: used }),
      run: () => void handOff(session, choice.id),
    });
  }
  items.push({ sep: true }, { text: t("新会话读取原会话的记录后继续，原会话保留。"), note: true });
  return items;
}

/** 转交给预设 `preset`：模型、思考深度、权限模式照新建会话页给它记下的；开好了显示新会话。 */
async function handOff(session: string, preset: string): Promise<void> {
  const host = core();
  if (!host) return;
  let saved: { chatPicks?: Record<string, { model?: string; effort?: string; mode?: string; tier?: string }> } = {};
  try {
    saved = JSON.parse(localStorage.getItem(keyed("kuai.new")) ?? "{}");
  } catch {
    // 没记过
  }
  const picks = saved.chatPicks?.[preset] ?? {};
  try {
    const plan = JSON.parse(host.handoff(session, preset, JSON.stringify({ ...picks }), "[]")) as { method: string; params: object };
    const got = await call<{ id?: string; term?: string }>(plan.method, plan.params);
    const opened = got.id ?? got.term ?? "";
    if (opened) go(`/s/${encodeURIComponent(opened)}`);
  } catch (err) {
    fail(tf("转交失败：{err}", { err: reason(err) }));
  }
}
