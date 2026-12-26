// 已归档（同电脑版 term_overview/archive.rs）：按仓库分组的列表，可搜索、折叠、方向键选；够宽时左边列表、右边是
// 选着的那条，窄了先列表、点开整页看。看的是存下的对话或终端画面，能继续的在原目录接着开。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { ChatPane, type Found } from "./Chat";
import { programName } from "./handoff";
import { Back, groupName } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { pluginDialog } from "./PluginDialogs";
import { introUrl } from "./PluginStore";
import { RunnerTag, useLack } from "./Runner";
import { exportChat } from "./sessionExport";
import { ProgramIcon } from "./Shell";
import {
  archiveOf,
  archives,
  call,
  connection,
  core,
  generation,
  go,
  listed,
  listedKeys,
  narrow,
  open,
  see,
  termSize,
  type ArchiveGroup,
  type ArchivedRow,
  type Call,
} from "./state";
import { StillTerm } from "./Term";
import { showsTalk, toggleTalk } from "./termPrefs";
import { autofocus, confirm, fail, menu, reason, useWide } from "./ui";
import "./archive.css";

/** 右边至少这么宽，归档页才分两栏 */
const WIDE_MIN = 740;

// 归档页的浏览状态：看完一条回来还是原样（同电脑版 `Browse`）
const query = signal("");
const shut = signal<ReadonlySet<string>>(new Set());
const cursor = signal<string | null>(null);
let scrolled = 0;

const groupKey = (group: Pick<ArchiveGroup, "kind" | "key">) => `${group.kind}:${group.key}`;

const pad = (n: number) => String(n).padStart(2, "0");

