// 选预设、模型、思考深度、速度的弹层（同电脑版 fr-ui 的 pick.rs）：对话、新建会话、定时任务、写提交说明、整理记忆用的是
// 同一个。列什么、换了以后退到哪一档、按钮上写什么由核心算（fr-front 的 pick.rs），各处只交代从哪读模型、按哪种规矩。
// 选项目的在 repoPick.tsx。
import { Fragment, type ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type { ModeView } from "./chat-types";
import { ai_look, ai_rule_oneshot, ai_settle, ai_turn, effort_name, oneshot_seats } from "./core/fr_web";
import { SlideStrip } from "./deck";
import { Icon, ProgramIcon } from "./icons";
import { t, tf } from "./i18n";
import { weekUsed } from "./Quota";
import { call, type Call } from "./state";
import { autofocus, Popup, reason } from "./ui";
import "./pick.css";

/** 第一排的一个（核心的 `AiSeat`）：一个预设，没有预设的一家程序（`@codex`），只开终端的编号是空的。 */
export interface AiSeat {
  id: string;
  program: string;
  name: string;
  icon: string;
  color: string;
  command: string;
  tip: string;
  /** 现在不能选的原因 */
  why: string;
}

/** 选着的（核心的 `AiNow`）；空的是「默认」。 */
export interface AiNow {
  seat: string;
  model: string;
  effort: string;
  tier: string;
}

export type AiChange = Partial<Omit<AiNow, "seat">>;

/** 各处不一样的规矩（核心的 `AiRule`）。 */
export interface AiRule {
  usual?: boolean;
  custom?: boolean;
  effort?: string;
}
/** 新建会话；正开着的对话；定时任务；写提交说明、整理记忆 */
export const NEW_RULE: AiRule = { usual: true };
export const TALK_RULE: AiRule = {};
export const TASK_RULE: AiRule = { usual: true, custom: true };
let oneshot: AiRule | undefined;
const oneshotRule = (): AiRule => (oneshot ??= JSON.parse(ai_rule_oneshot()) as AiRule);

/** 下面几节和按钮上写的（核心的 `AiLook`）。 */
interface AiLook {
  models: boolean;
  rows: { id: string; name: string; detail: string; group: string; on: boolean }[];
  search: boolean;
  search_hint: string;
  custom: string;
  empty: string;
  efforts: { id: string; name: string }[];
  effort_at: number;
  effort: string;
  effort_back: boolean;
  tiers: { id: string; name: string; detail: string; usable: boolean }[];
  tier: string;
  short: string;
  fast: string;
  full: string;
}

/** 从哪读模型。`source` 原样交给核心：没读到时是内置的几个。 */
export type Models<T = unknown> =
  | { state: "none" }
  | { state: "loading"; source: string }
  | { state: "failed"; source: string; why: string }
  | { state: "ready"; source: string; got: T };

/** 直接就有，或者要去问主机（`known` 是没问到时列的）。 */
export type Asked<T> = { kind: "ready"; choices: T } | { kind: "ask"; call: Call; known: object };

/** 读一家的模型：`key` 变了重新读，null 不读；主机给的是存着的（`stale`），先照它列，等重问完换上。`round` 变了不用
 *  存着的。 */
export function useModels<T extends { source: object; stale?: boolean }>(
  key: string | null,
  ask: (refresh: boolean, wait: boolean) => Asked<T>,
  from: (result: unknown) => T,
  round: unknown,
): Models<T> {
  // 换了一家、新的还没开始读时，上一家的不能拿来用：记着是谁的
  const [got, setGot] = useState<{ key: string | null; models: Models<T> }>({ key: null, models: { state: "none" } });
  const last = useRef(round);
  useEffect(() => {
    if (key === null) return;
    let gone = false;
    const setModels = (models: Models<T>) => setGot({ key, models });
    const again = last.current !== round;
    last.current = round;
    const show = (got: T) => !gone && setModels({ state: "ready", source: JSON.stringify(got.source), got });
    void (async () => {
      let known = '{"kind":"none"}';
      try {
        const first = ask(again, false);
        if (first.kind === "ready") return show(first.choices);
        known = JSON.stringify(first.known);
        setModels({ state: "loading", source: known });
        const got = from(await call(first.call.method, first.call.params));
        show(got);
        if (!got.stale || gone) return;
        const next = ask(false, true);
        // 没问成的照旧
        if (next.kind === "ask") show(from(await call(next.call.method, next.call.params).catch(() => Promise.reject(null))));
      } catch (err) {
        if (!gone && err !== null) setModels({ state: "failed", source: known, why: reason(err) });
      }
    })();
    return () => {
      gone = true;
    };
  }, [key, round]);
  if (key === null) return { state: "none" };
  return got.key === key ? got.models : { state: "loading", source: '{"kind":"none"}' };
}

const lookOf = (source: string, rule: AiRule, now: AiNow, query = "", seat = ""): AiLook =>
  JSON.parse(ai_look(source, JSON.stringify(rule), JSON.stringify(now), query, seat)) as AiLook;

/** 换了一家、换了模型、读到列表以后真正选着的：没有的模型回到「默认」，思考深度、速度退到有的一档。还没读到的不动。 */
export function settled(models: Models, rule: AiRule, now: AiNow): AiNow {
  if (models.state !== "ready") return now;
  return JSON.parse(ai_settle(models.source, JSON.stringify(rule), JSON.stringify(now))) as AiNow;
}

/** 换一家：现在选的记进 `kept`，拿出那一家上次选的。 */
export function turned(kept: { current: string }, now: AiNow, seat: string): AiNow {
  const next = JSON.parse(ai_turn(kept.current, JSON.stringify(now), seat)) as { kept: object; now: AiNow };
  kept.current = JSON.stringify(next.kept);
  return next.now;
}

/** 按钮上写的：标志、模型和思考深度，不是标准速度时后面一个闪电；`full` 的不画标志，带上预设的名称。 */
export function AiText(props: { seat?: AiSeat; now: AiNow; models: Models; rule: AiRule; full?: boolean }) {
  const { seat, now, models, full } = props;
  const name = seat?.name ?? "";
  const source = models.state === "ready" ? models.source : "";
  const key = `${source}\n${JSON.stringify(now)}`;
  const look = useMemo(() => (source ? lookOf(source, props.rule, now, "", name) : null), [key, name]);
  // 还没读到列表：照选着的写
  const guess = models.state === "none" ? "" : [now.model || t("默认模型"), now.effort && effort_name(now.effort)].filter(Boolean).join(" · ");
  if (full) return <span class="tx">{look?.full || [name, guess].filter(Boolean).join(" · ")}</span>;
  return (
    <>
      {seat && <ProgramIcon icon={seat.icon} color={seat.color} />}
      <span class="mn">{look?.short || guess || name}</span>
      {look?.fast && <Icon name="zap" class="zap" />}
    </>
  );
}

/** 点开弹层的按钮。`plain`：表单里的下拉按钮；不是就是输入框底下的那种。 */
export function PickDrop(props: {
  label: string;
  text: ComponentChildren;
  title?: string;
  plain?: boolean;
  up?: boolean;
  align?: "left" | "right";
  class?: string;
  disabled?: boolean;
  children: (close: () => void) => ComponentChildren;
}) {
  const { plain, label, title } = props;
  return (
    <Popup
      float
      up={props.up}
      align={props.align ?? "left"}
      class={`aipop ${props.class ?? ""}`}
      button={(open, toggle) => (
        <button
          type="button"
          class={`${plain ? "btn h24 pf-drop" : "ctlb"} ${open ? "on" : ""}`}
          aria-label={plain ? label : undefined}
          title={title}
          aria-haspopup="dialog"
          aria-expanded={open}
          disabled={props.disabled}
          onClick={toggle}
        >
          {props.text}
          {plain && <Icon name="down" />}
        </button>
      )}
    >
      {(close) => props.children(close)}
    </Popup>
  );
}

/** 弹层：第一排是预设，下面是选着的那一家的模型、思考深度、速度。选了不关，常几样一起选。`now` 是 [`settled`] 过的。
 *  `head`、`foot`：最上、最下另外的一行。 */
export function AiPanel(props: {
  seats: AiSeat[];
  now: AiNow;
  models: Models;
  rule: AiRule;
  head?: ComponentChildren;
  foot?: ComponentChildren;
  onSeat: (id: string) => void;
  onPick: (change: AiChange) => void;
  onReload: () => void;
}) {
  const { seats, now } = props;
  const place = seats.findIndex((one) => one.id === now.seat);
  // 换到右边的，下面几节也从右边来
  const was = useRef(place);
  const way = useRef(0);
  if (was.current !== place) {
    way.current = place > was.current ? 1 : -1;
    was.current = place;
  }
  return (
    <>
      {props.head}
      {seats.length > 0 && (
        <SlideStrip
          label={t("预设")}
          now={now.seat}
          onPick={props.onSeat}
          items={seats.map((one) => ({ key: one.id, text: one.name, tip: one.tip, off: one.why, icon: <ProgramIcon icon={one.icon} color={one.color} /> }))}
        />
      )}
      <div class="aisw" key={now.seat} style={{ "--w": way.current }}>
        {props.models.state !== "none" && <Sections models={props.models} rule={props.rule} now={now} onPick={props.onPick} onReload={props.onReload} />}
      </div>
      {props.foot}
    </>
  );
}

/** 打开时弹层里先露出选着的那一行。 */
function reveal(list: HTMLElement | null): void {
  const on = list?.querySelector<HTMLElement>(".prow.on");
  if (list && on) list.scrollTop = on.offsetTop - list.offsetTop - (list.clientHeight - on.offsetHeight) / 2;
}

/** 刚打开弹层时光标放进搜索框；在里面换了一家的不抢。 */
function focusOpened(el: HTMLElement | null): void {
  if (el && !el.closest(".aipop")?.contains(document.activeElement)) autofocus(el);
}

function Sections(props: { models: Exclude<Models, { state: "none" }>; rule: AiRule; now: AiNow; onPick: (change: AiChange) => void; onReload: () => void }) {
  const { models, now, onPick } = props;
  const [query, setQuery] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const look = useMemo(() => lookOf(models.source, props.rule, now, query), [models.source, props.rule, JSON.stringify(now), query]);
  const ready = models.state === "ready";
  useLayoutEffect(() => reveal(list.current), [ready]);
  if (!look.models) return null;
  const pick = (model: string) => {
    onPick({ model });
    setQuery("");
  };
  const typed = query.trim();
  return (
    <>
      <PickHead title={t("模型")} />
      {look.search && (
        <div class="psrch">
          <Icon name="search" />
          <input
            ref={focusOpened}
            value={query}
            aria-label={t("搜索模型")}
            placeholder={look.search_hint}
            spellcheck={false}
            onInput={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.isComposing || !typed) return;
              event.preventDefault();
              if (look.rows[0]) pick(look.rows[0].id);
              else if (look.custom) pick(typed);
            }}
          />
          {query && (
            <button type="button" class="ib" title={t("清除")} onClick={() => setQuery("")}>
              <Icon name="x" />
            </button>
          )}
        </div>
      )}
      <div class="plist" ref={list}>
        {look.rows.map((row, at) => (
          <Fragment key={row.id}>
            {row.group && row.group !== look.rows[at - 1]?.group && <div class="aig">{row.group}</div>}
            <PickRow on={row.on} onClick={() => pick(row.id)}>
              <span class="pline">
                <span class="pn" title={row.name}>
                  {row.name}
                </span>
                {row.detail && (
                  <span class="psub" title={row.detail}>
                    {row.detail}
                  </span>
                )}
              </span>
            </PickRow>
          </Fragment>
        ))}
        {look.custom && (
          <PickRow on={false} onClick={() => pick(typed)}>
            {look.custom}
          </PickRow>
        )}
        {ready && look.empty && <div class="pempty">{look.empty}</div>}
        {models.state === "loading" && (
          <div class="pempty aiwait">
            <i class="spin sm" />
            {t("正在读取模型列表…")}
          </div>
        )}
        {models.state === "failed" && (
          <div class="pempty">
            {tf("模型列表读取失败：{err}", { err: models.why })}{" "}
            <button type="button" class="lnk" onClick={props.onReload}>
              {t("重试")}
            </button>
          </div>
        )}
      </div>
      {(ready || look.efforts.length > 0) && <Effort look={look} onPick={(effort) => onPick({ effort })} />}
      {look.tiers.length > 0 && (
        <div class="ptier">
          <span>{t("速度")}</span>
          <div class="seg" role="group" aria-label={t("速度")}>
            {look.tiers.map((row) => (
              <button
                key={row.id}
                type="button"
                class={row.id === look.tier ? "on" : ""}
                aria-pressed={row.id === look.tier}
                disabled={!row.usable}
                title={row.detail || undefined}
                onClick={() => row.id !== look.tier && onPick({ tier: row.id })}
              >
                {row.name}
              </button>
            ))}
          </div>
        </div>
      )}
    </>
  );
}

