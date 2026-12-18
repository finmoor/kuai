// 对话会话：kuaid 推来的事件交给核心（WebAssembly）排成一行行，这里画出来；下面是输入框。
// 三种来源：开着的会话（能说话）、归档的对话、定时任务一次运行的对话（后两种只看）。
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type {
  AskView,
  Attached,
  ChatInfo,
  ChatRow,
  ChatSettings,
  ChoiceView,
  QuestionView,
} from "./chat-types";
import { FileRow, Markdown, Row, type RowActions } from "./ChatRows";
import { Chat } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { askLinks, linkEvent } from "./chatLinks";
import { chatFill, removeNotes } from "./gitNotes";
import { ContextChip, ModeChip, ModelChip } from "./chatPick";
import { TokenMenuView, useTokenMenu } from "./tokenMenu";
import { canHandOff, handoffMenu } from "./Head";
import { resetLabel } from "./Shell";
import { call, can, connection, core, generation, handshake } from "./state";
import { attempt, clock, confirm, fail, Popup, reason } from "./ui";

/** `root`：会话开在的仓库、目录，回复里的相对路径从这里、从工作目录算。 */
export type ChatSource =
  | { kind: "live"; id: string; cwd: string; root?: string }
  /** 归档：`id` 是原来的会话编号 */
  | { kind: "archive"; id: string; cwd: string; root?: string }
  /** 休眠的、归档的（`archive:` 加编号）终端里程序自己存的对话（`term.transcript`）：盖在存下的画面上，
   * 读到了才画。`agent` 是 `transcript_agent` 给的程序 */
  | { kind: "transcript"; id: string; agent: string; cwd: string; root?: string }
  | { kind: "run"; run: string };

