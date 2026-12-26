// 窗口的主机用插件接入（清单的 [[reach]]，如 Docker 容器、WSL）的几样：「添加主机」最上面选接入方式的一排、照插件声明的
// 字段画的表单、缺插件时写什么、插件自动列出的一台（只读，能另存一份）。算和要写的字在核心里（fr-front 的 servers.rs）。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { conn_summary, server_collect, server_form, server_keep, plugin_lack, server_reaches, server_rows, server_save } from "./core/fr_web";
import { DiagnoseDialog, type Owner, type Saved, type ServerJson } from "./ConnParts";
import { t, tf } from "./i18n";
import { AdvancedHead, CardRows, FormCard, FormLine, FormNote, FormPage, SwitchLine } from "./lay";
import { PluginForm, sourceOf, type FormCell, type Typed } from "./PluginForm";
import { WayIcon, type ReachWay, type ServerWay } from "./ServerList";
import type { Lack } from "./sshState";
import { tick } from "./state";
import { autofocus, Dialog, fail, reason } from "./ui";

interface ReachForm {
  id: string;
  way: string;
  typed: Typed;
  name: string;
  start_dir: string;
  auto_connect: boolean;
}

interface ReachView {
  form: ReachForm;
  name: string;
  icon: string;
  cells: FormCell[];
  name_hint: string;
  plugin: string;
}

/** 各种接入方式都有的几样：改选时带过去。 */
export interface Carry {
  name: string;
  start_dir: string;
  auto_connect: boolean;
}

/** 「添加主机」改选接入方式时留着的：各种都有的几样、SSH 那张填的、各插件的各格填的。 */
export interface AddDrafts<T> {
  carry?: Carry;
  ssh?: T;
  plug: Record<string, Typed>;
}

/** 名单所在的那台上能选的接入方式，SSH 在最前。 */
export function reachesOn(owner: Owner): ReachWay[] {
  void tick.value;
  return JSON.parse(server_reaches(owner.hello.machine)) as ReachWay[];
}

/** 「接入方式」：选一种。 */
export function ReachKinds(props: { ways: ReachWay[]; now: string; busy: boolean; onPick: (id: string) => void }) {
  const { ways, now, busy } = props;
  return (
    <FormLine label={t("接入方式|字段")}>
      <div class="rkinds" role="radiogroup" aria-label={t("接入方式|字段")}>
        {ways.map((one) => (
          <button
            key={one.id}
            type="button"
            role="radio"
            aria-checked={one.id === now}
            class={one.id === now ? "on" : ""}
            disabled={busy && one.id !== now}
            onClick={() => props.onPick(one.id)}
          >
            <WayIcon way={one} />
            {one.name}
          </button>
        ))}
      </div>
    </FormLine>
  );
}

/**
 * 表单摆在哪：添加时占一页（按钮在页顶，右边列主机要求），修改时在「连接」页里（按钮在下面）。在格子里按 Enter 是
 * `onEnter`。`ssh`：用 SSH 连的那一种。
 */
export function FormFrame(props: {
  adding: boolean;
  ssh?: boolean;
  onClose?: () => void;
  onEnter: () => void;
  buttons: ComponentChildren;
  children: ComponentChildren;
}) {
  const enter = (event: KeyboardEvent) => {
    const at = event.target;
    if (event.key !== "Enter" || event.isComposing || event.defaultPrevented) return;
    if (at instanceof HTMLInputElement && at.type !== "checkbox" && !at.closest(".dim")) props.onEnter();
  };
  if (!props.adding) {
    return (
      <div class="cform" onKeyDown={enter}>
        {props.children}
        <div class="cfbtns">{props.buttons}</div>
      </div>
    );
  }
  const card = (
    <FormCard>
      <h5>{t("主机要求")}</h5>
      <CardRows
        tight
        rows={[
          [t("系统"), t("x86_64 的 Linux 或 Windows")],
          ["Git", t("2.31 及以上")],
          ...(props.ssh ? [[t("登录"), t("SSH 密钥或密码")] as [string, string]] : []),
        ]}
      />
      <FormNote>
        {props.ssh
          ? t("首次连接时核对主机密钥指纹，并在主机的 ~/.kuai/ 安装 kuaid，无需 root 权限。")
          : t("首次连接时在主机的 ~/.kuai/ 安装 kuaid，无需 root 权限。")}
      </FormNote>
    </FormCard>
  );
  return (
    <FormPage title={t("添加主机")} buttons={props.buttons} card={card} onBack={props.onClose ?? (() => undefined)} onKeyDown={enter}>
      {props.children}
    </FormPage>
  );
}

