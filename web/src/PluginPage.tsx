// 插件的页面（清单的 `[[page]]`）：标题栏上「远程」右边单独一组标签，点开是左栏、标题、右上角的按钮和内容。
// 内容可以是块、插件自己的网页、终端。会话详情里的面板（`[[panel]]`）也在这里。照原型 plugin-pages.html。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { plugin_blocked } from "./core/fr_web";
import { Back } from "./Head";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { EnableDialog, SettingsDialog } from "./ManagePlugins";
import { Blocks, PluginMark, SideTree, useActions, ViewButtonOne } from "./PluginBlocks";
import { fitTabs, useView, viewTabs, type Drawn, type ViewTab } from "./pluginOpen";
import { loadPlugins, plugins, pluginsRaw, runPlugin, type PluginRow } from "./plugins";
import { base, can, connection, go, link, narrow, pluginUrl, quietOn, tick, via, type Route } from "./state";
import { TermView } from "./Term";
import { fail, menu, reason, type MenuEntry } from "./ui";
import "./pluginView.css";

type PluginRoute = Extract<Route, { page: "plugin" }>;

// ---------- 启用、设置 ----------

/** 弹着的：启用前的确认，插件的设置 */
const dialog = signal<{ kind: "enable" | "settings"; row: PluginRow } | null>(null);

/** 挂在外壳上：页面、标签的菜单都能打开。 */
export function PluginDialogs() {
  const now = dialog.value;
  if (!now) return null;
  const close = () => (dialog.value = null);
  if (now.kind === "enable") return now.row.enable ? <EnableDialog name={now.row.name} ask={now.row.enable.confirm} onClose={close} /> : null;
  return now.row.settings ? <SettingsDialog name={now.row.name} ask={now.row.settings} onClose={close} /> : null;
}

function rowOf(name: string): PluginRow | undefined {
  return plugins.value?.view?.rows.find((row) => row.name === name);
}

const toPlugins = () => go("/manage/plugins");

// ---------- 标题栏上的标签 ----------

/** 各个页面上次停在左栏的哪一项：从别的页回来接着看 */
const lastItem = new Map<string, string>();

function openPage(key: string): void {
  go(pluginUrl(key, narrow.value ? "" : lastItem.get(key)));
}

/** 现在标题栏上有哪些页面。连着才认得；主机换了、插件启用停用了跟着变。 */
export function usePages(): ViewTab[] {
  void tick.value;
  void link.value;
  return can("plugins") ? viewTabs("page") : [];
}

async function tabMenu(event: MouseEvent, tab: ViewTab): Promise<void> {
  event.preventDefault();
  const { clientX, clientY } = event;
  await loadPlugins();
  const row = rowOf(tab.plugin);
  const items: MenuEntry[] = [
    {
      text: t("在新窗口打开"),
      run: () => void window.open(base + pluginUrl(tab.key), "_blank", `popup,width=${window.outerWidth},height=${window.outerHeight}`),
    },
  ];
  if (row) {
    items.push({ sep: true });
    if (row.settings) items.push({ text: t("插件设置…"), run: () => (dialog.value = { kind: "settings", row }) });
    if (row.disable) items.push({ text: t("停用插件"), run: () => void runPlugin("plugin.disable", { name: tab.plugin }) });
  }
  menu(new MouseEvent("contextmenu", { clientX, clientY }), items);
}

/** 标签的两种宽：带名字、只有图标 */
const widths = new Map<string, [number, number]>();

