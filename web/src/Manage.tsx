// 管理此主机：仓库、预设、AI 程序、连接、常驻进程、网页（同电脑版的「管理此主机」）。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { DirBrowser } from "./DirBrowser";
import { Back } from "./Head";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { call, core, generation, go, hostName, link, narrow, tick, type Route } from "./state";
import { slugOf } from "./gitState";
import { attempt, confirm, input, menu, Popup, type MenuEntry } from "./ui";
import "./manage.css";

export type ManageSection = "repos";
export type ManageRoute = Extract<Route, { page: "manage" }>;

const SECTIONS: { key: ManageSection; icon: string; text: () => string }[] = [
  { key: "repos", icon: "folder", text: () => t("仓库|列表") },
];

/** 窄屏上没选一节时显示左栏。 */
export function manageListing(at: ManageRoute): boolean {
  return !at.section;
}

export function ManageSide(props: { at: ManageRoute }) {
  void lang.value;
  const now = props.at.section ?? (narrow.value ? null : "repos");
  return (
    <div class="side mside">
      <div class="sbody">
        <h4 class="mh">{t("管理此主机")}</h4>
        {SECTIONS.map((section) => (
          <button
            key={section.key}
            class={`nr ${now === section.key ? "on" : ""}`}
            onClick={() => go(`/manage/${section.key}`)}
          >
            <Icon name={section.icon} />
            {section.text()}
          </button>
        ))}
      </div>
    </div>
  );
}

export function ManagePage(props: { at: ManageRoute }) {
  const section = props.at.section ?? "repos";
  if (narrow.value && !props.at.section) return null;
  switch (section) {
    default:
      return <ReposSection />;
  }
}

function Head(props: { title: string; note?: string; children?: ComponentChildren }) {
  return (
    <h2>
      {narrow.value && <Back to="/manage" />}
      {props.title}
      {props.note && <small>{props.note}</small>}
      <span class="sp" />
      {props.children}
    </h2>
  );
}

/** 改主机上存的：失败说原因。 */
function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

// ---------- 仓库 ----------

interface ReposPage {
  total: number;
  filters: { key: string; name: string; count: number }[];
  rows: RepoRow[];
}

interface RepoRow {
  path: string;
  name: string;
  dir: string;
  named: boolean;
  workspaces: { id: string; name: string }[];
  terms: number;
}

interface RepoHead {
  branch?: string;
  head?: string;
  changes: number;
}

type Status = { head?: RepoHead; error?: string };

const UNBOUND = "-";

