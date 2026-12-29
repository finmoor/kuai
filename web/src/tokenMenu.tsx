// 输入框里打 `/`、`$`、`@` 弹的菜单（同电脑版 fr-chat 的 menu.rs）：对话页、新建会话页共用。
// 认哪个词、列哪些、分几段是核心的（`fr-front/src/tokens.rs`），这里去找文件、问插件；上下键选，回车或 Tab
// 换进去，Esc 只收起（那个词没变就不再弹）。
import { Fragment } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { CommandView } from "./chat-types";
import { plugin_mentions, token_at, token_commands, token_files } from "./core/fr_web";
import { t } from "./i18n";
import { PluginMark } from "./pluginMark";
import { call, can, connection, machine } from "./state";

/** 文件、插件的一种最多要这么多 */
const MENU_MAX = 50;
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
  trail: string;
  /** 名字是普通的字，不是代码 */
  plain: boolean;
}

interface Section {
  title: string;
  /** 插件给的：哪个插件、图标；别的是空的 */
  plugin: string;
  icon: string;
  /** 标题右边写是哪个插件的；随 Kuai 提供的不写 */
  by: string;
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

/** 光标前面那个词。 */
function token(text: string, caret: number): { kind: Kind; start: number; query: string } | null {
  return JSON.parse(token_at(text.slice(0, caret)));
}

/** 插件什么也没给 */
const NONE = '{"items":[]}';

/** `@` 后面是 `query` 时主机给的候选：各主机的会话、插件给的（null 是没在打 `@`；`plugin.mention` 回的原样）：字变了取消上一次；问着时
 *  （`busy`）留着上一次的。 */
function useMentions(query: string | null, ask: Pick<TokenAsk, "cwd" | "session">): { found: string; busy: boolean } {
  const { cwd } = ask;
  const [got, setGot] = useState<{ query: string; cwd: string; found: string } | null>(null);
  // 只打了 `@` 时也列会话；旧版主机没有
  const sessions = can("mail");
  const on = query !== null && (sessions || (can("shells") && plugin_mentions(machine())));
  useEffect(() => {
    if (!on) {
      setGot(null);
      return;
    }
    let stop: (() => void) | null = null;
    let gone = false;
    // 只打了 `@` 时不等：叫插件先起来
    const timer = window.setTimeout(
      () => {
        const stream = connection()?.stream("plugin.mention", { query, cwd, session: ask.session ?? "", limit: MENTIONS_EACH }, () => undefined);
        if (!stream) return;
        stop = stream.cancel;
        const done = (found: string) => !gone && setGot({ query, cwd, found });
        stream.done.then(
          (end) => done(JSON.stringify(end.head.result)),
          () => done(NONE),
        );
      },
      query ? FILES_DELAY : 0,
    );
    return () => {
      gone = true;
      window.clearTimeout(timer);
      stop?.();
    };
  }, [on, query, cwd, ask.session]);
  if (!on || (!query && !sessions)) return { found: NONE, busy: false };
  // 只打了 `@` 的和后面有字的不混着用
  const mine = got?.cwd === cwd && !got.query === !query ? got : null;
  return { found: mine?.found ?? NONE, busy: Boolean(query) && mine?.query !== query };
}

/** 菜单的状态。 */
export function useTokenMenu(ask: TokenAsk) {
  const { text, caret, commands, cwd, session } = ask;
  // 照哪个目录找的：新建会话页会换仓库
  const [files, setFiles] = useState<{ query: string; cwd: string; paths: string[] } | null>(null);
  const [searching, setSearching] = useState(false);
  const [selected, setSelected] = useState(0);
  const [closed, setClosed] = useState<{ start: number; query: string } | null>(null);
  const last = useRef<{ cwd: string; sections: Section[] }>({ cwd: "", sections: [] });
  const found = ask.off ? null : token(text, caret);
  const mentioned = useMentions(found?.kind === "file" ? found.query : null, ask);
  const ready = files !== null && files.query === found?.query && files.cwd === cwd;
  const wantFiles = found?.kind === "file" && !ready ? found.query : null;
  useEffect(() => {
    if (wantFiles === null) return;
    if (!cwd) {
      setFiles({ query: wantFiles, cwd, paths: [] });
      return;
    }
    let gone = false;
    setSearching(true);
    const timer = window.setTimeout(() => {
      void call<{ paths: string[] }>("chat.files", { cwd, query: wantFiles, limit: MENU_MAX }).then(
        (list) => !gone && (setFiles({ query: wantFiles, cwd, paths: list.paths }), setSearching(false)),
        () => !gone && (setFiles({ query: wantFiles, cwd, paths: [] }), setSearching(false)),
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
      looking = searching || mentioned.busy;
      // 文件还在找：先留着上一次的，免得插件的先到、文件再插到前面；换了目录的不留
      const kept = last.current.cwd === cwd ? last.current.sections : [];
      sections = ready ? (JSON.parse(token_files(machine(), JSON.stringify(files.paths), mentioned.found)) as Section[]) : kept;
      last.current = { cwd, sections };
    } else {
      const plugged = !!session && !ask.asking;
      sections = JSON.parse(token_commands(machine(), found.kind === "skill", found.query, JSON.stringify(commands), plugged)) as Section[];
    }
    const items = sections.flatMap((one) => one.items);
    if (items.length > 0 || found.kind === "file") {
      const stale = found.kind === "file" && !ready;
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
export function TokenMenuView(props: { menu: TokenMenu; onHover: (index: number) => void; onPick: (index: number) => void }) {
  const { menu } = props;
  const box = useRef<HTMLDivElement>(null);
  // 上下键选到看不见的地方：滚过去
  useEffect(() => {
    box.current?.querySelector(".tmi.on")?.scrollIntoView({ block: "nearest" });
  }, [menu.selected]);
  let index = -1;
  return (
    <div class={`tmenu ${menu.stale ? "stale" : ""}`} ref={box} onMouseDown={(event) => event.preventDefault()}>
      {menu.items.length === 0 && (
        <>
          <div class="tmh">{t("文件")}</div>
          <div class="pempty">{menu.searching ? t("正在查找…") : t("无匹配结果")}</div>
        </>
      )}
      {menu.sections.map((section) => (
        <Fragment key={`${section.plugin}/${section.title}`}>
          <div class="tmh">
            {section.plugin && <PluginMark svg={section.icon} />}
            <span>{section.title}</span>
            {section.by && <small>{section.by}</small>}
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
