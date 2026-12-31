// 左栏底部的额度（同电脑版 term_overview/quota.rs）：双圈是正在用的那个订阅，外圈不到一天的一档，内圈本周；点开
// 是它的明细，再点「全部账号」列出全部订阅。
import { signal } from "@preact/signals";
import { Fragment } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { PresetIcon, type IconView } from "./ManagePresets";
import { inner, Rings, tint, usedTone } from "./marks";
import { call, can, core, generation, go, groups, link, quotaOff, route, tick } from "./state";
import { confirm, fail, Popup } from "./ui";
import { wallAt, wallNow } from "./zone";

interface QuotaRow {
  program: string;
  name: string;
  icon: IconView;
  plan: string;
  also: string[];
  short: number | null;
  long: number | null;
  week: number;
  /** `head`：前面的小标题（只算哪组模型的）；`ring`：是外圈（`short`）还是内圈（`long`），都不是的是空的 */
  windows: { head: string; label: string; used: number; resets: number | null; minutes: number; ring: "" | "short" | "long" }[];
  /** 「额外用量」一行写什么 */
  extra: string | null;
  /** 有几张重置卡、最早的那张什么时候到期、要在会话里用的怎么用 */
  resets_left: number | null;
  resets_until: number | null;
  resets_hint: string | null;
  /** 重置卡在这里能用：确认时写的话、`quota.reset` 的参数 */
  reset: { ask: string; params: object } | null;
  /** 收到时已经是多少秒以前读的 */
  age: number;
  error: string;
}

interface QuotaPending {
  program: string;
  name: string;
  icon: IconView;
  /** 没读到的原因 */
  error: string;
}

/** 正在用的那一个：第几行，或者看着的会话用的、没读到的那个 */
type QuotaLine = { row: number } | { missed: QuotaPending };

/** 列出来的一个订阅：没读到数的只有名字 */
interface Look {
  row: QuotaRow | QuotaPending;
  full: QuotaRow | null;
  failed: string;
}

/** 多久问一次额度（主机那边也存 5 分钟）；没读到的 1 分钟后再问 */
const POLL = 5 * 60 * 1000;
const RETRY = 60 * 1000;

/** 读到的：哪一台（重连的还是那台就不变）、哪一次连上时问的、问到的行、收到的时刻、最近一次没读到的原因、正在问。 */
interface QuotaBook {
  host: ReturnType<typeof core>;
  round: number;
  rows: QuotaRow[] | null;
  /** 问到的原样（算正在用的是哪一行） */
  got?: string;
  at: number;
  failed: string;
  asking: boolean;
}

const EMPTY: QuotaBook = { host: null, round: -1, rows: null, at: 0, failed: "", asking: false };
const book = signal<QuotaBook>(EMPTY);

/** 预设（按名字）的订阅本周已用多少（同电脑版 `weekly_used`）；没问到是 null。 */
export function weeklyUsed(preset: string): number | null {
  const row = book.value.rows?.find((one) => one.name === preset || one.also.includes(preset));
  return row?.long ?? null;
}

/** 各预设本周已用多少，交给核心的 `*_seats`（悬停写的）。 */
export function weekUsed(): string {
  const used: Record<string, number> = {};
  for (const row of book.value.rows ?? []) if (row.long !== null) for (const name of [row.name, ...row.also]) used[name] = Math.round(row.long);
  return JSON.stringify(used);
}

/** 正在问。上一次连接上问的不算：重新连接时旧连接可能很久才关上，算上它就一直不问了。 */
function asking(): boolean {
  return book.value.asking && book.value.round === generation.value;
}

function load(refresh: boolean): void {
  const host = core();
  const ask = host?.quota_ask(refresh);
  const round = generation.value;
  if (!host || !ask || quotaOff.value || asking()) return;
  book.value = { ...(book.value.host === host ? book.value : EMPTY), host, round, asking: true };
  call("quota.get", JSON.parse(ask) as object).then(
    (got) => {
      if (generation.value !== round) return;
      const text = JSON.stringify(got);
      const rows = JSON.parse(host.quota_rows(text)) as QuotaRow[];
      book.value = { host, round, rows, got: text, at: Date.now(), failed: "", asking: false };
    },
    (err: unknown) => {
      if (generation.value !== round) return;
      book.value = { ...book.value, failed: err instanceof Error ? err.message : String(err), asking: false };
    },
  );
}

/** 什么时候重置（同电脑版 `reset_label`）：今天的写钟点，别的天写几月几日。 */
export function resetLabel(at: number): string {
  const when = wallAt(at * 1000);
  const time = when.hm;
  if (when.days === wallNow().days) return tf("{time} 重置", { time });
  return tf("{month} 月 {day} 日 {time} 重置", { month: when.month, day: when.day, time });
}