function ReposSection() {
  void tick.value;
  void lang.value;
  const host = core();
  const live = link.value.phase === "live";
  const [filter, setFilter] = useState("");
  const [status, setStatus] = useState<Record<string, Status>>({});
  const [browsing, setBrowsing] = useState(false);
  const page = host ? (JSON.parse(host.repos_page(filter)) as ReposPage) : null;
  const paths = page ? page.rows.map((row) => row.path).join("\n") : "";
  const round = generation.value;
  // 分支、改动数：列表变了、重连了读一次
  useEffect(() => {
    if (!live || !paths) return;
    let alive = true;
    void call<{ items: { repo: string; head?: RepoHead; error?: string }[] }>("repo.status", { repos: paths.split("\n") }).then(
      (got) => {
        if (!alive) return;
        const next: Record<string, Status> = {};
        for (const item of got.items) next[item.repo] = { head: item.head, error: item.error };
        setStatus(next);
      },
      () => undefined,
    );
    return () => {
      alive = false;
    };
  }, [paths, round, live]);
  if (!host || !page) return <div class="empty">{t("主机未连接")}</div>;
  // 选着的工作区删了（别处删的）：当「全部」
  const current = page.filters.some((one) => one.key === filter) ? filter : "";
  const workspace = current !== "" && current !== UNBOUND ? page.filters.find((one) => one.key === current) : undefined;
  const newWorkspace = async (repo?: string) => {
    const name = await input({
      title: t("新建工作区"),
      label: t("名称"),
      placeholder: t("例如「公司」或「个人」"),
      value: "",
      action: t("新建"),
    });
    if (name === null) return;
    const made = JSON.parse(host.workspace_new(name, repo)) as { id: string; ops: unknown[] };
    if ((await apply(made.ops)) && !repo) setFilter(made.id);
  };
  const renameWorkspace = async (id: string, name: string) => {
    const next = await input({ title: t("重命名工作区"), label: t("新名称"), value: name, action: t("重命名") });
    if (next !== null && next.trim() && next.trim() !== name) await apply(JSON.parse(host.workspace_rename(id, next)));
  };
  const removeWorkspace = async (id: string, name: string) => {
    let ops: unknown;
    try {
      ops = JSON.parse(host.workspace_remove(id));
    } catch (err) {
      void attempt(() => Promise.reject(err));
      return;
    }
    const ok = await confirm({
      title: tf("删除工作区「{name}」？", { name }),
      body: t("仓库仍在列表中。"),
      action: t("删除工作区"),
      danger: true,
    });
    if (ok && (await apply(ops))) setFilter("");
  };
  const member = (row: RepoRow, id: string, on: boolean) => void apply(JSON.parse(host.workspace_member(id, row.path, on)));
  const rename = async (row: RepoRow) => {
    const name = await input({
      title: t("重命名仓库"),
      label: row.path,
      raw: true,
      placeholder: t("留空使用目录名"),
      value: row.named ? row.name : "",
      action: t("重命名"),
    });
    if (name !== null) await apply(JSON.parse(host.repo_rename(row.path, name)));
  };
  const remove = async (row: RepoRow) => {
    const ok = await confirm({
      title: tf("从列表中移除 {name}？", { name: row.name }),
      body: tf("{path}\n仓库不受影响。", { path: row.path }),
      action: t("移除"),
      danger: true,
    });
    if (ok) await apply(JSON.parse(host.repo_remove(row.path)));
  };
  const workspaces = page.filters.filter((one) => one.key !== "" && one.key !== UNBOUND);
  const memberMenu = (row: RepoRow): MenuEntry[] => [
    ...workspaces.map((ws) => {
      const on = row.workspaces.some((mine) => mine.id === ws.key);
      return { text: ws.name, icon: "layers", on, run: () => member(row, ws.key, !on) };
    }),
    ...(workspaces.length > 0 ? [{ sep: true } as MenuEntry] : []),
    { text: t("新建工作区…"), icon: "plus", run: () => void newWorkspace(row.path) },
  ];
  const rowMenu = (row: RepoRow): MenuEntry[] => [
    { text: t("打开"), icon: "branch", run: () => go(`/git/${encodeURIComponent(slugOf(row.path))}`) },
    { text: t("新建会话"), icon: "pen", run: () => go(`/new?dir=${encodeURIComponent(row.path)}`) },
    { sep: true },
    { text: t("所属工作区"), head: true },
    ...memberMenu(row).map((item) => ("sep" in item ? item : { ...item, sub: true })),
    { sep: true },
    { text: t("重命名…"), icon: "pen", run: () => void rename(row) },
    { text: t("复制仓库路径"), icon: "copy", run: () => void navigator.clipboard?.writeText(row.path) },
    { sep: true },
    { text: t("从列表中移除…"), icon: "trash", danger: true, run: () => void remove(row) },
  ];
  const branch = (row: RepoRow) => {
    const now = status[row.path];
    if (!now) return live ? "…" : t("未连接");
    if (now.error || !now.head) return t("无法读取");
    if (now.head.branch) return now.head.branch;
    return now.head.head ? now.head.head.slice(0, 8) : t("暂无提交");
  };
  const changes = (row: RepoRow) => {
    const head = status[row.path]?.head;
    if (!head) return "";
    return head.changes === 0 ? t("无改动") : tf("{n} 个改动", { n: head.changes });
  };
  return (
    <div class="pg mpg">
      <Head title={t("仓库|列表")} note={live ? String(page.total) : undefined}>
        <button class="btn" disabled={!live} onClick={() => setBrowsing(true)}>
          {t("打开仓库…")}
        </button>
      </Head>
      {browsing && (
        <DirBrowser
          title={tf("打开 {name} 上的仓库", { name: hostName() })}
          onClose={() => setBrowsing(false)}
          onRepos={(roots) => {
            setBrowsing(false);
            void apply(roots.map((path) => ({ op: "add_repo", path })));
          }}
        />
      )}
      <div class="mchips">
        {page.filters.map((one) => (
          <button key={one.key} class={`mchip ${current === one.key ? "on" : ""}`} onClick={() => setFilter(one.key)}>
            {one.name}
            <span class="n">{one.count}</span>
          </button>
        ))}
        <button class="ib" title={t("新建工作区")} disabled={!live} onClick={() => void newWorkspace()}>
          <Icon name="plus" />
        </button>
        {workspace && (
          <>
            <span class="sp" />
            <button class="btn sm" disabled={!live} onClick={() => void renameWorkspace(workspace.key, workspace.name)}>
              {t("重命名…")}
            </button>
            <button class="btn sm" disabled={!live} onClick={() => void removeWorkspace(workspace.key, workspace.name)}>
              {t("删除工作区…")}
            </button>
          </>
        )}
      </div>
      <div class="tbl2">
        {page.rows.length === 0 && <div class="trw empty2">{page.total === 0 ? t("此主机暂无仓库") : t("没有匹配的仓库")}</div>}
        {page.rows.map((row) => (
          <div
            key={row.path}
            class="trw mrow"
            onClick={() => go(`/git/${encodeURIComponent(slugOf(row.path))}`)}
            onContextMenu={(event) => menu(event, rowMenu(row))}
          >
            <span class="mname" title={row.path}>
              <Icon name="folder" />
              <span class="tx">
                <b>{row.name}</b>
                <small>{row.path}</small>
              </span>
            </span>
            <span class="mws" onClick={(event) => event.stopPropagation()}>
              <Popup
                button={(open, toggle) =>
                  row.workspaces.length > 0 ? (
                    <button class={`wtag ${open ? "on" : ""}`} title={t("所属工作区")} onClick={toggle}>
                      {row.workspaces.map((ws) => ws.name).join("、")}
                    </button>
                  ) : (
                    <button class={`wtag add ${open ? "on" : ""}`} title={t("添加到工作区")} disabled={!live} onClick={toggle}>
                      <Icon name="plus" />
                      {t("工作区")}
                    </button>
                  )
                }
              >
                {(close) => (
                  <>
                    <h4>{t("所属工作区")}</h4>
                    {memberMenu(row).map((item, index) =>
                      "sep" in item ? (
                        <div key={index} class="psep" />
                      ) : (
                        <button
                          key={index}
                          class="mi"
                          onClick={() => {
                            close();
                            item.run?.();
                          }}
                        >
                          <Icon name={item.on ? "check" : (item.icon ?? "layers")} />
                          <span class="mt">{item.text}</span>
                        </button>
                      ),
                    )}
                  </>
                )}
              </Popup>
            </span>
            <span class="mterm">
              {row.terms > 0 && (
                <button
                  class="wtag"
                  title={t("在会话页中查看")}
                  onClick={(event) => {
                    event.stopPropagation();
                    go("/");
                  }}
                >
                  <Icon name="term" />
                  {row.terms}
                </button>
              )}
            </span>
            <span class="mbr" title={branch(row)}>
              <Icon name="branch" />
              {branch(row)}
            </span>
            <span class="mch">{changes(row)}</span>
            <span class="mact" onClick={(event) => event.stopPropagation()}>
              <button class="ib" title={t("改显示名称")} disabled={!live} onClick={() => void rename(row)}>
                <Icon name="pen" />
              </button>
              <button class="ib" title={t("从列表中移除")} disabled={!live} onClick={() => void remove(row)}>
                <Icon name="trash" />
              </button>
              <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, rowMenu(row))}>
                <Icon name="more" />
              </button>
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}
