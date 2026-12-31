// 对话输入框底下的一排（同电脑版 fr-chat 的 menu.rs、composer.rs）：「+」、模型、模式、上下文，和它们的弹层。
// 新建会话页也用「+」、模式两个。
import { Fragment, type ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import type { ChatSettings, ContextRow, ContextView, ModeView } from "./chat-types";
import { type Chat, context_view, effort_name, mode_name } from "./core/fr_web";
import { canHandOff, handOff, savedPick } from "./handoff";
import { Icon, ProgramIcon } from "./icons";
import { t, tf } from "./i18n";
import { Rings, tint } from "./marks";
import { modTone } from "./ModView";
import type { ModelChoices } from "./New";
import { type AiChange, type AiNow, AiPanel, type AiSeat, type Asked, type Models, ModesSection, NEW_RULE, PickDrop, settled, TALK_RULE, useModels } from "./pick";
import { weekUsed } from "./Quota";
import { call, core, generation } from "./state";
import { Popup } from "./ui";

/** 速度的「标准」（同 fr-core `TIER_STANDARD`） */
const TIER_STANDARD = "default";
/** 上下文、额度用到这么多（%）变警告色 */
const WARN = 75;

/** 各模式的图标（同电脑版 `picker::MODES`），按这个先后排。 */
const MODE_ICON: Record<string, string> = {
  supervised: "lock",
  edits: "pen",
  plan: "list",
  auto: "shield",
  full: "shieldAlert",
};

/** token 数（同电脑版 `tokens_label`）：「850」「12k」「1.2M」。 */
export function tokensLabel(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${Math.floor((n + 500) / 1000)}k`;
  return `${(n / 1_000_000).toFixed(1)}M`;
}

/** 输入框底下点开弹层的按钮（同电脑版 `Trigger`）：悬停、点开时有底色。 */
export function Trigger(props: { open: boolean; title?: string; onClick: () => void; children: ComponentChildren }) {
  return (
    <button class={`ctlb ${props.open ? "on" : ""}`} title={props.title} aria-haspopup="dialog" aria-expanded={props.open} onClick={props.onClick}>
      {props.children}
    </button>
  );
}

/** 只写着、点不了的（有确认开着，程序换不了模型和模式）。 */
function Shown(props: { children: ComponentChildren }) {
  return <span class="ctlb off">{props.children}</span>;
}

/** 左下角的「+」：图片或文件，打 `@`、`$` 列出仓库里的文件、技能。只能附文件时直接去选。 */
export function AddButton(props: { files: boolean; skills: boolean; onFiles: () => void; onMark: (mark: "@" | "$") => void }) {
  if (!props.files && !props.skills) {
    return (
      <button class="ib" title={t("添加图片或文件")} onClick={props.onFiles}>
        <Icon name="plus" />
      </button>
    );
  }
  return (
    <Popup
      up
      align="left"
      class="addpop"
      button={(open, toggle) => (
        <button class={`ib ${open ? "on" : ""}`} title={t("添加")} aria-haspopup="menu" aria-expanded={open} onClick={toggle}>
          <Icon name="plus" />
        </button>
      )}
    >
      {(close) => {
        const item = (icon: string, text: string, run: () => void) => (
          <button class="mi" role="menuitem" onClick={() => (close(), run())}>
            <Icon name={icon} />
            {text}
          </button>
        );
        return (
          <>
            {item("image", t("图片或文件…"), props.onFiles)}
            {props.files && item("files", t("仓库中的文件"), () => props.onMark("@"))}
            {props.skills && item("spark", t("技能"), () => props.onMark("$"))}
          </>
        );
      }}
    </Popup>
  );
}

/** 在光标处打上 `@`、`$`（前面不是空白的先空一格）：新的字和光标的位置。 */
export function typeMark(text: string, caret: number, mark: string): { text: string; caret: number } {
  const before = text.slice(0, caret);
  const put = before && !/\s$/.test(before) ? ` ${mark}` : mark;
  return { text: before + put + text.slice(caret), caret: caret + put.length };
}

/** 上下文用了多少（同电脑版 `context_chip`）：百分比、圆环（75 起警告色），点开看 token 数、压缩对话。`detail`：
 *  看哪个会话的明细（`chat.context`），程序说不出的没有。 */
export function ContextChip(props: { used: number; max: number; color: string; compact: boolean; detail?: string; onCompact: () => void }) {
  if (props.max <= 0) return null;
  const percent = Math.min(100, Math.round((props.used * 100) / props.max));
  return (
    <Popup
      up
      align="right"
      class={`ctxpop ${props.detail ? "full" : ""}`}
      button={(open, toggle) => (
        <Trigger open={open} title={tf("上下文 {n}%", { n: percent })} onClick={toggle}>
          {percent}%
          <Rings arcs={[[percent, tint(props.color)]]} />
        </Trigger>
      )}
    >
      {(close) => {
        const plain = (
          <>
            <Used percent={percent} total={`${tokensLabel(props.used)} / ${tokensLabel(props.max)}`} />
            <div class="cxs">
              <i style={{ width: `${percent}%`, background: percent >= WARN ? "var(--wdot)" : tint(props.color) }} />
            </div>
          </>
        );
        return (
          <div class="ctxb">
            <b>{t("上下文")}</b>
            {props.detail ? <ContextDetail session={props.detail} used={props.used} plain={plain} /> : plain}
            {props.compact && (
              <button
                class="btn sm"
                onClick={() => {
                  close();
                  props.onCompact();
                }}
              >
                {t("压缩对话")}
              </button>
            )}
          </div>
        );
      }}
    </Popup>
  );
}

function Used(props: { percent: number; total: string }) {
  return (
    <div class="ctxr">
      <span>{tf("已使用 {n}%", { n: props.percent })}</span>
      <small>{props.total}</small>
    </div>
  );
}

/** 上下文明细：一条按各项颜色分段的条，下面一行一项，有几个细目的点开看。`used` 变了重问；没问到时写 `plain`。 */
function ContextDetail(props: { session: string; used: number; plain: ComponentChildren }) {
  const [view, setView] = useState<ContextView | null>(null);
  const [open, setOpen] = useState<string[]>([]);
  useEffect(() => {
    let gone = false;
    call("chat.context", { id: props.session }).then(
      (usage) => !gone && setView(JSON.parse(context_view(JSON.stringify(usage))) as ContextView),
      (err) => console.warn("chat.context", err),
    );
    return () => {
      gone = true;
    };
  }, [props.session, props.used]);
  if (!view) return <>{props.plain}</>;
  // 预留的、空着的只比底色深一点
  const paint = (color: string) => (color === "border" ? "var(--cur)" : color === "panel" ? "var(--hov)" : modTone(color));
  const row = (one: ContextRow) => {
    const more = one.more.length > 0;
    const on = open.includes(one.id);
    const line = (
      <>
        <i style={{ background: paint(one.color) }} />
        <span title={one.label}>
          {one.label}
          {more && <Icon name={on ? "down" : "right"} />}
        </span>
        <u>{one.tokens}</u>
        <b>{one.share}</b>
      </>
    );
    return (
      <Fragment key={one.id}>
        {more ? (
          <button class="cxr" aria-expanded={on} onClick={() => setOpen(on ? open.filter((id) => id !== one.id) : [...open, one.id])}>
            {line}
          </button>
        ) : (
          <div class="cxr">{line}</div>
        )}
        {on &&
          one.more.map((part, at) => (
            <div key={at} class="cxr in">
              <span title={part.name}>{part.name}</span>
              <u>{part.tokens}</u>
            </div>
          ))}
      </Fragment>
    );
  };
  const used = view.rows.filter((one) => one.used);
  const rest = view.rows.filter((one) => !one.used);
  return (
    <>
      <Used percent={view.percent} total={`${view.used} / ${view.max}`} />
      <div class="cxs">
        {used.map((one) => (
          <i key={one.id} style={{ width: `${one.part / 10}%`, background: paint(one.color) }} />
        ))}
      </div>
      <div>
        {used.map(row)}
      </div>
      {rest.length > 0 && <div>{rest.map(row)}</div>}
    </>
  );
}

function ModeLabel(props: { mode: string; name: string }) {
  return (
    <>
      <Icon name={MODE_ICON[props.mode] ?? "shield"} />
      <span class="mn">{props.name}</span>
    </>
  );
}

/** 模式按钮（同电脑版 `mode_chip`）：能切两种以上才有。`unset`：不知道是哪种时写的；`off`：现在换不了，只写着。 */
export function ModeChip(props: { modes: ModeView[]; mode: string; unset: string; off?: boolean; onPick: (id: string) => void }) {
  if (props.modes.length < 2) return null;
  const current = props.modes.find((one) => one.id === props.mode);
  const label = <ModeLabel mode={props.mode} name={current?.name ?? (props.mode || props.unset)} />;
  if (props.off) return <Shown>{label}</Shown>;
  return (
    <Popup
      up
      align="left"
      class="mpick"
      button={(open, toggle) => (
        <Trigger open={open} onClick={toggle}>
          {label}
        </Trigger>
      )}
    >
      {() => <ModesSection modes={props.modes} now={props.mode} onPick={props.onPick} />}
    </Popup>
  );
}

/** 还没读到程序有哪些模式：写记着的那种，不能点。 */
export function ModeKept(props: { mode: string }) {
  return (
    <Shown>
      <ModeLabel mode={props.mode} name={mode_name(props.mode)} />
    </Shown>
  );
}

/** 模型和思考深度的按钮（同电脑版 `model_trigger`）：「Opus 5.5 · 高」，不是标准速度时后面一个闪电。`name` 是没在
 *  列表里时写的；`off`：现在换不了，只写着。`told`：聊过了，能转交给别的预设。 */
export function ModelChip(props: {
  chat: Chat;
  session: string;
  settings: ChatSettings;
  program: string;
  name: string;
  busy: boolean;
  off?: boolean;
  told: boolean;
  onPick: (change: AiChange) => Promise<boolean>;
}) {
  const { settings } = props;
  const hands = props.told && canHandOff();
  const label = (
    <>
      <ProgramIcon icon={settings.logo} color={settings.logo_color} />
      <span class="mn">{settings.efforts.length > 0 && settings.effort ? `${props.name} · ${effort_name(settings.effort)}` : props.name}</span>
      {settings.tier && settings.tier !== TIER_STANDARD && <Icon name="zap" class="zap" />}
    </>
  );
  if (props.off || (settings.models.length === 0 && settings.modes.length === 0 && !hands)) return <Shown>{label}</Shown>;
  return (
    <PickDrop label={t("模型")} text={label} up>
      {(close) => <TalkPick {...props} hands={hands} onClose={close} />}
    </PickDrop>
  );
}

/** 对话里的弹层：换自己的模型立即生效；点另一家先不换，下面换成那一家的，按「转交」才开新会话，关掉就算了。 */
function TalkPick(props: Parameters<typeof ModelChip>[0] & { hands: boolean; onClose: () => void }) {
  const { chat, session, settings, hands } = props;
  const host = core();
  const { seats, own } = useMemo(
    () => JSON.parse(host?.talk_seats(session, props.program, weekUsed()) ?? '{"seats":[],"own":""}') as { seats: AiSeat[]; own: string },
    [host, session, props.program],
  );
  const base = JSON.stringify([settings.model, settings.effort, settings.tier]);
  // 点了、程序还没换过来的：照点的写，换过来了、没换成都不留
  const [asked, setAsked] = useState<AiChange>({});
  useEffect(() => setAsked({}), [base]);
  const source = useMemo(() => chat.models(), [base, settings.models.length]);
  const [to, setTo] = useState<AiNow | null>(null);
  const [round, setRound] = useState(0);
  const seen = useRef<Record<string, AiNow>>({});
  const others = useModels<ModelChoices>(
    to && `${generation.value}\n${to.seat}`,
    (refresh, wait) => JSON.parse(host!.models(to!.seat, true, refresh, wait)) as Asked<ModelChoices>,
    (got) => JSON.parse(host!.models_from(to!.seat, true, JSON.stringify(got))) as ModelChoices,
    round,
  );
  const live: Models = { state: "ready", source, got: null };
  const next = to && settled(others, NEW_RULE, to);
  const mine: AiNow = { seat: own, model: settings.model, effort: settings.effort, tier: settings.tier, ...asked };
  const seat = (id: string) => {
    if (to) seen.current[to.seat] = to;
    if (id === own) return setTo(null);
    const { model = "", effort = "", tier = "" } = savedPick(id);
    setTo(seen.current[id] ?? { seat: id, model, effort, tier });
  };
  const pick = (change: AiChange) => {
    if (next) return setTo(settled(others, NEW_RULE, { ...next, ...change }));
    setAsked((now) => ({ ...now, ...change }));
    void props.onPick(change).then((ok) => ok || setAsked({}));
  };
  return (
    <AiPanel
      seats={hands && seats.length > 1 ? seats : []}
      now={next ?? mine}
      models={next ? others : live}
      rule={next ? NEW_RULE : TALK_RULE}
      onSeat={seat}
      onPick={pick}
      onReload={() => setRound(round + 1)}
      foot={
        next ? (
          <div class="aito">
            <small>{t("新会话读取此对话后继续，原会话保留。")}</small>
            <button
              type="button"
              class="btn pri"
              onClick={() => {
                props.onClose();
                const { model, effort, tier } = next;
                void handOff(session, next.seat, { ...savedPick(next.seat), model, effort, tier });
              }}
            >
              {tf("转交给 {name}", { name: seats.find((one) => one.id === next.seat)?.name ?? "" })}
            </button>
          </div>
        ) : (
          props.busy && <div class="pknote">{t("下一次请求起生效")}</div>
        )
      }
    />
  );
}
