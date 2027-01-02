// 对话会话：kuaid 推来的事件交给核心（WebAssembly）排成一行行，这里画出来；下面是输入框。
// 几种来源：开着的会话（能说话）；归档的对话、定时任务一次运行的对话、外部对话（都只看）。
import { createContext, type ComponentChildren } from "preact";
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type {
  Activity,
  AskView,
  ChatInfo,
  ChatRow,
  ChatSettings,
  ChoiceView,
  ScreenView,
  StepsView,
  SubRow,
  AwaitRow,
  ImageRef,
} from "./chat-types";
import { Aside } from "./ChatAside";
import { ChatFind } from "./ChatFind";
import { CopyButton, Diff, Markdown, Row, Todos, topSpace, type RowActions, type RowKind } from "./ChatRows";
import { AttachStrip, dropDraft, fetchImage, Gallery, prepare, toDrafts, Zoom, type Draft, type Shown } from "./attach";
import { ask_said, Chat, past_command } from "./core/fr_web";
import { Icon } from "./icons";
import { ApiError } from "./conn";
import { t, tf } from "./i18n";
import { askLinks, linkEvent } from "./chatLinks";
import { chatFill, removeNotes } from "./gitNotes";
import { ModBand, ModScreen } from "./ModView";
import { minds, sideDialog, tellSide } from "./chatSide";
import { bookPlace } from "./ManageMemory";
import { AddButton, ContextChip, ModeChip, ModelChip, Trigger, typeMark } from "./chatPick";
import { useKey } from "./keys";
import { chatAttach, chatFinds } from "./sessionMenu";
import { ahead, boxOf, chatAppend, chatReturn, draftOf, hasDraft, joined, keepDraft, returnDraft } from "./chatDrafts";
import { useLinkWeb } from "./links";
import { usedTone } from "./marks";
import { PickMark } from "./pick";
import { commandItems, commandsAt, messageItems, runCommand, slashed } from "./pluginCommands";
import { TokenMenuView, useTokenMenu } from "./tokenMenu";
import { HANDOFF_SIZE, canHandOff, handoffItems } from "./handoff";
import { resetLabel } from "./Quota";
import { swapProvider } from "./plugins";
import { dropTalk, keepTalk, keptTalk } from "./raise";
import { showTerminal } from "./termPrefs";
import { call, can, connection, core, generation, go, handshake, hostName, machine, rowOf, sessionInfo, today } from "./state";
import { turned } from "./zone";
import { attempt, confirm, fail, menu, Popup, reason, type MenuEntry } from "./ui";
import { openNumber } from "./numbers";

/** `root`：会话开在的仓库、目录，回复里的相对路径从这里、从工作目录算；`inside`：在哪种运行环境里。
 *  `sub`：看的是它派出去的哪个子会话（开着的会话的边做边更新，程序让的能发话、停下）。 */
export type ChatSource = { sub?: string } & (
  | { kind: "live"; id: string; cwd: string; root?: string; inside?: string }
  /** 休眠的、归档的（`archive:` 加编号）终端里程序自己存的对话（`term.transcript`）：盖在存下的画面上，
   * 读到了才画。`agent` 是 `transcript_agent` 给的程序 */
  | { kind: "transcript"; id: string; agent: string; cwd: string; root?: string }
  /** 没在 Kuai 里开着、也没归档的（「搜索对话」搜到的）：`talk` 是「程序/会话号」，`ref` 指它（`chat.read`） */
  | { kind: "outside"; talk: string; ref: unknown; agent: string; cwd: string }
);

/** 对话页的「切换到终端」：给会话编号。任务的运行页另记（`TaskRun.tsx`）。 */
export const ToTerminal = createContext<(id: string) => void>(showTerminal);

/** 从「搜索对话」来的：查找栏里先搜什么、停在哪一条。 */
export interface Found {
  word: string;
  item: string;
}

/** 更早的对话怎么读：哪个方法、指哪个对话（`chat.find`、取附图也带它）。 */
function pages(source: ChatSource): { method: string; of: object } {
  const sub = source.sub ? { sub: source.sub } : {};
  switch (source.kind) {
    case "live":
      return { method: "chat.history", of: { id: source.id, ...sub } };
    case "transcript":
      return { method: "term.transcript", of: { id: source.id, ...sub } };
    case "outside":
      return { method: "chat.read", of: { ref: source.ref, ...sub } };
  }
}

const keyOf = (source: ChatSource): string =>
  `${source.kind}:${source.kind === "outside" ? source.talk : source.id}${source.sub ? `#${source.sub}` : ""}`;

/** 刚从新建会话页开的：主机的那份到以前先照它画，不写「正在读取」 */
let fresh = { id: "", agent: "", text: "", shots: 0 };

/** `shots`：附了几张图（见 `keepFresh`） */
export function opened(id: string, agent: string, text: string, shots: number): void {
  fresh = { id, agent, text, shots };
}

/** 正在开的对话，还没有编号：先摆出对话页，写的第一句话已经在上面（同电脑版 `opening`）。 */
export function Opening(props: { name: string; text: string; images: ImageRef[]; place: string }) {
  const { text, images } = props;
  const said = !!text || images.length > 0;
  return (
    <div class="chatcol opening">
      <div class="hd">
        <div class="htx">
          <span class="tt">{props.name}</span>
          <span class="sub">{props.place}</span>
        </div>
      </div>
      <div class="chat">
        <div class="cw">
          {said && (
            <div style={{ paddingTop: `${topSpace("queued", undefined, false, false)}px` }}>
              <Row row={{ kind: "queued", key: "first", text, images, first: true, push: false }} actions={IDLE} />
            </div>
          )}
          <div style={{ paddingTop: `${topSpace("working", said ? "queued" : undefined, false, false)}px` }}>
            <ActivityLine session="" activity={{ kind: "busy", text: tf("正在启动 {name}…", { name: props.name }), note: "", stop: false, again: "", terminal: false }} />
          </div>
        </div>
      </div>
      <div class="cdock">
        <div class="comp">
          <div class="cbody">
            <textarea rows={2} disabled placeholder={t("输入消息 · @ 文件 · / 命令")} />
          </div>
          <div class="cfoot" />
        </div>
      </div>
    </div>
  );
}

const IDLE: RowActions = { of: {}, open: new Set(), toggle: () => {}, zoom: () => {}, sub: () => {}, note: () => {} };

/** 先画着上次看到的，过了这么久最新的还没到才标「正在同步」：网络快的不闪 */
const SYNC_AFTER = 300;

/** 核心里的一个对话，加上「变了」的通知。`raising`：会话还没连上对话，先不取。 */
function useChat(source: ChatSource, raising: boolean) {
  const key = keyOf(source);
  const frame = useRef(0);
  const first = source.kind === "live" && !source.sub && source.id === fresh.id;
  // 内容按哪台主机的哪个会话留着（会话的编号会重新用，带上目录）
  const own = source.kind === "live" ? `${hostName()}|${key}|${source.cwd}` : "";
  /** 先画着上次看到的 */
  const recalled = useRef(false);
  const chat = useMemo(() => {
    const made = new Chat(source.cwd);
    made.set_links("root" in source ? (source.root ?? "") : "", handshake()?.home ?? "", machine());
    made.set_archived(source.kind !== "live");
    made.set_side(!!source.sub);
    if (source.kind === "live") made.set_inside(source.inside ?? "");
    if (first) made.opening(fresh.agent, fresh.text, fresh.shots);
    else if (own) recalled.current = made.recall(own);
    return made;
  }, [key]);
  // 释放以后不能再碰（问路径的回来晚了）
  const freed = useRef(false);
  useEffect(() => {
    freed.current = false;
    return () => {
      window.clearTimeout(frame.current);
      freed.current = true;
      if (own) chat.keep(own);
      chat.free();
    };
  }, [chat]);
  const [version, setVersion] = useState(0);
  const [loaded, setLoaded] = useState(first);
  const [lost, setLost] = useState<string | null>(null);
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (loaded || !recalled.current) return;
    const timer = window.setTimeout(() => setLate(true), SYNC_AFTER);
    return () => window.clearTimeout(timer);
  }, [chat, loaded]);
  const bump = () => {
    // 回答一个字一个字地来：攒一小会儿重画一次（用定时器：标签页在后台时动画帧不走）
    if (frame.current) return;
    frame.current = window.setTimeout(() => {
      frame.current = 0;
      setVersion((now) => now + 1);
    }, 16);
  };
  /** 又读到一些。头一份马上画：不然先照空的画一下 */
  const read = useRef(false);
  const arrive = () => {
    if (read.current) return bump();
    read.current = true;
    if (first) fresh.id = "";
    setLoaded(true);
    setVersion((now) => now + 1);
  };
  const round = generation.value;
  useEffect(() => {
    const conn = connection();
    if (!conn || raising) return;
    setLost(null);
    if (source.kind !== "live") {
      const { method, of } = pages(source);
      let gone = false;
      conn
        .call<{ items: unknown[]; first: number }>(method, { ...of, before: 0, limit: Chat.history_page() })
        .then(
          (page) => {
            if (gone) return;
            chat.fill(source.agent, JSON.stringify(page.items), page.first);
            arrive();
          },
          (err) => !gone && setLost(reason(err)),
        );
      return () => {
        gone = true;
      };
    }
    let gone = false;
    const stream = conn.stream("chat.watch", source.sub ? { id: source.id, sub: source.sub } : { id: source.id }, (head) => {
      // 页面撤了（会话归档、结束）以后才到的一份：对话已经释放
      if (gone) return;
      try {
        chat.feed(JSON.stringify(head.result));
        arrive();
      } catch (err) {
        console.error("chat", err);
      }
    });
    stream.done.then(
      () => setLost(t("会话已结束")),
      (err) => err.code && setLost(reason(err)),
    );
    return () => {
      gone = true;
      stream.leave();
    };
  }, [chat, round, raising]);
  return { chat, version, bump, loaded, lost, syncing: late && !loaded && !lost, alive: () => !freed.current };
}

