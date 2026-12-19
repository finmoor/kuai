// 找回提交（同电脑版 fr-git/src/repo/recover.rs）：按时间列出 HEAD 和各本地分支动过的每一步，和网页里删掉的分支；
// 不在任何分支上的标出来。选中一条，横幅说清它是怎么来的，「从这里新建分支…」把它留住（不动当前分支），下面是
// 那个提交的详情和改动。零散的提交点了才找。
import { Fragment } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { checkoutCommit, currentName, newBranch, newTag, reset } from "./gitActions";
import { compareEnds } from "./GitCompare";
import { head, refs, reloads, type Node } from "./gitState";
import { Detail, useDetailHeight, type DetailRow } from "./GitLog";
import { findLoose, loadSteps, type Step } from "./gitRecover";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, narrow } from "./state";
import { menuAt, reason, Sash, type MenuEntry } from "./ui";
import { repoPath } from "./gitState";

/** 时间一栏：今天、昨天写几点，今年写月日，更早的写年月日。 */
function stepTime(secs: number): string {
  const at = new Date(secs * 1000);
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  const hm = `${two(at.getHours())}:${two(at.getMinutes())}`;
  const day = (date: Date) => Math.floor((date.getTime() - date.getTimezoneOffset() * 60000) / 86400000);
  const days = day(now) - day(at);
  if (days === 0) return tf("今天 {hm}", { hm });
  if (days === 1) return tf("昨天 {hm}", { hm });
  const date = `${two(at.getMonth() + 1)}-${two(at.getDate())}`;
  return at.getFullYear() === now.getFullYear() ? `${date} ${hm}` : `${at.getFullYear()}-${date}`;
}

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
  const [open, setOpen] = useState(localStorage.getItem("kuai.git.detail") !== "0");
  const [detail, setDetail] = useState<DetailRow | null>(null);
  const list = useRef<HTMLDivElement>(null);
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
  // 选中的那条还在就留着，不在了选第一条（窄屏不自动选）
  const step = shown.find((one) => one.key === picked) ?? (narrow.value ? undefined : shown[0]);
  const target = step && !step.gone ? step.target : null;
  useEffect(() => {
    if (!target) return setDetail(null);
    const live = connection();
    if (!live) return;
    let gone = false;
    live.call<{ items: { id: string; parents: string[]; author: string; author_time: number; message: string }[] }>("repo.commit.get", { repo, ids: [target] }).then(
      (got) => {
        const commit = got.items[0];
        if (gone || !commit) return;
        setDetail({
          id: commit.id,
          short: commit.id.slice(0, 7),
          parents: commit.parents,
          author: commit.author,
          time: commit.author_time,
          subject: commit.message.split("\n")[0],
        });
      },
      () => !gone && setDetail(null),
    );
    return () => {
      gone = true;
    };
  }, [target, repo]);
  const recover = (one: Step) => void newBranch(one.target, one.target_subject, { name: freeName(one.default_name), checkout: false });
  const [detailShown, detailMax, setDetailH, resetDetailH] = useDetailHeight();
  const pick = (one: Step) => setPicked(one.key);
  const keys = (event: KeyboardEvent) => {
    const at = step ? shown.indexOf(step) : -1;
    const index =
      event.key === "ArrowDown" ? at + 1 : event.key === "ArrowUp" ? at - 1 : event.key === "Home" ? 0 : event.key === "End" ? shown.length - 1 : null;
    if (index === null) return;
    event.preventDefault();
    const next = shown[Math.max(0, Math.min(shown.length - 1, index))];
    if (!next) return;
    pick(next);
    queueMicrotask(() => list.current?.querySelector(".rc-row.on")?.scrollIntoView({ block: "nearest" }));
  };
  const from = (one: Step) => (one.from === "kuai" ? "Kuai" : one.from === "terminal" ? t("终端") : "");
  return (
    <div class={`rcpane ${step && narrow.value ? "has-step" : ""}`}>
      <div class="rc-bar">
        <b>{t("找回提交")}</b>
        <span class="rc-intro">{t("HEAD 和分支的变动记录（reflog），含终端操作")}</span>
        <span class="sp" />
        <div class="seg">
          <button class={onlyOff ? "" : "on"} onClick={() => setOnlyOff(false)}>
            {t("全部")}
          </button>
          <button class={onlyOff ? "on" : ""} onClick={() => setOnlyOff(true)}>
            {tf("不在分支上的 {n}", { n: offCount })}
          </button>
        </div>
        <label class="gfilter rc-find">
          <Icon name="search" />
          <input type="text" placeholder={t("搜索说明、哈希、分支…")} value={needle} spellcheck={false} onInput={(event) => setNeedle(event.currentTarget.value)} />
        </label>
      </div>
      <div class="rc-head">
        <span class="rc-tm">{t("时间")}</span>
        <span class="rc-op">{t("操作")}</span>
        <span class="rc-tx">{t("内容")}</span>
        <span class="rc-from">{t("来自")}</span>
        <span class="rc-id">{t("提交")}</span>
      </div>
      <div class="rc-list" tabIndex={0} onKeyDown={keys} ref={list}>
        {error ? (
          <div class="gnone bad">{error}</div>
        ) : steps === null ? (
          <div class="gnone">{t("正在读取记录…")}</div>
        ) : shown.length === 0 ? (
          <div class="gnone">{!typed && !onlyOff ? t("暂无记录") : t("没有匹配的记录")}</div>
        ) : (
          shown.map((one, index) => (
            <Fragment key={one.key}>
              {index === firstLoose && (
                <div class="rc-group" key="loose">
                  <b>{t("零散的提交")}</b>
                  <span>{t("无引用，Git 约两周后将清理")}</span>
                </div>
              )}
              <div
                class={`rc-row ${one === step ? "on" : ""}`}
                onClick={() => pick(one)}
                onContextMenu={(event) => {
                  pick(one);
                  if (one.gone) return;
                  event.preventDefault();
                  menuAt(event.clientX, event.clientY, objectMenu(one.target, one.target_subject));
                }}
              >
                <span class="rc-tm">{stepTime(one.at)}</span>
                <span class={`rc-op ${one.tone}`}>{one.op_label}</span>
                <span class="rc-tx">
                  <span class="tx">
                    <Rich text={one.text} bold={one.bold} />
                  </span>
                  {one.off && !one.gone && <span class="rc-tag warn">{t("不在任何分支上")}</span>}
                  {one.gone && <span class="rc-tag">{t("已被清理")}</span>}
                </span>
                <span class="rc-from">{from(one)}</span>
                <span class="rc-id">{one.target.slice(0, 7)}</span>
              </div>
            </Fragment>
          ))
        )}
      </div>
      {step && (
        <div class={`rc-banner ${step.off ? "off" : ""}`}>
          {narrow.value && (
            <button class="ib" title={t("返回")} onClick={() => setPicked("")}>
              <Icon name="left" />
            </button>
          )}
          <Icon name={step.off ? "warn" : "info"} class="rc-bi" />
          <span class="rc-explain">{step.explain.replace("\u0002", stepTime(step.at))}</span>
          {!step.gone && (
            <>
              <button class={`btn ${step.off ? "pri" : ""}`} onClick={() => recover(step)}>
                <Icon name="branchPlus" />
                {step.action}
              </button>
              <button
                class="ib"
                title={t("更多")}
                onClick={(event) => {
                  const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
                  menuAt(box.left, box.bottom + 4, objectMenu(step.target, step.target_subject));
                }}
              >
                <Icon name="more" />
              </button>
            </>
          )}
        </div>
      )}
      <div class="hfoot">
        {steps && <span>{tf("{n} 条记录 · {off} 条不在分支上", { n: steps.length, off: offCount })}</span>}
        <span class="sp" />
        {loose.state === "loading" && <span>{t("正在查找零散的提交…")}</span>}
        {loose.state === "ready" && (loose.items?.length ?? 0) === 0 && <span>{t("没有零散的提交")}</span>}
        {loose.state === "failed" && <span class="bad">{loose.error}</span>}
        {(loose.state === "idle" || loose.state === "failed") && (
          <button class="o" title={t("查找无引用的提交，大型仓库耗时较长")} onClick={find}>
            <Icon name="search" />
            {t("查找零散的提交")}
          </button>
        )}
        {!narrow.value && (
          <button
            class="o"
            onClick={() => {
              localStorage.setItem("kuai.git.detail", open ? "0" : "1");
              setOpen(!open);
            }}
          >
            <Icon name={open ? "down" : "up"} />
            {open ? t("收起详情") : t("展开详情")}
          </button>
        )}
      </div>
      {/* 下面是提交历史的详情（同电脑版 render_history），分隔条和提交历史共用一个高度 */}
      {detail && (open || narrow.value) && (
        <>
          {!narrow.value && <Sash axis="y" invert value={detailShown} min={100} max={detailMax} onChange={setDetailH} onReset={resetDetailH} />}
          <div class="hdetw" style={narrow.value ? undefined : { flex: `0 0 ${detailShown}px` }}>
            <Detail key={detail.id} path={repo} row={detail} />
          </div>
        </>
      )}
    </div>
  );
}


