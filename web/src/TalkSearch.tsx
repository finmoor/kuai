// 搜索对话（同电脑版）：在这台主机的全部对话里找，归档了的、不是在 Kuai 里开的都在内。搜到的一个对话一张卡片，
// 点一处就打开它、停在那里。一页页往下搜、画什么由核心定（fr_front::talks）；这里管问主机、键盘和滚动。
//
// 看完一个回来还是原样：搜着的这一份、滚到哪、选着哪一处都留在这个文件里。离开了就不接着搜，回来再接。

import { effect, signal } from "@preact/signals";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { Chip, fullWhen, resumeBy, resuming, shortWhen } from "./Archive";
import { ChatPane } from "./Chat";
import { Disconnected, type Stream } from "./conn";
import { TalkSearch } from "./core/fr_web";
import { Back, groupName } from "./Head";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { RunnerTag, type RunnerMark } from "./Runner";
import { ProgramIcon } from "./Shell";
import { connection, core, generation, go, hostName, keyed, route, tick, type SessionGroup } from "./state";
import { showTalk } from "./termPrefs";
import { autofocus, reason } from "./ui";
import "./palette.css";
import "./talkSearch.css";

/** 核心给的（`TalkPage`）。 */
interface Page {
  programs: { id: string; name: string; icon: string; icon_color: string; on: boolean; blocked: string }[];
  cards: Card[];
  failed: string[];
  end: string;
  busy: boolean;
  more: boolean;
}

interface Card {
  /** 「程序/会话号」 */
  key: string;
  icon: string;
  icon_color: string;
  program: string;
  title: string;
  runner: RunnerMark | null;
  tag: string;
  tag_tip: string;
  kind: SessionGroup["kind"];
  place: string;
  dir: string;
  updated: number;
  hits: Hit[];
  /** 除了给出来的还有几处 */
  more: number;
  open: Spot;
}

interface Hit {
  item: string;
  parts: { text: string; hit: boolean }[];
}

type Spot = { kind: "session" | "archive"; id: string } | { kind: "run"; task: string; id: string } | { kind: "outside" };

const NONE: Page = { programs: [], cards: [], failed: [], end: "", busy: false, more: false };

/** 一个对话先列几处（同 `fr_front::talks::SHOWN`） */
const SHOWN = 3;
/** 一次要几个对话（同 `fr_front::talks::PAGE`） */
const PAGE = 20;
/** 停下多久开始搜（毫秒） */
const PAUSE = 250;

// ---------- 搜着的这一份 ----------

let book: TalkSearch | null = null;
const search = () => (book ??= new TalkSearch());
/** 手上的变了 */
const turned = signal(0);
let asking: Stream | null = null;
/** 第几次连上时搜的 */
let round = 0;
/** 看着这一页 */
let shown = false;
/** 要够几个对话 */
let want = PAGE;
let scrolled = 0;
/** 全部列出来的卡片 */
const unfolded = signal<ReadonlySet<string>>(new Set());
/** 选着的那一处：「卡片|第几处」；没动过的是头一处 */
const cursor = signal<string | null>(null);

/** 接着搜，直到够 `want` 个对话、搜完，或者离开了这一页。 */
function pump(): void {
  const conn = connection();
  if (!conn || asking || !shown) return;
  const next = search().next(want);
  if (!next) return;
  const { turn, ask } = JSON.parse(next) as { turn: number; ask: object };
  const stream = conn.stream("session.search", ask, () => {});
  asking = stream;
  void stream.done
    .then(
      ({ head }) => search().came(turn, JSON.stringify(head.result)),
      (err) => {
        if (asking !== stream) return;
        // 断了的不算没搜成：连上以后接着
        if (err instanceof Disconnected) search().pause();
        else search().broke(turn, reason(err));
      },
    )
    .then(() => {
      if (asking !== stream) return;
      asking = null;
      turned.value += 1;
      pump();
    });
  turned.value += 1;
}

/** 正问着的不要了。 */
function halt(): void {
  search().pause();
  asking?.cancel();
  asking = null;
}

/** 搜 `query`，只搜程序 `program`。和搜着的一样就接着。 */
function find(query: string, program: string): void {
  if (search().set(query, program)) {
    asking?.cancel();
    asking = null;
    want = PAGE;
    scrolled = 0;
    unfolded.value = new Set();
    cursor.value = null;
    turned.value += 1;
  }
  pump();
}

