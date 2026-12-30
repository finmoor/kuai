// 找回提交（同电脑版 fr-git/src/repo/recover.rs）：按时间列出 HEAD 和各本地分支动过的每一步，和网页里删掉的分支；
// 不在任何分支上的标出来。选中一条，详情最上面说清它是怎么来的，「从这里新建分支…」把它留住（不动当前分支），接着是
// 那个提交的详情和改动。零散的提交点了才找。
import { Fragment } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { BareDetail, CommitDetail } from "./CommitDetail";
import { CommitPane } from "./CommitPane";
import { newBranch } from "./gitActions";
import { objectMenu } from "./GitLog";
import { head, refs, reloads, type Node } from "./gitState";
import { findLoose, loadSteps, type Step } from "./gitRecover";
import { bothStamp, when } from "./gitTime";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FilterField, Note } from "./lay";
import { LogPage, useLogLayout } from "./LogLayout";
import { narrow } from "./state";
import { menu, menuAt, reason } from "./ui";

/** 内容一栏：\u0001 处换成加粗的分支名。 */
function Rich(props: { text: string; bold?: string }) {
  const parts = props.text.split("\u0001");
  return (
    <>
      {parts.map((part, index) => (
        <span key={index}>
          {index > 0 && <b>{props.bold}</b>}
          {part}
        </span>
      ))}
    </>
  );
}

/** 分支名没被占用就用它，占用了在后面加 -2、-3…… */
function freeName(base: string): string {
  const taken = new Set<string>();
  const walk = (nodes: Node[]) =>
    nodes.forEach((node) => {
      if (node.branch) taken.add(node.branch.name);
      walk(node.children ?? []);
    });
  walk(refs.value?.branches ?? []);
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) if (!taken.has(`${base}-${n}`)) return `${base}-${n}`;
}

