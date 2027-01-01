// 编辑定时任务的「前后步骤」「运行规则」两页。步骤有哪些、每步写什么由核心算（`Look`）。
import { useEffect, useRef, useState } from "preact/hooks";
import { sentences, t, tf } from "./i18n";
import { Icon } from "./icons";
import { dragImage, PresetIcon } from "./ManagePresets";
import { PluginForm, sourceOf, typedOf } from "./PluginForm";
import { PluginMark } from "./pluginMark";
import { Check, Drop, Label, Lacking, Line, Mark, nextUid, Note, picks, Seg } from "./taskParts";
import type { Draft, Filling, KindChoice, Look, Rule, RulesDraft, StepRow, When } from "./taskParts";
import { menu } from "./ui";

/** 步骤自上而下执行，运行的内容夹在中间。 */
export function StepsPage(props: {
  draft: Draft;
  look: Look;
  /** 展开着设置的是哪一步（`uid`）；0 是没有 */
  open: number;
  onOpen: (uid: number) => void;
  set: (change: Partial<Draft>) => void;
  onContent: () => void;
  onLeave: (to: string) => void;
}) {
  const { draft, look } = props;
  const [drag, setDrag] = useState<{ when: When; from: number; over: number } | null>(null);
  const kind = look.jobs.find((one) => one.key === draft.job.key);
  const part = (when: When, name: string, note: string) => {
    const list = draft[when];
    const rows = look[when];
    const put = (next: Filling[]) => props.set({ [when]: next });
    const move = (from: number, to: number) => {
      const next = [...list];
      next.splice(to, 0, ...next.splice(from, 1));
      put(next);
    };
    const add = (one: KindChoice) => {
      const uid = nextUid();
      const next = [...list];
      next.splice(one.at, 0, { key: one.key, values: {}, uid });
      put(next);
      props.onOpen(uid);
    };
    const choices = when === "before" ? look.add_before : look.add_after;
    return (
      <div class="te-sec">
        <div class="te-row">
          <Label>{name}</Label>
          {list.length > 0 && (
            <span class="te-note ted-hint" title={note}>
              {note}
            </span>
          )}
          <span class="sp" />
          <button
            class="btn h24"
            onClick={(event) =>
              menu(
                event.currentTarget,
                choices.map((one) => ({
                  text: one.name,
                  ...(one.mark.name ? { icon: one.mark.name } : { lead: <PluginMark svg={one.mark.svg} /> }),
                  trail: one.blocked || one.by,
                  disabled: one.blocked !== "",
                  run: () => add(one),
                })),
                { end: true, min: 260 },
              )
            }
          >
            <Icon name="plus" />
            {t("添加步骤")}
          </button>
        </div>
        {list.length > 0 && (
          <div class="ted-list">
            {list.map((one, at) => (
              <Row
                key={one.uid}
                when={when}
                one={one}
                row={rows[at]}
                first={at === 0}
                last={at === list.length - 1}
                open={one.uid === props.open}
                moving={drag?.when === when && drag.from === at}
                over={drag?.when === when && drag.over === at && drag.from !== at ? (at < drag.from ? "up" : "dn") : ""}
                onOpen={() => props.onOpen(one.uid === props.open ? 0 : one.uid!)}
                onChange={(next) => put(list.map((old, i) => (i === at ? next : old)))}
                onMove={(step) => move(at, at + step)}
                onDrop={() => put(list.filter((_, i) => i !== at))}
                onLeave={props.onLeave}
                drag={{
                  start: () => setDrag({ when, from: at, over: at }),
                  end: () => setDrag(null),
                  over: (event) => {
                    if (drag?.when !== when) return;
                    event.preventDefault();
                    if (drag.over !== at) setDrag({ ...drag, over: at });
                  },
                  drop: (event) => {
                    if (drag?.when !== when) return;
                    event.preventDefault();
                    if (drag.from !== at) move(drag.from, at);
                    setDrag(null);
                  },
                }}
              />
            ))}
          </div>
        )}
      </div>
    );
  };
  return (
    <>
      {part("before", t("运行前"), t("任一步失败则不运行"))}
      <div class="te-sec">
        <Label>{t("运行")}</Label>
        <button class="ted-core" title={t("编辑运行内容")} onClick={props.onContent}>
          {look.run_icon ? <PresetIcon icon={look.run_icon} /> : kind && <Mark mark={kind.mark} />}
          <b>{look.run_name}</b>
          <small class={look.run_code ? "mono" : ""}>{look.run_text}</small>
        </button>
      </div>
      {part("after", t("运行后"), t("运行成功后执行，任一步失败则跳过其后的步骤"))}
    </>
  );
}