/** 插件的页面在标题栏上的一组：放不下的先只留图标，再收进「更多页面」。 */
export function PluginTabs(props: { at: Route }) {
  const tabs = usePages();
  const at = props.at.page === "plugin" ? `${props.at.plugin}/${props.at.id}` : "";
  const box = useRef<HTMLDivElement>(null);
  const [fits, setFits] = useState<number[]>([]);
  const names = tabs.map((tab) => `${tab.key}\t${tab.name}`).join("\n");
  const on = tabs.findIndex((tab) => tab.key === at);
  useLayoutEffect(() => {
    const group = box.current;
    const bar = group?.parentElement;
    if (!group || !bar) return;
    const measure = () => {
      // 量各个标签带名字时多宽：先都摊开
      const made = [...group.querySelectorAll<HTMLElement>(".ptab[data-key]")];
      const scale = getComputedStyle(document.documentElement).getPropertyValue("--k");
      const full: number[] = [];
      const icon: number[] = [];
      for (const [index, tab] of tabs.entries()) {
        const key = `${scale}\t${tab.name}`;
        let known = widths.get(key);
        const el = made[index];
        if (!known && el) {
          const old = el.className;
          el.className = "ptab whole";
          const whole = el.getBoundingClientRect().width;
          el.className = "ptab bare";
          known = [whole, el.getBoundingClientRect().width];
          el.className = old;
          widths.set(key, known);
        }
        full.push((known?.[0] ?? 0) + 2);
        icon.push((known?.[1] ?? 0) + 2);
      }
      // 除了这一组和空白，别的各占多少
      let used = 0;
      for (const one of bar.children) {
        if (one === group || one.classList.contains("sp")) continue;
        const css = getComputedStyle(one);
        used += one.getBoundingClientRect().width + parseFloat(css.marginLeft) + parseFloat(css.marginRight) + 2;
      }
      const room = bar.clientWidth - used - 40;
      setFits((old) => {
        const next = fitTabs(full, icon, on, room, 34);
        return old.join() === next.join() ? old : next;
      });
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(bar);
    // 主机名、「管理」标签变了宽，这一组要跟着让
    for (const one of bar.children) if (one !== group && !one.classList.contains("sp")) watch.observe(one);
    return () => watch.disconnect();
  }, [names, on, props.at.page === "manage", props.at.page === "settings"]);
  if (tabs.length === 0) return null;
  const hidden = tabs.filter((_, index) => fits[index] === 2);
  // 窄到只剩一个按钮：看着的那一页也收着，按钮替它亮着
  const inside = hidden.find((tab) => tab.key === at);
  return (
    <div class="ptabs plugs" ref={box}>
      {tabs.map((tab, index) => (
        <button
          key={tab.key}
          data-key={tab.key}
          class={`ptab ${tab.key === at ? "on" : ""} ${fits[index] === 1 ? "bare" : ""}`}
          hidden={fits[index] === 2}
          title={tab.name}
          onClick={() => tab.key !== at && openPage(tab.key)}
          onContextMenu={(event) => void tabMenu(event, tab)}
        >
          <PluginMark svg={tab.icon} />
          <span class="pl">{tab.name}</span>
        </button>
      ))}
      {hidden.length > 0 && (
        <button
          class={`ptab bare ${inside ? "on" : ""}`}
          title={t("更多页面")}
          onClick={(event) =>
            menu(
              event.currentTarget,
              hidden.map((tab) => ({ text: tab.name, lead: <PluginMark svg={tab.icon} />, on: tab.key === at, run: () => openPage(tab.key) })),
              { min: 180 },
            )
          }
        >
          {inside ? <PluginMark svg={inside.icon} /> : <Icon name="more" />}
        </button>
      )}
    </div>
  );
}

// ---------- 页面 ----------

/** 看着的页面：左栏、主区画的是同一份（主区那边打开） */
const shown = signal<{ key: string; drawn: Drawn | null; ready: boolean; at: string } | null>(null);
/** 有左栏的页面：再打开时先留着位置，内容到了不跳 */
const sided = new Set<string>();

export function pageKey(at: PluginRoute): string {
  return `${at.plugin}/${at.id}`;
}

export function pageTab(at: PluginRoute): ViewTab | undefined {
  return viewTabs("page").find((tab) => tab.key === pageKey(at));
}

/** 这个页面有左栏。 */
export function hasSide(at: PluginRoute): boolean {
  const key = pageKey(at);
  const now = shown.value;
  if (now?.key === key && now.drawn) return now.drawn.side.length > 0;
  return sided.has(key) && Boolean(pageTab(at));
}

export function PluginSide(props: { at: PluginRoute }) {
  const key = pageKey(props.at);
  const now = shown.value;
  const here = now?.key === key ? now : null;
  return (
    <div class="side">
      {narrow.value && (
        <div class="hd">
          <div class="crumb">
            <Back to="/" />
            <span class="tt">{pageTab(props.at)?.name}</span>
          </div>
        </div>
      )}
      <div class={`sbody pv-side ${here?.ready ? "" : "pv-stale"}`}>
        {here?.drawn && <SideTree items={here.drawn.side} at={narrow.value ? (props.at.item ?? "") : here.at} pick={(id) => go(pluginUrl(key, id))} />}
      </div>
    </div>
  );
}

export function PluginPage(props: { at: PluginRoute }) {
  const tab = pageTab(props.at);
  void tick.value;
  if (link.value.phase !== "live" && !tab) return <div class="empty" />;
  return tab ? <PageOpen key={tab.key} tab={tab} at={props.at} /> : <PageBlocked at={props.at} />;
}

/** 停用了、文件变了、卸掉了。 */
function PageBlocked(props: { at: PluginRoute }) {
  const name = props.at.plugin;
  useEffect(() => {
    void loadPlugins();
  }, [name]);
  if (!pluginsRaw.value) return plugins.value?.error ? <Notes icon="warn" title={tf("读取失败：{err}", { err: plugins.value.error })} /> : <div class="empty" />;
  const why = JSON.parse(plugin_blocked(pluginsRaw.value, name)) as { look: string; title: string; text: string; action: string };
  const row = rowOf(name);
  return (
    <Notes icon={{ changed: "shieldAlert", broken: "warn" }[why.look] ?? "unplug"} title={why.title} text={why.text}>
      {why.action && row?.enable && (
        <button class="btn sm pri" onClick={() => (dialog.value = { kind: "enable", row })}>
          {why.action}
        </button>
      )}
      <button class="btn sm" onClick={toPlugins}>
        {t("管理插件…")}
      </button>
    </Notes>
  );
}

/** 主区中间的图标、标题、原因和按钮。 */
function Notes(props: { icon: string; title: string; text?: string; why?: string; children?: preact.ComponentChildren }) {
  return (
    <div class="snohost">
      <Icon name={props.icon} class="big" />
      <b>{props.title}</b>
      {props.text && <p>{props.text}</p>}
      {props.why && <p class="pv-why">{props.why}</p>}
      {props.children && <div class="sbtns">{props.children}</div>}
    </div>
  );
}

function PageOpen(props: { tab: ViewTab; at: PluginRoute }) {
  const { tab, at } = props;
  const view = useView({ kind: "page", key: tab.key, item: at.item || lastItem.get(tab.key) });
  const on = useActions(view);
  const { drawn } = view;
  const item = at.item ?? "";
  // 网址里没写选哪一项时看着的那一项：后退到那里要选回来
  const first = useRef<string | null>(null);
  // 正在换到哪一项
  const [moving, setMoving] = useState("");
  const select = (id: string) => {
    setMoving(id);
    view.select(id).then(
      () => setMoving((now) => (now === id ? "" : now)),
      (err) => {
        setMoving((now) => (now === id ? "" : now));
        fail(reason(err));
      },
    );
  };
  const opened = drawn !== null;
  if (drawn && first.current === null) first.current = drawn.item;
  useEffect(() => {
    if (!drawn) return;
    const want = item || (narrow.value ? "" : (first.current ?? ""));
    if (want && want !== drawn.item) select(want);
  }, [item, opened]);
  useEffect(() => {
    if (!drawn) return;
    if (drawn.side.length > 0) sided.add(tab.key);
    else sided.delete(tab.key);
    if (drawn.item) lastItem.set(tab.key, drawn.item);
  }, [drawn]);
  // 点了就选上，不等内容来
  const chosen = moving || (drawn?.item ?? "");
  // 只在变了的时候写：外壳看着它，每次重画都写会转起来没完
  useEffect(() => {
    shown.value = { key: tab.key, drawn, ready: view.ready, at: chosen };
  }, [drawn, view.ready, chosen]);
  useEffect(
    () => () => {
      shown.value = null;
    },
    [],
  );
  const [reload, setReload] = useState(0);
  const [webPath, setWebPath] = useState("");
  const side = (drawn?.side.length ?? 0) > 0;
  const dim = !view.ready || Boolean(moving);
  return (
    <>
      <div class="hd pv-hd">
        <div class="crumb">
          <Back to={side ? pluginUrl(tab.key) : "/"} />
          <span class="pv-pi">
            <PluginMark svg={tab.icon} />
          </span>
          {drawn?.title ? (
            <>
              <span class="rp">{tab.name}</span>
              <span class="sl">/</span>
              <span class="tt" title={drawn.title}>
                {drawn.title}
              </span>
            </>
          ) : (
            <span class="tt" title={tab.name}>
              {tab.name}
            </span>
          )}
        </div>
        <div class="tools">
          {drawn?.buttons.map((button) => (
            <ViewButtonOne key={button.id} button={button} on={on} />
          ))}
          {drawn?.web && !view.error && (
            <>
              <button class="ib" title={t("重新加载")} onClick={() => setReload((n) => n + 1)}>
                <Icon name="rotate" />
              </button>
              <button class="ib" title={t("在浏览器中打开")} disabled={!webPath} onClick={() => window.open(webPath, "_blank", "noopener")}>
                <Icon name="ext" />
              </button>
            </>
          )}
        </div>
      </div>
      {view.error ? (
        <OpenFailed tab={tab} why={view.error} retry={view.retry} />
      ) : !drawn ? (
        <Starting plugin={tab.plugin} />
      ) : (
        <>
          <Content drawn={drawn} reload={reload} onPath={setWebPath}>
            <div class={`pv-page ${dim ? "pv-stale" : ""}`} key={drawn.item}>
              {drawn.blocks.length > 0 ? (
                <div class="pv-doc">
                  <Blocks blocks={drawn.blocks} on={on} />
                </div>
              ) : (
                <div class="empty">{t("暂无内容")}</div>
              )}
            </div>
          </Content>
          <Restarting drawn={drawn} />
        </>
      )}
    </>
  );
}

/** 没打开：起不来，或者插件说为什么（多半是还没填设置）。 */
function OpenFailed(props: { tab: ViewTab; why: string; retry: () => void }) {
  const { tab } = props;
  useEffect(() => {
    void loadPlugins();
  }, []);
  const row = rowOf(tab.plugin);
  // 从这里打开的设置框关了：改没改都再试一次
  const asked = useRef(false);
  const open = dialog.value !== null;
  useEffect(() => {
    if (open || !asked.current) return;
    asked.current = false;
    props.retry();
  }, [open]);
  return (
    <Notes icon="warn" title={tf("无法打开「{name}」", { name: tab.name })} why={props.why}>
      <button class="btn sm pri" onClick={props.retry}>
        {t("重试")}
      </button>
      {row?.settings && (
        <button
          class="btn sm"
          onClick={() => {
            asked.current = true;
            dialog.value = { kind: "settings", row };
          }}
        >
          {t("插件设置…")}
        </button>
      )}
      <button class="btn sm" onClick={toPlugins}>
        {t("管理插件…")}
      </button>
    </Notes>
  );
}

/** 正在启动插件：快的时候不闪一下。 */
function Starting(props: { plugin: string }) {
  return (
    <div class="empty">
      <span class="pv-wait">
        <i class="spin" />
        {tf("正在启动插件 {name}…", { name: props.plugin })}
      </span>
    </div>
  );
}

/** 插件退出了、正在重新启动：画面留着，底下说一声。 */
function Restarting(props: { drawn: Drawn }) {
  if (props.drawn.attempt === 0) return null;
  return (
    <div class="pv-strip" role="status">
      <i class="spin sm" />
      <b>{t("插件已退出，正在重新启动…")}</b>
      <span>{props.drawn.trying}</span>
    </div>
  );
}

/** 内容：终端、网页，别的是 `children`（块）。 */
function Content(props: { drawn: Drawn; reload: number; onPath: (path: string) => void; children: preact.ComponentChildren }) {
  const { drawn } = props;
  if (drawn.terminal) return <TermPane key={drawn.terminal} id={drawn.terminal} />;
  if (drawn.web) return <WebPane view={drawn.view} web={drawn.web} reload={props.reload} onPath={props.onPath} />;
  return <>{props.children}</>;
}

/** 插件开的终端：它的命令结束了，页面也就关了（`plugin.view.open` 会报），这里只画终端。 */
function TermPane(props: { id: string }) {
  const [ended, setEnded] = useState(false);
  return (
    <TermView id={props.id} head={() => null} onExit={() => setEnded(true)}>
      {ended && <div class="pv-ended">{t("已结束")}</div>}
    </TermView>
  );
}

/** 插件自己的网页：向网关要一张票，放进沙盒的框里。换了端口（插件重新启动过）重新加载。 */
export function WebPane(props: { view: string; web: { port: number; path: string }; reload: number; onPath?: (path: string) => void }) {
  const { view, web, reload } = props;
  const [path, setPath] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState("");
  const [turn, setTurn] = useState(0);
  const frame = useRef<HTMLIFrameElement>(null);
  const up = web.port > 0;
  useEffect(() => {
    let left = false;
    setError("");
    setLoaded(false);
    if (!up) return;
    ticket(view).then(
      (got) => {
        if (left) return;
        setPath(got);
        props.onPath?.(got);
      },
      (err) => !left && setError(reason(err)),
    );
    return () => {
      left = true;
    };
  }, [view, web.port, web.path, reload, turn]);
  useEffect(() => {
    // 打不开时网关给的那一页说原因（kuaid web/views.rs 的 `tell`）；只认自己这个框里来的
    const heard = (event: MessageEvent) => {
      const said = (event.data as { kuaiView?: unknown } | null)?.kuaiView;
      if (event.source === frame.current?.contentWindow && typeof said === "string") setError(said);
    };
    window.addEventListener("message", heard);
    return () => window.removeEventListener("message", heard);
  }, []);
  if (error) {
    return (
      <Notes icon="globe" title={t("无法打开此页面")} why={error}>
        <button class="btn sm pri" onClick={() => setTurn((n) => n + 1)}>
          {t("重新加载")}
        </button>
      </Notes>
    );
  }
  return (
    <div class={`pv-web ${up ? "" : "pv-stale"}`}>
      {!loaded && <i class="spin" />}
      {path && (
        <iframe
          key={`${path} ${web.port} ${web.path} ${reload} ${turn}`}
          ref={frame}
          src={path}
          class={loaded ? "" : "wait"}
          title={t("插件的页面")}
          sandbox="allow-scripts allow-forms"
          allow="clipboard-read; clipboard-write"
          onLoad={() => setLoaded(true)}
        />
      )}
    </div>
  );
}

/** 要一张票（登录的那台网关发）：看着别的主机时另开一条连接问。 */
async function ticket(view: string): Promise<string> {
  const ask = { view, ...(via ? { host: via } : {}) };
  if (!via) return (await connection()!.call<{ path: string }>("plugin.view.ticket", ask)).path;
  const { conn } = await quietOn("");
  try {
    return (await conn.call<{ path: string }>("plugin.view.ticket", ask)).path;
  } finally {
    conn.close();
  }
}

// ---------- 会话详情里的面板 ----------

const PANELS_SHUT = "kuai.panels.shut";
const shutPanels = signal<string[]>(JSON.parse(localStorage.getItem(PANELS_SHUT) ?? "[]") as string[]);

/** 会话详情里插件的面板：一个一节，收着的不打开。 */
export function PluginPanels(props: { session: string }) {
  void tick.value;
  if (!can("plugins")) return null;
  return (
    <>
      {viewTabs("panel").map((tab) => (
        <Panel key={`${props.session} ${tab.key}`} tab={tab} session={props.session} />
      ))}
    </>
  );
}

function Panel(props: { tab: ViewTab; session: string }) {
  const { tab, session } = props;
  const open = !shutPanels.value.includes(tab.key);
  const view = useView(open ? { kind: "panel", key: tab.key, session } : null);
  const on = useActions(view);
  const { drawn } = view;
  const toggle = () => {
    shutPanels.value = open ? [...shutPanels.value, tab.key] : shutPanels.value.filter((one) => one !== tab.key);
    localStorage.setItem(PANELS_SHUT, JSON.stringify(shutPanels.value));
  };
  return (
    <div class="sec pv-panel">
      <button class="cr head" aria-expanded={open} onClick={toggle}>
        <span class="grow">{tab.name}</span>
        <Icon name={open ? "down" : "right"} class="cv" />
      </button>
      {!open ? null : view.error ? (
        <div class="pv-msg">
          <span title={view.error}>{tf("读取失败：{err}", { err: view.error })}</span>
          <button class="ib" title={t("重试")} onClick={view.retry}>
            <Icon name="rotate" />
          </button>
        </div>
      ) : !drawn ? (
        <div class="pv-msg">
          <span class="pv-wait">
            <i class="spin sm" />
            {t("正在读取…")}
          </span>
        </div>
      ) : (
        <div class={`pv-body ${view.ready ? "" : "pv-stale"}`}>
          {drawn.web ? (
            <div class="pv-webbox" style={{ height: `${drawn.web.height || 240}px` }}>
              <WebPane view={drawn.view} web={drawn.web} reload={0} />
            </div>
          ) : drawn.terminal ? (
            <div class="pv-webbox" style={{ height: "240px" }}>
              <TermView key={drawn.terminal} id={drawn.terminal} head={() => null} bare quiet onExit={() => undefined} />
            </div>
          ) : (
            <Blocks blocks={drawn.blocks} on={on} panel />
          )}
          {drawn.blocks.length === 0 && drawn.buttons.length === 0 && !drawn.web && !drawn.terminal && <div class="pv-msg">{t("暂无内容")}</div>}
          {drawn.buttons.length > 0 && (
            <div class="pv-row">
              {drawn.buttons.map((button) => (
                <ViewButtonOne key={button.id} button={button} on={on} class="bsm" />
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