/** 思考深度：标题右边写现在的一档，下面一条能点的刻度，左边快、右边深。没有指定的（「默认」）刻度上没有圆点，选过别的
 *  时右边能点回来。 */
function Effort(props: { look: AiLook; onPick: (effort: string) => void }) {
  const { look, onPick } = props;
  const at = look.effort_at;
  return (
    <div class="peff">
      <PickHead title={t("思考深度")}>
        {look.effort_back && (
          <button type="button" class="lnk" onClick={() => onPick("")}>
            {t("默认")}
          </button>
        )}
        <b>{look.effort}</b>
      </PickHead>
      {look.efforts.length > 0 && (
        <>
          <div class="pscale" role="group" aria-label={t("思考深度")}>
            {look.efforts.map((level, n) => (
              <button
                key={level.id}
                type="button"
                class={`${n <= at ? "in" : ""} ${n < at ? "far" : ""} ${n === at ? "on" : ""}`}
                aria-label={level.name}
                aria-pressed={n === at}
                title={level.name}
                onClick={() => onPick(level.id)}
              >
                <i />
              </button>
            ))}
          </div>
          <div class="pends">
            <span>{t("更快")}</span>
            <span>{t("更聪明")}</span>
          </div>
        </>
      )}
    </div>
  );
}

/** 写提交说明、整理记忆的：选好就存（`onSet`）。`setting`：`oneshot.get` 回的；`now`：主机上存着的。 */
export function OneshotPanel(props: { setting: string; now: AiNow; head?: ComponentChildren; onSet: (now: AiNow) => Promise<unknown> }) {
  const { setting } = props;
  const seats = useMemo(() => JSON.parse(oneshot_seats(setting, weekUsed())) as AiSeat[], [setting]);
  // 点了、主机还没回的：接着点的照它算
  const [mine, setMine] = useState<AiNow | null>(null);
  const latest = useRef(mine);
  latest.current = mine;
  const kept = useRef("{}");
  const [round, setRound] = useState(0);
  const now = mine ?? props.now;
  const seat = seats.find((one) => one.id === now.seat);
  const models = useModels(
    seat ? `${seat.program}\n${seat.command}` : null,
    (refresh, wait) => ({
      kind: "ask",
      call: { method: "chat.caps", params: { agent: seat!.program, command: seat!.command, refresh, wait } },
      known: { kind: "caps", caps: {} },
    }),
    (caps) => ({ source: { kind: "caps", caps: caps as object }, stale: (caps as { stale?: boolean }).stale }),
    round,
  );
  const set = async (next: AiNow) => {
    setMine(next);
    await props.onSet(next);
    if (latest.current === next) setMine(null);
  };
  const rule = oneshotRule();
  const shown = settled(models, rule, now);
  return (
    <>
      <AiPanel
        head={props.head}
        seats={seats}
        now={shown}
        models={models}
        rule={rule}
        onSeat={(id) => void set(turned(kept, now, id))}
        onPick={(change) => void set(settled(models, rule, { ...shown, ...change }))}
        onReload={() => setRound(round + 1)}
      />
      {!seat && <div class="pempty">{t("没有可用的程序")}</div>}
    </>
  );
}

