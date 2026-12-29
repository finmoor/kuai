// 「插件」页的批量安装、启用（同电脑版）：勾选、底部那一条、一起确认、做完以后的那一条。插件库和「已安装」共用一份，
// 先后、写什么都由核心定（`fr_front::batch`），这里只画、发请求。主机换了整页重开，不用按主机分。
import { signal } from "@preact/signals";
import { PluginBatch } from "./core/fr_web";
import { t } from "./i18n";
import { Icon } from "./icons";
import { Strip } from "./lay";
import { ViewIcon } from "./PluginBlocks";
import { pluginDialog } from "./PluginDialogs";
import { here, listing, NONE } from "./pluginListing";
import { plugins, pluginsBusy, pluginsRaw, stepPlugin, works } from "./plugins";
import { link } from "./state";
import { Dialog, reason } from "./ui";

/** 一行的勾选框（同公用层 `StorePick`）：`act` 是空的不能勾。 */
export interface StorePick {
  act: string;
  on: boolean;
  tip: string;
}
export interface BatchBar {
  text: string;
  busy: boolean;
  main: string;
  only: string;
  all: string;
  rest: { name: string; source: string }[];
}
export interface BatchNote {
  lines: string[];
  lacks_text: string;
  lacks: string[];
}
interface BatchConfirm {
  title: string;
  lead: string;
  items: { name: string; icon: string; version: string; lead: string; points: string[]; run: string; source: string; digest: string }[];
  button: string;
}

let made: PluginBatch | null = null;
const batch = () => (made ??= new PluginBatch());
/** 勾选、做到哪变了，加一 */
const turn = signal(0);
/** 等着确认的 */
const asking = signal<BatchConfirm | null>(null);

function touch(): void {
  asking.value = JSON.parse(batch().confirm()) as BatchConfirm | null;
  turn.value++;
}

/** 核心要的四样：目录、装着的、正在装的、主机。 */
function now(): [string, string, string, string] {
  return [listing.value || NONE, pluginsRaw.value || NONE, JSON.stringify(works.value), here()];
}

export function drawStore<T>(query: string, tag: string, source: string): T {
  void turn.value;
  return JSON.parse(batch().store(...now(), query, tag, source)) as T;
}

export function drawInstalled<T>(query: string, tag: string): T {
  void turn.value;
  return JSON.parse(batch().installed(...now(), query, tag)) as T;
}

/** 一个一个做，到要确认、做完为止。做的时候别的改动都等着。 */
async function run(): Promise<void> {
  pluginsBusy.value = true;
  try {
    for (;;) {
      const next = JSON.parse(batch().next(pluginsRaw.value || NONE)) as { method: string; params: object } | null;
      touch();
      if (!next) return;
      batch().done(await stepPlugin(next.method, next.params));
    }
  } catch (err) {
    console.error("plugin batch", reason(err));
  } finally {
    pluginsBusy.value = false;
  }
}

function start(enable: boolean): void {
  if (pluginsBusy.value) return;
  batch().start(enable, ...now());
  void run();
}

/** 勾选框；不能勾也没有原因的只占地方。`source`：「已安装」里的给空的。 */
export function PickBox(props: { name: string; source: string; pick: StorePick }) {
  const { pick } = props;
  if (!pick.act && !pick.tip) return <span class="pls-ck none" />;
  return (
    <button
      class={`pls-ck ${pick.on ? "on" : ""}`}
      role="checkbox"
      aria-checked={pick.on}
      aria-label={`${t("选择")} ${props.name}`}
      title={pick.tip || t("选择")}
      disabled={!pick.act || pluginsBusy.value}
      onClick={(event) => {
        event.stopPropagation();
        batch().toggle(props.name, props.source);
        touch();
      }}
    >
      <i class={`cx ${pick.on ? "on" : ""}`} />
    </button>
  );
}

/** 底部那一条：选了几个、能做什么；正在做时写做到第几个。 */
export function BatchBarView(props: { bar: BatchBar | null }) {
  const { bar } = props;
  if (!bar) return null;
  const off = pluginsBusy.value || link.value.phase !== "live";
  return (
    <div class="pls-bar" role="toolbar" aria-label={bar.text}>
      {bar.busy && <i class="spin sm" />}
      <span class="tx" aria-live="polite">
        {bar.text}
      </span>
      {!bar.busy && (
        <>
          <button class="btn pri" disabled={off} onClick={() => start(true)}>
            {bar.main}
          </button>
          {bar.only && (
            <button class="btn ghost" disabled={off} onClick={() => start(false)}>
              {bar.only}
            </button>
          )}
          {bar.all && (
            <button
              class="btn ghost"
              onClick={() => {
                batch().pick(JSON.stringify(bar.rest));
                touch();
              }}
            >
              {bar.all}
            </button>
          )}
          <button
            class="ib"
            title={t("取消选择")}
            onClick={() => {
              batch().clear();
              touch();
            }}
          >
            <Icon name="x" />
          </button>
        </>
      )}
    </div>
  );
}

/** 做完以后列表上面的一条：哪几个没成，哪几个还没填设置。 */
export function BatchNoteView(props: { note: BatchNote | null }) {
  const { note } = props;
  if (!note) return null;
  return (
    <div class="pls-warn">
      <Strip icon="triangleAlert" tone={note.lines.length > 0 ? "bad" : "warn"}>
        <span>
          {note.lines.map((line) => (
            <div key={line}>{line}</div>
          ))}
          {note.lacks.length > 0 && (
            <div class="pls-lacks">
              {note.lacks_text}
              {note.lacks.map((name) => (
                <button key={name} disabled={!plugins.value?.view?.rows.some((row) => row.name === name)} onClick={() => pluginDialog("settings", name)}>
                  {name}
                </button>
              ))}
            </div>
          )}
        </span>
        <button
          class="ib"
          title={t("关闭")}
          onClick={() => {
            batch().shut();
            touch();
          }}
        >
          <Icon name="x" />
        </button>
      </Strip>
    </div>
  );
}

/** 启用前的确认：逐个列出能做什么、怎么运行、从哪来。回车不算，要点「启用」。挂在外壳上，换了页也弹得出来。 */
export function BatchAsk() {
  const ask = asking.value;
  if (!ask) return null;
  const close = () => {
    batch().refuse();
    touch();
  };
  return (
    <Dialog title={ask.title} onClose={close} width={560}>
      {ask.lead && <p class="dbody plg-lead">{ask.lead}</p>}
      <div class="pls-asks">
        {ask.items.map((one) => (
          <section key={one.name}>
            <span class="plg-ic">
              <ViewIcon name={one.icon} />
            </span>
            <div>
              <div class="plg-n">
                <b>{one.name}</b>
                <i>{one.version}</i>
              </div>
              {one.lead && <p>{one.lead}</p>}
              {one.points.length > 0 && (
                <ul>
                  {one.points.map((point) => (
                    <li key={point}>{point}</li>
                  ))}
                </ul>
              )}
              <div class="plg-kv">
                {one.run && (
                  <>
                    <span>{t("运行")}</span>
                    <code>{one.run}</code>
                  </>
                )}
                {one.source && (
                  <>
                    <span>{t("来源")}</span>
                    <code>{one.source}</code>
                  </>
                )}
              </div>
            </div>
          </section>
        ))}
      </div>
      <div class="dbtns">
        <button class="btn" onClick={close}>
          {t("取消")}
        </button>
        <button
          class="btn pri"
          disabled={link.value.phase !== "live"}
          onClick={() => {
            batch().agree();
            asking.value = null;
            void run();
          }}
        >
          {ask.button}
        </button>
      </div>
    </Dialog>
  );
}
