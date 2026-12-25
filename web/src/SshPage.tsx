// 远程页：不装常驻进程的机器，用 SSH 连，或用插件的连接方式（Telnet、FTP、VNC…）。左栏是去处和打开着的，右边是主机、
// 表单、终端、文件、网页，照桌面端。主机、分组、密码存在这台主机上，由它发起连接（见 sshState.ts）。
import { Fragment, type ComponentChildren } from "preact";
import { signal } from "@preact/signals";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { PluginMark } from "./pluginMark";
import { HostFormPage } from "./RemoteForm";
import { OpenPane } from "./RemoteOpen";
import {
  Chip,
  DOT,
  Gone,
  Graph,
  LackCover,
  MARK_TIP,
  PaneHead,
  Pick,
  RouteChain,
  RoutePicker,
  VIEW_ICON,
  groupItems,
  rowMenu,
  useLacks,
} from "./RemoteParts";
import { SourceDialogs, SourceTools, SourceTrouble, keepAs, listing } from "./RemoteSource";
import { Queue, SshFiles, useTermDrop } from "./SshFiles";
import { HostLoad } from "./HostInfo";
import { HostForwards, OpenDetail } from "./SshDetail";
import * as S from "./sshState";
import { PicksPanel, SplitButton, SplitView } from "./SshSplit";
import { SyncButton } from "./SshSync";
import { ExportDialog, ImportDialog } from "./SshPort";
import { ForwardsPage, KeysPage, SnippetMenu, SnippetsPage, forwardCount } from "./SshTools";
import { core, generation, go, link, narrow, reconnect, sideHidden, tick, type Route } from "./state";
import { type Exit, TermView } from "./Term";
import { autofocus, copyText, menu, reason, type MenuEntry } from "./ui";

type SshRoute = Extract<Route, { page: "ssh" }>;

// ---------- 左栏 ----------

export function SshSide(props: { at: SshRoute }) {
  const at = props.at;
  const hosts = S.termHosts.value;
  const nav = (on: boolean, icon: string, text: string, to: string, n?: number) => (
    <button class={`nr ${on ? "on" : ""}`} onClick={() => go(to)}>
      <Icon name={icon} />
      {text}
      {n ? <span class="n">{n}</span> : null}
    </button>
  );
  /** 右边看着哪种视图 */
  const viewing: S.ViewId | null = at.view === "term" ? "terminal" : at.view === "files" || at.view === "web" ? at.view : null;
  const shown = viewing ? S.keyOf(at.host ?? "", at.n ?? 1) : "";
  // 看着的就是这一行：留在现在的视图上
  const to = (row: S.TermRow) =>
    viewing && S.keyOf(row.host, row.number) === shown ? S.termPath(row.host, row.number, viewing) : S.rowPath(row);
  // 焦点在左栏时的键（同电脑版）：↑↓ 换一个，Enter、→ 进到里面，F2 给终端改名
  const keys = (event: KeyboardEvent) => {
    if (event.target !== event.currentTarget || event.ctrlKey || event.altKey || event.shiftKey || event.metaKey) return;
    const rows = hosts.flatMap((host) => host.terms);
    const index = rows.findIndex((row) => S.keyOf(row.host, row.number) === shown);
    const now = index >= 0 ? rows[index] : null;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      if (rows.length === 0) return;
      // 没选着的从第一个起，到头了停在头上
      const next = index < 0 ? 0 : Math.max(0, Math.min(rows.length - 1, index + (event.key === "ArrowDown" ? 1 : -1)));
      S.side.keep = true;
      go(to(rows[next]));
    } else if ((event.key === "Enter" || event.key === "ArrowRight") && now) {
      focusMain();
    } else if (event.key === "F2" && now?.term && S.isTerm(now)) {
      void S.renameTerm(now);
    } else return;
    event.preventDefault();
  };
  // 主机页、添加主机的表单：左栏缩到一半，分组栏叠在右边（同电脑版 `render_left`）；左栏收起时分组栏贴着窗口左边
  const view = S.hostsView.value;
  const layered = sshLayered(at);
  const docked = layered && sideHidden.value;
  // 分组栏出来、收回的那一下左栏宽度过渡；平时不过渡（拖分隔条时跟手）
  const [, redraw] = useState(0);
  const flip = useRef({ layered, at: 0 });
  if (flip.current.layered !== layered) flip.current = { layered, at: Date.now() };
  const sliding = Date.now() - flip.current.at < 400;
  useEffect(() => {
    if (!sliding) return;
    const timer = window.setTimeout(() => redraw((n) => n + 1), 420);
    return () => window.clearTimeout(timer);
  }, [layered]);
  return (
    <div class={`side sside ${layered ? "layered" : ""} ${docked ? "docked" : ""} ${sliding ? "sliding" : ""}`}>
      {!docked && (
        <div class="sleft">
          {/* 四个去处固定在顶上，下面打开着的单独滚（同电脑版 `render_side`） */}
          <div class="sfix">
            {nav(["hosts", "new", "edit"].includes(at.view), "squarePen", t("新建连接"), "/ssh")}
            {nav(at.view === "forwards", "arrowLR", t("端口转发"), "/ssh/forwards", layered ? undefined : forwardCount.value)}
            {nav(at.view === "snippets", "zap", t("快捷命令"), "/ssh/snippets")}
            {nav(at.view === "keys", "keyRound", t("密钥|列表"), "/ssh/keys")}
          </div>
          <div class="sbody slist" tabIndex={0} onKeyDown={keys} onMouseDown={() => (S.side.keep = false)}>
            {hosts.map((host) => (
              <div key={host.id}>
                {/* 主机一行：点了打开（同电脑版 `connect_host`），悬停时行尾盖上「+」 */}
                <div class="rr sh" title={[host.name, host.way.name].filter(Boolean).join(" · ")} onClick={() => S.connectHost(host.id)}>
                  <Chip color={host.color} size={16} way={host.way} />
                  <span class="nm">{host.name}</span>
                  {host.many && (
                    <span class="sadd">
                      <button
                        class="ib"
                        title={t("新建终端")}
                        onClick={(event) => {
                          event.stopPropagation();
                          S.newTerminal(host.id);
                        }}
                      >
                        <Icon name="plus" />
                      </button>
                    </span>
                  )}
                </div>
                {host.terms.map((row) => (
                  <div
                    key={row.number}
                    class={`sr ${S.keyOf(row.host, row.number) === shown ? "on" : ""}`}
                    style={{ paddingLeft: `${layered ? 22 : 36}px` }}
                    title={`${row.label} · ${host.name} · ${t(MARK_TIP[row.state])}`}
                    onClick={() => go(to(row))}
                    onContextMenu={(event) => menu(event, rowMenu(row, host.name))}
                  >
                    <Icon name={VIEW_ICON[row.view]} />
                    <span class="nm">{row.label}</span>
                    <span class="stail">
                      <i class={`sd ${DOT[row.state]}`} />
                    </span>
                    {/* 悬停时 × 换掉状态点（同电脑版） */}
                    <span class="sact">
                      <button
                        class="ib"
                        title={S.isTerm(row) ? t("结束终端") : t("关闭连接")}
                        onClick={(event) => {
                          event.stopPropagation();
                          void S.endRow(row, host.name);
                        }}
                      >
                        <Icon name="x" />
                      </button>
                    </span>
                  </div>
                ))}
              </div>
            ))}
          </div>
        </div>
      )}
      {layered && view && (
        <div class="sgcard">
          <GroupTree view={view} />
        </div>
      )}
    </div>
  );
}

