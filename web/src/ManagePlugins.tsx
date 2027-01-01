// 设置 → 插件（同电脑版 fr-app/src/plugins_page.rs）：「已安装」是此主机上的插件，启用（先确认）、停用、
// 更新、设置、复制、卸载；「插件库」和介绍在 PluginStore.tsx。
import { signal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Cell, CreateButton, PickChip } from "./lay";
import { type BatchBar, BatchBarView, type BatchNote, BatchNoteView, drawInstalled, PickBox, type StorePick } from "./pluginBatch";
import { ViewIcon } from "./PluginBlocks";
import { mayClose, pluginDialog, updateAllAsked, updateAsked } from "./PluginDialogs";
import { FindField, introUrl, PluginIntro, query, StoreBar, StoreFoot, StoreList, StoreTools, storeWhen } from "./PluginStore";
import { loadPlugins, plugins, pluginsBusy, pluginsRaw, runPlugin, works, type PluginRow } from "./plugins";
import { Aside, Btn, List, ListRow, Nothing, PrefPage } from "./prefs";
import { call, can, core, generation, go, link } from "./state";
import { HostCell, hostsBoard, RetryButton, useSync, type HostTags, type Span, type SyncOdd } from "./sync";
import { attempt, fail, input, menu, type MenuEntry, Switch } from "./ui";
import "./pluginStore.css";

/** 从此主机上的目录、git 地址安装。 */
export async function installAsked(): Promise<void> {
  const source = await input({
    title: t("安装插件"),
    placeholder: t("此主机上的目录，或 git 地址"),
    note: t("安装后为「未确认」，启用前不会运行。"),
    value: "",
    action: t("安装"),
    required: true,
    width: 520,
  });
  if (source) await runPlugin("plugin.add", { source });
}

/** 一个装着的插件能做的，都在这里；行里、介绍里另给常用的几个。 */
function rowMenu(row: PluginRow): MenuEntry[] {
  const items: MenuEntry[] = [];
  if (row.settings) items.push({ text: t("设置…"), run: () => pluginDialog("settings", row.name) });
  if (row.update) items.push({ text: t("更新"), run: () => void updateAsked(row.name) });
  items.push({ text: t("查看日志"), run: () => pluginDialog("log", row.name) });
  if (row.remove) {
    items.push({ sep: true });
    items.push({ text: t("卸载…"), danger: true, run: () => pluginDialog("remove", row.name) });
  }
  return items;
}

export function PluginMenuButton(props: { row: PluginRow; big?: boolean }) {
  return (
    <button
      class={`ib ${props.big ? "" : "plg-ib"}`}
      title={t("更多")}
      disabled={link.value.phase !== "live" || pluginsBusy.value}
      onClick={(event) => {
        event.stopPropagation();
        menu(event.currentTarget, rowMenu(props.row), { end: true, min: 140 });
      }}
    >
      <Icon name="more" />
    </button>
  );
}

/** 列出哪几个，照用途、搜索的字（公用层 `store::InstalledView`）。 */
interface InstalledView {
  tags: { id: string; label: string; count: number }[];
  tag: string;
  rows: InstalledRow[];
  empty: string;
  bar: BatchBar | null;
  note: BatchNote | null;
}
/** 一个装着的，在批量里的样子（公用层 `store::InstalledRow`）。 */
interface InstalledRow {
  name: string;
  icon: string;
  kinds: string;
  pick: StorePick;
  doing: string;
  failed: string;
}

const tag = signal("");

/** 用在哪几台主机上。 */
function hostTags(row: PluginRow): HostTags {
  return JSON.parse(core()!.host_tags(`plg:${row.name}`, JSON.stringify(row.span))) as HostTags;
}

/** 点了标签菜单里的一项。这台不再用的，有开着的先问一句。 */
async function pickHost(row: PluginRow, pick: string): Promise<void> {
  const span = core()!.host_picked(JSON.stringify(row.span), pick);
  if (row.disable && !core()!.span_here(span) && !(await mayClose(row.name, "disable"))) return;
  await runPlugin("plugin.span", { name: row.name, span: JSON.parse(span) as Span });
}