/** 核心里的一个对话，加上「变了」的通知。 */
function useChat(source: ChatSource) {
  const key = source.kind === "run" ? `run:${source.run}` : `${source.kind}:${source.id}`;
  const frame = useRef(0);
  const chat = useMemo(() => {
    const cwd = source.kind === "run" ? "" : source.cwd;
    const made = new Chat(cwd);
    made.set_caps(can("chat_unqueue"), can("chat_recover"));
    made.set_links(source.kind === "run" ? "" : (source.root ?? ""), handshake()?.home ?? "");
    made.set_archived(source.kind !== "live");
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
  const round = generation.value;
  useEffect(() => {
    const conn = connection();
    if (!conn) return;
    setLost(null);
    if (source.kind === "run") {
      const found = core()?.run_chat(source.run);
      const agent = found ? JSON.stringify((JSON.parse(found) as { agent: unknown }).agent ?? null) : "null";
      let gone = false;
      conn.call<unknown[]>("task.turn", { run: source.run }).then(
        (items) => {
          if (gone) return;
          chat.fill(agent, JSON.stringify(items), 0);
          setLoaded(true);
          bump();
        },
        (err) => !gone && setLost(reason(err)),
      );
      return () => {
        gone = true;
      };
    }
    if (source.kind === "transcript") {
      let gone = false;
      conn
        .call<{ items: unknown[]; first: number }>("term.transcript", {
          id: source.id,
          before: 0,
          limit: Chat.history_page(),
        })
        .then(
          (page) => {
            if (gone) return;
            chat.fill(source.agent, JSON.stringify(page.items), page.first);
            setLoaded(true);
            bump();
          },
          (err) => !gone && setLost(reason(err)),
        );
      return () => {
        gone = true;
      };
    }
    const stream = conn.stream("chat.watch", { id: source.id }, (head) => {
      try {
        chat.feed(JSON.stringify(head.result));
        setLoaded(true);
        bump();
      } catch (err) {
        console.error("chat", err);
      }
    });
    stream.done.then(
      // 归档的对话给完整份就结束，不算断了
      () => source.kind === "live" && setLost(t("会话已结束")),
      (err) => err.code && setLost(reason(err)),
    );
    return () => stream.cancel();
  }, [chat, round]);
  return { chat, version, bump, loaded, lost, alive: () => !freed.current };
}

export function ChatPane(props: { source: ChatSource }) {
  const { source } = props;
  const { chat, version, bump, loaded, lost, alive } = useChat(source);
  const live = source.kind === "live";
  const id = source.kind === "run" ? null : source.id;
  const rows = useMemo(() => JSON.parse(chat.rows()) as ChatRow[], [chat, version]);
  const info = useMemo(() => JSON.parse(chat.info()) as ChatInfo, [chat, version]);
  // 回复里没问过的路径：问主机在不在，在的变成链接
  const round = generation.value;
  useEffect(() => {
    if (connection()) askLinks(chat, alive, bump);
  }, [chat, version, round]);
  const onLink = (event: MouseEvent) => linkEvent(chat, event, alive, bump);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [zoom, setZoom] = useState<string | null>(null);
  const [draft, setDraft] = useState<{ text: string; images: Attached[] } | null>(null);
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
    if (!info.activity && info.resume_at == null) return;
    const timer = window.setInterval(bump, 1000);
    return () => window.clearInterval(timer);
  }, [info.activity != null, info.resume_at]);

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

  const older = async () => {
    if (!id || info.loading_older) return;
    const first = chat.first();
    chat.set_older(true);
    bump();
    try {
      const method = source.kind === "transcript" ? "term.transcript" : "chat.history";
      const history = await call<{ items: unknown[]; first: number }>(method, {
        id,
        before: first,
        limit: Chat.history_page(),
      });
      // 这期间整份重推过（重连）：对不上就不接
      if (chat.first() === first) {
        before.current = scroller.current?.scrollHeight ?? null;
        chat.prepend(JSON.stringify(history.items), history.first);
      }
    } catch (err) {
      fail(tf("无法读取更早的对话：{err}", { err: reason(err) }));
    }
    chat.set_older(false);
    bump();
  };

  const actions: RowActions = {
    session: id,
    open,
    toggle: (key) => {
      const next = new Set(open);
      if (!next.delete(key)) next.add(key);
      setOpen(next);
    },
    retry: (item) => void attempt(() => call("chat.retry", { id, item })),
    compact: () => void attempt(() => call("chat.compact", { id })),
    cancelResume: () => void attempt(() => call("chat.set", { id, cancel_resume: true })),
    unqueue: (queued) => {
      void call<{ text: string; images?: { mime: string; data: string; name?: string }[] }>("chat.unqueue", {
        id,
        queued,
      }).then(
        (back) =>
          setDraft({
            text: back.text,
            images: (back.images ?? []).map((image) => ({
              mime: image.mime,
              data: image.data,
              name: image.name ?? "",
              url: `data:${image.mime};base64,${image.data}`,
            })),
          }),
        (err) => fail(tf("撤回失败：{err}", { err: reason(err) })),
      );
    },
  };

  const ask = live ? (info.asks[0] ?? null) : null;
  const empty = loaded && rows.length === 0 && !info.activity && !ask;
  // 盖在画面上的：读到了才画，读不出照旧露出画面
  if (source.kind === "transcript" && (!loaded || lost != null || rows.length === 0)) return null;
  return (
    <>
      <div
        class="chat"
        ref={scroller}
        onClick={onLink}
        onAuxClick={(event) => event.button === 1 && onLink(event)}
        onContextMenu={onLink}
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
            <Row key={row.key} row={row} actions={actions} onZoom={setZoom} />
          ))}
          {live && info.activity && (
            <div class={`actv ${info.activity.kind}`}>
              {info.activity.kind === "busy" || info.activity.kind === "proxy" ? (
                <i class="spin sm" />
              ) : (
                <Icon name={ACTIVITY_ICON[info.activity.kind] ?? "info"} />
              )}
              <span>{info.activity.text}</span>
              {info.activity.stop && (
                <button class="lk" onClick={() => void attempt(() => call("chat.cancel", { id }))}>
                  {t("停止")}
                </button>
              )}
              {info.activity.kill && (
                <button class="lk dgr" onClick={() => void attempt(() => call("chat.kill", { id }))}>
                  {t("强制结束")}
                </button>
              )}
            </div>
          )}
          {live && info.resume_at != null && (
            <div class="actv">
              <Icon name="clock" />
              <span>{tf("{time} 自动继续", { time: clock(info.resume_at) })}</span>
              <button class="lk" onClick={actions.cancelResume}>
                {t("取消")}
              </button>
            </div>
          )}
          {ask && <AskCard key={ask.id} ask={ask} session={id!} actions={actions} />}
          {lost && <div class="note warn">{lost}</div>}
        </div>
        {empty && <div class="empty in">{t("暂无消息")}</div>}
        {!loaded && !lost && (
          <div class="empty in">
            <i class="spin" />
          </div>
        )}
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
          onDraftTaken={() => setDraft(null)}
          noted={noted.current?.ids.length ?? 0}
          onSent={(text) => {
            sentNotes.current = noted.current;
            noted.current = null;
            chat.set_pending(text || undefined);
            stick.current = true;
            bump();
          }}
          onDelivered={() => {
            if (sentNotes.current) removeNotes(sentNotes.current.repo, sentNotes.current.ids);
            sentNotes.current = null;
          }}
          onFailed={() => {
            noted.current = noted.current ?? sentNotes.current;
            sentNotes.current = null;
          }}
        />
      )}
      {zoom && (
        <div class="zoom" onClick={() => setZoom(null)}>
          <img src={zoom} alt="" />
        </div>
      )}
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
        <button class="btn bgh bsm ubh" onClick={(event) => handoffMenu(event.currentTarget, props.session)}>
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