/** 主机页、添加主机的表单有分组栏（同电脑版 `has_group_tree`：主机表读到了，有主机、分组或来源，或开着分组面板）。 */
export function sshLayered(at: SshRoute): boolean {
  const view = S.hostsView.value;
  return !narrow.value && ["hosts", "new", "edit"].includes(at.view) && !!view && (view.total > 0 || view.tree.length > 0 || view.sources.length > 0 || !!S.grouping.value);
}

/** 焦点到右边：显示着的终端，没有就是主机页的搜索框。 */
function focusMain(): void {
  S.side.keep = false;
  const target =
    document.querySelector<HTMLElement>(".spane .scell.on .xterm-helper-textarea") ??
    document.querySelector<HTMLElement>(".spane .xterm-helper-textarea") ??
    document.querySelector<HTMLElement>(".spane .sfp.on .sfl") ??
    document.querySelector<HTMLElement>(".spane .sfl") ??
    document.querySelector<HTMLElement>(".shbar .gfilter input");
  target?.focus();
}

/** F6、Shift+F6：焦点在左栏和右边（终端、搜索框）之间换。 */
function useFocusSwitch(): void {
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key !== "F6" || event.ctrlKey || event.altKey || event.metaKey) return;
      // 不交给终端（不然 shell 会收到这个键）
      event.preventDefault();
      event.stopPropagation();
      const side = document.querySelector<HTMLElement>(".sside .sbody");
      if (side && side.contains(document.activeElement)) focusMain();
      else side?.focus();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, []);
}

// ---------- 右边 ----------

export function SshPage(props: { at: SshRoute }) {
  const at = props.at;
  const round = generation.value;
  useFocusSwitch();
  // 存着密码的主机（表单的提示用）、端口转发的状态：连上一次读一次
  useEffect(() => {
    if (link.value.phase === "live") void S.loadSecrets();
  }, [round]);
  useEffect(() => {
    document.title = `${t("远程|标签")} · ${S.origin()}`;
  });
  switch (at.view) {
    case "new":
    case "edit":
      return <HostFormPage key={`${at.view}:${at.host ?? ""}:${at.group ?? ""}`} id={at.host} group={at.group} />;
    case "term":
    case "files":
    case "web": {
      const [host, n] = [at.host ?? "", at.n ?? 1];
      const key = S.keyOf(host, n);
      // 选的是并排着的一个：右边是并排的样子（同一个视图，换着看不重新接终端）
      if (at.view === "term" && S.splitting(key)) return <SplitView key="split" shown={key} />;
      // 默认是终端的主机，文件跟着终端走；别的文件、网页自己连
      if (at.view === "term" || (at.view === "files" && S.manyOf(host))) return <TermPane key={`${host}:${n}`} host={host} n={n} files={at.view === "files"} />;
      return <OpenPane key={`${host}:${at.view}`} host={host} n={n} view={at.view} />;
    }
    case "forwards":
      return <ForwardsPage />;
    case "snippets":
      return <SnippetsPage />;
    case "keys":
      return <KeysPage />;
    default:
      return <HostsPage />;
  }
}

// ---------- 主机页 ----------