/** 没保存的修改：去别的分栏再回来还在（同 SSH 那张），按主机记。 */
const kept = new Map<string, { form: ReachForm; base: ReachForm }>();

/** 插件接入方式的表单（添加和修改共用）；`id` 空的是添加。 */
export function ReachFormView(props: {
  owner: Owner;
  store: unknown;
  way: string;
  id: string;
  /** 修改时按它记没保存的（主机链） */
  chain?: string;
  /** 添加时：最上面选接入方式的一排、改选时留着的 */
  kinds?: (busy: boolean) => ComponentChildren;
  drafts?: { current: AddDrafts<unknown> };
  onStore: (store: unknown) => void;
  onSaved: (saved: Saved) => void;
  /** 添加时的「取消」 */
  onClose?: () => void;
}) {
  const { owner, way, id } = props;
  const { conn, hello } = owner;
  const adding = !id;
  const open = (store: unknown) => JSON.parse(server_form(JSON.stringify(store), hello.machine, way, id)) as ReachView | null;
  const [view, setView] = useState(() => open(props.store));
  const [first] = useState<{ form: ReachForm; base: ReachForm } | null>(() => {
    if (!view) return null;
    const drafts = props.drafts?.current;
    const old = props.chain ? kept.get(props.chain) : undefined;
    if (old && old.form.way === way && JSON.stringify(old.form) !== JSON.stringify(old.base)) return old;
    const form = { ...view.form, ...drafts?.carry, typed: { ...view.form.typed, ...drafts?.plug[way] } };
    return { form, base: view.form };
  });
  const [form, setForm] = useState(first?.form ?? null);
  const [base, setBase] = useState(first?.base ?? null);
  const more = view?.cells.filter((cell) => cell.advanced) ?? [];
  const [advanced, setAdvanced] = useState(
    () => !adding && Boolean(form && (form.start_dir.trim() || !form.auto_connect || more.some((cell) => (form.typed[cell.id] ?? "") !== "" && cell.kind !== "bool"))),
  );
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState<ServerJson | null>(null);
  useEffect(() => {
    if (props.chain && form && base) kept.set(props.chain, { form, base });
  }, [form, base]);
  if (!view || !form || !base) return null;
  if (props.drafts) {
    props.drafts.current.plug[way] = form.typed;
    props.drafts.current.carry = { name: form.name, start_dir: form.start_dir, auto_connect: form.auto_connect };
  }
  const set = (patch: Partial<ReachForm>) => {
    setForm((now) => now && { ...now, ...patch });
    setProblem(null);
  };
  const dirty = JSON.stringify(form) !== JSON.stringify(base);
  const load = (store: unknown) => {
    const next = open(store);
    setView(next);
    setForm(next?.form ?? null);
    setBase(next?.form ?? null);
    setProblem(null);
  };
  const save = async () => {
    if (busy) return;
    setBusy(true);
    try {
      // 存之前取一次最新的名单：别处刚改的不被这张旧表单盖回去
      const now = await conn.call("state.get", {});
      const got = JSON.parse(server_save(JSON.stringify(now), hello.machine, JSON.stringify(form), JSON.stringify(adding ? null : base))) as {
        ok?: Saved;
        error?: string;
      };
      if (!got.ok) return setProblem(got.error ?? "");
      const store = await conn.call("state.apply", { ops: got.ok.ops });
      props.onStore(store);
      if (!adding) load(store);
      props.onSaved(got.ok);
    } catch (err) {
      fail(reason(err));
    } finally {
      setBusy(false);
    }
  };
  const test = () => {
    const got = JSON.parse(server_collect(hello.machine, JSON.stringify(form))) as { ok?: ServerJson; error?: string };
    if (got.ok) setTesting(got.ok);
    else setProblem(got.error ?? "");
  };
  // 收着时写一句初始目录、不自动连接，同 SSH 那张
  const summary = advanced
    ? null
    : (JSON.parse(conn_summary(JSON.stringify(props.store), JSON.stringify({ start_dir: form.start_dir, auto_connect: form.auto_connect }))) as string | null);
  const cells = (list: FormCell[]) => (
    <PluginForm
      page
      cells={list}
      all={view.cells}
      where={{ conn, machine: hello.machine }}
      typed={form.typed}
      source={sourceOf("reach", way)}
      onChange={(typed) => set({ typed })}
    />
  );
  return (
    <FormFrame
      adding={adding}
      onClose={props.onClose}
      onEnter={() => (adding || dirty) && void save()}
      buttons={<FormButtons adding={adding} busy={busy} dirty={dirty} onClose={props.onClose} onSave={() => void save()} onRevert={() => load(props.store)} onTest={test} />}
    >
      {props.kinds?.(busy)}
      {!adding && (
        <div class="cro">
          <div>
            <span>{t("接入方式|字段")}</span>
            <b>{view.name}</b>
          </div>
        </div>
      )}
      {cells(view.cells.filter((cell) => !cell.advanced))}
      <FormLine label={t("名称")}>
        <input class="field" aria-label={t("名称")} placeholder={view.name_hint} value={form.name} onInput={(event) => set({ name: event.currentTarget.value })} />
      </FormLine>
      <AdvancedHead open={advanced} summary={summary} onToggle={() => setAdvanced(!advanced)} />
      {advanced && (
        <>
          {more.length > 0 && cells(more.map((cell) => ({ ...cell, advanced: false })))}
          <FormLine label={t("初始目录")}>
            <input
              class="field"
              aria-label={t("初始目录")}
              placeholder={t("留空则为主目录")}
              value={form.start_dir}
              onInput={(event) => set({ start_dir: event.currentTarget.value })}
            />
          </FormLine>
          <SwitchLine label={t("启动时自动连接")} on={form.auto_connect} onChange={(on) => set({ auto_connect: on })} />
        </>
      )}
      {problem && <p class="ly-fbad">{problem}</p>}
      {testing && <DiagnoseDialog owner={owner} store={props.store} server={testing} saved={false} onClose={() => setTesting(null)} />}
    </FormFrame>
  );
}