const ACTIVITY_ICON: Record<string, string> = {
  waiting: "shield",
  answer: "chat",
  plan: "list",
  alert: "warn",
};

// ---------- 要回答的事 ----------

/** 选一个选项；「不再询问」的先确认一次。 */
async function choose(session: string, ask: string, choice: ChoiceView, message = ""): Promise<void> {
  if (choice.lasting) {
    const ok = await confirm({
      title: choice.lasting.title,
      body: choice.lasting.body,
      action: choice.lasting.action,
    });
    if (!ok) return;
  }
  try {
    await call("chat.answer", { id: session, ask, choice: choice.id, message });
  } catch (err) {
    fail(tf("回答失败：{err}", { err: reason(err) }));
  }
}

function Choices(props: {
  session: string;
  ask: string;
  allow: ChoiceView | null;
  deny: ChoiceView | null;
  others: ChoiceView[];
}) {
  const { session, ask } = props;
  return (
    <div class="bs">
      {props.allow && (
        <button class="btn pri" onClick={() => void choose(session, ask, props.allow!)}>
          {props.allow.label}
        </button>
      )}
      {props.others.map((choice) => (
        <button key={choice.id} class="btn" onClick={() => void choose(session, ask, choice)}>
          {choice.label}
        </button>
      ))}
      {props.deny && (
        <button class="btn" onClick={() => void choose(session, ask, props.deny!)}>
          {props.deny.label}
        </button>
      )}
    </div>
  );
}

function AskCard(props: { ask: AskView; session: string; actions: RowActions }) {
  const { ask, session } = props;
  const kind = ask.kind;
  switch (kind.kind) {
    case "approve":
      return (
        <div class="ask">
          <div class="at">{kind.title}</div>
          {kind.what && <pre class={`cmd ${kind.shell ? "sh" : ""}`}>{kind.what}</pre>}
          {kind.files.length > 0 && (
            <div class="files">
              {kind.files.map((file, index) => (
                <FileRow key={file.path} file={file} id={`ask:${ask.id}#${index}`} actions={props.actions} />
              ))}
            </div>
          )}
          {kind.detail && <div class="ad">{kind.detail}</div>}
          <Choices session={session} ask={ask.id} allow={kind.allow} deny={kind.deny} others={kind.others} />
        </div>
      );
    case "plan":
      return (
        <div class="ask">
          <div class="at">{t("执行此计划？")}</div>
          <Markdown text={kind.md} class="pl" />
          <Choices session={session} ask={ask.id} allow={kind.allow} deny={kind.deny} others={kind.others} />
        </div>
      );
    case "compact":
      return (
        <div class="ask">
          <div class="at">{kind.title}</div>
          {kind.detail && <div class="ad">{kind.detail}</div>}
          <div class="bs">
            <button class="btn pri" onClick={() => void choose(session, ask.id, kind.compact)}>
              {kind.compact.label}
            </button>
            <button class="btn" onClick={() => void choose(session, ask.id, kind.keep)}>
              {kind.keep.label}
            </button>
          </div>
        </div>
      );
    case "question":
      return <Questions ask={ask.id} session={session} title={kind.title} questions={kind.questions} />;
  }
}