function HostsPage() {
  const view = S.hostsView.value;
  const picked = S.picked.value;
  const grouping = S.grouping.value;
  const [porting, setPorting] = useState<"import" | "export" | null>(null);
  const searchBox = useRef<HTMLInputElement>(null);
  // 进主机页把焦点给搜索框（同电脑版；窄屏不弹键盘）
  useEffect(() => {
    if (!narrow.value && !S.side.keep) searchBox.current?.focus();
  }, [!!view]);
  useLacks(view?.sections.flatMap((section) => section.hosts.map((host) => host.way.missing)) ?? []);
  // 那台主机没连着：主机表读不到（同电脑版）
  if (!view) {
    if (link.value.phase === "live") return <div class="empty" />;
    return (
      <div class="snohost">
        <Icon name="unplug" class="big" />
        <p>{tf("{home} 未连接，无法读取主机列表。", { home: S.origin() })}</p>
        <button class="btn sm pri" onClick={() => reconnect(true)}>
          {t("重新连接")}
        </button>
      </div>
    );
  }
  // 选着的主机删了（别处删的）：不显示详情
  const all = view.sections.flatMap((section) => section.hosts);
  const shown = picked && S.headOf(picked) ? picked : null;
  const typed = S.search.value.trim();
  const searching = typed !== "";
  const ports = (
    <>
      <button class="btn port" onClick={() => setPorting("import")}>
        {t("导入…")}
      </button>
      {view.total > 0 && (
        <button class="btn port" onClick={() => setPorting("export")}>
          {t("导出…")}
        </button>
      )}
    </>
  );
  const add = () => {
    const scope = S.scope.value;
    const group = view.tree.some((row) => row.id === scope) ? scope : "";
    go(group ? `/ssh/new?group=${encodeURIComponent(group)}` : "/ssh/new");
  };
  const addButton = (
    <button class="btn pri" onClick={add}>
      <Icon name="plus" />
      {t("添加主机")}
    </button>
  );
  // 一台都没列出来时说的话：搜索框里是 `用户名@主机地址` 就提示能直接连（同电脑版 `unmatched`）
  const source = searching ? undefined : view.sources.find((one) => one.id === S.scope.value);
  const unmatched = view.direct
    ? tf("按 Enter 连接 {address}", { address: typed })
    : searching
      ? t("没有匹配的主机")
      : source
        ? listing(source)
          ? t("正在读取…")
          : t("未找到主机")
        : t("暂无主机");
  const search = (
    <label class="gfilter">
      <Icon name="search" />
      <input
        ref={searchBox}
        placeholder={t("搜索主机或输入 用户名@主机地址")}
        value={S.search.value}
        onInput={(event) => (S.search.value = event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") void S.searchEnter();
          if (event.key === "Escape") S.search.value = "";
        }}
      />
      {S.search.value && (
        <button class="gclear" title={t("清除")} onClick={() => ((S.search.value = ""), searchBox.current?.focus())}>
          <Icon name="x" />
        </button>
      )}
    </label>
  );
  const dialogs = (
    <>
      {porting === "import" && <ImportDialog onClose={() => setPorting(null)} />}
      {porting === "export" && (
        <ExportDialog
          group={view.tree.some((row) => row.id === S.scope.value) ? S.scope.value : ""}
          picked={S.picks.value.length > 0 ? S.picks.value : shown ? [shown] : []}
          onClose={() => setPorting(null)}
        />
      )}
      <SourceDialogs />
    </>
  );
  // 一台主机、一个分组都没有：中间一个大图标、一句话和导入、添加（同电脑版）
  if (view.total === 0 && view.tree.length === 0 && view.sources.length === 0 && !grouping && !narrow.value) {
    return (
      <div class="sspage col">
        <div class="shbar">{search}</div>
        {searching ? (
          <div class="snone">{unmatched}</div>
        ) : (
          <div class="snohost">
            <Icon name="server" class="big" />
            <b>{t("暂无主机")}</b>
            <p>{tf("主机保存在 {home}，由它发起连接。", { home: S.origin() })}</p>
            <div class="sbtns">
              {ports}
              {addButton}
            </div>
          </div>
        )}
        {dialogs}
      </div>
    );
  }
  const card = (host: S.HostCard) => (
    <Card key={host.id} host={host} on={!grouping && (S.picks.value.length >= 2 ? S.picks.value.includes(host.id) : host.id === shown)} />
  );
  const cards = all.length === 0 && !narrow.value ? null : (
    <>
      {view.sections.map((section) =>
        // 「最近」、选中的来源没有段头（标题是空的），按列出的顺序排（同电脑版）
        section.title === "" ? (
          <div key={section.source || "recent"} class="cards top">
            {section.hosts.map(card)}
          </div>
        ) : (
          <div key={`${section.source}:${section.group}:${section.title}`}>
            <SectionHead view={view} section={section} />
            <div class="cards">{section.hosts.map(card)}</div>
          </div>
        ),
      )}
    </>
  );
  return (
    <div class="sspage col">
      {/* 搜索栏一整行，详情面板从下一行起（同电脑版） */}
      <div class="shbar">
        {search}
        <span class="sp" />
        <SyncButton />
        {!narrow.value && ports}
        {narrow.value && (
          <button
            class="ib"
            title={t("更多")}
            onClick={(event) =>
              menu(event.currentTarget, [
                { text: t("导入…"), icon: "dl", run: () => setPorting("import") },
                ...(view.total > 0 ? [{ text: t("导出…"), icon: "up", run: () => setPorting("export") }] : []),
              ])
            }
          >
            <Icon name="more" />
          </button>
        )}
        {!narrow.value && addButton}
      </div>
      <div class="sspage">
        <HostGhost />
        <div class="shosts">
          {!narrow.value && <ListHead view={view} count={all.length} searching={searching} />}
          <div class="slist">
            {narrow.value && <NarrowOpen />}
            {source && <SourceTrouble source={source} />}
            {cards}
            {all.length === 0 && <div class="snone">{unmatched}</div>}
          </div>
          {narrow.value && (
            <div class="sfoot">
              <button class="btn" onClick={() => go("/ssh/forwards")}>
                <Icon name="fwd" />
                {t("端口转发")}
              </button>
              <button class="btn" onClick={() => go("/ssh/snippets")}>
                <Icon name="cmd2" />
                {t("快捷命令")}
              </button>
              <button class="btn" onClick={() => go("/ssh/keys")}>
                <Icon name="key" />
                {t("密钥|列表")}
              </button>
              <button class="btn pri" onClick={add}>
                <Icon name="plus" />
                {t("添加")}
              </button>
            </div>
          )}
        </div>
        {!narrow.value && grouping && <GroupPanel key={`${grouping.id}:${grouping.parent}`} at={grouping} />}
        {!narrow.value && !grouping && S.picks.value.length >= 2 && <PicksPanel />}
        {!narrow.value && !grouping && S.picks.value.length < 2 && shown && <HostDetail id={shown} />}
      </div>
      {dialogs}
    </div>
  );
}

/** 一段的标题（同电脑版 `section_head`）：色块、路径、几台，悬停出「编辑分组」；来源的一段写「自动列出」（窄屏没有左边
 * 的树，更新、设置也在这里）。 */
function SectionHead(props: { view: S.HostsView; section: S.Section }) {
  const { view, section } = props;
  const group = view.tree.find((row) => row.id === section.group);
  const source = view.sources.find((one) => one.id === section.source);
  return (
    <div class="sseg">
      <i class="hm" style={{ background: group?.color || "var(--dim)" }} />
      <b title={section.title}>{section.title}</b>
      <span class="n">{section.hosts.length}</span>
      {group && (
        <button
          class="ib"
          title={t("编辑分组")}
          onClick={() => {
            S.picked.value = null;
            S.grouping.value = { id: group.id, parent: "" };
          }}
        >
          <Icon name="pen" />
        </button>
      )}
      {source && <span class="rauto">{t("自动列出")}</span>}
      {source && narrow.value && (
        <>
          <span class="sp" />
          <SourceTools source={source} />
        </>
      )}
    </div>
  );
}

/** 列表顶上一行（同电脑版 `render_list_head`）：选中的是什么（分组写完整路径）、几台；选中分组时有
 * 「新建子分组」「编辑分组」，选中来源时有什么时候更新的、「立即更新」「来源设置」。 */
function ListHead(props: { view: S.HostsView; count: number; searching: boolean }) {
  const { view } = props;
  const scope = S.scope.value;
  const at = view.tree.findIndex((row) => row.id === scope);
  const group = at >= 0 ? view.tree[at] : undefined;
  // 分组的完整路径、上级：树是按先后展开的，往前找深度少一层的
  const chain: S.TreeRow[] = [];
  for (let index = at, depth = group?.depth ?? -1; index >= 0 && depth >= 0; index--) {
    if (view.tree[index].depth === depth) {
      chain.unshift(view.tree[index]);
      depth--;
    }
  }
  const parent = chain.length > 1 ? chain[chain.length - 2].id : "";
  const source = props.searching ? undefined : view.sources.find((one) => one.id === scope);
  if (source) {
    return (
      <div class="slhead">
        <b>{source.name}</b>
        <span class="n">{tf("{n} 台", { n: props.count })}</span>
        <span class="rauto">{t("自动列出，不可修改")}</span>
        <span class="sp" />
        <SourceTools key={source.id} source={source} />
      </div>
    );
  }
  const title = props.searching
    ? t("搜索结果")
    : scope === "recent"
      ? t("最近")
      : scope === "loose"
        ? t("未分组")
        : group
          ? chain.map((row) => row.name).join(" › ")
          : t("全部主机");
  return (
    <div class="slhead">
      <b>{title}</b>
      {(props.searching || scope !== "recent") && <span class="n">{tf("{n} 台", { n: props.count })}</span>}
      {!props.searching && group && (
        <>
          <span class="sp" />
          <button class="btn sm" onClick={() => (S.grouping.value = { id: "", parent: group.id })}>
            <Icon name="folderPlus" />
            {t("新建子分组")}
          </button>
          <button class="btn sm" onClick={() => (S.grouping.value = { id: group.id, parent })}>
            <Icon name="pen" />
            {t("编辑分组")}
          </button>
        </>
      )}
    </div>
  );
}