const searchUrl = (query: string, program: string): string => {
  const ask = new URLSearchParams();
  if (query) ask.set("q", query);
  if (program) ask.set("p", program);
  return ask.size > 0 ? `/search?${ask}` : "/search";
};

/** 左栏的「搜索对话」：回到上次搜的。 */
export const lastSearch = (): string => (book ? searchUrl(book.query(), book.program()) : "/search");

/** 看对话 `key`（`程序/会话号`）的网址：它现在在 `spot`。`find`：在里面接着搜什么，先停在 `item` 那一条。 */
function talkUrl(key: string, spot: Spot, find?: string, item?: string): string {
  const ask = find ? `?${new URLSearchParams({ find, ...(item ? { item } : {}) })}` : "";
  if (spot.kind === "session") return `/s/${encodeURIComponent(spot.id)}${ask}`;
  if (spot.kind === "archive") return `/archive/${encodeURIComponent(spot.id)}${ask}`;
  if (spot.kind === "run") return `/tasks/${encodeURIComponent(spot.task)}/${encodeURIComponent(spot.id)}${ask}`;
  const at = key.indexOf("/");
  return `/search/${encodeURIComponent(key.slice(0, at))}/${encodeURIComponent(key.slice(at + 1))}${ask}`;
}

// 从搜索结果来的（后退、刷新回到那一处的也是）：显示对话，不是终端
effect(() => {
  const at = route.value;
  if (!("find" in at) || !at.find) return;
  if (at.page === "session") showTalk(at.id);
  if (at.page === "archive" && at.id) showTalk(`archive:${at.id}`);
  if (at.page === "tasks" && at.run) showTalk(`run:${at.run}`);
});

// ---------- 搜索页 ----------

