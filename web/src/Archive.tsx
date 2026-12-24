// 已归档（同电脑版 term_overview/archive.rs）：按仓库分组的卡片，可搜索、折叠、方向键选；点开看存下的
// 对话或终端画面，能继续的在原目录接着开。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { ChatPane, type Found } from "./Chat";
import { repo_chip } from "./core/fr_web";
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
  open,
  see,
  termSize,
  type ArchiveGroup,
  type ArchivedRow,
  type Call,
} from "./state";
import { StillTerm } from "./Term";
import { showsTalk, toggleTalk } from "./termPrefs";
import { autofocus, confirm, fail, menu, reason } from "./ui";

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

/** 删除一条归档（先问一句）；`shown` 是正看着它：确定了就回到归档页。 */
async function remove(row: ArchivedRow, shown: boolean): Promise<void> {
  const ok = await confirm({
    title: tf("删除归档「{name}」？", { name: row.title }),
    body: t("删除后无法恢复。"),
    action: t("删除"),
    danger: true,
  });
  if (!ok) return;
  if (shown) go("/archive", true);
  try {
    await call("archive.delete", { id: row.id });
  } catch (err) {
    fail(tf("无法删除归档：{err}", { err: reason(err) }));
  }
}

/** 对话读得出（能切换着看，或者全屏的只显示对话）的能导出。 */
const exports = (row: ArchivedRow) => row.talk_saved || row.transcript;

const exportArchive = (row: ArchivedRow) => exportChat(`archive:${row.id}`, row.title);

/** `found`：从「搜索对话」来的，在这条归档的对话里接着搜什么。 */
export function ArchivePage(props: { id?: string; found?: Found }) {
  if (props.id) return <ArchiveView id={props.id} found={props.found} />;
  return <ArchiveList />;
}

/** 仓库的色块（同电脑版 `repo_chip`）；临时会话是虚线框。 */
export function Chip(props: { group: Pick<ArchiveGroup, "kind" | "name"> }) {
  if (props.group.kind === "scratch") return <span class="arc-tchip" />;
  const chip = JSON.parse(repo_chip(groupName(props.group))) as { initials: string; color: number };
  return <span class={`rc rc${chip.color}`}>{chip.initials}</span>;
}

