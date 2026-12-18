// 新建、编辑定时任务。界面只管填；能选什么、将运行什么命令、接下来几次在什么时候、能不能存，
// 都问核心（`task_draft`、`task_look`、`task_save`），和电脑版、命令行是同一套规矩。
import { useMemo, useState } from "preact/hooks";
import { Avatar } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { ModelPicker, RepoMenu, useModels, type RepoView } from "./New";
import { toolIcon } from "./Shell";
import { call, can, core, go, tasks, tick, type Call, type Tool } from "./state";
import { attempt, Item, Popup, reason, Switch } from "./ui";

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
}

interface Choice<T> {
  id: T;
  name: string;
}

/** 跟着填的内容变的选项和说明（核心的 `task_form::Look`）。 */
interface Look {
  presets: { id: string; name: string; tool: Tool; gone: boolean }[];
  repos: RepoView[];
  takes_model: boolean;
  efforts: string[];
  model_note: string;
  confirms: Choice<string>[];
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
}

/** `id` 空着是新建；`from` 是「设为定时任务…」的会话（带入仓库 `repo`、预设）。`host`：这台主机的名称。 */
export function TaskEdit(props: { id?: string; from?: string; repo?: string; host: string }) {
  const host = core();
  // 编辑的任务要等主机把任务推来才读得到
  const loaded = !props.id || tasks.value.some((task) => task.id === props.id);
  const first = useMemo(() => {
    if (!host || !loaded) return null;
    try {
      const text = props.from && !props.id ? host.task_draft_from(props.from, props.repo ?? "") : host.task_draft(props.id ?? "");
      return JSON.parse(text) as Draft;
    } catch {
      return null;
    }
  }, [host, loaded, props.id, props.from]);
  if (!first) return <div class="empty">{props.id && tasks.value.length > 0 ? t("暂无定时任务") : ""}</div>;
  return <Form key={props.id ?? ""} first={first} host={props.host} />;
}