export function SearchPage(props: { q: string; p: string }) {
  const list = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [text, setText] = useState(props.q);
  // 网址是准的：刷新、后退回来照它搜
  useEffect(() => {
    shown = true;
    find(props.q, props.p);
    if (text.trim() === props.q) return;
    // 不是在框里输入的（「快速打开」来的）
    setText(props.q);
    autofocus(input.current);
  }, [props.q, props.p]);
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
    if (list.current) list.current.scrollTop = scrolled;
    return () => {
      shown = false;
      window.clearTimeout(typing.current);
      scrolled = list.current?.scrollTop ?? 0;
      halt();
    };
  }, []);
  const host = core();
  const page = useMemo(() => (host ? (JSON.parse(search().page(host)) as Page) : NONE), [host, turned.value, tick.value, lang.value]);
  // 重连了：有没搜成的从头再搜，没有的接着搜
  useEffect(() => {
    if (round !== generation.value && page.failed.length > 0) search().again();
    round = generation.value;
    pump();
  }, [generation.value]);
  /** 列表不满、快到底了：再要一些 */
  const fill = () => {
    const el = list.current;
    if (!el || !page.more || el.scrollHeight - el.scrollTop - el.clientHeight > 400) return;
    want = page.cards.length + PAGE;
    pump();
  };
  useEffect(fill, [page]);

  const typing = useRef(0);
  const submit = (words: string) => {
    window.clearTimeout(typing.current);
    typing.current = 0;
    const at = route.peek();
    go(searchUrl(words.trim(), at.page === "search" ? at.p : ""), true);
  };
  const type = (words: string, wait: number) => {
    setText(words);
    window.clearTimeout(typing.current);
    typing.current = window.setTimeout(() => submit(words), wait);
  };

  const listed = (card: Card) => (unfolded.value.has(card.key) ? card.hits : card.hits.slice(0, SHOWN));
  const picks = page.cards.flatMap((card) => listed(card).map((hit, nth) => ({ id: `${card.key}|${nth}`, card, hit })));
  const at = Math.max(0, picks.findIndex((one) => one.id === cursor.value));
  // 用方向键选着的滚进视野
  useEffect(() => {
    if (cursor.value) list.current?.querySelector(".tks-hit.on")?.scrollIntoView({ block: "nearest" });
  }, [cursor.value]);
  const show = (card: Card, item: string) => {
    // 回来时还选着这一处
    cursor.value = picks.find((one) => one.card === card && one.hit.item === item)?.id ?? cursor.value;
    if (card.open.kind === "outside") keep(card);
    go(talkUrl(card.key, card.open, search().query(), item));
  };
  const key = (event: KeyboardEvent) => {
    if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const next = event.key === "ArrowDown" ? Math.min(at + 1, picks.length - 1) : Math.max(at - 1, 0);
      cursor.value = picks[cursor.value ? next : event.key === "ArrowDown" ? Math.min(1, picks.length - 1) : 0]?.id ?? null;
    } else if (event.key === "Enter") {
      if (event.target !== input.current) return;
      // 刚输入、还没搜的：先搜
      if (typing.current) submit(text);
      else if (picks[at]) show(picks[at].card, picks[at].hit.item);
    } else if (event.key === "Escape") {
      if (text) type("", 0);
      else go("/");
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };
  const retry = () => {
    search().again();
    turned.value += 1;
    pump();
  };
  return (
    <div class="arcp tks" onKeyDown={key}>
      <div class="arcp-head">
        <Back to="/" />
        <div class="arcp-tt">
          <b>{t("搜索对话")}</b>
          <span>{tf("{host} 上的全部对话，包括已归档的", { host: hostName() })}</span>
        </div>
      </div>
      <div class="tks-bar">
        <label class="cpal-in">
          <Icon name="search" />
          <input
            ref={input}
            value={text}
            placeholder={t("搜索对话内容")}
            spellcheck={false}
            onInput={(event) => {
              // 输入法还没选定的字先不搜
              if (event.isComposing) setText(event.currentTarget.value);
              else type(event.currentTarget.value, PAUSE);
            }}
            onCompositionEnd={(event) => type(event.currentTarget.value, PAUSE)}
          />
          {text && (
            <button
              class="arcp-clr"
              title={t("清除")}
              onClick={() => {
                type("", 0);
                input.current?.focus();
              }}
            >
              <Icon name="x" />
            </button>
          )}
        </label>
        {page.programs.length > 0 && (
          <div class="cpal-scopes">
            {page.programs.map((one) => (
              <button
                key={one.id}
                class={one.on ? "on" : ""}
                aria-pressed={one.on}
                disabled={!!one.blocked}
                title={one.blocked || undefined}
                onClick={() => {
                  go(searchUrl(text.trim(), one.id), true);
                  input.current?.focus();
                }}
              >
                {one.id && <ProgramIcon icon={one.icon} color={one.icon_color} />}
                {one.name}
              </button>
            ))}
          </div>
        )}
      </div>
      {page.failed.map((line, nth) => (
        <div key={line} class="nrow warn tks-bad">
          <Icon name="alert" />
          <div class="nt2">{line}</div>
          {nth === 0 && (
            <button class="btn bsm" onClick={retry}>
              {t("重试")}
            </button>
          )}
        </div>
      ))}
      <div class="arcp-list" ref={list} onScroll={fill}>
        {page.cards.map((card) => (
          <CardView
            key={card.key}
            card={card}
            hits={listed(card)}
            on={picks[at]?.card === card ? picks[at].hit : null}
            onOpen={(item) => show(card, item)}
            onMore={() => {
              // 列出来的都列了：到对话里接着找
              if (unfolded.value.has(card.key) || card.hits.length <= SHOWN) show(card, card.hits[card.hits.length - 1].item);
              else unfolded.value = new Set([...unfolded.value, card.key]);
            }}
          />
        ))}
        {page.end && (
          <div class={page.cards.length > 0 || page.busy ? "tks-end" : "arcp-none"}>
            {page.busy && <i class="spin sm" />}
            {page.end}
          </div>
        )}
      </div>
    </div>
  );
}

