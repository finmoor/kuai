// 会话页右边的详情面板（同电脑版 term_overview/details.rs）：主机和目录、「在文件页中打开」；分支、
// 提交、改动（没有改动时是未推送的提交）；此仓库的会话。主区宽时排在会话右边，开、关记下来；窄时默认收起，
// 点按钮浮在会话上（不记）。网页没有「在 VS Code 中打开」那一行。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { provider_rows } from "./core/fr_web";
import { filesUrl } from "./filesState";
import { gitUrl } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { openDir } from "./openPath";
import { pluginRow } from "./PluginDialogs";
import { PluginPanels } from "./PluginPage";
import { loadPlugins } from "./plugins";
import { AgentIcon, RowBadge } from "./SideList";
import { sidePrefs } from "./sessionMenu";
import { connection, go, groupOf, groups, hostName, see, sessionInfo, tick, type SessionRow } from "./state";
import { Mark } from "./taskParts";
import "./details.css";

/** 主区（左栏右边）至少这么宽，面板才排在会话旁边 */
const INLINE_MIN = 900;
const SHOWN = "kuai.details.session";

/** 排在旁边时开着没有（记下来）；浮着时开着没有（不记） */
const inlineShown = signal(localStorage.getItem(SHOWN) === "1");
const floatShown = signal(false);

/** 主区宽不宽：够宽面板排在旁边。 */
function useInline(): boolean {
  const width = () => (document.querySelector(".main") as HTMLElement | null)?.clientWidth ?? window.innerWidth;
  const [wide, setWide] = useState(() => width() >= INLINE_MIN);
  useEffect(() => {
    const check = () => setWide(width() >= INLINE_MIN);
    const watch = new ResizeObserver(check);
    const main = document.querySelector(".main");
    if (main) watch.observe(main);
    check();
    return () => watch.disconnect();
  }, []);
  return wide;
}