/** 用在哪几台；还没确认的是「启用…」，确认了才有。 */
export function PluginHosts(props: { row: PluginRow; busy: boolean }) {
  const { row, busy } = props;
  if (row.enable?.primary) {
    return (
      <Btn disabled={busy} onClick={() => pluginDialog("enable", row.name)}>
        {row.enable.label}
      </Btn>
    );
  }
  if (!row.enable && !row.disable) return null;
  return <HostCell tags={hostTags(row)} name={row.name} none={t("已停用")} alone={row.alone} disabled={busy} onPick={(pick) => void pickHost(row, pick)} />;
}

function draw(): InstalledView | null {
  return pluginsRaw.value ? drawInstalled<InstalledView>(query.value, tag.value) : null;
}

function InstalledFoot() {
  return <BatchBarView bar={draw()?.bar ?? null} />;
}

/** 正在做的：两根筷子，写在做什么。 */
function Doing(props: { text: string }) {
  return (
    <Cell>
      <i class="spin sm" />
      {props.text}
    </Cell>
  );
}

/** `odd`：和别的主机不一样的那一条（正在照它们换、没换成）。 */
function Row(props: { row: PluginRow; at: InstalledRow; odd?: SyncOdd }) {
  const { row, at, odd } = props;
  const own = works.value.some((one) => one.name === row.name && !one.error);
  const doing = at.doing || (odd && !odd.failed ? odd.text : own ? t("正在更新…") : "");
  const failed = odd?.failed ? odd : undefined;
  const busy = pluginsBusy.value || doing !== "" || link.value.phase !== "live";
  const open = row.intro ? () => go(introUrl("installed", row.name)) : undefined;
  // 做什么；没写的写它给哪家程序、提供哪几样。悬停看全，另装的后面写来源
  const gives = [row.program, row.groups].filter(Boolean).join(" · ");
  // 平常启用着的不写状态
  const rare = Boolean(row.enable) || row.tone === "warn" || row.tone === "bad";
  const said = at.failed || failed ? at.failed || failed!.text : [rare ? row.state : "", row.note].filter(Boolean).join(" · ");
  const tone = at.failed || failed || row.tone === "bad" ? "bad" : row.tone === "warn" || row.note ? "warn" : undefined;
  return (
    <ListRow class={`plg ${at.pick.on ? "picked" : ""}`} onClick={open}>
      <PickBox name={row.name} source="" pick={at.pick} />
      <span class="plg-ic">
        <ViewIcon name={at.icon} />
      </span>
      <span class="ly-words">
        <span class="plg-n">
          <b>{row.intro ? <button onClick={open}>{row.name}</button> : row.name}</b>
          <i>{row.version}</i>
          {row.resident && <i>{row.resident}</i>}
          {row.newer && <i class="new">{row.newer}</i>}
        </span>
        <small title={[row.about, gives, row.source].filter(Boolean).join("\n")}>{row.about || gives}</small>
      </span>
      {said && (
        <Cell tone={tone} class="plg-said">
          <span>{said}</span>
        </Cell>
      )}
      <span class="pls-k" title={at.kinds}>
        {at.kinds}
      </span>
      <span class="plg-act" onClick={(event) => event.stopPropagation()}>
        {doing ? (
          <Doing text={doing} />
        ) : (
          <>
            {failed && <RetryButton odd={failed} disabled={busy} />}
            {/* 来源里有新版本的给按钮；没有的在菜单里 */}
            {row.update && row.newer && (
              <Btn disabled={busy} onClick={() => void updateAsked(row.name)}>
                {t("更新")}
              </Btn>
            )}
            {!row.settings && <span class="plg-set none" />}
            {row.settings && (
              <button class="ib plg-ib plg-set" title={t("设置…")} disabled={busy} onClick={() => pluginDialog("settings", row.name)}>
                <Icon name="gear" />
              </button>
            )}
            <span class="plg-sw">
              <PluginHosts row={row} busy={busy} />
            </span>
          </>
        )}
        <PluginMenuButton row={row} />
      </span>
    </ListRow>
  );
}

