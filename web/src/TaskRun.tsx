// 一次运行（同电脑版 fr-tasks 的 page.rs）：左边是各步的结果，右边是点着的那一步：运行内容是它的终端、接着聊的
// 对话、结束后存下的画面，别的步骤是输出。没设步骤的没有左边一栏。
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ComponentChildren } from "preact";
import { ChatPane, SleptTalk, ToTerminal, type Found } from "./Chat";
import { human_size } from "./core/fr_web";
import { gitUrl } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { RunnerTag } from "./Runner";
import { exportChat } from "./sessionExport";
import { askEnd, rename } from "./sessionMenu";
import { MoreButton, Strip } from "./lay";
import { StateMark } from "./Tasks";
import { call, connection, core, generation, go, hostName, narrow, sessionInfo, tick, type AnswerView, type RunStep, type RunView, type TaskView } from "./state";
import { StillTerm, TermView } from "./Term";
import { useRaising } from "./raise";
import { showsTalk, showTalk, showTerminal, toggleTalk, useShown } from "./termPrefs";
import { attempt, confirm, fail, Popup, reason, useWidth } from "./ui";

/** 窄于这么多，左边一栏改成顶上一行 */
const RAIL = 820;

/** 等人回答的是琥珀的点，正在做的是筷子，别的是图标。 */
const SIGNS: Partial<Record<RunStep["state"], string>> = { ok: "check", fail: "x", skip: "minus", wait: "circle" };

const web = (url: string) => void window.open(url, "_blank", "noopener");

/** 结束了、接着聊的对话还在的，是那个对话。 */
const chatOf = (run: RunView): string | null => (run.ended ? run.chat : null);

/** 这次运行看终端（画面）还是对话，记在哪：`run:` 同 RUN_TERM，同归档的；开着时切过的，结束了照旧。接着聊的是
 *  另一个会话，先看对话。 */
const picks = (run: RunView) => {
  const chat = chatOf(run);
  return { id: chat ?? `run:${run.id}`, chat_first: chat != null };
};

/** 停下运行前后的步骤、等着的重试。 */
export const redoRun = (run: RunView) => void attempt(() => call("task.redo", { run: run.id }));
export const stopRun = (run: RunView) => void attempt(() => call("task.cancel", { run: run.id }));

/** `found`：从「搜索对话」来的，看它的对话、接着找；`onFound`：查找栏关了。 */
export function RunPage(props: { task: TaskView; run: RunView; back: string; found?: Found; onFound: () => void }) {
  const { task, run, back } = props;
  void tick.value;
  const live = connection() != null;
  // 结束了、接着聊的对话还在：和开着的终端一样，下面是它，顶上有转为普通会话、结束
  const chat = chatOf(run);
  const open = chat != null || run.term != null;
  // 对话和终端（画面）两样都有的能切换
  const switches = open ? run.live_talk || run.live_saved : run.talk_saved;
  const repo = task.in_task_dir ? "" : task.short_place;
  // 没什么可看的回到记录（同电脑版）
  const seen = open || run.screen || run.answer;
  const nothing = !seen && run.steps.length === 0;
  useEffect(() => {
    if (nothing) go(back, true);
  }, [nothing]);
  // 从「搜索对话」来的：接着聊的对话切成过终端也换回来
  const finding = !!props.found;
  useEffect(() => {
    if (finding && chat) showTalk(chat);
  }, [finding, chat]);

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

  // 什么时候的、用了多久、为什么结束（闲置、超时）、为什么不能接着聊
  const meta = [run.at, run.at_host, run.elapsed, run.ended ? run.ended_note.replace(/^· /, "") : ""].filter(Boolean).join(" · ");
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
        {narrow.value && (
          <button class="ib" title={t("回到任务")} onClick={() => go(back)}>
            <Icon name="left" />
          </button>
        )}
        <div class="ly-pht">
          <button class="tk-rback" title={t("回到任务")} onClick={() => go(back)}>
            {task.name}
          </button>
          <small>{meta}</small>
        </div>
        <StateMark run={run} />
        {run.runner && <RunnerTag runner={run.runner} />}
        {run.answers.length > 0 && <Answers list={run.answers} />}
        {!side && switches && (
          <button class="ib" title={showsTalk(picks(run)) ? t("切换到终端") : t("切换到对话")} onClick={() => toggleTalk(picks(run))}>
            <Icon name={showsTalk(picks(run)) ? "term" : "chat"} />
          </button>
        )}
        {run.can_detach && (
          <button class="btn h24" disabled={!live} title={moves} onClick={() => void detach()}>
            <Icon name="ext" />
            {t("转为普通会话")}
          </button>
        )}
        {(run.cancel === "run" || run.cancel === "after") && (
          <button class="btn h24" disabled={!live} onClick={() => stopRun(run)}>
            <Icon name="x" />
            {run.cancel === "run" ? t("取消运行") : t("停止步骤")}
          </button>
        )}
        {run.redo && (
          <button class="btn h24" disabled={!live} onClick={() => redoRun(run)}>
            <Icon name="refresh" />
            {t("重试步骤")}
          </button>
        )}
        {open && (
          <button class="btn h24" disabled={!live} onClick={() => void end()}>
            <Icon name="stop" />
            {t("结束")}
          </button>
        )}
        {run.ended && !open && <Over task={task} run={run} />}
      </div>
      {run.notice && (
        <div class="tk-rnote">
          <Strip icon="hourglass" tone="warn">
            <span>{run.notice}</span>
            {run.cancel === "retry" && (
              <button class="lnk" disabled={!live} onClick={() => stopRun(run)}>
                {t("取消重试")}
              </button>
            )}
          </Strip>
        </div>
      )}
      <div class={`tk-rbody ${run.steps.length > 0 ? "tkr-body" : ""} ${slim ? "slim" : ""}`}>
        {run.steps.length > 0 && <Steps run={run} seen={seen} look={look} slim={slim} pick={pick} />}
        {side ? <Output key={side.index} run={run.id} step={side} /> : <Main run={run} chat={chat} live={live} found={props.found} onFound={props.onFound} />}
      </div>
    </div>
  );
}

