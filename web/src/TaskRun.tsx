// 一次运行（同电脑版 fr-tasks 的 page.rs）：左边是各步的结果，右边是点着的那一步：运行内容是它的终端、接着聊的
// 对话、结束后存下的画面，别的步骤是输出。没设步骤的没有左边一栏。
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ComponentChildren } from "preact";
import { ChatPane, SleptTalk, type Found } from "./Chat";
import { human_size } from "./core/fr_web";
import { gitUrl } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { RunnerTag } from "./Runner";
import { exportChat } from "./sessionExport";
import { askEnd, rename } from "./sessionMenu";
import { call, connection, core, generation, go, hostName, narrow, sessionInfo, tick, type AnswerView, type RunStep, type RunView, type TaskView } from "./state";
import { StillTerm, TermView } from "./Term";
import { dropPick, rawPicked, showsTalk, toggleTalk } from "./termPrefs";
import { attempt, confirm, fail, Popup, reason, useWidth } from "./ui";
import "./taskRun.css";

/** 窄于这么多，左边一栏改成顶上一行 */
const RAIL = 820;

const SIGNS: Record<RunStep["state"], string> = {
  ok: "circleCheck",
  fail: "circleX",
  skip: "circleMinus",
  busy: "loaderCircle",
  ask: "shieldAlert",
  wait: "circle",
};

const web = (url: string) => void window.open(url, "_blank", "noopener");

/** 结束了的运行看画面还是对话，记在哪（`run:` 同 RUN_TERM），同归档的。 */
const picks = (run: RunView) => ({ id: `run:${run.id}`, chat_first: false });

/** 停下运行前后的步骤、等着的重试。 */
export const stopRun = (run: RunView) => void attempt(() => call("task.cancel", { run: run.id }));

/** `found`：从「搜索对话」来的，看它的对话、接着找；`onFound`：查找栏关了。 */
export function RunPage(props: { task: TaskView; run: RunView; back: string; found?: Found; onFound: () => void }) {
  const { task, run, back } = props;
  void tick.value;
  const live = connection() != null;
  // 结束了、接着聊的对话还在：和开着的终端一样，下面是它，顶上有转为普通会话、结束
  const chat = run.ended ? run.chat : null;
  const open = chat != null || run.term != null;
  const repo = task.in_task_dir ? "" : task.short_place;
  // 没什么可看的回到记录（同电脑版）
  const seen = open || run.screen || run.answer;
  const nothing = !seen && run.steps.length === 0;
  useEffect(() => {
    if (nothing) go(back, true);
  }, [nothing]);
  // 这一页没有切回对话的按钮：重新打开这次运行就回到对话
  useEffect(() => () => void (chat && dropPick(chat)), [chat]);

  // 看着第几步。没挑过的跟着走，已经在看运行内容的不跳开；一打开什么都还没开始的不算
  const at = run.steps.findIndex((one) => one.part === "run");
  const [look, setLook] = useState(props.found ? Math.max(at, 0) : run.look);
  const picked = useRef(!!props.found);
  useEffect(() => {
    if (!picked.current && (look !== at || run.steps[at]?.state === "wait")) setLook(run.look);
  }, [run.look]);
  const pick = (index: number) => {
    picked.current = true;
    setLook(index);
  };
  const [width, box] = useWidth();
  const slim = width > 0 ? width < RAIL : narrow.value;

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

  const meta = [run.elapsed, `${hostName()} / ${task.location}`].filter(Boolean).join(" · ");
  const moves = chat
    ? tf("对话将移至会话页的「{repo}」", { repo })
    : task.stays
      ? tf("终端将移至会话页的「{repo}」，不再自动结束", { repo })
      : tf("终端将移至会话页的「{repo}」，不再计入「保留会话」", { repo });
  const step = run.steps[look];
  const side = step && step.part !== "run" ? step : null;
  return (
    <div class="tk-run" ref={box}>
      <div class="tk-rhead">
        <button class="tk-rback" title={t("回到任务")} onClick={() => go(back)}>
          <Icon name="arrowL" />
          <span>{task.name}</span>
        </button>
        <i class="tk-rsep" />
        <b class="tk-rtitle">{run.at}</b>
        <span class={`tk-rstate tk-${run.tone}`}>
          <i class={`tk-dot ${run.hollow ? "hollow" : ""}`} />
          {run.label}
        </span>
        <span class="tk-rmeta" title={meta}>
          {meta}
        </span>
        {run.runner && <RunnerTag runner={run.runner} />}
        {run.answers.length > 0 && <Answers list={run.answers} />}
        {!open && !side && run.talk_saved && (
          <button class="ib" title={showsTalk(picks(run)) ? t("切换到终端") : t("切换到对话")} onClick={() => toggleTalk(picks(run))}>
            <Icon name={showsTalk(picks(run)) ? "term" : "chat"} />
          </button>
        )}
        {run.can_detach && (
          <button class="btn bsm" disabled={!live} title={moves} onClick={() => void detach()}>
            <Icon name="ext" />
            {t("转为普通会话")}
          </button>
        )}
        {(run.cancel === "run" || run.cancel === "after") && (
          <button class="btn bsm" disabled={!live} onClick={() => stopRun(run)}>
            <Icon name="x" />
            {run.cancel === "run" ? t("取消运行") : t("停止步骤")}
          </button>
        )}
        {open && (
          <button class="btn bsm" disabled={!live} onClick={() => void end()}>
            <Icon name="stop" />
            {t("结束")}
          </button>
        )}
      </div>
      {run.notice && (
        <div class="tk-rnote tkr-warn">
          <Icon name="hourglass" />
          <span>{run.notice}</span>
          {run.cancel === "retry" && (
            <button class="lk" disabled={!live} onClick={() => stopRun(run)}>
              {t("取消重试")}
            </button>
          )}
        </div>
      )}
      <div class={`tk-rbody ${run.steps.length > 0 ? "tkr-body" : ""} ${slim ? "slim" : ""}`}>
        {run.steps.length > 0 && <Steps run={run} seen={seen} look={look} slim={slim} pick={pick} />}
        {side ? <Output key={side.index} run={run.id} step={side} /> : <Main task={task} run={run} chat={chat} live={live} found={props.found} onFound={props.onFound} />}
      </div>
    </div>
  );
}

