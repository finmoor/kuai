// 主机上一个仓库都没有时：三种添加的办法，下面是主目录里找到的仓库。
import { useEffect, useState } from "preact/hooks";
import { host_join } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, handshake, hostName } from "./state";

/** 主目录下找到的仓库（列表还空着时找一次）：找法同子仓库，`.` 开头的和 node_modules 不进去。 */
const found = new Map<string, { repos: string[] | null; truncated: boolean; failed: boolean }>();

const baseOf = (path: string) => path.replace(/[/\\]+$/, "").split(/[/\\]/).pop();

export function NextSteps(props: { adds: (what: "open" | "clone" | "new") => void; onRepos: (roots: string[]) => void }) {
  const home = handshake()?.home ?? "";
  const key = `${hostName()}\n${home}`;
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!home || found.has(key)) return;
    found.set(key, { repos: null, truncated: false, failed: false });
    void call<{ repos: string[]; truncated?: boolean }>("repo.subrepos", { repo: home }).then(
      (got) => {
        const repos = got.repos.map((rel) => host_join(home, rel, handshake()?.os ?? ""));
        found.set(key, { repos, truncated: Boolean(got.truncated), failed: false });
        redraw((n) => n + 1);
      },
      () => {
        found.set(key, { repos: [], truncated: false, failed: true });
        redraw((n) => n + 1);
      },
    );
  }, [key]);
  const here = found.get(key);
  const card = (icon: string, title: string, text: string, run: () => void, main = false) => (
    <button class={main ? "main" : ""} onClick={run}>
      <Icon name={icon} />
      <b>{title}</b>
      <small>{text}</small>
    </button>
  );
  const shown = here?.repos?.slice(0, 8) ?? [];
  const more = (here?.repos?.length ?? 0) - shown.length;
  return (
    <div class="firstr">
      <div class="cards3">
        {card("folderSearch", t("打开仓库…"), t("选择主机上的仓库。"), () => props.adds("open"), true)}
        {card("download", t("克隆到此主机…"), t("从网址克隆仓库。"), () => props.adds("clone"))}
        {card("folderPlus", t("新建项目…"), t("新建文件夹并初始化为 Git 仓库。"), () => props.adds("new"))}
      </div>
      {here && here.repos === null && (
        <p class="find0">
          <i class="spin" />
          {t("正在查找主目录下的仓库…")}
        </p>
      )}
      {here?.repos && here.repos.length === 0 && (
        <p class="find0">{here.failed ? t("无法查找主目录中的仓库。请使用「打开仓库…」。") : t("主目录中未找到仓库。")}</p>
      )}
      {here?.repos && here.repos.length > 0 && (
        <>
          <div class="fr0">
            <span>{here.truncated ? tf("主目录：{n}+ 个仓库", { n: here.repos.length }) : tf("主目录：{n} 个仓库", { n: here.repos.length })}</span>
            <button class="btn" onClick={() => props.onRepos(here.repos ?? [])}>
              {t("全部打开")}
            </button>
          </div>
          {shown.map((path) => (
            <div key={path} class="fr1">
              <Icon name="folderGit" />
              <span class="tx">
                <b>{baseOf(path)}</b>
                <small title={path}>{path}</small>
              </span>
              <button class="btn" onClick={() => props.onRepos([path])}>
                {t("打开")}
              </button>
            </div>
          ))}
          {more > 0 && <p class="find0">{tf("{n} 个仓库未列出", { n: more })}</p>}
        </>
      )}
    </div>
  );
}
