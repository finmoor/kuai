// 管理此主机 → 连接，和「添加主机」（同电脑版 fr-ssh/src/host_form.rs 的主机名单那一种、
// fr-app/src/manager.rs 的连接状态卡）。名单在连接它的那台主机上：经由转接看的这台，改的是上一台名单里的
// 它，另开一条连接（openOn）发给上一台；添加是加进现在看的这台的名单。这里是用 SSH 连的那张表单，用插件接入的在
// ConnReach.tsx。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { allOf, copy, DiagnoseDialog, Field, serverOf, type Owner, type Saved, type ServerJson } from "./ConnParts";
import { Advanced, FormButtons, LackHost, ListedHost, ReachFormView, ReachKinds, reachesOn, type AddDrafts } from "./ConnReach";
import {
  conn_add,
  conn_card,
  conn_collect,
  conn_disable,
  conn_removal,
  conn_save,
  conn_split,
  conn_summary,
  conn_view,
  form_cleared,
  server_way,
} from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { refOf, SecretRow, type SecretRef } from "./PluginForm";
import { introUrl } from "./PluginStore";
import { SourceSettings } from "./RemoteSource";
import type { ServerWay } from "./ServerList";
import {
  account,
  connectMs,
  connection,
  core,
  failure,
  handshake,
  held,
  learnName,
  link,
  narrow,
  openOn,
  reconnect,
  switchHost,
  via,
  viaName,
} from "./state";
import { Check, confirm, Dialog, fail, Item, Popup, reason } from "./ui";

interface ConnForm {
  id: string;
  address: string;
  port: string;
  user: string;
  key: boolean;
  key_file: string;
  name: string;
  jump: string;
  start_dir: string;
  forward_agent: boolean;
  auto_connect: boolean;
}
interface JumpChoice {
  id: string;
  name: string;
  destination: string;
  via: string[];
}
interface ConnView {
  form: ConnForm;
  jumps: JumpChoice[];
  disabled: boolean;
}
interface Card {
  mark: "ok" | "warn" | "bad" | "off" | "spin";
  title: string;
  detail: string | null;
  notice: { text: string; warning: boolean; command: string | null; diagnose: boolean } | null;
  connect: boolean;
  reconnect: boolean;
  diagnose: boolean;
  disable: boolean;
  enable: [string, string] | null;
}
/** 存着的密码、口令：能不能用；写成引用的是取自哪一条。 */
interface HostSecret {
  status: "usable" | "stale" | "absent" | "unknown";
  from?: SecretRef | null;
}

/** 经由转接看的这台：上一台（空的是登录的这台）和它在上一台名单里的 id。 */
function place(): { parent: string; id: string } {
  const at = via.lastIndexOf(">");
  return at < 0 ? { parent: "", id: via } : { parent: via.slice(0, at), id: via.slice(at + 1) };
}

/** 登录的这台叫什么。 */
function loginName(): string {
  return account.value.phase === "in" ? account.value.me.host : "";
}

/** 经登录的这台连的那台（`a>b`）叫什么：换过去时记下的，没记的写 id。 */
function chainName(chain: string): string {
  if (!chain) return loginName();
  return sessionStorage.getItem(`kuai.host:${chain}`) ?? chain.split(">").pop() ?? chain;
}

// ---------- 表单 ----------

/** 没保存的修改：去别的分栏再回来还在（同电脑版按主机留着表单）。 */
interface Draft {
  base: ConnForm;
  form: ConnForm;
  password: string;
  passphrase: string;
  forget: boolean;
  keyOpen: boolean;
  advanced: boolean;
}
const drafts = new Map<string, Draft>();