function Sign(props: { step: RunStep }) {
  const { step } = props;
  return (
    <span class={`tkr-sign tk-${step.tone}`} title={step.label}>
      <Icon name={SIGNS[step.state]} class={step.state === "busy" ? "tk-spin" : ""} />
    </span>
  );
}

/** 各步的结果：左边一栏，窄了是顶上一行。看得到东西的点得开。`seen`：运行内容有终端、对话、画面可看。 */
function Steps(props: { run: RunView; seen: boolean; look: number; slim: boolean; pick: (index: number) => void }) {
  const { run, look, pick } = props;
  const opens = (one: RunStep) => (one.part === "run" ? props.seen : one.output);
  const name = (one: RunStep) => (one.code ? <code>{one.name}</code> : one.name);
  const link = (one: RunStep) => (one.text ? one.text : one.name);
  const line = useRef<HTMLDivElement>(null);
  // 窄屏上横着滚：看着的那一步要在画面里
  useLayoutEffect(() => {
    const box = line.current;
    const on = box?.querySelector("button.on");
    if (!box || !on) return;
    const [outer, inner] = [box.getBoundingClientRect(), on.getBoundingClientRect()];
    box.scrollLeft += inner.left - outer.left - (outer.width - inner.width) / 2;
  }, [look, props.slim]);
  if (props.slim) {
    return (
      <div class="tkr-strip">
        <div class="tkr-line" ref={line}>
          {run.steps.map((one, index) => (
            <>
              {index > 0 && <Icon name="right" />}
              <button
                class={`${one.state} ${index === look ? "on" : ""}`}
                disabled={!opens(one)}
                title={[one.name, one.label, one.text].filter(Boolean).join(" · ")}
                onClick={() => pick(index)}
              >
                <Sign step={one} />
                <span>{name(one)}</span>
              </button>
            </>
          ))}
        </div>
        {run.steps
          .filter((one) => one.url)
          .map((one) => (
            <button class="btn bsm tkr-link" title={link(one)} onClick={() => web(one.url)}>
              <Icon name="ext" />
              <span>{link(one)}</span>
            </button>
          ))}
      </div>
    );
  }
  return (
    <div class="tkr-rail">
      {run.steps.map((one, index) => {
        const can = opens(one);
        return (
          <>
            {one.part !== run.steps[index - 1]?.part && <h5>{one.part_name}</h5>}
            <div class={`tkr-s ${one.state} ${index === look ? "on" : ""} ${can ? "click" : ""}`}>
              <button disabled={!can} onClick={() => pick(index)}>
                <Sign step={one} />
                <span>
                  <b title={one.name}>{name(one)}</b>
                  {one.text && <small title={one.text}>{one.text}</small>}
                </span>
              </button>
              {one.url && (
                <button class="ib" title={t("在浏览器中打开")} onClick={() => web(one.url)}>
                  <Icon name="ext" />
                </button>
              )}
            </div>
          </>
        );
      })}
    </div>
  );
}

