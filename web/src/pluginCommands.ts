// 插件带来的命令（同电脑版 fr-ui 的 plugin_commands.rs）：会话、文件、仓库的菜单最下面一组，右边小字写是
// 哪个插件的。点了交给主机上的插件做，做完照它回的办（pluginWork.tsx）。
import { plugin_commands } from "./core/fr_web";
import { tf } from "./i18n";
import { pluginWork, settle, type Outcome } from "./pluginWork";
import { machine } from "./state";
import { reason, say, type MenuEntry } from "./ui";

interface Command {
  plugin: string;
  id: string;
  name: string;
}

interface Target {
  kind: "session" | "file" | "repo";
  session?: string;
  path?: string;
}

/** 菜单最下面那一组；没有的是空的。 */
export function commandItems(target: Target): MenuEntry[] {
  const commands = JSON.parse(plugin_commands(machine(), target.kind)) as Command[];
  if (commands.length === 0) return [];
  return [{ sep: true }, ...commands.map((one) => ({ text: one.name, trail: one.plugin, run: () => void run(one, target) }))];
}

async function run(command: Command, target: Target): Promise<void> {
  try {
    const done = await pluginWork<Outcome>(command, "plugin.run", { plugin: command.plugin, command: command.id, target });
    if (done) await settle(done, command.name);
  } catch (err) {
    say({ title: tf("「{name}」失败", { name: command.name }), text: reason(err) });
  }
}