/** 表单的按钮：添加时「取消」「连接」（主按钮在最右），修改时「保存」「放弃修改」「测试连接」。 */
export function FormButtons(props: {
  adding: boolean;
  busy: boolean;
  dirty: boolean;
  onClose?: () => void;
  onSave: () => void;
  onRevert: () => void;
  onTest: () => void;
}) {
  const { busy, dirty } = props;
  return props.adding ? (
    <>
      <button class="btn" onClick={props.onClose}>
        {t("取消")}
      </button>
      <button class="btn pri" disabled={busy} onClick={props.onSave}>
        {busy && <i class="spin sm" />}
        {t("连接")}
      </button>
    </>
  ) : (
    <>
      <button class="btn pri" disabled={busy || !dirty} onClick={props.onSave}>
        {t("保存")}
      </button>
      <button class="btn" disabled={busy || !dirty} onClick={props.onRevert}>
        {t("放弃修改")}
      </button>
      <button class="btn ghost" onClick={props.onTest}>
        {t("测试连接")}
      </button>
    </>
  );
}

/** 只读的几行：接入方式、填的各格。 */
function Rows(props: { owner: Owner; store: unknown; id: string }) {
  const rows = JSON.parse(server_rows(JSON.stringify(props.store), props.owner.hello.machine, props.id)) as { name: string; value: string }[];
  return (
    <div class="cro">
      {rows.map((row) => (
        <div key={row.name}>
          <span>{row.name}</span>
          <b title={row.value}>{row.value}</b>
        </div>
      ))}
    </div>
  );
}

