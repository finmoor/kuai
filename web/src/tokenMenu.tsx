// 输入框里打 `/`、`$`、`@` 弹的菜单（同电脑版 fr-chat 的 menu.rs）：对话页、新建会话页共用。
// 光标前面那个词是 `/`（只在最前面）、`$`、`@` 开头就弹出命令、技能、文件；上下键选，回车或 Tab 换进去，
// Esc 只收起（那个词没变就不再弹）。插件的接在后面：`/` 里是它的命令，`@` 里一种候选一段（提交、分支）。
import { Fragment } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { CommandView } from "./chat-types";
import { mention_sections, plugin_mentions } from "./core/fr_web";
import { t } from "./i18n";
import { slashes } from "./pluginCommands";
import { PluginMark } from "./pluginMark";
import { call, can, connection, machine } from "./state";

/** 最多列这么多 */
const MENU_MAX = 50;
/** 插件也给了候选时，文件、插件的一种各列这么多：别把后面的挤到看不见 */
const FILES_SHARED = 12;
const MENTIONS_EACH = 8;
/** 打字停下这么久再去找文件、问插件（毫秒） */
const FILES_DELAY = 90;

type Kind = "command" | "skill" | "file";

interface Item {
  /** 换进输入框的字（不带后面的空格） */
  insert: string;
  label: string;
  detail: string;
  /** 行尾的小字：哪个插件的 */
  trail?: string;
  /** 名字是普通的字，不是代码 */
  plain?: boolean;
  /** 这一段的第几条都一样：同一段里名字可能重复，拿它凑成唯一的键 */
  section?: string;
}

interface Section {
  title: string;
  /** 插件给的：图标、哪个插件 */
  plugin?: { name: string; icon: string };
  items: Item[];
}

export interface TokenMenu {
  kind: Kind;
  start: number;
  sections: Section[];
  /** 各段的连起来：`selected` 数的是它 */
  items: Item[];
  searching: boolean;
  /** 列着的还是上一个词的：画淡，选不了 */
  stale: boolean;
  selected: number;
}

/** 输入框里现在的样子和周围。 */
export interface TokenAsk {
  text: string;
  caret: number;
  /** 程序自己的命令、技能 */
  commands: CommandView[];
  /** 空着不找文件 */
  cwd: string;
  /** 已经开着的会话；新建会话页没有，也就没有插件的命令 */
  session?: string;
  /** 不弹：新建会话页开成终端时 */
  off?: boolean;
  /** 不列插件的命令：等着回答确认、提问时，打的字是给它的 */
  asking?: boolean;
}

/** 光标前面那个词：`/`（只在最前面）、`$`、`@` 开头的是哪种、从哪开始、后面的字。 */
function token(text: string, caret: number): { kind: Kind; start: number; query: string } | null {
  const before = text.slice(0, caret);
  const space = Math.max(before.lastIndexOf(" "), before.lastIndexOf("\n"), before.lastIndexOf("\t"));
  const start = space + 1;
  const word = before.slice(start);
  const kind: Kind | null = word.startsWith("/") && start === 0 ? "command" : word.startsWith("$") ? "skill" : word.startsWith("@") ? "file" : null;
  return kind ? { kind, start, query: word.slice(1) } : null;
}

/** 名字对不对得上：开头对上的排前面，中间有的排后面，对不上是 null。 */
function rank(name: string, query: string): number | null {
  if (!query) return 1;
  const at = name.toLowerCase().indexOf(query.toLowerCase());
  return at === 0 ? 0 : at > 0 ? 1 : null;
}

function commandItems(commands: CommandView[], kind: Kind, query: string): Item[] {
  const skill = kind === "skill";
  const sigil = skill ? "$" : "/";
  return commands
    .filter((command) => command.skill === skill)
    .map((command) => ({ command, rank: rank(command.name, query) }))
    .filter((one): one is { command: CommandView; rank: number } => one.rank !== null)
    .sort((a, b) => a.rank - b.rank)
    .slice(0, MENU_MAX)
    .map(({ command }) => ({ insert: `${sigil}${command.name}`, label: `${sigil}${command.name}`, detail: command.detail }));
}

