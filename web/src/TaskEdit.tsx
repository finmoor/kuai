// 新建、编辑定时任务：920 宽的对话框，左边四页（运行内容、运行时间、前后步骤、运行规则），每页下面写着现在的设置。
// 能选什么、将运行什么、能不能存都问核心（`task_draft`、`task_look`、`task_models`、`task_save`），和电脑版、命令行
// 是同一套规矩。后两页在 TaskSteps.tsx。
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { trigger_build, trigger_draft } from "./core/fr_web";
import { t, tf, tk } from "./i18n";
import { Icon } from "./icons";
import { PresetIcon } from "./ManagePresets";
import { PluginForm, sourceOf, typedOf, type Typed } from "./PluginForm";
import { pickRunner, RunnerForm, runnerItems, type Boxes } from "./Runner";
import { arrived, call, can, connection, core, generation, go, tasks, tick, type Call } from "./state";
import "./taskEdit.css";
import { Check, Chip, COMMAND, Drop, Label, Lacking, Line, Mark, nextUid, Note, picks, Seg, WORKTREE } from "./taskParts";
import type { Draft, Filling, Kind, Look, Page } from "./taskParts";
import { RulesPage, StepsPage } from "./TaskSteps";
import { hasTriggers, loadTriggers, triggers, type TriggerDraft } from "./triggers";
import { attempt, autofocus, Cancel, Dialog, fail, menu, reason, type MenuEntry, useChanged } from "./ui";

/** 模型一块（核心的 `task_form::ModelsView`）。 */
interface ModelsView {
  chips: string[];
  total: number;
  status: string;
  loading: boolean;
  groups: { name: string; models: { id: string; name: string }[] }[];
  empty: string;
  source: string;
  reload: boolean;
  ask: Call | null;
}

type ListIn = { state: "loading" } | { state: "failed"; err: string } | { state: "ready"; list: unknown };

/** 没填对的（核心的 `task_form::Miss`）：在哪一页、哪一步（「before/0」，不是步骤的是空的）。 */
interface Miss {
  error: string;
  page: Page;
  step: string;
}

/** 触发器：选的哪一种（空的是不使用）、各种填着的 */
interface Picked {
  key: string;
  typed: Record<string, Typed>;
}

/** 填到哪了 */
interface Kept {
  draft: Draft;
  /** 换过的运行内容各自填着的，换回来还在 */
  jobs: Record<string, Filling>;
  /** 换过的运行环境也是 */
  boxes: Boxes;
  /** 没动过的是 null，照任务原来的 */
  trigger: Picked | null;
  page: Page;
  /** 展开着的是哪一步 */
  open: number;
  /** 去别的页之前就改过 */
  changed: boolean;
}

const PAGES: [Page, string, string][] = [
  ["content", "bolt", tk("运行内容")],
  ["time", "clock", tk("运行时间")],
  ["steps", "route", tk("前后步骤")],
  ["rules", "sliders", tk("运行规则")],
];

/** 从编辑框里去别的页（管理预设、安装插件）时留下的：退回来接着填 */
let parked: { at: string; kept: Kept } | null = null;
const address = () => location.pathname + location.search;

/** 模型多于这么多个时列表上面有搜索框（同电脑版 `SEARCH_FROM`） */
const SEARCH_FROM = 12;
/** 表达式那里给的几个例子（同电脑版 `examples`） */
const EXAMPLES: [string, string][] = [
  [tk("每 30 分钟"), "*/30 * * * *"],
  [tk("工作日 09:00、18:00"), "0 9,18 * * 1-5"],
  [tk("每月 1 日 03:00"), "0 3 1 * *"],
];

/** `id` 空着是新建；`from` 是「设为定时任务…」的会话（带入仓库 `repo`、预设）；`copy` 是「复制为新任务…」的任务。
 * `host`：这台主机的名称。盖在下面的页（任务详情、任务列表）上；关上回上一页，存好进任务详情。 */