function Sign(props: { step: RunStep }) {
  const { step } = props;
  const icon = SIGNS[step.state];
  return (
    <span class={`tkr-sign ${step.state}`} title={step.label}>
      {icon ? <Icon name={icon} /> : step.state === "busy" ? <i class="spin sm" /> : <i class="dot w" />}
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
            <button class="btn h24 tkr-link" title={link(one)} onClick={() => web(one.url)}>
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
        <button class="lnk tkr-said" aria-expanded={open} onClick={toggle}>
          {tf("自动回答 {n} 次", { n: props.list.length })}
        </button>
      )}
    >
      {() =>
        props.list.map((one) => (
          <div class="tkr-a" title={one.rules}>
            <span title={one.at_host || undefined}>{one.at}</span>
            <span>{one.on}</span>
            <code title={one.asked}>{one.asked}</code>
            <b class={one.denied ? "bad" : ""} title={one.said}>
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
    <div class="tkr-view tkr-text">
      <div
        class="tkr-out"
        ref={box}
        tabIndex={0}
        onScroll={(event) => {
          const el = event.currentTarget;
          bottom.current = el.scrollTop + el.clientHeight >= el.scrollHeight - 4;
        }}
      >
        {!!got.cut && <p>{tf("输出过长，前 {size} 未保存", { size: human_size(got.cut) })}</p>}
        {step.code && !got.cut && <p>{`$ ${step.name}`}</p>}
        <pre>{output}</pre>
        {tail && <p class="bad">{tail}</p>}
      </div>
    </div>
  );
}

/** 运行内容：开着的是它的终端（或接着聊的对话），结束了的是存下的画面，还没轮到、没开起来的写一句。 */
function Main(props: { run: RunView; chat: string | null; live: boolean; found?: Found; onFound: () => void }) {
  const { run, chat, live } = props;
  const id = chat ?? run.term;
  if (id) return <Live key={id} run={run} id={id} lost={!chat && (!live || run.state === "unknown")} found={props.found} onFound={props.onFound} />;
  if (run.screen || run.answer) {
    return (
      <div class="tkr-view">
        <RunScreen key={run.id} run={run} found={props.found} onFound={props.onFound} />
      </div>
    );
  }
  const mine = run.steps.find((one) => one.part === "run");
  return (
    <Center bad={mine?.state === "fail"}>
      {mine?.state === "wait" ? t("运行前的步骤完成后开始。") : mine?.text || (run.ended ? t("未保存画面。") : mine?.label || run.label)}
    </Center>
  );
}

/** 还开着的会话 `id`：接着聊的对话，或者这次运行自己的终端。连着对话的照选的看对话、看终端（同会话页的
 *  `SessionPane`），别的是终端。`lost`：主机没连着，不知道终端怎么样了。 */
function Live(props: { run: RunView; id: string; lost: boolean; found?: Found; onFound: () => void }) {
  const { run, id, found, onFound } = props;
  const info = sessionInfo(id);
  const asleep = !!info?.slept;
  const raising = useRaising(id, info && asleep);
  const pick = picks(run);
  const chat = (run.live_talk || raising) && showsTalk(pick);
  useShown(pick.id, chat, asleep);
  if (chat) {
    return (
      <ToTerminal.Provider value={() => showTerminal(pick.id)}>
        <div class="chatcol">
          <ChatPane
            source={{ kind: "live", id, cwd: info?.cwd ?? "", root: core()?.session_root(id), inside: run.runner?.name }}
            raising={!run.live_talk}
            found={found}
            onFound={onFound}
          />
        </div>
      </ToTerminal.Provider>
    );
  }
  if (props.lost) return <Center icon="unplug">{tf("{host} 未连接，终端状态未知。", { host: hostName() })}</Center>;
  return (
    <div class="tkr-view">
      <TermView id={id} watch asleep={asleep} head={() => null}>
        <SleptTalk id={id} chat={showsTalk(pick)} found={found} onFound={onFound} />
      </TermView>
    </div>
  );
}

/** 结束了的页头右边：继续对话（接着聊的已经转成了普通会话的到会话页打开它），「⋯」里打开工作树、导出。 */
function Over(props: { task: TaskView; run: RunView }) {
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
  const talk = run.answer || run.talk_saved;
  return (
    <>
      {run.moved_chat ? (
        <button class="btn pri h24" onClick={() => go(`/s/${encodeURIComponent(run.moved_chat!)}`)}>
          {t("打开对话")}
        </button>
      ) : (
        run.can_continue && (
          <button class="btn pri h24" title={t("在此接续本次运行的对话")} disabled={busy} onClick={() => void resume()}>
            {busy && <i class="spin sm" />}
            {t("继续对话")}
          </button>
        )
      )}
      {(run.kept_tree || talk) && (
        <MoreButton
          items={() => [
            ...(run.kept_tree ? [{ text: t("打开工作树"), run: () => go(gitUrl(run.kept_tree!)) }] : []),
            ...(talk ? [{ text: t("导出…"), run: () => exportChat(picks(run).id, task.name) }] : []),
          ]}
        />
      )}
    </>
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
  if (!conn && !bytes) return <Center icon="unplug">{tf("{host} 未连接。", { host: hostName() })}</Center>;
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
