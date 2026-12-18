// 上次获取、自动获取（同电脑版 fetch_state.rs、auto_fetch.rs；判断在核心 fr_core::fetch_state）。
//
// 「获取」按钮上：获取过不久没点；超过一小时（或三个自动获取间隔）没获取、从没获取过是黄点；上次
// 获取失败了是红点，悬停写原因。自动获取只对正在看的仓库做、页面在前台、没有别的操作时才做；
// kuaid 后台做（要密码时这次算失败，别的写来了它让路），结果记在活动里，不弹通知。

import { signal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { FetchClock, auto_fetch_default, op_end } from "./core/fr_web";
import { t } from "./i18n";
import { track } from "./gitActivity";
import { afterWrite, banner, busy, current, head, repoPath, writeCall, type Operation } from "./gitState";
import { connection, route } from "./state";

interface Clock {
  clock: FetchClock;
  /** 上次联网（手动的获取、拉取、推送，或者自动获取）：自动获取从这时算起 */
  last: number;
  /** 正在自动获取 */
  running: boolean;
}

const clocks = new Map<string, Clock>();
/** 获取状态变了就加一（按钮跟着重画） */
export const fetchTick = signal(0);

function clockOf(repo: string): Clock {
  let one = clocks.get(repo);
  if (!one) {
    one = { clock: new FetchClock(), last: Date.now(), running: false };
    clocks.set(repo, one);
  }
  return one;
}

function hasRemotes(): boolean {
  const repo = current();
  if (!repo) return false;
  return (JSON.parse(repo.refs("")) as { remotes: unknown[] }).remotes.length > 0;
}

// ---------- 自动获取的间隔（这个浏览器记着，同电脑版设置「自动获取」） ----------

const KEY = "kuai.git.autoFetch";

function savedMinutes(): number | null {
  const saved = localStorage.getItem(KEY);
  return saved !== null && Number.isFinite(Number(saved)) ? Number(saved) : null;
}

/** 设过的间隔（分钟）；没设过是空的，用默认的（核心这时可能还没装好，用到时再问） */
const autoFetchSaved = signal(savedMinutes());

/** 自动获取的间隔（分钟），0 是不自动获取。 */
export function autoFetchMinutes(): number {
  return autoFetchSaved.value ?? auto_fetch_default();
}

export function setAutoFetch(minutes: number): void {
  localStorage.setItem(KEY, String(minutes));
  autoFetchSaved.value = minutes;
  fetchTick.value += 1;
}

// ---------- 记下获取的结果 ----------

/** 订阅推来的上次获取（`FETCH_HEAD` 改的时间）：第一次知道时自动获取从那时算起。 */
function sawHead(): void {
  const repo = repoPath.value;
  const now = head.value;
  if (!repo || !now || !hasRemotes()) return;
  const one = clockOf(repo);
  const back = one.clock.saw(now.fetched, Date.now());
  if (back > 0) one.last = Math.min(one.last, Date.now() - back);
  fetchTick.value += 1;
}

/** 写做完了：联过网的，自动获取重新计时；获取那一步的成败记下来（取消的不算）。 */
afterWrite.push((op: Operation) => {
  const now = Date.now();
  for (const item of op.items) {
    if (!item.target) continue;
    const one = clockOf(item.target);
    for (const step of item.steps ?? []) {
      if (!step.done || !step.net) continue;
      if (step.code === 0) one.last = now;
      if (!step.command.startsWith("git fetch") || step.code === undefined || step.code === null) continue;
      if (step.code === 0) one.clock.succeeded(now);
      else one.clock.failed(now, `${step.stderr ?? ""}\n${step.stdout ?? ""}`, false);
    }
  }
  fetchTick.value += 1;
});

// ---------- 按钮上的提示 ----------

/** 悬停提示里的时刻：今天的只写时分，今年的写月日，再早的写年。 */
function moment(ms: number): string {
  const at = new Date(ms);
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  if (at.toDateString() === now.toDateString()) return time;
  const date = `${two(at.getMonth() + 1)}-${two(at.getDate())} ${time}`;
  return at.getFullYear() === now.getFullYear() ? date : `${at.getFullYear()}-${date}`;
}

export interface FetchBrief {
  level: "fresh" | "stale" | "failed";
  title: string;
  body: string;
}

/** 「获取」按钮的提示和点；没有远程、还没读到上次获取时没有。 */
export function fetchBrief(repo: string): FetchBrief | null {
  void fetchTick.value;
  void head.value;
  const one = clocks.get(repo);
  if (!one || !hasRemotes()) return null;
  const failed = one.clock.failed_at();
  const text = one.clock.brief(Date.now(), autoFetchMinutes(), failed === undefined ? "" : moment(failed));
  return text ? (JSON.parse(text) as FetchBrief) : null;
}

/** 正在自动获取（「获取」按钮转圈）。 */
export function autoFetching(repo: string): boolean {
  void fetchTick.value;
  return clocks.get(repo)?.running ?? false;
}

// ---------- 自动获取 ----------

/** 隔多久看一次到没到时间 */
const TICK = 15_000;

async function autoFetch(repo: string): Promise<void> {
  const live = connection();
  const what = writeCall("repo.remote.fetch", { background: true });
  if (!live || !what) return;
  const one = clockOf(repo);
  one.running = true;
  one.last = Date.now();
  fetchTick.value += 1;
  const label = t("自动获取");
  let last: Operation | null = null;
  try {
    const stream = live.stream(what.method, what.params, (got) => {
      last = got.result as Operation;
      track(label, last);
    });
    const { head: done } = await stream.done;
    last = done.result as Operation;
    track(label, last);
  } catch {
    // 断开了、主机拒了：不算获取失败（下次再来）
  } finally {
    one.running = false;
  }
  if (last) {
    const end = JSON.parse(op_end(label, JSON.stringify(last), false)) as { ok: boolean; cancelled: boolean; detail?: string; hint?: string };
    // 仓库正忙、给别的写让了路：不算失败
    if (end.ok) one.clock.succeeded(Date.now());
    else if (!end.cancelled) one.clock.failed(Date.now(), end.detail || end.hint || "", true);
  }
  fetchTick.value += 1;
}

function autoFetchTick(): void {
  const minutes = autoFetchMinutes();
  const repo = repoPath.value;
  if (minutes === 0 || !repo || document.visibilityState !== "visible" || route.value.page !== "git") return;
  if (busy.value || banner.value || !hasRemotes()) return;
  const one = clockOf(repo);
  if (one.running || Date.now() - one.last < minutes * 60_000) return;
  void autoFetch(repo);
}

/** Git 页开着时：跟着订阅记上次获取，按设置的间隔自动获取。 */
export function useFetchClock(): void {
  const now = head.value;
  const repo = repoPath.value;
  // 订阅推来了第一份（ready）、远程有了，才算知道上次获取
  const remotes = now?.ready ? hasRemotes() : false;
  useEffect(sawHead, [repo, now?.ready, now?.fetched, remotes]);
  useEffect(() => {
    const timer = window.setInterval(autoFetchTick, TICK);
    // 提示里的「几分钟前」跟着走
    const redraw = window.setInterval(() => (fetchTick.value += 1), 60_000);
    return () => {
      window.clearInterval(timer);
      window.clearInterval(redraw);
    };
  }, []);
}