function Installed() {
  const live = link.value.phase === "live";
  const now = plugins.value;
  const odds = hostsBoard()?.odds ?? [];
  const rows = now?.view?.rows ?? [];
  // 别的主机上装了、这台还没装上的
  const coming = now?.view ? odds.filter((odd) => odd.key.startsWith("plg:") && !rows.some((row) => `plg:${row.name}` === odd.key)) : [];
  const view = draw();
  // 正在装的还不知道是什么用途：只在没筛、没搜的时候列
  const whole = !view || (view.tag === "" && query.value.trim() === "");
  const list = (
    <List>
      {!now && <Nothing>{live ? t("正在读取…") : t("主机未连接")}</Nothing>}
      {now?.error && <Nothing>{now.error}</Nothing>}
      {view?.empty && <Nothing>{view.empty}</Nothing>}
      {view?.rows.map((at) => {
        const row = rows.find((one) => one.name === at.name);
        return row && <Row key={at.name} row={row} at={at} odd={odds.find((odd) => odd.key === `plg:${at.name}`)} />;
      })}
      {whole && coming.map((odd) => (
        <ListRow key={odd.key} class="plg">
          <span class="ly-words">
            <b>{odd.name}</b>
          </span>
          {odd.failed ? (
            <>
              <Cell tone="bad" class="plg-said">
                <span>{odd.text}</span>
              </Cell>
              <RetryButton odd={odd} disabled={!live} />
            </>
          ) : (
            <Doing text={odd.text} />
          )}
        </ListRow>
      ))}
    </List>
  );
  if (!view || rows.length === 0) return list;
  return (
    <div class={view.bar ? "pls-picking" : ""}>
      <BatchNoteView note={view.note} />
      <div class="pls-tags">
        {view.tags.map((one) => (
          <PickChip key={one.id} text={one.label} count={one.count} on={one.id === view.tag} onClick={() => (tag.value = one.id)} />
        ))}
      </div>
      {list}
    </div>
  );
}

export function PluginsSection(props: { view?: "store" | "installed"; plugin?: string; source?: string }) {
  useSync();
  const live = link.value.phase === "live";
  // 回到这一页、重连上：再读一遍（命令行可能装过、改过，文件可能变了）
  useEffect(() => {
    void loadPlugins();
  }, [live, generation.value]);
  // 不在插件库里更新的，没成的原因弹出来说（插件库、介绍里写在那一行）
  const store = props.view === "store" || Boolean(props.plugin);
  const failed = works.value.find((one) => one.update && one.error);
  useEffect(() => {
    if (store || !failed) return;
    fail(failed.error);
    works.value = works.value.filter((one) => one !== failed);
  }, [store, failed]);
  if (props.plugin) return <PluginIntro key={`${props.plugin} ${props.source ?? ""}`} name={props.plugin} source={props.source ?? ""} from={props.view ?? "installed"} />;
  const busy = pluginsBusy.value;
  const newer = (plugins.value?.view?.rows ?? []).filter((row) => row.update && row.newer).map((row) => row.name);
  const updating = works.value.some((one) => one.update && !one.error);
  const host = core();
  const side = (
    <>
      {store ? (
        <StoreTools />
      ) : (
        <>
          {newer.length > 1 && (
            <Aside busy={updating} disabled={!live || updating} onClick={() => void updateAllAsked(newer)}>
              {tf("全部更新 {n}", { n: newer.length })}
            </Aside>
          )}
          <Aside disabled={!live || busy} onClick={() => void runPlugin("plugin.outdated", {})}>
            {t("检查更新")}
          </Aside>
        </>
      )}
      <CreateButton text={t("安装插件…")} disabled={!live || busy} onClick={() => void installAsked()} />
    </>
  );
  // 分栏、搜索不跟着滚
  const bar = (
    <>
      <div class="seg">
        <button class={store ? "" : "on"} aria-pressed={!store} onClick={() => go("/manage/plugins")}>
          {t("已安装")}
        </button>
        <button class={store ? "on" : ""} aria-pressed={store} onClick={() => go("/manage/plugins/store")}>
          {t("插件库")}
        </button>
      </div>
      {store ? <StoreBar /> : (plugins.value?.view?.rows.length ?? 0) > 0 && <FindField />}
      {!store && host && can("plugin_auto") && (
        <label class="plg-auto" title={t("官方插件有新版本时自动更新。来自其他来源的需手动更新。")}>
          {t("自动更新|开关")}
          <Switch small on={host.plugin_auto()} label={t("自动更新|开关")} disabled={!live} onChange={(on) => void attempt(() => call("state.apply", { ops: JSON.parse(host.set_plugin_auto(on)) as unknown[] }))} />
        </label>
      )}
    </>
  );
  return (
    <PrefPage key={store ? "store" : "installed"} title={t("插件|列表")} note={store ? storeWhen() : undefined} side={side} bar={bar} foot={store ? <StoreFoot /> : <InstalledFoot />} back="/settings" wide>
      {store ? <StoreList /> : <Installed />}
    </PrefPage>
  );
}
