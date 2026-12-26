// 定时任务（同电脑版 fr-tasks 的 page.rs）：左边任务的列表，右边选中的那个和它的运行记录。一次运行在 TaskRun.tsx。
import { useEffect, useState } from "preact/hooks";
import type { ComponentChildren } from "preact";
import { useTrigger } from "./triggers";
import type { Found } from "./Chat";
import { wall_when } from "./core/fr_web";
import { gitUrl } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { CreateButton, Facts, ListPage, MoreButton, Nt, PageHead, Row, Cell, Strip } from "./lay";
import { PresetIcon } from "./ManagePresets";
import { call, connection, core, generation, go, hostName, link, narrow, tasks, type RunView, type TaskView } from "./state";
import { TaskEdit } from "./TaskEdit";
import { Lacking, Mark } from "./taskParts";
import { RunPage, stopRun } from "./TaskRun";
import { attempt, confirm, fail, reason, Switch, useWidth } from "./ui";
import "./tasks.css";

export function TasksPage(props: { task?: string; run?: string; edit?: boolean; from?: string; repo?: string; copy?: string; found?: Found; host: string }) {
  // 新建、编辑是对话框，盖在任务详情（编辑的）或列表上（同电脑版）
  const editing = props.edit && !props.run && (
    <TaskEdit key={props.task ?? props.from ?? props.copy ?? ""} id={props.task} from={props.from} repo={props.repo} copy={props.copy} host={props.host} />
  );
  return (
    <>
      <TaskBody task={props.task} run={props.run} found={props.found} />
      {editing}
    </>
  );
}

function TaskBody(props: { task?: string; run?: string; found?: Found }) {
  const task = props.task ? tasks.value.find((one) => one.id === props.task) : undefined;
  if (task && props.run) {
    const run = task.runs.find((one) => one.id === props.run);
    if (!run) return <div class="empty">{t("运行记录不存在")}</div>;
    return <RunPage key={run.id} task={task} run={run} back={taskUrl(task)} found={props.found} onFound={() => go(runUrl(task, run), true)} />;
  }
  return <TaskList picked={task} />;
}

const taskUrl = (task: TaskView) => `/tasks/${encodeURIComponent(task.id)}`;
const runUrl = (task: TaskView, run: RunView) => `${taskUrl(task)}/${encodeURIComponent(run.id)}`;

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

/** 一次运行怎么样：在跑的是筷子，别的写成字；等着的琥珀，没成的红，其余灰。 */
export function StateMark(props: { run: RunView }) {
  const { run } = props;
  if (run.state === "running") return <i class="spin sm" title={run.label} />;
  return (
    <span class={`tk-st ${run.tone}`}>
      {run.state === "proxy" && <i class="spin" />}
      {run.label}
    </span>
  );
}

// ---------- 列表 ----------

function TaskList(props: { picked?: TaskView }) {
  const list = tasks.value;
  const live = connection() != null;
  const zone = list.find((task) => task.zone)?.zone ?? "";
  const host = hostName();
  const note = list.length === 0 ? "" : !live ? tf("{host} 未连接", { host }) : zone && tf("按 {host} 的时区运行（{zone}）", { host, zone });
  const head = (
    <PageHead title={t("定时任务")} note={note}>
      <CreateButton text={t("新建任务")} title={live ? undefined : t("连接主机后才能新建任务。")} disabled={!live} onClick={() => go("/tasks?new")} />
    </PageHead>
  );
  if (list.length === 0) {
    return (
      <div class="ly-page">
        {head}
        {link.value.phase === "live" || !live ? (
          <div class="tk-empty">
            <Icon name="clock" />
            <b>{t("暂无定时任务")}</b>
            <span>{live ? t("主机按计划在终端运行程序并发送提示词，无需打开 Kuai。") : t("连接主机后才能新建任务。")}</span>
          </div>
        ) : null}
      </div>
    );
  }
  const now = props.picked ?? list[0];
  return (
    <ListPage
      picked={!!props.picked}
      top={head}
      list={
        <div class="ly-rows tk-rows">
          {list.map((task) => (
            <TaskRow key={task.id} task={task} on={!narrow.value && task === now} />
          ))}
        </div>
      }
      detail={<Detail key={now.id} task={now} />}
    />
  );
}

