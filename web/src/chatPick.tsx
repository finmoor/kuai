// 对话输入框底下的弹层（同电脑版 fr-chat 的 picker.rs、composer.rs）：上下文、模式、模型三个按钮和它们的弹层。
// 新建会话页也用模式、模型两个。
import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import type { ChatSettings, ModeView } from "./chat-types";
import { effort_name, mode_name } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import { ProgramIcon } from "./Shell";
import { autofocus, Popup } from "./ui";

/** 模型超过这么多才有搜索框（同电脑版 `SEARCH_FROM`） */
export const SEARCH_FROM = 12;
/** 速度的「标准」（同 fr-core `TIER_STANDARD`） */
const TIER_STANDARD = "default";
/** 上下文、额度用到这么多（%）变警告色 */
const WARN = 75;

/** 各模式的图标（同电脑版 `picker::MODES`），按这个先后排。 */
export const MODE_ICON: Record<string, string> = {
  supervised: "lock",
  edits: "pen",
  plan: "list",
  auto: "shield",
  full: "shieldAlert",
};

/** 搜索框里的字对得上这个模型：每个词都出现在编号、名字或说明里（同电脑版 `model_hit`）。 */
export function modelHit(query: string, id: string, name: string, detail: string): boolean {
  const text = `${id} ${name} ${detail}`.toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((word) => text.includes(word));
}