/** 休眠了的终端盖在存下的画面上的：程序自己存的对话。休眠不改变展示，选的是看对话（`chat`）才盖，恢复中
 *  接着盖；全屏的 AI 程序只剩最后一屏，也盖。 */
export function SleptTalk(props: { id: string; chat: boolean; found?: Found; onFound?: () => void }) {
  const { id } = props;
  const info = sessionInfo(id);
  const shown = info?.slept && (props.chat || !info.slept.waking);
  const agent = shown ? core()?.transcript_agent(id, props.chat) : undefined;
  if (!agent) return null;
  return (
    <div class="tcover slept">
      <ChatPane
        key={`${id}:${agent}`}
        source={{ kind: "transcript", id, agent, cwd: info?.cwd ?? "", root: core()?.session_root(id) }}
        found={props.found}
        onFound={props.onFound}
      />
    </div>
  );
}

/** 一个对话，看着它派出去的子会话时盖在上面。参数见 [`Pane`]。 */
export function ChatPane(props: Omit<Parameters<typeof Pane>[0], "onSub" | "over">) {
  const [side, setSide] = useState<{ id: string; name: string; title: string } | null>(null);
  const of = keyOf(props.source);
  useEffect(() => setSide(null), [of]);
  const box = useRef<HTMLDivElement>(null);
  const over = useRef<(() => void) | null>(null);
  useEffect(() => box.current?.focus(), [side?.id]);
  const back = () => {
    setSide(null);
    if (props.source.kind === "live") composerFocus.get(props.source.id)?.();
  };
  return (
    <>
      <Pane {...props} over={over} onSub={(id, name, title = "") => setSide({ id, name, title })} />
      {side && (
        <div
          class="csub"
          tabIndex={-1}
          ref={box}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
            event.preventDefault();
            back();
          }}
        >
          <div class="csubh">
            <button class="btn sm ghost" onClick={back}>
              <Icon name="arrowL" />
              {t("返回")}
            </button>
            <span class="nm" title={side.name}>
              {side.name}
            </span>
            {side.title && (
              <span class="ti" title={side.title}>
                {side.title}
              </span>
            )}
          </div>
          <Pane key={side.id} source={{ ...props.source, sub: side.id }} over={over} onSub={(id, name, title = "") => setSide({ id, name, title })} />
        </div>
      )}
    </>
  );
}

/** 程序列的步骤，这一轮做到哪了：一行，点开是整份清单（同电脑版 `render_steps`）。 */
function StepsRow(props: { steps: StepsView; open: boolean; onToggle: () => void }) {
  const { steps, open } = props;
  const list = useRef<HTMLDivElement>(null);
  const at = steps.todos.findIndex((todo) => todo.state === "active");
  // 换了一步、刚点开时滚到正在做的那步，上面留一步，下面是接着要做的
  useLayoutEffect(() => {
    const first = list.current?.children[Math.max(at - 1, 0)] as HTMLElement | undefined;
    if (at >= 0 && first) list.current!.scrollTop = first.offsetTop;
  }, [open, at]);
  return (
    <>
      <button aria-expanded={open} onClick={props.onToggle}>
        <Icon name="listTodo" class="lead" />
        {/* 点开的清单里标着正在做的那步，这里不再写一遍 */}
        <span class="nm only" title={steps.now}>
          {open ? t("步骤") : steps.now}
        </span>
        {steps.note && <small>{steps.note}</small>}
        <small>{steps.count}</small>
        <Icon name={open ? "down" : "right"} />
      </button>
      {open && (
        <div class="steps" ref={list}>
          <Todos todos={steps.todos} />
        </div>
      )}
    </>
  );
}

/** 输入框上面的卡片：这一轮做到哪一步了，几个还在跑的子会话（点了看它的对话），在等的回复（同电脑版
 *  `render_subs`）。 */
function Subs(props: { steps: StepsView | null; rows: SubRow[]; awaits: AwaitRow[]; onSub: OnSub }) {
  const { steps, rows, awaits } = props;
  const [all, setAll] = useState(false);
  const [listed, setListed] = useState(false);
  if (!steps && rows.length === 0 && awaits.length === 0) return null;
  const shown = all || rows.length <= SUBS_FIRST + 1 ? rows : rows.slice(0, SUBS_FIRST);
  return (
    <div class="stasks">
      {steps && <StepsRow steps={steps} open={listed} onToggle={() => setListed(!listed)} />}
      {shown.map((row) => (
        <button key={row.id} onClick={() => props.onSub(row.id, row.name, row.title)}>
          <i class="spin sm" />
          <span class={row.title ? "nm" : "nm only"} title={row.name}>
            {row.name}
          </span>
          {row.title && (
            <span class="ti" title={row.title}>
              {row.title}
            </span>
          )}
          <small>{row.note}</small>
          <Icon name="right" />
        </button>
      ))}
      {shown.length < rows.length && (
        <button class="rest" onClick={() => setAll(true)}>
          {tf("其余 {n} 个子任务", { n: rows.length - shown.length })}
        </button>
      )}
      {/* 发给别的会话、在等回复的 */}
      {awaits.map((row) => (
        <button key={row.id} onClick={() => void openNumber(row.number)}>
          {row.queued ? <Icon name="clock" /> : <i class="spin sm" />}
          <span class="nm">{row.number}</span>
          <span class="ti" title={row.name}>
            {row.name}
          </span>
          <small>{row.note}</small>
          <Icon name="right" />
        </button>
      ))}
    </div>
  );
}

/** 先列几个，多的点开再列（同电脑版 `FIRST`） */
const SUBS_FIRST = 3;

type OnSub = (id: string, name: string, title?: string) => void;