/** 顶栏的按钮：开、关详情面板。 */
export function SessionDetailsButton() {
  const inline = useInline();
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

interface Stat {
  summary: Summary | null;
  /** 改动的增、删行数（读不了是 null） */
  lines: [number, number] | null;
  at: number;
}

/** 读过的过这么久再要才重读 */
const STALE = 20_000;
const stats = signal<Record<string, Stat>>({});
const asking = new Set<string>();

/** 分支、改动（同电脑版 `want_details`：仓库摘要，加上相对 HEAD 的增删行数）。 */
async function want(repo: string): Promise<void> {
  const old = stats.value[repo];
  if ((old && Date.now() - old.at < STALE) || asking.has(repo)) return;
  const live = connection();
  if (!live) return;
  asking.add(repo);
  let summary: Summary | null = null;
  let lines: [number, number] | null = null;
  try {
    const got = await live.call<{ items: { head?: { branch?: string; head?: string; changes?: number; ahead?: number }; error?: string }[] }>(
      "repo.status",
      { repos: [repo] },
    );
    const item = got.items[0];
    summary = item?.head
      ? { branch: item.head.branch, head: item.head.head, changes: item.head.changes ?? 0, ahead: item.head.ahead ?? 0 }
      : { changes: 0, ahead: 0, error: item?.error ?? "" };
    const files = await live
      .call<{ items: { added?: number; removed?: number }[] }>("repo.diff.files", { repo, from: { commit: "HEAD" }, to: "worktree" })
      .catch(() => null);
    if (files) lines = files.items.reduce<[number, number]>((sum, file) => [sum[0] + (file.added ?? 0), sum[1] + (file.removed ?? 0)], [0, 0]);
  } catch {
    summary = summary ?? { changes: 0, ahead: 0, error: "" };
  } finally {
    asking.delete(repo);
  }
  stats.value = { ...stats.value, [repo]: { summary, lines, at: Date.now() } };
}

/** 会话页的详情面板：`row` 是显示着的会话。`floating`：浮在会话上（窄的时候）。 */
function Card(props: { row: SessionRow; floating: boolean }) {
  const { row } = props;
  void tick.value;
  const group = groupOf(row.id);
  const info = sessionInfo(row.id) as (ReturnType<typeof sessionInfo> & { tree?: string; talk?: { work?: string; by?: unknown[] } }) | null;
  const home = group && group.kind !== "scratch" ? group.key : (info?.cwd ?? "");
  // 对话实际在改的工作树，没有就是会话开在的那个
  const work = info?.talk?.work || info?.tree || "";
  const dir = work || home;
  const git = group?.kind === "repo";
  // 这一次运行各组由谁提供
  const by = info?.talk?.by?.length ? (JSON.parse(provider_rows(JSON.stringify(info.talk.by))) as [string, string, string][]) : [];
  const box = row.runner?.plugin ?? "";
  useEffect(() => {
    if (box) void loadPlugins();
  }, [box]);
  if (box) by.push([t("运行环境|字段"), box, pluginRow(box)?.version ?? ""]);
  useEffect(() => {
    if (git && dir) void want(dir);
  }, [git, dir, tick.value]);
  const stat = stats.value[dir];
  const summary = stat?.summary;
  // 在别的工作树里时只写它的目录名（整条路径开头和会话的目录一样，截断后分不出来）
  const path = work ? (work.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? work) : dir;
  const branch = !summary ? "" : summary.error !== undefined ? t("读取失败") : (summary.branch ?? summary.head?.slice(0, 8) ?? "");
  let change: { label: string; end: preact.ComponentChildren } = { label: t("改动"), end: null };
  if (summary && summary.error === undefined) {
    const [add, del] = stat.lines ?? [0, 0];
    if (summary.changes > 0 && add + del > 0) {
      change = {
        label: t("改动"),
        end: (
          <span class="lines">
            <span class="add">+{add}</span>
            <span class="del">−{del}</span>
          </span>
        ),
      };
    } else if (summary.changes > 0) change = { label: t("改动"), end: tf("{n} 个文件", { n: summary.changes }) };
    else if (summary.ahead > 0) change = { label: t("未推送"), end: tf("{n} 个提交", { n: summary.ahead }) };
    else change = { label: t("改动"), end: <span class="nil">{t("无")}</span> };
  }
  // 此仓库的会话：照左栏的先后（固定的在前），连正在看的一起列；只有它自己时不列
  const rows = (() => {
    if (!group || group.kind === "scratch") return [];
    const list = groups.value.find((one) => one.kind === group.kind && one.key === group.key)?.sessions ?? [];
    const pins = sidePrefs.value.terms;
    return [...list.filter((one) => pins.includes(one.id)), ...list.filter((one) => !pins.includes(one.id))];
  })();
  const toRepo = () => go(gitUrl(dir));
  return (
    <div class={`rdet sdet ${props.floating ? "float" : ""}`}>
      <div class="sec">
        <div class="cr">
          <Icon name="monitor" />
          <span class="place">{hostName()}</span>
          <span class="path" title={dir}>
            {path}
          </span>
          {dir && (
            <button class="cp" title={t("在文件页中打开")} onClick={() => (git ? go(filesUrl(dir)) : void openDir(dir, true))}>
              <Icon name="folder" />
            </button>
          )}
        </div>
        {row.runner && (
          <div class="cr" title={row.runner.tip}>
            <Mark mark={row.runner.mark} />
            <span class="place">{row.runner.name}</span>
            <span class="path">{row.runner.label}</span>
          </div>
        )}
      </div>
      {git && (
        <div class="sec">
          <button class="cr act" title={t("在 Git 页查看")} onClick={toRepo}>
            <Icon name="gitBranch" />
            <span class="grow mono">{branch}</span>
          </button>
          <button class="cr act" title={t("在 Git 页查看")} onClick={toRepo}>
            <Icon name="commit" />
            {t("提交")}
          </button>
          <button class="cr act" title={t("在 Git 页查看")} onClick={toRepo}>
            <Icon name="fileDiff" />
            {change.label}
            <span class="end">{change.end}</span>
          </button>
        </div>
      )}
      <PluginPanels session={row.id} />
      {by.length > 0 && (
        <div class="sec">
          <div class="cr head">{t("提供方")}</div>
          {by.map(([name, who, version]) => (
            <div key={name} class="cr by">
              {name}
              <span class="end" title={who}>
                <span class="byw">{who}</span>
                {version && <code>{version}</code>}
              </span>
            </div>
          ))}
        </div>
      )}
      {rows.some((one) => one.id !== row.id) && (
        <div class="sec">
          <div class="cr head">{git ? tf("此仓库的会话 · {n}", { n: rows.length }) : tf("此目录的会话 · {n}", { n: rows.length })}</div>
          {rows.map((one) => {
            const on = one.id === row.id;
            return (
              <button
                key={one.id}
                class={`cr ${on ? "on" : "act"}`}
                title={one.side.tip}
                aria-current={on}
                onClick={() => {
                  if (on) return;
                  see(one.id);
                  go(`/s/${encodeURIComponent(one.id)}`);
                }}
              >
                <AgentIcon look={one.side} />
                <span class={`grow nm ${one.side.tone} ${one.side.bold ? "b" : ""}`}>{one.title}</span>
                <RowBadge look={one.side} />
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

/** 会话旁边的详情面板（开着才画）。 */
export function SessionDetails(props: { row: SessionRow }) {
  const inline = useInline();
  if (!(inline ? inlineShown.value : floatShown.value)) return null;
  return <Card row={props.row} floating={!inline} />;
}
