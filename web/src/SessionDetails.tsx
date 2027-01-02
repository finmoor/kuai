// 会话页右边的详情面板（同电脑版 term_overview/details.rs）：环境（主机、目录、分支、指令、记忆）；MCP 服务；改动的
// 文件；插件的面板、提供方、此仓库的会话（收着）。程序的 mod 开着面板时，顶上多一排标签，一个面板一个。
// 主区宽时排在会话右边，开、关记下来；窄时默认收起，点按钮浮在会话上（不记），手机上从底下升上来。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import type { ModTree, PaneTab } from "./chat-types";
import { abouts, askAbout, askMind, homely, minds, sideDialog, talkSides } from "./chatSide";
import { mod_pane, path_parent, provider_rows } from "./core/fr_web";
import { filesUrl } from "./filesState";
import { gitUrl, wantedChange } from "./gitState";
import { Icon, type Mark, Tile } from "./icons";
import { t, tf } from "./i18n";
import { bookPlace, bookSeat, putToUse } from "./ManageMemory";
import { ModPane } from "./ModView";
import { openDir } from "./openPath";
import { pluginRow } from "./PluginDialogs";
import { FoldHead, PluginPanels, useFold } from "./PluginPage";
import { loadPlugins } from "./plugins";
import { AgentIcon, RowCell } from "./SideList";
import { Counts, PathText } from "./ChatRows";
import { sidePrefs } from "./sessionMenu";
import { call, can, connection, core, generation, go, groupOf, groups, hostName, narrow, see, sessionInfo, tick, type SessionRow } from "./state";
import { termMenu } from "./termMenu";
import { copyText, fail, menu, reason, useWide } from "./ui";
import "./details.css";

/** 主区（左栏右边）至少这么宽，面板才排在会话旁边 */
const INLINE_MIN = 900;
/** 改动的文件最多列几个，其余的到 Git 页看 */
const FILES_MAX = 30;
const SHOWN = "kuai.details.session";

/** 排在旁边时开着没有（记下来）；浮着时开着没有（不记） */
const inlineShown = signal(localStorage.getItem(SHOWN) === "1");
const floatShown = signal(false);

/** 顶栏的按钮：开、关详情面板。 */
export function SessionDetailsButton() {
  const inline = useWide(INLINE_MIN);
  const on = inline ? inlineShown.value : floatShown.value;
  return (
    <button
      class={`ib ${on ? "on" : ""}`}
      title={t("详情面板")}
      aria-pressed={on}
      onClick={() => {
        if (!inline) {
          floatShown.value = !floatShown.value;
          return;
        }
        inlineShown.value = !inlineShown.value;
        localStorage.setItem(SHOWN, inlineShown.value ? "1" : "0");
      }}
    >
      <Icon name="panelR" />
    </button>
  );
}

interface Summary {
  branch?: string;
  head?: string;
  changes: number;
  ahead: number;
  error?: string;
}

interface ChangedFile {
  path: string;
  added?: number;
  removed?: number;
}

interface Stat {
  summary: Summary | null;
  /** 改动的文件；还没提交过的仓库、读不了是 null */
  files: ChangedFile[] | null;
  at: number;
}

/** 读过的过这么久再要才重读 */
const STALE = 20_000;
const stats = signal<Record<string, Stat>>({});
const asking = new Set<string>();