/** 一个对话。`onSub`：看它派出去的子会话；`over`：盖在上面的子会话怎么打开查找栏。`found`：从「搜索对话」来的，查找栏开着；`onFound`：查找栏关了；`raising`：刚恢复，还没连上。 */
function Pane(props: { source: ChatSource; onSub: OnSub; over: { current: (() => void) | null }; found?: Found; onFound?: () => void; raising?: boolean }) {
  const { source, raising = false } = props;
  const { chat, version, bump, loaded, lost, syncing, alive } = useChat(source, raising);
  const watched = source.kind === "live";
  /** 主对话；子会话不占会话的查找、右侧栏这些 */
  const live = watched && !source.sub;
  const id = source.kind !== "outside" && !source.sub ? source.id : null;
  /** 它的输入框按哪个编号登记 */
  const box = source.kind === "live" ? boxOf(source.id, source.sub) : null;
  const paged = pages(source);
  const info = useMemo(() => JSON.parse(chat.info()) as ChatInfo, [chat, version]);
  // 行里写着几点（「昨天 21:09 完成」）：过了零点、换了时区也重排
  const day = today.value;
  const zone = turned.value;
  const read = useMemo(() => chat.rows(), [chat, version, day, zone]);
  // 刚恢复的，头一份到之前、程序还在启动时先画休眠（归档）时那份
  const held = live && (!loaded || (read === "[]" && info.status === "starting")) ? keptTalk(id) : null;
  const drawn = held?.rows ?? read;
  const rows = useMemo(() => JSON.parse(drawn) as ChatRow[], [drawn]);
  useEffect(() => {
    if (source.kind === "transcript" && id && loaded) keepTalk({ id, rows: read, of: paged.of });
    if (live && loaded && !held) dropTalk(id!);
  }, [read, loaded, !held]);
  // 回复里没问过的路径：问主机在不在，在的变成链接
  const round = generation.value;
  useEffect(() => {
    if (connection()) askLinks(chat, alive, bump);
  }, [chat, version, round]);
  // 插件的命令对得着的会话：只看的记录（归档、任务的运行）没有
  const at = source.kind === "live" || (source.kind === "transcript" && !/^(archive|run):/.test(source.id)) ? source.id : undefined;
  const web = useLinkWeb(at ?? "", at ? "" : ((source as { root?: string }).root ?? ""));
  useEffect(() => {
    chat.set_web(web);
    bump();
  }, [chat, web]);
  // 右侧栏要的：开着的面板，明细变了没有
  const panes = JSON.stringify(info.panes);
  useEffect(() => {
    if (live && loaded) tellSide(id!, { panes: info.panes, turn: `${info.parts} ${info.context_used}` });
  }, [live, loaded, id, panes, info.parts, info.context_used]);
  useEffect(() => (live ? () => tellSide(id!, null) : undefined), [live, id]);
  const onLink = (event: MouseEvent) => linkEvent(chat, event, at, alive, bump);
  // 一条话、一条回复上右键：有插件的命令才出我们的菜单，选着字、没有命令时照浏览器的
  const plugged = !!at && !source.sub && commandsAt("message").length > 0;
  const messageMenu = (item: string): MenuEntry[] => {
    const said = plugged ? chat.said(item) : undefined;
    return said === undefined ? [] : messageItems(at!, item, said);
  };
  const onMenu = (event: MouseEvent) => {
    if (onLink(event)) return;
    const item = (event.target as Element).closest?.("[data-item]")?.getAttribute("data-item");
    if (item && !String(getSelection() ?? "") && !(event.target as Element).closest("button,img")) menu(event, messageMenu(item));
  };
  const [open, setOpen] = useState<Set<string>>(new Set());
  const flip = (key: string) =>
    setOpen((now) => {
      const next = new Set(now);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  const [zoom, setZoom] = useState<string | null>(null);
  const [pushing, setPushing] = useState(false);
  const [gallery, setGallery] = useState<Shown | null>(null);
  const [draft, setDraft] = useState<{ text: string; images: Draft[] } | null>(null);
  // Git 页「批注」填进来的：放进输入框，发出去以后清掉那几条批注（同电脑版）
  const noted = useRef<{ repo: string; ids: number[] } | null>(null);
  /** 发出去、还没确认收下的那几条批注 */
  const sentNotes = useRef<{ repo: string; ids: number[] } | null>(null);
  const filling = chatFill.value;
  useEffect(() => {
    if (!filling || filling.id !== id) return;
    setDraft({ text: filling.text, images: [] });
    noted.current = { repo: filling.repo, ids: filling.ids };
    chatFill.value = null;
  }, [filling, id]);

  // 干活时、有子会话在跑、在等别的会话回复时每秒重取一次（「正在处理 · 12 秒」）
  const ticks = info.activity != null || info.subs.length > 0 || info.awaits.length > 0;
  useEffect(() => {
    if (!ticks) return;
    const timer = window.setInterval(bump, 1000);
    return () => window.clearInterval(timer);
  }, [ticks]);

  // 停在最下面的跟着往下走；往上翻着的不动
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const before = useRef<number | null>(null);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (before.current != null) {
      // 前面接上了更早的对话：眼前这一条留在原处
      el.scrollTop += el.scrollHeight - before.current;
      before.current = null;
    } else if (stick.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [version, open, loaded]);

  const readOlder = async (limit: number): Promise<boolean> => {
    if (!alive()) return false;
    const first = chat.first();
    chat.set_older(true);
    bump();
    let done = true;
    let history: { items: unknown[]; first: number } | null = null;
    try {
      history = await call<{ items: unknown[]; first: number }>(paged.method, { ...paged.of, before: first, limit });
    } catch (err) {
      done = false;
      fail(tf("无法读取更早的对话：{err}", { err: reason(err) }));
    }
    if (!alive()) return false;
    // 这期间整份重推过（重连）：对不上就不接
    if (history && chat.first() === first) {
      before.current = scroller.current?.scrollHeight ?? null;
      chat.prepend(JSON.stringify(history.items), history.first);
    }
    chat.set_older(false);
    bump();
    return done;
  };
  /** 读更早的 `limit` 条，正读着的等它读完；没读成是 false。 */
  const reading = useRef<Promise<boolean> | null>(null);
  const older = (limit = Chat.history_page()): Promise<boolean> =>
    (reading.current ??= readOlder(limit).finally(() => (reading.current = null)));

  // 查找栏：从「搜索对话」来的一开始就开着；Ctrl+F、菜单里打开。`turn`：又按了一次
  const [finding, setFinding] = useState<(Found & { turn: number }) | null>(props.found ? { ...props.found, turn: 0 } : null);
  useEffect(() => {
    if (props.found) setFinding({ ...props.found, turn: 0 });
  }, [props.found?.word, props.found?.item]);
  const shown = loaded && (source.kind !== "transcript" || (lost == null && rows.length > 0));
  const showFind = () => {
    if (!shown) return false;
    setFinding((now) => ({ word: now?.word ?? "", item: now?.item ?? "", turn: (now?.turn ?? 0) + 1 }));
  };
  useKey("git.find", showFind);
  useEffect(() => {
    if (!source.sub || !shown) return;
    props.over.current = showFind;
    return () => void (props.over.current = null);
  }, [shown]);
  useEffect(() => {
    if (!id || !shown) return;
    // 标题栏、菜单里打开的：看着子任务时找它里面的（同电脑版）
    chatFinds.value = { ...chatFinds.value, [id]: () => (props.over.current ?? showFind)() };
    return () => {
      const { [id]: _, ...rest } = chatFinds.value;
      chatFinds.value = rest;
    };
  }, [id, shown]);
  const closeFind = () => {
    setFinding(null);
    props.onFound?.();
    // 没有输入框的子任务：焦点留在它那一页上，Esc 才返回得了
    const input = box && composerFocus.get(box);
    if (input) input();
    else scroller.current?.closest<HTMLElement>(".csub")?.focus();
  };

  const actions: RowActions = {
    of: held?.of ?? paged.of,
    open,
    toggle: (key) => {
      flip(key);
    },
    zoom: (images, at) => {
      const of = held?.of ?? paged.of;
      setGallery({ load: (id) => fetchImage(of, id), images, at });
    },
    push: () => {
      setPushing(true);
      void call("chat.push", { id })
        .catch((err) => fail(tf("发送失败：{err}", { err: reason(err) })))
        .finally(() => setPushing(false));
    },
    pushing,
    goOn: (on) => void call("chat.go_on", { id, on }).catch((err) => fail(tf("设置失败：{err}", { err: reason(err) }))),
    sub: props.onSub,
    note: (name, project) => {
      const at = source.kind === "live" ? source.id : "";
      const book = minds.value[at];
      const title = rowOf(at)?.title ?? "";
      sideDialog.value = { kind: "mind", id: at, name: book ? bookPlace(book).name : "", title, dir: source.cwd, project, note: name };
    },
    more: plugged ? (item) => commandItems({ kind: "message", session: at!, item }).slice(1) : undefined,
  };

  const ask = live || (watched && !lost) ? (info.asks[0] ?? null) : null;
  /** 有输入框：能发话，有要回答的事，或者里面留着没发的（同电脑版 `writes`）；正在发的等发完 */
  const [sending, setSending] = useState(false);
  const writes = watched && !raising && (live || info.say || ask !== null || (loaded && (sending || hasDraft(box!))));
  /** 列里的上一行：各行上面空多少照它算 */
  let above: RowKind | undefined = info.older ? "older" : undefined;
  let aboveSaid = false;
  const line = (key: string, kind: RowKind, said: boolean, body: ComponentChildren) => {
    const top = topSpace(kind, above, said, aboveSaid);
    [above, aboveSaid] = [kind, said];
    return (
      <div key={key} style={{ paddingTop: `${top}px` }}>
        {body}
      </div>
    );
  };
  const empty = loaded && rows.length === 0 && !info.activity && !ask;
  // 盖在画面上的：读到了才画，读不出照旧露出画面
  if (source.kind === "transcript" && !shown) return null;
  return (
    <>
      {live && !lost && info.unseen && (info.swap || ask?.kind.kind !== "approve" || !ask.kind.screen) && <Unseen info={info} session={id!} />}
      {finding && shown && (
        <ChatFind
          key={`${finding.word}|${finding.item}`}
          chat={chat}
          version={version}
          alive={alive}
          rows={rows}
          box={scroller}
          of={paged.of}
          word={finding.word}
          item={finding.item}
          turn={finding.turn}
          open={open}
          unfold={flip}
          older={older}
          onJump={() => (stick.current = false)}
          onClose={closeFind}
        />
      )}
      <div
        class="chat"
        ref={scroller}
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => {
          // 文件拖到整个对话页都算附上（同电脑版）
          event.preventDefault();
          if (box && event.dataTransfer?.files.length) chatAttach.get(box)?.(Array.from(event.dataTransfer.files));
        }}
        onMouseUp={(event) => {
          // 点对话里的空白处：焦点交给输入框（选着字、点在链接按钮上的不算）
          const target = event.target as HTMLElement;
          if (event.button !== 0 || target.closest("a,button,input,textarea,select,[tabindex]:not(.csub)") || String(getSelection() ?? "")) return;
          if (box) composerFocus.get(box)?.();
        }}
        onClick={onLink}
        onAuxClick={(event) => event.button === 1 && onLink(event)}
        onContextMenu={onMenu}
        onScroll={(event) => {
          const el = event.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        }}
      >
        <div class="cw">
          {info.older && (
            <button class="btn sm ghost older" disabled={info.loading_older} onClick={() => void older()}>
              {info.loading_older ? <i class="spin" /> : <Icon name="chevUp" />}
              {t("显示更早的对话")}
            </button>
          )}
          {rows.map((row) => line(held ? `~${row.key}` : row.key, row.kind, row.kind === "step" && row.step.kind !== "line", <Row row={row} actions={actions} />))}
          {watched && loaded && info.activity && line("~working", "working", false, <ActivityLine session={source.kind === "live" ? source.id : ""} sub={source.sub} activity={info.activity} />)}
          {/* 读着、没有消息、断了：列里一行提示（同电脑版 render_banner） */}
          {!loaded && !lost && !held && rows.length === 0 && line("~banner", "banner", false, <Banner text={t("正在读取会话…")} />)}
          {empty && line("~banner", "banner", false, <Banner icon="messageSquare" text={t("暂无消息")} />)}
          {lost && !(source.sub && rows.length > 0) && line("~banner", "banner", false, <Banner icon="alert" text={lost === t("会话已结束") ? t("会话已结束或主机连接已断开。") : lost} />)}
        </div>
      </div>
      {syncing && !raising && (
        <div class="csync">
          <i class="spin" />
          {t("正在同步…")}
        </div>
      )}
      {raising && (
        <div class="slb">
          <div class="sbn">
            <i class="spin" />
            <span class="sbt">{t("正在恢复…")}</span>
          </div>
        </div>
      )}
      {watched && !writes && info.mute && <div class="cmute">{info.mute}</div>}
      {writes && source.kind === "live" && (
        <Composer
          key={box!}
          session={source.id}
          sub={source.sub}
          cwd={source.cwd}
          chat={chat}
          info={info}
          ask={ask}
          told={rows.length > 0}
          draft={draft}
          onSub={props.onSub}
          onZoom={setZoom}
          onDraftTaken={() => setDraft(null)}
          noted={noted.current?.ids.length ?? 0}
          onSent={(text) => {
            sentNotes.current = noted.current;
            noted.current = null;
            chat.set_pending(text || undefined);
            setSending(true);
            stick.current = true;
            bump();
          }}
          onDelivered={() => {
            if (alive()) chat.pending_sent();
            setSending(false);
            if (sentNotes.current) removeNotes(sentNotes.current.repo, sentNotes.current.ids);
            sentNotes.current = null;
          }}
          onFailed={() => {
            if (alive()) chat.set_pending(undefined);
            setSending(false);
            bump();
            noted.current = noted.current ?? sentNotes.current;
            sentNotes.current = null;
          }}
        />
      )}
      {zoom && <Zoom url={zoom} onClose={() => setZoom(null)} />}
      {gallery && <Gallery {...gallery} onClose={() => setGallery(null)} />}
    </>
  );
}

/** 额度用到这么多（%）时在输入框上方提示（同电脑版 `USAGE_WARN`） */
const USAGE_WARN = 75;

/** 列里的一行提示。 */
function Banner(props: { icon?: string; text: string }) {
  return (
    <div class="cbn">
      {props.icon ? <Icon name={props.icon} /> : <i class="spin" />}
      <span>{props.text}</span>
    </div>
  );
}

/** 一条用了多少：到 75% 变警告色，用完变红。 */
function UsedBar(props: { used: number }) {
  const tone = usedTone(props.used);
  return (
    <span class={`ubbar ${tone === "wait" ? "warn" : tone}`}>
      <i style={{ width: `${Math.min(props.used, 100)}%` }} />
    </span>
  );
}

/** 额度用了 75% 以上：输入框上方一条（同电脑版 `usage_banner`），「详情」看各个时段，用完了的带「转交」。 */
function UsageBanner(props: { info: ChatInfo; session: string }) {
  const limits = props.info.limits ?? [];
  const hot = limits.filter((one) => one.used >= USAGE_WARN).sort((a, b) => b.used - a.used)[0];
  if (!hot) return null;
  let text = tf("{window}额度已用 {n}%", { window: hot.label, n: hot.used });
  if (hot.resets) text += ` · ${resetLabel(hot.resets)}`;
  return (
    <div class="ubn">
      <UsedBar used={hot.used} />
      <span class="ubt" title={text}>
        {text}
      </span>
      {hot.used >= 100 && canHandOff() && (
        <button class="btn xs ghost" onClick={(event) => menu(event.currentTarget, handoffItems(props.session), HANDOFF_SIZE)}>
          <Icon name="arrowLR" />
          {t("转交")}
          <Icon name="down" />
        </button>
      )}
      <Popup
        up
        align="right"
        class="ubpop"
        button={(open, toggle) => (
          <Trigger open={open} onClick={toggle}>
            {t("详情")}
          </Trigger>
        )}
      >
        {() => (
          <div class="ubl">
            <div class="ubh2">{t("额度")}</div>
            {limits.map((one) => (
              <div key={one.name} class="ubr">
                <div class="ubn2">
                  <span>{one.label}</span>
                  <span>{one.used}%</span>
                </div>
                <UsedBar used={one.used} />
                {one.resets && <small>{resetLabel(one.resets)}</small>}
              </div>
            ))}
          </div>
        )}
      </Popup>
    </div>
  );
}

/** 进行中那一行的图标（同电脑版 `render_working`）：等确认、等回答、等确认计划、要人处理。 */
const ACTIVITY_ICON: Record<string, string> = {
  waiting: "shieldAlert",
  answer: "messageSquare",
  plan: "list",
  alert: "triangleAlert",
  fail: "alert",
};

/** 最下面进行中的那一行（同电脑版 `render_working`）。在启动、没起来的下面还有小字和按钮。 */
function ActivityLine(props: { session: string; sub?: string; activity: Activity }) {
  const { session: id, sub, activity } = props;
  const toTerminal = useContext(ToTerminal);
  const mark =
    activity.kind === "busy" || activity.kind === "proxy" ? <i class="spin" /> : <Icon name={ACTIVITY_ICON[activity.kind] ?? "info"} />;
  const tone = activity.kind === "fail" ? "err" : activity.kind === "busy" || activity.kind === "proxy" ? "" : "wait";
  if (activity.again || activity.terminal) {
    return (
      <div class={`actv start ${tone}`}>
        {mark}
        <div class="nb">
          <div>{activity.text}</div>
          {activity.note && <div class="nd">{activity.note}</div>}
          <div class="nbtn">
            {activity.again && (
              <button class="btn sm" onClick={() => void attempt(() => call("chat.restart", { id }))}>
                {activity.again}
              </button>
            )}
            {activity.terminal && (
              <button class="btn sm" onClick={() => toTerminal(id)}>
                {t("切换到终端")}
              </button>
            )}
          </div>
        </div>
      </div>
    );
  }
  return (
    <div class={`actv ${tone}`}>
      {mark}
      <span class="acts" title={activity.text}>
        {activity.text}
      </span>
      {activity.kind === "proxy" && (
        <>
          <button class="lnk" onClick={() => go("/manage/daemon")}>
            {t("代理设置…")}
          </button>
          <button class="lnk" onClick={() => void call("session.cancel_launch", { id }).catch((err) => fail(tf("取消失败：{err}", { err: reason(err) })))}>
            {t("取消")}
          </button>
        </>
      )}
      {activity.stop && (
        <button class="lnk" onClick={() => void attempt(() => call("chat.cancel", { id, sub }))}>
          {t("停止")}
        </button>
      )}
    </div>
  );
}

// ---------- 要回答的事 ----------

/** 确认、计划、提问的卡片，在输入框上面（同电脑版 `render_ask`、`ask_buttons`）：标题前面一个琥珀色的点，按钮在
 *  卡片里，「此会话中不再询问」这样的靠左。 */
function AskCard(props: {
  ask: AskView;
  /** 输入框里写着的：拒绝、跳过时一起发 */
  text: string;
  picks: (string | null)[][];
  /** 各题自己写的 */
  own: string[];
  answering: boolean;
  onOwn: (question: number, text: string) => void;
  onPick: (question: number, option: string | null, multi: boolean) => void;
  onAnswer: (choice: ChoiceView | null, message: string, answers: string[][], used: string) => void;
  onSubmit: () => void;
  /** 程序没停下来等的：先收起来 */
  onLater?: () => void;
  /** 照着画面按键、输入文字 */
  onKeys: (keys: string[], text: string) => void;
  onTerminal: () => void;
}) {
  const { ask, answering } = props;
  const kind = ask.kind;
  const typed = props.text.trim();
  const choose = (one: ChoiceView) => props.onAnswer(one, "", [], "");
  const plain = (key: string, label: string, run: () => void) => (
    <button key={key} class="btn sm" disabled={answering} onClick={run}>
      {label}
    </button>
  );
  const main = (label: string, run: () => void) => (
    <button class="btn sm pri" disabled={answering} onClick={run}>
      {answering && <i class="spin" />}
      {label}
    </button>
  );
  /** 标题；程序在等的前面一个琥珀色的点 */
  const head = (text: string, waits = true, small = "", copy?: string) => (
    <div class="akh">
      {waits && <i />}
      <b>{text}</b>
      {small && <small>{small}</small>}
      {copy !== undefined && <CopyButton text={copy} />}
    </div>
  );
  let body: ComponentChildren;
  let left: ComponentChildren = null;
  let right: ComponentChildren = null;
  // 批准、计划：不止一种「不再询问」时其余的收进「⋯」
  const approve = (one: { allow: ChoiceView | null; deny: ChoiceView | null; others: ChoiceView[] }, refuse: string) => {
    const [first, ...more] = one.others;
    left = first && (
      <>
        <button class="btn sm ghost akalso" title={first.label} disabled={answering} onClick={() => choose(first)}>
          <span>{first.label}</span>
        </button>
        {more.length > 0 && (
          <button
            class="ib"
            title={t("更多")}
            disabled={answering}
            onClick={(event) => menu(event.currentTarget, more.map((choice) => ({ text: choice.label, run: () => choose(choice) })), { min: 260 })}
          >
            <Icon name="more" />
          </button>
        )}
      </>
    );
    right = (
      <>
        {one.deny && plain("deny", refuse, () => props.onAnswer(one.deny, typed, [], typed))}
        {one.allow && main(one.allow.label, () => choose(one.allow!))}
      </>
    );
  };
  switch (kind.kind) {
    case "approve":
      body = (
        <>
          {head(kind.title, !kind.custom || !ask.own, "", kind.screen?.text)}
          {(kind.what || kind.files.length > 0) && (
            <div class="akw sheet">
              {kind.what && <pre class="cmd">{kind.what}</pre>}
              {kind.files.length > 0 && <Diff lines={kind.files.flatMap((file) => file.lines)} more={kind.files.reduce((sum, file) => sum + file.more, 0)} />}
            </div>
          )}
          {kind.screen && <TermShot key="shot" screen={kind.screen} onKeys={props.onKeys} />}
          {kind.detail && <div class="akx">{kind.detail}</div>}
          {kind.options.length > 0 && kind.row && (
            <div>
              <div class="seg wide">
                {kind.options.map((one) => (
                  <button key={one.id} class={one.current ? "on" : ""} aria-pressed={one.current} disabled={answering} onClick={() => choose(one)}>
                    <span>{one.label}</span>
                  </button>
                ))}
              </div>
              <div class="pends">
                <span>{t("更快")}</span>
                <span>{t("更聪明")}</span>
              </div>
            </div>
          )}
          {kind.options.length > 0 && !kind.row && (
            <div class="akqs">
              {kind.options.map((one) => (
                <AskOption key={one.id} on={one.current} label={one.label} detail={one.detail} disabled={answering} onClick={() => choose(one)} />
              ))}
            </div>
          )}
        </>
      );
      if (!kind.custom) approve(kind, t("拒绝"));
      else if (kind.screen) {
        const { keys } = kind.screen;
        left = (
          <div class={`akkeys ${keys.length === 6 ? "six" : ""}`}>
            {keys.map((one) => (
              <button key={one.key} class="btn sm" onMouseDown={(event) => event.preventDefault()} onClick={() => props.onKeys([one.key], "")}>
                {one.label}
              </button>
            ))}
          </div>
        );
        right = (
          <>
            {kind.deny && plain("close", kind.deny.label, () => choose(kind.deny!))}
            <button class="btn sm ghost" onClick={props.onTerminal}>
              {t("切换到终端")}
            </button>
          </>
        );
      } else {
        // 第一个是主按钮（靠右）；选项列在卡片里的，这里只有取消；只能在终端里操作的是关闭和「切换到终端」
        right = (
          <>
            {[...kind.others, ...(kind.deny ? [kind.deny] : [])].map((one) => plain(one.id, one.label, () => choose(one)))}
            {kind.allow && main(kind.allow.label, () => choose(kind.allow!))}
            {kind.terminal && (
              <button class="btn sm pri" onClick={props.onTerminal}>
                {t("切换到终端")}
              </button>
            )}
          </>
        );
      }
      break;
    case "plan":
      body = (
        <>
          {head(t("执行此计划？"))}
          <div class="akplan">
            <Markdown text={kind.md} />
          </div>
        </>
      );
      approve(kind, t("继续规划"));
      break;
    case "question":
      body = (
        <div class="akqs">
          {kind.questions.length === 0 && head(kind.title)}
          {kind.questions.map((question, q) => {
            const picked = props.picks[q] ?? [];
            const small = [question.header, question.multi ? t("可多选") : ""].filter(Boolean).join(" · ");
            return (
              <div key={q} class="akq">
                {head(question.text, q === 0, small)}
                {question.options.map((one, o) => (
                  <AskOption
                    key={o}
                    multi={question.multi}
                    on={picked.includes(one.label)}
                    label={one.label}
                    detail={one.detail}
                    onClick={() => props.onPick(q, one.label, question.multi)}
                  />
                ))}
                {question.other && question.options.length > 0 && (
                  <AskOption
                    multi={question.multi}
                    on={picked.includes(null)}
                    label={t("其他")}
                    detail=""
                    onClick={() => props.onPick(q, null, question.multi)}
                  />
                )}
                {(question.options.length === 0 || picked.includes(null)) && (
                  <AskOwn inset={question.options.length > 0} text={props.own[q] ?? ""} onText={(text) => props.onOwn(q, text)} onEnter={props.onSubmit} />
                )}
              </div>
            );
          })}
        </div>
      );
      left = props.onLater && (
        <button class="btn sm ghost" title={t("收起，不影响正在进行的工作")} onClick={props.onLater}>
          {t("稍后")}
        </button>
      );
      right = (
        <>
          {plain("skip", t("跳过"), () => (props.onLater ? props.onAnswer(null, "", [], "") : props.onAnswer(null, typed, [], typed)))}
          {main(t("提交|回答"), props.onSubmit)}
        </>
      );
      break;
  }
  return (
    <div class="akc">
      {body}
      <div class="akf">
        {left}
        <span class="sp" />
        {right}
      </div>
    </div>
  );
}

/** 按键 → 键名（核心 `keys::parse`）；写字的不在这里。 */
const KEYS: Record<string, string> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
  Enter: "enter",
  Escape: "esc",
  Backspace: "backspace",
  Delete: "delete",
  Home: "home",
  End: "end",
  PageUp: "pageup",
  PageDown: "pagedown",
};

