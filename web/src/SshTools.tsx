// SSH 页的端口转发、快捷命令、密钥（同桌面端）。端口转发由这台主机开着；网页能生成、导入、安装密钥，读不出私钥。
import { computed, signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { bytes } from "./conn";
import { Back } from "./Head";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import * as S from "./sshState";
import { call, connection, core, generation, go, narrow, servers, tick } from "./state";
import { attempt, autofocus, confirm, fail, form, input, menu, Popup, reason, say, Switch, type MenuEntry } from "./ui";

interface Store {
  hosts?: { id: string; name: string; run?: string }[];
  snippets?: { id: string; name: string; command: string }[];
  forwards?: { id: string; on?: boolean; client?: boolean }[];
  keys?: ({ id: string; name: string } & Record<string, unknown>)[];
}

function store(): Store {
  return JSON.parse(core()?.store() ?? "{}") as Store;
}

function stamp(): [number, number] {
  return [Date.now(), Math.floor(Math.random() * 0x10000)];
}

/** 开着的端口转发几条（左栏的数字）。 */
export const forwardCount = computed(() => {
  void tick.value;
  return (store().forwards ?? []).filter((forward) => forward.on && !forward.client).length;
});

function PageHead(props: { title: string; note?: string; children?: ComponentChildren }) {
  return (
    <h2>
      {narrow.value && <Back to="/ssh" />}
      {props.title}
      {props.note && <small>{props.note}</small>}
      <span class="sp" />
      {props.children}
    </h2>
  );
}

// ---------- 端口转发 ----------

type Kind = "local" | "remote" | "dynamic";

export interface ForwardRow {
  id: string;
  label: string;
  name: string;
  kind: Kind;
  kind_name: string;
  host: string;
  port: number;
  target: string;
  client: boolean;
  on: boolean;
  hops: [string, string][];
}

interface Draft {
  id: string;
  name: string;
  host: string;
  kind: Kind;
  port: string;
  target: string;
}

/** 各条现在连上没有（`ssh.forward.states`）：id → 在转发、没连上的原因 */
const states = signal<Record<string, { on: boolean; reason?: string }>>({});
const asked = signal(false);
/** 在看各条状态的地方有几处（转发页、详情面板）：有人看就隔一会儿问一遍 */
let watchers = 0;
let timer = 0;

function askStates(): void {
  void call<{ items: { id: string; on?: boolean; reason?: string }[] }>("ssh.forward.states").then(
    (got) => {
      states.value = Object.fromEntries(got.items.map((item) => [item.id, { on: item.on ?? false, reason: item.reason }]));
      asked.value = true;
    },
    () => undefined,
  );
}

/** 这个组件显示着时，各条转发的状态隔 3 秒问一遍（几处同时看也只问一份）。 */
export function useForwardStates(): void {
  const round = generation.value;
  useEffect(() => {
    watchers += 1;
    askStates();
    if (watchers === 1) timer = window.setInterval(askStates, 3000);
    return () => {
      watchers -= 1;
      if (watchers === 0) window.clearInterval(timer);
    };
  }, [round]);
}

/** 主机 `host` 的端口转发（各条的样子同转发页）。 */
export function forwardsOf(host: string): ForwardRow[] {
  const board = core();
  if (!board) return [];
  return (JSON.parse(board.ssh_forwards(S.origin())) as ForwardRow[]).filter((row) => row.host === host);
}

/** 一条转发现在的情况：文字和色调（`ok`、`bad`、`ing`、空的）。 */
export function forwardLight(row: ForwardRow): { text: string; tone: string } {
  const state = states.value[row.id];
  // 监听在打开它的电脑上的：由那边开，这里不显示
  if (row.client) return { text: "", tone: "" };
  if (!row.on) return { text: t("未转发"), tone: "" };
  if (state?.on) return { text: t("转发中"), tone: "ok" };
  if (state?.reason) return { text: state.reason, tone: "bad" };
  return { text: asked.value && !state ? t("未转发") : t("正在连接"), tone: "ing" };
}

export async function toggleForward(row: ForwardRow, on: boolean): Promise<void> {
  await attempt(() => call(on ? "ssh.forward.start" : "ssh.forward.stop", { id: row.id }));
}

/** 「添加端口转发」：到转发页，添加的那一行预选这台主机。 */
export const forwardFor = signal<string | null>(null);

export function ForwardsPage() {
  void tick.value;
  void lang.value;
  const host = core();
  const rows = host ? (JSON.parse(host.ssh_forwards(S.origin())) as ForwardRow[]) : [];
  const hosts = store().hosts ?? [];
  const [draft, setDraft] = useState<Draft | null>(null);
  const [error, setError] = useState("");
  useForwardStates();
  // 从详情面板「添加端口转发」来的：开一行预选那台
  useEffect(() => {
    const preset = forwardFor.value;
    if (preset === null) return;
    forwardFor.value = null;
    setError("");
    setDraft({ id: "", name: "", host: preset, kind: "local", port: "", target: "" });
  }, [forwardFor.value]);
  const toggle = toggleForward;
  const save = async () => {
    if (!draft || !host) return;
    const [millis, salt] = stamp();
    let op: object;
    try {
      const forward = { ...draft, port: Number(draft.port) || 0, client: false, on: false };
      op = JSON.parse(host.ssh_forward_save(JSON.stringify(forward), millis, salt)) as object;
    } catch (err) {
      setError(reason(err));
      return;
    }
    if (await S.apply([op])) setDraft(null);
  };
  const remove = async (row: ForwardRow) => {
    const ok = await confirm({
      title: tf("删除端口转发 {name}？", { name: row.label }),
      body: row.on ? t("正在转发的连接将断开。") : t("此操作无法撤销。"),
      action: t("删除"),
      danger: true,
    });
    if (ok) await S.apply([{ op: "remove_forward", id: row.id }]);
  };
  const edit = (row: ForwardRow) =>
    setDraft({ id: row.id, name: row.name, host: row.host, kind: row.kind, port: String(row.port), target: row.target });
  const light = forwardLight;
  const enabled = rows.filter((row) => row.on && !row.client).length;
  return (
    <div class="pg">
      <PageHead title={t("端口转发")} note={tf("已启用 {n} 条", { n: enabled })}>
        <button
          class="btn pri"
          disabled={hosts.length === 0}
          title={hosts.length === 0 ? t("暂无主机") : undefined}
          onClick={() => {
            setError("");
            setDraft({ id: "", name: "", host: hosts[0]?.id ?? "", kind: "local", port: "", target: "" });
          }}
        >
          <Icon name="plus" />
          {t("添加…")}
        </button>
      </PageHead>
      {/* 空的：主区中间一句（同电脑版 `table::empty`），不出表头 */}
      {rows.length === 0 && !draft && <div class="empty">{t("暂无端口转发")}</div>}
      <div class={`tbl2 ${rows.length === 0 && !draft ? "none" : ""}`}>
        <div class="trw h">
          <span class="c0" />
          <span class="c1">{t("名称")}</span>
          <span class="c2">{t("类型")}</span>
          <span class="c3">{t("路径")}</span>
          <span class="c4" />
          <span class="c5" />
        </div>
        {rows.map((row) => {
          const now = light(row);
          return (
            <div key={row.id} class="trw" onContextMenu={(event) => menu(event, forwardMenu(row))}>
              <span class="c0" title={row.client ? t("此转发监听在打开它的电脑上，只能在该电脑的 Kuai 中开始") : undefined}>
                {row.client ? <span class="sw off" /> : <Switch on={row.on} label={row.label} onChange={(on) => void toggle(row, on)} />}
              </span>
              <span class="c1" title={row.label}>
                {row.label}
              </span>
              <span class="c2">{row.kind_name}</span>
              <span class="c3">{hopsText(row.hops)}</span>
              <span class={`c4 ${now.tone}`} title={now.text}>
                {now.tone === "ok" && <i class="sd" />}
                {now.tone === "bad" && <i class="sd bad" />}
                {now.tone === "ing" && <i class="spin sm" />}
                <span class="tx">{now.text}</span>
              </span>
              <button class="ib c5" title={t("更多")} onClick={(event) => menu(event.currentTarget, forwardMenu(row))}>
                <Icon name="more" />
              </button>
            </div>
          );
        })}
        {draft && (
          <div class="trw ed">
            <div class="frm">
              <label>
                {t("名称")}
                <input class="field" ref={autofocus} value={draft.name} onInput={(event) => setDraft({ ...draft, name: event.currentTarget.value })} />
              </label>
              <label>
                {t("主机")}
                <select class="field" value={draft.host} onChange={(event) => setDraft({ ...draft, host: event.currentTarget.value })}>
                  {hosts.map((one) => (
                    <option key={one.id} value={one.id}>
                      {one.name}
                    </option>
                  ))}
                </select>
              </label>
              <div class="lab" role="group" aria-label={t("类型")}>
                {t("类型")}
                <span class="seg">
                  {(["local", "remote", "dynamic"] as Kind[]).map((kind) => (
                    <button key={kind} class={draft.kind === kind ? "on" : ""} onClick={() => setDraft({ ...draft, kind })}>
                      {kind === "local" ? t("本地") : kind === "remote" ? t("远程") : t("动态")}
                    </button>
                  ))}
                </span>
              </div>
              <label>
                {t("端口")}
                <input class="field port" inputMode="numeric" value={draft.port} onInput={(event) => setDraft({ ...draft, port: event.currentTarget.value })} />
              </label>
              {draft.kind !== "dynamic" && (
                <label>
                  {t("目标（地址:端口）")}
                  <input
                    class="field"
                    placeholder="127.0.0.1:80"
                    value={draft.target}
                    onInput={(event) => setDraft({ ...draft, target: event.currentTarget.value })}
                    onKeyDown={(event) => event.key === "Enter" && void save()}
                  />
                </label>
              )}
              <span class="sp" />
              <button class="btn" onClick={() => setDraft(null)}>
                {t("取消")}
              </button>
              <button class="btn pri" onClick={() => void save()}>
                {draft.id ? t("保存") : t("添加")}
              </button>
            </div>
            {error && <div class="sferr">{error}</div>}
          </div>
        )}
      </div>
    </div>
  );

  function forwardMenu(row: ForwardRow): MenuEntry[] {
    return [
      { text: t("编辑"), icon: "pen", run: () => edit(row) },
      { sep: true },
      { text: t("删除…"), icon: "trash", danger: true, run: () => void remove(row) },
    ];
  }
}

/** 经过的几台写成一行：`atlas:8080 → web-01 → 127.0.0.1:80`。 */
export function hopsText(hops: [string, string][]): string {
  return hops
    .map(([name, value]) => (value.startsWith(":") ? `${name}${value}` : value ? `${name} → ${value}` : name))
    .join(" → ");
}

// ---------- 快捷命令 ----------

/** 能运行命令的终端：各台主机第一个连着的。 */
function targets(): { host: string; term: string; label: string }[] {
  return S.termHosts.value.flatMap((host) => {
    const row = host.terms.find((one) => one.state === "connected");
    return row ? [{ host: host.name, term: row.term, label: `${host.name} · ${row.label}` }] : [];
  });
}

/** 送进终端并回车。 */
function runIn(term: string, command: string): void {
  connection()?.send("term.input", { term }, bytes(`${command.trimEnd()}\r`));
}

async function editSnippet(old?: { id: string; name: string; command: string }): Promise<void> {
  const host = core();
  if (!host) return;
  const values = await form({
    title: t("快捷命令"),
    fields: [
      { name: "name", label: t("名称"), value: old?.name ?? "" },
      { name: "command", label: t("命令"), value: old?.command ?? "", area: true, mono: true },
    ],
    action: t("保存"),
    validate: (now) => (String(now.name).trim() && String(now.command).trim() ? null : ""),
  });
  if (!values) return;
  const [millis, salt] = stamp();
  const op = JSON.parse(host.ssh_snippet_save(old?.id ?? "", String(values.name), String(values.command), millis, salt)) as object;
  await S.apply([op]);
}

async function removeSnippet(snippet: { id: string; name: string }): Promise<void> {
  const used = (store().hosts ?? []).filter((host) => host.run === snippet.id).length;
  const ok = await confirm({
    title: tf("删除快捷命令 {name}？", { name: snippet.name }),
    body: used ? tf("{n} 台主机的「连接后运行」将清空。", { n: used }) : t("此操作无法撤销。"),
    action: t("删除"),
    danger: true,
  });
  if (ok) await S.apply([{ op: "remove_snippet", id: snippet.id }]);
}

export function SnippetsPage() {
  void tick.value;
  const snippets = store().snippets ?? [];
  const live = targets();
  return (
    <div class="pg">
      <PageHead title={t("快捷命令")} note={String(snippets.length)}>
        <button class="btn pri" onClick={() => void editSnippet()}>
          <Icon name="plus" />
          {t("新建…")}
        </button>
      </PageHead>
      {snippets.length === 0 && <div class="empty">{t("暂无快捷命令")}</div>}
      <div class={`tbl2 ${snippets.length === 0 ? "none" : ""}`}>
        <div class="trw h">
          <span class="c1">{t("名称")}</span>
          <span class="c3">{t("命令")}</span>
          <span class="c6" />
        </div>
        {snippets.map((snippet) => {
          const items: MenuEntry[] = [
            { text: t("编辑"), icon: "pen", run: () => void editSnippet(snippet) },
            { sep: true },
            { text: t("删除…"), icon: "trash", danger: true, run: () => void removeSnippet(snippet) },
          ];
          return (
            <div key={snippet.id} class="trw" onContextMenu={(event) => menu(event, items)}>
              <span class="c1" title={snippet.name}>
                {snippet.name}
              </span>
              <span class="c3" title={snippet.command}>
                <b>{snippet.command}</b>
              </span>
              <Popup
                button={(open, toggle) => (
                  <button class={`btn sm ${open ? "on" : ""}`} onClick={toggle}>
                    <Icon name="play" />
                    {t("运行")}
                    <Icon name="down" class="cv" />
                  </button>
                )}
              >
                {(close) =>
                  live.length === 0 ? (
                    <h4>{t("暂无已连接的主机")}</h4>
                  ) : (
                    <>
                      {live.map((target) => (
                        <button
                          key={target.term}
                          class="mi"
                          onClick={() => {
                            close();
                            runIn(target.term, snippet.command);
                          }}
                        >
                          <i class="sd" />
                          <span class="mt">{target.label}</span>
                        </button>
                      ))}
                      {live.length > 1 && (
                        <>
                          <div class="psep" />
                          <button
                            class="mi"
                            onClick={() => {
                              close();
                              for (const target of live) runIn(target.term, snippet.command);
                            }}
                          >
                            <Icon name="layers" />
                            <span class="mt">{t("全部已连接的主机")}</span>
                          </button>
                        </>
                      )}
                    </>
                  )
                }
              </Popup>
              <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, items)}>
                <Icon name="more" />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 终端顶栏的「快捷命令」：点一条送进这个终端。 */
/** 「快捷命令」：点一条送进终端 `terms`（并排同时输入、主机页多选时是几个）。`label`：按钮上写字。 */
export function SnippetMenu(props: { terms: string[]; label?: string; disabled?: boolean }) {
  void tick.value;
  const snippets = store().snippets ?? [];
  return (
    <Popup
      button={(open, toggle) =>
        props.label ? (
          <button class={`btn ${open ? "on" : ""}`} disabled={props.disabled} onClick={toggle}>
            <Icon name="bolt" />
            {props.label}
          </button>
        ) : (
          <button class={`ib ${open ? "on" : ""}`} title={t("快捷命令")} disabled={props.disabled} onClick={toggle}>
            <Icon name="cmd2" />
          </button>
        )
      }
    >
      {(close) => (
        <>
          {snippets.length === 0 && <h4>{t("暂无快捷命令")}</h4>}
          {snippets.map((snippet) => (
            <button
              key={snippet.id}
              class="mi"
              title={snippet.command}
              onClick={() => {
                close();
                for (const term of props.terms) runIn(term, snippet.command);
              }}
            >
              <Icon name="play" />
              <span class="mt">{snippet.name}</span>
            </button>
          ))}
          <div class="psep" />
          <button
            class="mi"
            onClick={() => {
              close();
              go("/ssh/snippets");
            }}
          >
            <Icon name="list" />
            <span class="mt">{t("管理快捷命令…")}</span>
          </button>
        </>
      )}
    </Popup>
  );
}

// ---------- 密钥 ----------

interface KeyRow {
  id: string;
  name: string;
  kind: string;
  fingerprint: string;
  public: string;
  encrypted: boolean;
  used: number;
}

interface Scanned {
  server: string;
  keys: { name: string; kind: string; fingerprint: string }[];
}

export function KeysPage() {
  void tick.value;
  void lang.value;
  const host = core();
  const rows = host ? (JSON.parse(host.ssh_keys()) as KeyRow[]) : [];
  const hosts = store().hosts ?? [];
  const [scanned, setScanned] = useState<Scanned[]>([]);
  const [making, setMaking] = useState<{ name: string; rsa: boolean; passphrase: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const round = generation.value;
  useEffect(() => {
    void call<{ machines: Scanned[] }>("ssh.key.scan").then(
      (got) => setScanned(got.machines),
      () => undefined,
    );
  }, [round, rows.length]);
  const known = new Set(rows.map((row) => row.fingerprint));
  const loose = scanned.flatMap((machine) =>
    machine.keys.filter((key) => key.fingerprint && !known.has(key.fingerprint)).map((key) => ({ ...key, server: machine.server })),
  );
  const machineName = (server: string) =>
    server ? (servers.value.find((one) => one.id === server)?.name ?? server) : S.origin();
  const generate = async () => {
    if (!making?.name.trim()) return;
    setBusy(true);
    const ok = await attempt(() =>
      call("ssh.key.create", { name: making.name.trim(), kind: making.rsa ? "rsa" : "ed25519", passphrase: making.passphrase }),
    );
    setBusy(false);
    if (ok) setMaking(null);
  };
  // 可以连同 .pub 一起选（加了密的私钥读不出公钥，电脑版读的是旁边的 .pub）
  const importKey = () => {
    const picker = document.createElement("input");
    picker.type = "file";
    picker.multiple = true;
    picker.onchange = async () => {
      const files = Array.from(picker.files ?? []);
      const isPub = (one: File) => one.name.toLowerCase().endsWith(".pub");
      const file = files.find((one) => !isPub(one));
      if (!file) {
        if (files.length > 0) fail(t("请选择私钥文件（非 .pub）"));
        return;
      }
      const data = new Uint8Array(await file.arrayBuffer());
      if (data.length > 64 << 10 || !new TextDecoder().decode(data).includes("PRIVATE KEY")) {
        fail(t("所选文件不是私钥"));
        return;
      }
      const pub = files.find((one) => one.name === `${file.name}.pub`) ?? files.find(isPub);
      const line = pub && pub.size < 64 << 10 ? ((await pub.text()).split("\n")[0] ?? "").trim() : "";
      const live = connection();
      if (!live) return;
      try {
        await live.call("ssh.key.import", { name: file.name, ...(line ? { public: line } : {}) }, data);
      } catch (err) {
        fail(tf("无法导入 {name}：{err}", { name: file.name, err: reason(err) }));
      }
    };
    picker.click();
  };
  const install = async (key: KeyRow, target: { id: string; name: string }) => {
    try {
      // 主机自己没选密钥的，kuaid 让它此后用这把
      const { used } = await call<{ used?: boolean }>("ssh.key.install", { key: key.id, host: target.id });
      const names = { key: key.name, host: target.name };
      const text = used ? tf("公钥 {key} 已安装到 {host}，此后用它登录", names) : tf("公钥 {key} 已安装到 {host}", names);
      say({ text, info: true });
    } catch (err) {
      fail(tf("无法将公钥安装到 {host}：{err}", { host: target.name, err: reason(err) }));
    }
  };
  const keyOf = (id: string) => (store().keys ?? []).find((key) => key.id === id);
  const keyMenu = (row: KeyRow): MenuEntry[] => [
    {
      text: t("重命名…"),
      icon: "pen",
      run: async () => {
        const name = await input({ title: t("重命名"), label: t("名称"), value: row.name, action: t("重命名") });
        if (name?.trim() && name.trim() !== row.name) await S.apply([{ op: "put_key", key: { ...keyOf(row.id), name: name.trim() } }]);
      },
    },
    { sep: true },
    {
      text: t("删除…"),
      icon: "trash",
      danger: true,
      run: async () => {
        const ok = await confirm({
          title: tf("删除密钥 {name}？", { name: row.name }),
          body: row.used
            ? tf("各台主机上的这把私钥一并删除，用它登录的 {n} 台主机不再指定密钥。", { n: row.used })
            : t("各台主机上的这把私钥一并删除。"),
          action: t("删除"),
          danger: true,
        });
        if (ok) await attempt(() => call("ssh.key.delete", { key: row.id }));
      },
    },
  ];
  return (
    <div class="pg">
      <PageHead title={t("密钥|列表")} note={String(rows.length)}>
        <button class="btn" onClick={importKey}>
          {t("导入…")}
        </button>
        <button class="btn pri" onClick={() => setMaking({ name: "", rsa: false, passphrase: "" })}>
          <Icon name="plus" />
          {t("生成…")}
        </button>
      </PageHead>
      {rows.length === 0 && !making && <div class="empty">{t("暂无密钥")}</div>}
      <div class={`tbl2 ${rows.length === 0 && !making ? "none" : ""}`}>
        <div class="trw h">
          <span class="c1">{t("名称")}</span>
          <span class="c2">{t("类型")}</span>
          <span class="c3">{t("指纹")}</span>
          <span class="c2 n">{t("用于")}</span>
          <span class="c7" />
        </div>
        {rows.map((row) => (
          <div key={row.id} class="trw" onContextMenu={(event) => menu(event, keyMenu(row))}>
            <span class="c1" title={row.name}>
              <Icon name="key" />
              <span class="tx">{row.name}</span>
              {row.encrypted && <span class="ftag">{t("有口令")}</span>}
            </span>
            <span class="c2">{row.kind}</span>
            <span class="c3" title={row.fingerprint}>
              {row.fingerprint}
            </span>
            <span class="c2 n">{tf("{n} 台", { n: row.used })}</span>
            <span class="c7">
              <Popup
                button={(open, toggle) => (
                  <button class={`btn sm ${open ? "on" : ""}`} onClick={toggle}>
                    {t("安装到主机")}
                  </button>
                )}
              >
                {(close) =>
                  hosts.length === 0 ? (
                    <h4>{t("暂无主机")}</h4>
                  ) : (
                    hosts.map((one) => (
                      <button
                        key={one.id}
                        class="mi"
                        onClick={() => {
                          close();
                          void install(row, one);
                        }}
                      >
                        <Icon name="server" />
                        <span class="mt">{one.name}</span>
                      </button>
                    ))
                  )
                }
              </Popup>
              <button class="ib" title={t("复制公钥")} disabled={!row.public} onClick={() => void navigator.clipboard?.writeText(row.public)}>
                <Icon name="copy" />
              </button>
              <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, keyMenu(row))}>
                <Icon name="more" />
              </button>
            </span>
          </div>
        ))}
        {making && (
          <div class="trw ed">
            <div class="frm">
              <label>
                {t("名称")}
                <input
                  class="field"
                  ref={autofocus}
                  value={making.name}
                  onInput={(event) => setMaking({ ...making, name: event.currentTarget.value })}
                  onKeyDown={(event) => event.key === "Enter" && void generate()}
                />
              </label>
              <div class="lab" role="group" aria-label={t("类型")}>
                {t("类型")}
                <span class="seg">
                  <button class={making.rsa ? "" : "on"} onClick={() => setMaking({ ...making, rsa: false })}>
                    ED25519
                  </button>
                  <button class={making.rsa ? "on" : ""} onClick={() => setMaking({ ...making, rsa: true })}>
                    RSA 4096
                  </button>
                </span>
              </div>
              <label>
                {t("私钥口令（可选）")}
                <input
                  class="field"
                  type="password"
                  autocomplete="new-password"
                  value={making.passphrase}
                  onInput={(event) => setMaking({ ...making, passphrase: event.currentTarget.value })}
                />
              </label>
              <span class="sp" />
              <button class="btn" onClick={() => setMaking(null)}>
                {t("取消")}
              </button>
              <button class="btn pri" disabled={busy || !making.name.trim()} onClick={() => void generate()}>
                {t("生成")}
              </button>
            </div>
          </div>
        )}
      </div>
      {loose.length > 0 && (
        <>
          <h5>{t("未导入")}</h5>
          <div class="tbl2">
            {loose.map((key) => (
              <div key={`${key.server}:${key.name}`} class="trw">
                <span class="c1" title={key.name}>
                  <Icon name="key" />
                  <span class="tx">{key.name}</span>
                </span>
                <span class="c2">{key.kind}</span>
                <span class="c3">{tf("{m} 的 ~/.ssh", { m: machineName(key.server) })}</span>
                <button
                  class="btn sm"
                  onClick={() =>
                    void call("ssh.key.adopt", { server: key.server, name: key.name }).catch((err: unknown) =>
                      fail(tf("无法导入 {name}：{err}", { name: key.name, err: reason(err) })),
                    )
                  }
                >
                  {t("导入")}
                </button>
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