/** 窄屏上主机页顶上：打开着的。 */
function NarrowOpen() {
  const rows = S.termHosts.value.flatMap((host) => host.terms.map((row) => ({ row, host })));
  if (rows.length === 0) return null;
  return (
    <>
      <div class="sseg">{t("打开的主机")}</div>
      <div class="nterms">
        {rows.map(({ row, host }) => (
          <button key={`${row.host}:${row.number}`} class="sl2" onClick={() => go(S.rowPath(row))}>
            <i class="cb" style={{ background: host.color || "var(--dim)" }} />
            <span class="nm">
              {host.name} · {row.label}
            </span>
            <i class={`sd ${DOT[row.state]}`} />
          </button>
        ))}
      </div>
    </>
  );
}

/** 主机 `id` 打开着的几个。 */
function openRows(id: string): S.TermRow[] {
  return S.termHosts.value.find((one) => one.id === id)?.terms ?? [];
}

/** 「连接」；已经打开着的是「打开终端」「打开」。 */
function openText(id: string): string {
  if (openRows(id).length === 0) return t("连接");
  return S.opensTerm(id) ? t("打开终端") : t("打开");
}

/** 「移除主机…」。 */
const removal = (id: string): MenuEntry[] => [{ sep: true }, { text: t("移除主机…"), icon: "trash", danger: true, run: () => void S.removeHost(id) }];

/** 主机的菜单（卡片右键）；`brief` 是详情的「更多」，只放底下按钮没有的（同电脑版）。自动列出的只能另存一份；缺插件的
 * 打不开表单，只能改分组、名称。 */
function hostMenu(id: string, brief = false): MenuEntry[] {
  const head = S.headOf(id);
  if (!head) return [];
  const { way, own } = head;
  if (way.missing && own) {
    const now = S.storedHosts().find((one) => one.id === id)?.group ?? "";
    return [
      { text: t("移动到分组"), children: groupItems(S.formView("", "")?.groups ?? [], now, (group) => void S.moveHost(id, group)) },
      { text: t("重命名…"), run: () => void S.renameHost(id) },
      ...removal(id),
    ];
  }
  const items: MenuEntry[] = [];
  if (!way.missing && !way.refuse) {
    if (!brief) items.push({ text: openText(id), icon: VIEW_ICON[S.firstView(way)], run: () => S.connectHost(id) });
    if (S.opensTerm(id)) items.push({ text: t("新建终端"), icon: "plus", run: () => S.newTerminal(id) });
  }
  if (!own) return brief ? items : [...items, { text: t("另存为我的主机…"), icon: "copy", run: () => keepAs(id) }];
  if (!brief) items.push({ text: t("编辑…"), icon: "pen", run: () => go(`/ssh/edit/${encodeURIComponent(id)}`) });
  return [...items, { text: t("复制主机"), icon: "copy", run: () => void S.duplicateHost(id) }, ...removal(id)];
}

/** 双击按第一下点的那张认：第一下点了详情面板出来、卡片挪了位置，第二下可能落在别的卡片上（同电脑版 `armed`）。 */
let armed: { id: string; at: number } | null = null;

function Card(props: { host: S.HostCard; on: boolean }) {
  const { host } = props;
  const { way } = host;
  // 打开着几个（同电脑版：连着、连不上的都算）
  const rows = openRows(host.id);
  const lack = way.missing ? S.lackOf(way) : null;
  // 地址 · 连接方式（SSH 不写），缺插件的写需要插件，来源说没开着的写离线
  const line = [host.address, lack ? lack.text && <b class="rneed">{lack.text}</b> : way.name, host.off ? t("离线") : ""].filter(Boolean);
  const lineTip = [host.address, lack?.text ?? way.name, host.off ? t("离线") : ""].filter(Boolean).join(" · ");
  // 窄屏上点一下就连；宽屏上点一下看详情，双击连接；按住 Ctrl 点是多选
  const click = (event: MouseEvent) => {
    if (narrow.value) return S.connectHost(host.id);
    if (event.ctrlKey || event.metaKey) return S.togglePick(host.id);
    armed = { id: host.id, at: Date.now() };
    S.picks.value = [];
    S.grouping.value = null;
    S.picked.value = host.id;
  };
  const twice = () => {
    const id = armed && Date.now() - armed.at < 600 ? armed.id : host.id;
    armed = null;
    const at = S.headOf(id)?.way;
    if (at && !at.missing && !at.refuse) S.connectHost(id);
  };
  return (
    <div
      class={`hc ${props.on ? "on" : ""} ${host.off ? "roff" : ""}`}
      draggable={!host.source}
      onDragStart={(event) => {
        event.dataTransfer?.setData("text/x-kuai-host", host.id);
        // 拖影自己画（浏览器的拖影改不了字）：停在分组上写「移到 …」（同电脑版 `DraggedHost`）
        event.dataTransfer?.setDragImage(BLANK, 0, 0);
        dragHost.value = { name: host.name, color: host.color, way, x: event.clientX, y: event.clientY };
      }}
      onDragEnd={() => {
        dragHost.value = null;
        dropName.value = null;
      }}
      onClick={click}
      onDblClick={twice}
      onContextMenu={(event) => menu(event, hostMenu(host.id))}
    >
      <Chip color={host.color} way={way} />
      <span class="t">
        <span class="tl">
          <b title={host.name}>{host.name}</b>
          {host.route && <RouteTag text={host.route} pinned={host.pinned} tip={host.tip} />}
        </span>
        <span class="ad" title={lineTip}>
          {line.map((one, at) => (
            <Fragment key={at}>
              {at > 0 && " · "}
              {one}
            </Fragment>
          ))}
        </span>
      </span>
      {/* 按钮平时不显示也占着位置：圆点才贴着卡片右边（同电脑版） */}
      <span class="go">
        {(lack ? lack.action : !way.refuse) && (
          <button
            class="btn sm"
            onClick={(event) => {
              event.stopPropagation();
              S.connectHost(host.id);
            }}
          >
            {lack ? lack.button : rows.length > 0 ? t("打开") : t("连接")}
          </button>
        )}
      </span>
      {rows.length > 0 && !lack && <OpenDot id={host.id} rows={rows} />}
    </div>
  );
}

/** 打开着的主机的状态点：默认是终端的写有几个，别的照它现在的状态。 */
function OpenDot(props: { id: string; rows: S.TermRow[] }) {
  const { id, rows } = props;
  if (S.opensTerm(id)) return <i class="sd" title={tf("{n} 个终端", { n: rows.length })} />;
  return <i class={`sd ${DOT[rows[0].state]}`} title={t(MARK_TIP[rows[0].state])} />;
}