/** 终端里那一块画面：点了能直接打字、粘贴，键照样写进终端。 */
function TermShot(props: { screen: ScreenView; onKeys: (keys: string[], text: string) => void }) {
  const input = useRef<HTMLTextAreaElement>(null);
  // 一个字是按键，几个字是粘贴
  const write = (text: string) => {
    if (text === " ") props.onKeys(["space"], "");
    else if ([...text].length === 1) props.onKeys([text], "");
    else if (text) props.onKeys([], text);
  };
  return (
    <div class="akshot" onClick={() => window.getSelection()?.isCollapsed !== false && input.current?.focus({ preventScroll: true })}>
      <ModScreen tree={props.screen.tree} />
      <textarea
        ref={input}
        aria-label={t("终端画面")}
        autocapitalize="off"
        autocomplete="off"
        spellcheck={false}
        onKeyDown={(event) => {
          if (event.isComposing || event.ctrlKey || event.altKey || event.metaKey) return;
          const tab = event.key === "Tab" && props.screen.keys.some((one) => one.key === "tab");
          const key = tab ? (event.shiftKey ? "shift+tab" : "tab") : KEYS[event.key];
          if (!key) return;
          event.preventDefault();
          event.stopPropagation();
          props.onKeys([key], "");
        }}
        onInput={(event) => {
          if (event.isComposing) return;
          const box = event.currentTarget;
          const text = box.value;
          box.value = "";
          write(text);
        }}
        onCompositionEnd={(event) => {
          const box = event.currentTarget;
          const text = box.value;
          box.value = "";
          write(text);
        }}
      />
    </div>
  );
}

