// 管理此主机 → 插件（同电脑版 fr-app/src/plugins_page.rs）：此主机上的插件，安装、启用（先确认）、停用、更新、卸载。
import { useEffect, useState } from "preact/hooks";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t } from "./i18n";
import { PluginCopyDialog } from "./PluginCopy";
import { formCells, formSubmit, PluginForm, typedOf } from "./PluginForm";
import { viewTabs } from "./pluginOpen";
import { loadPlugins, plugins, pluginsBusy, runPlugin, type Confirm, type PluginRow } from "./plugins";
import { generation, link, narrow, otherHosts } from "./state";
import { Dialog, input, reason } from "./ui";

/** 启用前的确认：它能做什么、怎么运行、从哪来。回车不算，要点「启用」。 */
export function EnableDialog(props: { name: string; ask: Confirm; onClose: () => void }) {
  const { ask } = props;
  return (
    <Dialog title={ask.title} onClose={props.onClose} width={520}>
      <p class="dbody plg-lead">{ask.lead}</p>
      <ul class="plg-pts">
        {ask.points.map((point) => (
          <li key={point}>{point}</li>
        ))}
      </ul>
      <div class="plg-kv">
        {ask.run && (
          <>
            <span>{t("运行")}</span>
            <code>{ask.run}</code>
          </>
        )}
        {ask.source && (
          <>
            <span>{t("来源")}</span>
            <code>{ask.source}</code>
          </>
        )}
      </div>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button
          class="btn pri"
          onClick={() => {
            props.onClose();
            void runPlugin("plugin.enable", { name: props.name, digest: ask.digest });
          }}
        >
          {t("启用")}
        </button>
      </div>
    </Dialog>
  );
}

async function add(): Promise<void> {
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

/** 卸载前的确认：删什么；它存过数据的多一个勾选项（默认不删）。回车不算。 */
function RemoveDialog(props: { name: string; ask: NonNullable<PluginRow["remove"]>; onClose: () => void }) {
  const { ask } = props;
  const [data, setData] = useState(false);
  return (
    <Dialog title={ask.title} onClose={props.onClose} width={460}>
      <p class="dbody">{ask.body}</p>
      {ask.data && (
        <label class="plg-data">
          <input type="checkbox" checked={data} onChange={() => setData(!data)} />
          {ask.data}
        </label>
      )}
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button
          class="btn dgr"
          onClick={() => {
            props.onClose();
            void runPlugin("plugin.remove", { name: props.name, data });
          }}
        >
          {t("卸载")}
        </button>
      </div>
    </Dialog>
  );
}

/** 「设置」：清单里声明的几样；存下后插件下次用到时照新的起。 */
export function SettingsDialog(props: { name: string; ask: NonNullable<PluginRow["settings"]>; onClose: () => void }) {
  const { ask } = props;
  const [cells] = useState(() => formCells(ask.fields, ask.values, ask.set));
  const [typed, setTyped] = useState(() => typedOf(cells));
  const [error, setError] = useState("");
  const save = () => {
    try {
      const values = formSubmit(ask.fields, typed, ask.set);
      props.onClose();
      void runPlugin("plugin.configure", { name: props.name, values });
    } catch (err) {
      setError(reason(err));
    }
  };
  return (
    <Dialog title={ask.title} onClose={props.onClose} width={520}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          save();
        }}
      >
        <PluginForm
          cells={cells}
          typed={typed}
          source={{ plugin: props.name, of: "setting" }}
          refs={!viewTabs("secret").some((one) => one.plugin === props.name)}
          onChange={(next) => {
            setTyped(next);
            setError("");
          }}
        />
        {error && <p class="dbody plg-bad">{error}</p>}
        <div class="dbtns">
          <button type="button" class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button type="submit" class="btn pri">
            {t("保存")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

export function PluginsSection() {
  const live = link.value.phase === "live";
  // 回到这一页、重连上：再读一遍（命令行可能装过、改过，文件可能变了）
  useEffect(() => {
    void loadPlugins();
  }, [live, generation.value]);
  const [asking, setAsking] = useState<PluginRow | null>(null);
  const [removing, setRemoving] = useState<PluginRow | null>(null);
  const [setting, setSetting] = useState<PluginRow | null>(null);
  const [copying, setCopying] = useState<string | null>(null);
  const now = plugins.value;
  const busy = pluginsBusy.value;
  return (
    <div class="pg mpg mprog">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("插件|列表")}
        <small class="ai-node plg-sub">{t("插件为 AI 程序提供对话功能。另装的插件需确认后才会运行。")}</small>
        <span class="sp" />
        <button class="btn sm ghost" disabled={!live || busy} onClick={() => void runPlugin("plugin.outdated", {})}>
          {t("检查更新")}
        </button>
        <button class="btn sm" disabled={!live || busy} onClick={() => void add()}>
          <Icon name="plus" />
          {t("安装插件…")}
        </button>
      </h2>
      <div class="tbl2 aitbl plgtbl">
        <div class="trw h">
          <span class="plc-name">{t("名称")}</span>
          <span class="plc-prog">{t("程序")}</span>
          <span class="plc-grp">{t("提供")}</span>
          <span class="plc-st">{t("状态")}</span>
          <span class="plc-act" />
        </div>
        {!now && <div class="ai-msg">{live ? t("正在读取…") : t("主机未连接")}</div>}
        {now?.error && <div class="ai-msg">{now.error}</div>}
        {now?.view?.rows.map((row) => (
          <div key={row.name} class="trw">
            <span class="plc-name">
              <span class="plg-name">
                <b title={row.name}>{row.name}</b>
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
              <span class={`plg-chip ${row.tone}`}>{row.state}</span>
              {row.note && (
                <small class="plg-note" title={row.note}>
                  {row.note}
                </small>
              )}
            </span>
            <span class="plc-act">
              {row.enable && (
                <button class={`btn sm ${row.enable.primary ? "pri" : ""}`} disabled={busy} onClick={() => setAsking(row)}>
                  {row.enable.label}
                </button>
              )}
              {row.settings && (
                <button class="btn sm" disabled={busy} onClick={() => setSetting(row)}>
                  {t("设置")}
                </button>
              )}
              {row.disable && (
                <button class="btn sm" disabled={busy} onClick={() => void runPlugin("plugin.disable", { name: row.name })}>
                  {t("停用")}
                </button>
              )}
              {row.update && (
                <button class={`btn sm ${row.newer ? "pri" : "ghost"}`} disabled={busy} onClick={() => void runPlugin("plugin.update", { name: row.name })}>
                  {t("更新")}
                </button>
              )}
              {row.copy && otherHosts().length > 0 && (
                <button class="btn sm ghost" disabled={busy} onClick={() => setCopying(row.name)}>
                  {t("复制到…")}
                </button>
              )}
              {row.remove && (
                <button class="btn sm ghost" disabled={busy} onClick={() => setRemoving(row)}>
                  {t("卸载")}
                </button>
              )}
            </span>
          </div>
        ))}
      </div>
      {asking?.enable && <EnableDialog name={asking.name} ask={asking.enable.confirm} onClose={() => setAsking(null)} />}
      {setting?.settings && <SettingsDialog name={setting.name} ask={setting.settings} onClose={() => setSetting(null)} />}
      {copying && <PluginCopyDialog name={copying} onClose={() => setCopying(null)} />}
      {removing?.remove && <RemoveDialog name={removing.name} ask={removing.remove} onClose={() => setRemoving(null)} />}
    </div>
  );
}
