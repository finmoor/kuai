// 插件的几个对话框：启用前的确认、设置、复制到其他主机、日志、卸载。挂在外壳上，「插件」页、插件页面、标签的菜单
// 都从这里打开。更新、停用、卸载、改设置会断开它正开着的连接、页面：先说清楚断开哪些。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { plugin_store_ask, plugin_store_ask_all, plugin_using_note, plugin_using_text } from "./core/fr_web";
import { t } from "./i18n";
import { BatchAsk } from "./pluginBatch";
import { PluginLogDialog } from "./PluginLog";
import { formCells, formSubmit, PluginForm, typedOf } from "./PluginForm";
import { viewTabs } from "./pluginOpen";
import { plugins, pluginsRaw, runPlugin, updatePlugin, updatePlugins, type Confirm, type PluginRow } from "./plugins";
import { call } from "./state";
import { useSync, withAlso } from "./sync";
import { confirm, Dialog, reason } from "./ui";

type Kind = "enable" | "settings" | "log" | "remove";

/** 弹着的那一个 */
const now = signal<{ kind: Kind; name: string } | null>(null);

export function pluginRow(name: string): PluginRow | undefined {
  return plugins.value?.view?.rows.find((row) => row.name === name);
}

/** 打开插件 `name` 的一个对话框。 */
export function pluginDialog(kind: Kind, name: string): void {
  const asks = pluginRow(name)?.enable;
  // 内置的不用确认
  if (kind === "enable" && asks && !asks.confirm) return void enable(name, "");
  now.value = { kind, name };
}

export function pluginDialogOpen(): boolean {
  return now.value !== null;
}

export function PluginDialogs() {
  if (!now.value) return <BatchAsk />;
  const { kind, name } = now.value;
  const row = pluginRow(name);
  const close = () => (now.value = null);
  const key = `${kind} ${name}`;
  if (kind === "enable" && row?.enable?.confirm) return <EnableDialog key={key} name={name} ask={row.enable.confirm} onClose={close} />;
  if (kind === "settings" && row?.settings) return <SettingsDialog key={key} name={name} ask={row.settings} onClose={close} />;
  if (kind === "remove" && row?.remove) return <RemoveDialog key={key} name={name} ask={row.remove} onClose={close} />;
  if (kind === "log") return <PluginLogDialog key={key} name={name} onClose={close} />;
  return null;
}

/** 插件 `name` 现在开着的（`plugin.using`）原样；问不到当作没有。 */
async function usingOf(name: string): Promise<string> {
  try {
    return JSON.stringify(await call("plugin.using", { plugin: name }));
  } catch (err) {
    console.warn("plugin.using", reason(err));
    return '{"items":[]}';
  }
}

/** 有开着的才先问一句。 */
export async function mayClose(name: string, what: "update" | "disable"): Promise<boolean> {
  const ask = JSON.parse(plugin_store_ask(pluginsRaw.value, name, what, await usingOf(name))) as { title: string; body: string; button: string } | null;
  return !ask || (await confirm({ title: ask.title, body: ask.body, action: ask.button }));
}

/** 在各台主机上都停用。 */
export async function disablePlugin(name: string): Promise<void> {
  if (await mayClose(name, "disable")) await runPlugin("plugin.disable", { name });
}

/** 更新插件 `name`；没成的原因写在它那一行、介绍里。 */
export async function updateAsked(name: string): Promise<void> {
  if (await mayClose(name, "update")) await updatePlugin(name);
}

/** 一起更新，一个一个来；要断开连接的合在一起先问一句。 */
export async function updateAllAsked(names: string[]): Promise<void> {
  const using = await Promise.all(names.map(usingOf));
  const ask = JSON.parse(plugin_store_ask_all(names.length, using)) as { title: string; body: string; button: string } | null;
  if (ask && !(await confirm({ title: ask.title, body: ask.body, action: ask.button }))) return;
  await updatePlugins(names);
}

/** 启用；必填的设置还没填的，接着打开它。 */
async function enable(name: string, digest: string): Promise<void> {
  await runPlugin("plugin.enable", { name, digest });
  if (pluginRow(name)?.settings?.lacks && !pluginDialogOpen()) pluginDialog("settings", name);
}

/** 启用前的确认：它能做什么、怎么运行、从哪来。回车不算，要点「启用」。 */
function EnableDialog(props: { name: string; ask: Confirm; onClose: () => void }) {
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
            void enable(props.name, ask.digest);
          }}
        >
          {t("启用")}
        </button>
      </div>
    </Dialog>
  );
}

/** 打开时问一次插件 `name` 有没有开着的，写成 `text` 说的那种；问到以前是空的。 */
function useUsing(name: string, text: (using: string) => string): string {
  const [said, setSaid] = useState("");
  useEffect(() => {
    let gone = false;
    void usingOf(name).then((using) => !gone && setSaid(text(using)));
    return () => {
      gone = true;
    };
  }, [name]);
  return said;
}

/** 卸载前的确认：删什么；它存过数据的多一个勾选项（默认不删）。回车不算。 */
function RemoveDialog(props: { name: string; ask: NonNullable<PluginRow["remove"]>; onClose: () => void }) {
  const { ask } = props;
  useSync();
  const [data, setData] = useState(false);
  const closes = useUsing(props.name, plugin_using_text);
  return (
    <Dialog title={ask.title} onClose={props.onClose} width={460}>
      <p class="dbody">
        {closes}
        {pluginRow(props.name)?.alone ? ask.body : withAlso(ask.body)}
      </p>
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

/** 「设置」：清单里声明的几样；存下后插件照新的重新起。 */
function SettingsDialog(props: { name: string; ask: NonNullable<PluginRow["settings"]>; onClose: () => void }) {
  const { ask } = props;
  const [cells] = useState(() => formCells(ask.fields, ask.values, ask.set));
  const [typed, setTyped] = useState(() => typedOf(cells));
  const [error, setError] = useState("");
  const note = useUsing(props.name, plugin_using_note);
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
          {note && <span class="pls-note">{note}</span>}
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
