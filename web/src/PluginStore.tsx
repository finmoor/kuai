// 「插件」页的插件库和介绍（照原型 plugin-store.html）。一行一行、按钮、介绍画成什么由核心算（`fr_front::store`），
// 目录由主机去取（`plugin.store.list`）。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { Markdown } from "./ChatRows";
import { plugin_intro, plugin_store } from "./core/fr_web";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { installAsked, PluginMenuButton } from "./ManagePlugins";
import { ViewIcon } from "./PluginBlocks";
import { pluginDialog, pluginRow, updateAsked } from "./PluginDialogs";
import { installPlugin, loadPlugins, plugins, pluginsBusy, pluginsRaw, works } from "./plugins";
import { call, can, generation, go, handshake, link } from "./state";
import { reason } from "./ui";

/** 右边那一格（同公用层 `StoreAct`）。 */
interface StoreAct {
  act: "" | "install" | "update" | "enable";
  label: string;
  primary: boolean;
  tone: "" | "busy" | "ok" | "bad";
  tip: string;
}
interface StoreRow {
  name: string;
  version: string;
  icon: string;
  about: string;
  failed: boolean;
  kinds: string;
  act: StoreAct;
}
interface StoreView {
  tags: { id: string; label: string; count: number }[];
  rows: StoreRow[];
  fetched: string;
  stale: string;
  failed: string;
  empty: string;
}
interface IntroView {
  name: string;
  icon: string;
  version: string;
  resident: string;
  state: string;
  tone: string;
  about: string;
  act: StoreAct;
  installed: boolean;
  trouble: string;
  wrong: string[];
  readme: string;
  changes: { version: string; date: string; items: string[] }[];
  gives: { icon: string; kind: string; name: string; known: boolean }[];
  points: string[];
  facts: { name: string; value: string; url: string; mono: boolean }[];
}

/** 主机回的目录原样；还没读到过是空的 */
const listing = signal("");
const reading = signal(false);
/** 搜索的字、选着的用途：看完介绍回来还在 */
const query = signal("");
const tag = signal("");
/** 列表滚到哪了 */
let scrolled = 0;

/** 读目录；`refresh` 是让主机再去取一遍。连不上主机的也写成没读成。 */
async function load(refresh: boolean): Promise<void> {
  if (link.value.phase !== "live" || !can("plugins") || reading.value) return;
  reading.value = true;
  const fetched = () => (listing.value ? (JSON.parse(listing.value) as { fetched?: number }).fetched : undefined);
  const last = fetched();
  try {
    listing.value = JSON.stringify(await call("plugin.store.list", { refresh }));
    // 目录换了一份：装着的有没有新版，主机照它又看了一遍
    if (fetched() !== last) void loadPlugins();
  } catch (err) {
    listing.value = JSON.stringify({ ...(listing.value ? (JSON.parse(listing.value) as object) : {}), error: reason(err) });
  } finally {
    reading.value = false;
  }
}

const NONE = '{"plugins":[]}';

function here(): string {
  return JSON.stringify({ os: handshake()?.os ?? "", now: Date.now(), zone: -new Date().getTimezoneOffset() });
}

/** 别的页也要看目录：读一遍。 */
export function loadStore(): void {
  void load(false);
}

/** 目录里认得托管平台 `forge`（平台的名字）的插件；没有、还没读到目录是空的。 */
export function forgePlugin(forge: string): string {
  type Item = { name: string; blocked?: string; offers?: { kind: string; name: string }[] };
  const { plugins = [] } = JSON.parse(listing.value || NONE) as { plugins?: Item[] };
  const knows = (one: Item) => one.offers?.some((offer) => offer.kind === "forge" && offer.name === forge);
  return plugins.find((one) => !one.blocked && knows(one))?.name ?? "";
}

/** 进来时、重连上：读一遍（主机自己定要不要真的去取）。 */
function useListing(): void {
  const live = link.value.phase === "live";
  useEffect(() => {
    void load(false);
  }, [live, generation.value]);
}

function run(name: string, act: StoreAct["act"]): void {
  if (act === "install") void installPlugin(name);
  if (act === "update") void updateAsked(name);
  if (act === "enable") pluginDialog("enable", name);
}

function ActCell(props: { name: string; act: StoreAct; big?: boolean }) {
  const { act, big } = props;
  if (!act.label) return null;
  if (act.act) {
    return (
      <button
        class={`btn ${big ? "" : "sm"} ${act.primary ? "pri" : ""}`}
        disabled={link.value.phase !== "live" || pluginsBusy.value}
        onClick={(event) => {
          event.stopPropagation();
          run(props.name, act.act);
        }}
      >
        {act.label}
      </button>
    );
  }
  return (
    <span class={`pls-no ${act.tone}`} title={act.tip || undefined}>
      {act.tone === "busy" && <i class="spin sm" />}
      {act.tone === "ok" && <Icon name="check" />}
      {act.label}
    </span>
  );
}

