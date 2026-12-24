// 管理此主机 → 插件（同电脑版 fr-app/src/plugins_page.rs）：「已安装」是此主机上的插件，启用（先确认）、停用、
// 更新、设置、复制、卸载；「插件库」和介绍在 PluginStore.tsx。
import { useEffect } from "preact/hooks";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t } from "./i18n";
import { disablePlugin, pluginDialog, updateAsked } from "./PluginDialogs";
import { PluginSources } from "./PluginSources";
import { introUrl, PluginIntro, StoreList, StoreTools } from "./PluginStore";
import { loadPlugins, plugins, pluginsBusy, runPlugin, works, type PluginRow } from "./plugins";
import { generation, go, link, narrow, otherHosts } from "./state";
import { fail, input, menu, type MenuEntry } from "./ui";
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

/** 一个装着的插件能做的，都在这里；行里、介绍里另给常用的几个按钮。 */
function rowMenu(row: PluginRow): MenuEntry[] {
  const items: MenuEntry[] = [];
  if (row.settings) items.push({ text: t("设置…"), run: () => pluginDialog("settings", row.name) });
  if (row.disable) items.push({ text: t("停用"), run: () => void disablePlugin(row.name) });
  if (row.update) items.push({ text: t("更新"), run: () => void updateAsked(row.name) });
  if (row.copy && otherHosts().length > 0) items.push({ text: t("复制到…"), run: () => pluginDialog("copy", row.name) });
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
      class={props.big ? "ib" : "ib sm"}
      title={t("更多")}
      aria-label={t("更多")}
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

function Row(props: { row: PluginRow }) {
  const { row } = props;
  const work = works.value.find((one) => one.name === row.name);
  const working = work !== undefined && !work.error;
  const busy = pluginsBusy.value || working || link.value.phase !== "live";
  return (
    <div class="trw">
      <span class="plc-name">
        <span class="plg-name">
          <b title={row.name}>
            {row.builtin ? (
              row.name
            ) : (
              <button class="pls-lk" onClick={() => go(introUrl("installed", row.name))}>
                {row.name}
              </button>
            )}
          </b>
          <code>{row.version}</code>
          {row.resident && <span class="plg-chip plg-stay">{row.resident}</span>}
          {row.newer && <span class="plg-new">{row.newer}</span>}
        </span>
        {row.source && (
          <code class="plg-src" title={row.source}>
            {row.source}
          </code>
        )}
      </span>
      <span class="plc-prog" title={row.program}>
        {row.program}
      </span>
      <span class="plc-grp" title={row.groups}>
        {row.groups}
      </span>
      <span class="plc-st">
        <span class={`plg-chip ${row.tone}`} title={row.state}>
          {row.state}
        </span>
        {row.note && (
          <small class="plg-note" title={row.note}>
            {row.note}
          </small>
        )}
      </span>
      <span class="plc-act">
        {working ? (
          <span class="pls-no">
            <i class="spin sm" />
            {t("正在更新…")}
          </span>
        ) : (
          <>
            {row.enable && (
              <button class={`btn sm ${row.enable.primary ? "pri" : ""}`} disabled={busy} onClick={() => pluginDialog("enable", row.name)}>
                {row.enable.label}
              </button>
            )}
            {row.update && row.newer && (
              <button class="btn sm pri" disabled={busy} onClick={() => void updateAsked(row.name)}>
                {t("更新")}
              </button>
            )}
            {row.settings && (
              <button class="btn sm pls-sec" disabled={busy} onClick={() => pluginDialog("settings", row.name)}>
                {t("设置")}
              </button>
            )}
            {row.disable && (
              <button class="btn sm pls-sec" disabled={busy} onClick={() => void disablePlugin(row.name)}>
                {t("停用")}
              </button>
            )}
          </>
        )}
        <PluginMenuButton row={row} />
      </span>
    </div>
  );
}

function Installed() {
  const live = link.value.phase === "live";
  const now = plugins.value;
  return (
    <div class="tbl2 aitbl plgtbl plgmine">
      <div class="trw h">
        <span class="plc-name">{t("名称")}</span>
        <span class="plc-prog">{t("用途")}</span>
        <span class="plc-grp">{t("提供")}</span>
        <span class="plc-st">{t("状态")}</span>
        <span class="plc-act" />
      </div>
      {!now && <div class="ai-msg">{live ? t("正在读取…") : t("主机未连接")}</div>}
      {now?.error && <div class="ai-msg">{now.error}</div>}
      {now?.view?.rows.map((row) => <Row key={row.name} row={row} />)}
    </div>
  );
}

export function PluginsSection(props: { view?: "store" | "installed"; plugin?: string; source?: string }) {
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
  if (props.plugin) {
    return (
      <div key="intro" class="pg mpg mprog">
        <PluginIntro key={`${props.plugin} ${props.source ?? ""}`} name={props.plugin} source={props.source ?? ""} from={props.view ?? "installed"} />
      </div>
    );
  }
  const busy = pluginsBusy.value;
  const check = () => void runPlugin("plugin.outdated", {});
  // 窄屏的页头放不下字：只留图标
  const tool = (icon: "rotate" | "plus", text: string, run: () => void) => (
    <button class="ib sm" title={text} aria-label={text} disabled={!live || busy} onClick={run}>
      <Icon name={icon} />
    </button>
  );
  return (
    // 和介绍页各是各的框：换过去时先拆页头，共用一个框的话滚动位置会跟着挪
    <div key="list" class="pg mpg mprog">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("插件|列表")}
        <span class="seg pls-seg">
          <button class={store ? "" : "on"} aria-pressed={!store} onClick={() => go("/manage/plugins")}>
            {t("已安装")}
          </button>
          <button class={store ? "on" : ""} aria-pressed={store} onClick={() => go("/manage/plugins/store")}>
            {t("插件库")}
          </button>
        </span>
        <span class="sp" />
        {store && <StoreTools />}
        {narrow.value ? (
          <>
            {!store && tool("rotate", t("检查更新"), check)}
            {tool("plus", t("安装插件…"), () => void installAsked())}
          </>
        ) : (
          <>
            {!store && (
              <button class="btn sm ghost" disabled={!live || busy} onClick={check}>
                {t("检查更新")}
              </button>
            )}
            <button class="btn sm" disabled={!live || busy} onClick={() => void installAsked()}>
              <Icon name="plus" />
              {t("安装插件…")}
            </button>
          </>
        )}
      </h2>
      {store ? <StoreList /> : <Installed />}
      {store && <PluginSources />}
    </div>
  );
}