// ---------- 小件 ----------

/** 一节的标题；右边写什么由外面加。 */
export function PickHead(props: { title: string; children?: ComponentChildren }) {
  return (
    <div class="pksec">
      <span>{props.title}</span>
      {props.children}
    </div>
  );
}

/** 一行：选中的铺底，行尾一个勾。 */
export function PickRow(props: { on: boolean; disabled?: boolean; title?: string; onClick: () => void; children: ComponentChildren }) {
  return (
    <button type="button" class={`prow ${props.on ? "on" : ""}`} aria-pressed={props.on} disabled={props.disabled} title={props.title} onClick={props.onClick}>
      {props.children}
      {props.on && <Icon name="check" class="pck" />}
    </button>
  );
}

/** 几种权限模式各占一行：名字，下面是说明，现在的那种带勾。 */
export function ModesSection(props: { modes: ModeView[]; now: string; onPick: (id: string) => void }) {
  return (
    <div>
      {props.modes.map((one) => (
        <PickRow key={one.id} on={one.id === props.now} onClick={() => one.id !== props.now && props.onPick(one.id)}>
          <span class="pline two">
            <span class="pn">{one.name}</span>
            <span class="psub all">{one.about}</span>
          </span>
        </PickRow>
      ))}
    </div>
  );
}

/** 选项前面的记号：选一个的是圆圈，选几个的是方框打勾。 */
export function PickMark(props: { on: boolean; multi?: boolean }) {
  return <i class={`${props.multi ? "cx" : "radio"} ${props.on ? "on" : ""}`} />;
}