export function TaskEdit(props: { id?: string; from?: string; repo?: string; copy?: string; host: string }) {
  const host = core();
  const [back] = useState(() => {
    const kept = parked?.at === address() ? parked.kept : null;
    parked = null;
    return kept;
  });
  // 预设、仓库、要编辑或复制的任务都等主机推来才读得到（直接开这一页、刷新的）
  const source = props.id ?? props.copy;
  const loaded = arrived.value && (!source || tasks.value.some((task) => task.id === source));
  const first = useMemo((): Kept | null => {
    if (back) return back;
    if (!host || !loaded) return null;
    const fresh = (text: string): Draft => {
      const draft = JSON.parse(text) as Draft;
      const marked = (list: Filling[]) => list.map((one) => ({ ...one, uid: nextUid() }));
      return { ...draft, before: marked(draft.before), after: marked(draft.after) };
    };
    const kept = (draft: Draft): Kept => ({ draft, jobs: {}, boxes: {}, trigger: null, page: "content", open: 0, changed: false });
    try {
      if (props.copy && !props.id) {
        // 复制：照原任务填好，另起名字（同电脑版「{name} 副本」）
        const draft = fresh(host.task_draft(props.copy));
        return kept({ ...draft, id: "", base: null, copy: props.copy, name: tf("{name} 副本", { name: draft.name }), trust_on_save: true });
      }
      return kept(fresh(props.from && !props.id ? host.task_draft_from(props.from, props.repo ?? "") : host.task_draft(props.id ?? "")));
    } catch {
      return null;
    }
  }, [host, loaded, props.id, props.from, props.copy]);
  if (!first) return null;
  const close = (saved?: string) => {
    if (saved) go(`/tasks/${encodeURIComponent(saved)}`, true);
    else if (history.length > 1) history.back();
    else go(props.id ? `/tasks/${encodeURIComponent(props.id)}` : "/tasks", true);
  };
  return <Form key={props.id ?? ""} first={first} host={props.host} onClose={close} />;
}