/** 卡片上名称旁的路径小牌（同电脑版 `route::tag`）：经由哪台或固定的路径，悬停看全程。 */
function RouteTag(props: { text: string; pinned: boolean; tip: string }) {
  return (
    <span class="rtag" title={props.tip || undefined}>
      <Icon name={props.pinned ? "pin" : "route"} />
      <span>{props.text}</span>
    </span>
  );
}

/** 拖着的主机：名字、颜色、鼠标在哪 */
const dragHost = signal<{ name: string; color: string; way: S.HostWay; x: number; y: number } | null>(null);
/** 拖到了哪个分组上（拖影上写「移到 …」） */
const dropName = signal<string | null>(null);
const BLANK = new Image();
BLANK.src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

// 拖着主机时拖影跟着鼠标
window.addEventListener(
  "dragover",
  (event) => {
    const now = dragHost.value;
    if (now && (now.x !== event.clientX || now.y !== event.clientY)) dragHost.value = { ...now, x: event.clientX, y: event.clientY };
  },
  true,
);

/** 拖着的主机卡片（同电脑版 `DraggedHost`）：主机块、名字，停在分组上多一句「移到 …」。 */
function HostGhost() {
  const now = dragHost.value;
  if (!now || (now.x === 0 && now.y === 0)) return null;
  return (
    <div class="hghost" style={{ left: `${now.x + 8}px`, top: `${now.y + 12}px` }}>
      <Chip color={now.color} size={20} way={now.way} />
      <b>{now.name}</b>
      {dropName.value !== null && <span>{tf("移到 {group}", { group: dropName.value })}</span>}
    </div>
  );
}

/** 左边的分组树（同电脑版 `render_tree`）：全部、最近、各分组、未分组，最后是自动列出主机的各个来源。主机拖到分组上是
 * 移过去。 */
function GroupTree(props: { view: S.HostsView }) {
  const { view } = props;
  // 搜索时不标选中的（同电脑版）
  const scope = S.search.value.trim() !== "" ? null : S.scope.value;
  const [over, setOver] = useState<string | null>(null);
  const drop = (group: string, name: string) => ({
    onDragOver: (event: DragEvent) => {
      if (!event.dataTransfer?.types.includes("text/x-kuai-host")) return;
      event.preventDefault();
      setOver(group);
      dropName.value = name;
    },
    onDragLeave: () => {
      setOver(null);
      dropName.value = null;
    },
    onDrop: (event: DragEvent) => {
      event.preventDefault();
      setOver(null);
      dragHost.value = null;
      dropName.value = null;
      const id = event.dataTransfer?.getData("text/x-kuai-host");
      if (id) void S.moveHost(id, group);
    },
  });
  // 点了：搜索框清空、各级上级展开；添加、编辑主机的表单开着时回到主机页（同电脑版 `select_node`）
  const pick = (id: string) => {
    S.selectNode(id);
    if (/^\/ssh\/(new|edit)/.test(location.pathname.replace(/^\/h\/[^/]+/, ""))) go("/ssh");
  };
  // 收起的分组下面的不列
  let hideBelow: number | null = null;
  const rows = view.tree.filter((row) => {
    if (hideBelow !== null && row.depth > hideBelow) return false;
    hideBelow = row.parent && S.folded.value.includes(row.id) ? row.depth : null;
    return true;
  });
  const top = (id: string, icon: string, text: string, count?: number) => (
    <button class={`tr ${scope === id ? "on" : ""}`} onClick={() => pick(id)}>
      <span class="tfold" />
      <Icon name={icon} class="sgf top" />
      <span class="nm">{text}</span>
      {count !== undefined && <span class="n">{count}</span>}
    </button>
  );
  return (
    <div class="sgrp">
      {top("all", "server", t("全部主机"), view.total)}
      {top("recent", "clock", t("最近"))}
      <div class="gh2">
        {t("分组|复数")}
        <button
          class="ib"
          title={t("新建分组")}
          onClick={() => {
            S.picked.value = null;
            S.grouping.value = { id: "", parent: "" };
          }}
        >
          <Icon name="folderPlus" />
        </button>
      </div>
      {rows.map((row) => (
        <div
          key={row.id}
          role="button"
          class={`tr ${scope === row.id ? "on" : ""} ${over === row.id ? "dropon" : ""}`}
          style={{ paddingLeft: `${6 + row.depth * 16}px` }}
          onClick={() => pick(row.id)}
          onContextMenu={(event) => menu(event, groupMenu(row.id))}
          {...drop(row.id, row.name)}
        >
          <span
            class="tfold"
            onClick={
              row.parent
                ? (event) => {
                    event.stopPropagation();
                    S.toggleFold(row.id);
                  }
                : undefined
            }
          >
            {row.parent && <Icon name={S.folded.value.includes(row.id) ? "right" : "down"} />}
          </span>
          <Icon name="folder" class="sgf" style={{ color: row.color }} />
          <span class="nm">{row.name}</span>
          <span class="n">{row.count}</span>
          {/* 悬停时盖在行尾：新建子分组、更多（同电脑版） */}
          <span class="tacts">
            <button
              class="ib"
              title={t("新建子分组")}
              onClick={(event) => {
                event.stopPropagation();
                S.picked.value = null;
                S.grouping.value = { id: "", parent: row.id };
              }}
            >
              <Icon name="plus" />
            </button>
            <button
              class="ib"
              title={t("更多")}
              onClick={(event) => {
                event.stopPropagation();
                menu(event.currentTarget as HTMLElement, groupMenu(row.id));
              }}
            >
              <Icon name="more" />
            </button>
          </span>
        </div>
      ))}
      {/* 「未分组」一直在：主机拖到上面是移出分组 */}
      <div role="button" class={`tr ${scope === "loose" ? "on" : ""} ${over === "" ? "dropon" : ""}`} onClick={() => pick("loose")} {...drop("", t("未分组"))}>
        <span class="tfold" />
        <Icon name="folder" class="sgf" />
        <span class="nm">{t("未分组")}</span>
        <span class="n">{view.loose}</span>
      </div>
      {view.sources.length > 0 && <div class="gh2">{t("自动列出")}</div>}
      {view.sources.map((one) => (
        <button key={one.id} class={`tr ${scope === one.id ? "on" : ""}`} onClick={() => pick(one.id)}>
          <span class="tfold" />
          <span class="sgf top">
            <PluginMark svg={one.icon} />
          </span>
          <span class="nm">{one.name}</span>
          {listing(one) ? (
            <i class="spin sm" />
          ) : one.error ? (
            <span class="rwarn" title={tf("更新失败：{err}", { err: one.error })}>
              <Icon name="triangleAlert" />
            </span>
          ) : (
            <span class="n">{one.count}</span>
          )}
        </button>
      ))}
    </div>
  );
}

