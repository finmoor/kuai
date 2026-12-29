// 「插件」页的插件库和介绍（同电脑版 fr-app/src/plugins_page/store.rs）。一行一行、按钮、介绍画成什么由核心算
// （`fr_front::store`），有哪些由主机去各个插件源取（pluginListing.ts）。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { Markdown } from "./ChatRows";
import { plugin_intro, plugin_layouts } from "./core/fr_web";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { FilterField, PickChip, Strip } from "./lay";
import { installAsked, PluginMenuButton } from "./ManagePlugins";
import { type BatchBar, BatchBarView, type BatchNote, BatchNoteView, drawStore, PickBox, type StorePick } from "./pluginBatch";
import { ViewIcon } from "./PluginBlocks";
import { pluginDialog, pluginRow, updateAsked } from "./PluginDialogs";
import { here, listing, loadListing, NONE, reading } from "./pluginListing";
import { Cover, Shots, type StoreShot } from "./pluginShots";
import { openSources } from "./PluginSources";
import { Aside, Btn, Drop, Lead, List, ListRow, Nothing, PrefPage, RefreshButton } from "./prefs";
import { installPlugin, plugins, pluginsBusy, pluginsRaw, works } from "./plugins";
import { call, can, generation, go, link, narrow } from "./state";
import { reason } from "./ui";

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
  /** 封面 */
  shot: StoreShot | null;
  pick: StorePick;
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
  bar: BatchBar | null;
  note: BatchNote | null;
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
  shots: StoreShot[];
  readme: string;
  changes: { version: string; date: string; items: string[] }[];
  gives: { icon: string; kind: string; name: string; known: boolean }[];
  points: string[];
  facts: { name: string; value: string; url: string; mono: boolean }[];
}

/** 搜索的字（「已安装」和插件库同一个）、选着的用途和插件源：看完介绍回来还在 */
export const query = signal("");
const tag = signal("");
const from = signal("");
interface Layouts {
  now: "cards" | "list";
  options: { id: "cards" | "list"; label: string }[];
}
/** 卡片还是列表：这个浏览器里记着（同公用层 `LAYOUT_KEY`） */
const LAYOUT = "kuai.plugin_layout";
const layout = signal(localStorage.getItem(LAYOUT) ?? "");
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
        class={`btn ${big ? "h32" : "h24"} ${act.primary ? "pri" : ""}`}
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
      {act.label}
    </span>
  );
}

function draw(): StoreView {
  return drawStore<StoreView>(query.value, tag.value, from.value);
}

/** 目录是什么时候取的，写在页头。 */
export function storeWhen(): string | undefined {
  return listing.value ? draw().fetched : undefined;
}

/** 插件库的页头右边：刷新，插件源。 */
export function StoreTools() {
  const live = link.value.phase === "live";
  return (
    <>
      <RefreshButton busy={reading.value && listing.value !== ""} disabled={!live || reading.value} onClick={() => void loadListing(true)} />
      {narrow.value ? (
        <button class="ib" title={t("插件源…")} disabled={!live} onClick={openSources}>
          <Icon name="folderGit" />
        </button>
      ) : (
        <Aside disabled={!live} onClick={openSources}>
          {t("插件源…")}
        </Aside>
      )}
    </>
  );
}

/** 「搜索插件」。 */
export function FindField() {
  const clear = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || !query.value) return;
    event.stopPropagation();
    query.value = "";
  };
  return <FilterField search class="pls-find" value={query.value} placeholder={t("搜索插件")} onInput={(text) => (query.value = text)} onKeyDown={clear} />;
}