/** 插件库的页头右边：什么时候的，刷新。 */
export function StoreTools() {
  const live = link.value.phase === "live";
  const view = listing.value ? draw() : null;
  return (
    <>
      {view?.fetched && <small class="pls-when">{view.fetched}</small>}
      <button class="ib sm" title={view?.fetched ? `${t("刷新")}\n${view.fetched}` : t("刷新")} aria-label={t("刷新")} disabled={!live || reading.value} onClick={() => void load(true)}>
        {reading.value && listing.value ? <i class="spin sm" /> : <Icon name="rotate" />}
      </button>
    </>
  );
}

function draw(): StoreView {
  return JSON.parse(plugin_store(listing.value || NONE, pluginsRaw.value || NONE, JSON.stringify(works.value), here(), query.value, tag.value)) as StoreView;
}

export function StoreList() {
  useListing();
  const live = link.value.phase === "live";
  const top = useRef<HTMLDivElement>(null);
  const ready = listing.value !== "";
  // 看完介绍回来停在原处
  useLayoutEffect(() => {
    const page = top.current?.closest<HTMLElement>(".pg");
    if (!page || !ready) return;
    page.scrollTop = scrolled;
    return () => {
      scrolled = page.scrollTop;
    };
  }, [ready]);
  // 重连、启用停用以后，按钮跟着变
  void plugins.value;
  if (!ready) {
    return (
      <div class="tbl2 aitbl pls-tbl" ref={top}>
        <div class="ai-msg">{live ? t("正在读取…") : t("主机未连接")}</div>
      </div>
    );
  }
  const view = draw();
  if (view.failed) {
    return (
      <div class="snohost pls-fail" ref={top}>
        <Icon name="cloudOff" class="big" />
        <b>{t("无法加载插件库")}</b>
        <p>{view.failed}</p>
        <div class="sbtns">
          <button class="btn sm pri" disabled={!live || reading.value} onClick={() => void load(true)}>
            {reading.value ? t("正在读取…") : t("重试")}
          </button>
          <button class="btn sm" disabled={!live} onClick={() => void installAsked()}>
            {t("从目录或 git 地址安装…")}
          </button>
        </div>
      </div>
    );
  }
  return (
    <div ref={top}>
      {view.stale && (
        <div class="pls-warn">
          <Icon name="triangleAlert" />
          <span>{view.stale}</span>
          <button class="btn sm" disabled={!live || reading.value} onClick={() => void load(true)}>
            {t("重试")}
          </button>
        </div>
      )}
      <div class="pls-top">
        <label class="pls-find">
          <Icon name="search" />
          <input
            placeholder={t("搜索插件")}
            value={query.value}
            onInput={(event) => (query.value = event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key !== "Escape" || !query.value) return;
              event.stopPropagation();
              query.value = "";
            }}
          />
          {query.value && (
            <button type="button" class="ib" title={t("清除")} aria-label={t("清除")} onClick={() => (query.value = "")}>
              <Icon name="x" />
            </button>
          )}
        </label>
        <div class="pls-tags">
          {view.tags.map((one) => (
            <button key={one.id} class={`te-chip ${tag.value === one.id ? "on" : ""}`} aria-pressed={tag.value === one.id} onClick={() => (tag.value = one.id)}>
              {one.label}
              <i>{one.count}</i>
            </button>
          ))}
        </div>
      </div>
      <div class="tbl2 aitbl pls-tbl">
        {view.empty && <div class="ai-msg">{view.empty}</div>}
        {view.rows.map((row) => {
          const open = () => go(introUrl("store", row.name));
          return (
            <div
              key={row.name}
              class="trw pls-r"
              role="button"
              tabIndex={0}
              onClick={open}
              onKeyDown={(event) => {
                if (event.target !== event.currentTarget || (event.key !== "Enter" && event.key !== " ")) return;
                event.preventDefault();
                open();
              }}
            >
              <span class="pls-ic">
                <ViewIcon name={row.icon} />
              </span>
              <span class="pls-m">
                <span class="pls-n">
                  <b>{row.name}</b>
                  <code>{row.version}</code>
                </span>
                <small class={row.failed ? "bad" : ""} title={row.about}>
                  {row.about}
                </small>
              </span>
              <span class="pls-k" title={row.kinds}>
                {row.kinds}
              </span>
              <span class="pls-a">
                <ActCell name={row.name} act={row.act} />
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 介绍的网址；`from` 是从哪一页来的（返回到那一页）。 */
export function introUrl(from: "store" | "installed", name: string): string {
  return `/manage/plugins/${from}/${encodeURIComponent(name)}`;
}

/** 说明和更新记录：主机回的原样，照名字、装着的版本记着（更新以后再读一次） */
const intros = signal<Record<string, { raw: string; error: string }>>({});

export function PluginIntro(props: { name: string; from: "store" | "installed" }) {
  const { name } = props;
  useListing();
  const live = link.value.phase === "live";
  const row = pluginRow(name);
  const key = `${name} ${row?.version ?? ""}`;
  useEffect(() => {
    if (!live || !can("plugins")) return;
    let gone = false;
    const put = (raw: string, error: string) => !gone && (intros.value = { ...intros.value, [key]: { raw, error } });
    call("plugin.store.show", { name }).then(
      (got) => put(JSON.stringify(got), ""),
      (err) => put(intros.value[key]?.raw ?? "", reason(err)),
    );
    return () => {
      gone = true;
    };
  }, [key, live, generation.value]);
  const got = intros.value[key];
  const view = JSON.parse(
    plugin_intro(name, listing.value || NONE, pluginsRaw.value || NONE, JSON.stringify(works.value), here(), got?.raw ?? ""),
  ) as IntroView | null;
  const back = props.from === "store" ? "/manage/plugins/store" : "/manage/plugins";
  const top = (
    <button class="btn sm ghost pls-back" onClick={() => go(back)}>
      <Icon name="arrowL" />
      {props.from === "store" ? t("插件库") : t("已安装")}
    </button>
  );
  if (!view) {
    // 目录、装着的都还没读到
    const waits = !listing.value || !pluginsRaw.value || reading.value;
    return (
      <>
        {top}
        <div class="tbl2 aitbl pls-tbl">
          <div class="ai-msg">{!live ? t("主机未连接") : waits ? t("正在读取…") : tf("插件库中没有「{name}」", { name })}</div>
        </div>
      </>
    );
  }
  return (
    <>
      {top}
      <div class="pls-ih">
        <span class="pls-ic big">
          <ViewIcon name={view.icon} />
        </span>
        <div class="pls-it">
          <div class="pls-n">
            <b>{view.name}</b>
            <code>{view.version}</code>
            {view.resident && <span class="plg-chip">{view.resident}</span>}
            {view.state && <span class={`plg-chip ${view.tone}`}>{view.state}</span>}
          </div>
          <p>{view.about}</p>
        </div>
        <div class="pls-ia">
          <ActCell name={name} act={view.act} big />
          {row?.settings && (
            <button class="btn" disabled={!live || pluginsBusy.value} onClick={() => pluginDialog("settings", name)}>
              {t("设置")}
            </button>
          )}
          {row && <PluginMenuButton row={row} big />}
        </div>
      </div>
      {view.trouble && (
        <div class="pls-warn bad">
          <Icon name="triangleAlert" />
          <span>{view.trouble}</span>
        </div>
      )}
      {view.wrong.length > 0 && (
        <div class="pls-warn">
          <Icon name="triangleAlert" />
          <span>
            {view.wrong.map((line) => (
              <span key={line} class="pls-w">
                {line}
              </span>
            ))}
          </span>
        </div>
      )}
      <div class="pls-ib">
        <div class="pls-doc">
          {got ? <Markdown text={view.readme} /> : <p class="pls-wait">{t("正在读取…")}</p>}
          {got?.error && <p class="pls-wait">{tf("无法读取说明：{err}", { err: got.error })}</p>}
          {view.changes.length > 0 && <h4>{t("更新记录")}</h4>}
          {view.changes.map((one) => (
            <div key={one.version} class="pls-log">
              <div>
                <code>{one.version}</code>
                <span>{one.date}</span>
              </div>
              <ul>
                {one.items.map((item) => (
                  <li key={item}>{item}</li>
                ))}
              </ul>
            </div>
          ))}
        </div>
        <aside>
          {view.gives.length > 0 && (
            <>
              <h4>{t("提供")}</h4>
              <ul class="pls-gives">
                {view.gives.map((one) => (
                  <li key={`${one.kind} ${one.name}`} class={one.known ? "" : "odd"}>
                    <ViewIcon name={one.icon} />
                    <span title={one.kind}>{one.kind}</span>
                    <b title={one.name}>{one.name}</b>
                  </li>
                ))}
              </ul>
            </>
          )}
          {view.points.length > 0 && (
            <>
              <h4>{t("启用后")}</h4>
              <ul class="pls-cans">
                {view.points.map((point) => (
                  <li key={point}>{point}</li>
                ))}
              </ul>
            </>
          )}
          {view.facts.length > 0 && (
            <>
              <h4>{t("信息")}</h4>
              {view.facts.map((fact) => (
                <div key={fact.name} class="pls-kv">
                  <span>{fact.name}</span>
                  {fact.url ? (
                    <a class={fact.mono ? "m" : ""} href={fact.url} target="_blank" rel="noreferrer">
                      {fact.value}
                    </a>
                  ) : (
                    <span class={fact.mono ? "m" : ""}>{fact.value}</span>
                  )}
                </div>
              ))}
            </>
          )}
        </aside>
      </div>
    </>
  );
}