function groupMenu(id: string): MenuEntry[] {
  return [
    { text: t("打开"), run: () => S.selectNode(id) },
    {
      text: t("新建子分组"),
      run: () => {
        S.picked.value = null;
        S.grouping.value = { id: "", parent: id };
      },
    },
    {
      text: t("编辑分组"),
      run: () => {
        S.picked.value = null;
        S.grouping.value = { id, parent: "" };
      },
    },
    { sep: true },
    { text: t("删除分组…"), danger: true, run: () => void S.removeGroup(id) },
  ];
}

/** 详情里存着的密码：点「显示」才向主机读，「复制」不用先显示（同电脑版 `secret_row`）。 */
function SecretText(props: { host: string; field: string; hidden: string }) {
  const [text, setText] = useState<string | null>(null);
  const [why, setWhy] = useState("");
  const [busy, setBusy] = useState(false);
  // 换了密码的：显示着的不再作数
  const stored = S.secretsTurn.value;
  useEffect(() => setText(null), [stored]);
  const read = async (then: (text: string) => void) => {
    setBusy(true);
    setWhy("");
    try {
      then(await S.showSecret(props.host, props.field));
    } catch (err) {
      setText(null);
      setWhy(reason(err));
    }
    setBusy(false);
  };
  return (
    <div class="v ssec">
      {why ? <span class="err">{why}</span> : <span class={text === null ? undefined : "mono"}>{text ?? props.hidden}</span>}
      <button class="ib" title={text === null ? t("显示") : t("隐藏|按钮")} disabled={busy} onClick={() => (text === null ? void read(setText) : setText(null))}>
        {busy ? <i class="spin sm" /> : <Icon name={text === null ? "eye" : "eyeOff"} />}
      </button>
      <button class="ib" title={t("复制")} disabled={busy} onClick={() => (text === null ? void read((got) => void copyText(got)) : void copyText(text))}>
        <Icon name="copy" />
      </button>
    </div>
  );
}

function HostDetail(props: { id: string }) {
  void tick.value;
  const detail = S.detail(props.id);
  useLacks([detail?.way.missing ?? ""]);
  if (!detail) return null;
  const { id, way } = detail;
  const own = !detail.source;
  // 打开着几个（同电脑版：连着、连不上的都算）
  const rows = openRows(id);
  const lack = way.missing ? S.lackOf(way) : null;
  const state = rows.length === 0 ? t("未连接") : S.opensTerm(id) ? tf("{n} 个终端", { n: rows.length }) : t(MARK_TIP[rows[0].state]);
  const more = hostMenu(id, true);
  return (
    <div class="sdet">
      <div class="sdh">
        <Chip color={detail.color} size={30} way={way} />
        <div class="t">
          <b title={detail.name}>{detail.name}</b>
          {lack?.text ? (
            <span class="stt rneed" title={lack.text}>
              {lack.text}
            </span>
          ) : (
            <span class="stt">
              <i class={`sd ${rows.length === 0 ? "off" : S.opensTerm(id) ? "" : DOT[rows[0].state]}`} />
              {state}
            </span>
          )}
        </div>
        {more.length > 0 && (
          <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, more)}>
            <Icon name="more" />
          </button>
        )}
        <button class="ib" title={t("关闭")} onClick={() => (S.picked.value = null)}>
          <Icon name="x" />
        </button>
      </div>
      <div class="dbody">
        {detail.rows.map(({ name, value, from, secret }) => (
          <div key={name} class="skv">
            <span>{name}</span>
            {secret !== null ? (
              <SecretText key={`${id}/${secret}`} host={id} field={secret} hidden={value} />
            ) : (
              <div class="v">
                <span>{value}</span>
                {from && <em>{tf("来自 {group}", { group: from })}</em>}
              </div>
            )}
          </div>
        ))}
        {/* 连接路径（同电脑版 `render_route_section`）：上面一条线，选自动、直连还是经哪台，下面是要经过的几台。自动列出的
            不能固定，插件连的由插件自己连 */}
        {!way.id && detail.stops.length > 0 && (
          <div class="sroute">
            <div class="srh">
              <span>{t("连接路径")}</span>
              {detail.routes.length > 0 && <RoutePicker choices={detail.routes} now={detail.route} onPick={(value) => void S.pinRoute(id, value)} />}
            </div>
            <RouteChain stops={detail.stops} via={detail.via} />
          </div>
        )}
        {!way.id && rows.length > 0 && <HostLoad key={id} host={id} />}
        {!way.id && own && <HostForwards host={id} />}
        {way.refuse && <p class="snote">{way.refuse}</p>}
      </div>
      <div class="bs col">
        {lack
          ? lack.action && (
              <button class="btn pri" onClick={() => void S.mend(way)}>
                {lack.button}
              </button>
            )
          : !way.refuse && (
              <button class="btn pri" onClick={() => S.connectHost(id)}>
                {openText(id)}
              </button>
            )}
        {!lack && own && (
          <button class="btn" onClick={() => go(`/ssh/edit/${encodeURIComponent(id)}`)}>
            {t("编辑…")}
          </button>
        )}
        {!own && (
          <button class="btn" onClick={() => keepAs(id)}>
            {t("另存为我的主机…")}
          </button>
        )}
      </div>
    </div>
  );
}

/** 新建、改分组：主机页右边的面板（同电脑版 `render_group_form`）：名称、颜色、上级分组，「默认值」下面用户名、密钥、跳板机、
 * 连接路径；底下「保存」占一行，「取消」「删除分组…」另一行。 */
