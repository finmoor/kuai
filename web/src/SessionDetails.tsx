// 会话页右边的详情面板（同电脑版 term_overview/details.rs）：改动的文件；运行环境（程序、目录、分支、主机，在
// 文件页中打开）；插件的面板；提供方；此仓库的会话。一整块圆角的面，几段之间不画线。主区宽时排在会话右边，
// 开、关记下来；窄时默认收起，点按钮浮在会话上（不记）。网页没有「VS Code」那几种打开方式。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect } from "preact/hooks";
import { provider_rows } from "./core/fr_web";
import { filesUrl } from "./filesState";
import { gitUrl, wantedChange } from "./gitState";
import { programName } from "./handoff";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { openDir } from "./openPath";
import { pluginRow } from "./PluginDialogs";
import { FoldHead, PluginPanels, useFold } from "./PluginPage";
import { loadPlugins } from "./plugins";
import { AgentIcon, RowCell } from "./SideList";
import { Counts, PathText } from "./ChatRows";
import { sidePrefs } from "./sessionMenu";
import { connection, go, groupOf, groups, hostName, see, sessionInfo, tick, type SessionRow } from "./state";
import { Mark } from "./taskParts";
import { useWide } from "./ui";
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
  }, [git, dir, tick.value]);
  const stat = stats.value[dir] as Stat | undefined;
  const summary = stat?.summary;
  const branch = !summary || summary.error !== undefined ? "" : (summary.branch ?? summary.head?.slice(0, 8) ?? "");
  return { group, info, work, dir, git, stat, branch };
}

type Info = NonNullable<ReturnType<typeof sessionInfo>> & {
  tree?: string;
  talk?: { agent?: string; work?: string; by?: unknown[] };
  start?: { name?: string };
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

/** 面板里的一段：小标题，右边能放链接。 */
function Part(props: { title: string; end?: ComponentChildren; children: ComponentChildren }) {
  return (
    <section>
      <h6>
        <span>{props.title}</span>
        {props.end}
      </h6>
      {props.children}
    </section>
  );
}

/** 「目录　~/code/web」这样的一行：放不下折行。 */
function Fact(props: { label: string; title?: string; children: ComponentChildren }) {
  return (
    <div class="fact">
      <span>{props.label}</span>
      <span title={props.title}>{props.children}</span>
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
    <Folding fold="files" title={`${t("改动")} ${total}`}>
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
          <button class="lnk" onClick={() => go(gitUrl(dir))}>
            {shown.length === 0 ? tf("{n} 个文件", { n: total }) : tf("其余 {n} 个文件", { n: total - shown.length })}
          </button>
        </div>
      )}
    </Folding>
  );
}

/** 会话页的详情面板：`row` 是显示着的会话。`floating`：浮在会话上（窄的时候）。 */
function Card(props: { row: SessionRow; floating: boolean }) {
  const { row } = props;
  const { group, info, work, dir, git, stat, branch } = useWork(row.id);
  // 这一次运行各组由谁提供
  const by = info?.talk?.by?.length ? (JSON.parse(provider_rows(JSON.stringify(info.talk.by))) as [string, string, string][]) : [];
  const box = row.runner?.plugin ?? "";
  useEffect(() => {
    if (box) void loadPlugins();
  }, [box]);
  if (box) by.push([t("运行环境|字段"), box, pluginRow(box)?.version ?? ""]);
  const summary = stat?.summary;
  const ahead = summary?.error === undefined ? (summary?.ahead ?? 0) : 0;
  // 在别的工作树里时只写它的目录名（整条路径开头和会话的目录一样）
  const path = work ? (work.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? work) : dir;
  const program = info?.start?.name || programName(info?.talk?.agent);
  // 此仓库的会话：照左栏的先后（固定的在前），连正在看的一起列；只有它自己时不列
  const rows = (() => {
    if (!group || group.kind === "scratch") return [];
    const list = groups.value.find((one) => one.kind === group.kind && one.key === group.key)?.sessions ?? [];
    const pins = sidePrefs.value.terms;
    return [...list.filter((one) => pins.includes(one.id)), ...list.filter((one) => !pins.includes(one.id))];
  })();
  return (
    <div class={`sdtl ${props.floating ? "float" : ""}`}>
      {git && <Files dir={dir} stat={stat} />}
      <Part
        title={t("运行环境|标题")}
        end={
          git && (
            <button class="lnk" onClick={() => go(gitUrl(dir))}>
              {t("在 Git 页中查看")}
            </button>
          )
        }
      >
        {program && <Fact label={t("程序")}>{program}</Fact>}
        <Fact label={t("目录")} title={dir}>
          {path}
        </Fact>
        {git && summary && (branch || summary.error !== undefined) && <Fact label={t("分支")}>{branch || t("读取失败")}</Fact>}
        {git && ahead > 0 && <Fact label={t("未推送")}>{tf("{n} 个提交", { n: ahead })}</Fact>}
        <Fact label={t("主机")}>{hostName()}</Fact>
        {row.runner && (
          <Fact label={t("环境")} title={row.runner.tip}>
            <span class="rnr">
              <Mark mark={row.runner.mark} />
              {row.runner.name}
              <i>{row.runner.label}</i>
            </span>
          </Fact>
        )}
        {dir && (
          <div class="ways">
            <button class="lnk" onClick={() => (git ? go(filesUrl(dir)) : void openDir(dir, true))}>
              {t("在文件页中打开")}
            </button>
          </div>
        )}
      </Part>
      <PluginPanels session={row.id} />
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
      {rows.some((one) => one.id !== row.id) && (
        <Folding fold="sessions" title={git ? t("此仓库的会话") : t("此目录的会话")}>
          {rows.map((one) => {
            const on = one.id === row.id;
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
                {one.side.cell !== "logo" && <RowCell look={one.side} />}
              </button>
            );
          })}
        </Folding>
      )}
    </div>
  );
}

/** 会话旁边的详情面板（开着才画）。 */
export function SessionDetails(props: { row: SessionRow }) {
  const inline = useWide(INLINE_MIN);
  if (!(inline ? inlineShown.value : floatShown.value)) return null;
  return <Card row={props.row} floating={!inline} />;
}