function CardView(props: { card: Card; hits: Hit[]; on: Hit | null; onOpen: (item: string) => void; onMore: () => void }) {
  const { card, hits } = props;
  const more = card.hits.length - hits.length + card.more;
  return (
    <div class="arc-card">
      <div class="arc-gh" onClick={() => props.onOpen(card.hits[0]?.item ?? "")}>
        <ProgramIcon icon={card.icon} color={card.icon_color} />
        <span class="arc-gn" title={card.title}>
          {card.title}
        </span>
        {card.runner && <RunnerTag runner={card.runner} />}
        {card.tag && (
          <span class="ptag" title={card.tag_tip || undefined}>
            {card.tag}
          </span>
        )}
        <span class="tks-place" title={card.kind === "scratch" ? undefined : card.dir}>
          <Chip group={{ kind: card.kind, name: card.place }} />
          <span>{groupName({ kind: card.kind, name: card.place })}</span>
        </span>
        <span class="arc-gc" title={fullWhen(card.updated)}>
          {shortWhen(card.updated)}
        </span>
      </div>
      {hits.map((hit) => (
        <button key={hit.item} class={`tks-hit ${hit === props.on ? "on" : ""}`} onClick={() => props.onOpen(hit.item)}>
          <span>{hit.parts.map((part, nth) => (part.hit ? <mark key={nth}>{part.text}</mark> : part.text))}</span>
        </button>
      ))}
      {more > 0 && (
        <button class="tks-more" onClick={props.onMore}>
          {tf("另有 {n} 处", { n: more })}
        </button>
      )}
    </div>
  );
}

// ---------- 外部对话 ----------

/** 打开一个外部对话时记下的，刷新以后照它画：`talk` 是核心给的 `Outside`，其余是卡片上写的。 */
interface Kept {
  talk: { ref: unknown; program: string; conversation: string; cwd: string; title: string; updated: number; start?: object };
  icon: string;
  icon_color: string;
  program: string;
  dir: string;
}

const KEPT = (key: string) => keyed(`kuai.talk:${key}`);

function keep(card: Card): void {
  const talk = search().outside(card.key);
  if (!talk) return;
  const kept: Kept = { talk: JSON.parse(talk) as Kept["talk"], icon: card.icon, icon_color: card.icon_color, program: card.program, dir: card.dir };
  sessionStorage.setItem(KEPT(card.key), JSON.stringify(kept));
}

function kept(key: string): Kept | null {
  try {
    return JSON.parse(sessionStorage.getItem(KEPT(key)) ?? "null") as Kept | null;
  } catch {
    return null;
  }
}

/** 一个不是在 Kuai 里开的对话：只看，能接着它开一个会话。 */
export function OutsidePage(props: { talk: string; find?: string; item?: string }) {
  const { talk, find, item } = props;
  const now = useMemo(() => kept(talk), [talk]);
  // 已经接着它开了会话（归档了）的：看那个
  const open = now && core()?.talk_open(now.talk.program, now.talk.conversation);
  const spot: Spot = open ? (JSON.parse(open) as Spot) : { kind: "outside" };
  const moved = !now ? "/search" : spot.kind === "outside" ? "" : talkUrl(talk, spot, find, item);
  useEffect(() => {
    if (moved) go(moved, true);
  }, [moved]);
  if (!now || moved) return <div class="empty" />;
  const { title, updated, start, cwd } = now.talk;
  const detail = `· ${now.program} · ${now.dir} · ${fullWhen(updated)}`;
  return (
    <>
      <div class="hd arcv-hd">
        <Back to={lastSearch()} />
        <button class="arcv-back" onClick={() => go(lastSearch())}>
          {t("搜索对话")}
        </button>
        <span class="arcv-sl">/</span>
        <ProgramIcon icon={now.icon} color={now.icon_color} />
        <span class="arcv-tt" title={title}>
          {title}
        </span>
      </div>
      <div class="arcb">
        <Icon name="chat" />
        <span class="arcb-t">{t("外部对话")}</span>
        <span class="arcb-d" title={detail}>
          {detail}
        </span>
        <button
          class="btn bsm pri"
          disabled={!start || resuming.value}
          title={start ? t("在原目录新建会话并继续对话") : t("此对话无法继续")}
          onClick={() => void resumeBy((keys, cols, rows) => core()!.continue_outside(JSON.stringify(now.talk), keys, cols, rows))}
        >
          {resuming.value && <i class="spin sm" />}
          {t("继续对话")}
        </button>
      </div>
      <div class="chatcol">
        <ChatPane
          source={{ kind: "outside", talk, ref: now.talk.ref, agent: JSON.stringify(now.talk.program), cwd }}
          found={find ? { word: find, item: item ?? "" } : undefined}
          onFound={() => go(talkUrl(talk, { kind: "outside" }), true)}
        />
      </div>
    </>
  );
}
