// 定时任务（同电脑版 fr-tasks 的 page.rs）：卡片、一个任务的详情和运行记录、一次运行（开着的终端、
// 接着聊的对话、结束后存下的画面）。
import { useEffect, useState } from "preact/hooks";
import { useTrigger } from "./triggers";
import { ChatPane } from "./Chat";
import { wall_when } from "./core/fr_web";
import { gitUrl } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { PresetIcon } from "./ManagePresets";
import { askEnd, rename } from "./sessionMenu";
import { call, connection, core, generation, go, hostName, sessionInfo, tasks, tick, type RunView, type TaskView } from "./state";
import { TaskEdit } from "./TaskEdit";
import { StillTerm, TermView } from "./Term";
import { dropPick, rawPicked } from "./termPrefs";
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
    return <RunPage key={run.id} task={task} run={run} />;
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

function TaskIcon(props: { task: TaskView; class?: string }) {
  return <PresetIcon icon={{ name: props.task.icon, logo: false, color: props.task.icon_color }} class={props.class} />;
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

/** 详情的信息卡（同电脑版）：位置、终端预设、模型、思考深度、需要确认时、运行前检查，下面「将运行」。 */
function Info(props: { task: TaskView; trigger?: string }) {
  const { task } = props;
  const byCommand = <span class="mut">{t("由命令指定")}</span>;
  return (
    <div class="tk-info">
      <div class="tk-cells">
        <div class="tk-cell">
          <small>{t("位置")}</small>
          <div class="tk-loc">
            <span title={`${hostName()} / ${task.location}`}>{`${hostName()} / ${task.location}`}</span>
            {task.worktree && (
              <span class="tk-tag">
                <Icon name="gitBranch" />
                {t("新工作树")}
              </span>
            )}
          </div>
        </div>
        <div class="tk-cell">
          <small>{t("终端预设")}</small>
          <div class="tk-preset">
            <TaskIcon task={task} />
            <span title={task.preset}>{task.preset}</span>
          </div>
        </div>
        <div class="tk-cell">
          <small>{t("模型")}</small>
          {task.custom ? byCommand : task.model ? <span class="mono" title={task.model}>{task.model}</span> : <span>{t("按程序设置")}</span>}
        </div>
        <div class="tk-cell">
          <small>{t("思考深度")}</small>
          {task.custom ? byCommand : <span>{task.effort}</span>}
        </div>
        <div class="tk-cell">
          <small>{t("需要确认时")}</small>
          {task.custom ? byCommand : <span>{task.confirm}</span>}
        </div>
        {task.check && (
          <div class="tk-cell">
            <small>{t("运行前检查")}</small>
            <span class="mono" title={task.check}>{task.check}</span>
          </div>
        )}
        {props.trigger && (
          <div class="tk-cell">
            <small>{t("触发器")}</small>
            <span title={props.trigger}>{props.trigger}</span>
          </div>
        )}
      </div>
      <div class="tk-cmd">
        <span class="mut">{t("将运行")}</span>
        <code title={task.command_line}>{task.command}</code>
        <span class="tk-chip">{task.prompt_chip}</span>
        {task.exits && <span class="mut">{t("运行结束即退出")}</span>}
        {task.custom && <span class="tk-own">{t("自定义")}</span>}
      </div>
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
        <span>{task.keep_note}</span>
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

function RunRow(props: { task: TaskView; run: RunView }) {
  const { task, run } = props;
  const opens = run.action === "open" || run.action === "view";
  const open = () => go(runUrl(task, run));
  const tree = (() => {
    switch (run.tree) {
      case "changed":
      case "kept":
        return (
          <button
            class="tk-tree on"
            title={t("打开工作树")}
            onClick={(event) => {
              event.stopPropagation();
              go(gitUrl(run.tree_path));
            }}
          >
            <Icon name="gitBranch" />
            {run.tree === "changed" ? tf("{n} 个文件有改动", { n: run.changes }) : t("工作树已保留")}
          </button>
        );
      case "gone":
        return (
          <span class="tk-tree">
            <Icon name="gitBranch" />
            {t("工作树已删除")}
          </span>
        );
      case "live":
        return (
          <span class="tk-tree" title={run.tree_path}>
            <Icon name="gitBranch" />
            {t("工作树")}
          </span>
        );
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
        return link(t("取消"), () => void attempt(() => call("task.cancel", { run: run.id })));
      case "session":
        return link(t("打开会话"), () => go(`/s/${encodeURIComponent(run.session!)}`));
      default:
        return null;
    }
  })();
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
        {tree}
        <code class={run.line_tone ? tone(run.line_tone) : ""} title={run.line}>
          {run.line}
        </code>
      </span>
      <span class="c5">{action}</span>
    </div>
  );
}

// ---------- 一次运行 ----------

function RunPage(props: { task: TaskView; run: RunView }) {
  const { task, run } = props;
  void tick.value;
  const live = connection() != null;
  const back = taskUrl(task);
  // 结束了、接着聊的对话还在：和开着的终端一样，下面是它，顶上有转为普通会话、结束
  const chat = run.ended ? run.chat : null;
  const ended = run.ended && !chat;
  const repo = task.in_task_dir ? "" : task.short_place;
  // 结束了、没存画面、也没有接着聊的：没什么可看，回到记录（同电脑版）
  const nothing = ended && !run.screen;
  useEffect(() => {
    if (nothing) go(back, true);
  }, [nothing]);
  // 这一页没有切回对话的按钮：重新打开这次运行就回到对话
  useEffect(() => () => void (chat && dropPick(chat)), [chat]);
  const detach = async () => {
    const label = core()?.task_detach_label(run.id) ?? "";
    const body = chat
      ? tf("对话将移至会话页的「{repo}」，不再属于这次运行。此操作无法撤销。", { repo })
      : task.stays
        ? tf("终端将移至会话页的「{repo}」，程序继续运行，不再自动结束。此操作无法撤销。", { repo })
        : tf("终端将移至会话页的「{repo}」，程序继续运行，不再计入「保留会话」。此操作无法撤销。", { repo });
    const sure = await confirm({ title: tf("将「{name}」转为普通会话？", { name: label }), body, action: t("转为普通会话") });
    if (!sure) return;
    const id = chat ?? run.term;
    if (!(await attempt(() => call("task.apply", { ops: [{ op: "detach", run: run.id }] })))) return;
    // 会话页里按任务的名字认得出是哪一个
    if (id && label) void rename(id, label);
    go(back, true);
  };
  const end = async () => {
    if (chat) {
      const sure = await confirm({ title: t("结束此对话？"), body: t("结束后仍可从这次运行继续对话。"), action: t("结束"), danger: true });
      if (!sure) return;
      try {
        await call("session.close", { id: chat });
      } catch (err) {
        fail(tf("结束对话失败：{err}", { err: reason(err) }));
      }
      return;
    }
    if (!run.term) return;
    const name = sessionInfo(run.term)?.name || task.name;
    if (!(await askEnd(run.term, repo, name, run.state === "running"))) return;
    try {
      await call("session.close", { id: run.term });
    } catch (err) {
      fail(tf("结束终端失败：{err}", { err: reason(err) }));
    }
  };
  // 顶上一条（同电脑版 `render_run`）：回到任务、什么时候的运行、状态、用时和位置、转为普通会话、结束
  const head = (
    <div class="tk-rhead">
      <button class="tk-rback" title={t("回到任务")} onClick={() => go(back)}>
        <Icon name="arrowL" />
        <span>{task.name}</span>
      </button>
      <i class="tk-rsep" />
      <b class="tk-rtitle">{run.at}</b>
      <span class={`tk-rstate ${tone(run.tone)}`}>
        <i class={`tk-dot ${run.state === "ended" ? "hollow" : ""}`} />
        {run.label}
      </span>
      <span class="tk-rmeta" title={`${run.elapsed} · ${hostName()} / ${task.location}`}>
        {`${run.elapsed} · ${hostName()} / ${task.location}`}
      </span>
      {!ended && !task.in_task_dir && (
        <button class="btn bsm" disabled={!live} onClick={() => void detach()}>
          <Icon name="ext" />
          {t("转为普通会话")}
        </button>
      )}
      {!ended && (
        <button class="btn bsm" disabled={!live} onClick={() => void end()}>
          <Icon name="stop" />
          {t("结束")}
        </button>
      )}
    </div>
  );
  if (ended) {
    return (
      <div class="tk-run">
        {head}
        <div class="tk-rbody">
          <EndedBanner task={task} run={run} />
          <RunScreen run={run.id} />
        </div>
      </div>
    );
  }
  // 开着的：一行说明，下面全是它的终端（或接着聊的对话）
  const note = (() => {
    if (chat) {
      return task.in_task_dir
        ? t("可继续对话。未关联仓库的任务仅在定时任务中查看运行。")
        : tf("可继续对话。转为普通会话后，对话将移至会话页的「{repo}」。", { repo });
    }
    if (task.in_task_dir) return t("可继续输入。未关联仓库的任务仅在定时任务中查看运行。");
    return task.stays
      ? tf("可继续输入。转为普通会话后，终端将移至会话页的「{repo}」，不再自动结束。", { repo })
      : tf("可继续输入。转为普通会话后，终端将移至会话页的「{repo}」，不再计入「保留会话」。", { repo });
  })();
  // 对话页里点了「切换到终端」：看它的终端
  const raw = chat != null && rawPicked(chat);
  const body = chat && raw ? (
    <TermView key={chat} id={chat} watch bare head={() => null} />
  ) : chat ? (
    <ChatPane key={chat} source={{ kind: "live", id: chat, cwd: sessionInfo(chat)?.cwd ?? "", root: core()?.session_root(chat) }} />
  ) : run.term && live ? (
    <TermView key={run.term} id={run.term} watch bare head={() => null} />
  ) : (
    <div class="tk-center">
      {!live || run.state === "unknown" ? (
        <>
          <Icon name="cloudOff" />
          {tf("{host} 未连接，终端状态未知。", { host: hostName() })}
        </>
      ) : (
        t("正在连接终端…")
      )}
    </div>
  );
  return (
    <div class="tk-run">
      {head}
      <div class="tk-rnote">
        <Icon name="info" />
        <span>{note}</span>
      </div>
      <div class="tk-rbody">{body}</div>
    </div>
  );
}

/** 结束了的运行上面的横幅（同电脑版 `render_ended_banner`）：为什么结束、打开工作树、继续对话。 */
function EndedBanner(props: { task: TaskView; run: RunView }) {
  const { run } = props;
  const [busy, setBusy] = useState(false);
  const resume = async () => {
    setBusy(true);
    try {
      // 开出来的对话算这次运行的：主机把运行记录推过来以后，这一页原地换成对话
      await call("task.continue", { run: run.id });
    } catch (err) {
      fail(tf("无法继续对话：{err}", { err: reason(err) }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="sbn">
      <Icon name="term" />
      <span class="sbt">{t("已结束")}</span>
      <span class="sbd" title={run.ended_note}>
        {run.ended_note}
      </span>
      {run.kept_tree && (
        <button class="btn bgh bsm" onClick={() => go(gitUrl(run.kept_tree!))}>
          {t("打开工作树")}
        </button>
      )}
      {run.moved_chat ? (
        <button class="btn pri bsm" onClick={() => go(`/s/${encodeURIComponent(run.moved_chat!)}`)}>
          {t("打开对话")}
        </button>
      ) : (
        run.can_continue && (
          <button class="btn pri bsm" title={t("在此接续本次运行的对话")} disabled={busy} onClick={() => void resume()}>
            {busy && <i class="spin sm" />}
            {t("继续对话")}
          </button>
        )
      )}
    </div>
  );
}

/** 结束了的运行存下的画面（同电脑版 `render_screen`）：在读、读不到、主机没连着时写一句。 */
function RunScreen(props: { run: string }) {
  const [bytes, setBytes] = useState<Uint8Array | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const round = generation.value;
  const conn = connection();
  useEffect(() => {
    let gone = false;
    setWhy(null);
    void conn?.fetch("task.screen", { run: props.run }).then(
      ({ payload }) => !gone && setBytes(payload),
      (err) => !gone && setWhy(reason(err)),
    );
    return () => {
      gone = true;
    };
  }, [props.run, round]);
  const [cols, rows] = Array.from(core()?.run_size(props.run) ?? [120, 36]);
  if (!conn) {
    return (
      <div class="tk-center">
        <Icon name="cloudOff" />
        {tf("{host} 未连接。", { host: hostName() })}
      </div>
    );
  }
  if (why) return <div class="tk-center bad">{why}</div>;
  if (!bytes) return <div class="tk-center">{t("正在读取…")}</div>;
  return <StillTerm bytes={bytes} cols={cols} rows={rows} />;
}
