// 「插件」页的插件库和介绍（照原型 plugin-store.html、plugin-sources.html）。一行一行、按钮、介绍画成什么由核心算
// （`fr_front::store`），有哪些由主机去各个插件源取（pluginListing.ts）。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { Markdown } from "./ChatRows";
import { plugin_intro, plugin_store } from "./core/fr_web";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { installAsked, PluginMenuButton } from "./ManagePlugins";
import { ViewIcon } from "./PluginBlocks";
import { pluginDialog, pluginRow, updateAsked } from "./PluginDialogs";
import { here, listing, loadListing, NONE, reading } from "./pluginListing";
import { openSources } from "./PluginSources";
import { installPlugin, plugins, pluginsBusy, pluginsRaw, works } from "./plugins";
import { call, can, generation, go, link, narrow } from "./state";
import { menu, reason } from "./ui";

/** 右边那一格（同公用层 `StoreAct`）；没更新成那一行的按钮也是它：重试、去看各个插件源。 */
interface StoreAct {
  act: "" | "install" | "update" | "enable" | "refresh" | "sources";
  label: string;
  primary: boolean;
  tone: "" | "busy" | "ok" | "bad";
  tip: string;
}
interface StoreRow {
  name: string;
  /** 哪个插件源里的：装的时候交回去 */
  source: string;
  /** 第三方插件源的名字；官方的是空的 */
  from: string;
  version: string;
  icon: string;
  about: string;
  failed: boolean;
  kinds: string;
  act: StoreAct;
}
interface StoreView {
  tags: { id: string; label: string; count: number }[];
  /** 按插件源筛选；只有一个源时是空的 */
  sources: { id: string; label: string; count: number }[];
  source: string;
  rows: StoreRow[];
  fetched: string;
  stale: string;
  stale_act: StoreAct;
  failed: string;
  /** 主机还没取回来过 */
  waiting: boolean;
  empty: string;
}
interface IntroView {
  name: string;
  source: string;
  from: string;
  from_tip: string;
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

/** 搜索的字、选着的用途和插件源：看完介绍回来还在 */
const query = signal("");
const tag = signal("");
const from = signal("");
/** 列表滚到哪了 */
let scrolled = 0;

/** 进来时、重连上：读一遍（主机自己定要不要真的去取）。 */
function useListing(): void {
  const live = link.value.phase === "live";
  useEffect(() => {
    void loadListing(false);
  }, [live, generation.value]);
}

function run(name: string, source: string, act: StoreAct["act"]): void {
  if (act === "install") void installPlugin(name, source);
  if (act === "update") void updateAsked(name);
  if (act === "enable") pluginDialog("enable", name);
}

function ActCell(props: { name: string; source: string; act: StoreAct; big?: boolean }) {
  const { act, big } = props;
  if (!act.label) return null;
  if (act.act) {
    return (
      <button
        class={`btn ${big ? "" : "sm"} ${act.primary ? "pri" : ""}`}
        disabled={link.value.phase !== "live" || pluginsBusy.value}
        onClick={(event) => {
          event.stopPropagation();
          run(props.name, props.source, act.act);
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

/** 插件库的页头右边：什么时候的，刷新，插件源。 */
export function StoreTools() {
  const live = link.value.phase === "live";
  const view = listing.value ? draw() : null;
  return (
    <>
      {view?.fetched && <small class="pls-when">{view.fetched}</small>}
      <button class="ib sm" title={view?.fetched ? `${t("刷新")}\n${view.fetched}` : t("刷新")} aria-label={t("刷新")} disabled={!live || reading.value} onClick={() => void loadListing(true)}>
        {reading.value && listing.value ? <i class="spin sm" /> : <Icon name="rotate" />}
      </button>
      {narrow.value ? (
        <button class="ib sm" title={t("插件源…")} aria-label={t("插件源…")} disabled={!live} onClick={openSources}>
          <Icon name="folderGit" />
        </button>
      ) : (
        <button class="btn sm" disabled={!live} onClick={openSources}>
          {t("插件源…")}
        </button>
      )}
    </>
  );
}

function draw(): StoreView {
  return JSON.parse(plugin_store(listing.value || NONE, pluginsRaw.value || NONE, JSON.stringify(works.value), here(), query.value, tag.value, from.value)) as StoreView;
}

/** 只看一个插件源里的。 */
function SourcePick(props: { view: StoreView }) {
  const { sources, source } = props.view;
  if (sources.length === 0) return null;
  const items = sources.map((one) => ({
    text: one.label,
    on: one.id === source,
    trail: one.id ? String(one.count) : "",
    run: () => (from.value = one.id),
  }));
  return (
    <button class="btn sm pickb pls-pick" title={t("插件源")} onClick={(event) => menu(event.currentTarget, items, { end: true, min: 200 })}>
      <span class="tx">{sources.find((one) => one.id === source)?.label}</span>
      <Icon name="down" />
    </button>
  );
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
          <button class="btn sm pri" disabled={!live || reading.value} onClick={() => void loadListing(true)}>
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
          <button
            class="btn sm"
            disabled={!live || (reading.value && view.stale_act.act !== "sources")}
            onClick={() => (view.stale_act.act === "sources" ? openSources() : void loadListing(true))}
          >
            {view.stale_act.label}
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
        <SourcePick view={view} />
      </div>
      <div class="tbl2 aitbl pls-tbl">
        {view.waiting ? <div class="ai-msg">{t("正在读取…")}</div> : view.empty && <div class="ai-msg">{view.empty}</div>}
        {view.rows.map((row) => {
          const open = () => go(introUrl("store", row.name, row.source));
          return (
            <div
              key={`${row.source} ${row.name}`}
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
                  {row.from && (
                    <span class="plg-chip pls-from" title={row.source}>
                      {row.from}
                    </span>
                  )}
                </span>
                <small class={row.failed ? "bad" : ""} title={row.about}>
                  {row.about}
                </small>
              </span>
              <span class="pls-k" title={row.kinds}>
                {row.kinds}
              </span>
              <span class="pls-a">
                <ActCell name={row.name} source={row.source} act={row.act} />
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 介绍的网址；`from` 是从哪一页来的（返回到那一页），`source` 是哪个插件源里的（地址），空的先看装着的。 */
export function introUrl(from: "store" | "installed", name: string, source = ""): string {
  const ask = source ? `?${new URLSearchParams({ source })}` : "";
  return `/manage/plugins/${from}/${encodeURIComponent(name)}${ask}`;
}

/** 说明和更新记录：主机回的原样，照名字、插件源、装着的版本记着（更新以后再读一次） */
const intros = signal<Record<string, { raw: string; error: string }>>({});

export function PluginIntro(props: { name: string; source: string; from: "store" | "installed" }) {
  const { name } = props;
  useListing();
  const live = link.value.phase === "live";
  const drawn = (intro: string) =>
    JSON.parse(
      plugin_intro(name, props.source, listing.value || NONE, pluginsRaw.value || NONE, JSON.stringify(works.value), here(), intro),
    ) as IntroView | null;
  const bare = drawn("");
  // 装着的可能是同名的另一个
  const row = bare?.installed ? pluginRow(name) : undefined;
  const key = bare ? `${name} ${bare.source} ${row?.version ?? ""}` : "";
  // 装着的读它自己的：它的源可能已经移除了
  const source = row ? "" : (bare?.source ?? "");
  useEffect(() => {
    if (!live || !can("plugins") || !key) return;
    let gone = false;
    const put = (raw: string, error: string) => !gone && (intros.value = { ...intros.value, [key]: { raw, error } });
    call("plugin.store.show", { name, source }).then(
      (got) => put(JSON.stringify(got), ""),
      (err) => put(intros.value[key]?.raw ?? "", reason(err)),
    );
    return () => {
      gone = true;
    };
  }, [key, live, generation.value]);
  const got = intros.value[key];
  const view = got?.raw ? drawn(got.raw) : bare;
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
            {view.from && (
              <span class="plg-chip pls-from" title={view.from_tip}>
                {view.from}
              </span>
            )}
            {view.state && <span class={`plg-chip ${view.tone}`}>{view.state}</span>}
          </div>
          <p>{view.about}</p>
        </div>
        <div class="pls-ia">
          <ActCell name={name} source={view.source} act={view.act} big />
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
