// 插件带来的命令（同电脑版 fr-ui 的 plugin_commands.rs）：会话、文件、仓库的菜单最下面一组，右边小字写是
// 哪个插件的。点了交给主机上的插件做：回一句话就提示一次，要打开网址、复制的在浏览器里做。
import { outcome_note, plugin_commands } from "./core/fr_web";
import { tf } from "./i18n";
import { call, machine } from "./state";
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

interface Outcome {
  message?: string;
  url?: string;
  copy?: string;
}

/** 菜单最下面那一组；没有的是空的。 */
export function commandItems(target: Target): MenuEntry[] {
  const commands = JSON.parse(plugin_commands(machine(), target.kind)) as Command[];
  if (commands.length === 0) return [];
  return [{ sep: true }, ...commands.map((one) => ({ text: one.name, trail: one.plugin, run: () => void run(one, target) }))];
}

async function run(command: Command, target: Target): Promise<void> {
  try {
    const done = await call<Outcome>("plugin.run", { plugin: command.plugin, command: command.id, target });
    if (done.copy) await navigator.clipboard?.writeText(done.copy);
    if (done.url) window.open(done.url, "_blank", "noopener");
    const text = outcome_note(JSON.stringify(done));
    if (text) say({ title: command.name, text, info: true });
  } catch (err) {
    say({ title: tf("「{name}」失败", { name: command.name }), text: reason(err) });
  }
}