/** 自动回答过几次，点开逐条看：什么时候、问的什么、怎么答的，悬停看照的哪几条规则。 */
function Answers(props: { list: AnswerView[] }) {
  return (
    <Popup
      class="tkr-answers"
      button={(open, toggle) => (
        <button class="lk tkr-said" aria-expanded={open} onClick={toggle}>
          {tf("自动回答 {n} 次", { n: props.list.length })}
        </button>
      )}
    >
      {() =>
        props.list.map((one) => (
          <div class="tkr-a" title={one.rules}>
            <span class="tk-mute">{one.at}</span>
            <span class="tk-mute">{one.on}</span>
            <code title={one.asked}>{one.asked}</code>
            <b class={one.denied ? "tk-bad" : ""} title={one.said}>
              {one.said}
            </b>
          </div>
        ))
      }
    </Popup>
  );
}

function Center(props: { icon?: string; bad?: boolean; children: ComponentChildren }) {
  return (
    <div class={`tk-center ${props.bad ? "bad" : ""}`}>
      {props.icon && <Icon name={props.icon} />}
      <span class="tkr-why">{props.children}</span>
    </div>
  );
}

/** 一步的输出：正在做的隔一会儿再读，停在最底下的跟着滚。没有输出的居中写它的结果。 */
function Output(props: { run: string; step: RunStep }) {
  const { run, step } = props;
  const [got, setGot] = useState<{ output: string; cut?: number } | null>(null);
  const [why, setWhy] = useState("");
  const box = useRef<HTMLDivElement>(null);
  const bottom = useRef(true);
  const round = generation.value;
  const busy = step.state === "busy";
  useEffect(() => {
    if (!step.output) return;
    let gone = false;
    let timer = 0;
    const read = async () => {
      try {
        const next = await call<{ output: string; cut?: number }>("task.step", { run, index: step.index });
        if (gone) return;
        setGot(next);
        setWhy("");
      } catch (err) {
        if (!gone) setWhy(reason(err));
      }
      if (!gone && busy) timer = window.setTimeout(() => void read(), 1500);
    };
    void read();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [run, step.index, step.output, busy, round]);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && bottom.current) el.scrollTop = el.scrollHeight;
  }, [got]);
  if (!step.output) return <Center bad={step.state === "fail"}>{step.text || step.label}</Center>;
  if (!got) return <Center bad={!!why}>{why || t("正在读取…")}</Center>;
  const output = (got.output ?? "").replace(/\n+$/, "");
  const tail = step.end && !output.endsWith(step.end) ? step.end : "";
  return (
    <div class="tkr-view">
      <div class="termwrap">
        <div
          class="term tkr-out"
          ref={box}
          tabIndex={0}
          onScroll={(event) => {
            const el = event.currentTarget;
            bottom.current = el.scrollTop + el.clientHeight >= el.scrollHeight - 4;
          }}
        >
          {!!got.cut && <p class="tk-mute">{tf("输出过长，前 {size} 未保存", { size: human_size(got.cut) })}</p>}
          {step.code && !got.cut && <p class="tk-mute">{`$ ${step.name}`}</p>}
          <pre>{output}</pre>
          {tail && <p class="tk-bad">{tail}</p>}
        </div>
      </div>
    </div>
  );
}