/** 用 SSH 连的表单（添加和修改共用）。`id` 空的是添加。 */
function ConnFormView(props: {
  owner: Owner;
  store: unknown;
  id: string;
  /** 添加时：最上面选接入方式的一排、改选时留着的 */
  kinds?: (busy: boolean) => ComponentChildren;
  drafts?: { current: AddDrafts<Draft> };
  /** 名单改了（`state.apply` 回的） */
  onStore: (store: unknown) => void;
  /** 存好了：添加时是新的 id */
  onSaved: (saved: Saved, form: ConnForm) => void;
  /** 添加时的「取消」 */
}) {
  const adding = !props.id;
  const view = JSON.parse(conn_view(JSON.stringify(props.store), props.id)) as ConnView;
  const key = adding ? null : via;
  // 留着的草稿没改过：照名单现在的重新填（别处改了的跟上）
  const initial = (): Draft => {
    const kept = key !== null ? drafts.get(key) : undefined;
    const fresh = { base: view.form, form: view.form, password: "", passphrase: "", forget: false };
    const flags = {
      keyOpen: Boolean(view.form.key_file.trim()),
      // 改一台这几项不是默认值的主机时展开着
      advanced: !adding && Boolean(view.form.jump || view.form.start_dir.trim() || view.form.forward_agent || !view.form.auto_connect),
    };
    if (props.drafts) {
      const { ssh, carry } = props.drafts.current;
      return ssh ? { ...ssh, form: { ...ssh.form, ...carry } } : { ...fresh, ...flags, form: { ...view.form, ...carry } };
    }
    if (!kept) return { ...fresh, ...flags };
    const touched = JSON.stringify(kept.form) !== JSON.stringify(kept.base) || kept.password || kept.passphrase || kept.forget;
    return touched ? kept : { ...fresh, keyOpen: kept.keyOpen, advanced: kept.advanced };
  };
  const [draft, setDraft] = useState<Draft>(initial);
  const { base, form, password, passphrase, forget, keyOpen, advanced } = draft;
  // 这次填的是哪一格：密码登录是密码，密钥登录是口令
  const secret = form.key ? passphrase : password;
  /** 点「显示」读出来的：没再改就不算填过，也不留在草稿里 */
  const [seen, setSeen] = useState("");
  const typedIn = secret !== "" && secret !== seen;
  const [saved, setSaved] = useState<HostSecret>({ status: "absent" });
  const [problem, setProblem] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState<{ server: ServerJson; secret: string; noSaved: boolean } | null>(null);
  const { conn } = props.owner;
  useEffect(() => {
    if (key !== null) drafts.set(key, secret && !typedIn ? { ...draft, [form.key ? "passphrase" : "password"]: "" } : draft);
    if (!secret) setSeen("");
  }, [draft]);
  if (props.drafts) {
    const { name, start_dir, auto_connect } = form;
    props.drafts.current = { ...props.drafts.current, ssh: draft, carry: { name, start_dir, auto_connect } };
  }
  const patch = (change: Partial<Draft>) => setDraft((now) => ({ ...now, ...change }));
  // 存着的密码、口令：问有没有，内容点「显示」再读
  const askStatus = () => {
    if (adding) return;
    void conn.call<HostSecret>("host.secret.status", { host: props.id }).then(setSaved, () => setSaved({ status: "unknown" }));
  };
  useEffect(askStatus, [props.id]);
  const set = (change: Partial<ConnForm>) => {
    setDraft((now) => ({ ...now, form: { ...now.form, ...change } }));
    setProblem(null);
  };
  const dirty = JSON.stringify(form) !== JSON.stringify(base) || typedIn || forget;
  const windows = props.owner.hello.os === "windows";
  // 存着可用的，而且是给现在这种登录方式的：可以「清除」，留空保留原值（同电脑版 secret_field）
  const kept = !adding && saved.status === "usable" && base.key === form.key;
  const load = (store: unknown) => {
    const next = (JSON.parse(conn_view(JSON.stringify(store), props.id)) as ConnView).form;
    patch({ base: next, form: next, password: "", passphrase: "", forget: false, keyOpen: Boolean(next.key_file.trim()) });
    setProblem(null);
  };
  const apply = async (ops: unknown[]): Promise<boolean> => {
    try {
      const store = await conn.call("state.apply", { ops });
      props.onStore(store);
      if (!adding) load(store);
      return true;
    } catch (err) {
      fail(reason(err));
      return false;
    }
  };
  const storeSecret = async (done: Saved, server: { password_auth?: boolean }) => {
    const kind = server.password_auth ? "password" : "passphrase";
    try {
      if (done.secret === "save" || (adding && secret)) {
        await conn.call("host.secret.set", { host: done.id, secret, kind });
      } else if (done.secret === "forget" || done.secret === "drop") {
        await conn.call("host.secret.delete", { host: done.id }).catch((err) => {
          if (done.secret === "forget") throw err;
        });
      }
    } catch (err) {
      fail(
        done.secret === "forget"
          ? tf("清除保存的密码失败：{err}", { err: reason(err) })
          : tf("密码保存失败：{err}。连接时请重新输入。", { err: reason(err) }),
      );
    }
  };
  const save = async () => {
    if (busy) return;
    setBusy(true);
    setNote(null);
    try {
      // 存之前取一次最新的名单：别处刚改的字段不被这张旧表单盖回去
      const store = await conn.call("state.get", {});
      let done: Saved;
      try {
        done = JSON.parse(
          adding
            ? conn_add(JSON.stringify(store), JSON.stringify(form))
            : conn_save(JSON.stringify(store), JSON.stringify(base), JSON.stringify(form), secret, forget, saved.status),
        ) as Saved;
      } catch (err) {
        setProblem(reason(err));
        return;
      }
      const server = JSON.parse(conn_collect(JSON.stringify(form))) as { password_auth?: boolean };
      if (!(await apply(done.ops))) return;
      await storeSecret(done, server);
      if (done.unbound) {
        setNote(done.unbound === "password" ? t("地址已修改，保存的密码已清除。") : t("私钥文件已修改，保存的口令已清除。"));
      }
      askStatus();
      props.onSaved(done, form);
    } catch (err) {
      fail(reason(err));
    } finally {
      setBusy(false);
    }
  };
  const test = () => {
    let server: ServerJson;
    try {
      server = JSON.parse(conn_collect(JSON.stringify(form))) as ServerJson;
    } catch (err) {
      setProblem(reason(err));
      return;
    }
    setTesting({ server, secret, noSaved: forget });
  };
  // 主机地址一下子多出几个字（粘贴）：整串的 用户名@地址:端口 拆进各格
  const address = (value: string) => {
    if (value.length - form.address.length > 1) {
      const split = JSON.parse(conn_split(value)) as { host: string; user: string; port: string } | null;
      if (split) {
        set({ address: split.host, ...(split.user ? { user: split.user } : {}), ...(split.port ? { port: split.port } : {}) });
        return;
      }
    }
    set({ address: value });
  };
  const owner = props.owner.name;
  const jump = view.jumps.find((choice) => choice.id === form.jump);
  // 登录的这台（同电脑版的本机）：地址右边一句 VPS 控制台的提示；别的主机上的名单不写
  const addressAside = owner === null ? <small class="cfaside">{t("VPS 控制台中的公网 IP")}</small> : undefined;
  const homeUser = props.owner.hello.home.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? "";
  const userHint =
    owner !== null
      ? tf("留空使用 {home} 的用户名", { home: owner })
      : homeUser
        ? tf("留空使用本机用户名 {user}", { user: homeUser })
        : t("留空则使用 ssh 默认值");
  const asking = t("留空则在连接时输入");
  const secretField = (
    <div class="pfm page">
      <SecretRow
        key={form.key ? "passphrase" : "password"}
        cell={{
          id: "secret",
          label: form.key ? t("私钥口令") : t("密码"),
          kind: "secret",
          required: false,
          options: [],
          text: "",
          stored: kept,
          from: kept ? saved.from : null,
          placeholder: kept ? t("留空保留原值") : asking,
          hint: "",
        }}
        value={forget && kept && !secret ? form_cleared() : secret}
        gone={asking}
        refs
        where={{ conn, machine: props.owner.hello.machine }}
        read={async () => (await conn.call<{ secret: string }>("host.secret.show", { host: props.id })).secret}
        onSeen={setSeen}
        onChange={(value) => {
          const gone = value === form_cleared();
          const text = gone ? "" : value;
          patch({ ...(kept ? { forget: gone } : {}), ...(form.key ? { passphrase: text } : { password: text }) });
          setProblem(null);
        }}
      />
    </div>
  );
  // 填密码、口令的格子摆着时，下面写一句存在哪里；写成引用的不存
  const typing = !form.key || keyOpen || form.key_file.trim() !== "";
  const picked = secret ? refOf(secret) : !forget && kept && saved.from;
  const stored =
    owner !== null
      ? tf("密码和私钥口令保存在 {home}。", { home: owner })
      : windows
        ? t("密码和私钥口令存入 Windows 凭据管理器。")
        : t("密码和私钥口令存入 ~/.kuai 下仅本人可读的文件。");
  const summary = advanced ? null : (JSON.parse(conn_summary(JSON.stringify(props.store), JSON.stringify(form))) as string | null);
  // 选了跳板机：从名单所在那台到目标要经过的几台
  const stops = jump ? [owner ?? loginName(), ...jump.via, jump.name] : [];
  const target = form.address.trim() || t("目标主机");
  return (
    <div class="cform">
      {props.kinds?.(busy)}
      <div class="cfrow">
        <Field label={t("主机地址")} aside={addressAside} class="cfgrow">
          <input
            class="field"
            placeholder={jump ? t("跳板机能访问到的地址，例如内网 IP") : t("主机名、IP 或 ~/.ssh/config 中的别名")}
            value={form.address}
            onInput={(event) => address(event.currentTarget.value)}
          />
        </Field>
        <Field label={t("端口")} class="cport">
          <input class="field" inputMode="numeric" placeholder={t("默认 22")} value={form.port} onInput={(event) => set({ port: event.currentTarget.value })} />
        </Field>
      </div>
      <Field label={t("用户名")}>
        <input class="field" placeholder={userHint} value={form.user} onInput={(event) => set({ user: event.currentTarget.value })} />
      </Field>
      <Field label={t("登录方式")}>
        <div class="cseg">
          <button class={form.key ? "" : "on"} onClick={() => set({ key: false })}>
            {t("密码")}
          </button>
          <button class={form.key ? "on" : ""} onClick={() => set({ key: true })}>
            {t("密钥")}
          </button>
        </div>
      </Field>
      {!form.key && secretField}
      {form.key && !typing && (
        <p class="ckeyline">
          {t("使用默认密钥和 ssh-agent。")}
          <button class="lnk" onClick={() => patch({ keyOpen: true })}>
            {t("指定私钥文件")}
          </button>
        </p>
      )}
      {form.key && typing && (
        <>
          <Field label={t("私钥文件")}>
            <input
              class="field"
              value={form.key_file}
              placeholder={t("留空则使用默认密钥和 ssh-agent")}
              onInput={(event) => set({ key_file: event.currentTarget.value })}
            />
          </Field>
          {secretField}
        </>
      )}
      {typing && !picked && <p class="cstored">{stored}</p>}
      <Field label={t("名称")}>
        <input class="field" placeholder={t("留空使用主机地址")} value={form.name} onInput={(event) => set({ name: event.currentTarget.value })} />
      </Field>
      <Advanced open={advanced} summary={summary} onToggle={() => patch({ advanced: !advanced })}>
        <div class="cadv-jump">
          <Field label={t("跳板机")}>
            <Popup
              align="left"
              class="cjmenu"
              button={(open, toggle) => (
                <button class={`cjbtn ${open ? "on" : ""}`} onClick={toggle}>
                  {jump ? (
                    <span class="cjnow">
                      <span class="cjn">{jump.name}</span>
                      <code>{jump.destination}</code>
                    </span>
                  ) : (
                    <span class="cjnow">{t("直接连接")}</span>
                  )}
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) => (
                <>
                  <Item
                    text={t("直接连接")}
                    on={!form.jump}
                    onClick={() => {
                      close();
                      set({ jump: "" });
                    }}
                  />
                  <div class="psep" />
                  <h4>{view.jumps.length > 0 ? t("已配置主机") : t("暂无可选主机")}</h4>
                  {view.jumps.map((choice) => (
                    <button
                      key={choice.id}
                      class="mi cjmi"
                      onClick={() => {
                        close();
                        set({ jump: choice.id });
                      }}
                    >
                      <span class="mt">
                        {choice.name}
                        <code>{choice.destination}</code>
                      </span>
                      {form.jump === choice.id && <Icon name="check" class="tick" />}
                    </button>
                  ))}
                </>
              )}
            </Popup>
          </Field>
          {jump && (
            <>
              <div class="croute">
                <span class="crl">{t("连接路径")}</span>
                {[...stops, target].map((stop, index, all) => (
                  <>
                    {index > 0 && <Icon name="arrowR" />}
                    <span class={`cpill ${index === all.length - 1 ? "on" : ""}`} title={stop}>
                      {stop}
                    </span>
                  </>
                ))}
              </div>
              <small class="cnote">{t("跳板机上不安装 kuaid。")}</small>
            </>
          )}
        </div>
        <Field label={t("初始目录")}>
          <input class="field" placeholder={t("留空则为主目录")} value={form.start_dir} onInput={(event) => set({ start_dir: event.currentTarget.value })} />
        </Field>
        <Check
          label={owner !== null ? tf("转发 {home} 的 ssh-agent（仅限受信任的主机）", { home: owner }) : t("转发本机 ssh-agent（仅限受信任的主机）")}
          on={form.forward_agent}
          onChange={(on) => set({ forward_agent: on })}
        />
        <Check label={t("启动时自动连接")} on={form.auto_connect} onChange={(on) => set({ auto_connect: on })} />
      </Advanced>
      {problem && <p class="cproblem">{problem}</p>}
      {note && <p class="cnote">{note}</p>}
      <FormButtons
        adding={adding}
        busy={busy}
        dirty={dirty}
        onSave={() => void save()}
        onRevert={() => load(props.store)}
        onTest={test}
      />
      {testing && (
        <DiagnoseDialog
          owner={props.owner}
          store={props.store}
          server={testing.server}
          secret={testing.secret}
          noSaved={testing.noSaved}
          saved={false}
          onClose={() => setTesting(null)}
        />
      )}
    </div>
  );
}