/** 有几张重置卡，最早的那张哪天到期（同电脑版 `cards_label`）。 */
function cardsLabel(n: number, until: number | null): string {
  if (n === 0 || until === null) return tf("{n} 张", { n });
  const when = wallAt(until * 1000);
  return tf("{n} 张 · {month} 月 {day} 日到期", { n, month: when.month, day: when.day });
}

/** 正在用哪个预设的重置卡 */
const resetting = signal("");

/** 点了「使用」：确认后用掉一张重置卡，再读一次额度。 */
async function useReset(name: string, row: { ask: string; params: object }): Promise<void> {
  if (!(await confirm({ title: t("使用重置卡"), body: row.ask, action: t("使用") }))) return;
  resetting.value = name;
  try {
    const got = (await call("quota.reset", row.params)) as { done: boolean; note?: string };
    if (!got.done) fail(got.note ?? "");
  } catch (err) {
    fail(err instanceof Error ? err.message : String(err));
  }
  resetting.value = "";
  // 主机用完已经重新读过
  load(false);
}

/** 「刚刚」「3 分钟前」（同 `task_text::ago`）。 */
function agoText(seconds: number): string {
  if (seconds < 60) return t("刚刚");
  if (seconds < 3600) return tf("{n} 分钟前", { n: Math.floor(seconds / 60) });
  if (seconds < 86400) return tf("{n} 小时前", { n: Math.floor(seconds / 3600) });
  return tf("{n} 天前", { n: Math.floor(seconds / 86400) });
}

/** 一个订阅的双圈，中间是它的图标；还没读到的两圈都空着。 */
function Ring(props: { look: Look }) {
  const { full, row } = props.look;
  const one = (used: number | null, color: string): [number, string] | null => (used === null ? null : [used, color]);
  const color = tint(row.icon.color);
  return (
    <Rings arcs={full ? [one(full.short, color), one(full.long, inner(color))] : [[0, ""], [0, ""]]}>
      <PresetIcon icon={row.icon} />
    </Rings>
  );
}

/** 一句话：名字、各档用了多少、没读到的原因。 */
function said(look: Look): string {
  const used = (look.full?.windows ?? []).map((one) => `${one.label} ${one.used}%`);
  const line = [look.row.name, ...used].join("　");
  return look.failed ? `${line}\n${tf("更新失败：{reason}", { reason: look.failed })}` : line;
}

/** 这台主机上能查额度的订阅，正在用的在最前。没有能查额度的程序、没登录的是空的。 */
function useLooks(): Look[] {
  const now = book.value;
  const round = generation.value;
  const using = useRef<string | null>(null);
  void tick.value;
  // 会话认出用的哪个登录、换了程序：列表推来新的
  void groups.value;
  const host = core();
  const ask = host?.quota_ask(false);
  const [, redraw] = useState(0);
  // 该问了就去问：还没问过、换了主机、上次问过 5 分钟（没读到的 1 分钟）了；「多久以前」每 30 秒重画
  useEffect(() => {
    const poll = () => {
      const last = book.value;
      const wait = last.failed || !last.rows ? RETRY : POLL;
      if (last.round !== generation.value || Date.now() - last.at >= wait) load(false);
      redraw((n) => n + 1);
    };
    const early = window.setTimeout(poll, 1500);
    const timer = window.setInterval(poll, 30_000);
    return () => {
      window.clearTimeout(early);
      window.clearInterval(timer);
    };
  }, [round, !!ask, quotaOff.value]);
  if (!host || !ask || quotaOff.value || link.value.phase !== "live") return [];
  // 重连的还是那台：读到新的以前写着上次的
  const fresh = now.host === host;
  const rows = fresh ? now.rows : null;
  if (rows && rows.length === 0) return [];
  const failed = fresh ? now.failed : "";
  const at = route.value;
  // 看着的会话没有额度时留着上一个
  using.current = (at.page === "session" ? host.quota_using(at.id) : undefined) ?? using.current;
  const looks: Look[] = rows
    ? rows.map((row) => ({ row, full: row, failed: row.error || failed }))
    : (JSON.parse(host.quota_pending()) as QuotaPending[]).map((row) => ({ row, full: null, failed: asking() ? "" : failed }));
  const line = JSON.parse(host.quota_current(rows ? now.got : undefined, using.current ?? undefined)) as QuotaLine;
  if ("missed" in line) return [{ row: line.missed, full: null, failed: line.missed.error }, ...looks];
  return [...looks.slice(line.row, line.row + 1), ...looks.slice(0, line.row), ...looks.slice(line.row + 1)];
}