/** 分支、改动（同电脑版 `want_details`：仓库摘要，加上相对 HEAD 改动的文件）。 */
async function want(repo: string): Promise<void> {
  const old = stats.value[repo];
  if ((old && Date.now() - old.at < STALE) || asking.has(repo)) return;
  const live = connection();
  if (!live) return;
  asking.add(repo);
  let summary: Summary | null = null;
  let files: ChangedFile[] | null = null;
  try {
    const got = await live.call<{ items: { head?: { branch?: string; head?: string; changes?: number; ahead?: number }; error?: string }[] }>(
      "repo.status",
      { repos: [repo] },
    );
    const item = got.items[0];
    summary = item?.head
      ? { branch: item.head.branch, head: item.head.head, changes: item.head.changes ?? 0, ahead: item.head.ahead ?? 0 }
      : { changes: 0, ahead: 0, error: item?.error ?? "" };
    files = await live
      .call<{ items: ChangedFile[] }>("repo.diff.files", { repo, from: { commit: "HEAD" }, to: "worktree" })
      .then((got) => got.items)
      .catch(() => null);
  } catch {
    // 读到一半断开的不算读不了：留着原来的，连上以后再读
    if (connection() !== live) return;
    summary = summary ?? { changes: 0, ahead: 0, error: "" };
  } finally {
    asking.delete(repo);
  }
  stats.value = { ...stats.value, [repo]: { summary, files, at: Date.now() } };
}

/** 会话在哪个目录里干活：对话实际在改的工作树，没有就是会话开在的那个。`branch` 是那里现在的分支，读不到是空的。 */
export function useWork(id: string) {
  void tick.value;
  const group = groupOf(id);
  const info = sessionInfo(id) as Info | null;
  const work = info?.talk?.work || info?.tree || "";
  const dir = work || (group && group.kind !== "scratch" ? group.key : (info?.cwd ?? ""));
  const git = group?.kind === "repo";
  useEffect(() => {
    if (git && dir) void want(dir);
  }, [git, dir, tick.value, generation.value]);
  const stat = stats.value[dir] as Stat | undefined;
  const summary = stat?.summary;
  const branch = !summary || summary.error !== undefined ? "" : (summary.branch ?? summary.head?.slice(0, 8) ?? "");
  return { group, info, work, dir, git, stat, branch };
}

type Info = NonNullable<ReturnType<typeof sessionInfo>> & {
  tree?: string;
  talk?: { agent?: string; work?: string; by?: unknown[] };
};

/** 能收起的一段，`fold` 是记下来用的名字。 */
function Folding(props: { fold: string; title: string; children: ComponentChildren }) {
  const { open, toggle } = useFold(props.fold);
  return (
    <section class="pv-panel">
      <FoldHead name={props.title} open={open} toggle={toggle} />
      {open && props.children}
    </section>
  );
}

/** 面板里的一段：标题，右边能放按钮。 */
function Part(props: { title: string; end?: ComponentChildren; children: ComponentChildren }) {
  return (
    <section>
      <h5>
        <span>{props.title}</span>
        {props.end}
      </h5>
      {props.children}
    </section>
  );
}

/** 一行：图标（或名字头一个字的方块）、名字、右边的小字；`run` 有的能点。 */
function Line(props: { icon?: string; mark?: Mark; title?: string; note?: string; end?: ComponentChildren; run?: (from: HTMLElement) => void; children: ComponentChildren }) {
  const body = (
    <>
      {props.mark ? <Tile mark={props.mark} class="mk" /> : <Icon name={props.icon ?? ""} />}
      <span class="nm">
        {props.children}
        {props.note && <small> · {props.note}</small>}
      </span>
      {props.end != null && <span class="r">{props.end}</span>}
    </>
  );
  const { run } = props;
  return run ? (
    <button class="sit" title={props.title} onClick={(event) => run(event.currentTarget)}>
      {body}
    </button>
  ) : (
    <div class="sit" title={props.title}>
      {body}
    </div>
  );
}

