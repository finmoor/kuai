// 管理此主机 → 托管平台（同电脑版 fr-app/src/forges_page.rs）：各主机名是哪种平台，令牌、接口的地址，用到它的仓库、
// 能不能用。添加、修改、指定平台的对话框在合并请求页、「在网页上查看」也开。
import { useEffect, useMemo, useState } from "preact/hooks";
import { forge_guess } from "./core/fr_web";
import {
  board,
  checking,
  deleteForge,
  loadForges,
  openSite,
  setForge,
  siteDialog,
  siteLines,
  type ForgeBoard,
  type ForgeKind,
  type SiteDialog,
  type SiteLine,
} from "./forge";
import { nameOf } from "./gitState";
import { t, tf } from "./i18n";
import { Cell, CreateButton } from "./lay";
import { pluginRow } from "./PluginDialogs";
import { formCells, FormRow, formSubmit, PluginForm, sourceOf, typedOf, type Typed } from "./PluginForm";
import { forgePlugin, loadListing } from "./pluginListing";
import { introUrl } from "./PluginStore";
import { loadPlugins } from "./plugins";
import { Btn, Drop, List, ListRow, Nothing, PrefPage, RefreshButton } from "./prefs";
import { generation, go, link } from "./state";
import { SyncButton, useSync, withAlso } from "./sync";
import { autofocus, Cancel, confirm, Dialog, reason, useChanged } from "./ui";
import "./forge.css";

/** 正填着的：哪种平台，各种平台的几格（换来换去都在）。 */
function useSite(open: SiteDialog, host: string) {
  const { kinds, sites } = open.board;
  const site = sites.find((one) => one.host === open.host);
  const [picked, setPicked] = useState(site?.forge ?? "");
  const [typed, setTyped] = useState<Record<string, Typed>>({});
  // 还没选的照主机名猜，跟着填的变
  const key = picked || forge_guess(host, JSON.stringify(kinds));
  const kind = kinds.find((one) => one.key === key);
  const [cells, fields, set] = useMemo(() => {
    const own = site && site.forge === key;
    const fields = kind?.fields ?? [];
    const set = (own && site.set) || [];
    return [formCells(fields, (own && site.values) || {}, set), fields, set] as const;
  }, [kind, site]);
  const now = typed[key] ?? typedOf(cells);
  return {
    kinds,
    kind,
    key,
    changed: useChanged([host, picked, typed]),
    pick: setPicked,
    values: () => formSubmit(fields, now, set),
    form: cells.length > 0 && (
      <PluginForm
        key={key}
        cells={cells}
        typed={now}
        stack
        source={sourceOf("forge", key, open.host || undefined)}
        refs
        onChange={(next) => setTyped((all) => ({ ...all, [key]: next }))}
      />
    ),
  };
}

/** 只能打开网页的平台，插件库里有认得它的插件：没装的去装，装着没启用的去管理。 */
function pluginFor(kind?: ForgeKind): { name: string; had: boolean; url: string } | null {
  if (!kind || (kind.features?.length ?? 0) > 0) return null;
  const one = forgePlugin(kind.name);
  if (!one) return null;
  const had = !!pluginRow(one.name);
  return { name: one.name, had, url: had ? introUrl("installed", one.name) : introUrl("store", one.name, one.source) };
}

/** 只能打开网页的平台说一声。 */
function OnlyWeb(props: { kind?: ForgeKind; onLeave: () => void }) {
  const { kind } = props;
  if (!kind || (kind.features?.length ?? 0) > 0) return null;
  const plugin = pluginFor(kind);
  return (
    <p class="dbody px-only">
      {kind.key === "other" ? t("仅支持打开仓库首页。") : t("仅支持打开网页。")}
      {plugin && (
        <button
          type="button"
          class="lk"
          onClick={() => {
            props.onLeave();
            go(plugin.url);
          }}
        >
          {plugin.had ? t("管理插件") : tf("安装插件「{name}」", { name: plugin.name })}
        </button>
      )}
    </p>
  );
}

