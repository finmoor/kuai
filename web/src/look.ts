// 设置里各台主机共用的那几项（语言、外观、终端、对话、快捷键、时区、Git 的选项）和连着的这台存的对着改，同电脑版
// look_sync.rs：这边改了写过去，别处改了传来以后用上。浏览器里照旧存一份，没连着、没登录时用它。
import { effect } from "@preact/signals";
import { autoFetchMinutes, setAutoFetch } from "./gitFetch";
import { pullAutostash, setPullAutostash, setStashFirst, stashFirst } from "./gitFlags";
import { langPick, setLangChoice } from "./i18n";
import { known, type Lang } from "./languages";
import { ENTRIES, keymap, keysOf, setKeys } from "./keys";
import { type Fields, keyOf, pick, put, same, settle, type Shared, type Spot } from "./lookMerge";
import { call, can, generation, link, machine, sharedLook, stated } from "./state";
import { setTermPrefs, TERM_DEFAULTS, type TermPrefs, termPrefs } from "./termPrefs";
import { look, setLook, setTheme, type Look, type Theme, theme, UI_SIZE } from "./theme";
import { pickZone, picked } from "./zone";
import { auto_fetch_default } from "./core/fr_web";

interface Bound extends Spot {
  /** 现在的，写法同账上的；和默认一样的是 undefined */
  get(): unknown;
  /** 换成共用的；undefined 是默认 */
  set(value: unknown): void;
}

const text = (value: unknown): string => (typeof value === "string" ? value : "");
const count = (value: unknown, def: number): number => (typeof value === "number" ? value : def);
/** 和默认一样的不写 */
const unless = <T,>(value: T, def: T): T | undefined => (value === def ? undefined : value);

const term = <K extends keyof TermPrefs>(part: string, path: string[], key: K, out: (value: TermPrefs[K]) => unknown, back: (value: unknown) => TermPrefs[K]): Bound => ({
  part,
  path,
  get: () => (termPrefs.value[key] === TERM_DEFAULTS[key] ? undefined : out(termPrefs.value[key])),
  set: (value) => setTermPrefs({ [key]: value === undefined ? TERM_DEFAULTS[key] : back(value) }),
});
const termFlag = (part: string, path: string[], key: "blink" | "copyOnSelect" | "ctrlV" | "lastLine"): Bound =>
  term(part, path, key, (on) => on, (value) => value === true);
const plain = (name: string, key: "uiFont" | "chatFont", part: string): Bound => ({
  part,
  path: [name],
  get: () => look.value[key] || undefined,
  set: (value) => setLook({ [key]: text(value) } as Partial<Look>),
});

const BOUNDS: Bound[] = [
  {
    part: "general",
    path: ["language"],
    get: () => unless<string>(langPick.value, "system"),
    set: (value) => setLangChoice(known(text(value)) ? (value as Lang) : "system"),
  },
  { part: "general", path: ["auto_fetch_minutes"], get: () => unless(autoFetchMinutes(), auto_fetch_default()), set: (value) => setAutoFetch(count(value, auto_fetch_default())) },
  { part: "general", path: ["pull_autostash"], get: () => unless(pullAutostash.value, false), set: (value) => setPullAutostash(value === true) },
  { part: "general", path: ["stash_before_switch"], get: () => unless(stashFirst.value, false), set: (value) => setStashFirst(value === true) },
  {
    part: "theme",
    path: ["theme"],
    get: () => unless<Theme>(theme.value, "dark"),
    set: (value) => setTheme(value === "light" || value === "system" ? value : "dark"),
  },
  plain("ui_font", "uiFont", "theme"),
  { part: "theme", path: ["ui_font_size"], get: () => unless(look.value.uiSize, UI_SIZE), set: (value) => setLook({ uiSize: count(value, UI_SIZE) }) },
  plain("chat_font", "chatFont", "chat"),
  { part: "chat", path: ["chat_font_size"], get: () => look.value.chatSize || undefined, set: (value) => setLook({ chatSize: count(value, 0) }) },
  term("chat", ["session_show"], "sessionShow", (value) => value, (value) => (value === "terminal" ? "terminal" : "chat")),
  term("terminal", ["font_size"], "size", (value) => value, (value) => count(value, TERM_DEFAULTS.size)),
  term("terminal", ["line_height"], "lineHeight", (value) => value, (value) => Math.round(count(value, TERM_DEFAULTS.lineHeight) * 100) / 100),
  term(
    "terminal",
    ["cursor"],
    "cursor",
    (value) => (value === "bar" ? "beam" : value),
    (value) => (value === "beam" ? "bar" : value === "underline" ? "underline" : "block"),
  ),
  termFlag("terminal", ["cursor_blink"], "blink"),
  term("terminal", ["scrollback"], "scrollback", (value) => value, (value) => count(value, TERM_DEFAULTS.scrollback)),
  termFlag("terminal", ["copy_on_select"], "copyOnSelect"),
  term("terminal", ["right_click"], "rightClick", (value) => value, (value) => (value === "menu" ? "menu" : "paste")),
  termFlag("terminal", ["ctrl_v_to_program"], "ctrlV"),
  term("terminal", ["shell"], "shell", (value) => value, text),
  termFlag("notify", ["term_alerts", "last_line"], "lastLine"),
  { part: "zone", path: ["zone"], get: () => picked.value || undefined, set: (value) => pickZone(text(value)) },
  ...ENTRIES.filter((entry) => entry.scope !== "fixed").map(
    (entry): Bound => ({
      part: "keys",
      path: [entry.id],
      get: () => keymap.value[entry.id],
      set: (value) => setKeys(entry, Array.isArray(value) ? value.filter((one): one is string => typeof one === "string") : keysOf(entry, {})),
    }),
  ),
];