/** 分栏那一行后面接的：搜索，只看一个插件源里的（只有一个源时没有）。 */
export function StoreBar() {
  if (!listing.value) return null;
  const { failed, waiting, sources, source } = draw();
  if (failed || waiting) return null;
  return (
    <>
      <FindField />
      <span class="pls-from1">
        {sources.length > 0 && (
          <Drop
            label={t("插件源")}
            text={sources.find((one) => one.id === source)?.label}
            min={200}
            items={() => sources.map((one) => ({ text: one.label, on: one.id === source, trail: one.id ? String(one.count) : "", run: () => (from.value = one.id) }))}
          />
        )}
        <LayoutSwitch />
      </span>
    </>
  );
}

/** 换卡片、列表。 */
function LayoutSwitch() {
  const { now, options } = JSON.parse(plugin_layouts(layout.value)) as Layouts;
  const pick = (id: string) => {
    layout.value = id;
    localStorage.setItem(LAYOUT, id);
  };
  return (
    <span class="seg pls-lay">
      {options.map((one) => (
        <button key={one.id} class={one.id === now ? "on" : ""} aria-pressed={one.id === now} title={one.label} onClick={() => pick(one.id)}>
          <Icon name={one.id === "cards" ? "layoutGrid" : "list"} />
        </button>
      ))}
    </span>
  );
}

/** 批量：浮在下面的一条。 */
export function StoreFoot() {
  return listing.value ? <BatchBarView bar={draw().bar} /> : null;
}

/** 名字那一行。 */
function RowName(props: { row: StoreRow }) {
  const { row } = props;
  return (
    <span class="plg-n">
      <b>
        <button>{row.name}</button>
      </b>
      <i>{row.version}</i>
      {row.from && <Chip from text={row.from} title={row.source} />}
    </span>
  );
}

/** 一张卡片：封面，名字，一句介绍。 */
function Card(props: { row: StoreRow }) {
  const { row } = props;
  return (
    <div class={`pls-card ${row.pick.on ? "picked" : ""}`} onClick={() => go(introUrl("store", row.name, row.source))}>
      <Cover shot={row.shot} icon={row.icon} />
      <PickBox name={row.name} source={row.source} pick={row.pick} />
      <div class="pls-cn">
        <RowName row={row} />
        <ActCell name={row.name} source={row.source} act={row.act} />
      </div>
      <p class={row.failed ? "bad" : ""} title={row.about}>
        {row.about}
      </p>
    </div>
  );
}

/** 一块小牌：状态、「常驻」、来自哪个插件源。 */
function Chip(props: { text: string; tone?: string; title?: string; from?: boolean }) {
  return (
    <span class={`plg-chip ${props.tone ?? ""} ${props.from ? "from" : ""}`} title={props.title}>
      {props.text}
    </span>
  );
}

