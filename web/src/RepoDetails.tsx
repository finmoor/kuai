// Git、文件两页的详情面板（同电脑版 `fr-git` 的 details.rs）：主机和目录、所属工作区，此仓库的会话和新建会话。
// 顶栏右边的按钮开、关，浮在内容右上角，不记。网页没有「在 VS Code 中打开」那一行：浏览器所在的电脑连这台主机
// 用什么地址不知道。

import { signal } from "@preact/signals";
import { useEffect, useRef } from "preact/hooks";
import { worktree_same_path as same_dir } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { toolIcon } from "./Shell";
import { attempt, input, menu, type MenuEntry } from "./ui";
import { call, core, go, groups, hostName, see, tick, type SessionRow } from "./state";
import "./details.css";

/** 面板开着没有（各页共用，不记） */
export const detailsOpen = signal(false);

/** 会话最多列这么多个，再多的到会话页看 */
const SESSIONS_MAX = 8;

const STATE_CLASS: Partial<Record<SessionRow["state"], string>> = {
  waiting: "wait",
  failed: "bad",
  running: "run",
  waking: "run",
  unread: "new",
};

/** 顶栏的按钮：开、关详情面板。 */
export function DetailsButton() {
  return (
    <button
      class={`ib ${detailsOpen.value ? "on" : ""}`}
      title={t("详情面板")}
      aria-pressed={detailsOpen.value}
      onClick={() => (detailsOpen.value = !detailsOpen.value)}
    >
      <Icon name="panelR" />
    </button>
  );
}

interface Home {
  id: string;
  name: string;
  on: boolean;
  hue?: number;
}

/** 这个仓库在哪几个工作区里，各工作区的颜色。 */
function homesOf(path: string): Home[] {
  const host = core();
  if (!host) return [];
  const page = JSON.parse(host.repos_page("")) as { rows: { path: string; workspaces: { id: string }[] }[]; filters: { key: string; name: string }[] };
  const mine = page.rows.find((row) => same_dir(row.path, path))?.workspaces.map((ws) => ws.id) ?? [];
  const hues = new Map(
    (JSON.parse(host.tab_row("*", "[]", "[]", undefined)) as { choices: { pick: string; hue?: number }[] }).choices.map((one) => [one.pick, one.hue]),
  );
  return page.filters
    .filter((one) => one.key !== "" && one.key !== "-")
    .map((one) => ({ id: one.key, name: one.name, on: mine.includes(one.key), hue: hues.get(one.key) }));
}

function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

/** 「工作区」那一行的菜单：勾上、去掉所在的工作区，新建一个并加入。 */
function homeMenu(path: string, homes: Home[]): MenuEntry[] {
  const host = core();
  if (!host) return [];
  return [
    ...homes.map((one) => ({
      text: one.name,
      on: one.on,
      run: () => void apply(JSON.parse(host.workspace_member(one.id, path, !one.on))),
    })),
    ...(homes.length > 0 ? [{ sep: true } as MenuEntry] : []),
    {
      text: t("新建工作区并添加…"),
      icon: "plus",
      run: async () => {
        const name = await input({ title: t("新建工作区"), label: t("名称"), value: "", action: t("新建") });
        if (name === null) return;
        const made = JSON.parse(host.workspace_new(name, path)) as { ops: unknown[] };
        await apply(made.ops);
      },
    },
  ];
}

/** 浮在内容右上角的面板。`repo` 是仓库根；`sub` 是子仓库（跟着它所在的仓库，不单独加入工作区）。 */
export function DetailsCard(props: { repo: string; sub?: boolean }) {
  void tick.value;
  const box = useRef<HTMLDivElement>(null);
  // Esc 关
  useEffect(() => {
    if (!detailsOpen.value) return;
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented) detailsOpen.value = false;
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [detailsOpen.value]);
  if (!detailsOpen.value) return null;
  const { repo } = props;
  const homes = homesOf(repo);
  const mine = homes.filter((one) => one.on);
  const rows = groups.value.find((group) => group.kind !== "scratch" && same_dir(group.key, repo))?.sessions ?? [];
  return (
    <div class="rdet" ref={box}>
      <div class="sec">
        <div class="cr">
          <Icon name="monitor" />
          <span class="place">{hostName()}</span>
          <span class="path" title={repo}>
            {repo}
          </span>
          <button class="cp" title={t("复制仓库路径")} onClick={() => void navigator.clipboard?.writeText(repo)}>
            <Icon name="copy" />
          </button>
        </div>
        {!props.sub && (
          <button class="cr act" onClick={(event) => menu(event.currentTarget, homeMenu(repo, homes))}>
            <Icon name="layers" />
            <span class="grow">{t("工作区")}</span>
            <span class="end">
              {mine.length > 0 ? (
                <>
                  {mine[0].hue !== undefined && <i class={`hm whue${mine[0].hue}`} />}
                  <span class="wn">{mine[0].name}</span>
                  {mine.length > 1 && `+${mine.length - 1}`}
                </>
              ) : (
                t("未加入")
              )}
            </span>
            <Icon name="down" class="cv" />
          </button>
        )}
      </div>
      <div class="sec">
        <button class="cr act head" onClick={() => go("/")}>
          {tf("此仓库的会话 · {n}", { n: rows.length })}
        </button>
        {rows.slice(0, SESSIONS_MAX).map((row) => {
          const icon = toolIcon(row.tool);
          const mark = STATE_CLASS[row.state];
          return (
            <button
              key={row.id}
              class="cr act"
              title={row.title}
              onClick={() => {
                see(row.id);
                go(`/s/${encodeURIComponent(row.id)}`);
              }}
            >
              <Icon name={icon.name} class={icon.class} />
              <span class="grow nm">{row.title}</span>
              <span class={`st ${mark ?? ""}`}>
                {mark && <i />}
                {row.status}
              </span>
            </button>
          );
        })}
        <button class="cr act rdet-new" onClick={() => go(`/new?dir=${encodeURIComponent(repo)}`)}>
          <Icon name="plus" />
          {t("新建会话")}
        </button>
      </div>
    </div>
  );
}