const SEEN = "kuai.look.seen";

/** 和各台主机（机器标识）上次对过时这边是什么样：只有和默认不一样的。 */
function seenOf(): Record<string, Fields> {
  try {
    return JSON.parse(localStorage.getItem(SEEN) ?? "{}") as Record<string, Fields>;
  } catch {
    return {};
  }
}

/** 交出去、还没看到主机那份变过来的。这期间不对：那份还是旧的，会把这边刚改的又换回去 */
interface Sent {
  host: string;
  parts: Shared;
  now: Fields;
  /** 哪次连接交的 */
  round: number;
  failed?: boolean;
}
let sent: Sent | null = null;
/** 没交成的过这么久再交（毫秒） */
const REST = 30_000;

function note(host: string, now: Fields): void {
  const text = JSON.stringify({ ...seenOf(), [host]: now });
  if (localStorage.getItem(SEEN) !== text) localStorage.setItem(SEEN, text);
}

function check(): void {
  const [host, shared, live] = [machine(), sharedLook.value, link.value.phase === "live"];
  // 先都读一遍：哪一项改了都要再来
  const mine = BOUNDS.map((one) => one.get());
  // 刚连上、还没收到它那份的：手上空的、旧的，不能照着对
  if (!stated.value || !live || !host || !can("shared")) return;
  if (sent?.host === host && sent.round === generation.value && !sent.failed) {
    const { parts, now } = sent;
    if (!Object.entries(parts).every(([part, fields]) => same(shared[part] ?? {}, fields))) return;
    note(host, now);
  }
  sent = null;
  const seen = seenOf()[host] as Fields | undefined;
  const parts: Shared = {};
  BOUNDS.forEach((one, at) => {
    const theirs = pick(shared, one);
    const agreed = settle(seen, keyOf(one), mine[at], theirs);
    if (!same(agreed, mine[at])) one.set(agreed);
    if (!same(agreed, theirs)) parts[one.part] = put(parts[one.part] ?? shared[one.part] ?? {}, one.path, agreed);
  });
  const now: Fields = {};
  for (const one of BOUNDS) {
    const value = one.get();
    if (value !== undefined) now[keyOf(one)] = value;
  }
  if (Object.keys(parts).length === 0) return note(host, now);
  const mark: Sent = (sent = { host, parts, now, round: generation.value });
  // 没交成、别处同时又改了的：歇一会儿重新对
  const again = () => {
    if (sent !== mark) return;
    sent = null;
    check();
  };
  const ops = Object.entries(parts).map(([part, fields]) => ({ op: "set_look", part, fields }));
  call("state.apply", { ops }).catch(() => (mark.failed = true));
  setTimeout(again, REST);
}

/** 登录以后开着：设置改了、主机那份变了都对一遍。 */
export function startLook(): () => void {
  return effect(() => {
    void generation.value;
    check();
  });
}
