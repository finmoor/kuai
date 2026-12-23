// 新建、编辑定时任务（同电脑版 fr-tasks 的 editor.rs）：920 宽的对话框，左边名称、提示词、位置，右边终端预设、
// 模型、思考深度、时间、更多选项，下面「将运行」。能选什么、将运行什么、能不能存都问核心（`task_draft`、
// `task_look`、`task_models`、`task_save`），和电脑版、命令行是同一套规矩。
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { PresetIcon, type IconView } from "./ManagePresets";
import { call, can, connection, core, generation, go, tasks, tick, type Call, type Tool } from "./state";
import { trigger_build, trigger_draft } from "./core/fr_web";
import { PluginForm, sourceOf, typedOf, type Typed } from "./PluginForm";
import { hasTriggers, loadTriggers, triggers, type TriggerDraft } from "./triggers";
import { attempt, autofocus, Dialog, fail, menu, reason, type MenuEntry, type MenuSize } from "./ui";

type Kind = "once" | "hourly" | "daily" | "weekdays" | "weekly" | "cron" | "manual";

/** 表单里填的（核心的 `task_form::Draft`）。 */
interface Draft {
  id: string;
  name: string;
  prompt: string;
  repo: string;
  preset: string;
  model: string;
  effort: string;
  confirm: string;
  custom: boolean;
  command: string;
  kind: Kind;
  date: string;
  time: string;
  days: number[];
  cron: string;
  worktree: boolean;
  base: "head" | "remote";
  check: string;
  missed: string;
  overlap: string;
  keep: number;
  notify_done: boolean;
  untrusted: boolean;
  trust_on_save: boolean;
  /** 挂着的触发器（核心的 `tasks::On`） */
  on: object | null;
}

interface Choice<T> {
  id: T;
  name: string;
}

