// 对话输入框底下的一排（同电脑版 fr-chat 的 menu.rs、composer.rs）：「+」、模型、模式、上下文，和它们的弹层。
// 新建会话页也用「+」、模式两个。
import type { ComponentChildren } from "preact";
import type { ChatSettings, ModeView } from "./chat-types";
import { effort_name, mode_name } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Rings, tint } from "./marks";
import { EffortSection, ModelList, ModesSection, PickHead, TIER_STANDARD, TierSection } from "./pick";
import { ProgramIcon } from "./Shell";
import { Popup } from "./ui";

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

/** 输入框底下点开弹层的按钮（同电脑版 `Trigger`）：悬停、点开时有底色；`square`：里面只有圆环。 */
export function Trigger(props: { open: boolean; square?: boolean; title?: string; onClick: () => void; children: ComponentChildren }) {
  return (
    <button class={`ctlb ${props.square ? "sq" : ""} ${props.open ? "on" : ""}`} title={props.title} aria-haspopup="dialog" aria-expanded={props.open} onClick={props.onClick}>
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

/** 上下文用了多少（同电脑版 `context_chip`）：圆环（75 起警告色），点开看 token 数、压缩对话。 */
export function ContextChip(props: { used: number; max: number; color: string; compact: boolean; onCompact: () => void }) {
  if (props.max <= 0) return null;
  const percent = Math.min(100, Math.round((props.used * 100) / props.max));
  return (
    <Popup
      up
      align="left"
      class="ctxpop"
      button={(open, toggle) => (
        <Trigger open={open} square title={tf("上下文 {n}%", { n: percent })} onClick={toggle}>
          <Rings arcs={[[percent, tint(props.color)]]} />
        </Trigger>
      )}
    >
      {(close) => (
        <div class="ctxb">
          <div class="ctxr">
            <span>{t("上下文")}</span>
            {percent}%
          </div>
          <div class={`ubbar ${percent >= WARN ? "warn" : ""}`}>
            <i style={{ width: `${percent}%` }} />
          </div>
          <small>{`${tokensLabel(props.used)} / ${tokensLabel(props.max)}`}</small>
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
      )}
    </Popup>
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

/** 选了一样：模型、思考深度、速度。 */
export type PickChange = { model: string } | { effort: string } | { tier: string };

/** 模型和思考深度的按钮（同电脑版 `model_trigger`）：「Opus 5.5 · 高」，不是标准速度时后面一个闪电。`name` 是没在
 *  列表里时写的；`off`：现在换不了，只写着。 */
export function ModelChip(props: { settings: ChatSettings; name: string; busy: boolean; off?: boolean; onPick: (change: PickChange) => void }) {
  const { settings } = props;
  const label = (
    <>
      <ProgramIcon icon={settings.logo} color={settings.logo_color} />
      <span class="mn">{settings.efforts.length > 0 && settings.effort ? `${props.name} · ${effort_name(settings.effort)}` : props.name}</span>
      {settings.tier && settings.tier !== TIER_STANDARD && <Icon name="zap" class="zap" />}
    </>
  );
  if (props.off || (settings.models.length === 0 && settings.modes.length === 0)) return <Shown>{label}</Shown>;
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
      {(close) => <ModelPicker settings={settings} busy={props.busy} onPick={(change) => (close(), props.onPick(change))} />}
    </Popup>
  );
}

/** 模型和思考深度的弹层（同电脑版 `model_picker`）：模型，下面是思考深度和速度；在干活时底下说从下一次请求起
 *  生效。点了一项就关上。 */
function ModelPicker(props: { settings: ChatSettings; busy: boolean; onPick: (change: PickChange) => void }) {
  const { settings, onPick } = props;
  return (
    <>
      <PickHead title={t("模型")} />
      <ModelList models={settings.models} now={settings.model} none={t("无模型可选")} onPick={(model) => onPick({ model })} />
      {settings.efforts.length > 0 && <EffortSection levels={settings.efforts} now={settings.effort} onPick={(effort) => onPick({ effort })} />}
      {settings.tier_rows.length > 0 && <TierSection rows={settings.tier_rows} now={settings.tier} onPick={(tier) => onPick({ tier })} />}
      {props.busy && <div class="pknote">{t("下一次请求起生效")}</div>}
    </>
  );
}