/** 改动：一个文件一行，点了到 Git 页看它。没提交过的仓库只有个数。 */
function Files(props: { dir: string; stat: Stat | undefined }) {
  const { dir, stat } = props;
  if (!stat?.summary) return null;
  const files = stat.files ?? [];
  const total = Math.max(files.length, stat.summary.changes);
  const shown = files.slice(0, FILES_MAX);
  if (total === 0) {
    return (
      <Part title={t("改动")}>
        <p>{t("暂无改动")}</p>
      </Part>
    );
  }
  return (
    <Part
      title={`${t("改动")} ${total}`}
      end={
        <button class="btn sm" onClick={() => go(gitUrl(dir, "/changes"))}>
          {t("提交")}
        </button>
      }
    >
      {shown.map((file) => (
        <button
          key={file.path}
          class="line"
          onClick={() => {
            wantedChange.value = { repo: dir, path: file.path };
            go(gitUrl(dir, "/changes"));
          }}
        >
          <PathText path={file.path} />
          <Counts added={file.added ?? 0} removed={file.removed ?? 0} />
        </button>
      ))}
      {total > shown.length && (
        <div class="rest">
          <button class="lnk" onClick={() => go(gitUrl(dir, "/changes"))}>
            {shown.length === 0 ? tf("{n} 个文件", { n: total }) : tf("其余 {n} 个文件", { n: total - shown.length })}
          </button>
        </div>
      )}
    </Part>
  );
}

/** 程序读的指令、记忆、MCP 服务：打开面板、换会话、一轮说完、重新连上各问一次。 */
function useAbout(row: SessionRow) {
  const { id } = row;
  // 休眠的问不了，照手上的
  const on = row.talk && can("side");
  const busy = row.state === "running";
  const turn = talkSides.value[id]?.turn;
  useEffect(() => {
    // 干着活的时候不跟着问，说完再问
    if (on && (!busy || !abouts.peek()[id])) void askAbout(id);
  }, [id, on, busy, busy ? "" : turn, generation.value]);
  return on || row.talk_saved ? abouts.value[id] : undefined;
}

/** 「记忆」那一行：用着 Kuai 的记忆的写它有几条；没用的，程序自己有的写它的几条（`own`），没有的写「未开启」「未在此项目中使用」，
 * 点了开、用上。 */
function MemoryLine(props: { row: SessionRow; own?: number; dir: string; awake: boolean }) {
  const { row, own, dir, awake } = props;
  const { id } = row;
  const on = can("memory") && row.talk && dir !== "";
  const turn = core()?.sync_turn() ?? 0;
  void tick.value;
  useEffect(() => {
    if (on) void askMind(id, dir);
  }, [id, on, dir, turn, generation.value]);
  const book = can("memory") ? minds.value[id] : undefined;
  const place = book ? bookPlace(book) : null;
  if (book && place && (place.on || !own)) {
    const open = () => (sideDialog.value = { kind: "mind", id, name: place.name, title: row.title, dir: place.dir || dir });
    return (
      <Line icon="brain" end={bookSeat(book)} run={place.on ? open : awake ? () => void putToUse(book) : undefined}>
        {t("记忆")}
      </Line>
    );
  }
  if (own === undefined) return null;
  return (
    <Line icon="brain" end={own} run={awake ? () => (sideDialog.value = { kind: "memory", id }) : undefined}>
      {t("记忆")}
    </Line>
  );
}