/** 运行内容：开着的是它的终端（或接着聊的对话），结束了的是存下的画面，还没轮到、没开起来的写一句。 */
function Main(props: { task: TaskView; run: RunView; chat: string | null; live: boolean; found?: Found; onFound: () => void }) {
  const { task, run, chat, live } = props;
  const frame = (body: ComponentChildren) => <div class="tkr-view">{body}</div>;
  const term = (id: string, talk?: boolean) => (
    <TermView key={id} id={id} watch asleep={!!sessionInfo(id)?.slept} head={() => null}>
      {talk != null && <SleptTalk id={id} chat={talk} found={props.found} onFound={props.onFound} />}
    </TermView>
  );
  // 不能开成对话的、休眠了的、对话页里点了「切换到终端」的：看它的终端
  const raw = !!chat && rawPicked(chat);
  if (chat && (run.chat_term || raw)) return frame(term(chat, !raw));
  if (chat) {
    return (
      <ChatPane
        key={chat}
        source={{ kind: "live", id: chat, cwd: sessionInfo(chat)?.cwd ?? "", root: core()?.session_root(chat), inside: run.runner?.name }}
      />
    );
  }
  if (run.term) {
    if (!live || run.state === "unknown") {
      return <Center icon="cloudOff">{tf("{host} 未连接，终端状态未知。", { host: hostName() })}</Center>;
    }
    return frame(term(run.term));
  }
  // 命令的没有可继续的，只在工作树留着时有横幅
  const banner = run.ended && (run.ai || run.kept_tree) && <EndedBanner task={task} run={run} />;
  if (run.screen || run.answer) {
    return frame(
      <>
        {banner}
        <RunScreen key={run.id} run={run} found={props.found} onFound={props.onFound} />
      </>,
    );
  }
  const mine = run.steps.find((one) => one.part === "run");
  return frame(
    <>
      {banner}
      <Center bad={mine?.state === "fail"}>
        {mine?.state === "wait" ? t("运行前的步骤完成后开始。") : mine?.text || (run.ended ? t("未保存画面。") : mine?.label || run.label)}
      </Center>
    </>,
  );
}

/** 结束了的运行上面的横幅（同电脑版 `render_ended_banner`）：为什么结束、导出对话、打开工作树、继续对话。 */
function EndedBanner(props: { task: TaskView; run: RunView }) {
  const { task, run } = props;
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
      {(run.answer || run.talk_saved) && (
        <button class="btn bgh bsm" onClick={() => exportChat(picks(run).id, task.name)}>
          {t("导出…")}
        </button>
      )}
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

/** 结束了的运行存下的画面（同电脑版 `render_screen`）：在读、读不到、主机没连着时写一句。全屏的程序只存得下
 *  最后一屏，盖上它自己存的对话；别的选了看对话才盖（同归档的）。 */
function RunScreen(props: { run: RunView; found?: Found; onFound: () => void }) {
  const { run } = props;
  const { id } = picks(run);
  const agent = core()?.transcript_agent(id, showsTalk(picks(run)));
  const [root, cwd] = core()?.run_dirs(run.id) ?? [];
  // 读到了才有东西，盖住底下的
  const talk = agent && (
    <div class="tcover">
      <ChatPane source={{ kind: "transcript", id, agent, cwd: cwd ?? "", root }} found={props.found} onFound={props.onFound} />
    </div>
  );
  const [bytes, setBytes] = useState<Uint8Array | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const round = generation.value;
  const conn = connection();
  useEffect(() => {
    if (!run.screen) return;
    let gone = false;
    setWhy(null);
    void conn?.fetch("task.screen", { run: run.id }).then(
      ({ payload }) => !gone && setBytes(payload),
      (err) => !gone && setWhy(reason(err)),
    );
    return () => {
      gone = true;
    };
  }, [round]);
  const [cols, rows] = Array.from(core()?.run_size(run.id) ?? [120, 36]);
  if (!conn && !bytes) return <Center icon="cloudOff">{tf("{host} 未连接。", { host: hostName() })}</Center>;
  if (!run.screen || why) {
    return (
      <div class="termwrap still">
        <Center bad={!!why}>{why ?? t("未保存画面。")}</Center>
        {talk}
      </div>
    );
  }
  if (!bytes) return <Center>{t("正在读取…")}</Center>;
  return (
    <StillTerm bytes={bytes} cols={cols} rows={rows}>
      {talk}
    </StillTerm>
  );
}
