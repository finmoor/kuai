// 管理此主机 → 通知（同电脑版 fr-app/src/notify_page.rs）：此主机上的事发到哪。各个通知渠道的列表，添加、编辑、
// 停用、删除、发测试通知；最近一次没发出去的写原因。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { notify_build, notify_draft, notify_toggled, notify_view } from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { FormRow, PluginForm, sourceOf, typedOf, type FormCell, type Typed } from "./PluginForm";
import { call, generation, link, narrow } from "./state";
import { autofocus, Cancel, Check, confirm, Dialog, fail, reason, useChanged } from "./ui";
import "./manageNotify.css";

/** `notify.list` 回的；内容只有核心认得，原样传。 */
type Board = object;

/** 列表的一行（同核心 `notice::Row`）。 */
interface Row {
  id: string;
  name: string;
  channel: string;
  kinds: string;
  state: string;
  tone: "" | "ok" | "warn" | "bad";
  note: string;
  enabled: boolean;
  usable: boolean;
}
/** 对话框（同核心 `notice::Draft`）。 */
interface Draft {
  id: string;
  name: string;
  channel: string;
  channels: { key: string; name: string; plugin: string; unnamed: string; cells: FormCell[] }[];
  kinds: { id: string; name: string; plugin: string; on: boolean }[];
}

/** 读到的；还没读过是 null。读到之前留着上次的。 */
const board = signal<{ now?: Board; error?: string } | null>(null);
/** 正在等主机做完一个改动、发完一条测试的：按钮灰着 */
const busy = signal(false);
/** 刚往哪个发成了测试通知 */
const sent = signal<string | null>(null);

function load(): void {
  if (link.value.phase !== "live") return;
  void call<Board>("notify.list", {}).then(
    (now) => (board.value = { now }),
    (err) => (board.value = { error: reason(err) }),
  );
}

/** 让主机做一个改动（回的是改完以后的整份）；出错说原因，再读一遍。 */
async function run(method: string, params: object): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  sent.value = null;
  try {
    board.value = { now: await call<Board>(method, params) };
  } catch (err) {
    fail(reason(err));
    load();
  } finally {
    busy.value = false;
  }
}

/** 往一个去处发一条测试的。没发出去的原因主机记在那一行，再读一遍就有，不另弹提示。 */
async function test(id: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  sent.value = null;
  try {
    board.value = { now: await call<Board>("notify.test", { id }) };
    sent.value = id;
  } catch {
    load();
  } finally {
    busy.value = false;
  }
}

async function remove(row: Row): Promise<void> {
  const ok = await confirm({
    title: t("删除通知渠道？"),
    body: tf("将删除「{name}」及其设置，此操作无法撤销。", { name: row.name }),
    action: t("删除"),
    danger: true,
  });
  if (ok) await run("notify.remove", { id: row.id });
}

/** 添加（`id` 空着）、编辑一个。 */
function EditDialog(props: { board: Board; id: string; onClose: () => void }) {
  const raw = JSON.stringify(props.board);
  const [draft] = useState(() => JSON.parse(notify_draft(raw, props.id)) as Draft);
  const [name, setName] = useState(draft.name);
  const [channel, setChannel] = useState(draft.channel);
  // 各种渠道填着的：换来换去都在
  const [typed, setTyped] = useState<Record<string, Typed>>(() => Object.fromEntries(draft.channels.map((one) => [one.key, typedOf(one.cells)])));
  const [kinds, setKinds] = useState(() => draft.kinds.filter((one) => one.on).map((one) => one.id));
  const [waiting, setWaiting] = useState(false);
  const [said, setSaid] = useState<{ good: boolean; text: string } | null>(null);
  const picked = draft.channels.find((one) => one.key === channel);
  const changed = useChanged([name, channel, typed, kinds]);

  /** 填好的收成一个去处，问主机；没填对、没做成的写原因。 */
  const ask = async (method: "notify.set" | "notify.test"): Promise<Board | null> => {
    if (waiting) return null;
    const filled = { id: draft.id, name, channel, typed: typed[channel] ?? {}, kinds };
    const built = JSON.parse(notify_build(raw, JSON.stringify(filled))) as { ok?: object; error?: string };
    if (!built.ok) {
      setSaid({ good: false, text: built.error ?? "" });
      return null;
    }
    setSaid(null);
    setWaiting(true);
    try {
      return await call<Board>(method, method === "notify.test" ? { destination: built.ok } : built.ok);
    } catch (err) {
      setSaid({ good: false, text: reason(err) });
      return null;
    } finally {
      setWaiting(false);
    }
  };
  const save = async () => {
    const now = await ask("notify.set");
    if (!now) return;
    board.value = { now };
    sent.value = null;
    props.onClose();
  };
  return (
    <Dialog title={draft.id ? t("编辑通知渠道") : t("添加通知渠道")} onClose={props.onClose} width={560} closable={!waiting} changed={changed} class="mdlg ntf">
      <div class="ntf-body">
        <div class="pfm">
          <FormRow label={t("种类")}>
            <div class="ntf-types" role="radiogroup" aria-label={t("种类")}>
              {draft.channels.map((one) => (
                <button
                  key={one.key}
                  type="button"
                  role="radio"
                  aria-checked={one.key === channel}
                  class={one.key === channel ? "on" : ""}
                  onClick={() => {
                    setChannel(one.key);
                    setSaid(null);
                  }}
                >
                  {one.name}
                </button>
              ))}
            </div>
          </FormRow>
          <FormRow label={t("名称")}>
            <input
              class="field"
              ref={autofocus}
              aria-label={t("名称")}
              placeholder={picked?.unnamed}
              value={name}
              onInput={(event) => {
                setName(event.currentTarget.value);
                setSaid(null);
              }}
            />
          </FormRow>
        </div>
        {picked && (
          <PluginForm
            key={channel}
            cells={picked.cells}
            typed={typed[channel] ?? {}}
            source={sourceOf("notify", channel, draft.id)}
            refs
            onChange={(next) => {
              setTyped((all) => ({ ...all, [channel]: next }));
              setSaid(null);
            }}
          />
        )}
        <div class="ntf-h">{t("通知类型")}</div>
        <div class="ntf-kinds">
          {draft.kinds.map((one) => (
            <span key={one.id}>
              <Check
                label={one.name}
                on={kinds.includes(one.id)}
                onChange={(on) => {
                  setKinds((all) => (on ? [...all, one.id] : all.filter((id) => id !== one.id)));
                  setSaid(null);
                }}
              />
              {one.plugin && (
                <span class="plg-chip" title={one.plugin}>
                  {one.plugin}
                </span>
              )}
            </span>
          ))}
        </div>
        {said && <p class={`ntf-said ${said.good ? "ok" : "bad"}`}>{said.text}</p>}
      </div>
      <div class="dbtns">
        <button
          class="btn ghost ntf-test"
          disabled={waiting}
          onClick={() => void ask("notify.test").then((now) => now && setSaid({ good: true, text: t("测试通知已发送") }))}
        >
          {t("发送测试通知")}
        </button>
        <Cancel disabled={waiting} />
        <button class="btn pri" disabled={waiting} onClick={() => void save()}>
          {draft.id ? t("保存") : t("添加")}
        </button>
      </div>
    </Dialog>
  );
}