/** 添加一个、改一个。 */
function SiteForm(props: { open: SiteDialog; close: (forge: string | null) => void }) {
  const { open, close } = props;
  useSync();
  const fresh = open.kind === "add";
  useEffect(() => void loadListing(false), []);
  const [host, setHost] = useState(open.host);
  const form = useSite(open, host);
  const [waiting, setWaiting] = useState(false);
  const [bad, setBad] = useState("");
  const saved = open.board.sites.some((one) => one.host === open.host && one.saved);
  const act = async (what: () => Promise<void>, forge: string | null) => {
    if (waiting) return;
    setBad("");
    setWaiting(true);
    try {
      await what();
      close(forge);
      void loadForges(true);
    } catch (err) {
      setBad(reason(err));
      setWaiting(false);
    }
  };
  const save = () => {
    if (!host.trim() || !form.key) return;
    void act(async () => setForge(host.trim(), form.key, form.values()), form.key);
  };
  const remove = async () => {
    const ok = await confirm({
      title: t("删除托管平台？"),
      body: withAlso(`frg:${open.host}`, tf("将删除 {host} 的设置和令牌，此操作无法撤销。", { host: open.host })),
      action: t("删除"),
      danger: true,
    });
    if (ok) void act(() => deleteForge(open.host), null);
  };
  return (
    <Dialog title={fresh ? t("添加托管平台") : tf("编辑 {host}", { host: open.host })} onClose={() => close(null)} width={480} closable={!waiting} changed={form.changed} class="mdlg">
      <form
        class="px-form"
        onSubmit={(event) => {
          event.preventDefault();
          save();
        }}
      >
        <div class="pfm stack">
          {fresh && (
            <FormRow label={t("网址")}>
              <input
                class="field"
                ref={autofocus}
                aria-label={t("网址")}
                spellcheck={false}
                placeholder={t("例如 git.example.com")}
                value={host}
                onInput={(event) => setHost(event.currentTarget.value)}
              />
            </FormRow>
          )}
          <FormRow label={t("平台")}>
            <Drop
              label={t("平台")}
              text={form.kind?.name}
              items={() => form.kinds.map((one) => ({ text: one.name, on: one.key === form.key, run: () => form.pick(one.key) }))}
            />
          </FormRow>
        </div>
        {form.form}
        <OnlyWeb kind={form.kind} onLeave={() => close(null)} />
        {bad && <p class="dbad">{bad}</p>}
        <div class="dbtns">
          {saved && (
            <button type="button" class="btn ghost dgr px-left" disabled={waiting} onClick={() => void remove()}>
              {t("删除")}
            </button>
          )}
          <Cancel disabled={waiting} />
          <button class="btn pri" disabled={waiting || !host.trim()}>
            {fresh ? t("添加") : t("保存")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** 头一次用到 `host`：问是哪种平台，要令牌的顺手填上。 */
function AskForge(props: { open: SiteDialog; close: (forge: string | null) => void }) {
  const { open, close } = props;
  const form = useSite(open, open.host);
  const [waiting, setWaiting] = useState(false);
  const [bad, setBad] = useState("");
  const save = async () => {
    if (waiting || !form.key) return;
    setBad("");
    setWaiting(true);
    try {
      await setForge(open.host, form.key, form.values());
      close(form.key);
    } catch (err) {
      setBad(reason(err));
      setWaiting(false);
    }
  };
  return (
    <Dialog title={tf("{host} 使用哪种托管平台？", { host: open.host })} onClose={() => close(null)} width={480} closable={!waiting} changed={form.changed} class="mdlg">
      <p class="dbody">{t("「其他」仅支持打开仓库首页。")}</p>
      <form
        class="px-form"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <div class="dopts px-fl" role="radiogroup">
          {form.kinds.map((one) => (
            <button
              key={one.key}
              type="button"
              role="radio"
              aria-checked={one.key === form.key}
              class={`dopt ${one.key === form.key ? "on" : ""}`}
              onClick={() => form.pick(one.key)}
            >
              <i class="radio" />
              <span>
                <b>{one.name}</b>
              </span>
            </button>
          ))}
        </div>
        {form.form}
        {bad && <p class="dbad">{bad}</p>}
        <div class="dbtns">
          <Cancel disabled={waiting} />
          <button class="btn pri" disabled={waiting}>
            {t("确定")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** 开着的那一个，挂在整个窗口下。 */
export function ForgeDialogs() {
  const open = siteDialog.value;
  if (!open) return null;
  const close = (forge: string | null) => {
    siteDialog.value = null;
    open.done?.(forge);
  };
  return open.kind === "ask" ? <AskForge key={open.host} open={open} close={close} /> : <SiteForm key={open.host} open={open} close={close} />;
}

/** 一个主机名：哪种平台，哪几个仓库用到它（悬停看目录），能不能用。 */
function SiteRow(props: { site: SiteLine; off: boolean; plugin: ReturnType<typeof pluginFor> }) {
  const { site, off, plugin } = props;
  const small = [site.name, site.repos.map(nameOf).join(t("、"))].filter(Boolean).join(" · ");
  const edit = () => void openSite("edit", site.host);
  return (
    <ListRow class="px-site">
      <span class="ly-words">
        <b>{site.host}</b>
        <small title={site.repos.join("\n") || small}>{small}</small>
      </span>
      <Cell tone={site.tone === "warn" || site.tone === "bad" ? site.tone : undefined}>
        <span title={site.tip || undefined}>{site.state}</span>
      </Cell>
      <span class="px-acts">
        {site.button ? (
          <Btn disabled={off} onClick={() => (site.fix === "plugins" ? go("/manage/plugins") : edit())}>
            {site.button}
          </Btn>
        ) : (
          plugin && (
            <Btn disabled={off} onClick={() => go(plugin.url)}>
              {plugin.had ? t("管理插件") : t("安装插件…")}
            </Btn>
          )
        )}
        <Btn disabled={off} onClick={edit}>
          {t("编辑…")}
        </Btn>
      </span>
    </ListRow>
  );
}

export function ForgesSection() {
  const live = link.value.phase === "live";
  // 进来、重连上：先列出来，再逐个试登录
  useEffect(() => {
    if (!live) return;
    void loadForges().then((now) => now && loadForges(true));
    void loadPlugins();
    void loadListing(false);
  }, [live, generation.value]);
  const now = board.value;
  const off = !live;
  const rows = now?.now ? siteLines(now.now) : [];
  const kindOf = (all: ForgeBoard, host: string) =>
    all.kinds.find((one) => one.key === all.sites.find((site) => site.host === host)?.forge);
  const side = (
    <>
      <SyncButton of="forges" />
      <RefreshButton busy={checking.value} disabled={off || checking.value} onClick={() => void loadForges(true)} />
      <CreateButton text={t("添加…")} disabled={off || !now?.now} onClick={() => void openSite("add")} />
    </>
  );
  return (
    <PrefPage title={t("托管平台")} side={side} back="/manage" wide>
      <List>
        {!now && <Nothing>{live ? t("正在读取…") : t("主机未连接")}</Nothing>}
        {now?.error && <Nothing>{now.error}</Nothing>}
        {now?.now && rows.length === 0 && <Nothing>{t("暂无托管平台")}</Nothing>}
        {now?.now && rows.map((site) => <SiteRow key={site.host} site={site} off={off} plugin={pluginFor(kindOf(now.now!, site.host))} />)}
      </List>
    </PrefPage>
  );
}