function Form(props: { first: Kept; host: string; onClose: (saved?: string) => void }) {
  const host = core();
  const { first } = props;
  const [draft, setDraft] = useState(first.draft);
  const [jobs, setJobs] = useState(first.jobs);
  const boxes = useRef(first.boxes);
  const [trigger, setTrigger] = useState(first.trigger);
  const [page, setPage] = useState(first.page);
  const [open, setOpen] = useState(first.open);
  const [miss, setMiss] = useState<Miss | null>(null);
  const [busy, setBusy] = useState(false);
  // 「常用」里选的那种（切到「高级」再切回来还是它，同电脑版）
  const [common, setCommon] = useState<Kind>(first.draft.kind === "cron" ? "daily" : first.draft.kind);
  // 信没信任是问主机问来的，不算改过
  const changed = useChanged([{ ...draft, untrusted: false }, trigger]) || first.changed;
  useEffect(loadTriggers, [generation.value]);
  const beat = tick.value;
  const look = useMemo(
    () => (host ? (JSON.parse(host.task_look(JSON.stringify(draft), props.host)) as Look) : null),
    [host, draft, beat],
  );
  const known = triggers.value?.now;
  const hung = useMemo(() => (known ? (JSON.parse(trigger_draft(JSON.stringify(known), JSON.stringify(draft.on))) as TriggerDraft) : null), [known, draft.on]);
  const set = (change: Partial<Draft>) => {
    setDraft((now) => ({ ...now, ...change }));
    setMiss(null);
  };

  // 程序会问信任、选了仓库：问主机信没信任（同电脑版 `sync_lookups`），没信任的位置下面提示
  const trustKey = look?.trust ? JSON.stringify(look.trust.ask) : "";
  useEffect(() => {
    const mark = (untrusted: boolean) => setDraft((now) => (now.untrusted === untrusted ? now : { ...now, untrusted }));
    if (!look?.trust) return mark(false);
    let gone = false;
    call<{ trusted?: boolean | null }>("trust.get", look.trust.ask).then(
      (state) => !gone && mark(state.trusted === false),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [trustKey, generation.value]);

  if (!host || !look) return null;

  const save = async (run: boolean) => {
    if (busy) return;
    let on = draft.on;
    let wrong = "";
    if (trigger && known) {
      const typed = JSON.stringify(trigger.typed[trigger.key] ?? {});
      const built = JSON.parse(trigger_build(JSON.stringify(known), trigger.key, typed, JSON.stringify(on))) as { ok?: object | null; error?: string };
      if (built.error !== undefined) wrong = built.error;
      else on = built.ok ?? null;
    }
    const out = JSON.parse(host.task_save(JSON.stringify({ ...draft, on }), Date.now())) as Miss & { ok?: { call: Call; id: string } };
    // 照页的先后说头一处没填对的
    const bad = !out.ok && out.page === "content" ? out : wrong ? { error: wrong, page: "time" as Page, step: "" } : out.ok ? null : out;
    if (bad || !out.ok) {
      setMiss(bad);
      if (bad) setPage(bad.page);
      const [when, at] = (bad?.step ?? "").split("/");
      if (when === "before" || when === "after") setOpen(draft[when][Number(at)]?.uid ?? 0);
      return;
    }
    const saved = out.ok;
    setBusy(true);
    const done = await attempt(() => call(saved.call.method, saved.call.params));
    setBusy(false);
    if (!done) return;
    // 勾着「保存时信任此目录」：存好就信任，不等运行时（同电脑版 `save`）
    if (draft.untrusted && draft.trust_on_save && look.trust) {
      call("trust.grant", look.trust.ask).catch((err) => fail(tf("任务已保存，信任目录失败：{err}", { err: reason(err) })));
    }
    // 试运行：发出去就关，不等结果
    if (run) void attempt(() => call("task.run", { id: saved.id }));
    loadTriggers();
    props.onClose(saved.id);
  };
  const leave = (to: string) => {
    parked = { at: address(), kept: { draft, jobs, boxes: boxes.current, trigger, page, open, changed } };
    go(to);
  };

  // 时间后面写上触发器；手动的只写触发器
  const hooked = hung?.choices.find((one) => one.key === (trigger?.key ?? hung.key))?.name ?? "";
  const at = look.briefs.time || (look.kinds.find((one) => one.id === draft.kind)?.name ?? "");
  const briefs = { ...look.briefs, time: !hooked ? at : draft.kind === "manual" ? hooked : `${at} · ${hooked}` };
  const pages: Record<Page, ComponentChildren> = {
    content: (
      <ContentPage
        draft={draft}
        look={look}
        host={props.host}
        set={set}
        onJob={(key) => {
          setJobs({ ...jobs, [draft.job.key]: draft.job });
          set({ job: jobs[key] ?? { key, values: {} } });
        }}
        onRunner={(key) => {
          const { cells, key: old } = look.runner;
          if (old) boxes.current[old] = draft.runner?.typed ?? typedOf(cells);
          set({ runner: pickRunner(key, look.runner, boxes.current) });
        }}
        onLeave={leave}
      />
    ),
    time: (
      <TimePage draft={draft} look={look} common={common} onCommon={setCommon} set={set}>
        {hasTriggers() && (
          <TriggerSection
            draft={hung}
            timed={draft.kind !== "manual"}
            now={trigger}
            onChange={(next) => {
              setTrigger(next);
              setMiss(null);
            }}
          />
        )}
      </TimePage>
    ),
    steps: <StepsPage draft={draft} look={look} open={open} onOpen={setOpen} set={set} onContent={() => setPage("content")} onLeave={leave} />,
    rules: <RulesPage draft={draft} look={look} set={set} />,
  };

  return (
    <Dialog title={draft.id ? t("编辑定时任务") : t("新建定时任务")} width={920} class="ted-dlg" changed={changed} closable={!busy} onClose={() => props.onClose()}>
      <div class="ted-box">
        <div class="ted-nav" role="tablist">
          {PAGES.map(([id, icon, name]) => (
            <button
              key={id}
              class={`ted-n ${id === page ? "on" : ""}`}
              role="tab"
              aria-selected={id === page}
              title={briefs[id]}
              onClick={() => {
                setPage(id);
                if (miss && miss.page !== id) setMiss(null);
              }}
            >
              <Icon name={icon} />
              <span>
                <b>{t(name)}</b>
                <small>{briefs[id]}</small>
              </span>
              {miss?.page === id && <i />}
            </button>
          ))}
        </div>
        {/* 都画着，只露出一页：换过去再回来，滚到哪、读到的模型都还在 */}
        {PAGES.map(([id]) => (
          <div key={id} class="ted-page" role="tabpanel" hidden={id !== page}>
            {pages[id]}
          </div>
        ))}
      </div>
      <div class="dbtns">
        {/* 写在按钮左边（同电脑版）：表单比窗口高，写在表单里会落在看不见的地方 */}
        {miss && (
          <div class="te-problem" role="alert">
            {miss.error}
          </div>
        )}
        <Cancel disabled={busy} />
        <button class="btn" disabled={busy} onClick={() => void save(true)}>
          <Icon name="play" />
          {t("保存并试运行")}
        </button>
        <button class="btn pri" disabled={busy} onClick={() => void save(false)}>
          {busy && <i class="spin sm" />}
          {t("保存")}
        </button>
      </div>
    </Dialog>
  );
}

/** 运行内容：叫什么、在哪运行、运行什么。AI 程序的选预设、模型、写提示词；命令写几行；插件带来的照它声明的填。 */
function ContentPage(props: {
  draft: Draft;
  look: Look;
  host: string;
  set: (change: Partial<Draft>) => void;
  onJob: (key: string) => void;
  onRunner: (key: string) => void;
  onLeave: (to: string) => void;
}) {
  const { draft, look, set } = props;
  const { job } = draft;
  const box = look.runner;
  const why = box.problem || (box.key ? "" : box.blocked);
  const repo = look.repos.find((one) => one.path === draft.repo) ?? null;
  const kind = look.jobs.find((one) => one.key === job.key);
  const typed = job.typed ?? typedOf(look.job_cells);
  const line = look.job_cells[0];
  return (
    <>
      <div class="ted-two">
        <div class="te-sec">
          <Label>{t("名称")}</Label>
          <input
            class="field te-in"
            ref={autofocus}
            aria-label={t("名称")}
            placeholder={t("例如 每日提交评审")}
            value={draft.name}
            onInput={(event) => set({ name: event.currentTarget.value })}
          />
        </div>
        <div class="te-sec">
          <Label>{t("位置")}</Label>
          <div class="te-row">
            <span class="te-host" title={t("任务由此主机保存和运行")}>
              <Icon name="server" />
              <span>{props.host}</span>
            </span>
            <Drop
              name={t("位置")}
              label={repo ? repo.name : draft.repo || t("不选仓库")}
              size={{ max: 360 }}
              items={() => [
                {
                  text: t("不选仓库"),
                  trail: t("在任务目录中运行"),
                  on: !draft.repo,
                  // 没有仓库就没有工作树可建
                  run: () => set({ repo: "", before: draft.before.filter((one) => one.key !== WORKTREE) }),
                },
                ...(look.repos.length > 0 ? [{ sep: true } as MenuEntry] : []),
                ...look.repos.map((one) => ({ text: one.name, on: one.path === draft.repo, run: () => set({ repo: one.path }) })),
              ]}
            />
          </div>
          {!draft.repo && look.place_note && connection() && <Note>{look.place_note}</Note>}
        </div>
      </div>
      {draft.repo && draft.untrusted && look.trust && (
        <div class="te-trust">
          <div class="te-tt">
            <Icon name="shieldAlert" />
            <span>{look.trust.text}</span>
          </div>
          <div class="te-tc">
            <Check on={draft.trust_on_save} onChange={(on) => set({ trust_on_save: on })}>
              {t("保存时信任此目录")}
            </Check>
          </div>
          <div class="te-ta">{look.trust.after}</div>
        </div>
      )}
      {box.shown && (
        <div class="te-sec">
          <div class="ted-env">
            <div class="te-sec">
              <Label>{t("运行环境|字段")}</Label>
              <button
                class="btn h24 te-drop"
                disabled={!box.key && Boolean(box.blocked)}
                title={box.name}
                aria-label={`${t("运行环境|字段")} ${box.name}`}
                onClick={(event) => menu(event.currentTarget, runnerItems(box, props.onRunner))}
              >
                <Mark mark={box.mark} />
                <span class="te-dl">{box.name}</span>
                <Icon name="down" class="pcaret" />
              </button>
            </div>
            {box.gone ? (
              <div class="ted-lack">
                <Icon name="unplug" />
                <Lacking kind="runner" plugin={box.plugin} id={box.key} onLeave={props.onLeave} />
              </div>
            ) : (
              <RunnerForm look={box} now={draft.runner} tried={false} onChange={(runner) => set({ runner })} />
            )}
          </div>
          {why && <Note tone={box.problem ? "bad" : undefined}>{why}</Note>}
        </div>
      )}
      <div class="te-sec">
        <Label>{t("运行内容")}</Label>
        <div class="te-wrap">
          {look.jobs.map((one) => (
            <button
              key={one.key}
              class={`te-chip te-preset ${one.key === job.key ? "on" : ""}`}
              aria-pressed={one.key === job.key}
              title={one.by ? tf("由插件「{name}」提供", { name: one.by }) : undefined}
              onClick={() => one.key !== job.key && props.onJob(one.key)}
            >
              <Mark mark={one.mark} />
              {one.name}
            </button>
          ))}
        </div>
      </div>
      {!job.key ? (
        <Program draft={draft} look={look} host={props.host} set={set} onLeave={props.onLeave} />
      ) : kind?.gone ? (
        <div class="ted-lack">
          <Icon name="unplug" />
          <Lacking kind="job" plugin={kind.plugin} id={job.key} onLeave={props.onLeave} />
        </div>
      ) : job.key === COMMAND && line ? (
        <div class="te-sec">
          <Label>{line.label}</Label>
          <textarea
            class="field te-prompt mono ted-cmd"
            aria-label={line.label}
            placeholder={line.placeholder}
            spellcheck={false}
            value={typed[line.id] ?? ""}
            onInput={(event) => set({ job: { ...job, typed: { ...typed, [line.id]: event.currentTarget.value } } })}
          />
          <Note>{look.job_note}</Note>
        </div>
      ) : (
        <div class="ted-job">
          <PluginForm key={job.key} cells={look.job_cells} typed={typed} source={sourceOf("job", job.key)} onChange={(typed) => set({ job: { ...job, typed } })} />
        </div>
      )}
    </>
  );
}

/** 运行的是 AI 程序：预设、模型、思考深度、需要确认时、提示词、将运行的命令。 */
function Program(props: { draft: Draft; look: Look; host: string; set: (change: Partial<Draft>) => void; onLeave: (to: string) => void }) {
  const { draft, look, set } = props;
  return (
    <>
      <div class="te-sec">
        <div class="te-row">
          <Label>{t("终端预设")}</Label>
          <span class="sp" />
          <button class="te-link" onClick={() => props.onLeave("/manage/presets")}>
            {t("管理预设…")}
          </button>
        </div>
        <div class="te-wrap">
          {look.presets.map((one) => (
            <button
              key={one.id}
              class={`te-chip te-preset ${one.id === draft.preset ? "on" : ""}`}
              aria-pressed={one.id === draft.preset}
              title={one.gone ? t("预设已删除，任务保留原命令") : undefined}
              onClick={() => {
                if (one.id === draft.preset) return;
                // 换到另一个程序：模型是各家自己的名字，清掉；同一种写法的留着（同电脑版）
                const was = look.presets.find((p) => p.id === draft.preset);
                set(was?.tool === one.tool ? { preset: one.id } : { preset: one.id, model: "" });
              }}
            >
              <PresetIcon icon={one.icon} />
              {one.name}
            </button>
          ))}
        </div>
      </div>
      <div class="ted-two">
        <ModelSection draft={draft} look={look} host={props.host} onModel={(model) => set({ model })} />
        <div class="te-col">
          <div class="te-sec">
            <Label>{t("思考深度")}</Label>
            <div class="te-row">
              <Seg items={look.effort_items} on={look.effort_now} disabled={!look.effort_usable} onPick={(effort) => set({ effort })} />
            </div>
            {look.effort_tip && <Note>{look.effort_tip}</Note>}
          </div>
          <div class="te-sec">
            <Label>{t("需要确认时")}</Label>
            <div class="te-row">
              <Drop
                name={t("需要确认时")}
                label={look.confirm_name}
                disabled={!look.model_usable}
                items={() =>
                  look.confirm_items.map((one) => ({ text: one.name, on: one.id === draft.confirm, disabled: !one.usable, run: () => set({ confirm: one.id }) }))
                }
              />
            </div>
            {!draft.custom && look.confirm_tip && <Note>{look.confirm_tip}</Note>}
          </div>
        </div>
      </div>
      <div class="te-sec ted-grow">
        <Label>{t("提示词")}</Label>
        <textarea class="field te-prompt" aria-label={t("提示词")} value={draft.prompt} onInput={(event) => set({ prompt: event.currentTarget.value })} />
        <Note>{t("任务无人值守。请写明范围和限制，例如「只读，不提交」。")}</Note>
      </div>
      <Command draft={draft} look={look} set={set} />
    </>
  );
}

/** 运行时间：什么时候、触发器（`children`）、错过了和上一次没跑完时怎么办。 */
function TimePage(props: {
  draft: Draft;
  look: Look;
  common: Kind;
  onCommon: (kind: Kind) => void;
  set: (change: Partial<Draft>) => void;
  children: ComponentChildren;
}) {
  const { draft, look, set } = props;
  const advanced = draft.kind === "cron";
  const needsTime = !advanced && draft.kind !== "hourly" && draft.kind !== "manual";
  return (
    <>
      <div class="te-sec">
        <div class="te-row">
          <Label>{t("时间")}</Label>
          <span class="sp" />
          <Seg
            items={[
              { id: false, name: t("常用") },
              { id: true, name: t("高级") },
            ]}
            on={advanced}
            onPick={(on) => set(on ? { kind: "cron", cron: look.cron_text || draft.cron } : { kind: props.common })}
          />
        </div>
        <div class="te-sec g8">
          {advanced ? (
            <>
              <div class="te-row g10">
                <input
                  class="field te-in mono te-cron"
                  aria-label={t("时间")}
                  value={draft.cron}
                  spellcheck={false}
                  onInput={(event) => set({ cron: event.currentTarget.value })}
                />
                <ZonePick look={look} draft={draft} set={set} />
                <span class="te-note mono">{t("分 时 日 月 周")}</span>
              </div>
              <div class="te-wrap">
                {EXAMPLES.map(([label, expr]) => (
                  <Chip key={expr} text={t(label)} title={expr} onClick={() => set({ cron: expr })} />
                ))}
              </div>
              {look.next.length > 0 && <Coming look={look} />}
              {look.busy_note && <Note tone="warn">{look.busy_note}</Note>}
            </>
          ) : (
            <>
              <div class="te-row">
                <Seg
                  items={look.kinds.filter((one) => one.id !== "cron")}
                  on={draft.kind}
                  onPick={(kind) => {
                    props.onCommon(kind);
                    set({ kind });
                  }}
                />
              </div>
              {draft.kind !== "manual" && (
                <div class="te-row te-wrap g8">
                  {draft.kind === "once" && (
                    <input class="field te-in te-date" aria-label={t("日期")} value={draft.date} onInput={(event) => set({ date: event.currentTarget.value })} />
                  )}
                  {needsTime && (
                    <input class="field te-in te-time" aria-label={t("时间")} value={draft.time} onInput={(event) => set({ time: event.currentTarget.value })} />
                  )}
                  {needsTime && <ZonePick look={look} draft={draft} set={set} />}
                  {draft.kind === "weekly" &&
                    look.weekdays.map((day) => {
                      const on = draft.days.includes(day.id);
                      return (
                        <Chip
                          key={day.id}
                          text={day.name}
                          on={on}
                          onClick={() => set({ days: on ? draft.days.filter((one) => one !== day.id) : [...draft.days, day.id] })}
                        />
                      );
                    })}
                  {draft.kind === "hourly" && <span class="te-note">{t("每小时整点运行")}</span>}
                </div>
              )}
            </>
          )}
          {look.schedule_problem && <Note tone="bad">{look.schedule_problem}</Note>}
          {look.other_time && <Note>{look.other_time}</Note>}
          {look.next_time && !advanced && <Note>{look.next_time}</Note>}
        </div>
      </div>
      {props.children}
      <div class="te-sec g8">
        <Line label={t("错过运行时间")} note={draft.missed === "skip" ? t("停机不超过 3 分钟时仍会运行") : undefined}>
          <Drop
            name={t("错过运行时间")}
            label={look.missed.find((one) => one.id === draft.missed)?.name ?? ""}
            items={() => picks(look.missed, draft.missed, (missed) => set({ missed }))}
          />
        </Line>
        <Line label={t("上一次仍在运行")}>
          <Drop
            name={t("上一次仍在运行")}
            label={look.overlap.find((one) => one.id === draft.overlap)?.name ?? ""}
            items={() => picks(look.overlap, draft.overlap, (overlap) => set({ overlap }))}
          />
        </Line>
      </div>
    </>
  );
}

/** 时间按谁的时区；两边一样的、旧版的主机不用选。 */
function ZonePick(props: { look: Look; draft: Draft; set: (change: Partial<Draft>) => void }) {
  const { zones } = props.look;
  if (zones.length < 2 || !can("task_zone")) return null;
  const now = zones.find((one) => one.value === props.draft.zone) ?? zones[0];
  const items = zones.map((one) => ({ id: one.value, name: `${one.label} ${one.offset}` }));
  return <Drop name={t("时区")} label={`${now.label} ${now.offset}`} items={() => picks(items, now.value, (zone) => props.set({ zone }))} />;
}

/** 表达式接下来几次：两边的钟不一样时各一栏。 */
function Coming(props: { look: Look }) {
  const { next, mine } = props.look;
  const two = next.some((one) => one.host);
  return (
    <div class="te-next">
      <div>
        <span>{two ? mine : t("接下来")}</span>
        {next.map((one) => (
          <b key={one.mine}>{one.mine}</b>
        ))}
      </div>
      {two && (
        <div>
          <span>{t("主机")}</span>
          {next.map((one) => (
            <span key={one.mine}>{one.host}</span>
          ))}
        </div>
      )}
    </div>
  );
}

/** 触发器（同电脑版 `trigger.rs`）：选哪一种，下面是它要填的；和时间并存。 */
function TriggerSection(props: { draft: TriggerDraft | null; timed: boolean; now: Picked | null; onChange: (next: Picked) => void }) {
  const got = triggers.value;
  const { draft } = props;
  const now = props.now ?? { key: draft?.key ?? "", typed: {} };
  const picked = draft?.choices.find((one) => one.key === now.key);
  // 换过去时先带上框里现有的（默认值、任务原来填着的）
  const pick = (key: string) => {
    const cells = draft?.choices.find((one) => one.key === key)?.cells ?? [];
    props.onChange({ key, typed: { ...now.typed, [key]: now.typed[key] ?? typedOf(cells) } });
  };
  return (
    <div class="te-sec">
      <Label>{t("触发器")}</Label>
      <div class="te-row">
        <Drop
          name={t("触发器")}
          label={got ? picked?.name ?? t("不使用") : t("正在读取…")}
          disabled={!draft}
          items={() => [
            { text: t("不使用"), on: !now.key, run: () => pick("") },
            ...(draft?.choices ?? []).map((one) => ({ text: one.name, on: one.key === now.key, run: () => pick(one.key) })),
          ]}
        />
      </div>
      {got?.error && <Note>{got.error}</Note>}
      {picked && picked.cells.length > 0 && (
        <PluginForm
          key={now.key}
          above
          cells={picked.cells}
          typed={now.typed[now.key] ?? typedOf(picked.cells)}
          source={sourceOf("trigger", now.key)}
          onChange={(typed) => props.onChange({ key: now.key, typed: { ...now.typed, [now.key]: typed } })}
        />
      )}
      {picked && props.timed && <Note>{t("仅由触发器运行时，时间请选择「手动」。")}</Note>}
    </div>
  );
}

/** 模型（同电脑版 `render_model`）：输入框（可以自己写完整名称），下面直接点的几个、「全部 N」；有列表的输入框右边
 * 一个箭头，列表从输入框左下角展开、和它一样宽。 */
function ModelSection(props: { draft: Draft; look: Look; host: string; onModel: (model: string) => void }) {
  const { draft, look } = props;
  const host = core();
  const [list, setList] = useState<ListIn>({ state: "loading" });
  const [refreshing, setRefreshing] = useState(false);
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const now = Math.floor(Date.now() / 1000);
  const view = host ? (JSON.parse(host.task_models(JSON.stringify(draft), props.host, JSON.stringify(list), query, now)) as ModelsView) : null;
  const ask = view?.ask ? JSON.stringify(view.ask) : "";
  // 选的程序变了：去主机上读
  const read = (params: object, refresh: boolean) =>
    call(view!.ask!.method, refresh ? { ...params, refresh: true } : params).then(
      (got) => setList({ state: "ready", list: got }),
      (err) => !refresh && setList({ state: "failed", err: reason(err) }),
    );
  useEffect(() => {
    if (!view?.ask) return;
    let gone = false;
    setList({ state: "loading" });
    call(view.ask.method, view.ask.params).then(
      (got) => !gone && setList({ state: "ready", list: got }),
      (err) => !gone && setList({ state: "failed", err: reason(err) }),
    );
    return () => {
      gone = true;
    };
  }, [ask, generation.value]);
  // 列表贴着输入框下面，不被对话框的滚动区裁掉：按输入框的位置画在最上层，滚动、缩放窗口时跟着
  const [at, setAt] = useState<{ left: number; top: number; width: number; max: number } | null>(null);
  useLayoutEffect(() => {
    if (!open) return setAt(null);
    const place = () => {
      const box2 = box.current?.getBoundingClientRect();
      if (box2) setAt({ left: box2.left, top: box2.bottom + 4, width: box2.width, max: Math.max(160, Math.min(340, window.innerHeight - box2.bottom - 12)) });
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open]);
  // 列表开着：点在外面、Esc 关上（Esc 不关对话框）
  useEffect(() => {
    if (!open) return setQuery("");
    const down = (event: MouseEvent) => {
      // 「全部 N」自己开关列表
      const target = event.target as Element;
      if (!box.current?.contains(target) && !target.closest?.(".te-mall")) setOpen(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      setOpen(false);
    };
    window.addEventListener("mousedown", down, true);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("mousedown", down, true);
      window.removeEventListener("keydown", key, true);
    };
  }, [open]);
  if (!view) return null;
  const listed = view.total > 0 && !draft.custom;
  const pick = (id: string) => {
    props.onModel(id);
    setOpen(false);
  };
  const reload = async () => {
    if (!view.ask || refreshing) return;
    // 重新读取时照旧列着上次读到的，底下转圈
    setRefreshing(true);
    if (list.state !== "ready") setList({ state: "loading" });
    await read(view.ask.params as object, list.state === "ready");
    setRefreshing(false);
  };
  const first = view.groups[0]?.models[0];
  return (
    <div class="te-sec">
      <Label>{t("模型")}</Label>
      <div class={`te-model ${draft.custom ? "faded" : ""}`} ref={box}>
        <input
          class="field te-in mono"
          aria-label={t("模型")}
          placeholder={draft.custom ? undefined : t("留空使用程序设置")}
          value={draft.model}
          disabled={!look.model_usable}
          spellcheck={false}
          onInput={(event) => props.onModel(event.currentTarget.value)}
        />
        {listed && (
          <button class="ib te-arrow" title={t("全部模型")} onClick={() => setOpen(!open)}>
            <Icon name="down" />
          </button>
        )}
        {listed && open && at && (
          <div class="te-mlist" style={{ left: `${at.left}px`, top: `${at.top}px`, width: `${at.width}px`, maxHeight: `${at.max}px` }}>
            {view.total > SEARCH_FROM && (
              <div class="te-msrch">
                <input
                  class="field te-in"
                  ref={autofocus}
                  value={query}
                  onInput={(event) => setQuery(event.currentTarget.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && first) {
                      event.preventDefault();
                      pick(first.id);
                    }
                  }}
                />
              </div>
            )}
            <div class={`te-mscroll ${view.total > SEARCH_FROM ? "" : "pt"}`}>
              {view.groups.length === 0 && view.empty && <div class="te-mempty">{view.empty}</div>}
              {view.groups.map((group) => (
                <div key={group.name}>
                  {group.name && <div class="te-mgh">{group.name}</div>}
                  {group.models.map((model) => {
                    const on = model.id === draft.model.trim();
                    return (
                      <button key={model.id} class={`te-mrow ${on ? "on" : ""}`} onClick={() => pick(model.id)}>
                        <span class="mono">{model.id}</span>
                        <span class="sp" />
                        <span class="te-mn">{model.name}</span>
                        {on && <Icon name="check" />}
                      </button>
                    );
                  })}
                </div>
              ))}
            </div>
            {(view.source || view.reload) && (
              <div class="te-mfoot">
                <span class="te-msrc">{view.source}</span>
                <span class="sp" />
                {view.reload &&
                  (refreshing ? (
                    <span class="te-mbusy">
                      <i class="spin sm" />
                      {t("正在读取…")}
                    </span>
                  ) : (
                    <button class="te-link" onClick={() => void reload()}>
                      {t("重新读取")}
                    </button>
                  ))}
              </div>
            )}
          </div>
        )}
      </div>
      {look.model_usable && (
        <div class="te-wrap">
          <Chip text={t("默认")} on={!draft.model.trim()} onClick={() => props.onModel("")} />
          {view.chips.map((id) => (
            <Chip key={id} text={id} mono on={draft.model.trim() === id} onClick={() => props.onModel(id)} />
          ))}
          {view.total > 0 && <Chip text={tf("全部 {n}", { n: view.total })} class="te-mall" onClick={() => setOpen(!open)} />}
          {view.status && (
            <span class="te-note te-mstat">
              {view.loading && <i class="spin sm" />}
              {view.status}
            </span>
          )}
        </div>
      )}
      {look.model_problem && <Note tone="bad">{look.model_problem}</Note>}
      {look.model_note && <Note>{look.model_note}</Note>}
    </div>
  );
}

/** 「将运行」（同电脑版 `render_command`）：自动的是拼好的命令（放不下截断，悬停看全文），自定义的是输入框。 */
function Command(props: { draft: Draft; look: Look; set: (change: Partial<Draft>) => void }) {
  const { draft, look, set } = props;
  const field = useRef<HTMLInputElement>(null);
  const was = useRef(draft.custom);
  useLayoutEffect(() => {
    // 切到自定义：光标放进命令
    if (draft.custom && !was.current) field.current?.focus();
    was.current = draft.custom;
  }, [draft.custom]);
  return (
    <div class="te-sec">
      <div class="te-cmd">
        <span class="te-cl">{t("将运行")}</span>
        {draft.custom ? (
          <input
            ref={field}
            class="field te-in mono te-cmdin"
            aria-label={t("将运行")}
            placeholder={t("要运行的命令")}
            value={draft.command}
            spellcheck={false}
            onInput={(event) => set({ command: event.currentTarget.value })}
          />
        ) : (
          <code class="te-shown" title={look.command}>
            {look.command}
          </code>
        )}
        <span class="te-via" title={look.prompt_via}>
          {look.prompt_arg ? look.prompt_chip : t("提示词")}
        </span>
        {!draft.custom && <span class="sp" />}
        <Seg
          items={[
            { id: false, name: t("自动") },
            { id: true, name: t("自定义") },
          ]}
          on={draft.custom}
          onPick={(custom) => set(custom ? { custom: true, command: look.command } : { custom: false, command: "" })}
        />
      </div>
      {draft.custom && <div class="te-note te-cnote">{t("提示词附加在命令后。切回「自动」将丢弃自定义改动。")}</div>}
    </div>
  );
}
