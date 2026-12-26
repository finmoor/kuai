// 对话会话：kuaid 推来的事件交给核心（WebAssembly）排成一行行，这里画出来；下面是输入框。
// 几种来源：开着的会话（能说话）；归档的对话、定时任务一次运行的对话、外部对话（都只看）。
import { Fragment } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type {
  Activity,
  AskView,
  ChatInfo,
  ChatRow,
  ChatSettings,
  ChoiceView,
} from "./chat-types";
import { ChatFind } from "./ChatFind";
import { Diff, Markdown, Row, type RowActions } from "./ChatRows";
import { AttachStrip, dropDraft, Gallery, prepare, toDrafts, Zoom, type Draft, type Shown } from "./attach";
import { Chat } from "./core/fr_web";
import { Icon } from "./icons";
import { ApiError } from "./conn";
import { t, tf } from "./i18n";
import { askLinks, linkEvent } from "./chatLinks";
import { chatFill, removeNotes } from "./gitNotes";
import { ContextChip, ModeChip, ModelChip } from "./chatPick";
import { useKey } from "./keys";
import { chatAttach, chatFinds } from "./sessionMenu";
import { ahead, chatAppend, chatReturn, draftOf, joined, keepDraft, returnDraft } from "./chatDrafts";
import { useLinkWeb } from "./links";
import { commandItems, commandsAt, messageItems, runCommand, slashed } from "./pluginCommands";
import { TokenMenuView, useTokenMenu } from "./tokenMenu";
import { HANDOFF_SIZE, canHandOff, handoffItems } from "./handoff";
import { resetLabel } from "./Quota";
import { swapProvider } from "./plugins";
import { showTerminal } from "./termPrefs";
import { call, connection, core, generation, go, handshake, machine, rowOf, sessionInfo } from "./state";
import { attempt, confirm, fail, menu, Popup, reason, type MenuEntry } from "./ui";

/** `root`：会话开在的仓库、目录，回复里的相对路径从这里、从工作目录算；`inside`：在哪种运行环境里。 */
export type ChatSource =
  | { kind: "live"; id: string; cwd: string; root?: string; inside?: string }
  /** 休眠的、归档的（`archive:` 加编号）终端里程序自己存的对话（`term.transcript`）：盖在存下的画面上，
   * 读到了才画。`agent` 是 `transcript_agent` 给的程序 */
  | { kind: "transcript"; id: string; agent: string; cwd: string; root?: string }
  /** 没在 Kuai 里开着、也没归档的（「搜索对话」搜到的）：`talk` 是「程序/会话号」，`ref` 指它（`chat.read`） */
  | { kind: "outside"; talk: string; ref: unknown; agent: string; cwd: string };

/** 从「搜索对话」来的：查找栏里先搜什么、停在哪一条。 */
export interface Found {
  word: string;
  item: string;
}

/** 更早的对话怎么读：哪个方法、指哪个对话（`chat.find`、取附图也带它）。 */
function pages(source: ChatSource): { method: string; of: object } {
  switch (source.kind) {
    case "live":
      return { method: "chat.history", of: { id: source.id } };
    case "transcript":
      return { method: "term.transcript", of: { id: source.id } };
    case "outside":
      return { method: "chat.read", of: { ref: source.ref } };
  }
}

const keyOf = (source: ChatSource): string =>
  `${source.kind}:${source.kind === "outside" ? source.talk : source.id}`;

/** 核心里的一个对话，加上「变了」的通知。 */
function useChat(source: ChatSource) {
  const key = keyOf(source);
  const frame = useRef(0);
  const chat = useMemo(() => {
    const made = new Chat(source.cwd);
    made.set_links("root" in source ? (source.root ?? "") : "", handshake()?.home ?? "", machine());
    made.set_archived(source.kind !== "live");
    if (source.kind === "live") made.set_inside(source.inside ?? "");
    return made;
  }, [key]);
  // 释放以后不能再碰（问路径的回来晚了）
  const freed = useRef(false);
  useEffect(() => {
    freed.current = false;
    return () => {
      window.clearTimeout(frame.current);
      freed.current = true;
      chat.free();
    };
  }, [chat]);
  const [version, setVersion] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [lost, setLost] = useState<string | null>(null);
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
    setLoaded(true);
    setVersion((now) => now + 1);
  };
  const round = generation.value;
  useEffect(() => {
    const conn = connection();
    if (!conn) return;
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
    const stream = conn.stream("chat.watch", { id: source.id }, (head) => {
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
      stream.cancel();
    };
  }, [chat, round]);
  return { chat, version, bump, loaded, lost, alive: () => !freed.current };
}