/** 左栏底部的双圈。 */
export function Quota() {
  const looks = useLooks();
  if (looks.length === 0) return null;
  const first = looks[0];
  const text = said(first);
  return (
    <Popup
      align="left"
      up
      class="p-quota"
      button={(open, toggle) => (
        <button class={`ringb ${open ? "on" : ""}`} aria-label={`${t("额度")}　${text}`} title={open ? undefined : text} onClick={toggle}>
          <Ring look={first} />
          {first.failed && (
            <span class="bdg">
              <Icon name="triangleAlert" />
            </span>
          )}
        </button>
      )}
    >
      {(close) => <QuotaList looks={looks} onClose={close} />}
    </Popup>
  );
}

/** 点开：正在用的那个订阅，点了「全部账号」是全部的；最下面是什么时候更新的和刷新。 */
function QuotaList(props: { looks: Look[]; onClose: () => void }) {
  const [all, setAll] = useState(false);
  const count = props.looks.length;
  const shown = all ? props.looks : props.looks.slice(0, 1);
  const passed = Math.max(0, Math.floor((Date.now() - book.value.at) / 1000));
  const ages = shown.flatMap((look) => (look.full ? [look.full.age + passed] : []));
  const busy = asking();
  return (
    <>
      {shown.map((look) => (
        <Account key={`${look.row.program}:${look.row.name}`} look={look} onUse={props.onClose} />
      ))}
      <p class="upd">
        {count > 1 && (
          <button class="lk" onClick={() => setAll(!all)}>
            {all ? t("收起") : tf("全部账号（{n}）", { n: count })}
          </button>
        )}
        <span>{busy ? t("正在更新…") : ages.length > 0 ? tf("{when}更新", { when: agoText(Math.min(...ages)) }) : ""}</span>
        <button class="ib" title={t("刷新")} disabled={busy} onClick={() => load(true)}>
          <Icon name="rotate" />
        </button>
        {can("quota_set") && (
          <button
            class="ib"
            title={t("额度设置")}
            onClick={() => {
              props.onClose();
              go("/manage/programs");
            }}
          >
            <Icon name="settings" />
          </button>
        )}
      </p>
    </>
  );
}

function Account(props: { look: Look; onUse: () => void }) {
  const { look } = props;
  const { full } = look;
  const now = Date.now() / 1000;
  const note = (label: string, value = "") => (
    <div class="ql">
      <i class="no" />
      <span>{label}</span>
      {value && <b>{value}</b>}
    </div>
  );
  return (
    <section style={{ "--ring": tint(look.row.icon.color) }}>
      <Ring look={look} />
      <div>
        <h4>
          <span title={look.row.name}>{look.row.name}</span>
          {full?.plan && <small>{full.plan}</small>}
        </h4>
        {full?.windows.map((one, index) => {
          const total = one.minutes * 60;
          const part = one.resets && total > 0 ? 1 - Math.min(Math.max(one.resets - now, 0), total) / total : null;
          return (
            <Fragment key={index}>
              {one.head && <h5>{one.head}</h5>}
              <div class={`ql ${one.ring === "long" ? "in" : ""}`} title={part === null ? undefined : tf("本周期已过 {n}%", { n: Math.round(part * 100) })}>
                <i class={one.ring ? "" : "no"} />
                <span>{one.label}</span>
                <em class={usedTone(one.used)}>{one.used}%</em>
                <small>{one.resets ? resetLabel(one.resets) : ""}</small>
              </div>
            </Fragment>
          );
        })}
        {full && full.also.length > 0 && note(tf("与 {names} 是同一订阅", { names: full.also.join("、") }))}
        {full && full.extra !== null && note(t("额外用量"), full.extra)}
        {full && full.resets_left !== null && (
          <div class="ql">
            <i class="no" />
            <span>{t("重置卡")}</span>
            <b>{cardsLabel(full.resets_left, full.resets_until)}</b>
            {full.reset && (
              <button
                class="lk"
                disabled={resetting.value !== ""}
                onClick={() => {
                  props.onUse();
                  if (full.reset) void useReset(full.name, full.reset);
                }}
              >
                {resetting.value === full.name ? t("正在使用…") : t("使用")}
              </button>
            )}
          </div>
        )}
        {full && full.resets_hint !== null && note(full.resets_hint)}
        {look.failed && (
          <p class="qbad">
            <Icon name="triangleAlert" />
            <span>{tf("更新失败：{reason}", { reason: look.failed })}</span>
          </p>
        )}
      </div>
    </section>
  );
}
