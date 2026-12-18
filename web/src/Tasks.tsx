// 定时任务：列表、一个任务的运行记录、一次运行（开着的终端、跑完的回答或最后的画面）。
import { useEffect, useState } from "preact/hooks";
import { ChatPane } from "./Chat";
import { Head } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { toolIcon } from "./Shell";
import { call, connection, core, generation, go, sessionInfo, tasks, type RunView, type TaskView } from "./state";
import { TaskEdit } from "./TaskEdit";
import { StillTerm, TermView } from "./Term";
import { attempt, confirm, fail, Item, Popup, reason, Switch } from "./ui";

export function TasksPage(props: { task?: string; run?: string; edit?: boolean; from?: string; repo?: string; host: string }) {
  if (props.edit && !props.run) {
    return <TaskEdit key={props.task ?? props.from ?? ""} id={props.task} from={props.from} repo={props.repo} host={props.host} />;
  }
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

function TaskList() {
  const list = tasks.value;
  return (
    <div class="chat">
      <div class="list">
        <h3>
          <button class="ib back" title={t("返回")} onClick={() => go("/")}>
            <Icon name="left" />
          </button>
          {t("定时任务")}
          <span class="sp" />
          {list.length > 0 && (
            <button class="btn pri" disabled={!connection()} onClick={() => go("/tasks?new")}>
              <Icon name="plus" />
              {t("新建任务")}
            </button>
          )}
        </h3>
        {/* 空的（同电脑版）：时钟、一句说明、「新建任务」 */}
        {list.length === 0 && (
          <div class="tempty">
            <Icon name="clock" />
            <b>{t("暂无定时任务")}</b>
            <span>{t("主机按计划在终端运行程序并发送提示词，无需打开 Kuai。")}</span>
            <button class="btn pri" disabled={!connection()} onClick={() => go("/tasks?new")}>
              <Icon name="plus" />
              {t("新建任务")}
            </button>
            {!connection() && <small>{t("连接主机后才能新建任务。")}</small>}
          </div>
        )}
        {list.map((task) => {
          const icon = toolIcon(task.tool);
          const last = task.runs[0];
          const line = [
            task.place,
            task.schedule,
            task.program,
            task.enabled ? (task.next ? tf("下次运行 {time}", { time: task.next }) : "") : t("已暂停"),
          ].filter(Boolean);
          return (
            <div key={task.id} class="trow click" onClick={() => go(`/tasks/${encodeURIComponent(task.id)}`)}>
              <Icon name={icon.name} class={icon.class} />
              <div class="tx">
                <b>
                  {task.name}
                  {task.attention > 0 && <i class="att" title={t("待查看")} />}
                </b>
                <span>{line.join(" · ")}</span>
                {last && (
                  <span>
                    {[last.at, last.label, last.took].filter(Boolean).join(" · ")}
                  </span>
                )}
              </div>
              <button
                class="btn"
                onClick={(event) => {
                  event.stopPropagation();
                  runNow(task);
                }}
              >
                <Icon name="play" />
                {t("立即运行")}
              </button>
              <span onClick={(event) => event.stopPropagation()}>
                <Switch on={task.enabled} label={t("启用任务")} onChange={(on) => enable(task, on)} />
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

const RUN_CLASS: Partial<Record<RunView["state"], string>> = {
  running: "run",
  proxy: "run",
  asking: "wait",
  failed: "bad",
};

function TaskPage(props: { task: TaskView }) {
  const { task } = props;
  return (
    <>
      <Head back="/tasks" title={task.name} sub={[task.place, task.schedule, task.program].filter(Boolean).join(" · ")}>
        <button class="btn" onClick={() => runNow(task)}>
          <Icon name="play" />
          {t("立即运行")}
        </button>
        <Switch on={task.enabled} label={t("启用任务")} onChange={(on) => enable(task, on)} />
        <Popup
          button={(isOpen, toggle) => (
            <button class={`ib ${isOpen ? "on" : ""}`} title={t("更多")} onClick={toggle}>
              <Icon name="more" />
            </button>
          )}
        >
          {(close) => (
            <>
              <Item
                icon="pen"
                text={t("编辑")}
                onClick={() => {
                  close();
                  go(`/tasks/${encodeURIComponent(task.id)}?edit`);
                }}
              />
              <Item
                icon="trash"
                text={t("删除…")}
                danger
                onClick={() => {
                  close();
                  void remove(task);
                }}
              />
            </>
          )}
        </Popup>
      </Head>
      <div class="chat">
        <div class="list">
          {task.prompt && <div class="prompt">{task.prompt}</div>}
          <h5>
            {t("运行记录")}
            {task.enabled && task.next && <span>{tf("下次运行 {time}", { time: task.next })}</span>}
          </h5>
          {task.runs.length === 0 && <div class="none big">{t("暂无运行记录")}</div>}
          {task.runs.map((run) => {
            const can = run.term != null || run.screen || run.answer || run.chat != null;
            return (
              <div
                key={run.id}
                class={`trow ${can ? "click" : ""}`}
                onClick={() => can && go(`/tasks/${encodeURIComponent(task.id)}/${encodeURIComponent(run.id)}`)}
              >
                <div class="tx">
                  <b>
                    {run.at}
                    {run.attention && <i class="att" title={t("待查看")} />}
                  </b>
                  {run.last && <span class="one">{run.last}</span>}
                </div>
                <span class={`st ${RUN_CLASS[run.state] ?? ""}`}>
                  {RUN_CLASS[run.state] && <i />}
                  {[run.label, run.took].filter(Boolean).join(" · ")}
                </span>
              </div>
            );
          })}
        </div>
      </div>
    </>
  );
}

function RunPage(props: { task: TaskView; run: RunView }) {
  const { task, run } = props;
  const back = `/tasks/${encodeURIComponent(task.id)}`;
  // 读得到回答的先看回答，另一边是最后的画面
  const [screen, setScreen] = useState(!run.answer);
  const title = `${task.name} · ${run.at}`;
  const sub = [run.label, run.took].filter(Boolean).join(" · ");
  // 「继续对话」开的对话算这次运行的：原地接着聊，不进会话列表；转为普通会话后才挪过去
  if (run.chat) {
    const chat = run.chat;
    const end = async () => {
      const sure = await confirm({
        title: t("结束此对话？"),
        body: t("结束后仍可从这次运行继续对话。"),
        action: t("结束"),
        danger: true,
      });
      if (sure) void attempt(() => call("session.close", { id: chat }));
    };
    const detach = async () => {
      const sure = await confirm({
        title: tf("将「{name}」转为普通会话？", { name: task.name }),
        action: t("转为普通会话"),
      });
      if (sure) void attempt(() => call("task.apply", { ops: [{ op: "detach", run: run.id }] }));
    };
    return (
      <>
        <Head back={back} title={title} sub={sub}>
          <button class="btn" onClick={() => void detach()}>
            {t("转为普通会话")}
          </button>
          <button class="btn" onClick={() => void end()}>
            {t("结束")}
          </button>
        </Head>
        <ChatPane key={chat} source={{ kind: "live", id: chat, cwd: sessionInfo(chat)?.cwd ?? "", root: core()?.session_root(chat) }} />
      </>
    );
  }
  if (run.term) {
    return (
      <TermView
        key={run.term}
        id={run.term}
        head={(buttons) => (
          <Head back={back} title={title} sub={sub}>
            {buttons}
            <button
              class="btn"
              onClick={() => void attempt(() => call("task.cancel", { run: run.id })).then((done) => done && go(back))}
            >
              {t("停止")}
            </button>
          </Head>
        )}
      />
    );
  }
  // 开出来的对话算这次运行的：主机把运行记录推过来以后，这一页原地换成对话
  const resume = async () => {
    try {
      await call("task.continue", { run: run.id });
    } catch (err) {
      fail(tf("无法继续对话：{err}", { err: reason(err) }));
    }
  };
  return (
    <>
      <Head back={back} title={title} sub={sub}>
        {run.answer && run.screen && (
          <span class="seg">
            <button class={screen ? "" : "on"} onClick={() => setScreen(false)}>
              {t("对话")}
            </button>
            <button class={screen ? "on" : ""} onClick={() => setScreen(true)}>
              {t("终端")}
            </button>
          </span>
        )}
        {run.moved_chat != null ? (
          <button class="btn" onClick={() => go(`/s/${encodeURIComponent(run.moved_chat!)}`)}>
            {t("打开对话")}
          </button>
        ) : run.can_continue ? (
          <button class="btn" onClick={() => void resume()}>
            {t("继续对话")}
          </button>
        ) : (
          run.no_continue && (
            <button class="btn" disabled title={run.no_continue}>
              {t("继续对话")}
            </button>
          )
        )}
      </Head>
      {screen && run.screen ? (
        <RunScreen run={run.id} />
      ) : run.answer ? (
        <ChatPane source={{ kind: "run", run: run.id }} />
      ) : (
        <div class="empty">{run.last || t("未保存终端画面")}</div>
      )}
    </>
  );
}

function RunScreen(props: { run: string }) {
  const [bytes, setBytes] = useState<Uint8Array | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const round = generation.value;
  useEffect(() => {
    let gone = false;
    void connection()
      ?.fetch("task.screen", { run: props.run })
      .then(
        ({ payload }) => !gone && setBytes(payload),
        (err) => !gone && setWhy(reason(err)),
      );
    return () => {
      gone = true;
    };
  }, [props.run, round]);
  const [cols, rows] = Array.from(core()?.run_size(props.run) ?? [120, 36]);
  if (why) return <div class="empty">{why}</div>;
  return <StillTerm bytes={bytes} cols={cols} rows={rows} />;
}
