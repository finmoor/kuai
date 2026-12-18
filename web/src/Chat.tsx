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
  CommandView,
  QuestionView,
} from "./chat-types";
import { FileRow, Markdown, Row, type RowActions } from "./ChatRows";
import { Chat, effort_name } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { askLinks, linkEvent } from "./chatLinks";
import { chatFill, removeNotes } from "./gitNotes";
import { call, can, connection, core, generation, handshake } from "./state";
import { attempt, autofocus, clock, confirm, fail, Item, Popup, reason } from "./ui";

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
          onSent={(text) => {
            if (noted.current) {
              removeNotes(noted.current.repo, noted.current.ids);
              noted.current = null;
            }
            chat.set_pending(text || undefined);
            stick.current = true;
            bump();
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

/** 输入框里光标前面正在写的 `@路径`。 */
function mention(text: string, caret: number): { start: number; query: string } | null {
  const hit = /(^|\s)@([^\s@]*)$/.exec(text.slice(0, caret));
  return hit ? { start: caret - hit[2].length - 1, query: hit[2] } : null;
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

function Composer(props: {
  session: string;
  cwd: string;
  chat: Chat;
  info: ChatInfo;
  ask: AskView | null;
  draft: { text: string; images: Attached[] } | null;
  onDraftTaken: () => void;
  onSent: (text: string) => void;
}) {
  const { session, info, ask } = props;
  const [text, setText] = useState("");
  const [images, setImages] = useState<Attached[]>([]);
  const [files, setFiles] = useState<string[] | null>(null);
  const [at, setAt] = useState(0);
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

  // 跟着内容长高，最多十行
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 220)}px`;
    el.style.overflowY = el.scrollHeight > 220 ? "auto" : "hidden";
  }, [text]);

  useEffect(() => area.current?.focus(), [session]);

  // 确认、计划在等回答时，写的字是拒绝的原因
  const denies =
    ask != null &&
    ((ask.kind.kind === "approve" && !ask.kind.custom && ask.kind.deny != null) ||
      (ask.kind.kind === "plan" && ask.kind.deny != null));
  const hint = denies
    ? t("输入原因并发送，即拒绝")
    : info.slept
      ? t("已休眠 · 发送消息即恢复")
      : info.busy && !info.steer
        ? t("输入消息，排队发送")
        : t("输入消息，@ 引用文件，/ 使用命令");

  // `/` 开头、还没写空格：列命令
  const slash = /^\/(\S*)$/.exec(text);
  const commands = useMemo<CommandView[]>(() => {
    if (!slash) return [];
    const query = slash[1].toLowerCase();
    return info.commands.filter((command) => command.name.toLowerCase().includes(query)).slice(0, 30);
  }, [text, info.commands]);

  // `@`：找文件
  const caret = area.current?.selectionStart ?? text.length;
  const found = slash ? null : mention(text, caret);
  useEffect(() => {
    if (!found) {
      setFiles(null);
      return;
    }
    let gone = false;
    const timer = window.setTimeout(() => {
      void call<{ paths: string[] }>("chat.files", { cwd: props.cwd, query: found.query, limit: 20 }).then(
        (list) => !gone && setFiles(list.paths),
        () => !gone && setFiles([]),
      );
    }, 120);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [found?.query, found?.start, props.cwd]);

  const menu: { label: string; note: string; take: () => void }[] = slash
    ? commands.map((command) => ({
        label: `/${command.name}`,
        note: command.detail,
        take: () => setText(`/${command.name} `),
      }))
    : found && files
      ? files.map((path) => ({
          label: path,
          note: "",
          take: () => {
            const next = `${text.slice(0, found.start)}@${path} ${text.slice(caret)}`;
            setText(next);
            setFiles(null);
          },
        }))
      : [];
  useEffect(() => setAt(0), [menu.length, slash?.[1], found?.query]);

  const send = () => {
    const said = text.trim();
    if (!said && images.length === 0) return;
    if (denies && ask) {
      const deny = (ask.kind as { deny: ChoiceView }).deny;
      void choose(session, ask.id, deny, said);
      setText("");
      return;
    }
    const sent = images;
    props.onSent(said);
    setText("");
    setImages([]);
    call("chat.send", {
      id: session,
      text: said,
      images: sent.map(({ mime, data, name }) => ({ mime, data, name })),
    }).catch((err) => {
      props.chat.set_pending(undefined);
      setText(said);
      setImages(sent);
      fail(tf("发送失败：{err}", { err: reason(err) }));
    });
  };

  const add = async (list: Iterable<File>) => {
    const more = await readImages(list);
    if (more.length > 0) setImages((now) => [...now, ...more]);
  };

  const stopping = info.busy && !text.trim() && images.length === 0;
  const percent = info.context_max > 0 ? Math.round((info.context_used / info.context_max) * 100) : null;
  return (
    <div
      class="comp"
      onDragOver={(event) => event.preventDefault()}
      onDrop={(event) => {
        event.preventDefault();
        if (event.dataTransfer?.files.length) void add(event.dataTransfer.files);
      }}
    >
      {menu.length > 0 && (
        <div class="pop up cmenu">
          {menu.map((item, index) => (
            <button
              key={item.label}
              class={`mi ${index === at ? "hv" : ""}`}
              onMouseEnter={() => setAt(index)}
              onMouseDown={(event) => {
                event.preventDefault();
                item.take();
              }}
            >
              <span class="mt mono">{item.label}</span>
              {item.note && <span class="r">{item.note}</span>}
            </button>
          ))}
        </div>
      )}
      <Thumbs images={images} onRemove={(index) => setImages(images.filter((_, at) => at !== index))} />
      <textarea
        ref={area}
        rows={1}
        value={text}
        placeholder={hint}
        onInput={(event) => setText(event.currentTarget.value)}
        onPaste={(event) => {
          const pasted = Array.from(event.clipboardData?.files ?? []);
          if (pasted.length > 0) {
            event.preventDefault();
            void add(pasted);
          }
        }}
        onKeyDown={(event) => {
          if (event.isComposing) return;
          if (menu.length > 0) {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              const step = event.key === "ArrowDown" ? 1 : -1;
              setAt((at + step + menu.length) % menu.length);
              return;
            }
            if (event.key === "Enter" || event.key === "Tab") {
              event.preventDefault();
              menu[at]?.take();
              return;
            }
            if (event.key === "Escape") {
              event.preventDefault();
              setFiles(null);
              if (slash) setText("");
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
        <button class="ib" title={t("添加图片")} onClick={() => picker.current?.click()}>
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
        <ModeButton session={session} chat={props.chat} info={info} />
        <span class="sp" />
        {percent != null && (
          <span
            class="ctx"
            title={tf("上下文 {used} / {max}", {
              used: info.context_used.toLocaleString(),
              max: info.context_max.toLocaleString(),
            })}
          >
            <i class="ring" style={{ "--p": `${Math.min(percent, 100)}%` }} />
            {percent}%
          </span>
        )}
        <ModelButton session={session} chat={props.chat} info={info} />
        {stopping ? (
          <button class="send stop" title={t("停止")} onClick={() => void attempt(() => call("chat.cancel", { id: session }))}>
            <Icon name="stop" />
          </button>
        ) : (
          <button
            class={`send ${text.trim() || images.length > 0 ? "on" : ""}`}
            title={denies ? t("拒绝并发送") : t("发送（Enter）")}
            disabled={!text.trim() && images.length === 0}
            onClick={send}
          >
            <Icon name="up" />
          </button>
        )}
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
function ModeButton(props: { session: string; chat: Chat; info: ChatInfo }) {
  const { info } = props;
  if (!info.mode) return null;
  return (
    <Popup
      align="left"
      up
      class="modes"
      button={(open, toggle) => (
        <button class={`chipb ${open ? "on" : ""}`} title={info.mode!.about} onClick={toggle}>
          <Icon name="shield" />
          {info.mode!.name}
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {(close) => {
        const settings = JSON.parse(props.chat.settings()) as ChatSettings;
        return (
          <>
            <h4>{t("模式")}</h4>
            {settings.modes.map((mode) => (
              <button
                key={mode.id}
                class="mi two"
                onClick={() => {
                  set(props.session, { mode: mode.id });
                  close();
                }}
              >
                <span class="mt">
                  <b>{mode.name}</b>
                  <small>{mode.about}</small>
                </span>
                {mode.id === settings.mode && <Icon name="check" class="tick" />}
              </button>
            ))}
          </>
        );
      }}
    </Popup>
  );
}

/** 模型、思考深度、速度。 */
function ModelButton(props: { session: string; chat: Chat; info: ChatInfo }) {
  const { info } = props;
  const label = [info.effort ? effort_name(info.effort) : "", info.tier].filter(Boolean).join(" · ");
  return (
    <Popup
      up
      class="models"
      button={(open, toggle) => (
        <button class={`mdl ${open ? "on" : ""}`} title={`${info.agent} · ${t("模型")}`} onClick={toggle}>
          {info.model}
          {label && <span>{label}</span>}
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {() => <ModelMenu session={props.session} chat={props.chat} />}
    </Popup>
  );
}

function ModelMenu(props: { session: string; chat: Chat }) {
  const [query, setQuery] = useState("");
  const settings = JSON.parse(props.chat.settings()) as ChatSettings;
  const wanted = query.trim().toLowerCase();
  const models = settings.models.filter(
    (model) => !wanted || model.name.toLowerCase().includes(wanted) || model.id.toLowerCase().includes(wanted),
  );
  return (
    <>
      {settings.models.length > 8 && (
        <input
          class="field srch"
          placeholder={t("搜索模型")}
          value={query}
          ref={autofocus}
          onInput={(event) => setQuery(event.currentTarget.value)}
        />
      )}
      {settings.models.length > 0 && <h4>{t("模型")}</h4>}
      <div class="mlist">
        {models.map((model) => (
          <Item
            key={model.id}
            text={model.name}
            note={model.detail}
            on={model.id === settings.model}
            onClick={() => set(props.session, { model: model.id })}
          />
        ))}
        {settings.models.length > 0 && models.length === 0 && <div class="none">{t("没有匹配的模型")}</div>}
      </div>
      {settings.efforts.length > 0 && (
        <>
          <h4>{t("思考深度")}</h4>
          <div class="chips">
            {settings.efforts.map((level) => (
              <button
                key={level}
                class={level === settings.effort ? "on" : ""}
                onClick={() => set(props.session, { effort: level })}
              >
                {effort_name(level)}
              </button>
            ))}
          </div>
        </>
      )}
      {settings.tiers.length > 0 && (
        <>
          <h4>{t("速度")}</h4>
          <div class="chips">
            {settings.tiers.map((tier) => (
              <button
                key={tier.id}
                class={tier.id === settings.tier ? "on" : ""}
                onClick={() => set(props.session, { tier: tier.id })}
              >
                {tier.name}
              </button>
            ))}
          </div>
        </>
      )}
    </>
  );
}