/** MCP 服务的清单改过，会话带着的还是旧的那份：重启会话（休眠再接上）后生效。 */
function Late(props: { row: SessionRow }) {
  const { id, talk, state } = props.row;
  const [busy, setBusy] = useState(false);
  const restart = async () => {
    setBusy(true);
    try {
      await call("session.sleep", { id });
      await call("term.wake", { id });
    } catch (err) {
      fail(reason(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="ly-strip late">
      <span>{t("更改在重启会话后生效")}</span>
      {talk && state !== "running" && (
        <button class="btn sm" disabled={busy} onClick={() => void restart()}>
          {busy && <i class="spin sm" />}
          {t("重启会话")}
        </button>
      )}
    </div>
  );
}

/** 「详情」那一页：`row` 是显示着的会话。 */
function Details(props: { row: SessionRow }) {
  const { row } = props;
  const { id } = row;
  const { group, info, dir, git, stat, branch } = useWork(id);
  const about = useAbout(row);
  // 休眠着的读不了记忆、连不了服务
  const awake = !!row.talk;
  // 这一次运行各组由谁提供
  const by = info?.talk?.by?.length ? (JSON.parse(provider_rows(JSON.stringify(info.talk.by))) as [string, string, string][]) : [];
  const box = row.runner?.plugin ?? "";
  useEffect(() => {
    if (box) void loadPlugins();
  }, [box]);
  if (box) by.push([t("运行环境|字段"), box, pluginRow(box)?.version ?? ""]);
  const summary = stat?.summary;
  const ahead = summary?.error === undefined ? (summary?.ahead ?? 0) : 0;
  const name = dir.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || dir;
  const rules = about?.rules.filter((one) => one.exists).length ?? 0;
  // 此仓库的会话：照左栏的先后（固定的在前），连正在看的一起列；只有它自己时不列
  const rows = (() => {
    if (!group || group.kind === "scratch") return [];
    const list = groups.value.find((one) => one.kind === group.kind && one.key === group.key)?.sessions ?? [];
    const pins = sidePrefs.value.terms;
    return [...list.filter((one) => pins.includes(one.id)), ...list.filter((one) => !pins.includes(one.id))];
  })();
  const dirMenu = (from: HTMLElement) =>
    menu(from, [
      { text: t("在文件页中打开"), run: () => (git ? go(filesUrl(dir)) : void openDir(dir, true)) },
      { text: t("在此新建终端"), children: termMenu(dir, name) },
      { sep: true },
      { text: t("复制路径"), run: () => void copyText(dir) },
    ]);
  return (
    <>
      <Part title={t("环境")}>
        <Line icon="laptop" note={row.runner ? `${row.runner.name} ${row.runner.label}`.trim() : undefined} title={row.runner?.tip}>
          {hostName()}
        </Line>
        {dir && (
          <Line icon="folder" note={homely(path_parent(dir))} title={dir} run={dirMenu}>
            {name}
          </Line>
        )}
        {git && summary && (branch || summary.error !== undefined) && (
          <Line
            icon="branch"
            title={branch}
            end={ahead > 0 && <span title={tf("{n} 个提交未推送", { n: ahead })}>↑{ahead}</span>}
            run={() => go(gitUrl(dir))}
          >
            {branch || t("读取失败")}
          </Line>
        )}
        {!!about?.rules.length && (
          <Line icon="note" end={rules || t("未设置")} run={() => (sideDialog.value = { kind: "rules", id })}>
            {t("指令")}
          </Line>
        )}
        {about && <MemoryLine row={row} own={about.memories ?? undefined} dir={info?.cwd || dir} awake={awake} />}
      </Part>
      {!!about?.servers.length && (
        <Part title={t("MCP 服务")}>
          {about.late && awake && <Late row={row} />}
          {about.servers.map((one) => (
            <Line
              key={one.name}
              mark={one.mark}
              note={one.from}
              title={[one.name, one.from, one.warn && one.state].filter(Boolean).join("\n")}
              end={one.warn ? <span class="warn">{one.state}</span> : one.state}
              run={awake ? () => (sideDialog.value = { kind: "server", id, name: one.name }) : undefined}
            >
              {one.name}
            </Line>
          ))}
        </Part>
      )}
      {git && <Files dir={dir} stat={stat} />}
      <div class="more">
        <PluginPanels session={id} />
        {by.length > 0 && (
          <Folding fold="providers" title={t("提供方")}>
            {by.map(([name, who, version]) => (
              <div key={name} class="by">
                <span>{name}</span>
                <span class="who" title={who}>
                  {who}
                </span>
                {version && <small>{version}</small>}
              </div>
            ))}
          </Folding>
        )}
        {rows.some((one) => one.id !== id) && (
          <Folding fold="sessions" title={git ? t("此仓库的会话") : t("此目录的会话")}>
            {rows.map((one) => {
              const on = one.id === id;
              return (
                <button
                  key={one.id}
                  class={`line ${on ? "on" : ""}`}
                  title={one.side.tip}
                  aria-current={on}
                  onClick={() => {
                    if (on) return;
                    see(one.id);
                    go(`/s/${encodeURIComponent(one.id)}`);
                  }}
                >
                  <AgentIcon look={one.side} />
                  <span class="nm">{one.title}</span>
                  <RowCell look={one.side} iconless />
                </button>
              );
            })}
          </Folding>
        )}
      </div>
    </>
  );
}

/** 程序的 mod 开着的一个面板：画面变了重读，读到之前手上的留着。 */
function Pane(props: { id: string; pane: PaneTab }) {
  const { id, pane } = props;
  const [tree, setTree] = useState<ModTree | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let gone = false;
    call("chat.pane", { id, key: pane.key }).then(
      (view) => {
        if (gone) return;
        setTree((JSON.parse(mod_pane(JSON.stringify(view))) as { tree: ModTree }).tree);
        setError("");
      },
      (err) => !gone && setError(reason(err)),
    );
    return () => {
      gone = true;
    };
  }, [id, pane.key, pane.rev, generation.value]);
  if (tree) return <ModPane tree={tree} />;
  return <p class="wait">{error ? tf("读取失败：{err}", { err: error }) : <i class="spin" />}</p>;
}

/** 选着的面板：哪个会话的、哪一个；没有的看「详情」 */
const picked = signal({ id: "", key: "" });

/** 一整块面：面板的标签（有才画），下面是选着的那一页。`float`：浮在会话上（窄的时候）；`sheet`：从底下升上来
 *  （手机）。 */
function Card(props: { row: SessionRow; float: boolean; sheet: boolean }) {
  const { id } = props.row;
  const panes = talkSides.value[id]?.panes ?? [];
  const now = picked.value.id === id ? panes.find((one) => one.key === picked.value.key) : undefined;
  const [closing, setClosing] = useState("");
  const hide = () => (floatShown.value = false);
  useEffect(() => {
    if (!props.sheet) return;
    const key = (event: KeyboardEvent) => event.key === "Escape" && !document.querySelector(".dim, .rmenu") && hide();
    window.addEventListener("keydown", key);
    // 去了别的页：回来时不再开着
    return () => {
      window.removeEventListener("keydown", key);
      hide();
    };
  }, [props.sheet]);
  const close = async (pane: PaneTab) => {
    setClosing(pane.key);
    try {
      await call("chat.pane.close", { id, key: pane.key });
    } catch (err) {
      fail(tf("关闭面板失败：{err}", { err: reason(err) }));
    } finally {
      setClosing("");
    }
  };
  const tab = (key: string, title: string, on: boolean) => (
    <button key={key} role="tab" class={on ? "on" : ""} aria-selected={on} title={title} onClick={() => (picked.value = { id, key })}>
      {title}
    </button>
  );
  const card = (
    <div class={`sdtl ${props.sheet ? "lift" : props.float ? "float" : ""} ${now ? "wide" : ""}`}>
      {props.sheet && (
        <div class="sh">
          <b>{t("详情")}</b>
          <button class="ib" title={t("关闭")} onClick={hide}>
            <Icon name="x" />
          </button>
        </div>
      )}
      {panes.length > 0 && (
        <div class="stabs">
          <div role="tablist">
            {tab("", t("详情"), !now)}
            {panes.map((one) => tab(one.key, one.title, one === now))}
          </div>
          {now && (
            <button class="ib" title={t("关闭面板")} disabled={closing !== ""} onClick={() => void close(now)}>
              {closing === now.key ? <i class="spin sm" /> : <Icon name="x" />}
            </button>
          )}
        </div>
      )}
      <div class="scr">{now ? <Pane key={now.key} id={id} pane={now} /> : <Details row={props.row} />}</div>
    </div>
  );
  if (!props.sheet) return card;
  return (
    <div class="smask" onClick={(event) => event.target === event.currentTarget && hide()}>
      {card}
    </div>
  );
}

/** 会话旁边的详情面板，开着才画。 */
export function SessionDetails(props: { row: SessionRow }) {
  const inline = useWide(INLINE_MIN);
  const shown = inline ? inlineShown.value : floatShown.value;
  return shown ? <Card row={props.row} float={!inline} sheet={!inline && narrow.value} /> : null;
}