export function StoreList() {
  useListing();
  const live = link.value.phase === "live";
  const top = useRef<HTMLDivElement>(null);
  const ready = listing.value !== "";
  // 看完介绍回来停在原处
  useLayoutEffect(() => {
    const page = top.current?.closest<HTMLElement>(".pf-scroll");
    if (!page || !ready) return;
    page.scrollTop = scrolled;
    return () => {
      scrolled = page.scrollTop;
    };
  }, [ready]);
  // 重连、启用停用以后，按钮跟着变
  void plugins.value;
  const view = ready ? draw() : null;
  if (!view || view.waiting) {
    return (
      <div ref={top}>
        <Lead>{live ? t("正在读取…") : t("主机未连接")}</Lead>
      </div>
    );
  }
  if (view.failed) {
    return (
      <div class="pls-fail" ref={top}>
        <Icon name="cloudOff" />
        <b>{t("无法加载插件库")}</b>
        <p>{view.failed}</p>
        <div>
          <Btn tone="pri" disabled={!live || reading.value} onClick={() => void loadListing(true)}>
            {reading.value ? t("正在读取…") : t("重试")}
          </Btn>
          <Btn disabled={!live} onClick={() => void installAsked()}>
            {t("从目录或 git 地址安装…")}
          </Btn>
        </div>
      </div>
    );
  }
  const cards = (JSON.parse(plugin_layouts(layout.value)) as Layouts).now === "cards";
  return (
    <div ref={top} class={view.bar ? "pls-picking" : ""}>
      <BatchNoteView note={view.note} />
      {view.stale && (
        <div class="pls-warn">
          <Strip icon="triangleAlert" tone="warn">
            <span>{view.stale}</span>
            <Btn
              disabled={!live || (reading.value && view.stale_act.act !== "sources")}
              onClick={() => (view.stale_act.act === "sources" ? openSources() : void loadListing(true))}
            >
              {view.stale_act.label}
            </Btn>
          </Strip>
        </div>
      )}
      <div class="pls-tags">
        {view.tags.map((one) => (
          <PickChip key={one.id} text={one.label} count={one.count} on={tag.value === one.id} onClick={() => (tag.value = one.id)} />
        ))}
      </div>
      {cards && view.rows.length > 0 ? (
        <div class="pls-cards">
          {view.rows.map((row) => (
            <Card key={`${row.source} ${row.name}`} row={row} />
          ))}
        </div>
      ) : (
        <List>
          {view.empty && <Nothing>{view.empty}</Nothing>}
          {view.rows.map((row) => (
            <ListRow key={`${row.source} ${row.name}`} class={`plg shot ${row.pick.on ? "picked" : ""}`} onClick={() => go(introUrl("store", row.name, row.source))}>
              <PickBox name={row.name} source={row.source} pick={row.pick} />
              <Cover shot={row.shot} icon={row.icon} class="small" />
              <span class="ly-words">
                <RowName row={row} />
                <small class={row.failed ? "bad" : ""}>{row.about}</small>
              </span>
              <span class="pls-k">{row.kinds}</span>
              <span class="pls-a">
                <ActCell name={row.name} source={row.source} act={row.act} />
              </span>
            </ListRow>
          ))}
        </List>
      )}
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
  const head = (
    <div class="pls-back">
      <button class="btn ghost h24" onClick={() => go(props.from === "store" ? "/manage/plugins/store" : "/manage/plugins")}>
        <Icon name="arrowL" />
        {props.from === "store" ? t("插件库") : t("已安装")}
      </button>
    </div>
  );
  if (!view) {
    // 目录、装着的都还没读到
    const waits = !listing.value || !pluginsRaw.value || reading.value;
    return (
      <PrefPage head={head} wide>
        <Lead>{!live ? t("主机未连接") : waits ? t("正在读取…") : tf("插件库中没有「{name}」", { name })}</Lead>
      </PrefPage>
    );
  }
  return (
    <PrefPage head={head} wide>
      <div class="pls-ih">
        <span class="pls-tile">
          <ViewIcon name={view.icon} />
        </span>
        <div class="pls-it">
          <div class="plg-n">
            <b>{view.name}</b>
            <i>{view.version}</i>
            {view.resident && <Chip text={view.resident} />}
            {view.from && <Chip from text={view.from} title={view.from_tip} />}
            {view.state && <Chip text={view.state} tone={view.tone} />}
          </div>
          <p>{view.about}</p>
        </div>
        <div class="pls-ia">
          <ActCell name={name} source={view.source} act={view.act} big />
          {row?.settings && (
            <button class="btn h32" disabled={!live || pluginsBusy.value} onClick={() => pluginDialog("settings", name)}>
              {t("设置")}
            </button>
          )}
          {row && <PluginMenuButton row={row} big />}
        </div>
      </div>
      {view.trouble && (
        <div class="pls-warn in">
          <Strip icon="triangleAlert" tone="bad">
            <span>{view.trouble}</span>
          </Strip>
        </div>
      )}
      {view.wrong.length > 0 && (
        <div class="pls-warn in">
          <Strip icon="triangleAlert" tone="warn">
            <span>
              {view.wrong.map((line) => (
                <div key={line}>{line}</div>
              ))}
            </span>
          </Strip>
        </div>
      )}
      <Shots shots={view.shots} icon={view.icon} />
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
    </PrefPage>
  );
}