function GroupPanel(props: { at: { id: string; parent: string } }) {
  const view = useMemo(() => S.groupView(props.at.id, props.at.parent), [props.at.id, props.at.parent]);
  const [form, setForm] = useState<S.GroupForm | null>(view?.form ?? null);
  // 自己选过颜色；没选的跟着上级变（同电脑版 `own_color`）
  const [own, setOwn] = useState(view?.own ?? false);
  // 留空沿用上级的说法，跟着选的上级变
  const [hints, setHints] = useState<S.GroupHints | null>(view?.hints ?? null);
  if (!view || !form || !hints) return null;
  const set = (patch: Partial<S.GroupForm>) => setForm({ ...form, ...patch });
  const editing = form.id !== "";
  const color = own ? form.color : hints.color || form.color;
  const close = () => (S.grouping.value = null);
  const save = async () => {
    if (await S.saveGroup({ ...form, color: own ? form.color : "" })) close();
  };
  const field = (label: string, body: ComponentChildren) => (
    <div class="lab">
      {label}
      {body}
    </div>
  );
  const parentName = view.parents.find((one) => one.id === form.parent)?.path ?? t("无（顶层）");
  const keyName = view.keys.find((one) => one.id === form.key)?.name ?? hints.key;
  const jumpName = view.jumps.find((one) => one.id === form.jump)?.name ?? hints.jump;
  const routes = S.groupRoutes(form.parent, form.route);
  const routeName = routes.find((one) => (one.value ?? "") === form.route)?.name ?? t("自动");
  return (
    <div class="sdet sgform">
      <div class="sdh">
        <div class="t">
          <b>{editing ? t("编辑分组") : t("新建分组")}</b>
        </div>
        <button class="ib" title={t("关闭")} onClick={close}>
          <Icon name="x" />
        </button>
      </div>
      <div class="dbody">
        {field(
          t("名称"),
          <input
            class="field"
            ref={autofocus}
            placeholder={t("例如「生产」")}
            value={form.name}
            onInput={(event) => set({ name: event.currentTarget.value })}
            onKeyDown={(event) => event.key === "Enter" && void save()}
          />,
        )}
        <div class="lab" role="group" aria-label={t("颜色")}>
          {t("颜色")}
          <span class="swatch">
            {view.colors.map((one) => (
              <button
                key={one}
                class={color === one ? "on" : ""}
                title={one}
                onClick={() => {
                  setOwn(true);
                  set({ color: one });
                }}
              >
                <i style={{ background: one }} />
              </button>
            ))}
          </span>
        </div>
        {field(
          t("上级分组"),
          // 不能选它自己和它下面的（核心已去掉）；按层级缩进
          <Pick
            text={parentName}
            size={{ min: 260, max: 360 }}
            items={() => {
              const pick = (parent: string) => () => {
                set({ parent });
                setHints(S.groupView(form.id, parent)?.hints ?? hints);
              };
              return [
                { text: t("无（顶层）"), on: form.parent === "", run: pick("") },
                ...(view.parents.length > 0 ? [{ sep: true } as MenuEntry] : []),
                ...view.parents.map(
                  (one): MenuEntry => ({ text: one.name, lead: <span style={{ width: `${one.depth * 16}px`, flex: "none" }} />, on: form.parent === one.id, run: pick(one.id) }),
                ),
              ];
            }}
          />,
        )}
        <div class="sgdef">
          {t("默认值")}
          {editing && <span>{tf("{n} 台主机", { n: view.count })}</span>}
        </div>
        {field(
          t("用户名"),
          <input class="field" placeholder={hints.user} value={form.user} onInput={(event) => set({ user: event.currentTarget.value })} />,
        )}
        {field(
          t("密钥"),
          <Pick
            text={keyName}
            size={{ min: 260 }}
            items={() => [
              { text: hints.key, on: form.key === "", run: () => set({ key: "" }) },
              ...(view.keys.length > 0 ? [{ sep: true } as MenuEntry] : []),
              ...view.keys.map((one): MenuEntry => ({ text: one.name, on: form.key === one.id, run: () => set({ key: one.id }) })),
            ]}
          />,
        )}
        {field(
          t("跳板机"),
          <Pick
            text={jumpName}
            size={{ min: 260 }}
            items={() => [
              { text: hints.jump, on: form.jump === "", run: () => set({ jump: "" }) },
              ...(view.jumps.length > 0 ? [{ sep: true } as MenuEntry] : []),
              ...view.jumps.map((one): MenuEntry => ({ text: one.name, on: form.jump === one.id, run: () => set({ jump: one.id }) })),
            ]}
          />,
        )}
        {field(
          t("连接路径"),
          <Pick
            text={routeName}
            size={{ min: 240, max: 360 }}
            items={() => {
              const items: MenuEntry[] = [];
              routes.forEach((choice, at) => {
                if (at > 0 && choice.value === "direct") items.push({ sep: true });
                items.push({ text: choice.name, desc: choice.sub || undefined, on: (choice.value ?? "") === form.route, run: () => set({ route: choice.value ?? "" }) });
              });
              return items;
            }}
          />,
        )}
        <small class="snote">{t("留空沿用上级；主机留空沿用所在分组。")}</small>
      </div>
      <div class="bs">
        <button class="btn pri" disabled={!form.name.trim()} onClick={() => void save()}>
          {editing ? t("保存") : t("创建")}
        </button>
        <div class="bsrow">
          <button class="btn" onClick={close}>
            {t("取消")}
          </button>
          {editing && (
            <button class="btn dg" onClick={() => void S.removeGroup(form.id)}>
              {t("删除分组…")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

// ---------- 终端 ----------

function TermPane(props: { host: string; n: number; files: boolean }) {
  const { host, n, files } = props;
  const key = S.keyOf(host, n);
  const page = S.termPage(key);
  const pending = S.opening.value[key];
  const brief = useRef<S.Brief | null>(null);
  const [since, setSince] = useState<number | undefined>(undefined);
  // 文件拖到终端上：传到终端所在的目录
  const drop = useTermDrop(host, page?.term ?? "", page?.state === "connected");
  // 列表里有了：不再算正在开
  useEffect(() => {
    if (page?.term) S.opened(key);
  }, [page?.term]);
  // 一开始就是结束的（不是在这里看着结束的）：只看，免得 kuaid 看过就不留
  const watch = useMemo(() => page != null && !["connected", "connecting"].includes(page.state), [page?.term]);
  if (!page) return <Unlisted host={host} n={n} pending={pending} />;
  const row: S.TermRow = {
    term: page.term,
    host,
    number: n,
    view: "terminal",
    label: page.label,
    named: page.named,
    state: page.state,
    reason: page.reason,
    record: page.record,
  };
  const head = (buttons?: ComponentChildren) => <TermHead page={page} row={row} files={files} buttons={buttons} />;
  if (files) {
    return (
      <div class="spane">
        {head()}
        <SshFiles host={host} term={page.state === "connected" ? page.term : ""} />
      </div>
    );
  }
  const exit = (ended: Exit) => {
    const name = page.named ? page.label : "";
    if (S.streamEnded(key, page.term, name, brief.current, ended)) S.leave(row);
  };
  return (
    <div class="spane" {...drop.handlers}>
      <TermView
        key={page.term}
        id={page.term}
        watch={watch}
        quiet={S.side.keep}
        ssh
        head={head}
        onSsh={(next) => {
          brief.current = next;
          const at = (next as S.Brief).since;
          if (at && at !== since) setSince(at);
        }}
        onExit={exit}
        side={
          page.state === "connected" && (narrow.value ? S.detailDrawer.value : S.showDetail.value) ? (
            <OpenDetail host={host} since={since} onEnd={() => void (S.manyOf(host) ? S.endTerm(row, page.name) : S.closeRow(row))} />
          ) : undefined
        }
      >
        <Cover page={page} row={row} />
        {drop.tip}
      </TermView>
      <Queue host={host} />
    </div>
  );
}

/** 列表里还没有这个终端：正在开、没开成；都不是的已经结束了。 */
function Unlisted(props: { host: string; n: number; pending: string | null | undefined }) {
  const { host, n, pending } = props;
  void tick.value;
  const head = S.headOf(host);
  const again = () => void S.reconnect({ term: "", host, number: n });
  if (!head || (pending === undefined && link.value.phase !== "live")) return <Gone text={core()?.has_store() ? t("终端已结束") : ""} />;
  const { way, name } = head;
  const many = S.manyOf(host);
  const lacking = Boolean(way.missing || way.refuse);
  if (pending === undefined && !lacking) {
    return (
      <Gone text={t("终端已结束")}>
        <button class="btn sm" onClick={again}>
          {t("重新连接")}
        </button>
      </Gone>
    );
  }
  const row: S.TermRow = { term: "", host, number: n, view: "terminal", label: "", named: false, state: "failed", reason: "" };
  return (
    <div class="spane">
      <PaneHead
        host={host}
        n={n}
        view="terminal"
        name={name}
        label={many ? tf("终端 {n}", { n }) : way.name}
        address={head.address}
        color={head.color}
        way={way}
        flip={!many}
        detail={false}
        more={() => rowMenu(row, name)}
      />
      <div class="termwrap">
        {lacking ? (
          <LackCover name={name} way={way} />
        ) : (
          <div class="scover">
            {pending == null ? (
              <div class="in">
                <h3>
                  <i class="spin" />
                  {tf("正在连接 {name}…", { name })}
                </h3>
                <button class="btn" onClick={() => S.cancelOpening(S.keyOf(host, n), many ? undefined : S.termPath(host, 1, S.firstView(way)))}>
                  {t("取消")}
                </button>
              </div>
            ) : (
              <div class="in">
                <h3>
                  <i class="sd bad" />
                  {tf("无法连接 {host}", { host: name })}
                </h3>
                <p class="why">{pending}</p>
                <div class="bs">
                  <button class="btn pri" onClick={again}>
                    {t("重试")}
                  </button>
                  {head.own && (
                    <button class="btn" onClick={() => go(`/ssh/edit/${encodeURIComponent(host)}`)}>
                      {t("编辑…")}
                    </button>
                  )}
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

/** 终端顶栏：主机 / 终端、地址、经过哪几台；换到文件、网页；并排、快捷命令和终端自己的按钮；更多。 */
function TermHead(props: { page: S.TermPage; row: S.TermRow; files: boolean; buttons?: ComponentChildren }) {
  const { page, row, files } = props;
  const many = S.manyOf(row.host);
  // 连着的时候经别的主机、跳板机的写出经过的几台（同电脑版 `render_path_chip`）
  const chain = page.path ? [S.origin(), ...page.path.split(" › "), page.name].join(" → ") : "";
  return (
    <PaneHead
      host={row.host}
      n={row.number}
      view={files ? "files" : "terminal"}
      name={page.name}
      label={many ? page.label : page.way.name}
      address={page.address}
      color={S.headOf(row.host)?.color ?? ""}
      way={page.way}
      // 没连上的时候不给换（已经在看文件的留着；默认不是终端的，别的视图自己连着）
      flip={files || page.state === "connected" || !many}
      via={
        page.path && page.state === "connected" && !narrow.value ? (
          <span class="via" title={tf("经由 {path}", { path: chain })}>
            <Icon name="route" />
            <span>{page.path}</span>
          </span>
        ) : undefined
      }
      mark={
        page.record ? (
          // 点一下停（同电脑版）
          <button class="srec" title={tf("停止记录：{path}", { path: page.record })} onClick={() => void S.toggleRecord(row)}>
            <i />
            {t("正在记录…")}
          </button>
        ) : undefined
      }
      tools={
        !files && (
          <>
            {many && <SplitButton shown={S.keyOf(row.host, row.number)} />}
            {page.state === "connected" && <SnippetMenu terms={[page.term]} />}
          </>
        )
      }
      detail={!files}
      own={props.buttons}
      more={() => rowMenu(row, page.name)}
    />
  );
}

/** 盖在终端上的：连接中、连不上（连接图），断开（底下一条）。 */
export function Cover(props: { page: S.TermPage; row: S.TermRow }) {
  const { page, row } = props;
  const { way } = page;
  useLacks([way.missing]);
  const lack = way.missing ? S.lackOf(way) : null;
  switch (page.state) {
    case "connecting":
      return (
        <div class="scover">
          <div class="in">
            <h3>
              <i class="spin" />
              {tf("正在连接 {name}…", { name: page.address || page.name })}
            </h3>
            <Graph rows={page.graph} />
            <button class="btn" onClick={() => void S.cancelTerm(row, page.name)}>
              {t("取消")}
            </button>
          </div>
        </div>
      );
    case "failed":
      if (lack) return <LackCover name={page.name} way={way} />;
      return (
        <div class="scover">
          <div class="in">
            <h3>
              <i class="sd bad" />
              {tf("无法连接 {host}", { host: page.name })}
            </h3>
            <Graph rows={page.graph} />
            {page.show_reason && <p class="why">{page.reason}</p>}
            <div class="bs">
              <button class="btn pri" onClick={() => void S.reconnect(row)}>
                {t("重试")}
              </button>
              {page.own && (
                <button class="btn" onClick={() => go(`/ssh/edit/${encodeURIComponent(row.host)}`)}>
                  {t("编辑…")}
                </button>
              )}
            </div>
          </div>
        </div>
      );
    case "unknown":
      // 浏览器连着的主机断了：终端还在它上面跑，重连它（同电脑版 `Offline`，不给结束）
      return (
        <div class="slost">
          <i class="sd off" />
          <b>{tf("{host} 未连接", { host: S.origin() })}</b>
          <span class="why">{t("终端仍在主机上运行。")}</span>
          <button class="btn pri" onClick={() => reconnect()}>
            {t("重新连接")}
          </button>
        </div>
      );
    case "lost":
      return (
        <div class="slost">
          <i class="sd off" />
          <b>{t("连接已断开")}</b>
          {lack ? (
            <span class="why" title={lack.text}>
              {lack.text}
            </span>
          ) : (
            <span class={`why ${page.lost ? "" : "raw"}`} title={page.lost ?? page.reason}>
              {page.lost ? tf("{m} 已断开", { m: page.lost }) : page.reason}
            </span>
          )}
          {lack ? (
            lack.action && (
              <button class="btn pri" onClick={() => void S.mend(way)}>
                {lack.button}
              </button>
            )
          ) : (
            <button class="btn pri" onClick={() => void S.reconnect(row)}>
              {t("重新连接")}
            </button>
          )}
          {S.isTerm(row) ? (
            <button class="btn" onClick={() => void S.endTerm(row, page.name)}>
              {t("结束终端")}
            </button>
          ) : (
            <button class="btn" onClick={() => void S.closeRow(row)}>
              {t("关闭")}
            </button>
          )}
        </div>
      );
    default:
      return null;
  }
}