/** 休眠了的终端盖在存下的画面上的：程序自己存的对话。休眠不改变展示，选的是看对话（`chat`）才盖；全屏的 AI
 *  程序只剩最后一屏，也盖。 */
export function SleptTalk(props: { id: string; chat: boolean; found?: Found; onFound?: () => void }) {
  const { id } = props;
  const info = sessionInfo(id);
  const agent = info?.slept && !info.slept.waking ? core()?.transcript_agent(id, props.chat) : undefined;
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

/** 一个对话。`found`：从「搜索对话」来的，查找栏开着；`onFound`：查找栏关了。 */
export function ChatPane(props: { source: ChatSource; found?: Found; onFound?: () => void }) {
  const { source } = props;
  const { chat, version, bump, loaded, lost, alive } = useChat(source);
  const live = source.kind === "live";
  const id = source.kind === "live" || source.kind === "transcript" ? source.id : null;
  const paged = pages(source);
  const rows = useMemo(() => JSON.parse(chat.rows()) as ChatRow[], [chat, version]);
  const info = useMemo(() => JSON.parse(chat.info()) as ChatInfo, [chat, version]);
  // 回复里没问过的路径：问主机在不在，在的变成链接
  const round = generation.value;
  useEffect(() => {
    if (connection()) askLinks(chat, alive, bump);
  }, [chat, version, round]);
  // 插件的命令对得着的会话：只看的记录（归档、任务的运行）没有
  const at = live || (source.kind === "transcript" && !/^(archive|run):/.test(source.id)) ? id! : undefined;
  const web = useLinkWeb(at ?? "", at ? "" : ((source as { root?: string }).root ?? ""));
  useEffect(() => {
    chat.set_web(web);
    bump();
  }, [chat, web]);
  const onLink = (event: MouseEvent) => linkEvent(chat, event, at, alive, bump);
  // 一条话、一条回复上右键：有插件的命令才出我们的菜单，选着字、没有命令时照浏览器的
  const plugged = !!at && commandsAt("message").length > 0;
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
  const [zoom, setZoom] = useState<string | null>(null);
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

  // 干活时每秒重取一次（「正在处理 · 12 秒」）
  useEffect(() => {
    if (!info.activity) return;
    const timer = window.setInterval(bump, 1000);
    return () => window.clearInterval(timer);
  }, [info.activity != null]);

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
    if (!id || !shown) return;
    chatFinds.set(id, showFind);
    return () => void chatFinds.delete(id);
  }, [id, shown]);
  const closeFind = () => {
    setFinding(null);
    props.onFound?.();
    if (id) composerFocus.get(id)?.();
  };

  const actions: RowActions = {
    of: paged.of,
    open,
    toggle: (key) => {
      const next = new Set(open);
      if (!next.delete(key)) next.add(key);
      setOpen(next);
    },
    zoom: (images, at) => setGallery({ of: paged.of, images, at }),
    more: plugged ? (item) => commandItems({ kind: "message", session: at!, item }).slice(1) : undefined,
  };

  const ask = live ? (info.asks[0] ?? null) : null;
  const empty = loaded && rows.length === 0 && !info.activity && !ask;
  // 盖在画面上的：读到了才画，读不出照旧露出画面
  if (source.kind === "transcript" && !shown) return null;
  return (
    <>
      {live && !lost && info.unseen && <Unseen info={info} session={id!} />}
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
          unfold={(key) => setOpen((now) => new Set([...now, key]))}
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
          if (id && event.dataTransfer?.files.length) chatAttach.get(id)?.(Array.from(event.dataTransfer.files));
        }}
        onMouseUp={(event) => {
          // 点对话里的空白处：焦点交给输入框（选着字、点在链接按钮上的不算）
          const target = event.target as HTMLElement;
          if (event.button !== 0 || target.closest("a,button,input,textarea,select,[tabindex]") || String(getSelection() ?? "")) return;
          if (id) composerFocus.get(id)?.();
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
            <button class="older" disabled={info.loading_older} onClick={() => void older()}>
              {info.loading_older ? <i class="spin sm" /> : <Icon name="up" />}
              {t("显示更早的对话")}
            </button>
          )}
          {rows.map((row) => (
            <Row key={row.key} row={row} actions={actions} />
          ))}
          {live && loaded && info.activity && <ActivityLine session={id!} activity={info.activity} />}
          {/* 读着、没有消息、断了：列里一行提示（同电脑版 render_banner） */}
          {!loaded && !lost && (
            <div class="cbn">
              <i class="spin sm" />
              {t("正在读取会话…")}
            </div>
          )}
          {empty && (
            <div class="cbn">
              <Icon name="messageSquare" />
              {t("暂无消息")}
            </div>
          )}
          {lost && (
            <div class="cbn">
              <Icon name="alert" />
              {lost === t("会话已结束") ? t("会话已结束或主机连接已断开。") : lost}
            </div>
          )}
        </div>
      </div>
      {live && <UsageBanner info={info} session={id!} />}
      {live && (
        <Composer
          key={id!}
          session={id!}
          cwd={source.kind === "live" ? source.cwd : ""}
          chat={chat}
          info={info}
          ask={ask}
          draft={draft}
          onZoom={setZoom}
          onDraftTaken={() => setDraft(null)}
          noted={noted.current?.ids.length ?? 0}
          actions={actions}
          onSent={(text) => {
            sentNotes.current = noted.current;
            noted.current = null;
            chat.set_pending(text || undefined);
            stick.current = true;
            bump();
          }}
          onDelivered={() => {
            if (alive()) chat.pending_sent();
            if (sentNotes.current) removeNotes(sentNotes.current.repo, sentNotes.current.ids);
            sentNotes.current = null;
          }}
          onFailed={() => {
            if (alive()) chat.set_pending(undefined);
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

/** 额度用了 75% 以上：输入框上方一条（同电脑版 `usage_banner`），「详情」看各个时段，用完了的带「转交」。 */
function UsageBanner(props: { info: ChatInfo; session: string }) {
  const limits = props.info.limits ?? [];
  const hot = limits.filter((one) => one.used >= USAGE_WARN).sort((a, b) => b.used - a.used)[0];
  if (!hot) return null;
  let text = tf("{window}额度已用 {n}%", { window: hot.label, n: hot.used });
  if (hot.resets) text += ` · ${resetLabel(hot.resets)}`;
  const bar = (used: number, warn: boolean) => (
    <span class="ubbar">
      <i class={warn ? "warn" : ""} style={{ width: `${Math.min(used, 100)}%` }} />
    </span>
  );
  return (
    <div class="ubn">
      {bar(hot.used, true)}
      <span class="ubt">{text}</span>
      {hot.used >= 100 && canHandOff() && (
        <button class="btn ghost sm ubh" onClick={(event) => menu(event.currentTarget, handoffItems(props.session), HANDOFF_SIZE)}>
          <Icon name="arrowLR" />
          {t("转交")}
          <Icon name="down" class="hcar" />
        </button>
      )}
      <Popup
        up
        align="left"
        class="ubpop"
        button={(_, toggle) => (
          <button class="ubd" onClick={toggle}>
            {t("详情")}
          </button>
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
                <span class="ubbar wide">
                  <i class={one.used >= USAGE_WARN ? "warn" : "acc"} style={{ width: `${Math.min(one.used, 100)}%` }} />
                </span>
                {one.resets && <div class="ubw">{resetLabel(one.resets)}</div>}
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
function ActivityLine(props: { session: string; activity: Activity }) {
  const { session: id, activity } = props;
  const mark =
    activity.kind === "busy" || activity.kind === "proxy" ? <i class="spin sm" /> : <Icon name={ACTIVITY_ICON[activity.kind] ?? "info"} />;
  if (activity.again || activity.terminal) {
    return (
      <div class={`nrow start ${activity.kind === "fail" ? "err" : ""}`}>
        {mark}
        <div class="nb">
          <div>{activity.text}</div>
          {activity.note && <div class="nd">{activity.note}</div>}
          <div class="nbtn">
            {activity.again && (
              <button class="btn" onClick={() => void attempt(() => call("chat.restart", { id }))}>
                {activity.again}
              </button>
            )}
            {activity.terminal && (
              <button class="btn" onClick={() => showTerminal(id)}>
                {t("切换到终端")}
              </button>
            )}
          </div>
        </div>
      </div>
    );
  }
  return (
    <div class={`actv ${activity.kind}`}>
      {mark}
      <div class="actw">
        <span>{activity.text}</span>
        {activity.kind === "proxy" && (
          <>
            <button class="lk" onClick={() => go("/manage/daemon")}>
              {t("代理设置…")}
            </button>
            <button
              class="lk"
              onClick={() =>
                void call("session.cancel_launch", { id }).catch((err) => fail(tf("取消失败：{err}", { err: reason(err) })))
              }
            >
              {t("取消")}
            </button>
          </>
        )}
        {activity.stop && (
          <button class="lk" onClick={() => void attempt(() => call("chat.cancel", { id }))}>
            {t("停止")}
          </button>
        )}
      </div>
    </div>
  );
}

// ---------- 要回答的事 ----------

/** 输入卡顶上的确认、计划、提问（同电脑版 `render_ask`）：标题前一个 14 的图标，12.5 号半粗；下面一条线。 */
function AskPanel(props: {
  ask: AskView;
  picks: (string | null)[][];
  onPick: (question: number, option: string | null, multi: boolean) => void;
  /** 点了列出来的一项：就答它 */
  onAnswer: (choice: ChoiceView) => void;
  answering: boolean;
  actions: RowActions;
}) {
  const { ask } = props;
  const kind = ask.kind;
  const head = (icon: string, text: string, tone: string) => (
    <div class={`akh ${tone}`}>
      <Icon name={icon} />
      {text}
    </div>
  );
  switch (kind.kind) {
    case "approve":
      return (
        <div class="akp">
          {kind.custom ? (
            // 让人选一样的：标题就是程序写的那一句
            head(kind.terminal ? "term" : "list", kind.title, ask.own ? "" : kind.terminal ? "warn" : "acc")
          ) : (
            <>
              {head("shieldAlert", t("需要确认"), "warn")}
              <div class="akt">{kind.title}</div>
            </>
          )}
          {(kind.what || kind.files.length > 0) && (
            <div class="akw">
              {kind.what && <pre class="cmd">{kind.what}</pre>}
              {kind.files.length > 0 && (
                <div class="akd">
                  <Diff lines={kind.files.flatMap((file) => file.lines)} more={kind.files.reduce((sum, file) => sum + file.more, 0)} />
                </div>
              )}
            </div>
          )}
          {kind.detail && <div class="akx">{kind.detail}</div>}
          {kind.options.length > 0 && kind.row && (
            <>
              <div class="aklv">
                {kind.options.map((one) => (
                  <button key={one.id} class={one.current ? "on" : ""} aria-pressed={one.current} disabled={props.answering} onClick={() => props.onAnswer(one)}>
                    {one.label}
                  </button>
                ))}
              </div>
              <div class="akends">
                <span>{t("更快")}</span>
                <span>{t("更聪明")}</span>
              </div>
            </>
          )}
          {kind.options.length > 0 && !kind.row && (
            <div class="akqs">
              {kind.options.map((one) => (
                <button key={one.id} class="akopt pick" disabled={props.answering} onClick={() => props.onAnswer(one)}>
                  <span>
                    <b>{one.label}</b>
                    {one.detail && <small>{one.detail}</small>}
                  </span>
                  {one.current && <em>{t("当前")}</em>}
                </button>
              ))}
            </div>
          )}
        </div>
      );
    case "plan":
      return (
        <div class="akp">
          {head("list", t("执行此计划？"), "acc")}
          <div class="akplan">
            <Markdown text={kind.md} />
          </div>
        </div>
      );
    case "question":
      return (
        <div class="akp">
          {head("messageSquare", kind.title, "acc")}
          <div class="akqs">
            {kind.questions.map((question, q) => {
              const picked = props.picks[q] ?? [];
              const option = (key: string, on: boolean, label: string, detail: string, value: string | null) => (
                <button
                  key={key}
                  class={`akopt ${on ? "on" : ""}`}
                  role={question.multi ? "checkbox" : "radio"}
                  aria-checked={on}
                  onClick={() => props.onPick(q, value, question.multi)}
                >
                  <i class={question.multi ? "box" : "dot"} />
                  <span>
                    <b>{label}</b>
                    {detail && <small>{detail}</small>}
                  </span>
                </button>
              );
              return (
                <Fragment key={q}>
                  {question.header && <div class={`akqh ${q > 0 ? "gap" : ""}`}>{question.header}</div>}
                  <div class="akqt">{question.text}</div>
                  {question.options.length > 0 && (
                    <div class="akos">
                      {question.options.map((one, o) => option(String(o), picked.includes(one.label), one.label, one.detail, one.label))}
                      {question.other && option("other", picked.includes(null), t("其他"), t("用输入框中的文字回答"), null)}
                    </div>
                  )}
                </Fragment>
              );
            })}
          </div>
        </div>
      );
  }
}

/** 自己写的答案拆成几份（同电脑版 `typed_answers`）：一题照原样，几题每行一个，行数对不上是 null。 */
function typedAnswers(typed: string, n: number): string[] | null {
  if (n === 0) return [];
  if (n === 1) return [typed.trim()];
  const lines = typed
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
  return lines.length === n ? lines : null;
}

// ---------- 输入框 ----------

/** 各会话输入框的「拿焦点」（点对话空白处、在对话里开始打字时用）。 */
const composerFocus = new Map<string, () => void>();

function Composer(props: {
  session: string;
  cwd: string;
  chat: Chat;
  info: ChatInfo;
  ask: AskView | null;
  draft: { text: string; images: Draft[] } | null;
  onZoom: (url: string) => void;
  onDraftTaken: () => void;
  onSent: (text: string) => void;
  /** 主机收下了（批注这时才删） */
  onDelivered: () => void;
  /** 没发出去（批注的关联放回） */
  onFailed: () => void;
  /** 填进来的批注有几条（「来自 N 条批注」） */
  noted: number;
  actions: RowActions;
}) {
  const { session, info, ask } = props;
  // 草稿按会话留着（同电脑版）：切走再回来还在
  const [text, setTextNow] = useState(() => draftOf(session)?.text ?? "");
  const [images, setImagesNow] = useState<Draft[]>(() => draftOf(session)?.images ?? []);
  const setText = (next: string | ((now: string) => string)) =>
    setTextNow((now) => {
      const value = typeof next === "function" ? next(now) : next;
      keepDraft(session, { text: value });
      return value;
    });
  const setImages = (next: Draft[] | ((now: Draft[]) => Draft[])) =>
    setImagesNow((now) => {
      const value = typeof next === "function" ? next(now) : next;
      keepDraft(session, { images: value });
      return value;
    });
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);

  // 没发成的、撤回的那句放回来
  const putBack = (back: string, files: Draft[]) => {
    setText((now) => ahead(now, back));
    setImages((now) => [...files, ...now]);
  };
  useEffect(() => {
    chatReturn.set(session, putBack);
    return () => void chatReturn.delete(session);
  }, [session]);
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

  useEffect(() => area.current?.focus(), [session]);
  // 插件往里接的一段字：接在最后，光标也到最后
  useEffect(() => {
    chatAppend.set(session, (more) => {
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
    return () => void chatAppend.delete(session);
  }, [session]);
  useEffect(() => {
    composerFocus.set(session, () => area.current?.focus());
    // 焦点不在输入框、也不在别的能输入的地方时开始打字：第一个字就进输入框（同电脑版）
    const key = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.key.length !== 1 || event.isComposing) return;
      const now = document.activeElement as HTMLElement | null;
      if (now && now !== document.body && (now.closest("input,textarea,select,[contenteditable],.term,.dim,.pop") || !now.closest(".chat"))) return;
      // 停在按钮上按空格是按它
      if (event.key === " " && now?.closest("button,a,[role=button],[role=checkbox]")) return;
      if (document.querySelector(".dim")) return;
      area.current?.focus();
    };
    window.addEventListener("keydown", key, true);
    return () => {
      composerFocus.delete(session);
      window.removeEventListener("keydown", key, true);
    };
  }, [session]);

  // 确认、计划在等回答时，写的字是拒绝的原因
  const denies =
    ask != null &&
    ((ask.kind.kind === "approve" && !ask.kind.custom && ask.kind.deny != null) ||
      (ask.kind.kind === "plan" && ask.kind.deny != null));
  // 占位字跟着状态换（同电脑版 `sync_placeholder`）
  const live = info.busy || info.status === "waiting" || info.asks.length > 0;
  const hint = (() => {
    if (denies) return t("输入原因并发送，即拒绝");
    if (ask?.kind.kind === "question") {
      const open = ask.kind.questions.filter((question) => question.options.length === 0).length;
      return open > 1 ? t("每行写一个答案，按问题顺序") : t("补充说明或输入答案");
    }
    if (live) return info.steer ? t("输入消息，加入这一轮") : t("输入消息，排队发送");
    return info.commands.some((command) => command.skill) ? t("输入消息 · @ 文件 · $ 技能 · / 命令") : t("输入消息 · @ 文件 · / 命令");
  })();

  const [caret, setCaret] = useState(0);
  const menu = useTokenMenu({ text, caret, commands: info.commands, cwd: props.cwd, session, asking: ask != null });
  const take = (index: number) => {
    const next = menu.take(index);
    if (!next) return;
    setText(next.text);
    requestAnimationFrame(() => {
      area.current?.setSelectionRange(next.caret, next.caret);
      setCaret(next.caret);
      area.current?.focus();
    });
  };

  // 确认、提问：回答中不再点（同电脑版 `answering`）；用掉的字回答失败放回去
  const [answering, setAnswering] = useState(false);
  const [picks, setPicks] = useState<{ ask: string; list: (string | null)[][] }>({ ask: "", list: [] });
  const picked = picks.ask === ask?.id ? picks.list : [];
  const pick = (question: number, option: string | null, multi: boolean) => {
    const list = picked.slice();
    const now = list[question] ?? [];
    list[question] = multi ? (now.includes(option) ? now.filter((one) => one !== option) : [...now, option]) : [option];
    setPicks({ ask: ask!.id, list });
    if (option === null) area.current?.focus();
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
      returnDraft(session, used, []);
      failed(tf("回答失败：{err}", { err: reason(err) }), err);
    } finally {
      setAnswering(false);
    }
  };
  /** 提交提问的答案（同电脑版 `submit_answers`）：选了「其他」的、没有选项的用输入框里的字，几题时每行一个。 */
  const submitAnswers = () => {
    if (ask?.kind.kind !== "question" || early()) return;
    const questions = ask.kind.questions;
    const typed = text.trim();
    const wants = questions.map((question, index) => (question.options.length === 0 || (picked[index] ?? []).includes(null) ? index : -1)).filter((index) => index >= 0);
    const texts = typedAnswers(typed, wants.length);
    if (!texts) return setNotice(tf("请每行填写一个答案，共 {n} 行", { n: wants.length }));
    const answers: string[][] = [];
    for (let index = 0; index < questions.length; index++) {
      const mine = texts[wants.indexOf(index)];
      const list = (picked[index] ?? []).filter((one): one is string => one !== null);
      if (mine) list.push(mine);
      if (list.length === 0) return setNotice(t("请先回答全部问题。"));
      answers.push(list);
    }
    void answer(null, "", answers, wants.length > 0 ? typed : "");
  };

  const sending = useRef(false);
  /** 正在做的插件命令：同一条不连着做两遍 */
  const running = useRef(new Set<string>());
  /** 附件传到哪了 */
  const [uploading, setUploading] = useState<{ text: string; stop: () => void } | null>(null);
  const send = () => {
    const said = text.trim();
    if (ask && early()) return;
    if (ask?.kind.kind === "question") return submitAnswers();
    if (!said && images.length === 0) return;
    if (denies && ask) {
      const deny = (ask.kind as { deny: ChoiceView }).deny;
      void answer(deny, said, [], said);
      return;
    }
    // 插件的命令：不发给程序，做成了清掉这一条，没成的留着
    const command = said.startsWith("/") ? slashed(said, info.commands) : null;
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
        return call("chat.send", { id: session, text: ready.text, images: ready.images });
      })
      .then(() => {
        props.onDelivered();
        sent.forEach(dropDraft);
      })
      .catch((err) => {
        // 先放回去，再说为什么
        returnDraft(session, said, sent);
        setUploading(null);
        props.onFailed();
        if (!cut.signal.aborted) failed(tf("发送失败：{err}", { err: reason(err) }), err);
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
    const box = dock.current!.querySelector(".comp")!;
    const fit = () => {
      const at = box.getBoundingClientRect();
      const under = at.right > window.innerWidth - 336;
      root.style.setProperty("--dock", under ? `${Math.round(window.innerHeight - at.top)}px` : "0px");
    };
    const watch = new ResizeObserver(fit);
    watch.observe(box);
    watch.observe(dock.current!.parentElement!);
    return () => {
      here.current = false;
      watch.disconnect();
      root.style.removeProperty("--dock");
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
  const change = (what: object) =>
    void call("chat.set", { id: session, ...what }).catch((err) => {
      const said = tf("更换失败：{err}", { err: reason(err) });
      if (swappable(err)) failed(said, err);
      else fail(said);
    });
  const stop = () =>
    void call("chat.cancel", { id: session }).catch((err) => {
      if (swappable(err)) failed(tf("停止失败：{err}", { err: reason(err) }), err);
      else fail(reason(err));
    });

  const add = (list: Iterable<File>) => {
    const more = toDrafts(list);
    if (more.length > 0) setImages((now) => [...now, ...more]);
  };
  // 会话菜单「发送文件」、拖到整个对话页的文件交给这里
  useEffect(() => {
    chatAttach.set(session, add);
    return () => void chatAttach.delete(session);
  }, [session]);

  const settings = JSON.parse(props.chat.settings()) as ChatSettings;
  const has = text.trim() !== "" || images.length > 0;
  const stopping = info.busy && !has;
  const compact = info.commands.some((command) => command.name === "compact" && !command.skill);
  return (
    <div class="cdock" ref={dock}>
      {uploading && (
        <div class="cnote up">
          <i class="spin sm" />
          <span>{uploading.text}</span>
          <button class="btn sm" onClick={uploading.stop}>
            {t("取消")}
          </button>
        </div>
      )}
      {notice && (
        <div class="cnote">
          <Icon name="alert" />
          <span>{notice}</span>
          {swap && (
            <button class="btn sm" onClick={() => swapProvider(info.program)}>
              {t("更换提供方")}
            </button>
          )}
          <button class="ib" title={t("关闭")} onClick={() => setNotice("")}>
            <Icon name="x" />
          </button>
        </div>
      )}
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
        {ask && <AskPanel key={ask.id} ask={ask} picks={picked} onPick={pick} onAnswer={(one) => void answer(one, "", [], "")} answering={answering} actions={props.actions} />}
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
        <div class="row">
          <button class="cattach" title={t("添加图片或文件")} onClick={() => picker.current?.click()}>
            <Icon name="clip" />
          </button>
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
          {props.noted > 0 && (
            <span class="noted" title={t("发送后删除这些批注")}>
              <Icon name="msgSquare" />
              {tf("来自 {n} 条批注", { n: props.noted })}
            </span>
          )}
          <span class="sp" />
          {ask ? (
            <AskButtons ask={ask} answering={answering} text={text} onAnswer={answer} onSubmit={submitAnswers} onTerminal={() => showTerminal(props.session)} />
          ) : (
            <>
          <ContextChip used={info.context_used} max={info.context_max} compact={compact} onCompact={() => void call("chat.send", { id: session, text: "/compact", images: [] }).catch((err) => failed(tf("发送失败：{err}", { err: reason(err) }), err))} />
          <ModeChip modes={settings.modes} mode={settings.mode} unset={t("权限模式")} onPick={(id) => change({ mode: id })} />
          <ModelChip settings={settings} name={info.model} busy={live} onPick={change} />
          {stopping ? (
            <button class="send stop" title={t("停止")} onClick={() => !early() && stop()}>
              <i />
            </button>
          ) : (
            <button
              class="send"
              title={denies ? t("拒绝并发送") : info.busy ? t("发送（Enter），加入这一轮") : t("发送（Enter）")}
              disabled={!has}
              onClick={send}
            >
              <Icon name="up" />
            </button>
          )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/** 确认、提问时输入框右下角的按钮（同电脑版 `ask_buttons`）。 */
function AskButtons(props: {
  ask: AskView;
  answering: boolean;
  text: string;
  onAnswer: (choice: ChoiceView | null, message: string, answers: string[][], used: string) => void;
  onSubmit: () => void;
  onTerminal: () => void;
}) {
  const { ask, answering } = props;
  const kind = ask.kind;
  const more = (items: ChoiceView[]) =>
    items.length > 0 && (
      <button
        class="btn akb"
        title={t("更多")}
        disabled={answering}
        onClick={(event) => menu(event.currentTarget, items.map((one) => ({ text: one.label, run: () => props.onAnswer(one, "", [], "") })), { end: true })}
      >
        <Icon name="more" />
      </button>
    );
  const primary = (label: string, run: () => void) => (
    <button class="btn pri akb" disabled={answering} onClick={run}>
      {answering && <i class="spin sm" />}
      {label}
    </button>
  );
  switch (kind.kind) {
    case "question":
      return (
        <>
          <button class="btn akb" disabled={answering} onClick={() => props.onAnswer(null, props.text.trim(), [], props.text.trim())}>
            {t("跳过")}
          </button>
          {primary(t("提交|回答"), props.onSubmit)}
        </>
      );
    case "approve":
    case "plan": {
      const custom = kind.kind === "approve" && kind.custom;
      if (custom) {
        // 第一个是主按钮（靠右）；选项多的列在卡片里，这里只有取消。只能在终端里操作的是关闭和「切换到终端」
        return (
          <>
            {[...kind.others, ...(kind.deny ? [kind.deny] : [])].map((one) => (
              <button key={one.id} class="btn akb" disabled={answering} onClick={() => props.onAnswer(one, "", [], "")}>
                {one.label}
              </button>
            ))}
            {kind.allow && primary(kind.allow.label, () => props.onAnswer(kind.allow, "", [], ""))}
            {kind.terminal && (
              <button class="btn pri akb" onClick={props.onTerminal}>
                {t("切换到终端")}
              </button>
            )}
          </>
        );
      }
      const typed = props.text.trim();
      return (
        <>
          {more(kind.others)}
          {kind.deny && (
            <button class="btn akb" disabled={answering} onClick={() => props.onAnswer(kind.deny, typed, [], typed)}>
              {kind.kind === "plan" ? t("继续规划") : t("拒绝")}
            </button>
          )}
          {kind.allow && primary(kind.allow.label, () => props.onAnswer(kind.allow, "", [], ""))}
        </>
      );
    }
  }
}

/** 换个提供方可能就行的错误（同核心 `agent::swappable`）。 */
function swappable(err: unknown): boolean {
  return err instanceof ApiError && (err.details as { swap?: boolean } | undefined)?.swap === true;
}

/** 对话页顶上一条（同电脑版 `render_unseen`）：程序的界面认不出了，对话里操作不了。 */
function Unseen(props: { info: ChatInfo; session: string }) {
  return (
    <div class="unseen">
      <div>
        <Icon name="alert" />
        <span>{t("无法识别程序的界面，请切换到终端操作。")}</span>
        {props.info.swap && (
          <button class="btn sm ghost" onClick={() => swapProvider(props.info.program)}>
            {t("更换提供方")}
          </button>
        )}
        <button class="btn sm" onClick={() => showTerminal(props.session)}>
          {t("切换到终端")}
        </button>
      </div>
    </div>
  );
}

/** 输入框下面的模式（权限）：能切的有两种以上才有。 */
