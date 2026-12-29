// 在此对话中搜索（同电脑版）：对话上方一条查找栏，Ctrl+F 或从「搜索对话」来的打开，输入就找，Enter 下一处、
// Shift+Enter 上一处，Esc 关掉。一共几处、停在哪一处由核心算（fr_front::find）；这里管三件事：更早的问主机
// （`chat.find`），把停的那一处读出来、展开、滚过去，把匹配的字标出来。

import type { RefObject } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import type { ChatRow } from "./chat-types";
import { Finder, type Chat } from "./core/fr_web";
import { markRanges } from "./GitFind";
import { Icon } from "./icons";
import { t } from "./i18n";
import { connection, generation, narrow } from "./state";
import { reason } from "./ui";

/** 核心给的（`FindLook`）。 */
interface Look {
  count: string;
  busy: boolean;
  failed: string;
  any: boolean;
  /** 停在哪一条、那一条一共 `of` 处里的第几处（从 0 起） */
  item: string;
  nth: number;
  of: number;
  /** 停的那一处还没读到 */
  reach: boolean;
  turn: number;
}

/** 为了停的那一处往前读时，一次读几条 */
const REACH = 500;
/** 滚过去的那一处离上下边至少这么远（像素） */
const EDGE = 48;

const lookOf = (finder: Finder) => JSON.parse(finder.look()) as Look;

/** 视野里的头一条；下面没有了是最后一条。 */
function firstShown(box: HTMLElement | null): string {
  if (!box) return "";
  const top = box.getBoundingClientRect().top;
  const all = [...box.querySelectorAll<HTMLElement>("[data-item]")];
  return (all.find((one) => one.getBoundingClientRect().bottom > top) ?? all[all.length - 1])?.dataset.item ?? "";
}

const BLOCK = "p,li,td,th,pre,h1,h2,h3,h4,h5,h6,blockquote,div";

/** 一条画出来的字，和各段字从第几个字起。按钮上的不算；段和段之间隔开，不会跨着两段对上。 */
function drawn(root: Element): { text: string; nodes: [Text, number][] } {
  const nodes: [Text, number][] = [];
  let text = "";
  let last: Element | null | undefined;
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walk.nextNode() as Text | null; node; node = walk.nextNode() as Text | null) {
    const parent = node.parentElement;
    if (!parent || parent.closest("button")) continue;
    const block = parent.closest(BLOCK);
    if (last !== undefined && block !== last) text += "\n";
    last = block;
    nodes.push([node, text.length]);
    text += node.data;
  }
  return { text, nodes };
}

/** 一条里匹配的各处。 */
function rangesIn(root: Element, finder: Finder): Range[] {
  const { text, nodes } = drawn(root);
  const flat = finder.marks(text);
  const out: Range[] = [];
  let i = 0;
  const seek = (at: number) => {
    while (i + 1 < nodes.length && nodes[i + 1][1] <= at) i += 1;
    return nodes[i];
  };
  for (let n = 0; n + 1 < flat.length; n += 2) {
    const range = document.createRange();
    const [head, from] = seek(flat[n]);
    range.setStart(head, flat[n] - from);
    const [tail, to] = seek(flat[n + 1] - 1);
    range.setEnd(tail, flat[n + 1] - to);
    out.push(range);
  }
  return out;
}

/** 停的是这一条 `of` 处里的第 `nth` 处，画出来的有 `count` 处（网址、标记里的不画）：是画出来的哪一处。 */
const nearest = (nth: number, of: number, count: number) => (of === count ? nth : Math.min(count - 1, Math.floor((nth * count) / Math.max(of, 1))));