function Questions(props: { ask: string; session: string; title: string; questions: QuestionView[] }) {
  const { questions } = props;
  const [picked, setPicked] = useState<string[][]>(() => questions.map(() => []));
  const [other, setOther] = useState<string[]>(() => questions.map(() => ""));
  const answers = () =>
    questions.map((_, index) => {
      const own = other[index].trim();
      return own ? [...picked[index], own] : picked[index];
    });
  const send = (list: string[][]) => {
    void call("chat.answer", { id: props.session, ask: props.ask, answers: list }).catch((err) =>
      fail(tf("回答失败：{err}", { err: reason(err) })),
    );
  };
  const submit = () => {
    const list = answers();
    if (list.some((answer) => answer.length === 0)) return fail(t("请先回答全部问题。"));
    send(list);
  };
  const pick = (index: number, label: string, multi: boolean) => {
    const next = picked.slice();
    const has = next[index].includes(label);
    next[index] = multi ? (has ? next[index].filter((one) => one !== label) : [...next[index], label]) : has ? [] : [label];
    setPicked(next);
  };
  return (
    <div class="ask">
      {props.title && <div class="at">{props.title}</div>}
      {questions.map((question, index) => (
        <div key={index} class="qs">
          {question.header && question.header !== question.text && <div class="qh">{question.header}</div>}
          <div class="qt">{question.text}</div>
          <div class="qo">
            {question.options.map((option) => {
              const on = picked[index].includes(option.label);
              return (
                <button
                  key={option.label}
                  class={`opt ${on ? "on" : ""}`}
                  role={question.multi ? "checkbox" : "radio"}
                  aria-checked={on}
                  onClick={() => pick(index, option.label, question.multi)}
                >
                  <i class={question.multi ? "box" : "dotc"}>{on && question.multi && <Icon name="check" />}</i>
                  <span>
                    <b>{option.label}</b>
                    {option.detail && <small>{option.detail}</small>}
                  </span>
                </button>
              );
            })}
          </div>
          {question.other && (
            <input
              class="field"
              placeholder={t("其他")}
              value={other[index]}
              onInput={(event) => {
                const next = other.slice();
                next[index] = event.currentTarget.value;
                setOther(next);
              }}
              onKeyDown={(event) => event.key === "Enter" && !event.isComposing && submit()}
            />
          )}
        </div>
      ))}
      <div class="bs">
        <button class="btn pri" onClick={submit}>
          {t("提交|回答")}
        </button>
        <button class="btn" onClick={() => send(questions.map(() => []))}>
          {t("跳过")}
        </button>
      </div>
    </div>
  );
}

// ---------- 输入框 ----------

const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/** 一张图最大这么多（base64 以后还要大三分之一，一条消息不能太大） */
const IMAGE_MAX = 8 * 1024 * 1024;

export function readImage(file: File): Promise<Attached | null> {
  if (!IMAGE_TYPES.includes(file.type) || file.size > IMAGE_MAX) return Promise.resolve(null);
  return new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve({ mime: file.type, name: file.name, data: url.slice(url.indexOf(",") + 1), url });
    };
    reader.onerror = () => resolve(null);
    reader.readAsDataURL(file);
  });
}

/** 把选的、贴的、拖来的文件里的图读出来；不是图、太大的提示一句。 */
export async function readImages(files: Iterable<File>): Promise<Attached[]> {
  const list = Array.from(files);
  const read = await Promise.all(list.map(readImage));
  const images = read.filter((image): image is Attached => image != null);
  if (images.length < list.length) fail(t("仅支持 8 MB 以内的 PNG、JPEG、GIF、WebP 图片。"));
  return images;
}

export function Thumbs(props: { images: Attached[]; onRemove: (index: number) => void }) {
  if (props.images.length === 0) return null;
  return (
    <div class="thumbs">
      {props.images.map((image, index) => (
        <span key={index} class="pic" title={image.name}>
          <img src={image.url} alt={image.name} />
          <button title={t("移除")} onClick={() => props.onRemove(index)}>
            <Icon name="x" />
          </button>
        </span>
      ))}
    </div>
  );
}

/** 各会话没发的草稿（切走再回来还在；页面开着时有效）。 */
const drafts = new Map<string, { text: string; images: Attached[] }>();

function keepDraft(session: string, change: Partial<{ text: string; images: Attached[] }>): void {
  const next = { text: "", images: [] as Attached[], ...drafts.get(session), ...change };
  if (!next.text && next.images.length === 0) drafts.delete(session);
  else drafts.set(session, next);
}