/** token 数（同电脑版 `tokens_label`）：「850」「12k」「1.2M」。 */
export function tokensLabel(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${Math.floor((n + 500) / 1000)}k`;
  return `${(n / 1_000_000).toFixed(1)}M`;
}

/** 输入框底下点开弹层的按钮（同电脑版 `Trigger`）：32 高，悬停、点开时有底色；`muted` 平时是次要色。 */
export function Trigger(props: { open: boolean; muted?: boolean; title?: string; onClick: () => void; children: ComponentChildren }) {
  return (
    <button class={`ctlb ${props.muted ? "mut" : ""} ${props.open ? "on" : ""}`} title={props.title} onClick={props.onClick}>
      {props.children}
    </button>
  );
}

/** 上下文用了多少（同电脑版 `context_chip`）：圆环和百分比（到 100 封顶，75 起警告色），点开看 token 数、压缩对话。 */
export function ContextChip(props: { used: number; max: number; compact: boolean; onCompact: () => void }) {
  if (props.max <= 0) return null;
  const percent = Math.min(100, Math.round((props.used * 100) / props.max));
  return (
    <Popup
      up
      class="ctxpop"
      button={(open, toggle) => (
        <Trigger open={open} muted onClick={toggle}>
          <i class={`ring ${percent >= WARN ? "warn" : ""}`} style={{ "--p": `${percent}%` }} />
          <span class="ctxn">{percent}%</span>
        </Trigger>
      )}
    >
      {(close) => (
        <div class="ctxb">
          <div class="ctxr">
            <span>{t("上下文")}</span>
            {`${tokensLabel(props.used)} / ${tokensLabel(props.max)}`}
          </div>
          {props.compact && (
            <button
              class="btn bsm"
              onClick={() => {
                close();
                props.onCompact();
              }}
            >
              {t("压缩对话")}
            </button>
          )}
        </div>
      )}
    </Popup>
  );
}

/** 模式那一块（同电脑版 `modes_section`）：一排图标（悬停看名字），下面现在的模式和说明。 */
export function ModesSection(props: { modes: ModeView[]; mode: string; onPick: (id: string) => void }) {
  const current = props.modes.find((one) => one.id === props.mode);
  return (
    <div class="mdsec">
      <div class="mdh">{t("模式")}</div>
      <div class="mdsegs">
        {props.modes.map((one) => (
          <button
            key={one.id}
            class={one.id === props.mode ? "on" : ""}
            title={one.name}
            onClick={() => one.id !== props.mode && props.onPick(one.id)}
          >
            <Icon name={MODE_ICON[one.id] ?? "shield"} />
          </button>
        ))}
      </div>
      <div class="mdn">{current?.name ?? props.mode}</div>
      <div class="mda">{current?.about ?? ""}</div>
    </div>
  );
}

/** 模式按钮（同电脑版 `mode_chip`）：能切两种以上才有；图标 16、字 13.5，点开 300 宽的弹层（`below`：往下开）。
 * `unset`：不知道是哪种时写的。 */
export function ModeChip(props: { modes: ModeView[]; mode: string; unset: string; below?: boolean; onPick: (id: string) => void }) {
  if (props.modes.length < 2) return null;
  const current = props.modes.find((one) => one.id === props.mode);
  const name = current?.name ?? (props.mode || props.unset);
  return (
    <Popup
      up={!props.below}
      align={props.below ? "right" : "left"}
      class="mdpop"
      button={(open, toggle) => (
        <Trigger open={open} muted title={name} onClick={toggle}>
          <span class="mdl2">
            <Icon name={MODE_ICON[props.mode] ?? "shield"} />
            <span>{name}</span>
          </span>
        </Trigger>
      )}
    >
      {() => <ModesSection modes={props.modes} mode={props.mode} onPick={props.onPick} />}
    </Popup>
  );
}

/** 还没读到程序有哪些模式：写记着的那种，不能点。 */
export function ModeKept(props: { mode: string }) {
  return (
    <span class="ctlb mut off">
      <span class="mdl2">
        <Icon name={MODE_ICON[props.mode] ?? "shield"} />
        <span>{mode_name(props.mode)}</span>
      </span>
    </span>
  );
}

/** 选了一样：模型、思考深度、速度。 */
export type PickChange = { model: string } | { effort: string } | { tier: string };

/** 模型按钮上的字（同电脑版 `model_trigger`）：图标、模型名、思考深度，不是标准速度时一个闪电。 */
function ModelLabel(props: { settings: ChatSettings; name: string }) {
  const { settings } = props;
  const tier = settings.tier && settings.tier !== TIER_STANDARD;
  return (
    <>
      <ProgramIcon icon={settings.logo} color={settings.logo_color} />
      <span class="mn" title={props.name}>
        {props.name}
      </span>
      {settings.efforts.length > 0 && settings.effort && <span class="mut">{effort_name(settings.effort)}</span>}
      {tier && <Icon name="zap" class="zap" />}
    </>
  );
}

/** 模型按钮（同电脑版 `model_trigger`）：程序报了模型或模式才能点开；`name` 是没在列表里时写的。 */
export function ModelChip(props: { settings: ChatSettings; name: string; busy: boolean; onPick: (change: PickChange) => void }) {
  const { settings } = props;
  if (settings.models.length === 0 && settings.modes.length === 0) {
    return (
      <span class="ctlb off">
        <ModelLabel settings={settings} name={props.name} />
      </span>
    );
  }
  return (
    <Popup
      up
      class="mpick"
      button={(open, toggle) => (
        <Trigger open={open} onClick={toggle}>
          <ModelLabel settings={settings} name={props.name} />
        </Trigger>
      )}
    >
      {(close) => <ModelPicker settings={settings} busy={props.busy} onPick={(change) => (close(), props.onPick(change))} />}
    </Popup>
  );
}

/** 模型和思考深度的弹层（同电脑版 `model_picker`）：500 宽，左边模型（多时上面有搜索框），右边 190 宽的思考深度
 * 和速度；在干活时底下说从下一次请求起生效。点了一项就关上。 */
export function ModelPicker(props: { settings: ChatSettings; busy: boolean; onPick: (change: PickChange) => void }) {
  const { settings } = props;
  const [query, setQuery] = useState("");
  const search = settings.models.length > SEARCH_FROM;
  const shown = settings.models.filter((model) => !search || modelHit(query.trim(), model.id, model.name, model.detail));
  const current = settings.models.find((model) => model.id === settings.model);
  const tier = settings.tier || TIER_STANDARD;
  return (
    <div class="pick">
      <div class="pcols">
        <div class="pcol">
          <div class="colh">{t("模型")}</div>
          {search && (
            <div class="psrch">
              <Icon name="search" />
              <input
                ref={autofocus}
                value={query}
                placeholder={t("搜索模型")}
                onInput={(event) => setQuery(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && shown[0]) {
                    event.preventDefault();
                    props.onPick({ model: shown[0].id });
                  }
                }}
              />
            </div>
          )}
          <div class="plist" style={{ maxHeight: search ? "330px" : "360px" }}>
            {settings.models.length === 0 && <div class="pempty">{t("无模型可选")}</div>}
            {settings.models.length > 0 && shown.length === 0 && <div class="pempty">{t("没有匹配的模型")}</div>}
            {shown.map((model) => {
              const on = model.id === settings.model;
              return (
                <button key={model.id} class={`prow ${on ? "on" : ""}`} onClick={() => props.onPick({ model: model.id })}>
                  <ProgramIcon icon={settings.logo} color={settings.logo_color} />
                  <span class="pn">{model.name}</span>
                  {model.detail && <span class="psub">{model.detail}</span>}
                  {on && <Icon name="check" class="pck" />}
                </button>
              );
            })}
          </div>
        </div>
        <div class="pcol side">
          <div class="colh">
            {t("思考深度")}
            {current && <span class="colsm">{current.name}</span>}
          </div>
          <div class="plist">
            {settings.efforts.length === 0 && <div class="pempty">{t("该模型无思考深度")}</div>}
            {settings.efforts.map((level) => {
              const on = level === settings.effort;
              return (
                <button key={level} class={`prow ${on ? "on" : ""}`} onClick={() => props.onPick({ effort: level })}>
                  <span class="pn">{effort_name(level)}</span>
                  {on && <Icon name="check" class="pck" />}
                </button>
              );
            })}
            {settings.tier_rows.length > 0 && (
              <div class="ptiers">
                <div class="ptierh">{t("速度")}</div>
                {settings.tier_rows.map((row) => {
                  const on = row.id === tier;
                  return (
                    <button
                      key={row.id}
                      class={`prow ${on ? "on" : ""}`}
                      disabled={!row.usable}
                      title={row.detail || undefined}
                      onClick={() => props.onPick({ tier: row.id })}
                    >
                      <span class="pn">{row.name}</span>
                      {on && <Icon name="check" class="pck" />}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </div>
      {props.busy && <div class="pfoot">{t("下一次请求起生效")}</div>}
    </div>
  );
}
