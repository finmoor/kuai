// 「恢复会话」（同电脑版）：对话里输入 /resume 弹出来的，列这家程序以前的会话。一页页往下读、列什么由核心定
//（fr_front::past），这里管问主机、键盘和滚动。右边是选着的那个的末尾；手机上点一下进去看。
import { Fragment } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { fullWhen, pad, resumeBy, resuming, shortWhen } from "./Archive";
import { ChatPane } from "./Chat";
import type { Stream } from "./conn";
import { PastSearch } from "./core/fr_web";
import { Icon } from "./icons";
import { lang, t } from "./i18n";
import { connection, core, generation, go, narrow, see, sessionInfo, tick, type TermInfo } from "./state";
import { showTalk } from "./termPrefs";
import { Dialog, reason } from "./ui";
import "./past.css";

/** 核心给的（`PastPage`）。 */
interface Page {
  scopes: { scope: string; name: string; on: boolean }[];
  rows: Row[];
  failed: string;
  end: string;
  busy: boolean;
  more: boolean;
}

interface Row {
  /** 「程序/会话号」 */
  key: string;
  /** 这一天头一个：上面写的日子 */
  day: string;
  title: string;
  branch: string;
  dir: string;
  /** 不在这个会话的目录里：写上目录 */
  away: boolean;
  updated: number;
  tag: string;
  open: { kind: "session" | "archive"; id: string } | { kind: "run"; task: string; id: string } | { kind: "outside" };
}

interface Outside {
  ref: unknown;
  program: string;
  cwd: string;
  /** 不知道怎么起的没有 */
  start?: object;
}

const NONE: Page = { scopes: [], rows: [], failed: "", end: "", busy: true, more: false };
/** 一页读几个（同 `fr_front::past::PAGE`） */
const PAGE = 60;
/** 停在一个上面这么久才读它的对话（毫秒） */
const PEEK = 140;

/** 一行右边的时间：上面写着日子，昨天的也只写时分（同电脑版 past.rs 的 `when`）。 */
function when(secs: number): string {
  const at = new Date(secs * 1000);
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(at).setHours(0, 0, 0, 0)) / 86_400_000);
  if (days <= 1) return `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  const day = `${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
  return days <= 300 ? day : `${at.getFullYear()}-${day}`;
}

