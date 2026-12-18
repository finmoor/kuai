// 输入框里打 `/`、`$`、`@` 弹的菜单（同电脑版 fr-chat 的 menu.rs）：对话页、新建会话页共用。
// 光标前面那个词是 `/`（只在最前面）、`$`、`@` 开头就弹出命令、技能、文件；上下键选，回车或 Tab 换进去，
// Esc 只收起（那个词没变就不再弹）。
import { useEffect, useRef, useState } from "preact/hooks";
import type { CommandView } from "./chat-types";
import { t } from "./i18n";
import { call } from "./state";

/** 最多列这么多 */
const MENU_MAX = 50;
/** 打字停下这么久再去找文件（毫秒） */
const FILES_DELAY = 90;

type Kind = "command" | "skill" | "file";

interface Item {
  /** 换进输入框的字（不带后面的空格） */
  insert: string;
  label: string;
  detail: string;
}

export interface TokenMenu {
  kind: Kind;
  start: number;
  items: Item[];
  searching: boolean;
  selected: number;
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

/** 菜单的状态。`cwd` 空着不找文件；`enabled` 为假（新建会话页开成终端时）不弹。 */
export function useTokenMenu(text: string, caret: number, commands: CommandView[], cwd: string, enabled = true) {
  const [files, setFiles] = useState<{ query: string; paths: string[] } | null>(null);
  const [searching, setSearching] = useState(false);
  const [selected, setSelected] = useState(0);
  const [closed, setClosed] = useState<{ start: number; query: string } | null>(null);
  const last = useRef<Item[]>([]);
  const found = enabled ? token(text, caret) : null;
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
    let items: Item[];
    if (found.kind === "file") {
      // 还在找：先留着上一次的
      items =
        files?.query === found.query
          ? files.paths.slice(0, MENU_MAX).map((path) => ({ insert: `@${path}`, label: path, detail: "" }))
          : last.current;
    } else items = commandItems(commands, found.kind, found.query);
    if (items.length > 0 || found.kind === "file") {
      menu = { kind: found.kind, start: found.start, items, searching: found.kind === "file" && searching, selected: Math.min(selected, Math.max(items.length - 1, 0)) };
      if (found.kind === "file") last.current = items;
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
      if (!menu || !item) return null;
      const insert = `${item.insert} `;
      return { text: text.slice(0, menu.start) + insert + text.slice(caret), caret: menu.start + insert.length };
    },
  };
}

/** 菜单（同电脑版 `menu::render`）：在卡片上面（对话页）或下面（新建会话页），最高 320／260。 */
export function TokenMenuView(props: { menu: TokenMenu; below?: boolean; onHover: (index: number) => void; onPick: (index: number) => void }) {
  const { menu } = props;
  const title = menu.kind === "command" ? t("命令") : menu.kind === "skill" ? t("技能") : t("文件");
  return (
    <div class={`tmenu ${props.below ? "below" : ""}`} onMouseDown={(event) => event.preventDefault()}>
      <div class="tmh">{title}</div>
      {menu.items.length === 0 && <div class="pempty">{menu.searching ? t("正在查找…") : t("无匹配结果")}</div>}
      {menu.items.map((item, index) => (
        <button
          key={item.insert}
          class={`tmi ${index === menu.selected ? "on" : ""}`}
          onMouseEnter={() => props.onHover(index)}
          onClick={() => props.onPick(index)}
        >
          <span class={`tml ${menu.kind === "file" ? "wide" : ""}`}>{item.label}</span>
          {item.detail && <span class="tmd">{item.detail}</span>}
        </button>
      ))}
    </div>
  );
}
