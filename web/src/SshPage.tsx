// SSH 页：只用 ssh 连、不装常驻进程的机器。左栏是去处和开着的终端，右边是主机、表单、终端、文件，照桌面端。
// 主机、分组、密码存在这台主机上，由它发起连接（见 sshState.ts）。
import { Fragment, type ComponentChildren } from "preact";
import { signal } from "@preact/signals";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { Queue, SshFiles, useTermDrop } from "./SshFiles";
import { HostLoad } from "./HostInfo";
import { HostForwards, TermDetail } from "./SshDetail";
import * as S from "./sshState";
import { PicksPanel, SplitButton, SplitView } from "./SshSplit";
import { SyncButton } from "./SshSync";
import { ExportDialog, ImportDialog } from "./SshPort";
import { ForwardsPage, KeysPage, SnippetMenu, SnippetsPage, forwardCount } from "./SshTools";
import { call, core, generation, go, link, narrow, reconnect, sideHidden, tick, type Route } from "./state";
import { type Exit, TermView } from "./Term";
import { autofocus, input, menu, type MenuEntry } from "./ui";

type SshRoute = Extract<Route, { page: "ssh" }>;

/** 状态点的样子 */
export const DOT: Record<S.TermState, string> = {
  connecting: "ing",
  connected: "",
  failed: "bad",
  lost: "off",
  unknown: "off",
};

/** 主机方块（同电脑版 `host_chip`）：分组的颜色 16% 的底、同色的图标，没分组的灰色；圆角、图标随大小。 */
export function Chip(props: { color: string; size?: number }) {
  const size = props.size ?? 34;
  const color = props.color || "var(--dim)";
  return (
    <span
      class="sq"
      style={{
        background: `color-mix(in srgb, ${color} 16%, transparent)`,
        color,
        width: `${size}px`,
        height: `${size}px`,
        borderRadius: `${size * 0.3}px`,
        "--sq-icon": `${size * 0.6}px`,
      }}
    >
      <Icon name="server" />
    </span>
  );
}

