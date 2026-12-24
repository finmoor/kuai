// 定时任务（同电脑版 fr-tasks 的 page.rs）：卡片、一个任务的详情和运行记录。一次运行在 TaskRun.tsx。
import { useEffect, useState } from "preact/hooks";
import type { ComponentChildren } from "preact";
import { useTrigger } from "./triggers";
import { wall_when } from "./core/fr_web";
import { gitUrl } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { PresetIcon } from "./ManagePresets";
import { call, connection, core, generation, go, hostName, tasks, type RunView, type TaskView } from "./state";
import { TaskEdit } from "./TaskEdit";
import { Lacking, Mark } from "./taskParts";
import { RunPage, stopRun } from "./TaskRun";
import { attempt, confirm, fail, menu, reason, Switch } from "./ui";

export function TasksPage(props: { task?: string; run?: string; edit?: boolean; from?: string; repo?: string; copy?: string; host: string }) {
  // 新建、编辑是对话框，盖在任务详情（编辑的）或列表上（同电脑版）
  const editing = props.edit && !props.run && (
    <TaskEdit key={props.task ?? props.from ?? props.copy ?? ""} id={props.task} from={props.from} repo={props.repo} copy={props.copy} host={props.host} />
  );
  return (
    <>
      <TaskBody task={props.task} run={props.run} />
      {editing}
    </>
  );
}

function TaskBody(props: { task?: string; run?: string }) {
  const task = props.task ? tasks.value.find((one) => one.id === props.task) : undefined;
  if (props.task && !task) return <div class="empty">{connection() ? t("暂无定时任务") : ""}</div>;
  if (task && props.run) {
    const run = task.runs.find((one) => one.id === props.run);
    if (!run) return <div class="empty">{t("运行记录不存在")}</div>;
    return <RunPage key={run.id} task={task} run={run} back={taskUrl(task)} />;
  }
  if (task) return <TaskPage task={task} />;
  return <TaskList />;
}

const taskUrl = (task: TaskView) => `/tasks/${encodeURIComponent(task.id)}`;
const runUrl = (task: TaskView, run: RunView) => `${taskUrl(task)}/${encodeURIComponent(run.id)}`;

/** 状态的颜色（同电脑版 `state_color`）：`acc`、`warn`、`ok`、`bad`、`mute`。 */
const tone = (name: string) => `tk-${name || "mute"}`;

function enable(task: TaskView, on: boolean): void {
  void attempt(() => call("task.apply", { ops: [{ op: "enable", id: task.id, enabled: on }] }));
}

function runNow(task: TaskView): void {
  void attempt(() => call("task.run", { id: task.id }));
}

async function remove(task: TaskView): Promise<void> {
  const sure = await confirm({
    title: tf("删除定时任务「{name}」？", { name: task.name }),
    body: t("将删除运行记录，已打开的会话不受影响。此操作无法撤销。"),
    action: t("删除"),
    danger: true,
  });
  if (!sure) return;
  if (await attempt(() => call("task.apply", { ops: [{ op: "remove", id: task.id }] }))) go("/tasks", true);
}

/** 运行内容的图标：AI 程序的是预设的，别的是种类的 */
function TaskIcon(props: { task: TaskView }) {
  const { task } = props;
  if (!task.job) return <PresetIcon icon={{ name: task.icon, logo: false, color: task.icon_color }} />;
  return (
    <span class="picon pmut">
      <Mark mark={task.mark} />
    </span>
  );
}

// ---------- 卡片 ----------