export function RecoverPane(props: { repo: string }) {
  const { repo } = props;
  const [steps, setSteps] = useState<Step[] | null>(null);
  const [error, setError] = useState("");
  const [loose, setLoose] = useState<{ state: "idle" | "loading" | "ready" | "failed"; items?: unknown[]; error?: string }>({ state: "idle" });
  const [onlyOff, setOnlyOff] = useState(false);
  const [needle, setNeedle] = useState("");
  const [picked, setPicked] = useState<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const at = useLogLayout();
  const now = head.value;
  // 分支、HEAD 动了（提交、重置、在终端里做了什么）就重读
  const moved = now?.ready ? `${now.history}|${now.head ?? ""}` : null;
  const load = (items = loose.items) => {
    loadSteps(repo, items).then(
      (got) => {
        setSteps(got);
        setError("");
      },
      (err) => setError(reason(err)),
    );
  };
  useEffect(() => {
    if (moved === null) return;
    // 还没有提交的仓库：没有记录
    if (now && !now.head) return setSteps([]);
    load();
  }, [moved, repo, reloads.value]);
  const find = () => {
    setLoose({ state: "loading" });
    findLoose(repo).then(
      (items) => {
        setLoose({ state: "ready", items });
        load(items);
      },
      (err) => setLoose({ state: "failed", error: reason(err) }),
    );
  };
  const typed = needle.trim().toLowerCase();
  const shown = useMemo(
    () => (steps ?? []).filter((step) => (!onlyOff || (step.off && !step.gone)) && (!typed || step.id.startsWith(typed) || step.find.includes(typed))),
    [steps, onlyOff, typed],
  );
  const offCount = (steps ?? []).filter((step) => step.off && !step.gone).length;
  const firstLoose = shown.findIndex((step) => step.loose);
  // 选中的那条还在就留着，不在了选第一条（手机宽不自动选）
  const step = shown.find((one) => one.key === picked) ?? (narrow.value ? undefined : shown[0]);
  const recover = (one: Step) => void newBranch(one.target, one.target_subject, { name: freeName(one.default_name), checkout: false });
  const pick = (one: Step) => setPicked(one.key);
  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape" && narrow.value && step) {
      event.preventDefault();
      return setPicked(null);
    }
    const at = step ? shown.indexOf(step) : -1;
    const index =
      event.key === "ArrowDown" ? at + 1 : event.key === "ArrowUp" ? at - 1 : event.key === "Home" ? 0 : event.key === "End" ? shown.length - 1 : null;
    if (index === null) return;
    event.preventDefault();
    const next = shown[Math.max(0, Math.min(shown.length - 1, index))];
    if (!next) return;
    pick(next);
    queueMicrotask(reveal);
  };
  const reveal = () => list.current?.querySelector(".ly-line.on")?.scrollIntoView({ block: "nearest" });
  const said: [string, boolean] | null =
    loose.state === "loading"
      ? [t("正在查找零散的提交…"), false]
      : loose.state === "ready" && loose.items?.length === 0
        ? [t("没有零散的提交"), false]
        : loose.state === "failed"
          ? [loose.error ?? "", true]
          : null;
  const bar = (
    <div class="lg-bar rc-bar">
      <div class="seg">
        <button class={onlyOff ? "" : "on"} aria-pressed={!onlyOff} onClick={() => setOnlyOff(false)}>
          {t("全部")}
        </button>
        <button class={onlyOff ? "on" : ""} aria-pressed={onlyOff} onClick={() => setOnlyOff(true)}>
          {tf("不在分支上的 {n}", { n: offCount })}
        </button>
      </div>
      {said && (
        <span class={`rc-said ${said[1] ? "bad" : ""}`} title={said[0]}>
          {said[0]}
        </span>
      )}
      {(loose.state === "idle" || loose.state === "failed") &&
        (at.main < 700 ? (
          <button class="ib" title={t("查找零散的提交")} onClick={find}>
            <Icon name="fileSearch" />
          </button>
        ) : (
          <button class="btn sm ghost" title={t("查找无引用的提交，大型仓库耗时较长")} onClick={find}>
            {t("查找零散的提交")}
          </button>
        ))}
      <span class="sp" />
      <FilterField class="lg-find" search value={needle} placeholder={t("搜索说明、哈希、分支…")} onInput={setNeedle} />
    </div>
  );
  const rows = (
    <div class="lg-rows" tabIndex={0} onKeyDown={keys} ref={list}>
      {error ? (
        <Note text={error} bad />
      ) : steps === null ? (
        <Note text={t("正在读取记录…")} />
      ) : shown.length === 0 ? (
        <Note text={!typed && !onlyOff ? t("暂无记录") : t("没有匹配的记录")} />
      ) : (
        shown.map((one, index) => (
          <Fragment key={one.key}>
            {index === firstLoose && (
              <div class="rc-loose">
                {t("零散的提交")}
                <span>{t("无引用，Git 约两周后将清理")}</span>
              </div>
            )}
            <div
              class={`ly-line rc-row ${one === step ? "on" : ""}`}
              onClick={() => pick(one)}
              onContextMenu={(event) => {
                if (!narrow.value) pick(one);
                if (one.gone) return;
                event.preventDefault();
                menuAt(event.clientX, event.clientY, objectMenu(one.target, one.target_subject));
              }}
            >
              <span class="tm" title={bothStamp(one.at)}>
                {when(one.at)}
              </span>
              <span class="op">{one.op_label}</span>
              <span class="tx">
                <Rich text={one.text} bold={one.bold} />
              </span>
              {(one.gone || one.off) && <span class="st">{one.gone ? t("已被清理") : t("不在任何分支上")}</span>}
              {!narrow.value && at.main >= 700 && (
                <>
                  <span class="from">{one.from === "kuai" ? "Kuai" : one.from === "terminal" ? t("终端") : ""}</span>
                  <span class="id">{one.id.slice(0, 8)}</span>
                </>
              )}
            </div>
          </Fragment>
        ))
      )}
    </div>
  );
  const lead = step && (
    <div class="rc-lead">
      {narrow.value && (
        <button class="btn sm ghost rc-back" onClick={() => setPicked(null)}>
          <Icon name="arrowL" />
          {t("返回")}
        </button>
      )}
      <p>{step.explain.replace("\u0002", when(step.at))}</p>
      {!step.gone && (
        <div class="cp-acts">
          <button class={`btn sm ${step.off ? "pri" : ""}`} onClick={() => recover(step)}>
            {step.action}
          </button>
          <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, objectMenu(step.target, step.target_subject), { end: true })}>
            <Icon name="more" />
          </button>
        </div>
      )}
    </div>
  );
  const row = step && !step.gone ? { id: step.target, parents: [], author: "", time: step.at, subject: step.target_subject } : undefined;
  const pane = narrow.value ? (
    row ? (
      <CommitPane path={repo} compact={window.innerHeight < 620} lead={lead} row={row} />
    ) : (
      <section class="ly-sheet">{lead}</section>
    )
  ) : row ? (
    <CommitDetail path={repo} lead={lead} row={row} />
  ) : (
    <BareDetail lead={lead} />
  );
  const near = (by: -1 | 1) => {
    const next = shown[(step ? shown.indexOf(step) : -1) + by] as Step | undefined;
    return next ? () => pick(next) : null;
  };
  return (
    <LogPage
      at={at}
      bar={bar}
      list={rows}
      pane={pane}
      picked={!!step}
      lead={lead}
      brief={{ repo, row, text: step ? step.text.replace("\u0001", step.bold ?? "") : "" }}
      step={near}
      keys={keys}
      reveal={reveal}
    />
  );
}
