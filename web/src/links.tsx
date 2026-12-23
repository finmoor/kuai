// 插件加的链接（工单号、`#12` 这些，规则在核心 `fr_core::link_rule`）：对话、终端里的由 chatLinks.ts 接着办，提交说明
// 里的画在这里。没写网址的点了交给插件。
import { useEffect, useMemo, useState } from "preact/hooks";
import { link_web, text_links } from "./core/fr_web";
import { openUrl } from "./hostUrl";
import { t, tf } from "./i18n";
import { commandItems } from "./pluginCommands";
import { pluginWork, settle, type Outcome } from "./pluginWork";
import { call, can, generation, machine, tick } from "./state";
import { menu, reason, say, type MenuEntry } from "./ui";

/** 仓库的网页首页：规则的网址里用得到（`{web}`）才问，问到以前、没有的是空的。`session`、`cwd` 有一样就行。 */
export function useLinkWeb(session: string, cwd: string): string {
  const [web, setWeb] = useState("");
  // 插件装上、停用了，规则跟着变
  void tick.value;
  const want = can("shells") && link_web(machine()) && !!(session || cwd);
  const round = generation.value;
  useEffect(() => {
    if (!want) return;
    let gone = false;
    call<{ web: string }>("plugin.link.web", { session, cwd }).then(
      (got) => !gone && setWeb(got.web),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [want, session, cwd, round]);
  return want ? web : "";
}

/** 交给插件打开的一条（核心的 `LinkOpen::Rule`）：`link` 是 `插件/编号`，`name` 是这条规则的名字。 */
export interface RuleLink {
  shown: string;
  link: string;
  name: string;
}

export async function openRule(rule: RuleLink, at: { session?: string; cwd?: string }): Promise<void> {
  const plugin = rule.link.split("/")[0];
  try {
    const done = await pluginWork<Outcome>({ name: rule.name, plugin }, "plugin.link.open", { link: rule.link, text: rule.shown, ...at });
    if (done) await settle(done, rule.name);
  } catch (err) {
    say({ title: tf("无法打开「{name}」", { name: rule.shown }), text: reason(err) });
  }
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 网址的菜单，下面接插件的命令（在会话里的才有）。`ssh` 同 [`openUrl`]。 */
export function urlItems(url: string, session?: string, ssh = false): MenuEntry[] {
  return [
    { text: url, head: true },
    { text: t("在新标签页中打开"), icon: "ext", run: () => openUrl(url, ssh) },
    { text: t("复制链接"), icon: "copy", run: () => copy(url) },
    ...(session ? commandItems({ kind: "link", session, url }) : []),
  ];
}

export function ruleItems(rule: RuleLink, at: { session?: string; cwd?: string }): MenuEntry[] {
  return [
    { text: rule.shown, head: true },
    { text: t("打开"), icon: "ext", trail: rule.link.split("/")[0], run: () => void openRule(rule, at) },
    { text: t("复制"), icon: "copy", run: () => copy(rule.shown) },
  ];
}

interface Piece {
  text: string;
  open?: { kind: "url"; shown: string; url: string } | ({ kind: "rule" } & RuleLink);
  tip?: string;
}

/** 提交说明这样的纯文字：网址、插件加的点得了。`cwd`：哪个仓库里的。 */
export function LinkedText(props: { text: string; cwd: string }) {
  const web = useLinkWeb("", props.cwd);
  const pieces = useMemo(() => JSON.parse(text_links(props.text, machine(), web)) as Piece[], [props.text, web, tick.value]);
  return (
    <>
      {pieces.map((piece, index) => {
        const open = piece.open;
        if (!open) return piece.text;
        const url = open.kind === "url" ? open.url : undefined;
        return (
          <a
            key={index}
            class="tlk"
            // 交给插件的没有地址：当按钮
            {...(url ? { href: url, target: "_blank", rel: "noopener noreferrer" } : { role: "button", tabIndex: 0 })}
            title={piece.tip || undefined}
            onClick={(event) => {
              event.preventDefault();
              if (open.kind === "url") openUrl(open.url);
              else void openRule(open, { cwd: props.cwd });
            }}
            onKeyDown={(event) => event.key === "Enter" && !url && event.currentTarget.click()}
            onContextMenu={(event) => menu(event, open.kind === "url" ? urlItems(open.url) : ruleItems(open, { cwd: props.cwd }))}
          >
            {piece.text}
          </a>
        );
      })}
    </>
  );
}