/** 插件给的候选，问到的那份。 */
interface Mentioned {
  key: string;
  plugin: string;
  name: string;
  icon: string;
  items: { text: string; label: string; detail?: string }[];
}

/** `@` 后面是 `query` 时插件给的候选（null 是没在打 `@`）：字变了取消上一次；问着时（`busy`）留着上一次的。 */
function useMentions(query: string | null, ask: Pick<TokenAsk, "cwd" | "session">): { sections: Mentioned[]; busy: boolean } {
  const [got, setGot] = useState<{ query: string; sections: Mentioned[] } | null>(null);
  const on = query !== null && can("shells") && plugin_mentions(machine());
  useEffect(() => {
    if (!on) {
      setGot(null);
      return;
    }
    let stop: (() => void) | null = null;
    let gone = false;
    // 只打了 `@` 时不等：叫插件先起来，不问
    const timer = window.setTimeout(
      () => {
        const stream = connection()?.stream("plugin.mention", { query, cwd: ask.cwd, session: ask.session ?? "", limit: MENTIONS_EACH }, () => undefined);
        if (!stream) return;
        stop = stream.cancel;
        const done = (sections: Mentioned[]) => !gone && setGot({ query, sections });
        stream.done.then(
          (end) => done(JSON.parse(mention_sections(machine(), JSON.stringify(end.head.result))) as Mentioned[]),
          () => done([]),
        );
      },
      query ? FILES_DELAY : 0,
    );
    return () => {
      gone = true;
      window.clearTimeout(timer);
      stop?.();
    };
  }, [on, query, ask.cwd, ask.session]);
  if (!on || !query) return { sections: [], busy: false };
  return { sections: got?.sections ?? [], busy: got?.query !== query };
}

