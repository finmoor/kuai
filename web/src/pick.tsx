// 选程序、模型的弹层里共用的几节（同电脑版 fr-ui 的 pick.rs、fr-chat 的 picker.rs）：标题、行、模型列表、
// 程序、思考深度、速度、模式。对话输入框、新建会话页、写提交说明的弹层用。
import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";
import type { ModeView } from "./chat-types";
import { effort_name } from "./core/fr_web";
import { Icon } from "./icons";
import { t } from "./i18n";
import { ProgramIcon } from "./Shell";
import { autofocus } from "./ui";

/** 模型超过这么多才有搜索框（同电脑版 `SEARCH_FROM`） */
export const SEARCH_FROM = 12;
/** 速度的「标准」（同 fr-core `TIER_STANDARD`） */
export const TIER_STANDARD = "default";

/** 搜索框里的字对得上这个模型：每个词都出现在编号、名字或说明里（同电脑版 `model_hit`）。 */
export function modelHit(query: string, id: string, name: string, detail: string): boolean {
  const text = `${id} ${name} ${detail}`.toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((word) => text.includes(word));
}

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
    <button class={`prow ${props.on ? "on" : ""}`} aria-pressed={props.on} disabled={props.disabled} title={props.title} onClick={props.onClick}>
      {props.children}
      {props.on && <Icon name="check" class="pck" />}
    </button>
  );
}

export interface PickModel {
  id: string;
  name: string;
  detail: string;
}

/**
 * 模型列表：多时上面有搜索框（打开就能打字，按 Enter 选第一个），说明写在右边；不多的说明在名字下面。
 * `first`：没在搜索时排在最前的一行（「默认」）；`none`：一个模型都没有时写的；`children`：接在最后的。
 */
export function ModelList(props: {
  models: PickModel[];
  now: string;
  none?: string;
  many?: boolean;
  first?: ComponentChildren;
  children?: ComponentChildren;
  onPick: (id: string) => void;
}) {
  const { models } = props;
  const [query, setQuery] = useState("");
  const search = models.length > SEARCH_FROM;
  const wanted = search ? query.trim() : "";
  const shown = models.filter((one) => modelHit(wanted, one.id, one.name, one.detail));
  return (
    <>
      {search && (
        <div class="psrch">
          <Icon name="search" />
          <input
            ref={autofocus}
            value={query}
            placeholder={t("搜索模型")}
            onInput={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.isComposing || !shown[0]) return;
              event.preventDefault();
              props.onPick(shown[0].id);
            }}
          />
          {query && (
            <button class="ib" title={t("清除")} onClick={() => setQuery("")}>
              <Icon name="x" />
            </button>
          )}
        </div>
      )}
      <div class={`plist ${search ? "cut" : ""}`}>
        {!wanted && props.first}
        {models.length === 0 && props.none && <div class="pempty">{props.none}</div>}
        {models.length > 0 && shown.length === 0 && <div class="pempty">{t("没有匹配的模型")}</div>}
        {shown.map((one) => (
          <PickRow key={one.id} on={one.id === props.now} onClick={() => props.onPick(one.id)}>
            <span class={`pline ${search || props.many ? "" : "two"}`}>
              <span class="pn">{one.name}</span>
              {one.detail && <span class="psub">{one.detail}</span>}
            </span>
          </PickRow>
        ))}
        {props.children}
      </div>
    </>
  );
}

/** 一排四个程序，图标在上、名字在下，多的折下去。 */
export function ProgramGrid(props: {
  programs: { id: string; name: string; logo: string; color: string; on: boolean; installed: boolean }[];
  onPick: (id: string) => void;
}) {
  const each = Math.min(4, Math.max(2, props.programs.length));
  return (
    <div class="pgrid" style={{ gridTemplateColumns: `repeat(${each}, minmax(0, 1fr))` }}>
      {props.programs.map((one) => (
        <button
          key={one.id}
          class={one.on ? "on" : ""}
          aria-pressed={one.on}
          disabled={!one.installed}
          title={one.installed ? undefined : t("未安装")}
          onClick={() => !one.on && props.onPick(one.id)}
        >
          <ProgramIcon icon={one.logo} color={one.color} />
          <span>{one.name}</span>
        </button>
      ))}
    </div>
  );
}

/**
 * 思考深度：标题右边写现在的一档，下面一条能点的刻度，左边快、右边深。按程序设置的（`levels` 里空的那档）写
 * 「默认」，刻度上没有圆点；选过别的时右边能点回「默认」。
 */
export function EffortSection(props: { levels: string[]; now: string; onPick: (level: string) => void }) {
  const { now, onPick } = props;
  const levels = props.levels.filter(Boolean);
  const at = levels.indexOf(now);
  return (
    <div class="peff">
      <PickHead title={t("思考深度")}>
        {props.levels.includes("") && now && (
          <button class="lnk" onClick={() => onPick("")}>
            {effort_name("")}
          </button>
        )}
        <b>{effort_name(now)}</b>
      </PickHead>
      <div class="pscale">
        {levels.map((level, n) => (
          <button
            key={level}
            class={`${at >= 0 && n <= at ? "in" : ""} ${at >= 0 && n < at ? "far" : ""} ${n === at ? "on" : ""}`}
            aria-label={effort_name(level)}
            aria-pressed={n === at}
            title={effort_name(level)}
            onClick={() => onPick(level)}
          >
            <i />
          </button>
        ))}
      </div>
      <div class="pends">
        <span>{t("更快")}</span>
        <span>{t("更聪明")}</span>
      </div>
    </div>
  );
}

/** 速度：右边一排分段，悬停看说明；这个模型没有的灰着、点不了。 */
export function TierSection(props: { rows: { id: string; name: string; detail: string; usable: boolean }[]; now: string; onPick: (id: string) => void }) {
  const now = props.now || TIER_STANDARD;
  return (
    <div class="ptier">
      <span>{t("速度")}</span>
      <div class="seg">
        {props.rows.map((row) => (
          <button
            key={row.id}
            class={row.id === now ? "on" : ""}
            aria-pressed={row.id === now}
            disabled={!row.usable}
            title={row.detail || undefined}
            onClick={() => row.id !== now && props.onPick(row.id)}
          >
            {row.name}
          </button>
        ))}
      </div>
    </div>
  );
}

/** 几种权限模式各占一行：名字，下面是说明，现在的那种带勾。 */
export function ModesSection(props: { modes: ModeView[]; now: string; onPick: (id: string) => void }) {
  return (
    <div class="pmodes">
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