/** 自己写的答案：勾了「其他」的写在它下面（`inset`），没有选项的直接写。回车交上去，Shift+回车换行。 */
function AskOwn(props: { inset: boolean; text: string; onText: (text: string) => void; onEnter: () => void }) {
  const box = useRef<HTMLTextAreaElement>(null);
  // 勾了「其他」才有的：光标放过来
  useEffect(() => {
    if (props.inset) box.current?.focus();
  }, []);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight + 2, 140)}px`;
  }, [props.text]);
  return (
    <div class={`akown ${props.inset ? "in" : ""}`}>
      <textarea
        ref={box}
        class="field"
        rows={1}
        aria-label={t("输入答案")}
        placeholder={t("输入答案")}
        value={props.text}
        onInput={(event) => props.onText(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
          event.preventDefault();
          props.onEnter();
        }}
      />
    </div>
  );
}

/** 卡片里的一个选项：圆圈（选一个）或方框（选几个），名字，下面是说明。 */
function AskOption(props: { on: boolean; multi?: boolean; label: string; detail: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button class="akopt" role={props.multi ? "checkbox" : "radio"} aria-checked={props.on} disabled={props.disabled} onClick={props.onClick}>
      <PickMark on={props.on} multi={props.multi} />
      <span>
        {props.label}
        {props.detail && <small>{props.detail}</small>}
      </span>
    </button>
  );
}

// ---------- 输入框 ----------

/** 各输入框里收起来的提问（题目的编号）、见过哪几题：切走再回来还收着。 */
const tucks = new Map<string, { away: Set<string>; seen: Set<string> }>();

/** 各输入框（[`boxOf`]）的「拿焦点」（点对话空白处、在对话里开始打字时用）。 */
const composerFocus = new Map<string, () => void>();

/** 开着的输入框各自怎么让提示让开：照最上面的（最后一个）算。 */
const docks: (() => void)[] = [];

/** `sub`：给它派出去的这个子任务发话；没有模型、模式、命令、上下文用量，那些是主对话的。 */
function Composer(props: {
  session: string;
  sub?: string;
  cwd: string;
  chat: Chat;
  info: ChatInfo;
  ask: AskView | null;
  /** 聊过了 */
  told: boolean;
  draft: { text: string; images: Draft[] } | null;
  onSub: OnSub;
  onZoom: (url: string) => void;
  onDraftTaken: () => void;
  onSent: (text: string) => void;
  /** 主机收下了（批注这时才删） */
  onDelivered: () => void;
  /** 没发出去（批注的关联放回） */
  onFailed: () => void;
  /** 填进来的批注有几条（「来自 N 条批注」） */
  noted: number;
}) {
  const toTerminal = useContext(ToTerminal);
  const { session, sub, info } = props;
  const box = boxOf(session, sub);
  const commands = sub ? [] : info.commands;
  // 草稿按会话、子任务留着（同电脑版）：切走再回来还在
  const [text, setTextNow] = useState(() => draftOf(box)?.text ?? "");
  const [images, setImagesNow] = useState<Draft[]>(() => draftOf(box)?.images ?? []);
  const setText = (next: string | ((now: string) => string)) =>
    setTextNow((now) => {
      const value = typeof next === "function" ? next(now) : next;
      keepDraft(box, { text: value });
      return value;
    });
  const setImages = (next: Draft[] | ((now: Draft[]) => Draft[])) =>
    setImagesNow((now) => {
      const value = typeof next === "function" ? next(now) : next;
      keepDraft(box, { images: value });
      return value;
    });
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);

  // 程序没停下来等的提问能先收起来（同电脑版 `tucked`），记着是哪几题；正写着话时来的先收着
  const [, setTucks] = useState(0);
  const later = props.ask?.later ?? [];
  const memo = tucks.get(box) ?? { away: new Set<string>(), seen: new Set<string>() };
  if (later.some((id) => !memo.away.has(id) && !memo.seen.has(id)) && (text.trim() !== "" || images.length > 0)) later.forEach((id) => memo.away.add(id));
  memo.seen = new Set(later);
  tucks.set(box, memo);
  const tucked = later.length > 0 && later.every((id) => memo.away.has(id));
  const ask = tucked ? null : props.ask;
  /** 程序停下来等着回答 */
  const waits = ask !== null && ask.later.length === 0;
  const tuck = (away: boolean) => {
    memo.away = new Set(away ? later : []);
    setNotice("");
    setTucks((n) => n + 1);
    area.current?.focus();
  };

  // 没发成的、撤回的那句放回来
  const putBack = (back: string, files: Draft[]) => {
    setText((now) => ahead(now, back));
    setImages((now) => [...files, ...now]);
  };
  useEffect(() => {
    chatReturn.set(box, putBack);
    return () => void chatReturn.delete(box);
  }, [box]);
  useEffect(() => {
    if (!props.draft) return;
    putBack(props.draft.text, props.draft.images);
    props.onDraftTaken();
    area.current?.focus();
  }, [props.draft]);

  // 跟着内容长高：两行起，最多十行（同电脑版）
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    const line = parseFloat(getComputedStyle(el).lineHeight) || 22.5;
    el.style.height = "auto";
    const high = Math.min(Math.max(el.scrollHeight, line * 2), line * 10);
    el.style.height = `${high}px`;
    el.style.overflowY = el.scrollHeight > line * 10 ? "auto" : "hidden";
  }, [text]);

  // 子任务的后来才出来、会自己收走：焦点在它那一页上才接过来，收走时还回去
  useEffect(() => {
    const own = dock.current;
    const page = sub ? own?.closest<HTMLElement>(".csub") : null;
    const idle = (where?: HTMLElement | null) => document.activeElement === document.body || !!where?.contains(document.activeElement);
    if (!page || document.activeElement === page || idle()) area.current?.focus();
    return () => {
      if (page && idle(own)) page.focus();
    };
  }, [box]);
  // 插件往里接的一段字：接在最后，光标也到最后
  useEffect(() => {
    chatAppend.set(box, (more) => {
      setText((now) => joined(now, more));
      requestAnimationFrame(() => {
        const el = area.current;
        if (!el) return;
        el.focus();
        el.setSelectionRange(el.value.length, el.value.length);
        el.scrollTop = el.scrollHeight;
        setCaret(el.value.length);
      });
    });
    return () => void chatAppend.delete(box);
  }, [box]);
  useEffect(() => {
    composerFocus.set(box, () => area.current?.focus());
    // 焦点不在输入框、也不在别的能输入的地方时开始打字：第一个字就进输入框（同电脑版）
    const key = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.key.length !== 1 || event.isComposing) return;
      const now = document.activeElement as HTMLElement | null;
      const page = dock.current?.parentElement;
      if (now && now !== document.body && now !== page && (now.closest("input,textarea,select,[contenteditable],.term,.dim,.pop") || !now.closest(".chat"))) return;
      // 停在按钮上按空格是按它
      if (event.key === " " && now?.closest("button,a,[role=button],[role=checkbox]")) return;
      // 子任务的对话盖着时，字不进底下的输入框
      if (document.querySelector(".dim") || page?.querySelector(":scope > .csub")) return;
      area.current?.focus();
    };
    window.addEventListener("keydown", key, true);
    return () => {
      composerFocus.delete(box);
      window.removeEventListener("keydown", key, true);
    };
  }, [box]);

  const [picks, setPicks] = useState<{ ask: string; list: (string | null)[][]; own: string[] }>({ ask: "", list: [], own: [] });
  // 确认、计划在等回答时，写的字是拒绝的原因
  const denies =
    ask != null &&
    ((ask.kind.kind === "approve" && !ask.kind.custom && ask.kind.deny != null) ||
      (ask.kind.kind === "plan" && ask.kind.deny != null));
  /** 输入框里的字是给提问的（同电脑版 `answers_typed`）。程序没停下来等的不是：照常发消息 */
  const typing = () => ask?.kind.kind === "question" && waits;
  // 占位字跟着状态换（同电脑版 `sync_placeholder`）
  const live = info.busy;
  const hint = (() => {
    if (denies) return t("输入原因并发送，即拒绝");
    if (ask?.kind.kind === "question" && typing()) return ask.kind.questions.length > 1 ? t("请在上方回答") : t("直接输入答案");
    if (sub) return t("给子任务发消息 · @ 文件");
    if (live) return info.steer ? t("输入消息，加入这一轮") : t("输入消息，排队发送");
    return commands.some((command) => command.skill) ? t("输入消息 · @ 文件 · $ 技能 · / 命令") : t("输入消息 · @ 文件 · / 命令");
  })();

  // 输入框里是恢复命令的，不发给程序：弹「恢复会话」，后面带的字拿去搜
  const resumes = (said: string): boolean => {
    if (ask || images.length > 0 || !can("side")) return false;
    const query = past_command(info.program, said);
    if (query === undefined) return false;
    setText("");
    setCaret(0);
    setNotice("");
    sideDialog.value = { kind: "past", id: session, program: info.program, cwd: props.cwd, query };
    return true;
  };

  const [caret, setCaret] = useState(0);
  const menu = useTokenMenu({ text, caret, commands, cwd: props.cwd, session, asking: ask != null || !!sub });
  const take = (index: number) => {
    const next = menu.take(index);
    if (next && !(menu.menu?.kind === "command" && resumes(next.text))) put(next);
  };
  const mark = (sign: "@" | "$") => put(typeMark(text, area.current?.selectionStart ?? text.length, sign));
  /** 换成新的一份字，光标到它说的位置 */
  const put = (next: { text: string; caret: number }) => {
    setText(next.text);
    requestAnimationFrame(() => {
      area.current?.setSelectionRange(next.caret, next.caret);
      setCaret(next.caret);
      area.current?.focus();
    });
  };

  // 确认、提问：回答中不再点（同电脑版 `answering`）；用掉的字回答失败放回去
  const [answering, setAnswering] = useState(false);
  const picked = picks.ask === ask?.id ? picks.list : [];
  const own = picks.ask === ask?.id ? picks.own : [];
  const pick = (question: number, option: string | null, multi: boolean) => {
    const list = picked.slice();
    const now = list[question] ?? [];
    list[question] = multi ? (now.includes(option) ? now.filter((one) => one !== option) : [...now, option]) : [option];
    setPicks({ ask: ask!.id, list, own });
    setNotice("");
  };
  const write = (question: number, said: string) => {
    const next = own.slice();
    next[question] = said;
    setPicks({ ask: ask!.id, list: picked, own: next });
    setNotice("");
  };
  const answer = async (choice: ChoiceView | null, message: string, answers: string[][], used: string) => {
    if (!ask || answering || early()) return;
    if (choice?.lasting) {
      const ok = await confirm({ title: choice.lasting.title, body: choice.lasting.body, action: choice.lasting.action });
      if (!ok) return;
    }
    setAnswering(true);
    setNotice("");
    if (used) setText("");
    try {
      await call("chat.answer", { id: session, ask: ask.id, choice: choice?.id ?? "", message, answers });
    } catch (err) {
      returnDraft(box, used, []);
      failed(tf("回答失败：{err}", { err: reason(err) }), err);
    } finally {
      setAnswering(false);
    }
  };
  // 照着画面按的键：一下一下照先后写
  const touching = useRef<Promise<unknown>>(Promise.resolve());
  const touch = (keys: string[], typed: string) => {
    const id = ask?.id;
    if (!id) return;
    touching.current = touching.current
      .then(() => call("chat.answer", { id: session, ask: id, keys, text: typed }))
      .catch((err) => failed(tf("回答失败：{err}", { err: reason(err) }), err));
  };
  /** 提交提问的答案（同电脑版 `submit_answers`）；差自己写的那一题光标放过去。 */
  const submitAnswers = () => {
    if (ask?.kind.kind !== "question" || early()) return;
    const all = ask.kind.questions.map((question, q) => {
      const chosen = picked[q] ?? [];
      return { labels: chosen.filter((one) => one !== null), other: chosen.includes(null), open: question.options.length === 0, own: own[q] ?? "" };
    });
    const said = JSON.parse(ask_said(JSON.stringify(all), text, !waits)) as { answers: string[][]; used: boolean; why: string; at: number | null };
    if (!said.why) return void answer(null, "", said.answers, said.used ? text.trim() : "");
    setNotice(said.why);
    if (said.at !== null) dock.current?.querySelectorAll(".akq")[said.at]?.querySelector("textarea")?.focus();
  };

  /** 旁问：问一句、收起、交给子任务。没做成的把写的字 `back` 放回去 */
  const aside = (act: "ask" | "close" | "fork", asked = "", back = "") =>
    call("chat.aside", { id: session, act, text: asked }).catch((err) => {
      if (back) setText((now) => now || back);
      failed(reason(err), err);
    });
  const sending = useRef(false);
  /** 正在做的插件命令：同一条不连着做两遍 */
  const running = useRef(new Set<string>());
  /** 附件传到哪了 */
  const [uploading, setUploading] = useState<{ text: string; stop: () => void } | null>(null);
  const send = () => {
    const said = text.trim();
    if (ask && early()) return;
    if (typing()) return submitAnswers();
    if (!said && images.length === 0) return;
    if (denies && ask) {
      const deny = (ask.kind as { deny: ChoiceView }).deny;
      void answer(deny, said, [], said);
      return;
    }
    if (!info.say) return;
    const asked = sub || images.length > 0 ? undefined : props.chat.aside_of(said);
    if (asked !== undefined) {
      setNotice("");
      setText("");
      void aside("ask", asked, said);
      return;
    }
    if (!sub && resumes(said)) return;
    // 插件的命令：不发给程序，做成了清掉这一条，没成的留着
    const command = !sub && said.startsWith("/") ? slashed(said, commands) : null;
    if (command) {
      if (running.current.has(said)) return;
      running.current.add(said);
      const clear = () => setText((now) => (now.trim() === said ? "" : now));
      void runCommand(command, { kind: "input", session, text: command.text }, clear).finally(() => running.current.delete(said));
      return;
    }
    if (sending.current) return;
    const sent = images;
    sending.current = true;
    props.onSent(said);
    setNotice("");
    setText("");
    setImages([]);
    const cut = new AbortController();
    // 图片以外的附件先传上去，话后面接上路径（同电脑版）
    prepare(sent, said, true, (note) => setUploading({ text: note, stop: () => cut.abort() }), cut.signal)
      .then((ready) => {
        setUploading(null);
        return call("chat.send", { id: session, sub, text: ready.text, images: ready.images });
      })
      .then(() => {
        props.onDelivered();
        sent.forEach(dropDraft);
      })
      .catch((err) => {
        // 先放回去，再说为什么
        returnDraft(box, said, sent);
        setUploading(null);
        props.onFailed();
        // 键盘被终端里的框占着：那张卡片已经说明了
        if (held(err) && here.current) setNotice(t("消息未发送"));
        else if (!cut.signal.aborted) failed(tf("发送失败：{err}", { err: reason(err) }), err);
      })
      .finally(() => (sending.current = false));
  };
  const [notice, setNotice] = useState("");
  /** 上面那句换个提供方可能就行：多一个「更换提供方」 */
  const [swap, setSwap] = useState(false);
  const here = useRef(true);
  const dock = useRef<HTMLDivElement>(null);
  useEffect(() => {
    here.current = true;
    // 右下角的提示、插件的进度挡着输入框时，让到它上面
    const root = document.documentElement;
    const own = dock.current!;
    const fit = () => {
      if (docks.at(-1) !== fit) return;
      const at = own.getBoundingClientRect();
      const under = at.right > window.innerWidth - 336;
      root.style.setProperty("--dock", under ? `${Math.round(window.innerHeight - at.top)}px` : "0px");
    };
    const watch = new ResizeObserver(fit);
    docks.push(fit);
    watch.observe(own);
    watch.observe(own.parentElement!);
    return () => {
      here.current = false;
      watch.disconnect();
      docks.splice(docks.indexOf(fit), 1);
      root.style.removeProperty("--dock");
      docks.at(-1)?.();
    };
  }, []);
  /** 写在输入框上面；已经切走了的弹提示，写明是哪个会话。 */
  const failed = (said: string, err: unknown) => {
    if (!here.current) return fail(tf("{name}：{err}", { name: rowOf(session)?.title ?? session, err: said }));
    setNotice(said);
    setSwap(swappable(err));
  };
  // 确认刚出现、刚收起的半秒里不收点击：那一下本来是要点原来在这里的「发送」「停止」「批准」
  const came = useRef({ ask: ask?.id ?? "", at: -Infinity });
  if (came.current.ask !== (ask?.id ?? "")) came.current = { ask: ask?.id ?? "", at: performance.now() };
  const early = () => performance.now() - came.current.at < 500;
  // 换模型、权限模式：换个提供方可能就行的写在输入框上面，别的照旧弹提示
  const change = (what: object): Promise<boolean> =>
    call("chat.set", { id: session, ...what }).then(
      () => true,
      (err) => {
        const said = tf("更换失败：{err}", { err: reason(err) });
        if (swappable(err)) failed(said, err);
        else fail(said);
        return false;
      },
    );
  const stop = () =>
    void call("chat.cancel", { id: session, sub }).catch((err) => failed(tf("停止失败：{err}", { err: reason(err) }), err));

  const add = (list: Iterable<File>) => {
    if (!info.say) return;
    const more = toDrafts(list);
    if (more.length > 0) setImages((now) => [...now, ...more]);
  };
  // 会话菜单「发送文件」、拖到整个对话页的文件交给这里
  useEffect(() => {
    chatAttach.set(box, add);
    return () => void chatAttach.delete(box);
  }, [box, info.say]);

  const settings = JSON.parse(props.chat.settings()) as ChatSettings;
  const has = text.trim() !== "" || images.length > 0;
  const stopping = info.busy && !has && !waits && info.stop;
  /** 写到一半、发的时候子任务结束了：字留着给人看、复制，发不了（同电脑版 `stranded`） */
  const stranded = !info.say && !ask && has;
  const compact = commands.some((command) => command.name === "compact" && !command.skill);
  return (
    <div class="cdock" ref={dock}>
      <Subs steps={info.steps} rows={info.subs} awaits={info.awaits} onSub={props.onSub} />
      <UsageBanner info={info} session={session} />
      {uploading && (
        <div class="csay up">
          <i class="spin" />
          <span title={uploading.text}>{uploading.text}</span>
          <button class="btn xs" onClick={uploading.stop}>
            {t("取消")}
          </button>
        </div>
      )}
      {(notice || stranded) && (
        <div class="csay">
          <Icon name="alert" />
          <span>{notice || t("子任务已结束")}</span>
          {notice && swap && (
            <button class="btn xs ghost" onClick={() => swapProvider(info.program)}>
              {t("更换提供方")}
            </button>
          )}
          {notice && (
            <button class="ib" title={t("关闭")} onClick={() => setNotice("")}>
              <Icon name="x" />
            </button>
          )}
        </div>
      )}
      {tucked && (
        <button class="cktuck" onClick={() => tuck(false)}>
          <i />
          <span>{tf("{n} 个提问待回答", { n: later.length })}</span>
          <Icon name="chevUp" />
        </button>
      )}
      {info.aside && <Aside box={info.aside} asking={ask?.id ?? ""} onMore={(word) => (put({ text: word, caret: word.length }), area.current?.focus())} act={(act) => void aside(act)} />}
      {ask && (
        <AskCard
          key={ask.id}
          ask={ask}
          text={text}
          picks={picked}
          own={own}
          answering={answering}
          onOwn={write}
          onPick={pick}
          onAnswer={(choice, message, answers, used) => void answer(choice, message, answers, used)}
          onSubmit={submitAnswers}
          onLater={waits ? undefined : () => tuck(true)}
          onKeys={touch}
          onTerminal={() => toTerminal(session)}
        />
      )}
      {!waits && <ModBand tree={info.band} />}
      <div
        class="comp"
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => {
          event.preventDefault();
          event.stopPropagation();
          if (event.dataTransfer?.files.length) add(event.dataTransfer.files);
        }}
      >
        {menu.menu && <TokenMenuView menu={menu.menu} onHover={menu.hover} onPick={take} />}
        <div class="cbody">
          <AttachStrip
            drafts={images}
            onOpen={props.onZoom}
            onRemove={(index) => {
              dropDraft(images[index]);
              setImages(images.filter((_, at) => at !== index));
            }}
          />
          <textarea
            ref={area}
            rows={2}
            value={text}
            placeholder={hint}
            onInput={(event) => {
              setText(event.currentTarget.value);
              setCaret(event.currentTarget.selectionStart ?? 0);
            }}
            onKeyUp={(event) => setCaret(event.currentTarget.selectionStart ?? 0)}
            onClick={(event) => setCaret(event.currentTarget.selectionStart ?? 0)}
            onPaste={(event) => {
              const pasted = Array.from(event.clipboardData?.files ?? []);
              if (pasted.length > 0) {
                event.preventDefault();
                add(pasted);
              }
            }}
            onKeyDown={(event) => {
              if (event.isComposing) return;
              if (menu.menu) {
                if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                  event.preventDefault();
                  menu.step(event.key === "ArrowDown" ? 1 : -1);
                  return;
                }
                if ((event.key === "Enter" || event.key === "Tab") && menu.menu.items.length > 0) {
                  event.preventDefault();
                  take(menu.menu.selected);
                  return;
                }
                if (event.key === "Escape") {
                  event.preventDefault();
                  menu.close();
                  return;
                }
              }
              if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault();
                send();
              }
            }}
          />
        </div>
        <div class="cfoot">
          <AddButton files={props.cwd !== ""} skills={commands.some((command) => command.skill)} onFiles={() => picker.current?.click()} onMark={mark} />
          <input
            ref={picker}
            type="file"
            multiple
            hidden
            onChange={(event) => {
              if (event.currentTarget.files) add(event.currentTarget.files);
              event.currentTarget.value = "";
            }}
          />
          {!sub && (
            <>
              <ModelChip chat={props.chat} session={session} settings={settings} program={info.program} name={info.model} busy={live} off={waits} told={props.told} onPick={change} />
              <ModeChip modes={settings.modes} mode={settings.mode} unset={t("权限模式")} off={waits} onPick={(id) => void change({ mode: id })} />
            </>
          )}
          {props.noted > 0 && (
            <span class="noted" title={t("发送后删除这些批注")}>
              <Icon name="msgSquare" />
              {tf("来自 {n} 条批注", { n: props.noted })}
            </span>
          )}
          <span class="sp" />
          {!sub && (
            <ContextChip
              color={settings.logo_color}
              used={info.context_used}
              max={info.context_max}
              compact={compact}
              detail={info.parts ? session : undefined}
              onCompact={() => void call("chat.send", { id: session, text: "/compact", images: [] }).catch((err) => failed(tf("发送失败：{err}", { err: reason(err) }), err))}
            />
          )}
          {stopping ? (
            <button class="csend" title={t("停止")} onClick={() => !early() && stop()}>
              <i />
            </button>
          ) : (
            <button class="csend" title={info.busy && !waits ? t("发送（Enter），加入这一轮") : t("发送（Enter）")} disabled={!has || stranded} onClick={send}>
              <Icon name="up" />
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** 换个提供方可能就行的错误（同核心 `agent::swappable`）。 */
function swappable(err: unknown): boolean {
  return err instanceof ApiError && (err.details as { swap?: boolean } | undefined)?.swap === true;
}

/** 话没交出去，键盘被终端里的框占着。 */
function held(err: unknown): boolean {
  return err instanceof ApiError && (err.details as { held?: boolean } | undefined)?.held === true;
}

/** 对话页顶上一条（同电脑版 `render_unseen`）：程序的界面认不出了，对话里操作不了。 */
function Unseen(props: { info: ChatInfo; session: string }) {
  const toTerminal = useContext(ToTerminal);
  return (
    <div class="unseen">
      <div>
        <Icon name="triangleAlert" />
        <span>{t("无法识别程序的界面，请切换到终端操作。")}</span>
        {props.info.swap && (
          <button class="btn xs ghost" onClick={() => swapProvider(props.info.program)}>
            {t("更换提供方")}
          </button>
        )}
        <button class="btn xs" onClick={() => toTerminal(props.session)}>
          {t("切换到终端")}
        </button>
      </div>
    </div>
  );
}