/** 缺插件的一台：写缺什么、怎么办。插件装在名单所在的那台上，`onMend` 去那台的插件页。 */
export function LackHost(props: { owner: Owner; store: unknown; id: string; way: ServerWay; onMend: (page: "store" | "installed", plugin: string) => void }) {
  const { owner, way } = props;
  const [list, setList] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    owner.conn.call("plugin.list", {}).then(
      (got) => !gone && setList(JSON.stringify(got)),
      () => undefined,
    );
    return () => void (gone = true);
  }, [owner.conn]);
  const lack: Lack = list ? (JSON.parse(plugin_lack(list, "reach", way.missing, way.id)) as Lack) : { text: tf("需要插件「{name}」", { name: way.missing }), action: "", button: "" };
  return (
    <div class="cform">
      <Rows owner={owner} store={props.store} id={props.id} />
      <p class="ly-fbad">{lack.text || tf("需要插件「{name}」", { name: way.missing })}</p>
      {lack.action && (
        <div class="cfbtns">
          <button class="btn pri" onClick={() => props.onMend(lack.action === "install" ? "store" : "installed", way.missing)}>
            {lack.button}
          </button>
        </div>
      )}
    </div>
  );
}

/** 插件自动列出的一台：只读，能另存一份自己改；`onSource` 打开来源的设置。 */
export function ListedHost(props: {
  owner: Owner;
  store: unknown;
  id: string;
  name: string;
  way: ServerWay;
  onSource: () => void;
  onKept: (id: string, name: string) => void;
}) {
  const { way } = props;
  const [keeping, setKeeping] = useState(false);
  return (
    <div class="cform">
      <p class="cnote">{tf("由来源「{name}」自动列出，不可修改。", { name: way.source })}</p>
      <Rows owner={props.owner} store={props.store} id={props.id} />
      <div class="cfbtns">
        <button class="btn" onClick={() => setKeeping(true)}>
          {t("另存为我的主机…")}
        </button>
        <button class="btn" onClick={props.onSource}>
          {t("来源设置")}
        </button>
      </div>
      {keeping && <KeepDialog conn={props.owner.conn} id={props.id} name={props.name} source={way.source} onKept={props.onKept} onClose={() => setKeeping(false)} />}
    </div>
  );
}

function KeepDialog(props: { conn: Conn; id: string; name: string; source: string; onKept: (id: string, name: string) => void; onClose: () => void }) {
  const [name, setName] = useState(props.name);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    try {
      const store = await props.conn.call("state.get", {});
      const saved = JSON.parse(server_keep(JSON.stringify(store), props.id, name)) as Saved | null;
      if (!saved) throw new Error(tf("未找到主机 {id}", { id: props.id }));
      await props.conn.call("state.apply", { ops: saved.ops });
      props.onKept(saved.id, name.trim());
    } catch (err) {
      fail(reason(err));
      setBusy(false);
    }
  };
  return (
    <Dialog title={t("另存为我的主机")} onClose={props.onClose} width={440}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (name.trim() && !busy) void save();
        }}
      >
        <p class="dbody">{tf("将「{name}」另存一份，可修改名称和接入设置。「{source}」中的变化不再同步到这一份。", { name: props.name, source: props.source })}</p>
        <FormLine label={t("名称")}>
          <input class="field" ref={autofocus} aria-label={t("名称")} value={name} onInput={(event) => setName(event.currentTarget.value)} />
        </FormLine>
        <div class="dbtns">
          <button type="button" class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button type="submit" class="btn pri" disabled={!name.trim() || busy}>
            {busy && <i class="spin sm" />}
            {t("保存")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