/** 在会话 `session` 里打的，`program` 是它的程序；`query`：命令后面带的字。 */
export function PastDialog(props: { session: string; program: string; cwd: string; query: string; onClose: () => void }) {
  const { session, onClose } = props;
  const info = sessionInfo(session) as (TermInfo & { talk?: { session?: string } }) | null;
  const finder = useMemo(() => new PastSearch(session, props.program, props.cwd, info?.talk?.session ?? "", props.query), []);
  const [text, setText] = useState(props.query);
  const [turned, setTurned] = useState(0);
  const [picked, setPicked] = useState("");
  /** 手机上：点进去看着选着的那个 */
  const [inside, setInside] = useState(false);
  /** 进去之前列表滚到哪 */
  const top = useRef(0);
  const asking = useRef<Stream | null>(null);
  const want = useRef(PAGE);
  const gone = useRef(false);
  const list = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const small = narrow.value;

  const redraw = () => setTurned((now) => now + 1);
  /** 接着读，直到够了、读完了 */
  const pump = () => {
    const conn = connection();
    if (!conn || asking.current || gone.current) return;
    const next = finder.next(want.current);
    if (!next) return;
    const { turn, ask } = JSON.parse(next) as { turn: number; ask: object };
    const stream = conn.stream("session.past", ask, () => {});
    asking.current = stream;
    stream.done
      .then(
        ({ head }) => asking.current === stream && finder.came(turn, JSON.stringify(head.result)),
        (err) => asking.current === stream && finder.broke(turn, reason(err)),
      )
      .then(() => {
        if (asking.current !== stream) return;
        asking.current = null;
        redraw();
        pump();
      });
    redraw();
  };
  /** 重新读：在问的不要了 */
  const drop = () => {
    asking.current?.cancel();
    asking.current = null;
  };
  useEffect(() => {
    if (!small) input.current?.focus();
    return () => {
      gone.current = true;
      drop();
      finder.free();
    };
  }, []);

  const host = core();
  const page = useMemo(
    () => (host && !gone.current ? (JSON.parse(finder.page(host, -new Date().getTimezoneOffset() * 60)) as Page) : NONE),
    [host, turned, tick.value, lang.value],
  );
  // 断了又连上：没读成的从头再读
  useEffect(() => {
    drop();
    if (page.failed || page.busy) finder.again();
    pump();
  }, [generation.value]);

  const set = (query: string, scope: string) => {
    const was = page.scopes.find((one) => one.on)?.scope;
    if (!finder.set(query, scope)) return;
    // 换到、换离「所有目录」的从头读
    if ((was === "all") !== (scope === "all")) drop();
    want.current = PAGE;
    setPicked("");
    if (list.current) list.current.scrollTop = 0;
    redraw();
    pump();
  };
  const scope = page.scopes.find((one) => one.on)?.scope ?? "folder";
  const find = (words: string) => {
    setText(words);
    set(words, scope);
  };
  /** 快到底了：再读一些 */
  const fill = () => {
    const el = list.current;
    if (!el || !page.more || el.scrollHeight - el.scrollTop - el.clientHeight > 300) return;
    want.current = page.rows.length + PAGE;
    pump();
  };
  useEffect(fill, [page]);
  useLayoutEffect(() => {
    if (!inside && list.current) list.current.scrollTop = top.current;
  }, [inside]);

  const at = Math.max(0, page.rows.findIndex((one) => one.key === picked));
  const row = page.rows[at] as Row | undefined;
  const talk = useMemo(() => (row && !gone.current ? (JSON.parse(finder.outside(row.key) ?? "null") as Outside | null) : null), [row?.key]);
  /** 外部的不知道怎么起：恢复不了 */
  const stuck = !!row && row.open.kind === "outside" && !talk?.start;

  const restore = async () => {
    if (!row || !talk || stuck || resuming.value) return;
    const { open } = row;
    if (open.kind === "session") {
      onClose();
      see(open.id);
      go(`/s/${encodeURIComponent(open.id)}`);
    } else if (open.kind === "run") {
      onClose();
      showTalk(`run:${open.id}`);
      go(`/tasks/${encodeURIComponent(open.task)}/${encodeURIComponent(open.id)}`);
    } else {
      const done = await resumeBy((keys, cols, rows) =>
        open.kind === "archive" ? core()!.continue_archive(open.id, keys, cols, rows) : core()!.continue_outside(JSON.stringify(talk), keys, cols, rows),
      );
      if (done && !gone.current) onClose();
    }
  };
  const step = (by: number) => {
    const next = page.rows[Math.max(0, Math.min(at + by, page.rows.length - 1))];
    if (!next) return;
    setPicked(next.key);
    list.current?.querySelector(`[data-key="${CSS.escape(next.key)}"]`)?.scrollIntoView({ block: "nearest" });
  };
  const key = (event: KeyboardEvent) => {
    if (event.isComposing || event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") step(event.key === "ArrowDown" ? 1 : -1);
    // 停在范围、按钮上按回车是按它
    else if (event.key === "Enter" && (event.target as Element).closest("input,[data-key]")) void restore();
    else return;
    event.preventDefault();
  };
  const again = () => {
    drop();
    finder.again();
    redraw();
    pump();
  };

  const button = (
    <button class="btn pri" disabled={!row || !talk || stuck || resuming.value} title={stuck ? t("此对话无法继续") : undefined} onClick={() => void restore()}>
      {resuming.value && <i class="spin sm" />}
      {t("恢复|会话")}
    </button>
  );
  const peek = row && talk && (
    <div class="pst-v">
      <h4 title={row.title}>
        {small && (
          <button class="ib" title={t("返回")} onClick={() => setInside(false)}>
            <Icon name="left" />
          </button>
        )}
        <span>{row.title}</span>
      </h4>
      <div class="sdf">
        <span>{t("目录")}</span>
        <span>{row.dir}</span>
      </div>
      {row.branch && (
        <div class="sdf">
          <span>{t("分支")}</span>
          <span>{row.branch}</span>
        </div>
      )}
      <Peek key={row.key} talk={row.key} of={talk} />
    </div>
  );
  const rows = (
    <div class="pst-l" onKeyDown={key}>
      <label class="gfilter">
        <Icon name="search" />
        <input
          ref={input}
          value={text}
          placeholder={t("搜索标题、目录、分支")}
          spellcheck={false}
          onInput={(event) => (event.isComposing ? setText(event.currentTarget.value) : find(event.currentTarget.value))}
          onCompositionEnd={(event) => find(event.currentTarget.value)}
        />
        {text && (
          <button
            class="gclear"
            title={t("清除")}
            onClick={() => {
              find("");
              input.current?.focus();
            }}
          >
            <Icon name="x" />
          </button>
        )}
      </label>
      <span class="seg">
        {page.scopes.map((one) => (
          <button key={one.scope} class={one.on ? "on" : ""} aria-pressed={one.on} onClick={() => set(text, one.scope)}>
            {one.name}
          </button>
        ))}
      </span>
      {page.failed && (
        <div class="pst-bad">
          <Icon name="alert" />
          <span title={page.failed}>{page.failed}</span>
          <button class="btn sm" onClick={again}>
            {t("重试")}
          </button>
        </div>
      )}
      <div class="pst-ls" ref={list} onScroll={fill}>
        {page.rows.map((one, nth) => (
          <Fragment key={one.key}>
            {one.day && <div class="pst-d">{one.day}</div>}
            <button
              data-key={one.key}
              class={`pst-r ${nth === at && !small ? "on" : ""}`}
              aria-current={nth === at}
              onClick={() => {
                setPicked(one.key);
                if (!small) return;
                top.current = list.current?.scrollTop ?? 0;
                setInside(true);
              }}
              onDblClick={() => !small && void restore()}
            >
              {small ? <TwoLines row={one} /> : <OneLine row={one} />}
            </button>
          </Fragment>
        ))}
        {page.end && (
          <div class="pst-e">
            {page.busy && <i class="spin sm" />}
            {page.end}
          </div>
        )}
      </div>
    </div>
  );
  return (
    <Dialog title={t("恢复会话|对话")} class="sdd pst" onClose={onClose}>
      <div class="pst-b">
        {!(small && inside && row) && rows}
        {(!small || inside) && peek}
      </div>
      {(!small || (inside && row)) && (
        <div class="dbtns">
          {!small && (
            <span class="pst-k">
              <kbd>↑</kbd>
              <kbd>↓</kbd>
              {t("选择")}
              <kbd>Enter</kbd>
              {t("恢复|会话")}
              <kbd>Esc</kbd>
              {t("关闭")}
            </span>
          )}
          <span class="sp" />
          {button}
        </div>
      )}
    </Dialog>
  );
}

const Branch = (props: { name: string }) =>
  props.name ? (
    <span class="br" title={props.name}>
      <Icon name="branch" />
      <span>{props.name}</span>
    </span>
  ) : null;

/** 一行一条：标题、分支，右边是目录、状态的小标签和时间。 */
function OneLine(props: { row: Row }) {
  const { row } = props;
  return (
    <>
      <span class="ti">
        <b title={row.title}>{row.title}</b>
        <Branch name={row.branch} />
      </span>
      {row.away && <i title={row.dir}>{row.dir.split(/[\\/]/).pop()}</i>}
      {row.tag && <i>{row.tag}</i>}
      <time title={fullWhen(row.updated)}>{when(row.updated)}</time>
    </>
  );
}

/** 手机上：标题一行，分支、目录、时间写在下面。 */
function TwoLines(props: { row: Row }) {
  const { row } = props;
  return (
    <>
      <span>
        <b title={row.title}>{row.title}</b>
        <small>
          <Branch name={row.branch} />
          {row.away && (
            <span class="dr" title={row.dir}>
              {row.dir}
            </span>
          )}
          <span title={fullWhen(row.updated)}>{shortWhen(row.updated)}</span>
        </small>
      </span>
      {row.tag && <i>{row.tag}</i>}
    </>
  );
}

/** 对话的末尾：停下来一会儿才读，按着方向键一路过去的不读。 */
function Peek(props: { talk: string; of: Outside }) {
  const { talk, of } = props;
  const [on, setOn] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setOn(true), PEEK);
    return () => window.clearTimeout(timer);
  }, []);
  return <div class="pst-t">{on && <ChatPane source={{ kind: "outside", talk, ref: of.ref, agent: JSON.stringify(of.program), cwd: of.cwd }} />}</div>;
}