// ---------- 添加主机（标题栏的主机菜单） ----------

/** 加进现在看的这台的名单，存好了换到新加的那台（连接时要问的照常问）。装着接入方式的插件时，最上面选怎么接入。 */
export function AddHostDialog(props: { onClose: () => void }) {
  const live = connection();
  const hello = handshake();
  const [store, setStore] = useState<unknown>(null);
  const [way, setWay] = useState("");
  const [typed, setTyped] = useState(false);
  const drafts = useRef<AddDrafts<Draft>>({ plug: {} });
  useEffect(() => {
    void live?.call("state.get", {}).then(setStore, (err) => fail(reason(err)));
  }, []);
  if (!live || !hello) return null;
  const owner: Owner = { conn: live, hello, name: via ? viaName() : null };
  const ways = reachesOn(owner);
  // 选着的插件停用了：回到 SSH
  const now = ways.some((one) => one.id === way) ? way : "";
  const shared = {
    owner,
    store,
    id: "",
    drafts,
    kinds: (busy: boolean) => ways.length > 1 && <ReachKinds ways={ways} now={now} busy={busy} onPick={setWay} />,
    onStore: setStore,
  };
  const added = (saved: Saved, name: string) => {
    props.onClose();
    switchHost(via ? `${via}>${saved.id}` : saved.id, name);
  };
  return (
    <Dialog title={t("添加主机")} onClose={props.onClose} changed={typed} class="mdlg cadd">
      <div onInput={() => setTyped(true)}>
        {store && now ? (
          <ReachFormView key={now} {...shared} way={now} onSaved={(saved) => added(saved, saved.ops[0]?.server?.name ?? "")} />
        ) : store ? (
          <ConnFormView {...shared} onSaved={(saved, form) => added(saved, form.name || form.address)} />
        ) : (
          <p class="cmut">{t("正在读取…")}</p>
        )}
      </div>
    </Dialog>
  );
}