function TaskList() {
  const list = tasks.value;
  const live = connection() != null;
  if (list.length === 0) {
    // 空的（同电脑版 `render_empty`）：整块居中，时钟、一句说明、「新建任务」
    return (
      <div class="tk-empty">
        <Icon name="clock" />
        <b>{t("暂无定时任务")}</b>
        <span>{t("主机按计划在终端运行程序并发送提示词，无需打开 Kuai。")}</span>
        <button class="btn pri" disabled={!live} onClick={() => go("/tasks?new")}>
          <Icon name="plus" />
          {t("新建任务")}
        </button>
        {!live && <small>{t("连接主机后才能新建任务。")}</small>}
      </div>
    );
  }
  // 待查看的是几次运行，正在运行的是几个任务
  const waiting = list.reduce((sum, task) => sum + task.runs.filter((run) => run.attention).length, 0);
  const running = list.filter((task) => task.running).length;
  const summary =
    waiting > 0
      ? tf("{n} 个任务 · {m} 次运行待查看", { n: list.length, m: waiting })
      : running > 0
        ? tf("{n} 个任务 · {m} 个正在运行", { n: list.length, m: running })
        : tf("{n} 个任务", { n: list.length });
  const zone = list.find((task) => task.zone)?.zone ?? "";
  return (
    <div class="tk-page">
      <div class="tk-top">
        <div class="tk-titles">
          <b>{t("定时任务")}</b>
          <span title={summary}>{summary}</span>
        </div>
        <button
          class="btn pri bsm"
          disabled={!live}
          title={live ? t("新建任务") : t("连接主机后才能新建任务。")}
          onClick={() => go("/tasks?new")}
        >
          <Icon name="plus" />
          {t("新建任务")}
        </button>
      </div>
      <div class="tk-scroll">
        {/* 主机这一组的标题：名字、时区；断开时下面一行「未连接」 */}
        <div class="tk-host">
          <div class="tk-hrow">
            <Icon name="server" />
            <b>{hostName()}</b>
            {zone && <span class="tk-zone">{zone}</span>}
          </div>
          {!live && (
            <div class="tk-off">
              <i />
              {t("未连接")}
            </div>
          )}
        </div>
        <div class="tk-grid">
          {list.map((task) => (
            <Card key={task.id} task={task} />
          ))}
        </div>
      </div>
    </div>
  );
}

/** 一张卡片（同电脑版 `render_card`）：图标和名字、右上角的状态，什么时候运行，在哪个仓库。 */
function Card(props: { task: TaskView }) {
  const { task } = props;
  return (
    <button class={`tk-card ${task.enabled ? "" : "off"}`} onClick={() => go(taskUrl(task))}>
      <div class="tk-crow">
        <TaskIcon task={task} />
        <b title={task.name}>{task.name}</b>
        {task.badge && (
          <span class={`tk-badge ${tone(task.badge_tone)}`}>
            {task.badge_dot && <i />}
            {task.badge}
          </span>
        )}
      </div>
      <div class="tk-cline">
        <Icon name="clock" />
        <span title={task.schedule}>{task.schedule}</span>
      </div>
      <div class="tk-cline">
        <Icon name={task.in_task_dir ? "folder" : "folderGit"} />
        <span title={task.short_place}>{task.short_place}</span>
      </div>
    </button>
  );
}

// ---------- 详情 ----------

/** 「下次运行 明天 09:00（21 小时后）」：浏览器在别的时区时加上本机时间（同电脑版 `local_of`）。 */
function nextLine(task: TaskView): string {
  if (!task.next_until) return "";
  let text = task.next_until;
  if (task.next_minutes != null) {
    const utc = task.next_minutes - task.offset;
    const here = -new Date(utc * 60_000).getTimezoneOffset();
    const local = utc + here;
    if (local !== task.next_minutes) {
      const now = Math.floor(Date.now() / 60_000);
      const nowLocal = now - new Date(now * 60_000).getTimezoneOffset();
      text += tf("，本机时间 {when}", { when: wall_when(local, nowLocal) });
    }
  }
  return text + t("）");
}

interface TrustLook {
  ask: { command: string; repo: string; dir: string };
  program: string;
  repo: string;
}