/** 一步：名字、一句话，点开是它的设置；移动、删除在悬停和展开时出现。 */
function Row(props: {
  when: When;
  one: Filling;
  row: StepRow;
  first: boolean;
  last: boolean;
  open: boolean;
  moving: boolean;
  over: string;
  onOpen: () => void;
  onChange: (one: Filling) => void;
  onMove: (step: number) => void;
  onDrop: () => void;
  onLeave: (to: string) => void;
  drag: { start: () => void; end: () => void; over: (event: DragEvent) => void; drop: (event: DragEvent) => void };
}) {
  const { one, row, open } = props;
  const box = useRef<HTMLDivElement>(null);
  // 展开了：光标放进头一格
  useEffect(() => {
    if (open) box.current?.querySelector<HTMLElement>("input:not([type=checkbox]), textarea")?.focus();
  }, [open, row.gone]);
  return (
    <div
      class={`ted-s ${open ? "open" : ""} ${row.gone ? "gone" : ""} ${props.moving ? "moving" : ""} ${props.over}`}
      onDragOver={props.drag.over}
      onDrop={props.drag.drop}
    >
      <div
        class="ted-h"
        draggable
        onDragStart={(event) => {
          event.dataTransfer?.setData("text/plain", row.name);
          dragImage(event, row.name);
          props.drag.start();
        }}
        onDragEnd={props.drag.end}
      >
        <span class="ted-g" title={t("拖动排序")}>
          <Icon name="grip" />
        </span>
        <button class="ted-b" aria-expanded={open} onClick={props.onOpen}>
          <Mark mark={row.mark} />
          <b>{row.name}</b>
          {/* 正在填的不催 */}
          {!row.gone &&
            (row.problem ? (
              !open && (
                <small class="bad" title={row.problem}>
                  {row.problem}
                </small>
              )
            ) : (
              <small class={row.code ? "mono" : ""} title={row.text}>
                {row.text}
              </small>
            ))}
        </button>
        {row.gone && <Lacking kind="step" plugin={row.plugin} id={row.key} onLeave={props.onLeave} />}
        <span class="ted-t">
          <button class={`ib ${props.first ? "off" : ""}`} title={t("上移")} onClick={() => props.onMove(-1)}>
            <Icon name="up" />
          </button>
          <button class={`ib ${props.last ? "off" : ""}`} title={t("下移")} onClick={() => props.onMove(1)}>
            <Icon name="dn" />
          </button>
          <button class="ib" title={t("删除")} onClick={props.onDrop}>
            <Icon name="x" />
          </button>
        </span>
      </div>
      {open && !row.gone && (
        <div class={`ted-set ${row.code ? "code" : ""}`} ref={box}>
          <PluginForm
            cells={row.cells}
            typed={one.typed ?? typedOf(row.cells)}
            source={row.plugin ? sourceOf("step", row.key) : undefined}
            onChange={(typed) => props.onChange({ ...one, typed })}
          />
          {row.note && <Note>{row.note}</Note>}
        </div>
      )}
    </div>
  );
}