// ---------- 管理此主机 → 连接 ----------

/** 这台自己的仓库列表有几个（读到过才知道）。 */
function repoCount(): number | undefined {
  const host = core();
  if (!host) return undefined;
  try {
    return (JSON.parse(host.repos_page("")) as { total: number }).total;
  } catch {
    return undefined;
  }
}

/** 「移除主机…」（管理此主机左下角）：问一下，从上一台的名单里移除，换到上一台。 */
export function removeHost(): void {
  const { parent, id } = place();
  if (!id) return;
  void (async () => {
    let opened: Conn | null = null;
    try {
      const got = await openOn(parent);
      opened = got.conn;
      const store = await got.conn.call("state.get", {});
      const text = JSON.parse(conn_removal(JSON.stringify(store), id, repoCount())) as [string, string] | null;
      if (!text) return;
      const ok = await confirm({ title: text[0], body: text[1], action: t("移除主机"), danger: true });
      if (!ok) return;
      await got.conn.call("state.apply", { ops: [{ op: "remove_server", id }] });
      switchHost(parent, chainName(parent));
    } catch (err) {
      fail(reason(err));
    } finally {
      opened?.close();
    }
  })();
}

export function ConnSection() {
  const { parent, id } = place();
  const [owner, setOwner] = useState<Owner | null>(null);
  const [store, setStore] = useState<unknown>(null);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const [diagnose, setDiagnose] = useState(false);
  /** 开着来源的设置 */
  const [source, setSource] = useState(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    setError(null);
    let opened: Conn | null = null;
    const names = new Map<string, string>();
    void (async () => {
      try {
        const got = await openOn(parent, { target: id, names });
        opened = got.conn;
        if (!alive.current) return;
        const fetched = await got.conn.call("state.get", {});
        if (!alive.current) return;
        for (const server of allOf(fetched)) names.set(server.id, server.name);
        learnName(fetched);
        setOwner({ ...got, name: parent ? chainName(parent) : null });
        setStore(fetched);
      } catch (err) {
        // 连上一台、读名单哪一步不成都说原因，可以再试
        opened?.close();
        opened = null;
        if (alive.current) setError(reason(err));
      }
    })();
    return () => {
      alive.current = false;
      opened?.close();
    };
  }, [round]);
  const head = narrow.value && (
    <h2>
      <Back to="/manage" />
      {t("连接")}
    </h2>
  );
  if (error)
    return (
      <div class="pg mpg mconn">
        {head}
        <p class="cfail">
          {error}
          <button class="btn sm" onClick={() => setRound((n) => n + 1)}>
            {t("重试")}
          </button>
        </p>
      </div>
    );
  if (!owner || !store)
    return (
      <div class="pg mpg mconn">
        {head}
        <p class="cmut">{t("正在读取…")}</p>
      </div>
    );
  const text = JSON.stringify(store);
  const way = JSON.parse(server_way(text, owner.hello.machine, id)) as ServerWay | null;
  const server = serverOf(store, id);
  if (!way || !server)
    return (
      <div class="pg mpg mconn">
        {head}
        <p class="cmut">{tf("未找到主机 {id}", { id })}</p>
      </div>
    );
  // 改了名字的，标题跟着变
  const onStore = (store: unknown) => {
    learnName(store);
    setStore(store);
  };
  const apply = async (ops: unknown) => {
    try {
      onStore(await owner.conn.call("state.apply", { ops }));
      return true;
    } catch (err) {
      fail(reason(err));
      return false;
    }
  };
  const disable = async (target: string, disabled: boolean) => {
    const ops = JSON.parse(conn_disable(JSON.stringify(store), target, disabled)) as unknown[] | null;
    // 启用：马上连（同电脑版）
    if (ops && (await apply(ops)) && !disabled) reconnect(true);
  };
  const hello = handshake();
  const phase = link.value;
  const card = JSON.parse(
    conn_card(
      JSON.stringify(store),
      id,
      JSON.stringify({
        phase: phase.phase,
        held: held.value,
        failure: failure.value,
        attempt: phase.phase === "lost" ? phase.attempt : 0,
        version: hello?.version ?? "",
        git: hello?.git ?? "",
        windows: hello?.os === "windows",
        connect_ms: connectMs,
        parent: parent ? chainName(parent) : "",
      }),
    ),
  ) as Card;
  const mark = card.mark === "spin" ? <span class="cspin" /> : <i class={`cdot ${card.mark}`} />;
  const at = { owner, store, id, onStore };
  // 登录设置变了，名单所在的那台已经断开了旧的连接：马上连，不等重试
  const onSaved = (saved: Saved) => saved.reconnect && reconnect();
  // 名单在上一台：插件装在它上面，去它的插件页
  const onMend = (page: "store" | "installed", plugin: string) =>
    location.assign(`${parent ? `/h/${encodeURIComponent(parent)}` : ""}${introUrl(page, plugin)}`);
  const kept = (made: string, name: string) => switchHost(parent ? `${parent}>${made}` : made, name);
  return (
    <div class="pg mpg mconn">
      {head}
      <div class="cgrid">
        {way.source ? (
          <ListedHost {...at} name={String(server.name || server.destination)} way={way} onSource={() => setSource(true)} onKept={kept} />
        ) : way.missing ? (
          <LackHost {...at} way={way} onMend={onMend} />
        ) : way.id ? (
          <ReachFormView key={id} {...at} way={way.id} chain={via} onSaved={onSaved} />
        ) : (
          <ConnFormView key={id} {...at} onSaved={onSaved} />
        )}
        <div class="ccardw">
          <div class="ccard">
            <div class="ccard-h">
              {mark}
              <b>{card.title}</b>
            </div>
            {card.detail && <div class="ccard-d">{card.detail}</div>}
            {card.notice && (
              <div class={`cnotice ${card.notice.warning ? "warn" : "bad"}`}>
                <div class="cnt">{card.notice.text}</div>
                {card.notice.command && (
                  <div class="ccmd">
                    <code>{card.notice.command}</code>
                    <button class="btn xs" onClick={() => copy(card.notice!.command!)}>
                      <Icon name="copy" />
                      {t("复制命令")}
                    </button>
                  </div>
                )}
                {card.notice.diagnose && (
                  <div>
                    <button class="btn xs" onClick={() => setDiagnose(true)}>
                      <Icon name="stethoscope" />
                      {t("诊断…")}
                    </button>
                  </div>
                )}
              </div>
            )}
            <div class="ccard-b">
              {card.enable && (
                <button class="btn sm pri" onClick={() => void disable(card.enable![0], false)}>
                  {card.enable[1]}
                </button>
              )}
              {card.connect && (
                <button class="btn sm pri" onClick={() => reconnect()}>
                  <Icon name="plug" />
                  {t("连接")}
                </button>
              )}
              {card.reconnect && (
                <button class="btn sm" onClick={() => reconnect(true)}>
                  {t("重新连接")}
                </button>
              )}
              {card.diagnose && (
                <button class="btn sm" onClick={() => setDiagnose(true)}>
                  {t("诊断…")}
                </button>
              )}
              {card.disable && (
                <>
                  <span class="sp" />
                  <button class="btn sm ghost" onClick={() => void disable(id, true)}>
                    {t("停用")}
                  </button>
                </>
              )}
            </div>
          </div>
        </div>
      </div>
      {diagnose && (
        <DiagnoseDialog
          owner={owner}
          store={store}
          server={server}
          saved
          onClose={() => setDiagnose(false)}
        />
      )}
      {source && (
        <SourceSettings
          id={way.source_id}
          where={{ conn: owner.conn, machine: owner.hello.machine }}
          onClose={() => setSource(false)}
          onSaved={() => void owner.conn.call("state.get", {}).then(setStore, () => undefined)}
        />
      )}
    </div>
  );
}