/** 程序还没信任任务的仓库：问一下（同电脑版 `sync_trust`），没信任的详情上面提示。 */
function useTrust(task: TaskView): { look: TrustLook; trusted: boolean | null } | null {
  const host = core();
  const live = connection() != null;
  const look = host && live ? (JSON.parse(host.task_trust(task.id)) as TrustLook | null) : null;
  const key = look ? JSON.stringify(look.ask) : "";
  const [got, setGot] = useState<{ key: string; trusted: boolean | null } | null>(null);
  useEffect(() => {
    if (!look) return;
    let gone = false;
    void call<{ trusted?: boolean | null }>("trust.get", look.ask).then(
      (state) => !gone && setGot({ key, trusted: state.trusted ?? null }),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [key, generation.value]);
  if (!look) return null;
  return { look, trusted: got?.key === key ? got.trusted : null };
}

function TaskPage(props: { task: TaskView }) {
  const { task } = props;
  const live = connection() != null;
  const trust = useTrust(task);
  const [trusted, setTrusted] = useState(false);
  const trigger = useTrigger(task.id, task.event);
  const trustNow = async () => {
    if (!trust) return;
    try {
      await call("trust.grant", trust.look.ask);
      setTrusted(true);
      const ops = JSON.parse(core()?.task_trust_ops(task.id) ?? "[]") as unknown[];
      if (ops.length > 0) void attempt(() => call("task.apply", { ops }));
    } catch (err) {
      fail(tf("无法信任此目录：{err}", { err: reason(err) }));
    }
  };
  // 什么时候运行（哪台的时间）、下次在什么时候（同电脑版 `render_detail`）
  const when = !task.manual && task.zone ? tf("{when}（{host} 时间，{zone}）", { when: task.schedule, host: hostName(), zone: task.zone }) : task.schedule;
  const state = !task.enabled ? t("已暂停") : task.manual ? "" : task.next_until ? nextLine(task) : task.event ? "" : t("不会再运行");
  const more = (event: MouseEvent) =>
    menu(event.currentTarget as HTMLElement, [
      { text: t("复制为新任务…"), run: () => go(`/tasks?new&copy=${encodeURIComponent(task.id)}`) },
      { sep: true },
      { text: t("删除…"), run: () => void remove(task) },
    ], { end: true });
  return (
    <div class="tk-detail">
      <div class="tk-backrow">
        <button class="tk-back" onClick={() => go("/tasks")}>
          <Icon name="arrowL" />
          {t("定时任务")}
        </button>
      </div>
      <div class="tk-dscroll">
        <div class="tk-dcol">
          <div class="tk-dhead">
            <span class="tk-dicon">
              <TaskIcon task={task} />
            </span>
            <div class="tk-dtitles">
              <b title={task.name}>{task.name}</b>
              <div class="tk-dwhen">
                <span>{when}</span>
                {state && <span class="fg">{state}</span>}
              </div>
            </div>
            <div class="tk-dacts">
              <span class="tk-en">
                {task.enabled ? t("已启用") : t("已暂停")}
                <Switch small on={task.enabled} label={t("启用任务")} disabled={!live} onChange={(on) => enable(task, on)} />
              </span>
              <button class="btn bsm" disabled={!live} onClick={() => runNow(task)}>
                <Icon name="play" />
                {t("立即运行")}
              </button>
              <button class="btn bsm" disabled={!live} onClick={() => go(`${taskUrl(task)}?edit`)}>
                <Icon name="pen" />
                {t("编辑")}
              </button>
              <button class="btn bsm bgh tk-more" title={t("更多")} disabled={!live} onClick={more}>
                <Icon name="more" />
              </button>
            </div>
          </div>
          {trust?.trusted === false && !trusted && (
            <div class="tk-trust">
              <Icon name="shieldAlert" />
              <span>{tf("{program} 尚未信任 {repo}，运行将等待确认。", { program: trust.look.program, repo: trust.look.repo })}</span>
              <button class="btn bsm" onClick={() => void trustNow()}>
                {t("信任此目录")}
              </button>
            </div>
          )}
          {live && <Lost task={task} />}
          {live && task.enabled && trigger?.error && (
            <div class="tk-note warn">
              <Icon name="triangleAlert" />
              <span>{tf("触发器未生效：{err}", { err: trigger.error })}</span>
            </div>
          )}
          <Info task={task} trigger={trigger?.text} />
          {task.prompt && (
            <div class="tk-prompt">
              <b>{t("提示词")}</b>
              <div>{task.prompt}</div>
            </div>
          )}
          {!live && (
            <div class="tk-note">
              <Icon name="triangleAlert" />
              <span>{t("主机未连接，显示断开前的内容。")}</span>
            </div>
          )}
          <Runs task={task} live={live} />
        </div>
      </div>
    </div>
  );
}

/** 用着的插件停用、卸载了：写缺什么，后面是「启用插件」「安装插件…」。 */
function Lost(props: { task: TaskView }) {
  const { task } = props;
  const gone = task.chain.filter((one) => one.gone && !one.core).map((one) => ({ kind: "step", id: one.key, plugin: one.key.split("/")[0] }));
  const all = task.missing ? [{ kind: "job", id: task.job, plugin: task.missing }, ...gone] : gone;
  return (
    <>
      {all
        .filter((one, index) => all.findIndex((other) => other.plugin === one.plugin) === index)
        .map((one) => (
          <div class="tk-trust" key={one.plugin}>
            <Icon name="unplug" />
            <Lacking kind={one.kind} plugin={one.plugin} id={one.id} onLeave={go} />
          </div>
        ))}
    </>
  );
}

/** 详情的信息卡（同电脑版）：在哪、运行什么、怎么运行、设了的规则，下面「步骤」「将运行」。 */
function Info(props: { task: TaskView; trigger?: string }) {
  const { task } = props;
  const cell = (name: string, body: ComponentChildren) => (
    <div class="tk-cell" key={name}>
      <small>{name}</small>
      {body}
    </div>
  );
  const text = (value: string) => <span title={value}>{value}</span>;
  // 自定义命令的由命令指定
  const own = (body: ComponentChildren) => (task.custom ? <span class="mut">{t("由命令指定")}</span> : body);
  return (
    <div class="tk-info">
      <div class="tk-cells">
        {cell(t("位置"), text(`${hostName()} / ${task.location}`))}
        {task.runner &&
          cell(
            t("运行环境|字段"),
            <div class="tk-preset" title={task.runner.tip}>
              <Mark mark={task.runner.mark} />
              <span>{task.runner.label || task.runner.name}</span>
            </div>,
          )}
        {cell(
          task.job ? t("运行内容") : t("终端预设"),
          <div class="tk-preset">
            <TaskIcon task={task} />
            {text(task.preset)}
          </div>,
        )}
        {!task.job && (
          <>
            {cell(t("模型"), own(task.model ? <span class="mono" title={task.model}>{task.model}</span> : text(t("按程序设置"))))}
            {cell(t("思考深度"), own(text(task.effort)))}
            {cell(t("需要确认时"), own(text(task.confirm)))}
          </>
        )}
        {[...task.facts, ...task.rules].map((one) => cell(one.label, text(one.value)))}
        {props.trigger && cell(t("触发器"), text(props.trigger))}
      </div>
      {task.chain.length > 0 && (
        <div class="tk-cmd tkr-chain">
          <span class="mut">{t("步骤")}</span>
          <span class="tkr-chips">
            {task.chain.map((one, index) => (
              <>
                {index > 0 && <Icon name="right" />}
                <span class={`tkr-chip ${one.core ? "core" : ""} ${one.gone ? "gone" : ""}`} title={one.tip || one.name}>
                  {one.core ? <TaskIcon task={task} /> : <Mark mark={one.mark} />}
                  <span>{one.code ? <code>{one.name}</code> : one.name}</span>
                </span>
              </>
            ))}
          </span>
        </div>
      )}
      {task.command && (
        <div class="tk-cmd">
          <span class="mut">{t("将运行")}</span>
          <code title={task.command_line}>{task.command}</code>
          {!task.job && <span class="tk-chip">{task.prompt_chip}</span>}
          {task.exits && <span class="mut">{t("运行结束即退出")}</span>}
          {task.custom && <span class="tk-own">{t("自定义")}</span>}
        </div>
      )}
    </div>
  );
}

/** 运行记录（同电脑版 `render_runs`）：五列的表，点开着的、存了画面的进运行页。 */
function Runs(props: { task: TaskView; live: boolean }) {
  const { task } = props;
  return (
    <div class="tk-runs">
      <div class="tk-rhd">
        <b>{t("运行记录")}</b>
        {task.keep_note && <span>{task.keep_note}</span>}
      </div>
      {task.runs.length === 0 ? (
        <div class="tk-none">{task.empty_note}</div>
      ) : (
        <div class="tk-table">
          <div class="tk-th">
            <span class="c1">{t("开始时间")}</span>
            <span class="c2">{t("状态")}</span>
            <span class="c3">{t("用时")}</span>
            <span class="c4">{t("最后一行")}</span>
            <span class="c5" />
          </div>
          {task.runs.map((run) => (
            <RunRow key={run.id} task={task} run={run} />
          ))}
        </div>
      )}
    </div>
  );
}

/** 「最后一行」那一格里的小牌：放不下时缩窄，悬停写全文，下一行是 `tip` */
function RunChip(props: { kind?: "on" | "bad"; mark: ComponentChildren; text: string; tip?: string; act?: () => void; children?: ComponentChildren }) {
  const { kind = "", mark, text, tip, act, children } = props;
  const same = { class: `tk-tree ${kind}`, title: tip ? `${text}\n${tip}` : text };
  const inner = (
    <>
      {mark}
      <span>{text}</span>
      {children}
    </>
  );
  if (!act) return <span {...same}>{inner}</span>;
  const press = (event: MouseEvent) => {
    event.stopPropagation();
    act();
  };
  return (
    <button {...same} onClick={press}>
      {inner}
    </button>
  );
}

function RunRow(props: { task: TaskView; run: RunView }) {
  const { task, run } = props;
  const opens = run.action === "open" || run.action === "view";
  const open = () => go(runUrl(task, run));
  const tree = (() => {
    const mark = <Icon name="gitBranch" />;
    const kept = (text: string) => <RunChip kind="on" mark={mark} text={text} tip={t("打开工作树")} act={() => go(gitUrl(run.tree_path))} />;
    switch (run.tree) {
      case "changed":
        return kept(tf("{n} 个文件有改动", { n: run.changes }));
      case "kept":
        return kept(t("工作树已保留"));
      case "gone":
        return <RunChip mark={mark} text={t("工作树已删除")} />;
      case "live":
        return <RunChip mark={mark} text={t("工作树")} tip={run.tree_path} />;
      default:
        return null;
    }
  })();
  const action = (() => {
    const link = (text: string, run: () => void) => (
      <button
        class="tk-link"
        onClick={(event) => {
          event.stopPropagation();
          run();
        }}
      >
        {text}
      </button>
    );
    switch (run.action) {
      case "open":
        return link(t("打开"), open);
      case "view":
        return link(t("查看"), open);
      case "cancel":
        return link(t("取消"), () => stopRun(run));
      case "session":
        return link(t("打开会话"), () => go(`/s/${encodeURIComponent(run.session!)}`));
      default:
        return null;
    }
  })();
  // 有网页可看的那步（合并请求）、失败的那步、等着的重试
  const linked = run.steps.filter((one) => one.url).at(-1);
  return (
    <div class={`tk-tr ${opens ? "click" : ""}`} onClick={() => opens && open()}>
      <span class="c1">
        {run.started}
        {run.trigger && <i class="tk-trig">{run.trigger}</i>}
      </span>
      <span class={`c2 ${tone(run.tone)}`}>
        {run.state === "proxy" ? <Icon name="loaderCircle" class="tk-spin" /> : <i class={`tk-dot ${run.hollow ? "hollow" : ""}`} />}
        {run.label}
      </span>
      <span class="c3">{run.took_cell}</span>
      <span class="c4">
        {linked && (
          <RunChip
            kind="on"
            mark={<Mark mark={linked.mark} />}
            text={run.link}
            tip={t("在浏览器中打开")}
            act={() => window.open(run.link_url, "_blank", "noopener")}
          />
        )}
        {run.failed && <RunChip kind="bad" mark={<Icon name="circleX" />} text={tf("{name} 失败", { name: run.failed })} />}
        {tree}
        {run.retry && (
          <RunChip mark={<Icon name="hourglass" />} text={run.retry}>
            <button
              class="tkr-x"
              title={t("取消重试")}
              onClick={(event) => {
                event.stopPropagation();
                stopRun(run);
              }}
            >
              <Icon name="x" />
            </button>
          </RunChip>
        )}
        <code class={run.line_tone ? tone(run.line_tone) : ""} title={run.line}>
          {run.line}
        </code>
      </span>
      <span class="c5">{action}</span>
    </div>
  );
}
