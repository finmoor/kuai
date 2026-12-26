// SSH 主机页顶上的「已同步」和它的弹层（同电脑版 fr-ssh/src/ssh/sync.rs）：各台同步得怎么样、最近的更改，可逐台关闭。
// 状态问网页连着的这台 kuaid（`sync.status`），主机表、同步的情况每变一次问一次，打开弹层时请它马上同步一次。
import { signal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { t } from "./i18n";
import * as S from "./sshState";
import { call, can, core, generation, tick } from "./state";
import { Popup, Switch } from "./ui";

interface SyncRow {
  machine: string;
  name: string;
  full: boolean;
  off: boolean;
  sub: string;
}

interface SyncView {
  label: string;
  counts: string;
  lines: SyncRow[];
  changes: { when: string; text: string; by: string }[];
}

/** 上一次问到的（原样的 JSON），和按哪次连接、哪一版主机表、第几次变过的情况问的 */
const status = signal<string | null>(null);
let asked = "";

function refresh(now: boolean): void {
  const board = core();
  const key = `${generation.value}:${board?.store_version() ?? 0}:${board?.sync_turn() ?? 0}`;
  if (!now && asked === key) return;
  asked = key;
  void call("sync.status", now ? { now: true } : {}).then(
    (got) => (status.value = JSON.stringify(got)),
    () => undefined,
  );
}

function Dot(props: { full: boolean; off?: boolean }) {
  return <i class={`syd ${props.full ? "full" : ""} ${props.off ? "off" : ""}`} />;
}

export function SyncButton() {
  void tick.value;
  const round = generation.value;
  const live = can("sync");
  // 换了一次连接：旧的不算
  useEffect(() => {
    status.value = null;
    asked = "";
  }, [round]);
  useEffect(() => {
    if (live) refresh(false);
  });
  const board = core();
  if (!live || !board || !status.value) return null;
  const offset = -new Date().getTimezoneOffset();
  const view = JSON.parse(board.synced("ssh", status.value, Date.now(), offset)) as SyncView;
  if (!view.label) return null;
  return (
    <Popup
      class="sypop"
      button={(open, toggle) => (
        <button
          class={`sybtn ${open ? "on" : ""}`}
          title={view.label}
          onClick={() => {
            if (!open) refresh(true);
            toggle();
          }}
        >
          {view.lines
            .filter((row) => !row.off)
            .map((row) => (
              <Dot key={row.machine || row.name} full={row.full} />
            ))}
          <span class="lb">{view.label}</span>
        </button>
      )}
    >
      {() => (
        <>
          <div class="syct">{view.counts}</div>
          <div class="syrows">
            {view.lines.map((row) => (
              <div key={row.machine || row.name} class="syr">
                <Dot full={row.full} off={row.off} />
                <span class="syn">
                  <b title={row.name}>{row.name}</b>
                  <small>{row.sub}</small>
                </span>
                <Switch
                  small
                  on={!row.off}
                  label={row.name}
                  disabled={!row.machine}
                  onChange={(on) => void S.apply([{ op: "set_sync", class: "ssh", machine: row.machine, on }])}
                />
              </div>
            ))}
          </div>
          {view.changes.length > 0 && (
            <div class="sylog">
              <h5>{t("最近的更改")}</h5>
              {view.changes.map((change, index) => (
                <div key={index} class="syc">
                  <span class="syw">{change.when}</span>
                  <span class="syt" title={change.text}>
                    {change.text}
                  </span>
                  <span class="syb">{change.by}</span>
                </div>
              ))}
            </div>
          )}
        </>
      )}
    </Popup>
  );
}