/** 把 `rect` 滚到中间；已经在视野里的不动。横着滚的框（代码块、表格）里的一起滚出来。 */
function reveal(box: HTMLElement, rect: DOMRect, inside: Element): void {
  for (let el: Element | null = inside; el && el !== box; el = el.parentElement) {
    if (el.scrollWidth <= el.clientWidth) continue;
    const view = el.getBoundingClientRect();
    if (rect.left < view.left || rect.right > view.right) el.scrollLeft += rect.left - view.left - el.clientWidth / 3;
  }
  const view = box.getBoundingClientRect();
  if (rect.top >= view.top + EDGE && rect.bottom <= view.bottom - EDGE) return;
  box.scrollTop += rect.top - view.top - (box.clientHeight - rect.height) / 2;
}

export function ChatFind(props: {
  chat: Chat;
  /** 对话变一次加一 */
  version: number;
  /** `chat` 还能不能碰 */
  alive: () => boolean;
  rows: ChatRow[];
  /** 滚动的那一块 */
  box: RefObject<HTMLDivElement | null>;
  /** 指哪个对话，带给 `chat.find` */
  of: object;
  /** 一开始搜什么、停在哪一条（从「搜索对话」来的） */
  word: string;
  item: string;
  /** 又按了一次 Ctrl+F */
  turn: number;
  /** 哪些行展开着 */
  open: Set<string>;
  unfold: (key: string) => void;
  /** 往前读 `limit` 条；没读成是 false */
  older: (limit: number) => Promise<boolean>;
  /** 要滚走了：不再跟着最后一行 */
  onJump: () => void;
  onClose: () => void;
}) {
  const finder = useMemo(() => new Finder(props.word, props.item), []);
  const [word, setWord] = useState(props.word);
  const [look, setLook] = useState(() => lookOf(finder));
  const input = useRef<HTMLInputElement>(null);
  const now = useRef({ props, look });
  now.current = { props, look };
  const gone = useRef(false);
  const counting = useRef(0);
  const painting = useRef(0);
  const marks = useRef({});

  const count = () => {
    window.clearTimeout(counting.current);
    counting.current = 0;
    const { chat, alive, box, of } = now.current.props;
    if (gone.current || !alive()) return;
    finder.sync(chat, firstShown(box.current));
    const conn = connection();
    const next = conn ? finder.next() : undefined;
    if (conn && next) {
      const { turn, query, before } = JSON.parse(next) as { turn: number; query: string; before: number };
      conn
        .call("chat.find", { ...of, query, before })
        .then(
          (found) => gone.current || finder.came(turn, JSON.stringify(found)),
          (err) => gone.current || finder.broke(turn, reason(err)),
        )
        .then(count);
    }
    setLook(lookOf(finder));
  };
  /** 过一会儿重新数；已经排着的不重排（对话一直在变时也轮得到）。 */
  const soon = () => {
    if (!counting.current) counting.current = window.setTimeout(count, 80);
  };

  /** 更早的一页页读，读到停的那一处为止；没读成的不再试，再停一次才试。 */
  const reaching = useRef(false);
  const failed = useRef(-1);
  const reach = async () => {
    if (reaching.current) return;
    reaching.current = true;
    for (;;) {
      const { reach, turn } = lookOf(finder);
      if (!reach || failed.current === turn) break;
      const { chat, older, alive, box } = now.current.props;
      const first = chat.first();
      const read = await older(REACH);
      if (gone.current || !alive()) return;
      if (!read || chat.first() === first) failed.current = turn;
      finder.sync(chat, firstShown(box.current));
    }
    reaching.current = false;
    // 读到的画出来以后（`version` 变）再过去
    setLook(lookOf(finder));
  };

  /** 标出匹配的字；停的那一处换了就过去：没读到的先读，在收起的过程里的先展开。 */
  const jumped = useRef(-1);
  const paint = () => {
    painting.current = 0;
    const { look } = now.current;
    const { box, rows, open, alive, onJump, unfold } = now.current.props;
    const view = box.current;
    if (gone.current || !alive() || !view) return;
    const shown = new Map<string, HTMLElement>();
    for (const one of view.querySelectorAll<HTMLElement>("[data-item]")) shown.set(one.dataset.item!, one);
    const all: Range[] = [];
    let at: Range | undefined;
    for (const item of finder.items()) {
      const el = shown.get(item);
      if (!el) continue;
      const ranges = rangesIn(el, finder);
      if (item === look.item && ranges.length > 0) [at] = ranges.splice(nearest(look.nth, look.of, ranges.length), 1);
      all.push(...ranges);
    }
    markRanges(marks.current, all, at ? [at] : []);
    if (!look.item || jumped.current === look.turn) return;
    if (look.reach) return void reach();
    const el = shown.get(look.item);
    if (!el) {
      // 刚读到的还没画；在收起的过程里的先展开。画出来以后会再来
      const fold = rows.find((row) => (row.kind === "fold" || row.kind === "run") && row.steps.some((step) => step.kind === "say" && step.key === look.item));
      const fresh = fold?.kind === "fold" && fold.fresh;
      if (fold && open.has(fold.key) === fresh) {
        onJump();
        unfold(fold.key);
      }
      return;
    }
    jumped.current = look.turn;
    onJump();
    reveal(view, (at ?? el).getBoundingClientRect(), at?.startContainer.parentElement ?? el);
  };

  useEffect(() => {
    count();
    return () => {
      gone.current = true;
      window.clearTimeout(counting.current);
      window.clearTimeout(painting.current);
      markRanges(marks.current, [], []);
      finder.free();
    };
  }, []);
  useEffect(soon, [props.version]);
  // 重连了：没问成的再问
  useEffect(() => {
    finder.again();
    soon();
  }, [generation.value]);
  useEffect(() => {
    if (!painting.current) painting.current = window.setTimeout(paint, 30);
  }, [look, props.version, props.open]);
  // 打开、又按一次：光标进去、选中。从搜索结果来的，手机上不弹键盘
  useEffect(() => {
    if (props.turn === 0 && narrow.value) return;
    input.current?.focus();
    input.current?.select();
  }, [props.turn]);

  const typing = useRef(0);
  const type = (text: string, wait: number) => {
    setWord(text);
    window.clearTimeout(typing.current);
    typing.current = window.setTimeout(() => {
      typing.current = 0;
      if (gone.current) return;
      finder.set(text);
      count();
    }, wait);
  };
  const step = (by: 1 | -1) => {
    // 刚输入、还没开始找的：先找
    if (typing.current) return type(word, 0);
    finder.step(by);
    setLook(lookOf(finder));
  };
  const busy = look.busy || (look.reach && failed.current !== look.turn);
  return (
    <div class="dfind cfind">
      <label class="f">
        <Icon name="search" />
        <input
          ref={input}
          type="text"
          placeholder={t("在此对话中搜索")}
          value={word}
          spellcheck={false}
          onInput={(event) => {
            // 输入法还没选定的字先不找
            if (event.isComposing) setWord(event.currentTarget.value);
            else type(event.currentTarget.value, 150);
          }}
          onCompositionEnd={(event) => type(event.currentTarget.value, 0)}
          onKeyDown={(event) => {
            if (event.isComposing) return;
            if (event.key === "Enter") step(event.shiftKey ? -1 : 1);
            else if (event.key === "Escape") props.onClose();
            else return;
            event.preventDefault();
            event.stopPropagation();
          }}
        />
      </label>
      <span class="cnt">{look.count}</span>
      <button class="ib" title={t("上一处（Shift+Enter）")} disabled={!look.any} onClick={() => step(-1)}>
        <Icon name="up" />
      </button>
      <button class="ib" title={t("下一处（Enter）")} disabled={!look.any} onClick={() => step(1)}>
        <Icon name="dn" />
      </button>
      {busy && <i class="spin sm" />}
      {look.failed && (
        <>
          <span class="cf-bad" title={look.failed}>
            {look.failed}
          </span>
          <button
            class="cf-lk"
            onClick={() => {
              finder.again();
              count();
            }}
          >
            {t("重试")}
          </button>
        </>
      )}
      <span class="scope" />
      <button class="ib" title={t("关闭（Esc）")} onClick={props.onClose}>
        <Icon name="x" />
      </button>
    </div>
  );
}