function Form(props: { first: Draft; host: string }) {
  const host = core();
  const [draft, setDraft] = useState(props.first);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const beat = tick.value;
  const look = useMemo(
    () => (host ? (JSON.parse(host.task_look(JSON.stringify(draft), props.host)) as Look) : null),
    [host, draft, beat],
  );
  const models = useModels(draft.preset, false, look?.takes_model ?? false);
  if (!host || !look) return <div class="empty" />;

  const set = (change: Partial<Draft>) => {
    setDraft({ ...draft, ...change });
    setProblem("");
  };
  const back = draft.id ? `/tasks/${encodeURIComponent(draft.id)}` : "/tasks";
  const save = async (run: boolean) => {
    if (busy) return;
    let saved: { call: Call; id: string };
    try {
      saved = JSON.parse(host.task_save(JSON.stringify(draft), Date.now(), can("task_check")));
    } catch (err) {
      setProblem(reason(err));
      return;
    }
    setBusy(true);
    const done = await attempt(() => call(saved.call.method, saved.call.params));
    if (done && run) await attempt(() => call("task.run", { id: saved.id }));
    setBusy(false);
    if (done) go(`/tasks/${encodeURIComponent(saved.id)}`, true);
  };

  const preset = look.presets.find((one) => one.id === draft.preset) ?? null;
  const icon = preset ? toolIcon(preset.tool) : { name: "prompt", class: "" };
  const repo = look.repos.find((one) => one.path === draft.repo) ?? null;
  const timed = draft.kind === "once" || draft.kind === "daily" || draft.kind === "weekdays" || draft.kind === "weekly";
  return (
    <div class="chat">
      <div class="list set tform">
        <h3>
          <button class="ib back" title={t("返回")} onClick={() => go(back)}>
            <Icon name="left" />
          </button>
          {draft.id ? t("编辑定时任务") : t("新建定时任务")}
        </h3>

        <label class="dfield">
          <span>{t("名称")}</span>
          <input
            class="field"
            value={draft.name}
            placeholder={t("例如 每日提交评审")}
            onInput={(event) => set({ name: event.currentTarget.value })}
          />
        </label>
        <label class="dfield">
          <span>{t("提示词")}</span>
          <textarea
            class="field"
            rows={5}
            value={draft.prompt}
            placeholder={t("每次运行的首条消息")}
            onInput={(event) => set({ prompt: event.currentTarget.value })}
          />
          <small>{t("任务无人值守。请写明范围和限制，例如「只读，不提交」。")}</small>
        </label>

        <h5>{t("位置")}</h5>
        <div class="grp-c">
          <div class="it">
            <div class="tx">
              {t("仓库")}
              {look.place_note && <span>{look.place_note}</span>}
            </div>
            <Popup
              class="repos"
              button={(isOpen, toggle) => (
                <button class={`btn ${isOpen ? "on" : ""}`} title={draft.repo} onClick={toggle}>
                  {repo ? <Avatar name={repo.name} kind="repo" /> : <Icon name="folder" />}
                  <span class="cut">{repo ? repo.name : draft.repo || t("不选仓库")}</span>
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) => (
                <RepoMenu
                  repos={look.repos}
                  dir={draft.repo}
                  noneNote={t("在任务目录中运行")}
                  onPick={(path) => {
                    set({ repo: path, worktree: path ? draft.worktree : false });
                    close();
                  }}
                />
              )}
            </Popup>
          </div>
          <div class="it">
            <div class="tx">
              {draft.repo ? t("在新工作树中运行") : t("在新工作树中运行（须选仓库）")}
              {look.worktree_note && <span>{look.worktree_note}</span>}
            </div>
            <Switch
              on={draft.worktree && draft.repo !== ""}
              label={t("在新工作树中运行")}
              onChange={(on) => draft.repo && set({ worktree: on })}
            />
          </div>
          {draft.worktree && draft.repo && (
            <div class="it">
              <div class="tx">{t("基于")}</div>
              <select
                class="field"
                value={draft.base}
                onChange={(event) => set({ base: event.currentTarget.value as Draft["base"] })}
              >
                <option value="head">{t("仓库检出的提交")}</option>
                <option value="remote">{t("远程默认分支的最新提交（先获取）")}</option>
              </select>
            </div>
          )}
        </div>

        <h5>{t("程序")}</h5>
        <div class="grp-c">
          <div class="it">
            <div class="tx">
              {t("终端预设")}
              {preset?.gone && <span>{t("预设已删除，任务保留原命令")}</span>}
            </div>
            <Popup
              button={(isOpen, toggle) => (
                <button class={`btn ${isOpen ? "on" : ""}`} onClick={toggle}>
                  <Icon name={icon.name} class={icon.class} />
                  <span class="cut">{preset?.name ?? t("请选择终端预设")}</span>
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) =>
                look.presets.map((one) => {
                  const mark = toolIcon(one.tool);
                  return (
                    <Item
                      key={one.id}
                      icon={mark.name}
                      text={one.name}
                      on={one.id === draft.preset}
                      onClick={() => {
                        set({ preset: one.id, model: "", effort: "" });
                        close();
                      }}
                    />
                  );
                })
              }
            </Popup>
          </div>
          <div class="it">
            <div class="tx">
              {t("模型")}
              {look.model_note && <span>{look.model_note}</span>}
            </div>
            {look.takes_model && (
              <ModelPicker
                models={models}
                pick={{ model: draft.model, effort: draft.effort, mode: "" }}
                chat={false}
                onPick={(pick) => set({ model: pick.model, effort: pick.effort })}
              />
            )}
          </div>
          {look.confirms.length > 1 && (
            <div class="it">
              <div class="tx">
                {t("需要确认时")}
                <span>{look.confirm_tip}</span>
              </div>
              <select
                class="field"
                value={look.confirms.some((one) => one.id === draft.confirm) ? draft.confirm : "default"}
                onChange={(event) => set({ confirm: event.currentTarget.value })}
              >
                {look.confirms.map((one) => (
                  <option key={one.id} value={one.id}>
                    {one.name}
                  </option>
                ))}
              </select>
            </div>
          )}
          <div class="it wrap">
            <div class="tx">
              {t("将运行")}
              <span>{draft.custom ? t("提示词附加在命令后。切回「自动」将丢弃自定义改动。") : look.prompt_via}</span>
            </div>
            <span class="seg">
              <button class={draft.custom ? "" : "on"} onClick={() => set({ custom: false, command: "" })}>
                {t("自动")}
              </button>
              <button
                class={draft.custom ? "on" : ""}
                onClick={() => !draft.custom && set({ custom: true, command: look.command })}
              >
                {t("自定义")}
              </button>
            </span>
            {draft.custom ? (
              <input
                class="field cmd"
                value={draft.command}
                placeholder={t("要运行的命令")}
                spellcheck={false}
                onInput={(event) => set({ command: event.currentTarget.value })}
              />
            ) : (
              <div class="cmd">
                {look.command} <i>{look.prompt_chip}</i>
              </div>
            )}
          </div>
        </div>

        <h5>{t("时间")}</h5>
        <div class="grp-c">
          <div class="it wrap">
            <div class="chips">
              {look.kinds.map((one) => (
                <button key={one.id} class={one.id === draft.kind ? "on" : ""} onClick={() => set({ kind: one.id })}>
                  {one.name}
                </button>
              ))}
            </div>
            {draft.kind === "weekly" && (
              <div class="chips">
                {look.weekdays.map((day) => {
                  const on = draft.days.includes(day.id);
                  return (
                    <button
                      key={day.id}
                      class={on ? "on" : ""}
                      onClick={() =>
                        set({ days: on ? draft.days.filter((one) => one !== day.id) : [...draft.days, day.id] })
                      }
                    >
                      {day.name}
                    </button>
                  );
                })}
              </div>
            )}
            {(timed || draft.kind === "cron") && (
              <div class="when">
                {draft.kind === "once" && (
                  <input
                    class="field"
                    type="date"
                    value={draft.date}
                    onInput={(event) => set({ date: event.currentTarget.value })}
                  />
                )}
                {timed && (
                  <input
                    class="field"
                    type="time"
                    value={draft.time}
                    onInput={(event) => set({ time: event.currentTarget.value })}
                  />
                )}
                {draft.kind === "cron" && (
                  <>
                    <input
                      class="field cron"
                      value={draft.cron}
                      placeholder={t("例如 */30 * * * *")}
                      spellcheck={false}
                      onInput={(event) => set({ cron: event.currentTarget.value })}
                    />
                    <small>{t("分 时 日 月 周")}</small>
                  </>
                )}
              </div>
            )}
            {draft.kind === "hourly" && <div class="tnote">{t("每小时整点运行")}</div>}
            {look.schedule_problem && (draft.kind !== "cron" || draft.cron.trim() !== "") && (
              <div class="tnote bad">{look.schedule_problem}</div>
            )}
            {look.next.length > 0 && <div class="tnote">{tf("接下来：{list}", { list: look.next.join(t("、")) })}</div>}
            {look.time_note && <div class="tnote">{look.time_note}</div>}
          </div>
        </div>

        <h5>{t("更多选项")}</h5>
        <div class="grp-c">
          {can("task_check") && (
            <div class="it">
              <div class="tx">
                {t("运行前检查")}
                <span>{t("退出码非 0 时跳过本次运行。")}</span>
              </div>
              <input
                class="field"
                value={draft.check}
                placeholder={t("留空不检查")}
                spellcheck={false}
                onInput={(event) => set({ check: event.currentTarget.value })}
              />
            </div>
          )}
          <div class="it">
            <div class="tx">{t("错过运行时间")}</div>
            <select class="field" value={draft.missed} onChange={(event) => set({ missed: event.currentTarget.value })}>
              {look.missed.map((one) => (
                <option key={one.id} value={one.id}>
                  {one.name}
                </option>
              ))}
            </select>
          </div>
          <div class="it">
            <div class="tx">{t("上一次仍在运行")}</div>
            <select class="field" value={draft.overlap} onChange={(event) => set({ overlap: event.currentTarget.value })}>
              {look.overlap.map((one) => (
                <option key={one.id} value={one.id}>
                  {one.name}
                </option>
              ))}
            </select>
          </div>
          <div class="it">
            <div class="tx">
              {t("保留会话")}
              <span>{t("较早的会话将结束，仅保留最终画面。")}</span>
            </div>
            <select
              class="field"
              value={String(draft.keep)}
              onChange={(event) => set({ keep: Number(event.currentTarget.value) })}
            >
              {look.keeps.map((one) => (
                <option key={one.id} value={String(one.id)}>
                  {one.name}
                </option>
              ))}
            </select>
          </div>
          <div class="it">
            <div class="tx">
              {t("完成时通知")}
              <span>{t("等待确认、启动失败时总会通知。")}</span>
            </div>
            <Switch on={draft.notify_done} label={t("完成时通知")} onChange={(on) => set({ notify_done: on })} />
          </div>
        </div>

        <div class="tfoot">
          {problem && <span class="bad">{problem}</span>}
          <span class="sp" />
          <button class="btn" onClick={() => go(back)}>
            {t("取消")}
          </button>
          <button class="btn" disabled={busy} onClick={() => void save(true)}>
            {t("保存并试运行")}
          </button>
          <button class="btn pri" disabled={busy} onClick={() => void save(false)}>
            {t("保存")}
          </button>
        </div>
      </div>
    </div>
  );
}
