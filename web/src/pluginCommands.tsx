// 插件带来的命令（同电脑版 fr-ui 的 plugin_commands.rs）：各处菜单最下面一组，右边小字写是哪个插件的；对话输入框
// 里打 `/`；快速打开。点了交给主机上的插件做，做完照它回的办（pluginWork.tsx）。
import type { CommandView } from "./chat-types";
import { plugin_commands, plugin_slashed, plugin_slashes } from "./core/fr_web";
import { t, tf } from "./i18n";
import { PluginMark } from "./pluginMark";
import { pluginWork, settle, type Outcome } from "./pluginWork";
import { machine } from "./state";
import { reason, say, type MenuEntry } from "./ui";

/** 放在哪一处，也是对着的那种对象（同核心 `offers::WHERES`）。认得出是哪一个就够了，别的由 kuaid 补齐。 */
export type Target =
  | { kind: "session"; session: string }
  /** 终端、对话里认出来的路径也是文件，带着会话、第几行 */
  | { kind: "file"; path: string; line?: number; session?: string }
  | { kind: "repo"; path: string }
  | { kind: "commit"; path: string; commit: string }
  /** 远程分支写成「远程/分支」 */
  | { kind: "branch"; path: string; branch: string }
  | { kind: "message"; session: string; item: string }
  | { kind: "link"; session: string; url: string }
  | { kind: "input"; session: string; text: string }
  | { kind: "app" };

export interface PluginCommand {
  plugin: string;
  id: string;
  name: string;
  /** SVG；没有是空的 */
  icon: string;
}

export const commandsAt = (place: Target["kind"]) => JSON.parse(plugin_commands(machine(), place)) as PluginCommand[];

/** 菜单最下面那一组；没有的是空的。 */
export function commandItems(target: Target): MenuEntry[] {
  const commands = commandsAt(target.kind);
  if (commands.length === 0) return [];
  return [
    { sep: true },
    ...commands.map((one) => ({
      text: one.name,
      lead: one.icon ? <PluginMark svg={one.icon} /> : undefined,
      trail: one.plugin,
      run: () => void runCommand(one, target),
    })),
  ];
}

/** 运行一条，做完照它回的办。`before`：办之前先做的（输入框里打的那条先清掉，插件回的字才接得上）。返回做成了
 *  没有；取消了的算没做成。 */
export async function runCommand(command: PluginCommand, target: Target, before?: () => void): Promise<boolean> {
  try {
    const done = await pluginWork<Outcome>(command, "plugin.run", { plugin: command.plugin, command: command.id, target });
    if (!done) return false;
    before?.();
    await settle(done, command.name);
    return true;
  } catch (err) {
    say({ title: tf("「{name}」失败", { name: command.name }), text: reason(err) });
    return false;
  }
}

/** 对话输入框里能打的，名字对得上 `query` 的；`own` 是程序自己的命令，撞名的归它。 */
export const slashes = (query: string, own: CommandView[]) =>
  JSON.parse(plugin_slashes(machine(), query, JSON.stringify(own))) as (PluginCommand & { slash: string })[];

/** 要发的这句是不是插件的命令：是哪条、后面的字；不是的是 null，照常发给程序。 */
export const slashed = (text: string, own: CommandView[]) =>
  JSON.parse(plugin_slashed(machine(), text, JSON.stringify(own))) as (PluginCommand & { text: string }) | null;

/** 一条消息、回复的菜单：复制，下面是插件的命令。`said` 是它的原文。 */
export function messageItems(session: string, item: string, said: string): MenuEntry[] {
  return [
    { text: t("复制"), icon: "copy", run: () => void navigator.clipboard?.writeText(said) },
    ...commandItems({ kind: "message", session, item }),
  ];
}
