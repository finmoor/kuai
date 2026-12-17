// 自定义命令（同电脑版 fr-git/src/repo/custom.rs）：预设里勾了「提交」「分支」「文件」的，出现在这几样的右键菜单
// 最下面，命令里的 `$sha`、`$branch`、`$file`、`$repo`、`$remote` 换成点的那个。默认开一个终端运行；勾了
// 「在后台运行」的交给 kuaid 在仓库目录里用 sh 跑，输出在活动记录里。
import { activityOpen } from "./gitActivity";
import { defaultRemote, splitRemote } from "./gitActions";
import { head, nameOf, refs, repoPath, repos, write, writeCall, type Node } from "./gitState";
import { t, tf } from "./i18n";
import { toolIcon } from "./Shell";
import { core, handshake, listedKeys, termSize, type Call, type Tool } from "./state";
import { openTerm } from "./termMenu";
import { fail, say, type MenuEntry } from "./ui";

type Place = "commit" | "branch" | "file";

interface Custom {
  id: string;
  name: string;
  tool: Tool;
  background: boolean;
}

/** 右键点的是什么：没有的那几样空着。 */
export interface At {
  sha?: string;
  branch?: string;
  file?: string;
}

/** 分支 `name`（本地或远程）指着的提交。 */
function targetOf(name: string): string | undefined {
  const view = refs.value;
  if (!view) return undefined;
  const find = (nodes: Node[]): string | undefined => {
    for (const node of nodes) {
      if (node.branch?.name === name) return node.branch.target;
      const deeper = node.children && find(node.children);
      if (deeper) return deeper;
    }
    return undefined;
  };
  return find(view.branches) ?? find(view.remotes.flatMap((remote) => remote.children));
}

/** 命令里的变量换成什么：没点着的那几样用当前的（当前分支、HEAD）。 */
function varsOf(at: At) {
  const now = head.value;
  const path = repoPath.value;
  const upstream = now?.upstream;
  return {
    sha: at.sha ?? (at.branch ? targetOf(at.branch) : undefined) ?? now?.head ?? "",
    branch: at.branch ?? now?.branch ?? "",
    file: at.file ?? "",
    repo: repos.value.find((repo) => repo.path === path)?.name ?? nameOf(path),
    // 有网页的那个远程：上游所在的，没有上游用默认的
    remote: (upstream && splitRemote(upstream)?.[0]) || defaultRemote(),
  };
}

/** 运行一条自定义命令：变量换好以后，在新终端里输入，或者在后台执行。 */
async function run(command: Custom, at: At): Promise<void> {
  const host = core();
  const hello = handshake();
  if (!host || !hello) return;
  const dir = repoPath.value;
  const { cols, rows } = termSize();
  let plan: { term?: Call; background?: string };
  try {
    plan = JSON.parse(
      host.custom_run(command.id, JSON.stringify(varsOf(at)), dir, await listedKeys(), cols, rows, hello.os, hello.shell ?? ""),
    ) as { term?: Call; background?: string };
  } catch (err) {
    fail(err instanceof Error ? err.message : String(err));
    return;
  }
  if (plan.term) {
    const term = plan.term;
    await openTerm(async () => term);
    return;
  }
  const what = writeCall("repo.custom.run", { command: plan.background ?? "" });
  if (!what) return;
  const end = await write(command.name, what, { live: true, quiet: true });
  if (end.cancelled) return;
  // 后台运行的命令只有活动记录里看得到输出：提示留着，等人点「查看输出」或关掉
  const output = end.op ? [{ label: t("查看输出"), run: () => (activityOpen.value = { repo: dir, op: end.op }) }] : [];
  if (end.ok) say({ text: tf("「{name}」已完成", { name: command.name }), sticky: true, actions: output });
  // 是自己写的命令：不按 git 的报错解释
  else say({ title: tf("「{name}」失败", { name: command.name }), text: t("命令的输出如下。"), detail: end.detail || end.hint, sticky: true, actions: output });
}

/** 这种对象的自定义命令，加在右键菜单的最下面（没有就是空的）。 */
export function customItems(place: Place, at: At): MenuEntry[] {
  const host = core();
  if (!host) return [];
  const commands = JSON.parse(host.custom_commands(place)) as Custom[];
  if (commands.length === 0) return [];
  return [
    { sep: true },
    ...commands.map((command) => ({ text: command.name, icon: toolIcon(command.tool).name, run: () => void run(command, at) })),
  ];
}