/** 找回的对象的菜单（同电脑版 menus.rs 的 object_menu）：不看详情读没读到，比较、检出、打标签、重置、复制。 */
function objectMenu(id: string, subject: string): MenuEntry[] {
  const repo = repoPath.value;
  const cur = currentName();
  return [
    { text: t("与 HEAD 比较"), run: () => compareEnds(repo, { rev: id, kind: "commit" }, { rev: "HEAD", kind: "head" }) },
    { text: t("与本地修改比较"), run: () => compareEnds(repo, { rev: id, kind: "commit" }, { worktree: true }) },
    { sep: true },
    { text: t("检出此提交（分离 HEAD）"), run: () => void checkoutCommit(id) },
    { text: t("在此新建标签…"), run: () => void newTag(id, subject) },
    {
      text: tf("将 {cur} 重置到此提交", { cur }),
      children: [
        { text: t("保留改动并暂存（soft）…"), run: () => void reset(id, "soft") },
        { text: t("保留改动，不暂存（mixed）…"), run: () => void reset(id, "mixed") },
        { sep: true },
        { text: t("丢弃所有改动（hard）…"), run: () => void reset(id, "hard") },
      ],
    },
    { sep: true },
    { text: t("复制哈希"), run: () => void navigator.clipboard?.writeText(id) },
    { text: t("复制说明"), run: () => void navigator.clipboard?.writeText(subject) },
  ];
}