/** 一个任务：图标、名字，下面一行什么时候运行、在哪；右边是要紧的那次的状态、已暂停，别的写多久以后运行。 */
function TaskRow(props: { task: TaskView; on: boolean }) {
  const { task } = props;
  const latest = task.runs.find((run) => run.going || run.attention);
  return (
    <Row
      lead={<TaskIcon task={task} />}
      title={task.name}
      small={`${task.schedule} · ${task.short_place}`}
      on={props.on}
      off={!task.enabled}
      onPick={() => go(taskUrl(task))}
    >
      {latest ? (
        <Cell>
          <StateMark run={latest} />
        </Cell>
      ) : (
        task.badge && <Cell>{task.badge}</Cell>
      )}
    </Row>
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

function Detail(props: { task: TaskView }) {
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
  const state = !task.enabled ? t("已暂停") : task.manual ? "" : task.next_until ? nextLine(task) : task.event ? "" : t("不会再运行");
  const strips = [
    trust?.trusted === false && !trusted && (
      <Strip key="trust" icon="shieldAlert" tone="warn">
        <span>{tf("{program} 尚未信任 {repo}，运行将等待确认。", { program: trust.look.program, repo: trust.look.repo })}</span>
        <button class="btn h24" onClick={() => void trustNow()}>
          {t("信任此目录")}
        </button>
      </Strip>
    ),
    ...(live
      ? task.lost.map((one) => (
          <Strip key={one.plugin} icon="unplug" tone="warn">
            <Lacking kind={one.kind} plugin={one.plugin} id={one.key} onLeave={go} />
          </Strip>
        ))
      : []),
    live && task.enabled && trigger?.error && (
      <Strip key="trigger" icon="triangleAlert" tone="warn">
        <span>{tf("触发器未生效：{err}", { err: trigger.error })}</span>
      </Strip>
    ),
    !live && (
      <Strip key="off" icon="triangleAlert">
        <span>{t("主机未连接，显示断开前的内容。")}</span>
      </Strip>
    ),
  ].filter(Boolean);
  return (
    <>
      {narrow.value && <PageHead title={t("定时任务")} onBack={() => go("/tasks")} />}
      <div class="ly-info tk-info">
        <div class="tk-dhead">
          <h2>{task.name}</h2>
          <span title={t("启用任务")}>
            <Switch small on={task.enabled} label={t("启用任务")} disabled={!live} onChange={(on) => enable(task, on)} />
          </span>
        </div>
        <div class="ly-acts">
          <button class="btn h24" disabled={!live} onClick={() => runNow(task)}>
            <Icon name="play" />
            {t("立即运行")}
          </button>
          <button class="btn h24" disabled={!live} onClick={() => go(`${taskUrl(task)}?edit`)}>
            <Icon name="pencil" />
            {t("编辑")}
          </button>
          <MoreButton
            disabled={!live}
            items={() => [
              { text: t("复制为新任务…"), run: () => go(`/tasks?new&copy=${encodeURIComponent(task.id)}`) },
              { sep: true },
              { text: t("删除…"), run: () => void remove(task) },
            ]}
          />
        </div>
        {strips.length > 0 && <div class="tk-strips">{strips}</div>}
        <TaskFacts task={task} state={state} trigger={trigger?.text} />
        <Runs task={task} />
      </div>
    </>
  );
}

/** 一个值，后面可以跟一句小字；放不下时小字换到下一行。 */
const Fact = (props: { children: ComponentChildren; small?: string }) => (
  <span class="tk-fact">
    {props.children}
    {props.small && <small>{props.small}</small>}
  </span>
);

/** 模型、思考深度、确认方式；命令、插件的种类、自定义命令的没有这一句。 */
function settingsText(task: TaskView): string {
  if (task.job || task.custom) return "";
  const out = [task.model, task.effort !== t("默认") && `${t("思考深度")} ${task.effort}`, task.confirm !== t("按程序设置") && task.confirm];
  return out.filter(Boolean).join(" · ") || t("按程序设置");
}

/** 什么时候、在哪、运行什么、设了的规则。 */
function TaskFacts(props: { task: TaskView; state: string; trigger?: string }) {
  const { task } = props;
  const how = [!task.job && task.prompt_chip, task.exits && t("运行结束即退出"), task.custom && t("自定义")].filter(Boolean).join(" · ");
  return (
    <Facts
      rows={[
        [t("时间"), <Fact small={props.state}>{task.schedule}</Fact>],
        [t("位置"), task.location],
        !!task.runner && [
          t("运行环境|字段"),
          <span class="tk-with" title={task.runner.tip}>
            <Mark mark={task.runner.mark} />
            <span>{task.runner.label || task.runner.name}</span>
          </span>,
        ],
        [
          t("运行内容"),
          <Fact small={settingsText(task)}>
            <span class="tk-with">
              <TaskIcon task={task} />
              <span>{task.preset}</span>
            </span>
          </Fact>,
        ],
        !!task.command && [
          t("将运行"),
          <Fact small={how}>
            <code title={task.command_line}>{task.command}</code>
          </Fact>,
        ],
        task.chain.length > 0 && [t("步骤"), <Chain task={task} />],
        !!task.prompt && [t("提示词"), <span class="tk-prompt">{task.prompt}</span>],
        ...[...task.facts, ...task.rules].map((one): [string, ComponentChildren] => [one.label, one.value]),
        !!props.trigger && [t("触发器"), props.trigger],
      ]}
    />
  );
}

/** 「步骤」：运行前的，运行内容，运行后的，用箭头连着；插件不在了的是琥珀的。 */
function Chain(props: { task: TaskView }) {
  return (
    <span class="tk-chain">
      {props.task.chain.map((one, index) => (
        <>
          {index > 0 && <Icon name="right" class="cv" />}
          <span class={`tk-with ${one.gone ? "gone" : ""}`} title={one.tip || one.name}>
            {one.core && !one.gone ? <TaskIcon task={props.task} /> : <Mark mark={one.mark} />}
            <span>{one.code ? <code>{one.name}</code> : one.name}</span>
          </span>
        </>
      ))}
    </span>
  );
}

/** 运行记录窄于这么多，一次运行折成两行 */
const RUNS_MIN = 480;

/** 运行记录：一行一次，点开着的、存了画面的进运行页。 */
function Runs(props: { task: TaskView }) {
  const { task } = props;
  const [width, box] = useWidth();
  return (
    <div ref={box}>
      <div class="tk-rhd">
        <span>{t("运行记录")}</span>
        {task.keep_note && <small>{task.keep_note}</small>}
      </div>
      {task.runs.length === 0 ? <Nt>{task.empty_note}</Nt> : task.runs.map((run) => <RunRow key={run.id} task={task} run={run} slim={width > 0 && width < RUNS_MIN} />)}
    </div>
  );
}

/** 运行记录里的小牌：工作树、合并请求、失败的步骤、等着的重试。放不下时缩窄，悬停写全文，下一行是 `tip` */
function RunChip(props: { kind?: "on" | "bad"; mark: ComponentChildren; text: string; tip?: string; act?: () => void; children?: ComponentChildren }) {
  const { kind = "", mark, text, tip, act, children } = props;
  const same = { class: `tk-chip2 ${kind}`, title: tip ? `${text}\n${tip}` : text };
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

function RunRow(props: { task: TaskView; run: RunView; slim: boolean }) {
  const { task, run } = props;
  const opens = run.action === "open" || run.action === "view" || run.action === "session";
  const open = () => go(run.action === "session" ? `/s/${encodeURIComponent(run.session!)}` : runUrl(task, run));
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
  // 有网页可看的那步（合并请求）、失败的那步、等着的重试
  const linked = run.steps.filter((one) => one.url).at(-1);
  const last = (
    <span class="tk-last">
      {run.trigger && <i>{run.trigger}</i>}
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
            class="tk-x"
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
      <span class={`tx ${run.line_tone}`}>{run.line}</span>
    </span>
  );
  return (
    <div
      class={`tk-run-r ${opens ? "click" : ""} ${props.slim ? "slim" : ""}`}
      role={opens ? "button" : undefined}
      tabIndex={opens ? 0 : undefined}
      aria-label={`${run.started} · ${run.label}`}
      onClick={() => opens && open()}
      onKeyDown={(event) => opens && event.key === "Enter" && event.target === event.currentTarget && open()}
    >
      <span class="at">{run.started}</span>
      {props.slim ? <span class="sp" /> : last}
      {run.took_cell !== "—" && <span class="took">{run.took_cell}</span>}
      {run.action === "cancel" && (
        <button
          class="lnk"
          onClick={(event) => {
            event.stopPropagation();
            stopRun(run);
          }}
        >
          {t("取消")}
        </button>
      )}
      <span class="how">
        <StateMark run={run} />
      </span>
      {props.slim && last}
    </div>
  );
}