export function NotifySection() {
  const live = link.value.phase === "live";
  // 回到这一页、重连上：再读一遍（可能刚有一条没发出去，别处可能改过）
  useEffect(() => {
    load();
  }, [live, generation.value]);
  const [editing, setEditing] = useState<string | null>(null);
  const now = board.value;
  const off = busy.value || !live;
  const rows = now?.now ? (JSON.parse(notify_view(JSON.stringify(now.now))) as Row[]) : [];
  return (
    <div class="pg mpg mprog">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("通知")}
        <small class="ai-node plg-sub">{t("此主机将通知发送到以下渠道，Kuai 未打开时也发送。")}</small>
        <span class="sp" />
        <button class="btn sm" disabled={off || !now?.now} onClick={() => setEditing("")}>
          <Icon name="plus" />
          {t("添加通知渠道…")}
        </button>
      </h2>
      <div class="tbl2 aitbl plgtbl ntftbl">
        <div class="trw h">
          <span class="plc-name">{t("名称")}</span>
          <span class="ntc-kinds">{t("通知类型")}</span>
          <span class="plc-st">{t("状态")}</span>
          <span class="plc-act" />
        </div>
        {!now && <div class="ai-msg">{live ? t("正在读取…") : t("主机未连接")}</div>}
        {now?.error && <div class="ai-msg">{now.error}</div>}
        {now?.now && rows.length === 0 && <div class="ai-msg">{t("暂无通知渠道")}</div>}
        {rows.map((row) => {
          const note = sent.value === row.id ? t("测试通知已发送") : row.note;
          return (
            <div key={row.id} class="trw">
              <span class="plc-name">
                <span class="plg-name">
                  <b title={row.name}>{row.name}</b>
                </span>
                <small class="ntc-ch" title={row.channel}>
                  {row.channel}
                </small>
              </span>
              <span class="ntc-kinds" title={row.kinds}>
                {row.kinds}
              </span>
              <span class="plc-st">
                <span class={`plg-chip ${row.tone}`}>{row.state}</span>
                {note && (
                  <small class="plg-note" title={note}>
                    {note}
                  </small>
                )}
              </span>
              <span class="plc-act">
                {row.usable && (
                  <>
                    <button class="btn sm ghost" disabled={off} onClick={() => void test(row.id)}>
                      {t("测试")}
                    </button>
                    <button class="btn sm ghost" disabled={off} onClick={() => setEditing(row.id)}>
                      {t("编辑")}
                    </button>
                    <button
                      class="btn sm ghost"
                      disabled={off}
                      onClick={() => {
                        const wanted = JSON.parse(notify_toggled(JSON.stringify(now?.now), row.id)) as object | null;
                        if (wanted) void run("notify.set", wanted);
                      }}
                    >
                      {row.enabled ? t("停用") : t("启用")}
                    </button>
                  </>
                )}
                <button class="btn sm ghost" disabled={off} onClick={() => void remove(row)}>
                  {t("删除")}
                </button>
              </span>
            </div>
          );
        })}
      </div>
      {editing !== null && now?.now && <EditDialog board={now.now} id={editing} onClose={() => setEditing(null)} />}
    </div>
  );
}