/** 跟着填的内容变的选项和说明（核心的 `task_form::Look`）。 */
interface Look {
  presets: { id: string; name: string; tool: Tool; gone: boolean; icon: IconView }[];
  repos: { path: string; name: string }[];
  model_note: string;
  confirm_tip: string;
  command: string;
  prompt_chip: string;
  prompt_via: string;
  place_note: string;
  worktree_note: string;
  time_note: string;
  next: string[];
  schedule_problem: string;
  kinds: Choice<Kind>[];
  weekdays: Choice<number>[];
  missed: Choice<string>[];
  overlap: Choice<string>[];
  keeps: Choice<number>[];
  host_label: string;
  trust: { ask: object; text: string; after: string } | null;
  model_usable: boolean;
  model_problem: string;
  effort_items: Choice<string>[];
  effort_usable: boolean;
  effort_now: string;
  effort_tip: string;
  confirm_items: { id: string; name: string; usable: boolean }[];
  confirm_name: string;
  busy_note: string;
  stays: boolean;
  more_changed: string;
  prompt_arg: boolean;
  cron_text: string;
}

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
  // 编辑、复制的任务要等主机把任务推来才读得到
  const source = props.id ?? props.copy;
  const loaded = !source || tasks.value.some((task) => task.id === source);
  const first = useMemo(() => {
    if (!host || !loaded) return null;
    try {
      if (props.copy && !props.id) {
        // 复制：照原任务填好，另起名字（同电脑版「{name} 副本」）
        const draft = JSON.parse(host.task_draft(props.copy)) as Draft;
        return { ...draft, id: "", name: tf("{name} 副本", { name: draft.name }), trust_on_save: true };
      }
      const text = props.from && !props.id ? host.task_draft_from(props.from, props.repo ?? "") : host.task_draft(props.id ?? "");
      return JSON.parse(text) as Draft;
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

/** 一排几个选一个的小按钮（同电脑版 `segmented`）：底槽内 2、隔 2、圆角 6，格 24 高、左右 10、圆角 4。 */
function Seg<T>(props: { items: Choice<T>[]; on: T; disabled?: boolean; onPick: (id: T) => void }) {
  return (
    <span class={`te-seg ${props.disabled ? "off" : ""}`}>
      {props.items.map((item) => (
        <button
          key={String(item.id)}
          class={item.id === props.on ? "on" : ""}
          disabled={props.disabled}
          onClick={() => item.id !== props.on && props.onPick(item.id)}
        >
          {item.name}
        </button>
      ))}
    </span>
  );
}

/** 小牌子（同电脑版 `chip`）：22 高、左右 8、全圆角，选中的主色描边、淡底。 */
function Chip(props: { text: string; on?: boolean; mono?: boolean; dashed?: boolean; title?: string; class?: string; onClick: () => void }) {
  return (
    <button
      class={`te-chip ${props.on ? "on" : ""} ${props.mono ? "mono" : ""} ${props.dashed ? "dashed" : ""} ${props.class ?? ""}`}
      title={props.title}
      onClick={props.onClick}
    >
      {props.text}
    </button>
  );
}

/** 下拉的小按钮（同电脑版 `Button::small().dropdown_caret(true)`）。 */
function Drop(props: { label: string; disabled?: boolean; items: () => MenuEntry[]; size?: MenuSize }) {
  return (
    <button
      class="btn bsm te-drop"
      disabled={props.disabled}
      title={props.label}
      onClick={(event) => menu(event.currentTarget, props.items(), props.size)}
    >
      <span class="te-dl">{props.label}</span>
      <Icon name="down" class="pcaret" />
    </button>
  );
}

function Check(props: { on: boolean; disabled?: boolean; children: ComponentChildren; onChange: (on: boolean) => void }) {
  return (
    <button class="pchk te-check" role="checkbox" aria-checked={props.on} disabled={props.disabled} onClick={() => props.onChange(!props.on)}>
      <span class={`pchk-b ${props.on ? "on" : ""}`}>{props.on && <Icon name="check" />}</span>
      <span>{props.children}</span>
    </button>
  );
}

const Label = (props: { children: ComponentChildren }) => <div class="te-lb">{props.children}</div>;
const Note = (props: { tone?: "bad" | "warn"; children: ComponentChildren }) => <div class={`te-note ${props.tone ?? ""}`}>{props.children}</div>;

function Form(props: { first: Draft; host: string; onClose: (saved?: string) => void }) {
  const host = core();
  const [draft, setDraft] = useState(props.first);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const [more, setMore] = useState(false);
  // 「常用」里选的那种（切到「高级」再切回来还是它，同电脑版）
  const [common, setCommon] = useState<Kind>(props.first.kind === "cron" ? "daily" : props.first.kind);
  // 触发器：选的哪一种（空的是不使用）、各种填着的；没动过的是 null，照任务原来的
  const [trigger, setTrigger] = useState<{ key: string; typed: Record<string, Typed> } | null>(null);
  useEffect(loadTriggers, [generation.value]);
  const beat = tick.value;
  const look = useMemo(
    () => (host ? (JSON.parse(host.task_look(JSON.stringify(draft), props.host)) as Look) : null),
    [host, draft, beat],
  );
  const set = (change: Partial<Draft>) => {
    setDraft((now) => ({ ...now, ...change }));
    setProblem("");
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
    let saved: { call: Call; id: string };
    try {
      let on = draft.on;
      const known = triggers.value?.now;
      if (trigger && known) {
        const typed = JSON.stringify(trigger.typed[trigger.key] ?? {});
        const built = JSON.parse(trigger_build(JSON.stringify(known), trigger.key, typed, JSON.stringify(on))) as { ok?: object | null; error?: string };
        if (built.error !== undefined) {
          setProblem(built.error);
          return;
        }
        on = built.ok ?? null;
      }
      saved = JSON.parse(host.task_save(JSON.stringify({ ...draft, on }), Date.now(), can("task_check")));
    } catch (err) {
      setProblem(reason(err));
      return;
    }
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

  const repo = look.repos.find((one) => one.path === draft.repo) ?? null;
  const advanced = draft.kind === "cron";
  const needsTime = !advanced && draft.kind !== "hourly" && draft.kind !== "manual";

  const left = (
    <div class="te-col">
      <div class="te-sec">
        <Label>{t("名称")}</Label>
        <input class="field te-in" ref={autofocus} value={draft.name} onInput={(event) => set({ name: event.currentTarget.value })} />
      </div>
      <div class="te-sec">
        <Label>{t("提示词")}</Label>
        <textarea class="field te-prompt" value={draft.prompt} onInput={(event) => set({ prompt: event.currentTarget.value })} />
        <Note>{t("任务无人值守。请写明范围和限制，例如「只读，不提交」。")}</Note>
      </div>
      <div class="te-sec">
        <Label>{t("位置")}</Label>
        <div class="te-row">
          <span class="te-host" title={t("任务由此主机保存和运行")}>
            <Icon name="server" />
            {look.host_label}
          </span>
          <Drop
            label={repo ? repo.name : draft.repo || t("不选仓库")}
            size={{ max: 360 }}
            items={() => [
              { text: t("不选仓库"), trail: t("在任务目录中运行"), on: !draft.repo, run: () => set({ repo: "", worktree: false }) },
              ...(look.repos.length > 0 ? [{ sep: true } as MenuEntry] : []),
              ...look.repos.map((one) => ({ text: one.name, on: one.path === draft.repo, run: () => set({ repo: one.path }) })),
            ]}
          />
        </div>
        {!draft.repo && look.place_note && connection() && <Note>{look.place_note}</Note>}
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
        <Check on={draft.worktree && !!draft.repo} disabled={!draft.repo} onChange={(on) => set({ worktree: on })}>
          {draft.repo ? t("在新工作树中运行") : t("在新工作树中运行（须选仓库）")}
        </Check>
        {draft.worktree && draft.repo && (
          <>
            <div class="te-row g8">
              <Label>{t("基于")}</Label>
              <Drop
                label={draft.base === "head" ? t("仓库检出的提交") : t("远程默认分支的最新提交（先获取）")}
                items={() => [
                  { text: t("仓库检出的提交"), on: draft.base === "head", run: () => set({ base: "head" }) },
                  { text: t("远程默认分支的最新提交（先获取）"), on: draft.base === "remote", run: () => set({ base: "remote" }) },
                ]}
              />
            </div>
            <Note>{look.worktree_note}</Note>
          </>
        )}
      </div>
    </div>
  );

  const right = (
    <div class="te-col">
      <div class="te-sec">
        <div class="te-row">
          <Label>{t("终端预设")}</Label>
          <span class="sp" />
          <button class="te-link" onClick={() => go("/manage/presets", true)}>
            {t("管理预设…")}
          </button>
        </div>
        <div class="te-wrap">
          {look.presets.map((one) => (
            <button
              key={one.id}
              class={`te-chip te-preset ${one.id === draft.preset ? "on" : ""}`}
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
      <ModelSection draft={draft} look={look} host={props.host} onModel={(model) => set({ model })} />
      <div class="te-sec">
        <Label>{t("思考深度")}</Label>
        <div class="te-row">
          <Seg items={look.effort_items} on={look.effort_now} disabled={!look.effort_usable} onPick={(effort) => set({ effort })} />
        </div>
        {look.effort_tip && <Note>{look.effort_tip}</Note>}
      </div>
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
            onPick={(on) => set(on ? { kind: "cron", cron: look.cron_text || draft.cron } : { kind: common })}
          />
        </div>
        <div class="te-sec g8">
          {advanced ? (
            <>
              <div class="te-row g10">
                <input
                  class="field te-in mono te-cron"
                  value={draft.cron}
                  spellcheck={false}
                  onInput={(event) => set({ cron: event.currentTarget.value })}
                />
                <span class="te-note mono">{t("分 时 日 月 周")}</span>
              </div>
              <div class="te-wrap">
                {EXAMPLES.map(([label, expr]) => (
                  <Chip key={expr} text={t(label)} title={expr} onClick={() => set({ cron: expr })} />
                ))}
              </div>
              {look.next.length > 0 && <Note>{tf("接下来：{list}", { list: look.next.join(t("、")) })}</Note>}
              {look.busy_note && <Note tone="warn">{look.busy_note}</Note>}
            </>
          ) : (
            <>
              <div class="te-row">
                <Seg
                  items={look.kinds.filter((one) => one.id !== "cron")}
                  on={draft.kind}
                  onPick={(kind) => {
                    setCommon(kind);
                    set({ kind });
                  }}
                />
              </div>
              {(draft.kind === "once" || needsTime || draft.kind === "weekly" || draft.kind === "hourly") && (
                <div class="te-row te-wrap g8">
                  {draft.kind === "once" && (
                    <input class="field te-in te-date" value={draft.date} onInput={(event) => set({ date: event.currentTarget.value })} />
                  )}
                  {needsTime && <input class="field te-in te-time" value={draft.time} onInput={(event) => set({ time: event.currentTarget.value })} />}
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
          {look.time_note && <Note>{look.time_note}</Note>}
        </div>
      </div>
      {hasTriggers() && (
        <TriggerSection
          on={draft.on}
          timed={draft.kind !== "manual"}
          now={trigger}
          onChange={(next) => {
            setTrigger(next);
            setProblem("");
          }}
        />
      )}
      <More draft={draft} look={look} open={more} onToggle={() => setMore(!more)} set={set} />
    </div>
  );

  return (
    <Dialog title={draft.id ? t("编辑定时任务") : t("新建定时任务")} width={920} class="te-dlg" onClose={() => props.onClose()}>
      <div class="te-body">
        <div class="te-cols">
          {left}
          {right}
        </div>
        <Command draft={draft} look={look} set={set} />
      </div>
      <div class="dbtns">
        {/* 写在按钮左边（同电脑版）：表单比窗口高，写在表单里会落在看不见的地方 */}
        {problem && <div class="te-problem">{problem}</div>}
        <button class="btn" onClick={() => props.onClose()}>
          {t("取消")}
        </button>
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

/** 触发器（同电脑版 `trigger.rs`）：选哪一种，下面是它要填的；和时间并存。 */
function TriggerSection(props: {
  on: object | null;
  timed: boolean;
  now: { key: string; typed: Record<string, Typed> } | null;
  onChange: (next: { key: string; typed: Record<string, Typed> }) => void;
}) {
  const got = triggers.value;
  const known = got?.now;
  const draft = useMemo(() => (known ? (JSON.parse(trigger_draft(JSON.stringify(known), JSON.stringify(props.on))) as TriggerDraft) : null), [known, props.on]);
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
          {view.total > 0 && <Chip text={tf("全部 {n}", { n: view.total })} dashed class="te-mall" onClick={() => setOpen(!open)} />}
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

/** 更多选项（同电脑版 `render_more`）：收着时写改过的几样；标签列 110 宽，说明从 120 起。 */
function More(props: { draft: Draft; look: Look; open: boolean; onToggle: () => void; set: (change: Partial<Draft>) => void }) {
  const { draft, look, set } = props;
  const head = (
    <button class="te-more" onClick={props.onToggle}>
      <Icon name={props.open ? "down" : "right"} />
      {t("更多选项")}
      {!props.open && look.more_changed && <span class="te-mchg">{look.more_changed}</span>}
    </button>
  );
  if (!props.open) return <div class="te-sec">{head}</div>;
  const row = (label: string, control: ComponentChildren, note?: string) => (
    <div class="te-orow">
      <div class="te-oline">
        <span class="te-olabel">{label}</span>
        <div class="te-octl">{control}</div>
      </div>
      {note && <div class="te-note te-onote">{note}</div>}
    </div>
  );
  const pickOf = <T,>(items: Choice<T>[], now: T, pick: (id: T) => void): MenuEntry[] =>
    items.map((one) => ({ text: one.name, on: one.id === now, run: () => pick(one.id) }));
  return (
    <div class="te-sec g8">
      {head}
      {can("task_check") &&
        row(
          t("运行前检查"),
          <input class="field te-in mono" value={draft.check} spellcheck={false} onInput={(event) => set({ check: event.currentTarget.value })} />,
          t("退出码非 0 时跳过本次运行。"),
        )}
      {row(
        t("需要确认时"),
        <Drop
          label={look.confirm_name}
          disabled={!look.model_usable}
          items={() =>
            look.confirm_items.map((one) => ({ text: one.name, on: one.id === draft.confirm, disabled: !one.usable, run: () => set({ confirm: one.id }) }))
          }
        />,
        draft.custom ? undefined : look.confirm_tip,
      )}
      {row(
        t("错过运行时间"),
        <Drop label={look.missed.find((one) => one.id === draft.missed)?.name ?? ""} items={() => pickOf(look.missed, draft.missed, (missed) => set({ missed }))} />,
      )}
      {row(
        t("上一次仍在运行"),
        <Drop
          label={look.overlap.find((one) => one.id === draft.overlap)?.name ?? ""}
          items={() => pickOf(look.overlap, draft.overlap, (overlap) => set({ overlap }))}
        />,
      )}
      {!look.stays &&
        row(
          t("保留会话"),
          <Drop label={look.keeps.find((one) => one.id === draft.keep)?.name ?? ""} items={() => pickOf(look.keeps, draft.keep, (keep) => set({ keep }))} />,
          t("较早的会话将结束，仅保留最终画面。"),
        )}
      {row(
        t("通知|选项"),
        <Check on={draft.notify_done} onChange={(on) => set({ notify_done: on })}>
          {t("完成时通知")}
        </Check>,
        t("等待确认、启动失败时总会通知。"),
      )}
      {look.stays && <Note>{t("回答完闲置 10 分钟后结束程序，仅保留最终画面，可在运行记录中继续对话。")}</Note>}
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
            value={draft.command}
            spellcheck={false}
            onInput={(event) => set({ command: event.currentTarget.value })}
          />
        ) : (
          <code class="te-shown" title={look.command}>
            {look.command}
          </code>
        )}
        {look.prompt_arg && <span class="tk-chip">{look.prompt_chip}</span>}
        {!draft.custom && <span class="sp" />}
        <span class="te-cl">{look.prompt_via}</span>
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