/** 菜单的状态。 */
export function useTokenMenu(ask: TokenAsk) {
  const { text, caret, commands, cwd, session } = ask;
  const [files, setFiles] = useState<{ query: string; paths: string[] } | null>(null);
  const [searching, setSearching] = useState(false);
  const [selected, setSelected] = useState(0);
  const [closed, setClosed] = useState<{ start: number; query: string } | null>(null);
  const last = useRef<Section[]>([]);
  const found = ask.off ? null : token(text, caret);
  const mentioned = useMentions(found?.kind === "file" ? found.query : null, ask);
  const wantFiles = found?.kind === "file" && files?.query !== found.query ? found.query : null;
  useEffect(() => {
    if (wantFiles === null) return;
    if (!cwd) {
      setFiles({ query: wantFiles, paths: [] });
      return;
    }
    let gone = false;
    setSearching(true);
    const timer = window.setTimeout(() => {
      void call<{ paths: string[] }>("chat.files", { cwd, query: wantFiles, limit: MENU_MAX }).then(
        (list) => !gone && (setFiles({ query: wantFiles, paths: list.paths }), setSearching(false)),
        () => !gone && (setFiles({ query: wantFiles, paths: [] }), setSearching(false)),
      );
    }, FILES_DELAY);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [wantFiles, cwd]);
  let menu: TokenMenu | null = null;
  if (found && !(closed && closed.start === found.start && closed.query === found.query)) {
    let sections: Section[];
    let looking = false;
    if (found.kind === "file") {
      const plugged = mentioned.sections;
      looking = searching || mentioned.busy;
      // 文件还在找：先留着上一次的，免得插件的先到、文件再插到前面
      sections =
        files?.query === found.query
          ? [
              {
                title: t("文件"),
                items: files.paths.slice(0, plugged.length > 0 ? FILES_SHARED : MENU_MAX).map((path) => ({ insert: `@${path}`, label: path, detail: "" })),
              },
              ...plugged.map((one) => ({
                title: one.name,
                plugin: { name: one.plugin, icon: one.icon },
                items: one.items.map((item) => ({ insert: item.text, label: item.label, detail: item.detail ?? "", plain: true, section: one.key })),
              })),
            ]
          : last.current;
      last.current = sections;
    } else {
      sections = [{ title: found.kind === "command" ? t("命令") : t("技能"), items: commandItems(commands, found.kind, found.query) }];
      if (found.kind === "command" && session && !ask.asking) {
        const plugged = slashes(found.query, commands);
        sections.push({
          title: t("插件"),
          items: plugged.map((one) => ({ insert: `/${one.slash}`, label: `/${one.slash}`, detail: one.name, trail: one.plugin, section: "plugin" })),
        });
      }
    }
    sections = sections.filter((one) => one.items.length > 0);
    const items = sections.flatMap((one) => one.items);
    if (items.length > 0 || found.kind === "file") {
      const stale = found.kind === "file" && files?.query !== found.query;
      menu = { kind: found.kind, start: found.start, sections, items, searching: looking, stale, selected: Math.min(selected, Math.max(items.length - 1, 0)) };
    }
  }
  useEffect(() => setSelected(0), [found?.kind, found?.start, found?.query]);
  useEffect(() => {
    if (!found) setClosed(null);
  }, [found === null]);
  return {
    menu,
    /** 上下键挪 */
    step(delta: number) {
      if (!menu || menu.items.length === 0) return;
      setSelected((menu.selected + delta + menu.items.length) % menu.items.length);
    },
    hover: setSelected,
    /** Esc：收起，那个词没变就不再弹 */
    close() {
      if (found) setClosed({ start: found.start, query: found.query });
    },
    /** 换进去：新的字和光标的位置 */
    take(index: number): { text: string; caret: number } | null {
      const item = menu?.items[index];
      if (!menu || !item || menu.stale) return null;
      const insert = `${item.insert} `;
      return { text: text.slice(0, menu.start) + insert + text.slice(caret), caret: menu.start + insert.length };
    },
  };
}

/** 菜单（同电脑版 `menu::render`）：在卡片上面（对话页）或下面（新建会话页），最高 320／260。 */
export function TokenMenuView(props: { menu: TokenMenu; below?: boolean; onHover: (index: number) => void; onPick: (index: number) => void }) {
  const { menu } = props;
  const box = useRef<HTMLDivElement>(null);
  // 上下键选到看不见的地方：滚过去
  useEffect(() => {
    box.current?.querySelector(".tmi.on")?.scrollIntoView({ block: "nearest" });
  }, [menu.selected]);
  let index = -1;
  return (
    <div class={`tmenu ${props.below ? "below" : ""} ${menu.stale ? "stale" : ""}`} ref={box} onMouseDown={(event) => event.preventDefault()}>
      {menu.items.length === 0 && (
        <>
          <div class="tmh">{t("文件")}</div>
          <div class="pempty">{menu.searching ? t("正在查找…") : t("无匹配结果")}</div>
        </>
      )}
      {menu.sections.map((section) => (
        <Fragment key={section.items[0].section ?? menu.kind}>
          <div class="tmh">
            {section.plugin && <PluginMark svg={section.plugin.icon} />}
            <span>{section.title}</span>
            {section.plugin && <small>{section.plugin.name}</small>}
          </div>
          {section.items.map((item) => {
            const at = ++index;
            return (
              <button
                key={item.insert}
                class={`tmi ${at === menu.selected ? "on" : ""}`}
                onMouseEnter={() => props.onHover(at)}
                onClick={() => props.onPick(at)}
              >
                <span class={`tml ${item.plain ? "plain" : menu.kind === "file" ? "wide" : ""}`} title={item.plain ? item.label : undefined}>
                  {item.label}
                </span>
                {item.detail && <span class="tmd">{item.detail}</span>}
                {item.trail && <span class="tmr">{item.trail}</span>}
              </button>
            );
          })}
        </Fragment>
      ))}
    </div>
  );
}