function ArchiveList() {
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
  useEffect(() => {
    const el = list.current;
    if (el) el.scrollTop = scrolled;
    return () => {
      scrolled = el?.scrollTop ?? 0;
    };
  }, []);
  // 选着的那条滚进视野
  useEffect(() => {
    if (cursor.value) list.current?.querySelector(`[data-arc="${CSS.escape(cursor.value)}"]`)?.scrollIntoView({ block: "nearest" });
  }, [cursor.value]);
  const openRow = (row: ArchivedRow) => go(`/archive/${encodeURIComponent(row.id)}`);
  const step = (down: boolean) => {
    const at = picks.findIndex((row) => row.id === cursor.value);
    const next = at < 0 ? 0 : down ? Math.min(at + 1, picks.length - 1) : Math.max(at - 1, 0);
    cursor.value = picks[next]?.id ?? null;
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
  const actions = (row: ArchivedRow) => [
    ...(row.resume ? [{ text: t("继续对话"), run: () => void resume(row) }] : []),
    ...(exports(row) ? [{ text: t("导出对话…"), run: () => exportArchive(row) }] : []),
    { text: t("删除"), run: () => void remove(row, false) },
  ];
  return (
    <div class="arcp" onKeyDown={key}>
      <div class="arcp-head">
        <Back to="/" />
        <div class="arcp-tt">
          <b>{t("已归档")}</b>
          <span>{tf("{n} 个会话", { n: total })}</span>
        </div>
        <label class="arcp-srch">
          <Icon name="search" />
          <input
            ref={autofocus}
            value={query.value}
            placeholder={t("搜索归档")}
            spellcheck={false}
            onInput={(event) => {
              query.value = event.currentTarget.value;
              cursor.value = null;
            }}
          />
          {query.value && (
            <button class="arcp-clr" title={t("清除")} onClick={() => (query.value = "")}>
              <Icon name="x" />
            </button>
          )}
        </label>
      </div>
      <div class="arcp-list" ref={list}>
        {groups.map((group) => {
          const shown = searching || !shut.value.has(groupKey(group));
          return (
            <div key={groupKey(group)} class="arc-card">
              <div class={`arc-gh ${shown ? "" : "shut"}`} onClick={() => toggle(group)}>
                <Chip group={group} />
                <span class="arc-gn" title={group.kind === "scratch" ? groupName(group) : group.key}>
                  {groupName(group)}
                </span>
                <span class="arc-gc">{group.rows.length}</span>
                <Icon name={shown ? "down" : "right"} />
              </div>
              {shown &&
                group.rows.map((row) => (
                  <div
                    key={row.id}
                    data-arc={row.id}
                    class={`arc-row ${cursor.value === row.id ? "on" : ""}`}
                    onClick={() => openRow(row)}
                    onContextMenu={(event) => menu(event, actions(row))}
                  >
                    <span class="arc-ic">
                      <ProgramIcon icon={row.icon} color={row.icon_color} />
                    </span>
                    <span class="arc-mid">
                      <span class="arc-name" title={row.title}>
                        {row.title}
                      </span>
                      <span class="arc-last" title={row.last}>
                        {row.last}
                      </span>
                    </span>
                    <span class="arc-tail">
                      <span class="arc-why" title={row.reason}>
                        {row.reason}
                      </span>
                      <span class="arc-when" title={tf("{when} 结束", { when: fullWhen(row.ended) })}>
                        {shortWhen(row.ended)}
                      </span>
                    </span>
                    <span class="arc-acts">
                      {row.resume && (
                        <button
                          class="btn bsm pri"
                          disabled={resuming.value}
                          onClick={(event) => {
                            event.stopPropagation();
                            void resume(row);
                          }}
                        >
                          {t("继续对话")}
                        </button>
                      )}
                      <button
                        class="btn bsm"
                        onClick={(event) => {
                          event.stopPropagation();
                          void remove(row, false);
                        }}
                      >
                        {t("删除")}
                      </button>
                    </span>
                  </div>
                ))}
            </div>
          );
        })}
        {groups.length === 0 && <div class="arcp-none">{total === 0 ? t("暂无归档") : t("没有匹配的归档")}</div>}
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

/** 一条归档：顶栏「已归档 / 仓库 / 名字」，下面一条横幅（什么时候、为什么归档，「删除」「继续对话」）。 */
function ArchiveView(props: { id: string; found?: Found }) {
  const row = archiveOf(props.id);
  // 删了、超出条数被删了：回到归档页（同电脑版 `sync_archive`）。列表还没推来时先等着
  const gone = !row && !!connection() && archives.value.length > 0;
  useEffect(() => {
    if (gone) go("/archive", true);
  }, [gone]);
  if (!row) return <div class="empty" />;
  const group = archives.value.find((one) => one.rows.some((item) => item.id === row.id));
  const place = group ? groupName(group) : "";
  const root = group?.kind === "repo" ? group.key : row.cwd;
  return (
    <>
      <div class="hd arcv-hd">
        <Back to="/archive" />
        <button class="arcv-back" onClick={() => go("/archive")}>
          {t("已归档")}
        </button>
        <span class="arcv-sl">/</span>
        {group && <Chip group={group} />}
        <span class="arcv-place" title={group?.kind === "scratch" ? place : group?.key}>
          {place}
        </span>
        <span class="arcv-sl">/</span>
        <span class="arcv-tt" title={row.title}>
          {row.title}
        </span>
        {row.runner && <RunnerTag runner={row.runner} />}
        {row.talk_saved && (
          <>
            <span class="sp" />
            <button class="ib" title={showsTalk(picks(row)) ? t("切换到终端") : t("切换到对话")} onClick={() => toggleTalk(picks(row))}>
              <Icon name={showsTalk(picks(row)) ? "term" : "chat"} />
            </button>
          </>
        )}
      </div>
      <Banner row={row} />
      <ArchiveScreen key={row.id} row={row} root={root} found={props.found} />
    </>
  );
}

function Banner(props: { row: ArchivedRow }) {
  const { row } = props;
  const lack = useLack("runner", row.runner);
  const when = row.reason
    ? tf("· {when} 结束 · {reason}", { when: fullWhen(row.ended), reason: row.reason })
    : tf("· {when} 结束", { when: fullWhen(row.ended) });
  // 开着它的插件不在了：继续不了，先写这个
  const detail = lack && row.resume ? `· ${lack.text} ${when}` : when;
  const name = row.runner?.plugin ?? "";
  return (
    <div class="arcb">
      <Icon name="archive" />
      <span class="arcb-t">{t("已归档")}</span>
      <span class="arcb-d" title={detail}>
        {detail}
      </span>
      {exports(row) && (
        <button class="btn bsm bgh" onClick={() => exportArchive(row)}>
          {t("导出…")}
        </button>
      )}
      <button class="btn bsm bgh" onClick={() => void remove(row, true)}>
        {t("删除")}
      </button>
      {row.resume && lack?.action && (
        <button class="btn bsm" onClick={() => (lack.action === "install" ? go(introUrl("store", name)) : pluginDialog("enable", name))}>
          {lack.button}
        </button>
      )}
      {row.resume && (
        <button
          class="btn bsm pri"
          disabled={Boolean(lack) || resuming.value}
          title={lack?.text || (row.runner ? tf("在「{place}」中新建会话并继续对话", { place: row.runner.tip }) : t("在原目录新建会话并继续对话"))}
          onClick={() => void resume(row)}
        >
          {resuming.value && <i class="spin sm" />}
          {t("继续对话")}
        </button>
      )}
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
            onFound={() => go(`/archive/${encodeURIComponent(row.id)}`, true)}
          />
        </div>
      )}
    </StillTerm>
  );
}