/** 等不等、重试几次、哪些自动回答。只有 AI 程序会问人、有额度。 */
export function RulesPage(props: { draft: Draft; look: Look; set: (change: Partial<Draft>) => void }) {
  const { draft, look, set } = props;
  const { rules } = draft;
  const ai = !draft.job.key;
  const put = (change: Partial<RulesDraft>) => set({ rules: { ...rules, ...change } });
  const answer = (at: number, change: Partial<Rule>) => put({ answers: rules.answers.map((one, i) => (i === at ? { ...one, ...change } : one)) });
  const count = (label: string, value: string, change: (text: string) => void) => (
    <input class="field te-in ted-num" aria-label={label} inputMode="decimal" value={value} onInput={(event) => change(event.currentTarget.value)} />
  );
  const list = useRef<HTMLDivElement>(null);
  const added = useRef(false);
  useEffect(() => {
    if (added.current) [...(list.current?.querySelectorAll<HTMLElement>(".ted-r > input:first-of-type") ?? [])].at(-1)?.focus();
    added.current = false;
  }, [rules.answers.length]);
  const keep = <Drop name={ai ? t("保留会话") : t("保留输出")} label={look.keeps.find((one) => one.id === draft.keep)?.name ?? ""} items={() => picks(look.keeps, draft.keep, (id) => set({ keep: id }))} />;
  return (
    <>
      <div class="te-sec g8">
        {ai && (
          <Line label={t("等待回答")} note={look.wait_note}>
            <span class="ted-in">
              <Seg
                items={[
                  { id: false, name: t("一直等待") },
                  { id: true, name: t("限时") },
                ]}
                on={rules.limited}
                onPick={(limited) => put({ limited })}
              />
              {rules.limited && (
                <>
                  {count(t("限时"), rules.wait, (wait) => put({ wait }))}
                  <Drop label={look.units.find((one) => one.id === rules.unit)?.name ?? ""} items={() => picks(look.units, rules.unit, (unit) => put({ unit }))} />
                </>
              )}
            </span>
          </Line>
        )}
        {ai && (
          <Line label={t("额度用完")}>
            <Seg
              items={[
                { id: false, name: t("等待重置后继续") },
                { id: true, name: t("结束本次运行") },
              ]}
              on={rules.stop}
              onPick={(stop) => put({ stop })}
            />
          </Line>
        )}
        <Line label={t("运行失败")}>
          <span class="ted-in">
            <Seg
              items={[
                { id: false, name: t("不重试") },
                { id: true, name: t("重试") },
              ]}
              on={rules.retry}
              onPick={(retry) => put({ retry })}
            />
            {rules.retry && (
              <>
                {count(t("重试次数"), rules.times, (times) => put({ times }))}
                <span class="te-note">{t("次，间隔")}</span>
                {count(t("重试间隔"), rules.every, (every) => put({ every }))}
                <span class="te-note">{t("分钟|单位")}</span>
              </>
            )}
          </span>
        </Line>
        {look.stays ? (
          <Line label={t("保留会话")}>
            <span class="te-note ted-said">
              {sentences(
                t("回答完闲置 10 分钟后结束程序，仅保留最终画面，可在运行记录中继续对话。"),
                draft.keep > 0 ? tf("等待回答的最多保留 {n} 个，较早的将结束。", { n: draft.keep }) : "",
              )}
            </span>
          </Line>
        ) : (
          <Line label={ai ? t("保留会话") : t("保留输出")} note={ai ? t("较早的会话将结束，仅保留最终画面。") : undefined}>
            {keep}
          </Line>
        )}
        <Line label={t("通知|选项")} note={ai ? t("已开启通知时，等待确认、启动失败总会通知。") : t("已开启通知时，运行失败总会通知。")}>
          <Check on={draft.notify_done} onChange={(on) => set({ notify_done: on })}>
            {t("完成时通知")}
          </Check>
        </Line>
      </div>
      {ai && (
        <div class="te-sec">
          <div class="te-row">
            <Label>{t("自动回答")}</Label>
            {rules.answers.length > 0 && (
              <span class="te-note ted-hint" title={t("「拒绝」优先，其余自上而下匹配；均未匹配时等待回答")}>
                {t("「拒绝」优先，其余自上而下匹配；均未匹配时等待回答")}
              </span>
            )}
            <span class="sp" />
            <button
              class="btn h24"
              onClick={() => {
                const first = look.asks[0];
                added.current = true;
                put({ answers: [...rules.answers, { on: first.id, match: "", do: first.answers[0].id }] });
              }}
            >
              <Icon name="plus" />
              {t("添加规则")}
            </button>
          </div>
          {rules.answers.length > 0 && (
            <div class="ted-list rules" ref={list}>
              {rules.answers.map((one, at) => {
                const ask = look.asks.find((ask) => ask.id === one.on) ?? look.asks[0];
                return (
                  <div class="ted-r" key={at}>
                    <Drop
                      label={ask.name}
                      items={() =>
                        look.asks.map((next) => ({
                          text: next.name,
                          on: next.id === one.on,
                          run: () => next.id !== one.on && answer(at, { on: next.id, do: next.answers[0].id, text: "" }),
                        }))
                      }
                    />
                    <input
                      class={`field te-in ${ask.code ? "mono" : ""}`}
                      placeholder={ask.example}
                      spellcheck={false}
                      value={one.match}
                      onInput={(event) => answer(at, { match: event.currentTarget.value })}
                    />
                    <Drop label={ask.answers.find((say) => say.id === one.do)?.name ?? ""} items={() => picks(ask.answers, one.do, (id) => answer(at, { do: id, text: "" }))} />
                    {one.do === "reply" && (
                      <input class="field te-in" placeholder={t("回复内容")} value={one.text ?? ""} onInput={(event) => answer(at, { text: event.currentTarget.value })} />
                    )}
                    <button class="ib" title={t("删除")} onClick={() => put({ answers: rules.answers.filter((_, i) => i !== at) })}>
                      <Icon name="x" />
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </>
  );
}