/** 哪一天：不是今年的带上年。 */
function dayOf(at: Date): string {
  const day = `${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
  return at.getFullYear() === new Date().getFullYear() ? day : `${at.getFullYear()}-${day}`;
}

/** 一个时刻：今天的写时分，昨天的写「昨天 时分」，别的写日期（同电脑版 `short_when`）。 */
export function shortWhen(secs: number): string {
  const at = new Date(secs * 1000);
  const time = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(new Date()) - day(at)) / 86_400_000);
  if (days === 0) return time;
  if (days === 1) return tf("昨天 {time}", { time });
  return dayOf(at);
}

export function fullWhen(secs: number): string {
  const at = new Date(secs * 1000);
  return `${dayOf(at)} ${pad(at.getHours())}:${pad(at.getMinutes())}`;
}

/** 搜索：按空白分词，每个词都要在某一段里出现（不分大小写）。 */
function matches(words: string, texts: string[]): boolean {
  const lower = texts.map((text) => text.toLowerCase());
  return words
    .split(/\s+/)
    .filter(Boolean)
    .every((word) => lower.some((text) => text.includes(word.toLowerCase())));
}

const resume = (row: ArchivedRow) => resumeBy((keys, cols, rows) => core()!.continue_archive(row.id, keys, cols, rows));

/** 正在开会话接着一份对话：按钮转圈，不能再点 */
export const resuming = signal(false);

/** 「继续对话」：开一个会话接着原来的，过去看它。`make` 由核心拼出怎么开（`keys` 是已有会话的名字）。 */
export async function resumeBy(make: (keys: string, cols: number, rows: number) => string): Promise<void> {
  if (!core() || resuming.value) return;
  resuming.value = true;
  const from = location.pathname;
  try {
    const { cols, rows } = termSize();
    const what = JSON.parse(make(await listedKeys(), cols, rows)) as Call;
    const id = await open(what);
    await listed(id);
    // 等的时候去了别的页：不拉过来，会话在左栏里
    if (location.pathname !== from) return;
    see(id);
    go(`/s/${encodeURIComponent(id)}`);
  } catch (err) {
    fail(tf("无法继续：{err}", { err: reason(err) }));
  } finally {
    resuming.value = false;
  }
}

/** 删除一条归档（先问一句）；`next`：正看着它时，删了去哪。 */
async function remove(row: ArchivedRow, next?: string): Promise<void> {
  const ok = await confirm({
    title: tf("删除归档「{name}」？", { name: row.title }),
    body: t("删除后无法恢复。"),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return;
  if (next) go(next, true);
  try {
    await call("archive.delete", { id: row.id });
  } catch (err) {
    fail(tf("无法删除归档：{err}", { err: reason(err) }));
  }
}

/** 对话读得出（能切换着看，或者全屏的只显示对话）的能导出。 */
const exports = (row: ArchivedRow) => row.talk_saved || row.transcript;

const exportArchive = (row: ArchivedRow) => exportChat(`archive:${row.id}`, row.title);

const archiveUrl = (id: string) => `/archive/${encodeURIComponent(id)}`;

/** `found`：从「搜索对话」来的，在这条归档的对话里接着搜什么。 */
export function ArchivePage(props: { id?: string; found?: Found }) {
  const wide = useWide(WIDE_MIN);
  const list = useRef<HTMLDivElement>(null);
  const words = query.value.trim();
  const searching = words !== "";
  const all = archives.value;
  const total = all.reduce((sum, group) => sum + group.rows.length, 0);
  const groups = all
    .map((group) => ({ ...group, rows: group.rows.filter((row) => matches(words, [row.title, row.last, groupName(group)])) }))
    .filter((group) => group.rows.length > 0);
  // 能用方向键选的：收起的组里的不算，搜索时都展开
  const picks = groups.flatMap((group) => (searching || !shut.value.has(groupKey(group)) ? group.rows : []));
  // 分两栏时右边不空着：没选的显示选到过的那条，不然是第一条
  const id = props.id ?? (wide ? (picks.find((row) => row.id === cursor.value) ?? picks[0])?.id : undefined);
  const row = id ? archiveOf(id) : undefined;
  // 删了、超出条数被删了：回到列表（同电脑版 `sync_archive`）。列表还没推来时先等着
  const gone = !!props.id && !row && !!connection() && total > 0;
  useEffect(() => {
    if (gone) go("/archive", true);
  }, [gone]);
  useEffect(() => {
    if (props.id) cursor.value = props.id;
  }, [props.id]);
  const whole = !!props.id && !wide;
  useEffect(() => {
    const el = list.current;
    if (el) el.scrollTop = scrolled;
    return () => {
      scrolled = el?.scrollTop ?? 0;
    };
  }, [whole]);
  // 选着的那条滚进视野
  useEffect(() => {
    if (cursor.value) list.current?.querySelector(`[data-arc="${CSS.escape(cursor.value)}"]`)?.scrollIntoView({ block: "nearest" });
  }, [cursor.value]);
  // 分两栏时换一条不算翻页
  const openRow = (row: ArchivedRow) => go(archiveUrl(row.id), wide);
  const step = (down: boolean) => {
    const at = picks.findIndex((one) => one.id === (wide ? id : cursor.value));
    const next = picks[at < 0 ? 0 : down ? Math.min(at + 1, picks.length - 1) : Math.max(at - 1, 0)];
    cursor.value = next?.id ?? null;
    if (wide && next) openRow(next);
  };
  const key = (event: KeyboardEvent) => {
    if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") step(event.key === "ArrowDown");
    else if (event.key === "Enter") {
      const row = picks.find((one) => one.id === cursor.value) ?? picks[0];
      if (row) openRow(row);
    } else if (event.key === "Escape") {
      if (query.value) query.value = "";
      else go("/");
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };
  const toggle = (group: ArchiveGroup) => {
    const next = new Set(shut.value);
    if (!next.delete(groupKey(group))) next.add(groupKey(group));
    shut.value = next;
    cursor.value = null;
  };
  /** 删了正看着的那条去哪：分两栏时是它下面的（没有就上面的），整页看时回到列表 */
  const after = (row: ArchivedRow) => {
    if (row.id !== id) return undefined;
    const at = picks.findIndex((one) => one.id === row.id);
    const next = wide ? (picks[at + 1] ?? picks[at - 1]) : undefined;
    return next ? archiveUrl(next.id) : "/archive";
  };
  const actions = (row: ArchivedRow) => [
    ...(row.resume ? [{ text: t("继续对话"), run: () => void resume(row) }] : []),
    ...(exports(row) ? [{ text: t("导出对话…"), run: () => exportArchive(row) }] : []),
    { text: t("删除"), run: () => void remove(row, after(row)) },
  ];
  const detail = row && <Detail key={row.id} row={row} whole={whole} found={props.found} onRemove={() => void remove(row, after(row))} />;
  if (whole) {
    return <div class="arcp">{detail}</div>;
  }
  return (
    <div class={`arcp ${wide ? "wide" : ""}`}>
      <div class="hd phd" onKeyDown={key}>
        <Back to="/" />
        <div class="htx">
          <span class="tt">{t("已归档")}</span>
          <span class="hsub one">{tf("{n} 个会话", { n: total })}</span>
        </div>
        <label class="st-search">
          <Icon name="search" />
          <input
            ref={wide || !narrow.value ? autofocus : undefined}
            value={query.value}
            placeholder={t("搜索归档")}
            spellcheck={false}
            onInput={(event) => {
              query.value = event.currentTarget.value;
              cursor.value = null;
            }}
          />
          {query.value && (
            <button class="sclr" title={t("清除")} onClick={() => (query.value = "")}>
              <Icon name="x" />
            </button>
          )}
        </label>
      </div>
      <div class="arcp-body">
        <div class="arcp-list" ref={list} tabIndex={-1} onKeyDown={key}>
          {groups.map((group) => {
            const shown = searching || !shut.value.has(groupKey(group));
            return (
              <div key={groupKey(group)} class="arc-g">
                <button class="arc-gh" title={group.kind === "scratch" ? undefined : group.key} aria-expanded={shown} onClick={() => toggle(group)}>
                  <span>{groupName(group)}</span>
                  <i>{group.rows.length}</i>
                  {!shown && <Icon name="right" />}
                </button>
                {shown &&
                  group.rows.map((row) => (
                    <div
                      key={row.id}
                      data-arc={row.id}
                      class={`arc-row ${row.id === (wide ? id : cursor.value) ? "on" : ""}`}
                      onClick={() => openRow(row)}
                      onContextMenu={(event) => menu(event, actions(row))}
                    >
                      <ProgramIcon icon={row.icon} color={row.icon_color} />
                      <span class="arc-name" title={row.title}>
                        {row.title}
                      </span>
                      <span class="arc-when" title={tf("{when} 结束", { when: fullWhen(row.ended) })}>
                        {shortWhen(row.ended)}
                      </span>
                    </div>
                  ))}
              </div>
            );
          })}
          {groups.length === 0 && <div class="arc-none">{total === 0 ? t("暂无归档") : t("没有匹配的归档")}</div>}
        </div>
        {detail}
      </div>
    </div>
  );
}

/** 读一个终端流里的全部输出（归档存下的画面）。 */
function useScreen(method: string, params: object, deps: unknown[]): { bytes: Uint8Array | null; why: string | null } {
  const [bytes, setBytes] = useState<Uint8Array | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const round = generation.value;
  useEffect(() => {
    const conn = connection();
    if (!conn) return;
    setBytes(null);
    setWhy(null);
    const parts: Uint8Array[] = [];
    const join = () => {
      const whole = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
      let at = 0;
      for (const part of parts) {
        whole.set(part, at);
        at += part.length;
      }
      return whole;
    };
    const stream = conn.stream(method, params, (_head, payload) => {
      if (payload.length > 0) parts.push(payload);
    });
    stream.done.then(
      ({ payload }) => {
        if (payload.length > 0) parts.push(payload);
        setBytes(join());
      },
      (err) => setWhy(reason(err)),
    );
    return () => stream.cancel();
  }, [...deps, round]);
  return { bytes, why };
}

/** 选着的那条归档：名称（`whole` 整页看时在顶栏里，前面能返回），哪个程序、哪个仓库、为什么归档，几个操作，下面是
 *  存下的画面或对话。 */
function Detail(props: { row: ArchivedRow; whole: boolean; found?: Found; onRemove: () => void }) {
  const { row } = props;
  const lack = useLack("runner", row.runner);
  const group = archives.value.find((one) => one.rows.some((item) => item.id === row.id));
  const text = [
    row.tool.kind === "program" ? programName(row.tool.id) : "",
    group ? groupName(group) : "",
    row.reason,
    tf("{when} 结束", { when: fullWhen(row.ended) }),
  ]
    .filter(Boolean)
    .join(" · ");
  const name = row.runner?.plugin ?? "";
  const chat = showsTalk(picks(row));
  return (
    <div class="arcd">
      <div class={props.whole ? "hd phd" : "arcd-hd"}>
        {props.whole && <Back to="/archive" always />}
        <span class="tt" title={row.title}>
          {row.title}
        </span>
        {row.runner && <RunnerTag runner={row.runner} />}
      </div>
      <div class="arcd-info">
        <div class="arcd-tx" title={text}>
          {text}
        </div>
        {lack && row.resume && (
          // 开着它的插件不在了：继续不了，写明
          <div class="arcd-lack">
            <Icon name="alert" />
            <span title={lack.text}>{lack.text}</span>
          </div>
        )}
        <div class="arcd-acts">
          {row.resume && (
            <button
              class="btn pri"
              disabled={Boolean(lack) || resuming.value}
              title={lack?.text || (row.runner ? tf("在「{place}」中新建会话并继续对话", { place: row.runner.tip }) : t("在原目录新建会话并继续对话"))}
              onClick={() => void resume(row)}
            >
              {resuming.value && <i class="spin sm" />}
              {t("继续对话")}
            </button>
          )}
          {row.resume && lack?.action && (
            <button class="btn" onClick={() => (lack.action === "install" ? go(introUrl("store", name)) : pluginDialog("enable", name))}>
              {lack.button}
            </button>
          )}
          {row.talk_saved && (
            <button class="btn" onClick={() => toggleTalk(picks(row))}>
              {chat ? t("切换到终端") : t("切换到对话")}
            </button>
          )}
          {exports(row) && (
            <button class="btn" onClick={() => exportArchive(row)}>
              {t("导出…")}
            </button>
          )}
          <button class="btn dg" onClick={props.onRemove}>
            {t("删除…")}
          </button>
        </div>
      </div>
      <ArchiveScreen row={row} root={group?.kind === "repo" ? group.key : row.cwd} found={props.found} />
    </div>
  );
}

/** 一条归档选的展示记在哪（`archive:` 同 ARCHIVE_TERM）：和会话的记在一起，没切过的照它是不是从「新建对话」开的。 */
function picks(row: ArchivedRow): { id: string; chat_first: boolean } {
  return { id: `archive:${row.id}`, chat_first: row.chat_first };
}

function ArchiveScreen(props: { row: ArchivedRow; root: string; found?: Found }) {
  const { row } = props;
  const { bytes, why } = useScreen("archive.view", { id: row.id }, [row.id]);
  const [cols, rows] = Array.from(core()?.archive_size(row.id) ?? [120, 36]);
  // 归档不改变展示：选的是看对话就盖上程序自己存的对话；全屏的 AI 程序只剩最后一屏，也盖
  const term = picks(row).id;
  const agent = core()?.transcript_agent(term, showsTalk(picks(row)));
  if (why) return <div class="empty">{why}</div>;
  return (
    <StillTerm bytes={bytes} cols={cols} rows={rows}>
      {agent && bytes && (
        <div class="tcover">
          <ChatPane
            source={{ kind: "transcript", id: term, agent, cwd: row.cwd, root: props.root }}
            found={props.found}
            onFound={() => go(archiveUrl(row.id), true)}
          />
        </div>
      )}
    </StillTerm>
  );
}