function Composer(props: {
  session: string;
  cwd: string;
  chat: Chat;
  info: ChatInfo;
  ask: AskView | null;
  draft: { text: string; images: Attached[] } | null;
  onDraftTaken: () => void;
  onSent: (text: string) => void;
  /** 主机收下了（批注这时才删） */
  onDelivered: () => void;
  /** 没发出去（批注的关联放回） */
  onFailed: () => void;
  /** 填进来的批注有几条（「来自 N 条批注」） */
  noted: number;
}) {
  const { session, info, ask } = props;
  // 草稿按会话留着（同电脑版）：切走再回来还在
  const [text, setTextNow] = useState(() => drafts.get(session)?.text ?? "");
  const [images, setImagesNow] = useState<Attached[]>(() => drafts.get(session)?.images ?? []);
  const setText = (next: string | ((now: string) => string)) =>
    setTextNow((now) => {
      const value = typeof next === "function" ? next(now) : next;
      keepDraft(session, { text: value });
      return value;
    });
  const setImages = (next: Attached[] | ((now: Attached[]) => Attached[])) =>
    setImagesNow((now) => {
      const value = typeof next === "function" ? next(now) : next;
      keepDraft(session, { images: value });
      return value;
    });
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);

  // 撤回的那句放回来
  useEffect(() => {
    if (!props.draft) return;
    setText((now) => (now.trim() ? `${props.draft!.text}\n${now}` : props.draft!.text));
    setImages((now) => [...props.draft!.images, ...now]);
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
    if (ask?.kind.kind === "compact") return t("输入消息，排队发送");
    if (live) return info.steer ? t("输入消息，加入这一轮") : t("输入消息，排队发送");
    if (info.slept) return t("已休眠 · 发送消息即恢复");
    return info.commands.some((command) => command.skill) ? t("输入消息 · @ 文件 · $ 技能 · / 命令") : t("输入消息 · @ 文件 · / 命令");
  })();

  const [caret, setCaret] = useState(0);
  const menu = useTokenMenu(text, caret, info.commands, props.cwd);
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

  const sending = useRef(false);
  const send = () => {
    const said = text.trim();
    if ((!said && images.length === 0) || sending.current) return;
    if (denies && ask) {
      const deny = (ask.kind as { deny: ChoiceView }).deny;
      void choose(session, ask.id, deny, said);
      setText("");
      return;
    }
    const sent = images;
    sending.current = true;
    props.onSent(said);
    setText("");
    setImages([]);
    call("chat.send", {
      id: session,
      text: said,
      images: sent.map(({ mime, data, name }) => ({ mime, data, name })),
    })
      .then(() => props.onDelivered())
      .catch((err) => {
        props.chat.set_pending(undefined);
        props.onFailed();
        // 放回去：等着的时候又写的字接在后面
        setText((now) => (now.trim() ? `${said}\n${now}` : said));
        setImages((now) => [...sent, ...now]);
        setNotice(tf("发送失败：{err}", { err: reason(err) }));
      })
      .finally(() => (sending.current = false));
  };
  const [notice, setNotice] = useState("");

  const add = async (list: Iterable<File>) => {
    const more = await readImages(list);
    if (more.length > 0) setImages((now) => [...now, ...more]);
  };

  const settings = JSON.parse(props.chat.settings()) as ChatSettings;
  const has = text.trim() !== "" || images.length > 0;
  const stopping = info.busy && !has;
  const compact = info.commands.some((command) => command.name === "compact" && !command.skill);
  return (
    <div class="cdock">
      {notice && (
        <div class="cnote">
          <Icon name="alert" />
          <span>{notice}</span>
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
          if (event.dataTransfer?.files.length) void add(event.dataTransfer.files);
        }}
      >
        {menu.menu && <TokenMenuView menu={menu.menu} onHover={menu.hover} onPick={take} />}
        <Thumbs images={images} onRemove={(index) => setImages(images.filter((_, at) => at !== index))} />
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
              void add(pasted);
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
            accept={IMAGE_TYPES.join(",")}
            multiple
            hidden
            onChange={(event) => {
              if (event.currentTarget.files) void add(event.currentTarget.files);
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
          <ContextChip used={info.context_used} max={info.context_max} compact={compact} onCompact={() => void call("chat.send", { id: session, text: "/compact", images: [] }).catch((err) => setNotice(tf("发送失败：{err}", { err: reason(err) })))} />
          <ModeChip modes={settings.modes} mode={settings.mode} onPick={(id) => set(session, { mode: id })} />
          <ModelChip settings={settings} name={info.model} busy={live} onPick={(change) => set(session, change)} />
          {stopping ? (
            <button class="send stop" title={t("停止")} onClick={() => void attempt(() => call("chat.cancel", { id: session }))}>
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
        </div>
      </div>
    </div>
  );
}

function set(session: string, change: object): void {
  void call("chat.set", { id: session, ...change }).catch((err) =>
    fail(tf("更换失败：{err}", { err: reason(err) })),
  );
}

/** 输入框下面的模式（权限）：能切的有两种以上才有。 */