/** 左栏终端行的提示（同电脑版 `mark_tip`）。 */
const MARK_TIP: Record<S.TermState, string> = {
  connecting: tk("正在连接"),
  connected: tk("已连接"),
  failed: tk("连接失败"),
  lost: tk("连接已断开"),
  unknown: tk("状态未知"),
};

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
  const shown = at.view === "term" || at.view === "files" ? S.keyOf(at.host ?? "", at.n ?? 1) : "";
  // 焦点在左栏时的键（同电脑版）：↑↓ 换终端，Enter、→ 进到终端里，F2 改名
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
      const same = S.keyOf(rows[next].host, rows[next].number) === shown;
      go(S.termPath(rows[next].host, rows[next].number, same && at.view === "files"));
    } else if ((event.key === "Enter" || event.key === "ArrowRight") && now) {
      focusMain();
    } else if (event.key === "F2" && now) {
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
          {/* 四个去处固定在顶上，下面的终端单独滚（同电脑版 `render_side`） */}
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
                <div class="rr sh" title={host.name} onClick={() => S.connectHost(host.id)}>
                  <Chip color={host.color} size={16} />
                  <span class="nm">{host.name}</span>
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
                </div>
                {host.terms.map((row) => (
                  <div
                    key={row.number}
                    class={`sr ${S.keyOf(row.host, row.number) === shown ? "on" : ""}`}
                    style={{ paddingLeft: `${layered ? 22 : 36}px` }}
                    title={`${row.label} · ${host.name} · ${t(MARK_TIP[row.state])}`}
                    onClick={() => go(S.termPath(row.host, row.number, S.keyOf(row.host, row.number) === shown && at.view === "files"))}
                    onContextMenu={(event) => menu(event, termMenu(row, host.name))}
                  >
                    <Icon name="term" />
                    <span class="nm">{row.label}</span>
                    <span class="stail">
                      <i class={`sd ${DOT[row.state]}`} />
                    </span>
                    {/* 悬停时 × 换掉状态点（同电脑版） */}
                    <span class="sact">
                      <button
                        class="ib"
                        title={t("结束终端")}
                        onClick={(event) => {
                          event.stopPropagation();
                          void S.endTerm(row, host.name);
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

/** 主机页、添加主机的表单有分组栏（同电脑版 `has_group_tree`：主机表读到了，有主机或分组，或开着分组面板）。 */
export function sshLayered(at: SshRoute): boolean {
  const view = S.hostsView.value;
  return !narrow.value && ["hosts", "new", "edit"].includes(at.view) && !!view && (view.total > 0 || view.tree.length > 0 || !!S.grouping.value);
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

/** 终端的菜单（左栏右键、顶栏的「更多」）。 */
function termMenu(row: S.TermRow, hostName: string): MenuEntry[] {
  const stopped = row.state === "failed" || row.state === "lost";
  return [
    { text: t("重命名…"), disabled: !row.term, run: () => void S.renameTerm(row) },
    { text: t("新建终端"), run: () => S.newTerminal(row.host) },
    { text: t("记录输出"), on: Boolean(row.record), disabled: !row.term || (row.state !== "connected" && !row.record), run: () => void S.toggleRecord(row) },
    { sep: true },
    { text: t("重新连接"), disabled: !stopped, run: () => void S.reconnect(row) },
    { text: t("结束终端"), run: () => void S.endTerm(row, hostName) },
  ];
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
    case "files": {
      const key = S.keyOf(at.host ?? "", at.n ?? 1);
      // 选的是并排着的一个：右边是并排的样子（同一个视图，换着看不重新接终端）
      if (at.view === "term" && S.splitting(key)) return <SplitView key="split" shown={key} />;
      return <TermPane key={`${at.host}:${at.n}`} host={at.host ?? ""} n={at.n ?? 1} files={at.view === "files"} />;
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
  const shown = picked && core()?.store().includes(`"${picked}"`) ? picked : null;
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
      {t("添加 SSH 主机")}
    </button>
  );
  // 一台都没列出来时说的话：搜索框里是 `用户名@主机地址` 就提示能直接连（同电脑版 `unmatched`）
  const unmatched = view.direct ? tf("按 Enter 连接 {address}", { address: typed }) : searching ? t("没有匹配的主机") : t("暂无主机");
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
    </>
  );
  // 一台主机、一个分组都没有：中间一个大图标、一句话和导入、添加（同电脑版）
  if (view.total === 0 && view.tree.length === 0 && !grouping && !narrow.value) {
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
        // 「最近」没有段头（标题是空的），按列出的顺序排（同电脑版）
        section.title === "" ? (
          <div key="recent" class="cards top">
            {section.hosts.map(card)}
          </div>
        ) : (
          <div key={`${section.group}:${section.title}`}>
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
            {narrow.value && <NarrowTerms />}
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

/** 一段的标题（同电脑版 `section_head`）：色块、路径、几台，悬停出「编辑分组」。 */
function SectionHead(props: { view: S.HostsView; section: S.Section }) {
  const { view, section } = props;
  const group = view.tree.find((row) => row.id === section.group);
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
    </div>
  );
}

/** 列表顶上一行（同电脑版 `render_list_head`）：选中的是什么（分组写完整路径）、几台；选中分组时有
 * 「新建子分组」「编辑分组」。 */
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

/** 窄屏上主机页顶上：开着的终端。 */
function NarrowTerms() {
  const rows = S.termHosts.value.flatMap((host) => host.terms.map((row) => ({ row, host })));
  if (rows.length === 0) return null;
  return (
    <>
      <div class="sseg">{t("终端")}</div>
      <div class="nterms">
        {rows.map(({ row, host }) => (
          <button key={`${row.host}:${row.number}`} class="sl2" onClick={() => go(S.termPath(row.host, row.number))}>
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

/** 主机的菜单（卡片右键、详情的「更多」）。 */
function hostMenu(id: string, live: number): MenuEntry[] {
  return [
    { text: live > 0 ? t("打开终端") : t("连接"), icon: "term", run: () => S.connectHost(id) },
    { text: t("新建终端"), icon: "plus", run: () => S.newTerminal(id) },
    { text: t("编辑…"), icon: "pen", run: () => go(`/ssh/edit/${encodeURIComponent(id)}`) },
    { text: t("复制主机"), icon: "copy", run: () => void S.duplicateHost(id) },
    { sep: true },
    { text: t("移除主机…"), icon: "trash", danger: true, run: () => void S.removeHost(id) },
  ];
}

/** 双击按第一下点的那张认：第一下点了详情面板出来、卡片挪了位置，第二下可能落在别的卡片上（同电脑版 `armed`）。 */
let armed: { id: string; at: number } | null = null;

function Card(props: { host: S.HostCard; on: boolean }) {
  const { host } = props;
  // 列出了几个终端（同电脑版：连着、连不上的都算）
  const listed = S.termHosts.value.find((one) => one.id === host.id)?.terms.length ?? 0;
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
    S.connectHost(id);
  };
  return (
    <div
      class={`hc ${props.on ? "on" : ""}`}
      draggable
      onDragStart={(event) => {
        event.dataTransfer?.setData("text/x-kuai-host", host.id);
        // 拖影自己画（浏览器的拖影改不了字）：停在分组上写「移到 …」（同电脑版 `DraggedHost`）
        event.dataTransfer?.setDragImage(BLANK, 0, 0);
        dragHost.value = { name: host.name, color: host.color, x: event.clientX, y: event.clientY };
      }}
      onDragEnd={() => {
        dragHost.value = null;
        dropName.value = null;
      }}
      onClick={click}
      onDblClick={twice}
      onContextMenu={(event) => menu(event, hostMenu(host.id, listed))}
    >
      <Chip color={host.color} />
      <span class="t">
        <span class="tl">
          <b>{host.name}</b>
          {host.route && <RouteTag text={host.route} pinned={host.pinned} tip={host.tip} />}
        </span>
        <span class="ad" title={host.address}>
          {host.address}
        </span>
      </span>
      {/* 按钮平时不显示也占着位置：圆点才贴着卡片右边（同电脑版） */}
      <span class="go">
        <button
          class="btn sm"
          onClick={(event) => {
            event.stopPropagation();
            S.connectHost(host.id);
          }}
        >
          {listed > 0 ? t("打开") : t("连接")}
        </button>
      </span>
      {listed > 0 && <i class="sd" title={tf("{n} 个终端", { n: listed })} />}
    </div>
  );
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
const dragHost = signal<{ name: string; color: string; x: number; y: number } | null>(null);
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
      <Chip color={now.color} size={20} />
      <b>{now.name}</b>
      {dropName.value !== null && <span>{tf("移到 {group}", { group: dropName.value })}</span>}
    </div>
  );
}

/** 左边的分组树（同电脑版 `render_tree`）：全部、最近、各分组、未分组。主机拖到分组上是移过去。 */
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
        {t("分组")}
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

function HostDetail(props: { id: string }) {
  void tick.value;
  const detail = S.detail(props.id);
  if (!detail) return null;
  // 列出了几个终端（同电脑版：连着、连不上的都算）
  const listed = S.termHosts.value.find((one) => one.id === detail.id)?.terms.length ?? 0;
  // 「更多」只放卡片上没有的（同电脑版）
  const more: MenuEntry[] = [
    { text: t("新建终端"), icon: "plus", run: () => S.newTerminal(detail.id) },
    { text: t("复制主机"), icon: "copy", run: () => void S.duplicateHost(detail.id) },
    { sep: true },
    { text: t("移除主机…"), icon: "trash", danger: true, run: () => void S.removeHost(detail.id) },
  ];
  return (
    <div class="sdet">
      <div class="sdh">
        <Chip color={detail.color} size={30} />
        <div class="t">
          <b title={detail.name}>{detail.name}</b>
          <span class="stt">
            <i class={`sd ${listed > 0 ? "" : "off"}`} />
            {listed > 0 ? tf("{n} 个终端", { n: listed }) : t("未连接")}
          </span>
        </div>
        <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, more)}>
          <Icon name="more" />
        </button>
        <button class="ib" title={t("关闭")} onClick={() => (S.picked.value = null)}>
          <Icon name="x" />
        </button>
      </div>
      <div class="dbody">
        {detail.rows.map(([name, value, from]) => (
          <div key={name} class="skv">
            <span>{name}</span>
            <div class="v">
              <span>{value}</span>
              {from && <em>{tf("来自 {group}", { group: from })}</em>}
            </div>
          </div>
        ))}
        {/* 连接路径（同电脑版 `render_route_section`）：上面一条线，选自动、直连还是经哪台，下面是要经过的几台 */}
        <div class="sroute">
          <div class="srh">
            <span>{t("连接路径")}</span>
            <RoutePicker choices={detail.routes} now={detail.route} onPick={(value) => void S.pinRoute(detail.id, value)} />
          </div>
          <RouteChain stops={detail.stops} via={detail.via} />
        </div>
        {listed > 0 && <HostLoad key={detail.id} host={detail.id} />}
        <HostForwards host={detail.id} />
      </div>
      <div class="bs col">
        <button class="btn pri" onClick={() => S.connectHost(detail.id)}>
          {listed > 0 ? t("打开终端") : t("连接")}
        </button>
        <button class="btn" onClick={() => go(`/ssh/edit/${encodeURIComponent(detail.id)}`)}>
          {t("编辑…")}
        </button>
      </div>
    </div>
  );
}

/** 选连接路径的小按钮（同电脑版 `route::picker`）：菜单最窄 240、最高 360，名称下面一行上次的结果，直连前隔开。 */
function RoutePicker(props: { choices: S.RouteChoice[]; now: string | null; onPick: (value: string | null) => void }) {
  const shown = props.choices.find((one) => (one.value ?? null) === props.now)?.name ?? t("自动");
  const open = (event: MouseEvent) => {
    const items: MenuEntry[] = [];
    props.choices.forEach((choice, at) => {
      if (at > 0 && choice.value === "direct") items.push({ sep: true });
      items.push({
        text: choice.name,
        desc: choice.sub || undefined,
        on: (choice.value ?? null) === props.now,
        run: () => props.onPick(choice.value ?? null),
      });
    });
    menu(event.currentTarget as HTMLElement, items, { min: 240, max: 360, end: true });
  };
  return (
    <button class="srpick" onClick={open}>
      <span>{shown}</span>
      <Icon name="down" />
    </button>
  );
}

/** 详情里的路径链（同电脑版 `route::chain`）：本机 › 经的那台 › 跳板机 › 目标主机，一台一个小牌，能折行。 */
function RouteChain(props: { stops: string[]; via: boolean }) {
  const last = props.stops.length - 1;
  return (
    <div class="srchain">
      {props.stops.map((name, at) => (
        <>
          {at > 0 && <i class="sep">›</i>}
          <span class={`nd ${at === 0 ? "from" : ""} ${at === last ? "to" : ""}`} title={name}>
            {at === 0 ? <Icon name="monitor" /> : at === 1 && props.via ? <Icon name="server" /> : null}
            <span>{name}</span>
          </span>
        </>
      ))}
    </div>
  );
}

/** 连接路径一站的样子：连上了、正在连、出错、还没到。 */
type Mark = "done" | "now" | "bad" | "idle";

/** 连接路径（同电脑版 `chain`）：从发起连接的那台到目标，一台一行，中间一小段竖线；目标是蓝字。`marks` 是连接中、连上后各站的样子。 */
function Chain(props: { stops: [string, string][]; marks?: Mark[] }) {
  const last = props.stops.length - 1;
  return (
    <div class="schain">
      {props.stops.map(([name, role], index) => (
        <>
          {index > 0 && <i class="wire" />}
          <span class={`nd ${index === last ? "to" : ""}`} title={name}>
            {props.marks?.[index] === "now" ? <i class="spin sm" /> : <i class={`mk ${props.marks?.[index] ?? "idle"}`} />}
            <b>{name}</b>
            {role && <small>{role}</small>}
          </span>
        </>
      ))}
    </div>
  );
}

/** 表单里的下拉（同电脑版 outline 按钮加 dropdown_menu）：按钮写选着的，点了弹菜单。 */
function Pick(props: { text: string; items: () => MenuEntry[]; size?: { min?: number; max?: number } }) {
  return (
    <button class="field sfpick" onClick={(event) => menu(event.currentTarget, props.items(), props.size)}>
      <span>{props.text}</span>
      <Icon name="down" />
    </button>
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

// ---------- 添加、编辑主机 ----------

function HostFormPage(props: { id?: string; group?: string }) {
  void tick.value;
  // 主机表推来以后才填（直接打开这一页时还没到）
  const ready = core()?.has_store() ?? false;
  const view = ready ? S.formView(props.id ?? "", props.group ?? "") : null;
  const [form, setForm] = useState<S.HostForm | null>(null);
  const [base, setBase] = useState<S.HostForm | null>(null);
  const [secret, setSecret] = useState("");
  const [forget, setForget] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [more, setMore] = useState(false);
  // 添加：点了「连接」存下的那台（连得上才算添加，取消就移除）
  const [added, setAdded] = useState<string | null>(null);
  // 这台主机 ~/.ssh/config 里配好的主机（连接由它发起）
  const [aliases, setAliases] = useState<string[]>([]);
  /** 地址格上次有几个字：一下子多出两个以上是粘贴的（同电脑版 `address_changed`） */
  const typed = useRef(0);
  /** 存下以后等主机表推来，表单换成存下的样子（名字留空的成了地址这些，同电脑版） */
  const refill = useRef<{ id: string; was: string } | null>(null);
  /** 离开表单时收尾：添加到一半、没连上的移除（返回、取消、点左边的分组都算，同电脑版 `back`） */
  const exit = useRef({ added: null as string | null, ready: false, keep: false });
  useEffect(
    () => () => {
      const now = exit.current;
      if (now.added && !now.ready && !now.keep) void S.dropHost(now.added);
    },
    [],
  );
  useEffect(() => {
    if (form || !view || (props.id && !view.form.id)) return;
    const f = view.form;
    setForm(f);
    setBase(f);
    typed.current = [...f.address].length;
  }, [ready, view?.form.id]);
  useEffect(() => {
    const want = refill.current;
    if (!want) return;
    const got = S.formView(want.id, "")?.form;
    if (!got || JSON.stringify(got) === want.was) return;
    refill.current = null;
    setForm(got);
    setBase(got);
  });
  const round = generation.value;
  useEffect(() => {
    if (link.value.phase !== "live") return;
    void call<{ items: { name: string }[] }>("ssh.import.read", { source: "openssh" }).then(
      (got) => setAliases(got.items.map((item) => item.name)),
      () => undefined,
    );
  }, [round, link.value.phase]);
  if (view && props.id && !view.form.id && !form) {
    return <div class="empty">{tf("未找到主机 {id}", { id: props.id })}</div>;
  }
  if (!view || !form || !base) return <div class="empty" />;
  const set = (patch: Partial<S.HostForm>) => {
    setForm({ ...form, ...patch });
    setError("");
  };
  const hints = S.hints(form.group, form.id, form.route);
  const editing = Boolean(form.id) && !added;
  const id = added ?? form.id;
  const saved = S.secrets.value.includes(id) && !forget;
  // 存着的对这种登录方式才作数（同电脑版）
  const clearable = editing && saved && base.password_auth === form.password_auth;
  const secretHint = clearable ? t("留空保留原值") : t("留空则在连接时输入");
  const dirty = editing && (secret !== "" || forget || JSON.stringify(form) !== JSON.stringify(base));
  // 用的那把密钥（自己选的，没选的用分组给的）设了口令才填口令（同电脑版）
  const usedKey = view.keys.find((one) => one.id === (form.key || hints.key_id));
  const locked = !form.password_auth && Boolean(usedKey?.encrypted);
  // 添加时连到哪了：它的第一个终端
  const key = added ? S.keyOf(added, 1) : "";
  const page = added ? S.termPage(key) : null;
  const pending = added ? S.opening.value[key] : undefined;
  const step: "form" | "connecting" | "failed" | "ready" =
    !added
      ? "form"
      : page?.state === "connected"
        ? "ready"
        : page?.state === "connecting" || pending === null
          ? "connecting"
          : page || pending
            ? "failed"
            : "connecting";
  exit.current.added = added;
  exit.current.ready = step === "ready";
  const why = page?.state === "failed" || page?.state === "lost" ? (page.show_reason ? page.reason : "") : (pending ?? "");
  const store = async (): Promise<string | null> => {
    setBusy(true);
    const was = form.id ? JSON.stringify(S.formView(form.id, "")?.form ?? null) : "";
    const done = await S.saveHost({ ...form, id: added ?? form.id }, secret, forget, form.id ? base : null);
    setBusy(false);
    if ("error" in done) {
      setError(done.error);
      return null;
    }
    setSecret("");
    setForget(false);
    if (form.id) refill.current = { id: form.id, was };
    return done.id;
  };
  // 添加：存下来去连，连不上可以改了再连
  const connect = async () => {
    const saved = await store();
    if (!saved) return;
    setAdded(saved);
    await S.probeHost(saved);
  };
  // 离开表单：回主机页，添加到一半的由卸载时移除
  const leave = () => go("/ssh");
  // 「仍然保存」：照现在填的存下，不再连
  const keep = async () => {
    const saved = await store();
    if (!saved) return;
    exit.current.keep = true;
    S.picked.value = saved;
    leave();
  };
  const save = async () => {
    const saved = await store();
    if (!saved) return;
    // 存下的就是新的基准
    setBase(form);
  };
  // 「放弃修改」：换回现在存着的（别处刚改的也在，同电脑版）
  const revert = () => {
    const now = S.formView(form.id, "")?.form ?? base;
    setForm(now);
    setBase(now);
    typed.current = [...now.address].length;
    setSecret("");
    setForget(false);
    setError("");
  };
  const enter = (event: KeyboardEvent) => {
    if (event.key !== "Enter") return;
    if (editing) void save();
    else if (step !== "connecting" && step !== "ready") void connect();
  };
  const newGroup = async () => {
    const name = await input({ title: t("新建分组"), placeholder: t("例如「生产」"), value: "", action: t("创建") });
    if (!name?.trim()) return;
    const made = await S.saveGroup({ id: "", name, parent: form.group, color: "", user: "", key: "", jump: "", route: "" }, true);
    if (made) set({ group: made });
  };
  // 一格（同电脑版 `field`）：标题 20 高、右边可以带小按钮或一句话，下面是输入
  const field = (label: string, body: ComponentChildren, aside?: ComponentChildren, width?: number) => (
    <div class="lab" style={width ? { flex: "none", width: `${width}px` } : undefined}>
      <span class="flab">
        <span>{label}</span>
        {aside}
      </span>
      {body}
    </div>
  );
  const text = (key: keyof S.HostForm, placeholder = "") => (
    <input class="field" aria-label={placeholder || undefined} placeholder={placeholder} value={form[key] as string} onInput={(event) => set({ [key]: event.currentTarget.value })} onKeyDown={enter} />
  );
  const secretField = (label: string) =>
    field(
      label,
      <input
        class="field"
        type="password"
        autocomplete="new-password"
        aria-label={label}
        placeholder={secretHint}
        value={secret}
        onInput={(event) => setSecret(event.currentTarget.value)}
        onKeyDown={enter}
      />,
      clearable && (
        <button class="lnk fclr" onClick={() => setForget(true)}>
          {t("清除")}
        </button>
      ),
    );
  const pickAlias = (event: MouseEvent) => {
    menu(
      event.currentTarget as HTMLElement,
      aliases.map((name) => ({ text: name, run: () => ((typed.current = [...name].length), set({ address: name })) })),
      { max: 360 },
    );
  };
  // 地址格：粘贴进整串 `用户名@地址:端口`、`ssh -p 端口 用户名@地址` 的拆进各格；一个字一个字敲的不拆
  const typeAddress = (now: string) => {
    const count = [...now].length;
    const pasted = count >= typed.current + 2;
    typed.current = count;
    const split = pasted ? S.splitPasted(now) : null;
    if (!split) return set({ address: now });
    typed.current = [...split.host].length;
    set({ address: split.host, ...(split.user ? { user: split.user } : {}), ...(split.port ? { port: split.port } : {}) });
  };
  const groupName = view.groups.find((one) => one.id === form.group)?.path ?? t("未分组");
  const jumpChoice = view.jumps.find((one) => one.id === form.jump);
  const routeName = hints.routes.find((one) => (one.value ?? "") === form.route)?.name ?? t("自动");
  // 高级选项收着时，那一行写出改过的几项（同电脑版）
  const summary = [
    jumpChoice && tf("经 {name}", { name: jumpChoice.name }),
    form.route && tf("连接路径：{route}", { route: routeName }),
    form.start_dir.trim() && tf("初始目录 {dir}", { dir: form.start_dir.trim() }),
    form.forward_agent && t("转发 ssh-agent"),
  ]
    .filter(Boolean)
    .join(t("，"));
  const detail = id ? S.detail(id) : null;
  // 右边的卡片（同电脑版 `render_card`）：连接路径；点了「连接」以后是连到哪了
  const stops = S.formStops(form);
  const legs = page?.graph[0]?.links ?? [];
  const progress = (all: boolean): Mark[] =>
    stops.map((_, at) => (all || at === 0 ? "done" : legs[at - 1] === "ok" ? "done" : legs[at - 1] === "run" ? "now" : legs[at - 1] === "bad" ? "bad" : "idle"));
  const openButton = (target: string) => (
    <div class="bs">
      <button class="btn pri" disabled={dirty} title={dirty ? t("请先保存修改") : undefined} onClick={() => S.connectHost(target)}>
        {t("打开终端")}
      </button>
    </div>
  );
  const card = (
    <div class="sinfo">
      {step === "form" && (
        <>
          <b class="sit">{t("连接路径")}</b>
          <Chain stops={stops} />
          {editing ? (
            <>
              <p class="snote">{detail?.last}</p>
              {openButton(form.id)}
            </>
          ) : (
            <>
              <p class="snote">{tf("主机、密钥和密码保存在 {home}。", { home: S.origin() })}</p>
              <b class="sit top">{t("SSH 主机|类型")}</b>
              <div class="sikv">
                <span>{t("用途")}</span>
                <span>{t("终端、文件传输、端口转发")}</span>
              </div>
              <div class="sikv">
                <span>{t("常驻进程")}</span>
                <span>{t("不安装")}</span>
              </div>
              <p class="snote">{t("要使用会话、Git、文件，请在主机菜单中添加主机。")}</p>
            </>
          )}
        </>
      )}
      {step === "connecting" && (
        <>
          <h4 class="sprobe">
            <i class="spin" />
            {tf("正在连接 {name}…", { name: page?.address || form.address })}
          </h4>
          <Chain stops={stops} marks={progress(false)} />
        </>
      )}
      {step === "failed" && (
        <>
          <h4 class="sprobe">
            <i class="sd bad" />
            {t("连接失败")}
          </h4>
          {why && <p class="why">{why}</p>}
          <Chain stops={stops} />
        </>
      )}
      {step === "ready" && added && (
        <>
          <h4 class="sprobe">
            <i class="sd" />
            {t("已连接")}
          </h4>
          <Chain stops={stops} marks={progress(true)} />
          {openButton(added)}
        </>
      )}
    </div>
  );
  return (
    <div class="sform">
      <div class="sfwrap">
        <h2>
          {/* 返回主机页（同电脑版标题前的 ←）：添加到一半的不留 */}
          <button class="ib back2" title={t("返回")} onClick={leave}>
            <Icon name="arrowL" />
          </button>
          <span>{editing ? form.name || form.address : t("添加 SSH 主机")}</span>
        </h2>
        <div class="sfrow">
          <div class="sfm">
            <div class="row">
              {field(
                t("主机地址"),
                <input
                  class="field"
                  ref={!form.id ? autofocus : undefined}
                  aria-label={t("主机地址")}
                  // 经跳板机连（选了的，或分组给的）：写跳板机能访问到的地址（同电脑版）
                  placeholder={form.jump || hints.jump_id ? t("跳板机能访问到的地址，例如内网 IP") : t("主机名、IP 或 ~/.ssh/config 中的别名")}
                  value={form.address}
                  onInput={(event) => typeAddress(event.currentTarget.value)}
                  onKeyDown={enter}
                />,
                // ~/.ssh/config 里没配主机：写一句 VPS 控制台里哪一项填在这里（同电脑版）
                aliases.length > 0 ? (
                  <button class="lnk fclr" onClick={pickAlias}>
                    <Icon name="down" />
                    {t("选择 ~/.ssh/config 中的主机")}
                  </button>
                ) : (
                  <span class="fhint">{t("VPS 控制台中的公网 IP")}</span>
                ),
              )}
              {field(t("端口"), text("port", t("默认 22")), undefined, 96)}
            </div>
            {field(t("用户名"), text("user", hints.user))}
            <div class="lab" role="group" aria-label={t("登录方式")}>
              <span class="flab">
                <span>{t("登录方式")}</span>
              </span>
              <span class="seg">
                <button class={form.password_auth ? "on" : ""} onClick={() => set({ password_auth: true })}>
                  {t("密码")}
                </button>
                <button class={form.password_auth ? "" : "on"} onClick={() => set({ password_auth: false })}>
                  {t("密钥")}
                </button>
              </span>
            </div>
            {form.password_auth ? (
              secretField(t("密码"))
            ) : (
              <>
                {field(
                  t("密钥"),
                  <Pick
                    text={view.keys.find((one) => one.id === form.key)?.name ?? hints.key}
                    size={{ min: 260 }}
                    items={() => [
                      { text: hints.key, on: form.key === "", run: () => set({ key: "" }) },
                      ...(view.keys.length > 0 ? [{ sep: true } as MenuEntry] : []),
                      ...view.keys.map((one): MenuEntry => ({ text: one.name, on: form.key === one.id, run: () => set({ key: one.id }) })),
                    ]}
                  />,
                )}
                {locked && secretField(t("私钥口令"))}
              </>
            )}
            {/* 填密码、口令的格子摆着时，下面写一句存在哪里（同电脑版） */}
            {(form.password_auth || locked) && <p class="sstored">{tf("密码和私钥口令保存在 {home}。", { home: S.origin() })}</p>}
            <div class="row">
              {field(t("名称"), text("name", t("留空使用主机地址")))}
              {field(
                t("分组"),
                <Pick
                  text={groupName}
                  size={{ min: 250, max: 360 }}
                  items={() => [
                    { text: t("未分组"), on: form.group === "", run: () => set({ group: "" }) },
                    ...(view.groups.length > 0 ? [{ sep: true } as MenuEntry] : []),
                    ...view.groups.map(
                      (one): MenuEntry => ({ text: one.name, lead: <span style={{ width: `${one.depth * 16}px`, flex: "none" }} />, on: form.group === one.id, run: () => set({ group: one.id }) }),
                    ),
                    { sep: true },
                    { text: t("新建分组…"), run: () => void newGroup() },
                  ]}
                />,
                undefined,
                250,
              )}
            </div>
            <div class="sadv">
              <button class="adv" onClick={() => setMore(!more)}>
                <Icon name={more ? "down" : "right"} />
                {t("高级选项")}
              </button>
              {!more && summary && (
                <span class="sasum" title={summary}>
                  {summary}
                </span>
              )}
            </div>
            {more && (
              <div class="sadvbox">
                <div class="sadvj">
                  <div class="row">
                    {field(
                      t("连接路径"),
                      <Pick
                        text={routeName}
                        size={{ min: 240, max: 360 }}
                        items={() => {
                          const items: MenuEntry[] = [];
                          hints.routes.forEach((choice, at) => {
                            if (at > 0 && choice.value === "direct") items.push({ sep: true });
                            items.push({ text: choice.name, desc: choice.sub || undefined, on: (choice.value ?? "") === form.route, run: () => set({ route: choice.value ?? "" }) });
                          });
                          return items;
                        }}
                      />,
                    )}
                    {field(
                      t("跳板机"),
                      <Pick
                        text={jumpChoice ? jumpChoice.name : hints.jump}
                        size={{ min: 440 }}
                        items={() => [
                          { text: hints.jump, on: form.jump === "", run: () => set({ jump: "" }) },
                          { sep: true },
                          ...(view.jumps.length === 0
                            ? [{ text: t("暂无可选主机"), note: true } as MenuEntry]
                            : [
                                { text: t("SSH 主机"), head: true } as MenuEntry,
                                ...view.jumps.map(
                                  (one): MenuEntry => ({
                                    text: one.name,
                                    tail: <span class="mjaddr">{one.address}</span>,
                                    on: form.jump === one.id,
                                    run: () => set({ jump: one.id }),
                                  }),
                                ),
                              ]),
                        ]}
                      />,
                    )}
                  </div>
                  {/* 选了跳板机：从发起连接的这台到目标要经过的几台（同电脑版） */}
                  {jumpChoice && (
                    <div class="sjline">
                      <span>{t("连接路径")}</span>
                      {[S.origin(), ...jumpChoice.via, jumpChoice.name].map((name) => (
                        <>
                          <i class="jc" title={name}>
                            {name}
                          </i>
                          <Icon name="arrowR" />
                        </>
                      ))}
                      <i class="jc to">{splitHost(form.address) || t("目标主机")}</i>
                    </div>
                  )}
                </div>
                {/* 连接后运行：一条快捷命令都没有时不摆（同电脑版） */}
                {view.snippets.length > 0 &&
                  field(
                    t("连接后运行"),
                    <Pick
                      text={view.snippets.find((one) => one.id === form.run)?.name ?? t("无")}
                      items={() => [
                        { text: t("无"), on: form.run === "", run: () => set({ run: "" }) },
                        { sep: true },
                        ...view.snippets.map((one): MenuEntry => ({ text: one.name, on: form.run === one.id, run: () => set({ run: one.id }) })),
                      ]}
                    />,
                  )}
                <div class="row">
                  {field(t("初始目录"), text("start_dir", t("留空则为主目录")))}
                  {field(t("备注"), text("note"))}
                </div>
                <label class="chk">
                  <input type="checkbox" checked={form.forward_agent} onChange={(event) => set({ forward_agent: event.currentTarget.checked })} />
                  {tf("转发 {home} 的 ssh-agent（仅限受信任的主机）", { home: S.origin() })}
                </label>
              </div>
            )}
            {error && <div class="sferr">{error}</div>}
            {editing ? (
              <div class="bs">
                <button class="btn pri" disabled={!dirty || busy} onClick={() => void save()}>
                  {t("保存")}
                </button>
                <button class="btn" disabled={!dirty} onClick={revert}>
                  {t("放弃修改")}
                </button>
                <span class="sp" />
                <button class="btn ghost" onClick={leave}>
                  {t("关闭")}
                </button>
              </div>
            ) : (
              step !== "ready" && (
                <div class="bs">
                  <button class="btn pri" disabled={busy || step === "connecting"} onClick={() => void connect()}>
                    {(busy || step === "connecting") && <i class="spin sm" />}
                    {step === "failed" ? t("重新连接") : t("连接")}
                  </button>
                  <button class="btn" onClick={leave}>
                    {t("取消")}
                  </button>
                  <span class="sp" />
                  {step === "failed" && (
                    <button class="btn ghost" title={t("保存此主机，稍后连接")} onClick={() => void keep()}>
                      {t("仍然保存")}
                    </button>
                  )}
                </div>
              )
            )}
            {narrow.value && card}
          </div>
          {!narrow.value && card}
        </div>
      </div>
    </div>
  );
}

/** 地址格里写的主机名（去掉用户名、端口）。 */
function splitHost(address: string): string {
  return S.splitPasted(address)?.host ?? address.trim();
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
  if (!page) {
    const name = S.hostName(host);
    if (pending === undefined) {
      return (
        <div class="empty">
          {link.value.phase === "live" && core() ? t("终端已结束") : ""}
        </div>
      );
    }
    const row = { term: "", host, number: n };
    return (
      <div class="spane">
        <div class="hd">
          {narrow.value && <Back to="/ssh" />}
          <span class="tt">{name}</span>
        </div>
        <div class="termwrap">
          <div class="scover">
            {pending === null ? (
              <div class="in">
                <h3>
                  <i class="spin" />
                  {tf("正在连接 {name}…", { name })}
                </h3>
                <button class="btn" onClick={() => S.cancelOpening(key)}>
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
                  <button class="btn pri" onClick={() => void S.reconnect(row)}>
                    {t("重试")}
                  </button>
                  <button class="btn" onClick={() => go(`/ssh/edit/${encodeURIComponent(host)}`)}>
                    {t("编辑…")}
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      </div>
    );
  }
  const row: S.TermRow = {
    term: page.term,
    host,
    number: n,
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
            <TermDetail page={page} row={row} since={since} />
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

/** 终端顶栏：主机 / 终端、地址、经过哪几台；终端｜文件；快捷命令和终端自己的按钮；更多。 */
function TermHead(props: { page: S.TermPage; row: S.TermRow; files: boolean; buttons?: ComponentChildren }) {
  const { page, row, files } = props;
  // 连着的时候经别的主机、跳板机的写出经过的几台（同电脑版 `render_path_chip`）
  const chain = page.path ? [S.origin(), ...page.path.split(" › "), page.name].join(" → ") : "";
  return (
    <div class="hd thead">
      {narrow.value && <Back to="/ssh" />}
      <span class="tcrumb">
        <Chip color={S.hostColor(row.host)} size={17} />
        <span class="rp" title={page.name}>{page.name}</span>
        <span class="sl">/</span>
        <span class="tt" title={page.label}>{page.label}</span>
        {page.address && !narrow.value && <span class="sub">{page.address}</span>}
        {page.path && page.state === "connected" && !narrow.value && (
          <span class="via" title={tf("经由 {path}", { path: chain })}>
            <Icon name="route" />
            <span>{page.path}</span>
          </span>
        )}
      </span>
      {page.record && (
        // 点一下停（同电脑版）
        <button class="srec" title={tf("停止记录：{path}", { path: page.record })} onClick={() => void S.toggleRecord(row)}>
          <i />
          {t("正在记录…")}
        </button>
      )}
      {/* 没连上的时候不给换到文件（已经在看文件的留着） */}
      {(files || page.state === "connected") && (
        <span class="tseg">
          <button class={files ? "" : "on"} onClick={() => files && go(S.termPath(row.host, row.number), true)}>
            {t("终端")}
          </button>
          <button class={files ? "on" : ""} onClick={() => !files && go(S.termPath(row.host, row.number, true), true)}>
            {t("文件")}
          </button>
        </span>
      )}
      {!files && <SplitButton shown={S.keyOf(row.host, row.number)} />}
      {!files && page.state === "connected" && <SnippetMenu terms={[page.term]} />}
      {!files && (
        <button
          class={`ib ${(narrow.value ? S.detailDrawer.value : S.showDetail.value) ? "on" : ""}`}
          title={t("详情")}
          onClick={() => {
            const open = narrow.value ? S.detailDrawer : S.showDetail;
            open.value = !open.value;
          }}
        >
          <Icon name="panelR" />
        </button>
      )}
      {props.buttons}
      <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, termMenu(row, page.name))}>
        <Icon name="more" />
      </button>
    </div>
  );
}

/** 盖在终端上的：连接中、连不上（连接图），断开（底下一条）。 */
export function Cover(props: { page: S.TermPage; row: S.TermRow }) {
  const { page, row } = props;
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
            <button class="btn" onClick={() => void S.endTerm(row, page.name)}>
              {t("取消")}
            </button>
          </div>
        </div>
      );
    case "failed":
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
              {page.known && (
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
          <span class={`why ${page.lost ? "" : "raw"}`} title={page.lost ?? page.reason}>
            {page.lost ? tf("{m} 已断开", { m: page.lost }) : page.reason}
          </span>
          <button class="btn pri" onClick={() => void S.reconnect(row)}>
            {t("重新连接")}
          </button>
          <button class="btn" onClick={() => void S.endTerm(row, page.name)}>
            {t("结束终端")}
          </button>
        </div>
      );
    default:
      return null;
  }
}

/** 连接图：一条路径一行，各站之间的连线标出连到哪了（同桌面端）。 */
function Graph(props: { rows: S.GraphRow[] }) {
  return (
    <div class="sgraph">
      {props.rows.map((row, index) => (
        <div key={index} class="grow">
          {row.label && <span class={`gl ${row.dim ? "dim" : ""}`}>{row.label}</span>}
          <span class="gline">
            {row.stops.map((stop, at) => {
              const reached = row.links.slice(0, at).every((leg) => leg === "ok");
              const kind = at === 0 ? "org" : reached ? "got" : "ahead";
              const icon = at === 0 ? "monitor" : stop.machine ? "server" : null;
              const leg = row.links[at - 1] ?? "idle";
              return (
                <Fragment key={at}>
                  {at > 0 && (
                    <i class={`wire ${leg}`}>
                      {leg === "bad" && (
                        <b>
                          <Icon name="x" />
                        </b>
                      )}
                    </i>
                  )}
                  <span class={`nd ${kind}`} title={stop.name}>
                    {icon && <Icon name={icon} />}
                    <span>{stop.name}</span>
                  </span>
                </Fragment>
              );
            })}
          </span>
          <span class={`gr ${row.bad ? "bad" : ""}`} title={row.result}>
            {row.result}
          </span>
        </div>
      ))}
    </div>
  );
}
